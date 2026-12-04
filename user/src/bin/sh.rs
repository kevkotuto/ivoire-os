//! The remote shell: one session per TCP connection. Capabilities: 0 = the connected socket (the session's stdin and stdout),
//! 1 = the root directory, 2 = a spawner. NOT SECURE: the password travels in clear text over TCP, and there is one shared
//! account.
//!
//! Command lines (lot 13): `cmd args | cmd ; cmd && cmd || cmd < in > out >> log`, `$name`, `${name}`, `$?`, `name=value`,
//! quotes (grammar and expansion: `shparse.rs`). Commands are programs of `/bin`, started with the stdio convention of
//! `libivoire::stdio` (stdin, stdout, stderr, args, cwd, root); the shell only keeps the commands that change the shell itself
//! or that predate the programs (`cd pwd uptime free sync write append run help lang exit`): a builtin cannot
//! be piped or redirected. A pipeline's status is its last stage's; a stage that does not exit normally gives 137.
//! The first stage reads nothing (an empty input) unless it has `< file`: the session's own input is never a command's stdin,
//! so a command cannot swallow the lines that follow it. Lines of 1024 bytes or more, and NUL bytes, end the session.
#![no_std]
#![no_main]

#[path = "../appversion.rs"]
mod appversion;

use libivoire::locale::{self, Language};
use libivoire::lines::{LineError, Lines, LINE_MAX};
use libivoire::shparse::{self, Connector, Pipeline, RedirKind, Vars};
use libivoire::{
    cap_close, clock_ticks, fstat, fsync, initial_handle, kill, mkdir, open, openat, pipe, pwrite, read, rights, spawn_file, sysinfo,
    unlink, wait, write_all,
};

const PASSWORD: &[u8] = b"ivoire";
const SOCKET: u64 = 0;

fn out(text: &[u8]) -> bool {
    write_all(initial_handle(SOCKET), text)
}

fn out_message(original: &[u8]) {
    out(locale::message(original));
}

