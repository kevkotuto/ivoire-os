//! `status N`: exit with the number N (0 to 255). A missing or bad number exits 2: a test tool for `$?`.
#![no_std]
#![no_main]

use libivoire::argv;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let code = match words.next() {
        Some(word) if !word.is_empty() && word.len() <= 3 && word.iter().all(u8::is_ascii_digit) => {
            word.iter().fold(0u32, |n, &b| n * 10 + u32::from(b - b'0'))
        }
        _ => 2,
    };
    libivoire::exit(if code > 255 { 2 } else { code as i32 })
}
