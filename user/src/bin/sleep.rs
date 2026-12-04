//! `sleep seconds`: wait (0 to 3600 whole seconds). Exit 0; 2 for a missing or bad number. A stage that waits, for pipelines.
#![no_std]
#![no_main]

use libivoire::{argv, complain, sleep_ticks};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let seconds = match words.next() {
        Some(word) if !word.is_empty() && word.len() <= 4 && word.iter().all(u8::is_ascii_digit) => word.iter().fold(0u64, |n, &b| n * 10 + u64::from(b - b'0')),
        _ => {
            complain(b"sleep", b"usage: sleep seconds (0 to 3600)");
            libivoire::exit(2)
        }
    };
    if seconds > 3600 {
        complain(b"sleep", b"too long (3600 seconds at most)");
        libivoire::exit(2);
    }
    sleep_ticks(seconds * 100);
    libivoire::exit(0)
}
