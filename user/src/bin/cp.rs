//! `cp [--] source target` or `cp [--] source... directory`: copies files (not directories). A target that is a directory receives
//! the source under its base name; an existing target file is overwritten in place and cut to the copied length (copying a file
//! onto itself changes nothing). At most 8 sources. A copy that fails half-way removes a target it created; an existing target
//! may then hold a mix of old and new bytes. Needs a working directory (and root) that allow writing. No options.
//! Exit 0; 1 if a copy failed (the others are still made); 2 for bad usage.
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
            complain(word, b"unknown option (cp source target | cp source... directory)");
            libivoire::exit(2);
        } else if count < operands.len() {
            operands[count] = word;
            count += 1;
        } else {
            complain(b"cp", b"too many sources (8 at most)");
            libivoire::exit(2);
        }
    }
    if count < 2 {
        complain(b"cp", b"usage: cp source target | cp source... directory");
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
        if let Err((side, errno)) = fsops::copy(source, destination) {
            complain(if side == Side::Source { source } else { destination }, fsops::describe(errno));
            status = 1;
        }
    }
    libivoire::exit(status)
}
