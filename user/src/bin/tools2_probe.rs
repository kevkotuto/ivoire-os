//! The second set of standard commands (`head tail sort uniq cut tr tee cp mv rm mkdir stat`) through the stdio convention of lot 13c.
//! Capabilities of this program: 0 = Console, 1 = Spawner, 2 = the root directory. Exit code = number of the first failed check.
//! The commands that change the tree are started with a working directory and a root that allow writing (the shell today starts
//! commands with read-only ones: the last checks run them that way and expect "permission denied").
#![no_std]
#![no_main]

use core::sync::atomic::{AtomicI32, Ordering};

use libivoire::argv::{encode, ARGS_MAX};
use libivoire::{cap_close, cap_dup, fstat, ftruncate, initial_handle, open, openat, pipe, pread, read, rights, spawn_file, unlink, wait, write_all};

const KEEP: usize = 1200;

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

/// `run` with a working directory and root that allow writing.
fn run(tool: &[u8], args: &[&[u8]], stdin: u64) -> Run {
    run_cfg(tool, args, stdin, b"", true)
}

fn run_in(tool: &[u8], args: &[&[u8]], stdin: u64, dir: &[u8]) -> Run {
    run_cfg(tool, args, stdin, dir, true)
}

/// The working directory and the root are read-only, as the shell hands them out.
fn run_ro(tool: &[u8], args: &[&[u8]], stdin: u64) -> Run {
    run_cfg(tool, args, stdin, b"", false)
}

