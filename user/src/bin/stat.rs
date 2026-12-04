//! `stat [--] names...`: one line per name, `name: file, 12 bytes, 1 link` or `name: directory, 3 entries, 2 links`. At most 8
//! names. Exit 0; 1 if a name could not be examined (the others are still shown); 2 for bad usage.
#![no_std]
#![no_main]

#[path = "../fsops.rs"]
mod fsops;
#[path = "../fsutil.rs"]
mod fsutil;

use libivoire::locale::{Language, language};
use libivoire::{argv, complain, stdio, write_all};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let locale = language();
    let text = |fr: &'static str, en: &'static str| match locale {
        Language::French => fr.as_bytes(),
        Language::English => en.as_bytes(),
    };
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let mut names = [&b""[..]; 8];
    let mut count = 0;
    let mut flags = true;
    for word in words {
        if flags && word == b"--" {
            flags = false;
        } else if flags && word.len() > 1 && word[0] == b'-' {
            complain(word, text("option inconnue (stat noms...)", "unknown option (stat names...)"));
            libivoire::exit(2);
        } else if count < names.len() {
            names[count] = word;
            count += 1;
        } else {
            complain(b"stat", text("trop de noms (8 au maximum)", "too many names (8 at most)"));
            libivoire::exit(2);
        }
    }
    if count == 0 {
        complain(b"stat", text("usage : stat noms...", "usage: stat names..."));
        libivoire::exit(2);
    }
    let mut status = 0;
    for &name in &names[..count] {
        match fsops::stat(name) {
            Ok([kind, size, links]) => {
                let mut text = [0u8; 96];
                let len = fsutil::format_stat(kind, size, links, locale == Language::French, &mut text);
                if !(write_all(stdio::STDOUT, name) && write_all(stdio::STDOUT, b": ") && write_all(stdio::STDOUT, &text[..len]) && write_all(stdio::STDOUT, b"\n")) {
                    libivoire::exit(1); // nobody reads the output any more
                }
            }
            Err(errno) => {
                complain(name, fsops::describe(errno));
                status = 1;
            }
        }
    }
    libivoire::exit(status)
}
