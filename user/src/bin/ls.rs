//! `ls [directory]`: the names in the directory (the working directory by default), one per line, a `/` after directories.
//! The root is `/`. Exit 0, or 1 if the directory cannot be read.
#![no_std]
#![no_main]

use libivoire::{argv, cap_close, complain, error_text, open, open_node, readdir, stdio, write_all};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let path = words.next().unwrap_or(b"");
    if words.next().is_some() {
        complain(b"ls", b"usage: ls [directory]");
        libivoire::exit(2);
    }
    let dir = if path.is_empty() || path == b"." {
        libivoire::cap_dup(stdio::CWD, libivoire::rights::READ)
    } else if path == b"/" {
        libivoire::cap_dup(stdio::ROOT, libivoire::rights::READ)
    } else {
        open_node(path, open::READ | open::DIR)
    };
    if dir < 0 {
        complain(if path.is_empty() { b"ls" } else { path }, error_text(dir));
        libivoire::exit(1);
    }
    let mut entry = [0u8; 72];
    let mut index = 0;
    loop {
        let len = readdir(dir as u64, index, &mut entry);
        if len < 0 {
            complain(b"ls", error_text(len));
            libivoire::exit(1);
        }
        if len == 0 {
            break;
        }
        if !write_all(stdio::STDOUT, &entry[..len as usize]) || (entry[64] == 2 && !write_all(stdio::STDOUT, b"/")) || !write_all(stdio::STDOUT, b"\n") {
            libivoire::exit(1);
        }
        index += 1;
    }
    cap_close(dir as u64);
    libivoire::exit(0)
}
