//! `cut -b LIST | -c LIST | -f LIST [-d C] [-s] [--] [files...]`: a part of each line of the files (or of stdin, also `-`).
//! `-b` bytes, `-c` UTF-8 characters, `-f` fields separated by the one-byte delimiter C (a tab by default); LIST is positions from
//! 1 such as `1,3-5,7-` (at most 16 items). With `-f`, a line without the delimiter is printed whole, or dropped with `-s`. The
//! selection keeps the order of the line. A last line without a newline is printed with one. A line of 1024 bytes or more is an
//! error (exit 2), never cut. Exit 0; 1 if a file could not be read; 2 for bad usage.
#![no_std]
#![no_main]

#[path = "../filters.rs"]
mod filters;
#[path = "../fsops.rs"]
mod fsops;

use filters::{cut_line, CutMode, ListError, Ranges};
use libivoire::lines::{LineError, Lines, LINE_MAX};
use libivoire::{argv, cap_close, complain, open, open_path, read, stdio, write_all};

fn usage(what: &[u8]) -> ! {
    complain(b"cut", what);
    libivoire::exit(2)
}

fn list_error(error: ListError) -> &'static [u8] {
    match error {
        ListError::Empty => b"empty list",
        ListError::Syntax => b"bad list (positions like 1,3-5,7-)",
        ListError::Zero => b"positions start at 1",
        ListError::Backwards => b"a range goes backwards",
        ListError::TooMany => b"too many items in the list (16 at most)",
    }
}

fn cut(from: u64, mode: CutMode, ranges: &Ranges, only_delimited: bool) -> Result<(), &'static [u8]> {
    let mut lines = Lines::new(|out: &mut [u8]| read(from, out));
    let mut out = [0u8; LINE_MAX];
    loop {
        match lines.next_line() {
            Ok(Some(line)) => {
                if let Some(n) = cut_line(mode, ranges, only_delimited, line, &mut out) {
                    if !write_all(stdio::STDOUT, &out[..n]) || !write_all(stdio::STDOUT, b"\n") {
                        libivoire::exit(1); // nobody reads the output any more
                    }
                }
            }
            Ok(None) => return Ok(()),
            Err(LineError::TooLong) => return Err(b"line too long"),
            Err(LineError::Source(errno)) => return Err(fsops::describe(errno)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Nothing,
    List(u8),
    Delimiter,
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let mut kind: Option<u8> = None; // b'b', b'c' or b'f'
    let mut list: &[u8] = b"";
    let mut delimiter = b'\t';
    let mut explicit_delimiter = false;
    let mut only_delimited = false;
    let mut files = [&b""[..]; 8];
    let mut nfiles = 0;
    let mut flags = true;
    let mut want = Want::Nothing;
    for word in words {
        match want {
            Want::List(letter) => {
                if kind.is_some() {
                    usage(b"only one of -b, -c, -f");
                }
                kind = Some(letter);
                list = word;
                want = Want::Nothing;
                continue;
            }
            Want::Delimiter => {
                if word.len() != 1 {
                    usage(b"the delimiter is a single byte");
                }
                delimiter = word[0];
                explicit_delimiter = true;
                want = Want::Nothing;
                continue;
            }
            Want::Nothing => {}
        }
        if flags && word == b"--" {
            flags = false;
        } else if flags && word.len() > 1 && word[0] == b'-' {
            let letter = word[1];
            match letter {
                b'b' | b'c' | b'f' | b'd' => {
                    let value = &word[2..];
                    if value.is_empty() {
                        want = if letter == b'd' { Want::Delimiter } else { Want::List(letter) };
                    } else if letter == b'd' {
                        if value.len() != 1 {
                            usage(b"the delimiter is a single byte");
                        }
                        delimiter = value[0];
                        explicit_delimiter = true;
                    } else {
                        if kind.is_some() {
                            usage(b"only one of -b, -c, -f");
                        }
                        kind = Some(letter);
                        list = value;
                    }
                }
                b's' if word.len() == 2 => only_delimited = true,
                _ => {
                    complain(word, b"unknown option (cut -b|-c|-f LIST [-d C] [-s] [files...])");
                    libivoire::exit(2);
                }
            }
        } else if nfiles < files.len() {
            files[nfiles] = word;
            nfiles += 1;
        } else {
            usage(b"too many files (8 at most)");
        }
    }
    if want != Want::Nothing {
        usage(b"an option is missing its value");
    }
    let Some(kind) = kind else { usage(b"give one of -b, -c, -f (cut -f LIST [-d C] [files...])") };
    if kind != b'f' && (explicit_delimiter || only_delimited) {
        usage(b"-d and -s go with -f");
    }
    let ranges = match Ranges::parse(list) {
        Ok(ranges) => ranges,
        Err(error) => usage(list_error(error)),
    };
    let mode = match kind {
        b'b' => CutMode::Bytes,
        b'c' => CutMode::Chars,
        _ => CutMode::Fields(delimiter),
    };
    let mut status = 0;
    if nfiles == 0 {
        if let Err(what) = cut(stdio::STDIN, mode, &ranges, only_delimited) {
            complain(b"cut", what);
            status = 2;
        }
        libivoire::exit(status);
    }
    for &name in &files[..nfiles] {
        let file = if name == b"-" { stdio::STDIN as i64 } else { open_path(name, open::READ) };
        if file < 0 {
            complain(name, fsops::describe(file));
            status = status.max(1);
            continue;
        }
        if let Err(what) = cut(file as u64, mode, &ranges, only_delimited) {
            complain(name, what);
            status = 2;
        }
        if name != b"-" {
            cap_close(file as u64);
        }
    }
    libivoire::exit(status)
}
