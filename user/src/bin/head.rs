//! `head [-n N] [--] [files...]`: the first N lines (10 by default) of each file, or of stdin (also `-`). With several files each
//! one is introduced by `==> name <==`. A last line without a newline is printed with one. Exit 0; 1 if a file could not be read;
//! 2 for bad usage or a line of 1024 bytes or more (never cut). N is a plain decimal number; `-n 0` prints nothing.
#![no_std]
#![no_main]

#[path = "../filters.rs"]
mod filters;
#[path = "../fsops.rs"]
mod fsops;

use libivoire::lines::{LineError, Lines};
use libivoire::{argv, cap_close, complain, open, open_path, read, stdio, write_all};

fn head(from: u64, count: u32) -> Result<(), &'static [u8]> {
    let mut lines = Lines::new(|out: &mut [u8]| read(from, out));
    let mut shown = 0;
    while shown < count {
        match lines.next_line() {
            Ok(Some(line)) => {
                if !write_all(stdio::STDOUT, line) || !write_all(stdio::STDOUT, b"\n") {
                    libivoire::exit(1); // nobody reads the output any more
                }
                shown += 1;
            }
            Ok(None) => break,
            Err(LineError::TooLong) => return Err(b"line too long"),
            Err(LineError::Source(errno)) => return Err(fsops::describe(errno)),
        }
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let mut count = 10u32;
    let mut files = [&b""[..]; 8];
    let mut nfiles = 0;
    let (mut options, mut want_count) = (true, false);
    for word in words {
        if want_count {
            count = filters::parse_count(word).unwrap_or_else(|| usage(b"bad line count (a plain decimal number)"));
            want_count = false;
        } else if options && word == b"-n" {
            want_count = true;
        } else if options && word.len() > 2 && word.starts_with(b"-n") {
            count = filters::parse_count(&word[2..]).unwrap_or_else(|| usage(b"bad line count (a plain decimal number)"));
        } else if options && word == b"--" {
            options = false;
        } else if options && word.len() > 1 && word[0] == b'-' {
            complain(word, b"unknown option (head [-n N] [files...])");
            libivoire::exit(2);
        } else if nfiles < files.len() {
            files[nfiles] = word;
            nfiles += 1;
        } else {
            usage(b"too many files (8 at most)");
        }
    }
    if want_count {
        usage(b"-n needs a number");
    }
    let mut status = 0;
    if nfiles == 0 {
        if let Err(what) = head(stdio::STDIN, count) {
            complain(b"head", what);
            status = 2;
        }
        libivoire::exit(status);
    }
    let mut headers = 0;
    for &name in &files[..nfiles] {
        let file = if name == b"-" { stdio::STDIN as i64 } else { open_path(name, open::READ) };
        if file < 0 {
            complain(name, fsops::describe(file));
            status = status.max(1);
            continue;
        }
        if nfiles > 1 {
            let ok = (headers == 0 || write_all(stdio::STDOUT, b"\n")) && write_all(stdio::STDOUT, b"==> ") && write_all(stdio::STDOUT, name) && write_all(stdio::STDOUT, b" <==\n");
            if !ok {
                libivoire::exit(1);
            }
            headers += 1;
        }
        if let Err(what) = head(file as u64, count) {
            complain(name, what);
            status = 2;
        }
        if name != b"-" {
            cap_close(file as u64);
        }
    }
    libivoire::exit(status)
}

fn usage(what: &[u8]) -> ! {
    complain(b"head", what);
    libivoire::exit(2)
}