/// Runs `/bin/<tool>` with `args` (the tool's name is added as word 0) and `stdin` (`0` = an empty input), in the working
/// directory `dir` (empty = the root).
#[inline(never)]
fn run_cfg(tool: &[u8], args: &[&[u8]], stdin: u64, dir: &[u8], writable: bool) -> Run {
    let (spawner, root) = (initial_handle(1), initial_handle(2));
    let mut words = [&b""[..]; 14];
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
    let given = if writable { rights::READ | rights::WRITE | rights::DUP } else { rights::READ | rights::DUP };
    let cwd = if dir.is_empty() {
        cap_dup(root, given)
    } else {
        openat(root, dir, open::DIR | open::READ | if writable { open::WRITE } else { 0 })
    };
    if cwd < 0 {
        libivoire::exit(129);
    }
    let child = spawn_file(
        spawner,
        file as u64,
        &[(input, rights::READ), (out_pipe[1], rights::WRITE), (err_pipe[1], rights::WRITE), (args_pipe[0], rights::READ), (cwd as u64, given), (root, given)],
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

/// A file of `lines` lines, each the decimal number `(i * mul) % modulus`.
fn make_numbers(path: &[u8], lines: u64, mul: u64, modulus: u64) {
    let root = initial_handle(2);
    let file = openat(root, path, open::CREATE | open::TRUNC | open::WRITE | open::STREAM);
    if file < 0 {
        libivoire::exit(127);
    }
    for i in 0..lines {
        let mut value = (i * mul) % modulus;
        let mut digits = [0u8; 21];
        let mut at = 20;
        loop {
            at -= 1;
            digits[at] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        digits[20] = b'\n';
        if !write_all(file as u64, &digits[at..]) {
            libivoire::exit(127);
        }
    }
    cap_close(file as u64);
}

/// A file of `lines` lines, each `width` copies of `letter`.
fn make_wide(path: &[u8], lines: usize, width: usize, letter: u8) {
    let root = initial_handle(2);
    let file = openat(root, path, open::CREATE | open::TRUNC | open::WRITE | open::STREAM);
    if file < 0 {
        libivoire::exit(127);
    }
    let row = [letter; 1100];
    for _ in 0..lines {
        if !write_all(file as u64, &row[..width]) || !write_all(file as u64, b"\n") {
            libivoire::exit(127);
        }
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

/// The size of a file or the number of entries of a directory, `None` if it does not exist.
fn size_of(path: &[u8]) -> Option<(u64, u64)> {
    let node = openat(initial_handle(2), path, open::READ);
    if node < 0 {
        return None;
    }
    let mut info = [0u64; 3];
    let ok = fstat(node as u64, &mut info) == 0;
    cap_close(node as u64);
    if ok { Some((info[0], info[1])) } else { None }
}

fn exists(path: &[u8]) -> bool {
    size_of(path).is_some()
}

/// Is the content of the file `path` exactly `expected` (at most 600 bytes)?
fn content_is(path: &[u8], expected: &[u8]) -> bool {
    let node = openat(initial_handle(2), path, open::READ);
    if node < 0 {
        return false;
    }
    let mut buffer = [0u8; 700];
    let got = pread(node as u64, &mut buffer, 0);
    let mut info = [0u64; 3];
    let sized = fstat(node as u64, &mut info) == 0 && info[1] == expected.len() as u64;
    cap_close(node as u64);
    sized && got >= 0 && &buffer[..got as usize] == expected
}

/// Do two files hold the same bytes?
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    let (x, y) = (openat(initial_handle(2), a, open::READ), openat(initial_handle(2), b, open::READ));
    let mut same = x >= 0 && y >= 0;
    let mut offset = 0;
    while same {
        let (mut left, mut right) = ([0u8; 200], [0u8; 200]);
        let (n, m) = (pread(x as u64, &mut left, offset), pread(y as u64, &mut right, offset));
        same = n == m && n >= 0 && left[..n as usize] == right[..m as usize];
        if n <= 0 {
            break;
        }
        offset += n as u64;
    }
    for handle in [x, y] {
        if handle >= 0 {
            cap_close(handle as u64);
        }
    }
    same
}

/// Grows files under `tmp/` until the file system has no room for one more byte; returns how many filler files exist.
fn fill_up() -> usize {
    let root = initial_handle(2);
    let names: [&[u8]; 6] = [b"tmp/fill0", b"tmp/fill1", b"tmp/fill2", b"tmp/fill3", b"tmp/fill4", b"tmp/fill5"];
    let mut used = 0;
    for name in names {
        let file = openat(root, name, open::CREATE | open::WRITE);
        if file < 0 {
            libivoire::exit(130);
        }
        used += 1;
        // grow by smaller and smaller steps until nothing more fits
        let mut size = 0u64;
        for step in [1u64 << 20, 1 << 16, 1 << 12, 1 << 8, 1 << 4, 1] {
            while ftruncate(file as u64, size + step) == 0 {
                size += step; // (a refused call leaves the file as it was)
            }
        }
        cap_close(file as u64);
        // a filler that stayed under the limit means the room is gone
        if size < 1 << 20 {
            break;
        }
    }
    used
}

fn empty_fillers(count: usize) {
    let root = initial_handle(2);
    let names: [&[u8]; 6] = [b"tmp/fill0", b"tmp/fill1", b"tmp/fill2", b"tmp/fill3", b"tmp/fill4", b"tmp/fill5"];
    for name in &names[..count] {
        if unlink(root, name) != 0 {
            libivoire::exit(132);
        }
    }
}

static STEP: AtomicI32 = AtomicI32::new(0);

macro_rules! ck {
    ($condition:expr) => {{
        let n = STEP.fetch_add(1, Ordering::Relaxed) + 1;
        if !$condition {
            libivoire::exit(n)
        }
    }};
}

fn root() -> u64 {
    initial_handle(2)
}

// Each group of checks is its own function: one big frame would hold every `Run` buffer at once and overflow the stack.
#[inline(never)]
fn setup() {
    make(b"tmp/t_h", b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n");
    make(b"tmp/t_a", b"alpha\nbeta");
    make(b"tmp/t_b", b"gamma\n");
    make_big(b"tmp/big", 10_000); // 200000 bytes
    make_wide(b"tmp/t_long", 1, 1100, b'x'); // a line the line reader refuses

}

#[inline(never)]
fn check_head() {
    let root = root();
    ck!(run(b"head", &[b"tmp/t_h"], 0).out() == b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n");
    ck!(run(b"head", &[b"tmp/t_h"], 0).status == 0);
    ck!(run(b"head", &[b"-n", b"3", b"tmp/t_h"], 0).out() == b"1\n2\n3\n");
    ck!(run(b"head", &[b"-n3", b"tmp/t_h"], 0).out() == b"1\n2\n3\n");
    let r = run(b"head", &[b"-n", b"0", b"tmp/t_h"], 0);
    ck!(r.status == 0 && r.out_len == 0);
    ck!(run(b"head", &[b"-n", b"20", b"tmp/t_h"], 0).out_len == 27); // fewer lines than asked: all of them
    ck!(run(b"head", &[b"-n", b"1", b"tmp/t_a"], 0).out() == b"alpha\n");
    ck!(run(b"head", &[b"-n", b"5", b"tmp/t_a"], 0).out() == b"alpha\nbeta\n"); // the last line gets its newline
    let input = stream(b"tmp/t_h");
    ck!(run(b"head", &[b"-n", b"2"], input).out() == b"1\n2\n");
    cap_close(input);
    let input = stream(b"tmp/t_b");
    ck!(run(b"head", &[b"-n", b"1", b"-"], input).out() == b"gamma\n");
    cap_close(input);
    ck!(run(b"head", &[], 0).out_len == 0);
    ck!(run(b"head", &[b"-n", b"1", b"tmp/t_a", b"tmp/t_b"], 0).out() == b"==> tmp/t_a <==\nalpha\n\n==> tmp/t_b <==\ngamma\n");
    let r = run(b"head", &[b"tmp/nothing"], 0);
    ck!(r.status == 1 && r.out_len == 0 && r.err() == b"tmp/nothing: no such file or directory\n");
    let r = run(b"head", &[b"-n", b"1", b"tmp/nothing", b"tmp/t_b"], 0);
    ck!(r.status == 1 && r.out() == b"==> tmp/t_b <==\ngamma\n"); // no blank line before the first header shown
    ck!(run(b"head", &[b"-n", b"x"], 0).status == 2 && run(b"head", &[b"-n"], 0).status == 2 && run(b"head", &[b"-n", b"-1"], 0).status == 2);
    ck!(run(b"head", &[b"-n", b"4294967296"], 0).status == 2); // too big for a count: refused, not wrapped
    let r = run(b"head", &[b"-x"], 0);
    ck!(r.status == 2 && r.err().starts_with(b"-x: unknown option"));
    let r = run(b"head", &[b"tmp/t_long"], 0);
    ck!(r.status == 2 && r.out_len == 0 && r.err() == b"tmp/t_long: line too long\n");
    let r = run(b"head", &[b"-n", b"3", b"tmp/big"], 0);
    ck!(r.out() == b"the quick brown fox\nthe quick brown fox\nthe quick brown fox\n");
    ck!(run(b"head", &[b"tmp"], 0).status == 1); // a directory

}

#[inline(never)]
fn check_tail() {
    let root = root();
    ck!(run(b"tail", &[b"tmp/t_h"], 0).out() == b"3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n");
    ck!(run(b"tail", &[b"-n", b"2", b"tmp/t_h"], 0).out() == b"11\n12\n");
    ck!(run(b"tail", &[b"-n2", b"tmp/t_h"], 0).out() == b"11\n12\n");
    ck!(run(b"tail", &[b"-n", b"0", b"tmp/t_h"], 0).out_len == 0);
    ck!(run(b"tail", &[b"-n", b"20", b"tmp/t_h"], 0).out_len == 27);
    ck!(run(b"tail", &[b"-n", b"1", b"tmp/t_a"], 0).out() == b"beta\n"); // the last line gets its newline
    let input = stream(b"tmp/t_h");
    ck!(run(b"tail", &[b"-n", b"1"], input).out() == b"12\n");
    cap_close(input);
    ck!(run(b"tail", &[b"-n", b"1", b"tmp/t_a", b"tmp/t_b"], 0).out() == b"==> tmp/t_a <==\nbeta\n\n==> tmp/t_b <==\ngamma\n");
    ck!(run(b"tail", &[b"-n", b"2", b"tmp/t_a", b"tmp/t_b"], 0).out() == b"==> tmp/t_a <==\nalpha\nbeta\n\n==> tmp/t_b <==\ngamma\n"); // each file has its own tail
    let r = run(b"tail", &[b"tmp/nothing"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/nothing: no such file or directory\n");
    ck!(run(b"tail", &[b"-n", b"x"], 0).status == 2 && run(b"tail", &[b"-n"], 0).status == 2);
    ck!(run(b"tail", &[b"-n", b"256", b"tmp/t_h"], 0).status == 0); // exactly the line limit
    let r = run(b"tail", &[b"-n", b"257", b"tmp/t_h"], 0);
    ck!(r.status == 2 && r.out_len == 0 && r.err() == b"tail: at most 256 lines can be kept (-n 256)\n");
    let r = run(b"tail", &[b"-n", b"256", b"tmp/big"], 0);
    ck!(r.status == 0 && r.out_len == 256 * 20); // 256 lines of 20 bytes out of 10000, through a 4096-byte pipe
    make_wide(b"tmp/t_wide", 20, 1000, b'w'); // 20 lines of 1000 bytes: 20000 bytes, over the 16384 that tail keeps
    let r = run(b"tail", &[b"-n", b"20", b"tmp/t_wide"], 0);
    ck!(r.status == 2 && r.out_len == 0 && r.err() == b"tmp/t_wide: the last lines do not fit in 16384 bytes\n");
    ck!(run(b"tail", &[b"-n", b"16", b"tmp/t_wide"], 0).out_len == 16 * 1001); // 16016 bytes fit
    ck!(run(b"tail", &[b"-n", b"17", b"tmp/t_wide"], 0).status == 2); // 17017 do not
    let r = run(b"tail", &[b"tmp/t_long"], 0);
    ck!(r.status == 2 && r.err() == b"tmp/t_long: line too long\n");
    ck!(run(b"tail", &[b"-n", b"1", b"tmp/t_long"], 0).out_len == 0);

}

#[inline(never)]
fn check_sort() {
    let root = root();
    make(b"tmp/t_s", b"pear\napple\nfig\napple\nbanana");
    ck!(run(b"sort", &[b"tmp/t_s"], 0).out() == b"apple\napple\nbanana\nfig\npear\n");
    ck!(run(b"sort", &[b"-r", b"tmp/t_s"], 0).out() == b"pear\nfig\nbanana\napple\napple\n");
    ck!(run(b"sort", &[b"-u", b"tmp/t_s"], 0).out() == b"apple\nbanana\nfig\npear\n");
    ck!(run(b"sort", &[b"-ru", b"tmp/t_s"], 0).out() == b"pear\nfig\nbanana\napple\n");
    ck!(run(b"sort", &[b"-u", b"-r", b"tmp/t_s"], 0).out() == b"pear\nfig\nbanana\napple\n");
    let input = stream(b"tmp/t_s");
    ck!(run(b"sort", &[], input).out() == b"apple\napple\nbanana\nfig\npear\n");
    cap_close(input);
    make(b"tmp/t_n", b"10\n9\n100\n-5\n  7\nx\n2abc\n");
    ck!(run(b"sort", &[b"-n", b"tmp/t_n"], 0).out() == b"-5\nx\n2abc\n  7\n9\n10\n100\n");
    ck!(run(b"sort", &[b"tmp/t_n"], 0).out() == b"  7\n-5\n10\n100\n2abc\n9\nx\n"); // without -n: bytes
    ck!(run(b"sort", &[b"-nr", b"tmp/t_n"], 0).out() == b"100\n10\n9\n  7\n2abc\nx\n-5\n");
    ck!(run(b"sort", &[b"tmp/t_s", b"tmp/t_b"], 0).out() == b"apple\napple\nbanana\nfig\ngamma\npear\n"); // several files are one input
    let input = stream(b"tmp/t_b");
    ck!(run(b"sort", &[b"tmp/t_s", b"-"], input).out() == b"apple\napple\nbanana\nfig\ngamma\npear\n");
    cap_close(input);
    let r = run(b"sort", &[], 0);
    ck!(r.status == 0 && r.out_len == 0);
    let r = run(b"sort", &[b"tmp/t_s", b"tmp/nothing"], 0);
    ck!(r.status == 2 && r.out_len == 0 && r.err() == b"tmp/nothing: no such file or directory\n"); // no partial output
    let r = run(b"sort", &[b"-q"], 0);
    ck!(r.status == 2 && r.err().starts_with(b"-q: unknown option"));
    let r = run(b"sort", &[b"tmp/t_long"], 0);
    ck!(r.status == 2 && r.out_len == 0 && r.err() == b"tmp/t_long: line too long\n");
    make_numbers(b"tmp/t_perm", 2000, 7919, 2000); // a permutation of 0..1999
    let r = run(b"sort", &[b"-n", b"tmp/t_perm"], 0);
    ck!(r.status == 0 && r.out_len == 8890 && r.out().starts_with(b"0\n1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n"));
    let r = run(b"sort", &[b"tmp/t_perm"], 0);
    ck!(r.status == 0 && r.out_len == 8890 && r.out().starts_with(b"0\n1\n10\n100\n1000\n1001\n"));
    let r = run(b"sort", &[b"-nr", b"tmp/t_perm"], 0);
    ck!(r.out().starts_with(b"1999\n1998\n1997\n"));
    make_wide(b"tmp/t_2048", 2048, 1, b'x'); // exactly 2048 lines
    let r = run(b"sort", &[b"tmp/t_2048"], 0);
    ck!(r.status == 0 && r.out_len == 4096);
    make_wide(b"tmp/t_2049", 2049, 1, b'x'); // one more
    let r = run(b"sort", &[b"tmp/t_2049"], 0);
    ck!(r.status == 2 && r.out_len == 0 && r.err() == b"tmp/t_2049: too many lines (2048 at most)\n");
    ck!(run(b"sort", &[b"-u", b"tmp/t_2048"], 0).out() == b"x\n");
    // 64 lines of 1023 bytes and one of 64: exactly 65536 bytes of text
    make_wide(b"tmp/t_full", 64, 1023, b'y');
    {
        let file = openat(root, b"tmp/t_full", open::WRITE | open::STREAM | open::APPEND);
        ck!(file >= 0 && write_all(file as u64, &[b'z'; 64]) && write_all(file as u64, b"\n"));
        cap_close(file as u64);
    }
    let r = run(b"sort", &[b"tmp/t_full"], 0);
    ck!(r.status == 0 && r.out_len == 65536 + 65);
    {
        let file = openat(root, b"tmp/t_full", open::WRITE | open::STREAM | open::APPEND);
        ck!(file >= 0 && write_all(file as u64, b"q\n"));
        cap_close(file as u64);
    }
    let r = run(b"sort", &[b"tmp/t_full"], 0);
    ck!(r.status == 2 && r.out_len == 0 && r.err() == b"tmp/t_full: input too large (65536 bytes at most)\n");

}

#[inline(never)]
fn check_uniq() {
    let root = root();
    make(b"tmp/t_u", b"a\na\nb\na\nc\nc\nc");
    ck!(run(b"uniq", &[b"tmp/t_u"], 0).out() == b"a\nb\na\nc\n");
    ck!(run(b"uniq", &[b"-c", b"tmp/t_u"], 0).out() == b"      2 a\n      1 b\n      1 a\n      3 c\n");
    ck!(run(b"uniq", &[b"-d", b"tmp/t_u"], 0).out() == b"a\nc\n");
    ck!(run(b"uniq", &[b"-u", b"tmp/t_u"], 0).out() == b"b\na\n");
    ck!(run(b"uniq", &[b"-cd", b"tmp/t_u"], 0).out() == b"      2 a\n      3 c\n");
    ck!(run(b"uniq", &[b"-d", b"-u", b"tmp/t_u"], 0).status == 2);
    let input = stream(b"tmp/t_u");
    ck!(run(b"uniq", &[], input).out() == b"a\nb\na\nc\n");
    cap_close(input);
    let r = run(b"uniq", &[], 0);
    ck!(r.status == 0 && r.out_len == 0);
    make(b"tmp/t_u2", b"\n\nx\n");
    ck!(run(b"uniq", &[b"-c", b"tmp/t_u2"], 0).out() == b"      2 \n      1 x\n"); // empty lines are lines
    ck!(run(b"uniq", &[b"tmp/t_u", b"tmp/t_u2"], 0).status == 2);
    let r = run(b"uniq", &[b"tmp/nothing"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/nothing: no such file or directory\n");
    let r = run(b"uniq", &[b"tmp/t_long"], 0);
    ck!(r.status == 2 && r.err() == b"tmp/t_long: line too long\n");
    ck!(run(b"uniq", &[b"-z"], 0).status == 2);
    let r = run(b"uniq", &[b"-c", b"tmp/big"], 0);
    ck!(r.out() == b"  10000 the quick brown fox\n");

}

#[inline(never)]
fn check_cut() {
    let root = root();
    make(b"tmp/t_c", b"a:b:c\nd:e\nf\n");
    ck!(run(b"cut", &[b"-d", b":", b"-f", b"2", b"tmp/t_c"], 0).out() == b"b\ne\nf\n"); // a line without the delimiter stays whole
    ck!(run(b"cut", &[b"-d:", b"-f2", b"tmp/t_c"], 0).out() == b"b\ne\nf\n");
    ck!(run(b"cut", &[b"-d", b":", b"-f", b"2", b"-s", b"tmp/t_c"], 0).out() == b"b\ne\n");
    ck!(run(b"cut", &[b"-d", b":", b"-f", b"1,3", b"tmp/t_c"], 0).out() == b"a:c\nd\nf\n");
    ck!(run(b"cut", &[b"-d", b":", b"-f", b"2-", b"tmp/t_c"], 0).out() == b"b:c\ne\nf\n");
    ck!(run(b"cut", &[b"-b", b"1-2", b"tmp/t_c"], 0).out() == b"a:\nd:\nf\n");
    ck!(run(b"cut", &[b"-c", b"1,3", b"tmp/t_c"], 0).out() == b"ab\nde\nf\n");
    make(b"tmp/t_tab", b"x\ty\tz\n");
    ck!(run(b"cut", &[b"-f", b"2", b"tmp/t_tab"], 0).out() == b"y\n"); // a tab by default
    make(b"tmp/t_u8", "h\u{e9}llo\n".as_bytes());
    ck!(run(b"cut", &[b"-c", b"2", b"tmp/t_u8"], 0).out() == "\u{e9}\n".as_bytes()); // one character of two bytes
    ck!(run(b"cut", &[b"-c", b"2-3", b"tmp/t_u8"], 0).out() == "\u{e9}l\n".as_bytes());
    ck!(run(b"cut", &[b"-b", b"2", b"tmp/t_u8"], 0).out() == b"\xc3\n"); // bytes cut the character
    let input = stream(b"tmp/t_c");
    ck!(run(b"cut", &[b"-d", b":", b"-f", b"1"], input).out() == b"a\nd\nf\n");
    cap_close(input);
    ck!(run(b"cut", &[b"-b", b"1"], 0).out_len == 0);
    ck!(run(b"cut", &[b"-f", b"1", b"tmp/t_c", b"tmp/t_b"], 0).out() == b"a:b:c\nd:e\nf\ngamma\n");
    let bad_cuts: [&[&[u8]]; 12] = [
        &[b"tmp/t_c"], &[b"-f", b"0", b"tmp/t_c"], &[b"-f", b"3-2", b"tmp/t_c"], &[b"-f", b"x", b"tmp/t_c"], &[b"-f", b"", b"tmp/t_c"],
        &[b"-f", b"1", b"-d", b"ab", b"tmp/t_c"], &[b"-c", b"1", b"-d", b":", b"tmp/t_c"], &[b"-c", b"1", b"-s", b"tmp/t_c"], &[b"-c", b"1", b"-f", b"1", b"tmp/t_c"],
        &[b"-f"], &[b"-q", b"tmp/t_c"], &[b"-f", b"1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17", b"tmp/t_c"],
    ];
    for bad in bad_cuts {
        let r = run(b"cut", bad, 0);
        ck!(r.status == 2 && r.out_len == 0 && r.err_len > 0);
    }
    let r = run(b"cut", &[b"-f", b"1", b"tmp/nothing"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/nothing: no such file or directory\n");
    let r = run(b"cut", &[b"-c", b"1", b"tmp/t_long"], 0);
    ck!(r.status == 2 && r.err() == b"tmp/t_long: line too long\n");

}

#[inline(never)]
fn check_tr() {
    let root = root();
    make(b"tmp/t_t", b"hello world\n");
    let input = stream(b"tmp/t_t");
    ck!(run(b"tr", &[b"a-z", b"A-Z"], input).out() == b"HELLO WORLD\n");
    cap_close(input);
    let input = stream(b"tmp/t_t");
    ck!(run(b"tr", &[b"-d", b"l"], input).out() == b"heo word\n");
    cap_close(input);
    let input = stream(b"tmp/t_t");
    ck!(run(b"tr", &[b"-d", b"a-m"], input).out() == b"o wor\n");
    cap_close(input);
    let input = stream(b"tmp/t_t");
    ck!(run(b"tr", &[b"-s", b"l"], input).out() == b"helo world\n");
    cap_close(input);
    let input = stream(b"tmp/t_t");
    ck!(run(b"tr", &[b"\\n", b" "], input).out() == b"hello world "); // an escape in a set
    cap_close(input);
    let input = stream(b"tmp/t_t");
    ck!(run(b"tr", &[b"-d", b"\\n"], input).out() == b"hello world");
    cap_close(input);
    let input = stream(b"tmp/t_t");
    ck!(run(b"tr", &[b"lo", b"0"], input).out() == b"he000 w0r0d\n"); // a short SET2 repeats its last byte
    cap_close(input);
    let input = stream(b"tmp/t_t");
    ck!(run(b"tr", &[b"-s", b"lo", b"_"], input).out() == b"he_ w_r_d\n"); // translate, then squeeze SET2
    cap_close(input);
    make(b"tmp/t_bin", &[0, 1, 255, 0]);
    let input = stream(b"tmp/t_bin");
    ck!(run(b"tr", &[b"\\377", b"x"], input).out() == [0, 1, b'x', 0]);
    cap_close(input);
    let input = stream(b"tmp/big");
    let r = run(b"tr", &[b"a-z", b"A-Z"], input);
    ck!(r.status == 0 && r.out_len == 200_000 && r.out().starts_with(b"THE QUICK BROWN FOX\nTHE QUICK"));
    cap_close(input);
    ck!(run(b"tr", &[b"a-z", b"A-Z"], 0).out_len == 0);
    let bad_trs: [&[&[u8]]; 9] = [&[], &[b"a"], &[b"-d", b"a", b"b"], &[b"z-a", b"x"], &[b"\\q", b"x"], &[b"", b"x"], &[b"a", b""], &[b"a", b"b", b"c"], &[b"-q", b"a", b"b"]];
    for bad in bad_trs {
        let r = run(b"tr", bad, 0);
        ck!(r.status == 2 && r.out_len == 0 && r.err_len > 0);
    }
    ck!(run(b"tr", &[b"--", b"-a", b"b"], 0).status == 0);

}

#[inline(never)]
fn check_tee() {
    let root = root();
    let input = stream(b"tmp/t_b");
    let r = run(b"tee", &[b"tmp/tee1", b"tmp/tee2"], input);
    cap_close(input);
    ck!(r.status == 0 && r.out() == b"gamma\n" && content_is(b"tmp/tee1", b"gamma\n") && content_is(b"tmp/tee2", b"gamma\n"));
    let input = stream(b"tmp/t_a");
    let r = run(b"tee", &[b"-a", b"tmp/tee1"], input);
    cap_close(input);
    ck!(r.status == 0 && r.out() == b"alpha\nbeta" && content_is(b"tmp/tee1", b"gamma\nalpha\nbeta"));
    let input = stream(b"tmp/t_b");
    let r = run(b"tee", &[b"tmp/tee1"], input); // without -a the file is emptied first
    cap_close(input);
    ck!(r.status == 0 && content_is(b"tmp/tee1", b"gamma\n"));
    let input = stream(b"tmp/t_b");
    let r = run(b"tee", &[], input);
    cap_close(input);
    ck!(r.status == 0 && r.out() == b"gamma\n");
    let input = stream(b"tmp/t_b");
    let r = run(b"tee", &[b"tmp/nodir/x", b"tmp/tee3"], input);
    cap_close(input);
    ck!(r.status == 1 && r.out() == b"gamma\n" && r.err() == b"tmp/nodir/x: no such file or directory\n" && content_is(b"tmp/tee3", b"gamma\n")); // the others still get everything
    let input = stream(b"tmp/t_b");
    let r = run_ro(b"tee", &[b"tmp/tee4"], input);
    cap_close(input);
    ck!(r.status == 1 && r.out() == b"gamma\n" && r.err() == b"tmp/tee4: permission denied\n" && !exists(b"tmp/tee4"));
    let input = stream(b"tmp/big");
    let r = run(b"tee", &[b"tmp/tee_big"], input);
    cap_close(input);
    ck!(r.status == 0 && r.out_len == 200_000 && same_bytes(b"tmp/big", b"tmp/tee_big"));
    ck!(run(b"tee", &[b"a", b"b", b"c", b"d", b"e"], 0).status == 2 && run(b"tee", &[b"-x"], 0).status == 2);

}

#[inline(never)]
fn check_stat() {
    let root = root();
    let r = run(b"stat", &[b"tmp/t_a"], 0);
    ck!(r.status == 0 && r.out() == b"tmp/t_a: file, 10 bytes, 1 link\n");
    let r = run(b"stat", &[b"tmp/t_a", b"tmp/nothing", b"tmp/t_b"], 0);
    ck!(r.status == 1 && r.out() == b"tmp/t_a: file, 10 bytes, 1 link\ntmp/t_b: file, 6 bytes, 1 link\n" && r.err() == b"tmp/nothing: no such file or directory\n");
    let r = run(b"stat", &[b"tmp"], 0);
    ck!(r.status == 0 && r.out().starts_with(b"tmp: directory, ") && r.out().ends_with(b"link\n"));
    let r = run(b"stat", &[b"/"], 0);
    ck!(r.status == 0 && r.out().starts_with(b"/: directory, "));
    ck!(run_in(b"stat", &[b"t_a"], 0, b"tmp").out() == b"t_a: file, 10 bytes, 1 link\n"); // relative to the working directory
    ck!(run_in(b"stat", &[b"/tmp/t_a"], 0, b"tmp").out() == b"/tmp/t_a: file, 10 bytes, 1 link\n");
    ck!(run(b"stat", &[b"tmp/big"], 0).out() == b"tmp/big: file, 200000 bytes, 1 link\n");
    ck!(run(b"stat", &[], 0).status == 2 && run(b"stat", &[b"-x"], 0).status == 2);
    ck!(run_ro(b"stat", &[b"tmp/t_b"], 0).out() == b"tmp/t_b: file, 6 bytes, 1 link\n"); // reading needs no write right

}

#[inline(never)]
fn check_mkdir() {
    let root = root();
    let r = run(b"mkdir", &[b"tmp/mk"], 0);
    ck!(r.status == 0 && r.out_len == 0 && matches!(size_of(b"tmp/mk"), Some((2, _))));
    let r = run(b"mkdir", &[b"tmp/mk"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/mk: file exists\n");
    let r = run(b"mkdir", &[b"tmp/p/q"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/p/q: no such file or directory\n" && !exists(b"tmp/p"));
    let r = run(b"mkdir", &[b"-p", b"tmp/p/q/r"], 0);
    ck!(r.status == 0 && matches!(size_of(b"tmp/p/q/r"), Some((2, _))));
    ck!(run(b"mkdir", &[b"-p", b"tmp/p/q/r"], 0).status == 0); // already there
    ck!(run(b"mkdir", &[b"-p", b"tmp/p/q/r", b"tmp/p/s"], 0).status == 0 && exists(b"tmp/p/s"));
    let r = run(b"mkdir", &[b"-p", b"tmp/t_b/x"], 0); // a file is in the way
    ck!(r.status == 1 && r.err() == b"tmp/t_b: not a directory\n");
    let r = run(b"mkdir", &[b"-p", b"tmp/t_b"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/t_b: not a directory\n");
    let r = run(b"mkdir", &[b"tmp/t_b/x"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/t_b/x: not a directory\n");
    ck!(run_in(b"mkdir", &[b"rel"], 0, b"tmp").status == 0 && exists(b"tmp/rel")); // relative to the working directory
    ck!(run_in(b"mkdir", &[b"/tmp/abs"], 0, b"tmp").status == 0 && exists(b"tmp/abs")); // absolute: from the root
    ck!(run(b"mkdir", &[b"-p", b"/"], 0).status == 0);
    let r = run(b"mkdir", &[b"/"], 0);
    ck!(r.status == 1 && r.err() == b"/: invalid argument\n");
    let r = run(b"mkdir", &[b"tmp/this_name_is_much_too_long_for_the_file_system_because_it_has_more_than_sixty_three_bytes"], 0);
    ck!(r.status == 1 && r.err().ends_with(b": invalid argument\n"));
    let r = run(b"mkdir", &[b"tmp/m1", b"tmp/mk", b"tmp/m2"], 0); // the others are still tried
    ck!(r.status == 1 && exists(b"tmp/m1") && exists(b"tmp/m2"));
    ck!(run(b"mkdir", &[], 0).status == 2 && run(b"mkdir", &[b"-x", b"a"], 0).status == 2);
    let r = run_ro(b"mkdir", &[b"tmp/ro_dir"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/ro_dir: permission denied\n" && !exists(b"tmp/ro_dir"));
    let r = run_ro(b"mkdir", &[b"-p", b"tmp/ro_dir/x"], 0);
    ck!(r.status == 1 && !exists(b"tmp/ro_dir"));

}

#[inline(never)]
fn check_cp() {
    let root = root();
    let r = run(b"cp", &[b"tmp/t_a", b"tmp/c1"], 0);
    ck!(r.status == 0 && r.out_len == 0 && r.err_len == 0 && content_is(b"tmp/c1", b"alpha\nbeta"));
    make(b"tmp/c2", b"a much longer old content that must disappear completely");
    ck!(run(b"cp", &[b"tmp/t_a", b"tmp/c2"], 0).status == 0 && content_is(b"tmp/c2", b"alpha\nbeta")); // cut to the new length
    make(b"tmp/c3", b"x");
    ck!(run(b"cp", &[b"tmp/t_a", b"tmp/c3"], 0).status == 0 && content_is(b"tmp/c3", b"alpha\nbeta")); // a shorter old file grows
    make(b"tmp/c_empty", b"");
    ck!(run(b"cp", &[b"tmp/c_empty", b"tmp/c3"], 0).status == 0 && content_is(b"tmp/c3", b"")); // an empty source empties the target
    ck!(run(b"cp", &[b"tmp/c_empty", b"tmp/c4"], 0).status == 0 && content_is(b"tmp/c4", b""));
    ck!(run(b"cp", &[b"tmp/t_a", b"tmp/mk"], 0).status == 0 && content_is(b"tmp/mk/t_a", b"alpha\nbeta")); // into a directory
    ck!(run(b"cp", &[b"tmp/t_a", b"tmp/t_b", b"tmp/m1"], 0).status == 0 && content_is(b"tmp/m1/t_a", b"alpha\nbeta") && content_is(b"tmp/m1/t_b", b"gamma\n"));
    ck!(run(b"cp", &[b"tmp/t_b", b"tmp/m2/"], 0).status == 0 && content_is(b"tmp/m2/t_b", b"gamma\n")); // a trailing slash
    ck!(run(b"cp", &[b"/tmp/t_b", b"/tmp/m2"], 0).status == 0 && content_is(b"tmp/m2/t_b", b"gamma\n")); // absolute names
    ck!(run_in(b"cp", &[b"t_a", b"c5"], 0, b"tmp").status == 0 && content_is(b"tmp/c5", b"alpha\nbeta")); // relative to the working directory
    let r = run(b"cp", &[b"tmp/t_a", b"tmp/t_b", b"tmp/c1"], 0);
    ck!(r.status == 2 && r.err() == b"tmp/c1: not a directory\n" && content_is(b"tmp/c1", b"alpha\nbeta"));
    let r = run(b"cp", &[b"tmp/nothing", b"tmp/c6"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/nothing: no such file or directory\n" && !exists(b"tmp/c6")); // no empty target left behind
    let r = run(b"cp", &[b"tmp/nothing", b"tmp/t_b", b"tmp/m2"], 0);
    ck!(r.status == 1 && content_is(b"tmp/m2/t_b", b"gamma\n")); // the others are still copied
    let r = run(b"cp", &[b"tmp/mk", b"tmp/c7"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/mk: is a directory\n" && !exists(b"tmp/c7"));
    let r = run(b"cp", &[b"tmp/t_a", b"tmp/nodir/x"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/nodir/x: no such file or directory\n");
    // a file onto itself, by one name and by two, is left as it was
    ck!(run(b"cp", &[b"tmp/t_a", b"tmp/t_a"], 0).status == 0 && content_is(b"tmp/t_a", b"alpha\nbeta"));
    ck!(run_in(b"cp", &[b"t_a", b"/tmp/t_a"], 0, b"tmp").status == 0 && content_is(b"tmp/t_a", b"alpha\nbeta"));
    ck!(run(b"cp", &[b"tmp/big", b"tmp/big2"], 0).status == 0 && same_bytes(b"tmp/big", b"tmp/big2") && matches!(size_of(b"tmp/big2"), Some((1, 200_000))));
    ck!(run(b"cp", &[b"tmp/big", b"tmp/big"], 0).status == 0 && matches!(size_of(b"tmp/big"), Some((1, 200_000))));
    let r = run(b"cp", &[b"tmp/t_a"], 0);
    ck!(r.status == 2 && r.err_len > 0);
    ck!(run(b"cp", &[], 0).status == 2 && run(b"cp", &[b"-r", b"a", b"b"], 0).status == 2);
    ck!(run(b"cp", &[b"a", b"b", b"c", b"d", b"e", b"f", b"g", b"h", b"i", b"j"], 0).status == 2); // more than 8 sources
    let r = run_ro(b"cp", &[b"tmp/t_a", b"tmp/ro_copy"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/ro_copy: permission denied\n" && !exists(b"tmp/ro_copy"));
    let r = run_ro(b"cp", &[b"tmp/t_a", b"tmp/c1"], 0); // an existing target cannot be overwritten either
    ck!(r.status == 1 && r.err() == b"tmp/c1: permission denied\n" && content_is(b"tmp/c1", b"alpha\nbeta"));

}

#[inline(never)]
fn check_mv() {
    let root = root();
    ck!(run(b"mv", &[b"tmp/c1", b"tmp/mv1"], 0).status == 0 && content_is(b"tmp/mv1", b"alpha\nbeta") && !exists(b"tmp/c1"));
    ck!(run(b"mv", &[b"tmp/mv1", b"tmp/mk"], 0).status == 0 && content_is(b"tmp/mk/mv1", b"alpha\nbeta") && !exists(b"tmp/mv1")); // into a directory
    make(b"tmp/mv2", b"one");
    make(b"tmp/mv3", b"two");
    ck!(run(b"mv", &[b"tmp/mv2", b"tmp/mv3", b"tmp/m1"], 0).status == 0 && content_is(b"tmp/m1/mv2", b"one") && content_is(b"tmp/m1/mv3", b"two") && !exists(b"tmp/mv2") && !exists(b"tmp/mv3"));
    make(b"tmp/mv4", b"new");
    make(b"tmp/mv5", b"a longer old target");
    ck!(run(b"mv", &[b"tmp/mv4", b"tmp/mv5"], 0).status == 0 && content_is(b"tmp/mv5", b"new") && !exists(b"tmp/mv4")); // replaces the target
    // the same file, under one name or two: refused, and nothing is lost
    let r = run(b"mv", &[b"tmp/t_a", b"tmp/t_a"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/t_a: same file as the source, nothing done\n" && content_is(b"tmp/t_a", b"alpha\nbeta"));
    let r = run_in(b"mv", &[b"t_a", b"/tmp/t_a"], 0, b"tmp");
    ck!(r.status == 1 && r.err() == b"/tmp/t_a: same file as the source, nothing done\n" && content_is(b"tmp/t_a", b"alpha\nbeta"));
    let r = run(b"mv", &[b"tmp/t_a", b"tmp"], 0); // into its own directory: the same file again
    ck!(r.status == 1 && content_is(b"tmp/t_a", b"alpha\nbeta"));
    ck!(run(b"mv", &[b"tmp/big", b"tmp/big"], 0).status == 1 && matches!(size_of(b"tmp/big"), Some((1, 200_000))));
    let r = run(b"mv", &[b"tmp/mk", b"tmp/mkx"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/mk: is a directory (mv moves files only)\n" && exists(b"tmp/mk") && !exists(b"tmp/mkx"));
    let r = run(b"mv", &[b"tmp/nothing", b"tmp/mvx"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/nothing: no such file or directory\n" && !exists(b"tmp/mvx"));
    let r = run(b"mv", &[b"tmp/t_a", b"tmp/t_b", b"tmp/c2"], 0);
    ck!(r.status == 2 && r.err() == b"tmp/c2: not a directory\n" && exists(b"tmp/t_a") && exists(b"tmp/t_b"));
    let r = run(b"mv", &[b"tmp/t_a", b"tmp/nodir/x"], 0); // the copy fails: the source stays
    ck!(r.status == 1 && r.err() == b"tmp/nodir/x: no such file or directory\n" && content_is(b"tmp/t_a", b"alpha\nbeta"));
    let r = run_ro(b"mv", &[b"tmp/t_a", b"tmp/ro_moved"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/ro_moved: permission denied\n" && content_is(b"tmp/t_a", b"alpha\nbeta") && !exists(b"tmp/ro_moved"));
    ck!(run(b"mv", &[b"tmp/t_a"], 0).status == 2 && run(b"mv", &[], 0).status == 2 && run(b"mv", &[b"-f", b"a", b"b"], 0).status == 2);
    ck!(run_in(b"mv", &[b"c2", b"c2_renamed"], 0, b"tmp").status == 0 && exists(b"tmp/c2_renamed") && !exists(b"tmp/c2"));

}

#[inline(never)]
fn check_full_fs() {
    let root = root();
    let fillers = fill_up();
    let r = run(b"cp", &[b"tmp/t_a", b"tmp/no_room"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/no_room: no space left\n" && !exists(b"tmp/no_room"));
    let r = run(b"mv", &[b"tmp/t_a", b"tmp/no_room"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/no_room: no space left\n" && !exists(b"tmp/no_room") && content_is(b"tmp/t_a", b"alpha\nbeta"));
    let r = run(b"cp", &[b"tmp/t_a", b"tmp/c3"], 0); // overwriting an existing, empty file would need room too
    ck!(r.status == 1 && r.err() == b"tmp/c3: no space left\n");
    empty_fillers(fillers);
    ck!(run(b"cp", &[b"tmp/t_a", b"tmp/room_again"], 0).status == 0 && content_is(b"tmp/room_again", b"alpha\nbeta"));

}

#[inline(never)]
fn check_rm() {
    let root = root();
    let r = run(b"rm", &[b"tmp/room_again"], 0);
    ck!(r.status == 0 && r.out_len == 0 && r.err_len == 0 && !exists(b"tmp/room_again"));
    let r = run(b"rm", &[b"tmp/room_again"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/room_again: no such file or directory\n");
    let r = run(b"rm", &[b"-f", b"tmp/room_again"], 0);
    ck!(r.status == 0 && r.err_len == 0);
    make(b"tmp/rm1", b"1");
    make(b"tmp/rm2", b"2");
    let r = run(b"rm", &[b"tmp/rm1", b"tmp/nothing", b"tmp/rm2"], 0); // the others are still removed
    ck!(r.status == 1 && !exists(b"tmp/rm1") && !exists(b"tmp/rm2") && r.err() == b"tmp/nothing: no such file or directory\n");
    make(b"tmp/rm3", b"3");
    let r = run(b"rm", &[b"-f", b"tmp/nothing", b"tmp/rm3"], 0);
    ck!(r.status == 0 && !exists(b"tmp/rm3"));
    let r = run(b"rm", &[b"tmp/mk"], 0); // a directory
    ck!(r.status == 1 && r.err() == b"tmp/mk: is a directory\n" && exists(b"tmp/mk"));
    let r = run(b"rm", &[b"-f", b"tmp/mk"], 0);
    ck!(r.status == 1 && exists(b"tmp/mk")); // -f does not forgive a directory
    let r = run(b"rm", &[b"-d", b"tmp/mk"], 0); // not empty
    ck!(r.status == 1 && r.err() == b"tmp/mk: directory not empty\n" && exists(b"tmp/mk/t_a"));
    ck!(run(b"rm", &[b"tmp/mk/t_a", b"tmp/mk/mv1"], 0).status == 0);
    let r = run(b"rm", &[b"-d", b"tmp/mk"], 0);
    ck!(r.status == 0 && !exists(b"tmp/mk"));
    ck!(run(b"rm", &[b"-fd", b"tmp/m1/mv2", b"tmp/m1/mv3", b"tmp/m1/t_a", b"tmp/m1/t_b", b"tmp/m1"], 0).status == 0 && !exists(b"tmp/m1"));
    ck!(run_in(b"rm", &[b"c3"], 0, b"tmp").status == 0 && !exists(b"tmp/c3")); // relative to the working directory
    ck!(run_in(b"rm", &[b"/tmp/c4"], 0, b"tmp").status == 0 && !exists(b"tmp/c4"));
    ck!(run(b"rm", &[], 0).status == 2 && run(b"rm", &[b"-r", b"tmp"], 0).status == 2 && exists(b"tmp"));
    ck!(run(b"rm", &[b"1", b"2", b"3", b"4", b"5", b"6", b"7", b"8", b"9"], 0).status == 2);
    let r = run(b"rm", &[b"/"], 0);
    ck!(r.status == 1 && r.err() == b"/: is a directory\n");
    let r = run_ro(b"rm", &[b"tmp/t_b"], 0);
    ck!(r.status == 1 && r.err() == b"tmp/t_b: permission denied\n" && exists(b"tmp/t_b"));
    let r = run_ro(b"rm", &[b"-f", b"tmp/t_b"], 0);
    ck!(r.status == 1 && exists(b"tmp/t_b"));

}

#[inline(never)]
fn check_cleanup() {
    let root = root();
    // leave the tree as it was found
    ck!(run(b"rm", &[b"-d", b"tmp/p/q/r", b"tmp/p/q", b"tmp/p/s", b"tmp/p", b"tmp/rel", b"tmp/abs", b"tmp/m2/t_b", b"tmp/m2"], 0).status == 0);
    for name in [
        &b"tmp/t_h"[..], b"tmp/t_a", b"tmp/t_b", b"tmp/big", b"tmp/t_long", b"tmp/t_wide", b"tmp/t_s", b"tmp/t_n", b"tmp/t_perm", b"tmp/t_2048", b"tmp/t_2049",
        b"tmp/t_full", b"tmp/t_u", b"tmp/t_u2", b"tmp/t_c", b"tmp/t_tab", b"tmp/t_u8", b"tmp/t_t", b"tmp/t_bin", b"tmp/tee1", b"tmp/tee2", b"tmp/tee3", b"tmp/tee_big",
        b"tmp/c5", b"tmp/c_empty", b"tmp/big2", b"tmp/mv5", b"tmp/c2_renamed",
    ] {
        ck!(unlink(root, name) == 0);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    setup();
    check_head();
    check_tail();
    check_sort();
    check_uniq();
    check_cut();
    check_tr();
    check_tee();
    check_stat();
    check_mkdir();
    check_cp();
    check_mv();
    check_full_fs();
    check_rm();
    check_cleanup();
    libivoire::exit(0)
}
