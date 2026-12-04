//! `wc [-l] [-w] [-c] [files...]`: lines, words and bytes (all three without options), each followed by the name; with several
//! files a `total` line. No file: stdin. Words are runs of ASCII white space. Exit 1 if a file could not be read.
#![no_std]
#![no_main]

use libivoire::textutil::Counts;
use libivoire::{argv, cap_close, complain, error_text, open, open_path, read, stdio, write_all};

fn number(mut value: u64, out: &mut [u8; 20]) -> usize {
    let mut at = 20;
    loop {
        at -= 1;
        out[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    out.copy_within(at.., 0);
    20 - at
}

fn count(from: u64) -> Result<Counts, &'static [u8]> {
    let mut counts = Counts::default();
    let mut buffer = [0u8; 256];
    loop {
        let got = read(from, &mut buffer);
        if got < 0 {
            return Err(error_text(got));
        }
        if got == 0 {
            return Ok(counts);
        }
        counts.feed(&buffer[..got as usize]);
    }
}

fn show(counts: &Counts, want: [bool; 3], name: &[u8]) {
    let mut first = true;
    for (wanted, value) in [(want[0], counts.lines), (want[1], counts.words), (want[2], counts.bytes)] {
        if wanted {
            let mut digits = [0u8; 20];
            let len = number(value, &mut digits);
            if !first {
                let _ = write_all(stdio::STDOUT, b" ");
            }
            first = false;
            let _ = write_all(stdio::STDOUT, &digits[..len]);
        }
    }
    if !name.is_empty() {
        let _ = write_all(stdio::STDOUT, b" ");
        let _ = write_all(stdio::STDOUT, name);
    }
    let _ = write_all(stdio::STDOUT, b"\n");
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let mut want = [false; 3];
    let mut files = [&b""[..]; 8];
    let mut nfiles = 0;
    for word in words {
        if word.len() > 1 && word[0] == b'-' && word[1..].iter().all(|b| matches!(b, b'l' | b'w' | b'c')) {
            for &b in &word[1..] {
                want[match b { b'l' => 0, b'w' => 1, _ => 2 }] = true;
            }
        } else if nfiles < files.len() {
            files[nfiles] = word;
            nfiles += 1;
        } else {
            complain(b"wc", b"too many files");
            libivoire::exit(2);
        }
    }
    if want == [false; 3] {
        want = [true; 3];
    }
    let mut status = 0;
    if nfiles == 0 {
        match count(stdio::STDIN) {
            Ok(counts) => show(&counts, want, b""),
            Err(what) => {
                complain(b"wc", what);
                status = 1;
            }
        }
        libivoire::exit(status);
    }
    let mut total = Counts::default();
    for &name in &files[..nfiles] {
        let file = if name == b"-" { stdio::STDIN as i64 } else { open_path(name, open::READ) };
        if file < 0 {
            complain(name, error_text(file));
            status = 1;
            continue;
        }
        match count(file as u64) {
            Ok(counts) => {
                show(&counts, want, name);
                total.add(&counts);
            }
            Err(what) => {
                complain(name, what);
                status = 1;
            }
        }
        if name != b"-" {
            cap_close(file as u64);
        }
    }
    if nfiles > 1 {
        show(&total, want, b"total");
    }
    libivoire::exit(status)
}
