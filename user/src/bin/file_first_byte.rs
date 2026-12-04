//! Capability 0 = a readable file. Exits with its first byte (255 when it cannot read).
#![no_std]
#![no_main]

use libivoire::{initial_handle, pread};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut byte = [0u8; 1];
    let got = pread(initial_handle(0), &mut byte, 0);
    libivoire::exit(if got == 1 { i32::from(byte[0]) } else { 255 })
}
