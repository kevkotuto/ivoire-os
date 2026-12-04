//! `tail [-n N] [--] [files...]`: the last N lines (10 by default) of each file, or of stdin (also `-`). With several files each one
//! is introduced by `==> name <==`. A last line without a newline is printed with one. Limits: N is at most 256, and the N last
//! lines together at most 16384 bytes; beyond that `tail` says so and exits 2 instead of printing fewer lines. A line of 1024
//! bytes or more is an error (2), never cut. Exit 0; 1 if a file could not be read.
#![no_std]
#![no_main]

#[path = "../filters.rs"]
mod filters;
#[path = "../fsops.rs"]
mod fsops;

use filters::{TailBuf, TailError, TAIL_BYTES, TAIL_LINES};
use libivoire::lines::{LineError, Lines};
use libivoire::{argv, cap_close, complain, open, open_path, read, stdio, write_all};

fn tail(from: u64, kept: &mut TailBuf) -> Result<(), &'static [u8]> {
    kept.clear();
    let mut lines = Lines::new(|out: &mut [u8]| read(from, out));
    loop {
        match lines.next_line() {
            Ok(Some(line)) => {
                if kept.push(line) == Err(TailError::TooBig) {
                    return Err(b"the last lines do not fit in 16384 bytes");
                }
            }
            Ok(None) => break,
            Err(LineError::TooLong) => return Err(b"line too long"),
            Err(LineError::Source(errno)) => return Err(fsops::describe(errno)),
        }
    }
    let mut ok = true;
    kept.for_each(|line| ok = ok && write_all(stdio::STDOUT, line) && write_all(stdio::STDOUT, b"\n"));
    if !ok {
        libivoire::exit(1); // nobody reads the output any more
    }
    Ok(())
}

fn usage(what: &[u8]) -> ! {
    complain(b"tail", what);
    libivoire::exit(2)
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
            complain(word, b"unknown option (tail [-n N] [files...])");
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
    let mut kept = match TailBuf::new(count) {
        Ok(kept) => kept,
        Err(_) => usage(b"at most 256 lines can be kept (-n 256)"),
    };
    const _: () = assert!(TAIL_LINES == 256 && TAIL_BYTES == 16384); // the messages above and below say these numbers
    let mut status = 0;
    if nfiles == 0 {
        if let Err(what) = tail(stdio::STDIN, &mut kept) {
            complain(b"tail", what);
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
        if let Err(what) = tail(file as u64, &mut kept) {
            complain(name, what);
            status = 2;
        }
        if name != b"-" {
            cap_close(file as u64);
        }
    }
    libivoire::exit(status)
}
