//! `tr [-d] [-s] [--] SET1 [SET2]`: stdin to stdout, byte by byte. Without options SET1 is translated to SET2 (position by position;
//! a short SET2 repeats its last byte); `-d` deletes the bytes of SET1; `-s` squeezes each run of a repeated byte of the last
//! set (SET2, or SET1 if there is no SET2) to one. A set is bytes with ranges `a-z` and the escapes `\n \t \r \\ \- \NNN` (octal);
//! at most 256 bytes once expanded. No classes (`[:alpha:]`), no `-c`. A set that starts with `-` goes after `--`.
//! Exit 0; 1 if the output closed or the input could not be read; 2 for bad usage.
#![no_std]
#![no_main]

#[path = "../filters.rs"]
mod filters;
#[path = "../fsops.rs"]
mod fsops;

use filters::{Tr, TrError};
use libivoire::{argv, complain, read, stdio, write_all};

fn usage(what: &[u8]) -> ! {
    complain(b"tr", what);
    libivoire::exit(2)
}

fn describe(error: TrError) -> &'static [u8] {
    match error {
        TrError::EmptySet => b"empty set",
        TrError::BadRange => b"a range goes backwards",
        TrError::BadEscape => b"bad escape (\\n \\t \\r \\\\ \\- \\NNN octal up to \\377)",
        TrError::SetTooLong => b"a set is too long (256 bytes at most once expanded)",
        TrError::MissingSet => b"missing SET2 (translation needs two sets)",
        TrError::ExtraSet => b"extra SET2 (-d takes one set; with -s the second is squeezed)",
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    const _: () = assert!(filters::SET_MAX == 256); // the message says this number
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let (mut delete, mut squeeze) = (false, false);
    let mut sets: [&[u8]; 2] = [b"", b""];
    let mut nsets = 0;
    let mut flags = true;
    for word in words {
        if flags && word == b"--" {
            flags = false;
        } else if flags && word.len() > 1 && word[0] == b'-' {
            for &letter in &word[1..] {
                match letter {
                    b'd' => delete = true,
                    b's' => squeeze = true,
                    _ => {
                        complain(word, b"unknown option (tr [-d] [-s] SET1 [SET2])");
                        libivoire::exit(2);
                    }
                }
            }
        } else if nsets < 2 {
            sets[nsets] = word;
            nsets += 1;
        } else {
            usage(b"too many operands");
        }
    }
    if nsets == 0 {
        usage(b"usage: tr [-d] [-s] SET1 [SET2]");
    }
    let mut tr = match Tr::new(delete, squeeze, sets[0], if nsets == 2 { Some(sets[1]) } else { None }) {
        Ok(tr) => tr,
        Err(error) => usage(describe(error)),
    };
    let mut input = [0u8; 256];
    let mut output = [0u8; 256];
    loop {
        let got = read(stdio::STDIN, &mut input);
        if got < 0 {
            complain(b"tr", fsops::describe(got));
            libivoire::exit(1);
        }
        if got == 0 {
            break;
        }
        let mut n = 0;
        for &byte in &input[..got as usize] {
            if let Some(out) = tr.step(byte) {
                output[n] = out;
                n += 1;
            }
        }
        if !write_all(stdio::STDOUT, &output[..n]) {
            libivoire::exit(1); // nobody reads the output any more
        }
    }
    libivoire::exit(0)
}
