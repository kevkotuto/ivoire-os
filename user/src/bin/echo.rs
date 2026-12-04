//! `echo [-n] words...`: the words separated by one space, then a newline (not with `-n`).
#![no_std]
#![no_main]

use libivoire::{argv, stdio, write_all};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next(); // the command's name
    let mut newline = true;
    let mut first = true;
    let mut options = true;
    for word in words {
        if options && word == b"-n" {
            newline = false;
            continue;
        }
        options = false;
        if !first && !write_all(stdio::STDOUT, b" ") {
            libivoire::exit(1);
        }
        first = false;
        if !write_all(stdio::STDOUT, word) {
            libivoire::exit(1);
        }
    }
    if newline && !write_all(stdio::STDOUT, b"\n") {
        libivoire::exit(1);
    }
    libivoire::exit(0)
}
