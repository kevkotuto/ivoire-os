//! The standard commands through the stdio convention of lot 13c (stdin, stdout, stderr, args, cwd, root as capabilities 0..5).
//! Capabilities of this program: 0 = Console, 1 = Spawner, 2 = the root directory. Exit code = number of the first failed check.
#![no_std]
#![no_main]

use libivoire::argv::{encode, ARGS_MAX};
use libivoire::{cap_close, cap_dup, initial_handle, open, openat, pipe, read, rights, spawn_file, unlink, wait, write_all};

const KEEP: usize = 600;

struct Run {
    status: i64,
    out_len: usize,
    out: [u8; KEEP],
    err_len: usize,
    err: [u8; KEEP],
}

impl Run {
    fn out(&self) -> &[u8] {
        &self.out[..self.out_len.min(KEEP)]
    }
    fn err(&self) -> &[u8] {
        &self.err[..self.err_len.min(KEEP)]
    }
}

/// Reads a pipe to its end: total length, and the first `KEEP` bytes.
fn drain(handle: u64, keep: &mut [u8; KEEP]) -> usize {
    let mut total = 0;
    let mut buffer = [0u8; 200];
    loop {
        let got = read(handle, &mut buffer);
        if got <= 0 {
            return total;
        }
        let got = got as usize;
        for (i, &b) in buffer[..got].iter().enumerate() {
            if total + i < KEEP {
                keep[total + i] = b;
            }
        }
        total += got;
    }
}

fn run(tool: &[u8], args: &[&[u8]], stdin: u64) -> Run {
    run_in(tool, args, stdin, b"")
}

/// Runs `/bin/<tool>` with `args` (the tool's name is added as word 0) and `stdin` (`0` = an empty input), in the working
/// directory `dir` (empty = the root).
fn run_in(tool: &[u8], args: &[&[u8]], stdin: u64, dir: &[u8]) -> Run {
    run_full(tool, args, stdin, dir, false)
}

/// `bad_args`: the argument capability is the write end of a pipe, so reading the arguments fails (instead of returning them).
fn run_full(tool: &[u8], args: &[&[u8]], stdin: u64, dir: &[u8], bad_args: bool) -> Run {
    let (spawner, root) = (initial_handle(1), initial_handle(2));
    let mut words = [&b""[..]; 12];
    words[0] = tool;
    for (i, a) in args.iter().enumerate() {
        words[i + 1] = a;
    }
    let mut block = [0u8; ARGS_MAX];
    let Ok(len) = encode(&words[..args.len() + 1], &mut block) else { libivoire::exit(120) };
    let (mut args_pipe, mut out_pipe, mut err_pipe, mut empty) = ([0u64; 2], [0u64; 2], [0u64; 2], [0u64; 2]);
    if pipe(&mut args_pipe) != 0 || pipe(&mut out_pipe) != 0 || pipe(&mut err_pipe) != 0 {
        libivoire::exit(121);
    }
    if !write_all(args_pipe[1], &block[..len]) {
        libivoire::exit(122);
    }
    cap_close(args_pipe[1]);
    let (args_cap, args_rights) = if bad_args { (err_pipe[1], rights::WRITE) } else { (args_pipe[0], rights::READ) };
    let input = if stdin == 0 {
        if pipe(&mut empty) != 0 {
            libivoire::exit(123);
        }
        cap_close(empty[1]);
        empty[0]
    } else {
        stdin
    };
    let mut path = [0u8; 16];
    path[..4].copy_from_slice(b"bin/");
    path[4..4 + tool.len()].copy_from_slice(tool);
    let file = openat(root, &path[..4 + tool.len()], open::READ | open::EXEC);
    if file < 0 {
        libivoire::exit(124);
    }
    let read_only = rights::READ;
    let cwd = if dir.is_empty() { cap_dup(root, read_only | rights::DUP) } else { openat(root, dir, open::READ | open::DIR) };
    if cwd < 0 {
        libivoire::exit(129);
    }
    let child = spawn_file(
        spawner,
        file as u64,
        &[(input, rights::READ), (out_pipe[1], rights::WRITE), (err_pipe[1], rights::WRITE), (args_cap, args_rights), (cwd as u64, read_only | rights::DUP), (root, read_only | rights::DUP)],
    );
    if child < 0 {
        libivoire::exit(125);
    }
    for handle in [out_pipe[1], err_pipe[1], args_pipe[0], file as u64, cwd as u64] {
        cap_close(handle);
    }
    if stdin == 0 {
        cap_close(input);
    }
    let mut result = Run { status: -1, out_len: 0, out: [0; KEEP], err_len: 0, err: [0; KEEP] };
    result.out_len = drain(out_pipe[0], &mut result.out);
    result.err_len = drain(err_pipe[0], &mut result.err);
    cap_close(out_pipe[0]);
    cap_close(err_pipe[0]);
    if wait(child as u64, &mut result.status) != 0 {
        libivoire::exit(126);
    }
    cap_close(child as u64);
    result
}

