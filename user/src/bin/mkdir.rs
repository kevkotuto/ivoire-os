//! `mkdir [-p] [--] directories...`: creates directories. Without `-p` the parent must exist and the name must be new ("file
//! exists"). With `-p` every missing component is created and one that already exists is fine if it is a directory. At most 8
//! names. Needs a working directory (and root) that allow writing. Exit 0; 1 if a name failed (the others are still tried); 2 for
//! bad usage.
#![no_std]
#![no_main]

#[path = "../fsops.rs"]
mod fsops;
#[path = "../fsutil.rs"]
mod fsutil;

use libivoire::{argv, complain};

const EEXIST: i64 = -17;

/// `mkdir -p`: true when every component exists as a directory at the end.
fn make_all(path: &[u8]) -> bool {
    for end in fsutil::Prefixes::new(path) {
        let prefix = &path[..end];
        let made = fsops::make_dir(prefix);
        if made == 0 {
            continue;
        }
        if made == EEXIST && fsops::is_dir(prefix) {
            continue;
        }
        complain(prefix, if made == EEXIST { b"not a directory" } else { fsops::describe(made) });
        return false;
    }
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let mut parents = false;
    let mut names = [&b""[..]; 8];
    let mut count = 0;
    let mut flags = true;
    for word in words {
        if flags && word == b"--" {
            flags = false;
        } else if flags && word == b"-p" {
            parents = true;
        } else if flags && word.len() > 1 && word[0] == b'-' {
            complain(word, b"unknown option (mkdir [-p] directories...)");
            libivoire::exit(2);
        } else if count < names.len() {
            names[count] = word;
            count += 1;
        } else {
            complain(b"mkdir", b"too many names (8 at most)");
            libivoire::exit(2);
        }
    }
    if count == 0 {
        complain(b"mkdir", b"usage: mkdir [-p] directories...");
        libivoire::exit(2);
    }
    let mut status = 0;
    for &name in &names[..count] {
        if parents {
            if !make_all(name) {
                status = 1;
            }
        } else {
            let made = fsops::make_dir(name);
            if made < 0 {
                complain(name, fsops::describe(made));
                status = 1;
            }
        }
    }
    libivoire::exit(status)
}
