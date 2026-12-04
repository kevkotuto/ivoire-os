//! `cat [files...]`: the files one after the other on stdout; with no file, or `-`, stdin. Exit 0, or 1 if a file could not be
//! read (the others are still copied).
#![no_std]
#![no_main]

use libivoire::{argv, cap_close, complain, error_text, open, open_path, read, stdio, write_all};

/// Copies `from` to stdout until the end. `Err` carries what to say.
fn copy(from: u64) -> Result<(), &'static [u8]> {
    let mut buffer = [0u8; 256];
    loop {
        let got = read(from, &mut buffer);
        if got < 0 {
            return Err(error_text(got));
        }
        if got == 0 {
            return Ok(());
        }
        if !write_all(stdio::STDOUT, &buffer[..got as usize]) {
            libivoire::exit(1); // nobody reads the output any more
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let mut status = 0;
    let mut any = false;
    for name in words {
        any = true;
        if name == b"-" {
            if let Err(what) = copy(stdio::STDIN) {
                complain(b"cat: -", what);
                status = 1;
            }
            continue;
        }
        let file = open_path(name, open::READ);
        if file < 0 {
            complain(name, error_text(file));
            status = 1;
            continue;
        }
        if let Err(what) = copy(file as u64) {
            complain(name, what);
            status = 1;
        }
        cap_close(file as u64);
    }
    if !any && copy(stdio::STDIN).is_err() {
        status = 1;
    }
    libivoire::exit(status)
}
