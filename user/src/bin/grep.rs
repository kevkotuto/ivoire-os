//! `grep [-v] [-c] [--] pattern [files...]`: the lines that contain `pattern` as plain text (no regular expressions, case
//! sensitive); `-v` the others, `-c` only the number. A last line without a newline is printed with one. With several files each
//! line is prefixed by `name:`. Exit 0 if a line was selected, 1 if none, 2 on an error (unreadable file, line of 1024 bytes
//! or more, bad usage).
#![no_std]
#![no_main]

use libivoire::lines::{LineError, Lines, LINE_MAX};
use libivoire::textutil::contains;
use libivoire::{argv, cap_close, complain, error_text, open, open_path, read, stdio, write_all};

fn put_number(mut value: u64) {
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
    let _ = write_all(stdio::STDOUT, &digits[at..]);
}

/// Scans one input; returns how many lines were selected, or what went wrong.
fn scan(from: u64, pattern: &[u8], invert: bool, only_count: bool, prefix: &[u8]) -> Result<u64, &'static [u8]> {
    let mut lines = Lines::new(|out: &mut [u8]| read(from, out));
    let mut selected = 0;
    loop {
        match lines.next_line() {
            Ok(Some(line)) => {
                if contains(line, pattern) != invert {
                    selected += 1;
                    if !only_count {
                        if (!prefix.is_empty() && !(write_all(stdio::STDOUT, prefix) && write_all(stdio::STDOUT, b":")))
                            || !write_all(stdio::STDOUT, line)
                            || !write_all(stdio::STDOUT, b"\n")
                        {
                            libivoire::exit(2); // nobody reads the output any more
                        }
                    }
                }
            }
            Ok(None) => return Ok(selected),
            Err(LineError::TooLong) => return Err(b"line too long"),
            Err(LineError::Source(errno)) => return Err(error_text(errno)),
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let _ = LINE_MAX;
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let (mut invert, mut only_count) = (false, false);
    let mut pattern: Option<&[u8]> = None;
    let mut files = [&b""[..]; 8];
    let mut nfiles = 0;
    let mut options = true;
    for word in words {
        if options && word == b"-v" {
            invert = true;
        } else if options && word == b"-c" {
            only_count = true;
        } else if options && word == b"--" {
            options = false;
        } else if options && word.len() > 1 && word[0] == b'-' {
            complain(word, b"unknown option (grep [-v] [-c] [--] pattern [files...])");
            libivoire::exit(2);
        } else if pattern.is_none() {
            options = false;
            pattern = Some(word);
        } else if nfiles < files.len() {
            options = false;
            files[nfiles] = word;
            nfiles += 1;
        } else {
            complain(b"grep", b"too many files");
            libivoire::exit(2);
        }
    }
    let Some(pattern) = pattern else {
        complain(b"grep", b"usage: grep [-v] [-c] pattern [files...]");
        libivoire::exit(2)
    };
    let (mut total, mut failed) = (0u64, false);
    if nfiles == 0 {
        match scan(stdio::STDIN, pattern, invert, only_count, b"") {
            Ok(n) => {
                total += n;
                if only_count {
                    put_number(n);
                    let _ = write_all(stdio::STDOUT, b"\n");
                }
            }
            Err(what) => {
                complain(b"grep", what);
                failed = true;
            }
        }
    }
    for &name in &files[..nfiles] {
        let file = open_path(name, open::READ);
        if file < 0 {
            complain(name, error_text(file));
            failed = true;
            continue;
        }
        let prefix: &[u8] = if nfiles > 1 { name } else { b"" };
        match scan(file as u64, pattern, invert, only_count, prefix) {
            Ok(n) => {
                total += n;
                if only_count {
                    if nfiles > 1 {
                        let _ = write_all(stdio::STDOUT, name);
                        let _ = write_all(stdio::STDOUT, b":");
                    }
                    put_number(n);
                    let _ = write_all(stdio::STDOUT, b"\n");
                }
            }
            Err(what) => {
                complain(name, what);
                failed = true;
            }
        }
        cap_close(file as u64);
    }
    libivoire::exit(if failed { 2 } else if total > 0 { 0 } else { 1 })
}
