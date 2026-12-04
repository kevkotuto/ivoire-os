//! `mv [--] source target` or `mv [--] source... directory`: moves files (not directories): a copy, then the source is removed.
//! It is NOT atomic: if the removal fails after the copy, both names exist and `mv` says so. A source and a target that are the
//! same file (even under two names) are refused before anything is touched. Never removes the source when the copy failed. At
//! most 8 sources. Needs a working directory (and root) that allow writing. No options.
//! Exit 0; 1 if a move failed (the others are still made); 2 for bad usage.
#![no_std]
#![no_main]

#[path = "../fsops.rs"]
mod fsops;
#[path = "../fsutil.rs"]
mod fsutil;

use fsops::Side;
use libivoire::{argv, complain};

const MAX_SOURCES: usize = 8;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let mut operands = [&b""[..]; MAX_SOURCES + 1];
    let mut count = 0;
    let mut flags = true;
    for word in words {
        if flags && word == b"--" {
            flags = false;
        } else if flags && word.len() > 1 && word[0] == b'-' {
            complain(word, b"unknown option (mv source target | mv source... directory)");
            libivoire::exit(2);
        } else if count < operands.len() {
            operands[count] = word;
            count += 1;
        } else {
            complain(b"mv", b"too many sources (8 at most)");
            libivoire::exit(2);
        }
    }
    if count < 2 {
        complain(b"mv", b"usage: mv source target | mv source... directory");
        libivoire::exit(2);
    }
    let (sources, target) = (&operands[..count - 1], operands[count - 1]);
    let into_directory = fsops::is_dir(target);
    if sources.len() > 1 && !into_directory {
        complain(target, b"not a directory");
        libivoire::exit(2);
    }
    let mut status = 0;
    for &source in sources {
        match fsops::stat(source) {
            Ok([2, ..]) => {
                complain(source, b"is a directory (mv moves files only)");
                status = 1;
                continue;
            }
            Ok(_) => {}
            Err(errno) => {
                complain(source, fsops::describe(errno));
                status = 1;
                continue;
            }
        }
        let mut path = [0u8; fsutil::PATH_MAX];
        let destination: &[u8] = if into_directory {
            let name = fsutil::basename(source);
            if name.is_empty() {
                complain(source, b"has no file name");
                status = 1;
                continue;
            }
            match fsutil::join(target, name, &mut path) {
                Ok(len) => &path[..len],
                Err(_) => {
                    complain(source, b"target path too long");
                    status = 1;
                    continue;
                }
            }
        } else {
            target
        };
        match fsops::same_file(source, destination) {
            Ok(false) => {}
            Ok(true) => {
                complain(destination, b"same file as the source, nothing done");
                status = 1;
                continue;
            }
            Err(errno) => {
                complain(destination, fsops::describe(errno));
                status = 1;
                continue;
            }
        }
        if let Err((side, errno)) = fsops::copy(source, destination) {
            complain(if side == Side::Source { source } else { destination }, fsops::describe(errno));
            status = 1;
            continue; // the source stays
        }
        let removed = fsops::remove(source);
        if removed < 0 {
            complain(source, b"copied, but could not be removed:");
            complain(source, fsops::describe(removed));
            status = 1;
        }
    }
    libivoire::exit(status)
}
