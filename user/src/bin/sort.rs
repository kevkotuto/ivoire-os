//! `sort [-r] [-n] [-u] [--] [files...]`: the lines of all the files (or of stdin, also `-`) in byte order; `-r` reversed, `-n` by
//! the leading integer (equal numbers by bytes), `-u` keeps the first of each run of equal lines. A last line without a newline is
//! printed with one. Limits: 2048 lines and 65536 bytes of text in all, lines of at most 1023 bytes. Over a limit, or on any
//! unreadable input, `sort` prints NOTHING, says why and exits 2 (a partial sort is never shown). Exit 0, or 2.
#![no_std]
#![no_main]

#[path = "../fsops.rs"]
mod fsops;
#[path = "../sortbuf.rs"]
mod sortbuf;

use libivoire::lines::{LineError, Lines};
use libivoire::{argv, cap_close, complain, open, open_path, read, stdio, write_all};
use sortbuf::{Options, SortBuf, SortError};

static mut BUFFER: SortBuf = SortBuf::new();

fn load(from: u64, sort: &mut SortBuf) -> Result<(), &'static [u8]> {
    let mut lines = Lines::new(|out: &mut [u8]| read(from, out));
    loop {
        match lines.next_line() {
            Ok(Some(line)) => match sort.add(line) {
                Ok(()) => {}
                Err(SortError::TooManyLines) => return Err(b"too many lines (2048 at most)"),
                Err(SortError::TooBig) => return Err(b"input too large (65536 bytes at most)"),
            },
            Ok(None) => return Ok(()),
            Err(LineError::TooLong) => return Err(b"line too long"),
            Err(LineError::Source(errno)) => return Err(fsops::describe(errno)),
        }
    }
}

fn fail(name: &[u8], what: &[u8]) -> ! {
    complain(name, what);
    libivoire::exit(2)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    const _: () = assert!(sortbuf::SORT_LINES == 2048 && sortbuf::SORT_BYTES == 65536); // the messages say these numbers
    // Safety: one thread, and this is the only reference to the buffer.
    let sort = unsafe { &mut *(&raw mut BUFFER) };
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let mut options = Options::default();
    let mut files = [&b""[..]; 8];
    let mut nfiles = 0;
    let mut flags = true;
    for word in words {
        if flags && word == b"--" {
            flags = false;
        } else if flags && word.len() > 1 && word[0] == b'-' {
            for &letter in &word[1..] {
                match letter {
                    b'r' => options.reverse = true,
                    b'n' => options.numeric = true,
                    b'u' => options.unique = true,
                    _ => fail(word, b"unknown option (sort [-r] [-n] [-u] [files...])"),
                }
            }
        } else if nfiles < files.len() {
            files[nfiles] = word;
            nfiles += 1;
        } else {
            fail(b"sort", b"too many files (8 at most)");
        }
    }
    if nfiles == 0 {
        if let Err(what) = load(stdio::STDIN, sort) {
            fail(b"sort", what);
        }
    }
    for &name in &files[..nfiles] {
        let file = if name == b"-" { stdio::STDIN as i64 } else { open_path(name, open::READ) };
        if file < 0 {
            fail(name, fsops::describe(file));
        }
        if let Err(what) = load(file as u64, sort) {
            fail(name, what);
        }
        if name != b"-" {
            cap_close(file as u64);
        }
    }
    sort.sort(options);
    let mut ok = true;
    sort.for_each(options, |line| ok = ok && write_all(stdio::STDOUT, line) && write_all(stdio::STDOUT, b"\n"));
    libivoire::exit(if ok { 0 } else { 1 })
}
