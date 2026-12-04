//! An MCP stdio server running in EL0. It has no sockets, command interpreter or ambient filesystem access.
#![no_std]
#![no_main]

use core::fmt::{self, Write};
use libivoire::{stdio, write_all};
use nanojson::Parser;

const LIMIT: usize = 4096;
const PROTOCOL: &str = "2025-06-18";
const CATALOG: &str = r#"{"tools":[{"name":"os_info","description":"Read ivOS architecture and syscall ABI","inputSchema":{"type":"object","properties":{},"additionalProperties":false}},{"name":"processes","description":"List live process IDs and scheduler states","inputSchema":{"type":"object","properties":{},"additionalProperties":false}},{"name":"mkdir","description":"Create one directory directly under the granted working directory","inputSchema":{"type":"object","properties":{"name":{"type":"string","minLength":1}},"required":["name"],"additionalProperties":false}}]}"#;

struct Output;
impl Write for Output {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if write_all(stdio::STDOUT, value.as_bytes()) {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

// Report the exclusive byte end of one validated JSON value. nanojson owns token,
// string, escape and numeric validation. Offsets allow IDs to round-trip verbatim.
fn skip(p: &mut Parser<'_, '_>, src: &[u8], depth: usize) -> Result<usize, ()> {
    if depth > 24 {
        return Err(());
    }
    if p.is_object_ahead() {
        p.object_begin().map_err(|_| ())?;
        while p.member_decoded().map_err(|_| ())?.is_some() {
            skip(p, src, depth + 1)?;
        }
        p.object_end().map_err(|_| ())?;
    } else if p.is_array_ahead() {
        p.array_begin().map_err(|_| ())?;
        while p.array_item().map_err(|_| ())? {
            skip(p, src, depth + 1)?;
        }
        p.array_end().map_err(|_| ())?;
    } else if p.is_string_ahead() {
        p.string().map_err(|_| ())?;
        let mut end = p.error_offset() + 1;
        while end < src.len() {
            match src[end] {
                b'"' => return Ok(end + 1),
                b'\\' => end += 2,
                _ => end += 1,
            }
        }
        return Err(());
    } else if p.is_number_ahead() {
        let n = p.number_str().map_err(|_| ())?.len();
        return Ok(p.error_offset() + n);
    } else if p.is_bool_ahead() {
        let b = p.boolean().map_err(|_| ())?;
        return Ok(p.error_offset() + if b { 4 } else { 5 });
    } else {
        p.null().map_err(|_| ())?;
        return Ok(p.error_offset() + 4);
    }
    Ok(p.error_offset() + 1)
}

type Json<'a> = &'a [u8];

fn field<'a>(src: Json<'a>, key: &str, scratch: &mut [u8]) -> Result<Option<Json<'a>>, ()> {
    let mut p = Parser::new(src, scratch);
    p.object_begin().map_err(|_| ())?;
    let mut matched = None;
    while let Some(name) = p.member_decoded().map_err(|_| ())? {
        let wanted = name == key;
        let start = p.error_offset() + 1; // member_decoded consumed the colon.
        let end = skip(&mut p, src, 0)?;
        if wanted {
            if matched.is_some() {
                return Err(());
            }
            matched = Some(src.get(start..end).ok_or(())?.trim_ascii_start());
        }
    }
    Ok(matched)
}

fn value_is(raw: Option<Json<'_>>, expected: &str, scratch: &mut [u8]) -> bool {
    raw.is_some_and(|s| Parser::new(s, scratch).string() == Ok(expected))
}

fn params_match(raw: Json<'_>, required: Option<&str>, scratch: &mut [u8]) -> bool {
    let mut p = Parser::new(raw, scratch);
    if p.object_begin().is_err() {
        return false;
    }
    match p.member_decoded() {
        Ok(None) => required.is_none(),
        Ok(Some(key)) if Some(key) == required => {
            skip(&mut p, raw, 0).is_ok() && matches!(p.member_decoded(), Ok(None))
        }
        _ => false,
    }
}

