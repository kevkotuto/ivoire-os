//! `rm [-f] [-d] [--] files...`: removes files. A directory is refused ("is a directory") unless `-d`, which removes it when it is
//! empty ("directory not empty" otherwise); there is no recursive removal. `-f` makes a missing name no error. At most 8 names.
//! Needs a working directory (and root) that allow writing. Exit 0; 1 if a name could not be removed (the others are still
//! tried); 2 for bad usage.
#![no_std]
#![no_main]

#[path = "../fsops.rs"]
mod fsops;

use libivoire::{argv, complain};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let (mut force, mut directories) = (false, false);
    let mut names = [&b""[..]; 8];
    let mut count = 0;
    let mut flags = true;
    for word in words {
        if flags && word == b"--" {
            flags = false;
        } else if flags && word.len() > 1 && word[0] == b'-' {
            for &letter in &word[1..] {
                match letter {
                    b'f' => force = true,
                    b'd' => directories = true,
                    _ => {
                        complain(word, b"unknown option (rm [-f] [-d] files...)");
                        libivoire::exit(2);
                    }
                }
            }
        } else if count < names.len() {
            names[count] = word;
            count += 1;
        } else {
            complain(b"rm", b"too many names (8 at most)");
            libivoire::exit(2);
        }
    }
    if count == 0 {
        complain(b"rm", b"usage: rm [-f] [-d] files...");
        libivoire::exit(2);
    }
    let mut status = 0;
    for &name in &names[..count] {
        match fsops::stat(name) {
            Ok([2, ..]) if !directories => {
                complain(name, b"is a directory");
                status = 1;
                continue;
            }
            Ok(_) => {}
            Err(fsops::ENOENT) if force => continue,
            Err(errno) => {
                complain(name, fsops::describe(errno));
                status = 1;
                continue;
            }
        }
        let removed = fsops::remove(name);
        if removed < 0 {
            complain(name, fsops::describe(removed));
            status = 1;
        }
    }
    libivoire::exit(status)
}