fn number(mut value: u64) -> ([u8; 20], usize) {
    let mut digits = [0u8; 20];
    let mut at = 20;
    loop {
        at -= 1;
        digits[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    let mut result = [0u8; 20];
    let len = 20 - at;
    result[..len].copy_from_slice(&digits[at..]);
    (result, len)
}

fn out_number(value: u64) {
    let (digits, len) = number(value);
    out(&digits[..len]);
}

fn out_signed(value: i64) {
    if value < 0 {
        out(b"-");
    }
    out_number(value.unsigned_abs());
}

/// The session's input: the library's line reader over the socket. A line of `LINE_MAX` bytes or more is refused (see `session_line`).
type Input = Lines<fn(&mut [u8]) -> i64>;

fn read_socket(buffer: &mut [u8]) -> i64 {
    read(initial_handle(SOCKET), buffer)
}

/// The next line of the session without its end of line (a `\r` before the `\n` is dropped) copied into `line`. `None` at the
/// end of the input. A line that is too long or holds a NUL byte ends the session: it could not be run as typed, and running a
/// cut-off or amputated line is worse than refusing it.
fn session_line(input: &mut Input, line: &mut [u8; LINE_MAX]) -> Option<usize> {
    match input.next_line() {
        Ok(Some(text)) => {
            let mut len = text.len();
            if len > 0 && text[len - 1] == b'\r' {
                len -= 1;
            }
            if text[..len].contains(&0) {
                out_message(b"sh: NUL byte in the line, closing the session\n");
                libivoire::exit(1);
            }
            line[..len].copy_from_slice(&text[..len]);
            Some(len)
        }
        Ok(None) | Err(LineError::Source(_)) => None,
        Err(LineError::TooLong) => {
            out_message(b"sh: line too long, closing the session\n");
            libivoire::exit(1);
        }
    }
}

struct Session {
    root: u64,
    cwd: u64,
    spawner: u64,
    volume: Option<u64>,
    cwd_path: [u8; 128],
    cwd_len: usize,
    vars: Vars,
    /// `$?`: the status of the last pipeline that ran.
    status: i64,
}

impl Session {
    /// The directory a path is resolved against, and the path below it.
    fn resolve<'a>(&self, path: &'a [u8]) -> (u64, &'a [u8]) {
        if path.first() == Some(&b'/') {
            (self.root, &path[1..])
        } else {
            (self.cwd, path)
        }
    }

    fn open(&self, path: &[u8], flags: u64) -> i64 {
        let (dir, rest) = self.resolve(path);
        if rest.is_empty() {
            return libivoire::cap_dup(dir, rights::READ | rights::WRITE | rights::EXEC);
        }
        openat(dir, rest, flags)
    }
}

fn error(code: i64) {
    out_message(b"error ");
    out_signed(code);
    out(b"\n");
}

fn message(name: &[u8], what: &[u8]) {
    out(name);
    out(b": ");
    out_message(what);
    out(b"\n");
}

fn put(session: &Session, args: &[&[u8]], append: bool) {
    let Some(path) = args.get(1) else { return void_usage() };
    let flags = open::CREATE | open::WRITE | open::READ | if append { 0 } else { open::TRUNC };
    let file = session.open(path, flags);
    if file < 0 {
        return error(file);
    }
    let mut offset = 0;
    if append {
        let mut stat = [0u64; 3];
        if fstat(file as u64, &mut stat) == 0 {
            offset = stat[1];
        }
    }
    let mut text = [0u8; 256];
    let mut len = 0;
    for (i, word) in args[2..].iter().enumerate() {
        if i > 0 && len < text.len() {
            text[len] = b' ';
            len += 1;
        }
        let take = word.len().min(text.len() - len);
        text[len..len + take].copy_from_slice(&word[..take]);
        len += take;
    }
    if len < text.len() {
        text[len] = b'\n';
        len += 1;
    }
    let mut at = 0;
    while at < len {
        let piece = &text[at..(at + 200).min(len)];
        let done = pwrite(file as u64, piece, offset + at as u64);
        if done <= 0 {
            error(done);
            break;
        }
        at += done as usize;
    }
    cap_close(file as u64);
}

fn void_usage() {
    out_message(b"usage: see help\n");
}

fn run(session: &Session, path: &[u8], library: Option<&[u8]>) -> i64 {
    let file = session.open(path, open::READ | open::EXEC);
    if file < 0 {
        error(file);
        return 1;
    }
    let socket = initial_handle(SOCKET);
    let console = (socket, rights::READ | rights::WRITE);
    let child = if let Some(path)=library {
        let lib=session.open(path,open::READ | open::EXEC);
        if lib<0 {cap_close(file as u64);error(lib);return 1}
        let child=spawn_file(session.spawner,file as u64,&[console,(lib as u64,rights::READ | rights::EXEC)]);
        cap_close(lib as u64);
        child
    } else {spawn_file(session.spawner,file as u64,&[console])};
    cap_close(file as u64);
    if child < 0 {
        error(child);
        return 1;
    }
    let mut status = 0i64;
    let waited = wait(child as u64, &mut status) == 0;
    if waited {
        out_message(b"exit status ");
        out_signed(status);
        out(b"\n");
    }
    cap_close(child as u64);
    if waited { normal_status(status) } else { 1 }
}

fn help(language: Language) {
    match language {
        Language::English => {
            out(b"builtins: help pwd cd uptime free sync write append run exit ejecter\n");
            out(b"programs: echo cat ls wc grep sort uniq head tail cut tr tee cp mv rm mkdir stat zip unzip lire exporter versions taches sleep true false status (see /bin); syntax: | ; && || < > >> $x $? x=1 'quotes'\n");
            out(b"run <path> or run <name>@<version> (exact version in /apps)\n");
            out(b"a command reads nothing unless piped or redirected (< file); lines are limited to 1023 bytes\n");
            out(b"lang [fr|en] (alias: langue) shows or sets the session language. Programs inherit it. The keyboard is independent.\n");
            out(b"lang --system [fr|en] shows or saves the system language. lang --default follows it again.\n");
        }
        Language::French => {
            out("Commandes intégrées\nhelp pwd cd uptime free sync write append run exit ejecter lang\n".as_bytes());
            out("Programmes dans /bin\necho cat ls wc grep sort uniq head tail cut tr tee cp mv rm mkdir stat zip unzip lire exporter versions taches sleep true false status\n".as_bytes());
            out("Syntaxe\n| ; && || < > >> $x $? x=1 'guillemets simples'\n".as_bytes());
            out("Par exemple, echo bonjour | wc -w compte un mot. Lancez un programme avec run <chemin> ou run <nom>@<version> (version exacte dans /apps).\n".as_bytes());
            out("Une commande lit son entrée depuis un tube ou un fichier (< fichier). Une ligne accepte jusqu’à 1023 octets.\n".as_bytes());
            out("lang [fr|en] (alias : langue) affiche ou règle la langue de la session. Les programmes en héritent. Le clavier est indépendant.\n".as_bytes());
            out("lang --systeme [fr|en] affiche ou enregistre la langue du système. lang --defaut rétablit le suivi de cette langue.\n".as_bytes());
        }
    }
}

fn parse_language(code: &[u8]) -> Option<Language> {
    match code {
        b"en" => Some(Language::English),
        b"fr" => Some(Language::French),
        _ => None,
    }
}

fn language_command(session: &Session, args: &[&[u8]]) -> i64 {
    let success = match args {
        [_] => true,
        [_, b"--default" | b"--defaut"] => locale::follow_system_language(),
        [_, b"--system" | b"--systeme"] => {
            out_message(b"System language: ");
            out(match locale::system_language() {
                Language::English => b"en\n",
                Language::French => b"fr\n",
            });
            return 0;
        }
        [_, b"--system" | b"--systeme", code] => {
            let Some(language) = parse_language(code) else {
                out_message(b"usage: lang --system [fr|en] | lang --default\n");
                return 2;
            };
            if !locale::set_system_language(session.root, language) {
                out_message(b"cannot save the system language\n");
                return 1;
            }
            locale::follow_system_language()
        }
        [_, code] => {
            let Some(language) = parse_language(code) else {
                out_message(b"usage: lang [fr|en]\n");
                return 2;
            };
            locale::set_language(language)
        }
        _ => {
            out_message(b"usage: lang [fr|en]\n");
            return 2;
        }
    };
    if success {
        out_message(b"Language: en\n");
        0
    } else {
        out_message(b"cannot set the language\n");
        1
    }
}

const BUILTINS: [&[u8]; 14] = [b"help", b"pwd", b"cd", b"uptime", b"free", b"sync", b"write", b"append", b"run", b"exit", b"quit", b"ejecter", b"lang", b"langue"];

/// Commands that change the file system and so get write access to the working directory and the root.
const WRITERS: [&[u8]; 7] = [b"cp", b"mv", b"rm", b"mkdir", b"tee", b"zip", b"unzip"];

/// Runs a builtin; the status, and false for `exit`.
fn builtin(session: &mut Session, args: &[&[u8]]) -> (i64, bool) {
    let rest = args.get(1).copied().unwrap_or(b"");
    let mut status = 0;
    match args[0] {
        b"help" => help(locale::language()),
        b"lang" | b"langue" => status = language_command(session, args),
        b"pwd" => {
            out(&session.cwd_path[..session.cwd_len]);
            out(b"\n");
        }
        b"cd" => {
            let dir = session.open(rest, open::READ | open::WRITE | open::EXEC | open::DIR);
            let dir = if dir < 0 { session.open(rest, open::READ | open::DIR) } else { dir };
            if dir < 0 {
                error(dir);
                status = 1;
            } else {
                if session.cwd != session.root {
                    cap_close(session.cwd);
                }
                session.cwd = dir as u64;
                // keep a printable path (absolute paths replace it, relative ones extend it; `..` is not supported by the file system)
                if rest.first() == Some(&b'/') {
                    session.cwd_len = rest.len().min(127);
                    session.cwd_path[..session.cwd_len].copy_from_slice(&rest[..session.cwd_len]);
                } else if !rest.is_empty() {
                    let mut at = session.cwd_len;
                    if at > 1 && at < 127 {
                        session.cwd_path[at] = b'/';
                        at += 1;
                    }
                    let take = rest.len().min(127 - at);
                    session.cwd_path[at..at + take].copy_from_slice(&rest[..take]);
                    session.cwd_len = at + take;
                }
            }
        }
        b"write" => put(session, args, false),
        b"append" => put(session, args, true),
        b"uptime" => {
            out_number(clock_ticks() as u64 / 100);
            out(b" s\n");
        }
        b"free" => {
            let mut info = [0u64; 8];
            if sysinfo(&mut info) == 0 {
                for (label, value) in [(&b"free_frames "[..], info[0]), (b"threads ", info[2]), (b"processes ", info[3]), (b"pipes ", info[4]), (b"sockets ", info[5]), (b"nodes ", info[6])] {
                    out(label);
                    out_number(value);
                    out(b"\n");
                }
            }
        }
        b"ejecter" => {
            if args != [b"ejecter".as_slice(), b"@volume"] {
                out_message(b"usage: ejecter @volume\n");
                status = 2;
            } else if let Some(fd) = session.volume {
                let result = libivoire::eject_volume(fd);
                if result == 0 {
                    cap_close(fd);
                    session.volume = None;
                    out_message(b"volume ejected\n");
                } else {
                    error(result);
                    status = 1;
                }
            } else {
                out_message(b"laboratory volume unavailable\n");
                status = 1;
            }
        }
        b"sync" => {
            let generation = fsync(session.root);
            if generation < 0 {
                error(generation);
                status = 1;
            } else {
                out_message(b"synced generation ");
                out_number(generation as u64);
                out(b"\n");
            }
        }
        b"run" => {
            if appversion::is_selector(rest) {
                let mut path = [0u8; appversion::PATH_MAX];
                if let Some(path) = appversion::resolve(rest, &mut path).filter(|_| args.len() == 2) {
                    status = run(session, path, None);
                } else {
                    message(b"run", b"usage: run <name>@<exact version>");
                    status = 2;
                }
            } else {
                // Preserve the original builtin status for explicit paths.
                if args.get(2)==Some(&b"--lib".as_slice()) {
                    if args.len()==4 {status=run(session,rest,Some(args[3]));}
                    else{message(b"run",b"usage: run /app.ivo --lib /module.ivlib");status=2;}
                }else{run(session, rest, None);}
            }
        }
        _ => return (0, false), // exit, quit
    }
    (status, true)
}

// -------------------------------------------------------------------------------------------------------- executor

const ARGS_MAX: usize = libivoire::argv::ARGS_MAX;
const NAME_BUF: usize = 192;
const MAX_WORDS: usize = shparse::MAX_ARGS;
const MAX_REDIRECTIONS: usize = 8;

/// One stage with its words expanded: the argument block ready to be sent (every word followed by a NUL), and the targets of
/// its redirections.
struct Prepared {
    block: [u8; ARGS_MAX],
    block_len: usize,
    argc: usize,
    names: [u8; NAME_BUF],
    names_len: usize,
    /// (kind, start, end) of every redirection target in `names`.
    redirs: [(RedirKind, usize, usize); shparse::MAX_REDIRS],
    redirc: usize,
}

impl Prepared {
    const EMPTY: Prepared = Prepared {
        block: [0; ARGS_MAX],
        block_len: 0,
        argc: 0,
        names: [0; NAME_BUF],
        names_len: 0,
        redirs: [(RedirKind::In, 0, 0); shparse::MAX_REDIRS],
        redirc: 0,
    };

    fn words<'a>(&'a self, into: &mut [&'a [u8]; MAX_WORDS]) -> usize {
        let mut count = 0;
        if let Some(argv) = libivoire::argv::Argv::new(&self.block[..self.block_len]) {
            for word in argv {
                if count == MAX_WORDS {
                    break; // cannot happen: the parser allows MAX_ARGS words
                }
                into[count] = word;
                count += 1;
            }
        }
        count
    }
}

fn expansion_error(error: shparse::ExpandError, what: &'static [u8]) -> &'static [u8] {
    match error {
        shparse::ExpandError::TooLong => what,
        shparse::ExpandError::BadSubstitution => b"bad substitution",
    }
}

fn expand_stage(session: &Session, line: &[u8], stage: &shparse::Stage, prepared: &mut Prepared) -> Result<(), &'static [u8]> {
    for word in stage.args() {
        let room = &mut prepared.block[prepared.block_len..ARGS_MAX - 1];
        let len = shparse::expand(word.raw(line), &session.vars, session.status, room).map_err(|e| expansion_error(e, b"word too long"))?;
        prepared.block[prepared.block_len + len] = 0;
        prepared.block_len += len + 1;
        prepared.argc += 1;
    }
    for redirection in stage.redirs() {
        let room = &mut prepared.names[prepared.names_len..];
        let len = shparse::expand(redirection.target.raw(line), &session.vars, session.status, room).map_err(|e| expansion_error(e, b"file name too long"))?;
        if len == 0 {
            return Err(b"empty file name");
        }
        prepared.redirs[prepared.redirc] = (redirection.kind, prepared.names_len, prepared.names_len + len);
        prepared.redirc += 1;
        prepared.names_len += len;
    }
    Ok(())
}

/// Closes a capability held in an array slot and marks it empty (0 is never a valid handle).
fn drop_cap(slot: &mut u64) {
    if *slot != 0 {
        cap_close(*slot);
        *slot = 0;
    }
}

/// Closes every capability a pipeline still holds (the ones already handed over are 0).
fn release_all(files: &mut [[u64; shparse::MAX_REDIRS]; shparse::MAX_STAGES], pipes: &mut [[u64; 2]; shparse::MAX_STAGES], arguments: &mut [[u64; 2]; shparse::MAX_STAGES], empty: &mut [u64; 2]) {
    files.iter_mut().for_each(|row| row.iter_mut().for_each(drop_cap));
    pipes.iter_mut().for_each(|row| row.iter_mut().for_each(drop_cap));
    arguments.iter_mut().for_each(|row| row.iter_mut().for_each(drop_cap));
    empty.iter_mut().for_each(drop_cap);
}

/// What the shell does with the status of a finished stage: a normal exit code is kept, anything else (killed, faulted) is 137.
fn normal_status(raw: i64) -> i64 {
    if (0..=255).contains(&raw) { raw } else { 137 }
}

enum Flow {
    Go,
    Exit,
}

fn run_pipeline(session: &mut Session, line: &[u8], pipeline: &Pipeline) -> Flow {
    let stages = pipeline.stages();
    let mut prepared = [Prepared::EMPTY; shparse::MAX_STAGES];
    // 1. expand every word; nothing has run yet, so an error here costs nothing
    for (k, stage) in stages.iter().enumerate() {
        if let Err(what) = expand_stage(session, line, stage, &mut prepared[k]) {
            message(b"sh", what);
            session.status = 1;
            return Flow::Go;
        }
    }
    // 2. assignments and builtins: only alone on the line
    if stages.len() == 1 {
        let mut words = [&b""[..]; MAX_WORDS];
        let count = prepared[0].words(&mut words);
        if count == 1 && stages[0].redirc == 0 && stages[0].argc == 1 {
            if let Some((name, value)) = shparse::split_assignment(stages[0].args()[0].raw(line)) {
                let mut buffer = [0u8; shparse::VALUE_MAX + 1];
                let status = match shparse::expand(value, &session.vars, session.status, &mut buffer) {
                    Ok(len) => match session.vars.set(name, &buffer[..len]) {
                        Ok(()) => 0,
                        Err(_) => {
                            message(b"sh", b"cannot set the variable (name or value too long, or too many variables)");
                            1
                        }
                    },
                    Err(e) => {
                        message(b"sh", expansion_error(e, b"value too long"));
                        1
                    }
                };
                session.status = status;
                return Flow::Go;
            }
        }
        if count > 0 && BUILTINS.contains(&words[0]) {
            if prepared[0].redirc > 0 {
                message(words[0], b"a builtin cannot be redirected");
                session.status = 1;
                return Flow::Go;
            }
            let (status, keep) = builtin(session, &words[..count]);
            session.status = status;
            return if keep { Flow::Go } else { Flow::Exit };
        }
    }
    // 3. commands: each must be a program, none may be a builtin or empty
    for k in 0..stages.len() {
        let mut words = [&b""[..]; MAX_WORDS];
        let count = prepared[k].words(&mut words);
        if count == 0 {
            message(b"sh", b"a command is missing before the redirection");
            session.status = 1;
            return Flow::Go;
        }
        if BUILTINS.contains(&words[0]) {
            message(words[0], b"a builtin cannot be piped");
            session.status = 1;
            return Flow::Go;
        }
        let probe = open_program(session, words[0]);
        if probe < 0 {
            message(words[0], if probe == -2 { b"command not found" } else { b"cannot run" });
            session.status = if probe == -2 { 127 } else { 126 };
            return Flow::Go;
        }
        cap_close(probe as u64);
    }
    // 4. open every redirection before anything starts: `cmd > /nowhere/x` runs nothing
    let mut files = [[0u64; shparse::MAX_REDIRS]; shparse::MAX_STAGES];
    let mut total = 0;
    for p in &prepared[..stages.len()] {
        total += p.redirc;
    }
    if total > MAX_REDIRECTIONS {
        message(b"sh", b"too many redirections");
        session.status = 1;
        return Flow::Go;
    }
    for (k, p) in prepared[..stages.len()].iter().enumerate() {
        for r in 0..p.redirc {
            let (kind, start, end) = p.redirs[r];
            let path = &p.names[start..end];
            let flags = match kind {
                RedirKind::In => open::READ,
                RedirKind::Out => open::CREATE | open::TRUNC | open::WRITE,
                RedirKind::Append => open::CREATE | open::WRITE | open::APPEND,
            } | open::STREAM;
            let file = session.open(path, flags);
            if file < 0 {
                message(path, if file == -2 { b"no such file or directory" } else if file == -21 { b"is a directory" } else { b"cannot open" });
                for row in files.iter_mut() {
                    row.iter_mut().for_each(drop_cap);
                }
                session.status = 1;
                return Flow::Go;
            }
            files[k][r] = file as u64;
        }
    }
    // 5. every pipe the pipeline needs, before anything starts, so that running out of pipes costs nothing: the ones between the
    // stages, one per stage that carries its arguments (filled now, so the write end is closed at once), and an empty input
    // for a first stage that has no `< file`
    let mut pipes = [[0u64; 2]; shparse::MAX_STAGES];
    let mut arguments = [[0u64; 2]; shparse::MAX_STAGES];
    let mut empty = [0u64; 2];
    let mut ready = true;
    for k in 0..stages.len() {
        ready &= k + 1 == stages.len() || pipe(&mut pipes[k]) == 0;
        ready &= pipe(&mut arguments[k]) == 0 && write_all(arguments[k][1], &prepared[k].block[..prepared[k].block_len]);
        drop_cap(&mut arguments[k][1]);
        if !ready {
            break;
        }
    }
    let reads_input = prepared[0].redirs[..prepared[0].redirc].iter().any(|r| r.0 == RedirKind::In);
    if ready && !reads_input {
        ready = pipe(&mut empty) == 0;
        drop_cap(&mut empty[1]);
    }
    if !ready {
        message(b"sh", b"cannot create a pipe");
        release_all(&mut files, &mut pipes, &mut arguments, &mut empty);
        session.status = 1;
        return Flow::Go;
    }
    // 6. start the stages in order, closing the shell's copies as soon as the stage that needs them holds its own
    let socket = initial_handle(SOCKET);
    let mut children = [0u64; shparse::MAX_STAGES];
    let mut started = 0;
    let mut failed = false;
    for k in 0..stages.len() {
        let mut words = [&b""[..]; MAX_WORDS];
        prepared[k].words(&mut words);
        let program = open_program(session, words[0]);
        let spawned = if program < 0 {
            -1
        } else {
            let mut stdin = if k == 0 { (empty[0], rights::READ) } else { (pipes[k - 1][0], rights::READ) };
            let mut stdout = if k + 1 < stages.len() { (pipes[k][1], rights::WRITE) } else { (socket, rights::WRITE) };
            for r in 0..prepared[k].redirc {
                match prepared[k].redirs[r].0 {
                    RedirKind::In => stdin = (files[k][r], rights::READ),
                    _ => stdout = (files[k][r], rights::WRITE),
                }
            }
            // Directories are read-only for a command, except the few that create or remove names.
            let dir_rights = if WRITERS.contains(&words[0]) { rights::READ | rights::WRITE | rights::DUP } else { rights::READ | rights::DUP };
            // The native MCP server can create one child under CWD. Its root capability stays read-only.
            let cwd_rights = if matches!(words[0], b"mcp" | b"/bin/mcp") { dir_rights | rights::WRITE } else { dir_rights };
            let caps = [stdin, stdout, (socket, rights::WRITE), (arguments[k][0], rights::READ), (session.cwd, cwd_rights), (session.root, dir_rights)];
            if let Some(volume) = session.volume.filter(|_| words[..3] == [b"lire".as_slice(), b"--volume", b"@volume"]) {
                libivoire::spawn(session.spawner, libivoire::program::LIRE,
                    &[caps[0], caps[1], caps[2], caps[3], caps[4], caps[5], (volume, rights::READ)])
            } else if let Some(volume) = session.volume.filter(|_| words[0] == b"exporter") {
                let writable = libivoire::volume_service_rights(volume) & rights::WRITE;
                if writable != 0 {
                    libivoire::spawn(session.spawner, libivoire::program::EXPORTER,
                        &[caps[0], caps[1], caps[2], caps[3], caps[4], caps[5], (volume, rights::READ | rights::WRITE)])
                } else {
                    spawn_file(session.spawner, program as u64, &caps)
                }
            } else {
                spawn_file(session.spawner, program as u64, &caps)
            }
        };
        if program >= 0 {
            cap_close(program as u64);
        }
        // what this stage was given is now its own: the shell lets go of its copies (this is what makes end of file reach the readers)
        drop_cap(&mut arguments[k][0]);
        files[k].iter_mut().for_each(drop_cap);
        if k + 1 < stages.len() {
            drop_cap(&mut pipes[k][1]);
        }
        if k > 0 {
            drop_cap(&mut pipes[k - 1][0]);
        }
        if k == 0 {
            drop_cap(&mut empty[0]);
        }
        if spawned < 0 {
            message(words[0], if program < 0 { b"cannot run" } else { b"cannot start (too many processes or out of memory)" });
            failed = true;
            break;
        }
        children[k] = spawned as u64;
        started += 1;
    }
    if failed {
        // nobody must be left running with a half pipeline: let go of everything not yet handed over, kill what started, then
        // wait for it below
        release_all(&mut files, &mut pipes, &mut arguments, &mut empty);
        for child in children[..started].iter_mut() {
            kill(*child);
        }
    }
    // 7. wait for every stage (not only the last: no zombie, no output after the prompt); the status is the last one's
    let mut last = 0;
    for k in 0..started {
        let mut raw = 0i64;
        if wait(children[k], &mut raw) == 0 {
            last = normal_status(raw);
        }
        drop_cap(&mut children[k]);
    }
    session.status = if failed { 1 } else { last };
    Flow::Go
}

/// A program by name: with a `/` it is a path, otherwise `/bin/<name>`. A capability to run it, or `-errno`.
fn open_program(session: &Session, name: &[u8]) -> i64 {
    if name.is_empty() {
        return -2;
    }
    if name.contains(&b'/') {
        return session.open(name, open::READ | open::EXEC);
    }
    let mut path = [0u8; 4 + 64];
    if name.len() > 64 {
        return -2;
    }
    path[..4].copy_from_slice(b"bin/");
    path[4..4 + name.len()].copy_from_slice(name);
    openat(session.root, &path[..4 + name.len()], open::READ | open::EXEC)
}

fn execute(session: &mut Session, line: &[u8]) -> bool {
    if let Err(error) = shparse::validate(line) {
        message(b"sh", match error {
            shparse::ParseError::Syntax => b"syntax error",
            shparse::ParseError::UnterminatedQuote => b"unterminated quote",
            shparse::ParseError::TooMany => b"too many words, stages, redirections or characters",
        });
        session.status = 2;
        return true;
    }
    let mut at = 0;
    let mut run_next = true;
    while let Ok(Some((pipeline, next))) = shparse::next_pipeline(line, at) {
        at = next;
        if run_next && matches!(run_pipeline(session, line, &pipeline), Flow::Exit) {
            return false;
        }
        run_next = match pipeline.next {
            Connector::End | Connector::Seq => true,
            Connector::And => session.status == 0,
            Connector::Or => session.status != 0,
        };
    }
    true
}

fn authenticated(lines: &mut Input) -> bool {
    let mut line = [0u8; LINE_MAX];
    for _ in 0..3 {
        out_message(b"password: ");
        let Some(len) = session_line(lines, &mut line) else { return false };
        let given = &line[..len];
        // compare every byte whatever the answer (the length too): no early exit on the first difference
        let mut difference = given.len() ^ PASSWORD.len();
        for (i, &expected) in PASSWORD.iter().enumerate() {
            difference |= usize::from(given.get(i).copied().unwrap_or(0) ^ expected);
        }
        if difference == 0 {
            return true;
        }
        out_message(b"denied\n");
    }
    false
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut lines: Input = Lines::new(read_socket);
    if !authenticated(&mut lines) {
        libivoire::exit(1);
    }
    out_message(b"ivoire shell (not secure: clear text, one shared account). Type help.\n");
    let root = initial_handle(1);
    let mut session = Session { root, cwd: root, spawner: initial_handle(2), volume: libivoire::initial_volume(3), cwd_path: [0; 128], cwd_len: 1, vars: Vars::new(), status: 0 };
    session.cwd_path[0] = b'/';
    let mut line = [0u8; LINE_MAX];
    loop {
        out(session.cwd_path.get(..session.cwd_len).unwrap_or(b"/"));
        out(b"$ ");
        let Some(len) = session_line(&mut lines, &mut line) else { libivoire::exit(0) };
        if !execute(&mut session, &line[..len]) {
            out_message(b"bye\n");
            libivoire::exit(0);
        }
    }
}