fn error(id: &str, code: i32, message: &str) -> fmt::Result {
    writeln!(
        Output,
        r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":{code},"message":"{message}"}}}}"#
    )
}
fn result(id: &str, data: &str) -> fmt::Result {
    writeln!(Output, r#"{{"jsonrpc":"2.0","id":{id},"result":{data}}}"#)
}
fn text_result(id: &str, text: fmt::Arguments<'_>, failed: bool) -> fmt::Result {
    // Only fixed strings and kernel-provided integers enter the text field.
    writeln!(
        Output,
        r#"{{"jsonrpc":"2.0","id":{id},"result":{{"content":[{{"type":"text","text":"{text}"}}],"isError":{failed}}}}}"#
    )
}

fn call(id: &str, params: Json<'_>, scratch: &mut [u8]) -> fmt::Result {
    let invalid = || error(id, -32602, "Invalid tool parameters");
    let Ok(Some(name)) = field(params, "name", scratch) else {
        return invalid();
    };
    let Ok(args) = field(params, "arguments", scratch) else {
        return invalid();
    };
    let args = args.unwrap_or(b"{}");
    if value_is(Some(name), "mkdir", scratch) {
        if !params_match(args, Some("name"), scratch) {
            return invalid();
        }
        let Ok(Some(raw)) = field(args, "name", scratch) else {
            return invalid();
        };
        let mut p = Parser::new(raw, scratch);
        let Ok(component) = p.string() else {
            return invalid();
        };
        if component.is_empty()
            || matches!(component, "." | "..")
            || component
                .bytes()
                .any(|b| b == b'/' || b == b'\\' || b.is_ascii_control())
        {
            return invalid();
        }
        let errno = libivoire::mkdir(stdio::CWD, component.as_bytes());
        if errno < 0 {
            return text_result(id, format_args!("mkdir errno {errno}"), true);
        }
        return text_result(id, format_args!("Directory created"), false);
    }
    if !params_match(args, None, scratch) {
        return invalid();
    }
    if value_is(Some(name), "os_info", scratch) {
        return text_result(
            id,
            format_args!("ivOS aarch64; syscall ABI {}", libivoire::abi_version()),
            false,
        );
    }
    if !value_is(Some(name), "processes", scratch) {
        return error(id, -32602, "Unknown tool");
    }
    let mut snapshot = [0; libivoire::TASK_SNAPSHOT_BYTES];
    let rc = libivoire::task_snapshot(&mut snapshot);
    if rc < 0 {
        return text_result(id, format_args!("task_snapshot errno {rc}"), true);
    }
    write!(
        Output,
        r#"{{"jsonrpc":"2.0","id":{id},"result":{{"content":[{{"type":"text","text":"PID STATE"#
    )?;
    for (pid, &state) in snapshot[64..].iter().enumerate() {
        let label = match state {
            0 => continue,
            1 => "ready",
            2 => "running",
            3 => "blocked",
            4 => "sleeping",
            _ => "unknown",
        };
        write!(Output, r#"\n{pid} {label}"#)?;
    }
    Output.write_str("\"}],\"isError\":false}}\n")
}

#[derive(PartialEq)]
enum Session {
    New,
    Initializing,
    Ready,
}

fn dispatch(line: &[u8], state: &mut Session, scratch: &mut [u8]) -> fmt::Result {
    let mut parser = Parser::new(line, scratch);
    if core::str::from_utf8(line).is_err()
        || skip(&mut parser, line, 0).is_err()
        || parser.finish().is_err()
    {
        return error("null", -32700, "Parse error");
    }
    let invalid = || error("null", -32600, "Invalid request");
    let Ok(version) = field(line, "jsonrpc", scratch) else {
        return invalid();
    };
    if !value_is(version, "2.0", scratch) {
        return invalid();
    }
    let Ok(method) = field(line, "method", scratch) else {
        return invalid();
    };
    if !method.is_some_and(|s| s.first() == Some(&b'"')) {
        return invalid();
    }
    let Ok(id) = field(line, "id", scratch) else {
        return invalid();
    };
    let Some(id) = id else {
        if *state == Session::Initializing && value_is(method, "notifications/initialized", scratch)
        {
            *state = Session::Ready
        }
        return Ok(());
    };
    let Ok(id) = core::str::from_utf8(id) else {
        return invalid();
    };
    if !id.starts_with('"')
        && !id
            .strip_prefix('-')
            .unwrap_or(id)
            .bytes()
            .all(|b| b.is_ascii_digit())
    {
        return invalid();
    }
    if value_is(method, "ping", scratch) {
        return result(id, "{}");
    }
    let Ok(params) = field(line, "params", scratch) else {
        return error(id, -32602, "Invalid parameters");
    };
    if value_is(method, "initialize", scratch) {
        if *state != Session::New {
            return error(id, -32600, "Already initialized");
        }
        let params = params.unwrap_or(b"");
        let valid = field(params, "protocolVersion", scratch)
            .ok()
            .flatten()
            .is_some_and(|s| s.first() == Some(&b'"'))
            && field(params, "capabilities", scratch)
                .ok()
                .flatten()
                .is_some_and(|s| s.first() == Some(&b'{'))
            && field(params, "clientInfo", scratch)
                .ok()
                .flatten()
                .is_some_and(|s| {
                    ["name", "version"].iter().all(|key| {
                        field(s, key, scratch)
                            .ok()
                            .flatten()
                            .is_some_and(|v| v.first() == Some(&b'"'))
                    })
                });
        if !valid {
            return error(id, -32602, "Invalid initialize parameters");
        }
        *state = Session::Initializing;
        return writeln!(
            Output,
            r#"{{"jsonrpc":"2.0","id":{id},"result":{{"protocolVersion":"{PROTOCOL}","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"ivOS","version":"{}"}}}}}}"#,
            env!("CARGO_PKG_VERSION")
        );
    }
    if *state != Session::Ready {
        return error(id, -32002, "Server not initialized");
    }
    if value_is(method, "tools/list", scratch) {
        return result(id, CATALOG);
    }
    if value_is(method, "tools/call", scratch) {
        return call(id, params.unwrap_or(b""), scratch);
    }
    error(id, -32601, "Method not found")
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut state = Session::New;
    let mut input = [0; 256];
    let mut line = [0; LIMIT];
    let mut scratch = [0; LIMIT];
    let mut used = 0;
    let mut overflow = false;
    loop {
        let n = libivoire::read(stdio::STDIN, &mut input);
        if n <= 0 {
            libivoire::exit(if n < 0 { 1 } else { 0 })
        }
        for &b in &input[..n as usize] {
            if b == b'\n' {
                let response = if overflow {
                    error("null", -32700, "Frame exceeds 4096 bytes")
                } else {
                    dispatch(&line[..used], &mut state, &mut scratch)
                };
                if response.is_err() {
                    libivoire::exit(1)
                }
                used = 0;
                overflow = false;
            } else if used < line.len() {
                line[used] = b;
                used += 1
            } else {
                overflow = true
            }
        }
    }
}
