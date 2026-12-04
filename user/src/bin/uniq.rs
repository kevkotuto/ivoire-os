//! `uniq [-c] [-d] [-u] [--] [file]`: adjacent equal lines collapsed to one. `-c` puts the number of occurrences before each line
//! (7 columns, then a space); `-d` shows only the lines that were repeated, `-u` only those that were not. One input: a file, or
//! stdin (also `-`). A last line without a newline is printed with one. A line of 1024 bytes or more is an error (exit 2), never
//! cut. Exit 0; 1 if the file could not be read; 2 for bad usage.
#![no_std]
#![no_main]

#[path = "../filters.rs"]
mod filters;
#[path = "../fsops.rs"]
mod fsops;

use filters::{put_count_prefix, Uniq};
use libivoire::lines::{LineError, Lines};
use libivoire::{argv, cap_close, complain, open, open_path, read, stdio, write_all};

fn usage(what: &[u8]) -> ! {
    complain(b"uniq", what);
    libivoire::exit(2)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let (mut counts, mut only_repeated, mut only_single) = (false, false, false);
    let mut file: Option<&[u8]> = None;
    let mut flags = true;
    for word in words {
        if flags && word == b"--" {
            flags = false;
        } else if flags && word.len() > 1 && word[0] == b'-' {
            for &letter in &word[1..] {
                match letter {
                    b'c' => counts = true,
                    b'd' => only_repeated = true,
                    b'u' => only_single = true,
                    _ => {
                        complain(word, b"unknown option (uniq [-c] [-d] [-u] [file])");
                        libivoire::exit(2);
                    }
                }
            }
        } else if file.is_none() {
            file = Some(word);
        } else {
            usage(b"one input only");
        }
    }
    if only_repeated && only_single {
        usage(b"-d and -u exclude each other");
    }
    let name = file.unwrap_or(b"");
    let input = match file {
        None | Some(b"-") => stdio::STDIN as i64,
        Some(path) => open_path(path, open::READ),
    };
    if input < 0 {
        complain(name, fsops::describe(input));
        libivoire::exit(1);
    }
    let mut lines = Lines::new(|out: &mut [u8]| read(input as u64, out));
    let mut uniq = Uniq::new();
    let mut emit = |line: &[u8], count: u64| {
        if (only_repeated && count < 2) || (only_single && count != 1) {
            return;
        }
        let mut prefix = [0u8; 32];
        let n = if counts { put_count_prefix(count, &mut prefix) } else { 0 };
        if !write_all(stdio::STDOUT, &prefix[..n]) || !write_all(stdio::STDOUT, line) || !write_all(stdio::STDOUT, b"\n") {
            libivoire::exit(1); // nobody reads the output any more
        }
    };
    loop {
        match lines.next_line() {
            Ok(Some(line)) => {
                if uniq.feed(line, &mut emit).is_err() {
                    complain(if name.is_empty() { b"uniq" } else { name }, b"line too long");
                    libivoire::exit(2);
                }
            }
            Ok(None) => break,
            Err(LineError::TooLong) => {
                complain(if name.is_empty() { b"uniq" } else { name }, b"line too long");
                libivoire::exit(2);
            }
            Err(LineError::Source(errno)) => {
                complain(if name.is_empty() { b"uniq" } else { name }, fsops::describe(errno));
                libivoire::exit(1);
            }
        }
    }
    uniq.finish(&mut emit);
    if !file.is_none_or(|f| f == b"-") {
        cap_close(input as u64);
    }
    libivoire::exit(0)
}