fn make(path: &[u8], content: &[u8]) {
    let root = initial_handle(2);
    let file = openat(root, path, open::CREATE | open::TRUNC | open::WRITE | open::STREAM);
    if file < 0 || !write_all(file as u64, content) {
        libivoire::exit(127);
    }
    cap_close(file as u64);
}

/// A file of `lines` copies of "the quick brown fox\n" (20 bytes each).
fn make_big(path: &[u8], lines: usize) {
    let root = initial_handle(2);
    let file = openat(root, path, open::CREATE | open::TRUNC | open::WRITE | open::STREAM);
    if file < 0 {
        libivoire::exit(127);
    }
    for _ in 0..lines {
        if !write_all(file as u64, b"the quick brown fox\n") {
            libivoire::exit(127);
        }
    }
    cap_close(file as u64);
}

fn stream(path: &[u8]) -> u64 {
    let file = openat(initial_handle(2), path, open::READ | open::STREAM);
    if file < 0 {
        libivoire::exit(128);
    }
    file as u64
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut step = 0;
    macro_rules! ck {
        ($condition:expr) => {{
            step += 1;
            if !$condition {
                libivoire::exit(step)
            }
        }};
    }
    // arguments that cannot be read are an error (exit 2), never "no arguments": `cat secret` must not turn into a bare `cat`
    let r = run_full(b"cat", &[b"tmp/nothing"], 0, b"", true);
    ck!(r.status == 2 && r.out_len == 0);
    // ---- true, false, status
    ck!(run(b"true", &[], 0).status == 0);
    ck!(run(b"false", &[], 0).status == 1);
    ck!(run(b"status", &[b"7"], 0).status == 7);
    ck!(run(b"status", &[b"255"], 0).status == 255);
    ck!(run(b"status", &[b"256"], 0).status == 2 && run(b"status", &[], 0).status == 2 && run(b"status", &[b"x"], 0).status == 2);
    // ---- echo
    let r = run(b"echo", &[b"hello", b"world"], 0);
    ck!(r.status == 0 && r.out() == b"hello world\n" && r.err_len == 0);
    ck!(run(b"echo", &[], 0).out() == b"\n");
    ck!(run(b"echo", &[b"-n", b"a", b"b"], 0).out() == b"a b");
    ck!(run(b"echo", &[b"-n"], 0).out_len == 0);
    ck!(run(b"echo", &[b"a", b"-n"], 0).out() == b"a -n\n"); // only leading -n are options
    ck!(run(b"echo", &[b"", b"x"], 0).out() == b" x\n"); // an empty word is an argument
    ck!(run(b"echo", &[b"a b", b"c"], 0).out() == b"a b c\n");
    // ---- cat
    make(b"tmp/t_a", b"alpha\nbeta");
    make(b"tmp/t_b", b"gamma\n");
    ck!(run(b"cat", &[b"tmp/t_a"], 0).out() == b"alpha\nbeta");
    ck!(run(b"cat", &[b"/tmp/t_a"], 0).out() == b"alpha\nbeta"); // absolute: from the root
    ck!(run(b"cat", &[b"tmp/t_a", b"tmp/t_b"], 0).out() == b"alpha\nbetagamma\n");
    let r = run(b"cat", &[b"tmp/nothing"], 0);
    ck!(r.status == 1 && r.out_len == 0 && r.err() == b"tmp/nothing: no such file or directory\n");
    let r = run(b"cat", &[b"tmp/nothing", b"tmp/t_b"], 0);
    ck!(r.status == 1 && r.out() == b"gamma\n"); // the others are still copied
    let r = run(b"cat", &[b"tmp"], 0);
    ck!(r.status == 1 && r.err() == b"tmp: is a directory\n");
    // the working directory: relative names are looked up there, names with a leading slash from the root
    ck!(run_in(b"cat", &[b"t_a"], 0, b"tmp").out() == b"alpha\nbeta");
    ck!(run_in(b"cat", &[b"/tmp/t_a"], 0, b"tmp").out() == b"alpha\nbeta");
    ck!(run_in(b"cat", &[b"tmp/t_a"], 0, b"tmp").status == 1); // there is no tmp/tmp
    ck!(run(b"cat", &[b"t_a"], 0).status == 1); // from the root there is no t_a
    let input = stream(b"tmp/t_b");
    ck!(run(b"cat", &[], input).out() == b"gamma\n");
    cap_close(input);
    let input = stream(b"tmp/t_b");
    ck!(run(b"cat", &[b"tmp/t_a", b"-", b"tmp/t_a"], input).out() == b"alpha\nbetagamma\nalpha\nbeta");
    cap_close(input);
    ck!(run(b"cat", &[], 0).out_len == 0); // an empty input
    make_big(b"tmp/big", 10_000); // 200000 bytes, through 256-byte reads and a 4096-byte pipe
    let r = run(b"cat", &[b"tmp/big"], 0);
    ck!(r.status == 0 && r.out_len == 200_000 && r.out().starts_with(b"the quick brown fox\nthe quick"));
    let input = stream(b"tmp/big");
    let r = run(b"cat", &[], input);
    ck!(r.out_len == 200_000);
    cap_close(input);
    // ---- wc
    make(b"tmp/t_wc", b"one two\nthree\n");
    let input = stream(b"tmp/t_wc");
    ck!(run(b"wc", &[], input).out() == b"2 3 14\n");
    cap_close(input);
    ck!(run(b"wc", &[], 0).out() == b"0 0 0\n");
    ck!(run(b"wc", &[b"-l", b"tmp/t_wc"], 0).out() == b"2 tmp/t_wc\n");
    ck!(run(b"wc", &[b"-c", b"tmp/t_wc"], 0).out() == b"14 tmp/t_wc\n");
    ck!(run(b"wc", &[b"-w", b"-l", b"tmp/t_wc"], 0).out() == b"2 3 tmp/t_wc\n"); // always lines, words, bytes order
    ck!(run(b"wc", &[b"tmp/t_wc", b"tmp/t_b"], 0).out() == b"2 3 14 tmp/t_wc\n1 1 6 tmp/t_b\n3 4 20 total\n");
    let r = run(b"wc", &[b"tmp/nothing"], 0);
    ck!(r.status == 1 && r.out_len == 0 && r.err() == b"tmp/nothing: no such file or directory\n");
    ck!(run(b"wc", &[b"tmp/big"], 0).out() == b"10000 40000 200000 tmp/big\n");
    let input = stream(b"tmp/t_wc");
    ck!(run(b"wc", &[b"-"], input).out() == b"2 3 14 -\n"); // `-` is the input, as for cat
    cap_close(input);
    let r = run(b"cat", &[b"/"], 0);
    ck!(r.status == 1 && r.err() == b"/: is a directory\n");
    ck!(run(b"sleep", &[b"0"], 0).status == 0 && run(b"sleep", &[b"x"], 0).status == 2 && run(b"sleep", &[b"3601"], 0).status == 2 && run(b"sleep", &[], 0).status == 2);
    let input = stream(b"tmp/big");
    ck!(run(b"wc", &[b"-c"], input).out() == b"200000\n");
    cap_close(input);
    // ---- grep
    make(b"tmp/t_g", b"apple\nbanana\ncherry\napple pie");
    ck!(run(b"grep", &[b"apple", b"tmp/t_g"], 0).out() == b"apple\napple pie\n"); // the last line gets its newline
    let r = run(b"grep", &[b"zzz", b"tmp/t_g"], 0);
    ck!(r.status == 1 && r.out_len == 0);
    ck!(run(b"grep", &[b"apple", b"tmp/t_g"], 0).status == 0);
    ck!(run(b"grep", &[b"-v", b"apple", b"tmp/t_g"], 0).out() == b"banana\ncherry\n");
    ck!(run(b"grep", &[b"-c", b"apple", b"tmp/t_g"], 0).out() == b"2\n");
    ck!(run(b"grep", &[b"-c", b"-v", b"apple", b"tmp/t_g"], 0).out() == b"2\n");
    let r = run(b"grep", &[b"-c", b"zzz", b"tmp/t_g"], 0);
    ck!(r.out() == b"0\n" && r.status == 1);
    ck!(run(b"grep", &[b"an", b"tmp/t_g", b"tmp/t_a"], 0).out() == b"tmp/t_g:banana\n");
    ck!(run(b"grep", &[b"a", b"tmp/t_a", b"tmp/t_b"], 0).out() == b"tmp/t_a:alpha\ntmp/t_a:beta\ntmp/t_b:gamma\n");
    ck!(run(b"grep", &[b"-c", b"a", b"tmp/t_a", b"tmp/t_b"], 0).out() == b"tmp/t_a:2\ntmp/t_b:1\n");
    let input = stream(b"tmp/t_g");
    ck!(run(b"grep", &[b"err"], input).out() == b"cherry\n");
    cap_close(input);
    ck!(run(b"grep", &[b"a.c"], 0).status == 1); // no regular expressions
    make(b"tmp/t_re", b"abc\na.c\n");
    ck!(run(b"grep", &[b"a.c", b"tmp/t_re"], 0).out() == b"a.c\n");
    ck!(run(b"grep", &[b""], 0).status == 1); // empty input: nothing selected
    let r = run(b"grep", &[b"-i", b"apple", b"tmp/t_g"], 0);
    ck!(r.status == 2 && r.out_len == 0 && r.err().starts_with(b"-i: unknown option")); // not taken for the pattern
    ck!(run(b"grep", &[b"--", b"-v", b"tmp/t_g"], 0).status == 1 && run(b"grep", &[b"-c", b"--", b"apple", b"tmp/t_g"], 0).out() == b"2\n");
    let r = run(b"grep", &[], 0);
    ck!(r.status == 2 && r.err_len > 0);
    let r = run(b"grep", &[b"x", b"tmp/nothing"], 0);
    ck!(r.status == 2 && r.err() == b"tmp/nothing: no such file or directory\n");
    let r = run(b"grep", &[b"apple", b"tmp/nothing", b"tmp/t_g"], 0);
    ck!(r.status == 2 && r.out() == b"tmp/t_g:apple\ntmp/t_g:apple pie\n"); // an error wins over the selected lines, which are shown
    let long = [b'x'; 1100];
    make(b"tmp/t_long", &long);
    let r = run(b"grep", &[b"x", b"tmp/t_long"], 0);
    ck!(r.status == 2 && r.err() == b"tmp/t_long: line too long\n");
    ck!(run(b"grep", &[b"zzz", b"tmp/big"], 0).status == 1);
    let r = run(b"grep", &[b"-c", b"quick", b"tmp/big"], 0);
    ck!(r.out() == b"10000\n");
    // leave the tree as it was found
    for name in [&b"tmp/t_a"[..], b"tmp/t_b", b"tmp/t_wc", b"tmp/t_g", b"tmp/t_re", b"tmp/t_long", b"tmp/big"] {
        ck!(unlink(initial_handle(2), name) == 0);
    }
    libivoire::exit(0)
}
