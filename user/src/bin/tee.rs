//! `tee [-a] [--] [files...]`: stdin copied to stdout and to each file (created, emptied first; `-a` appends instead). At most 4
//! files. A file that cannot be opened or written is reported once and skipped; the others, and stdout, still get everything.
//! Creating a file needs a working directory that allows writing. Exit 0; 1 if a file failed, stdout closed or stdin could not be
//! read; 2 for bad usage.
#![no_std]
#![no_main]

#[path = "../fsops.rs"]
mod fsops;

use libivoire::{argv, cap_close, complain, open, open_path, read, stdio, write, write_all};

const MAX_FILES: usize = 4;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let mut append = false;
    let mut names = [&b""[..]; MAX_FILES];
    let mut nnames = 0;
    let mut flags = true;
    for word in words {
        if flags && word == b"--" {
            flags = false;
        } else if flags && word == b"-a" {
            append = true;
        } else if flags && word.len() > 1 && word[0] == b'-' {
            complain(word, b"unknown option (tee [-a] [files...])");
            libivoire::exit(2);
        } else if nnames < MAX_FILES {
            names[nnames] = word;
            nnames += 1;
        } else {
            complain(b"tee", b"too many files (4 at most)");
            libivoire::exit(2);
        }
    }
    let mut status = 0;
    let mut handles = [0u64; MAX_FILES];
    let mut live = [false; MAX_FILES];
    let flags = open::CREATE | open::WRITE | if append { open::APPEND } else { open::TRUNC };
    for i in 0..nnames {
        let file = open_path(names[i], flags);
        if file < 0 {
            complain(names[i], fsops::describe(file));
            status = 1;
        } else {
            handles[i] = file as u64;
            live[i] = true;
        }
    }
    let mut to_stdout = true;
    let mut buffer = [0u8; 256];
    loop {
        let got = read(stdio::STDIN, &mut buffer);
        if got < 0 {
            complain(b"tee", fsops::describe(got));
            status = 1;
            break;
        }
        if got == 0 {
            break;
        }
        let chunk = &buffer[..got as usize];
        if to_stdout && !write_all(stdio::STDOUT, chunk) {
            to_stdout = false; // the files still get everything
            status = 1;
        }
        for i in 0..nnames {
            if live[i] {
                let mut rest = chunk;
                while !rest.is_empty() {
                    let done = write(handles[i], rest);
                    if done <= 0 {
                        complain(names[i], fsops::describe(if done < 0 { done } else { libivoire::EINVAL }));
                        live[i] = false;
                        status = 1;
                        break;
                    }
                    rest = &rest[done as usize..];
                }
            }
        }
        if !to_stdout && !live.iter().any(|&l| l) {
            break; // nobody is left to write to
        }
    }
    for i in 0..nnames {
        if handles[i] != 0 {
            cap_close(handles[i]);
        }
    }
    libivoire::exit(status)
}
