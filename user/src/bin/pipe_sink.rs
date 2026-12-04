//! Capability 0 = read end. Reads to end of file; exits 0 only if it saw exactly 400 upper-case alphabets.
#![no_std]
#![no_main]

use libivoire::{initial_handle, read};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut buffer = [0u8; 64];
    let (mut count, mut sum, mut shape_ok) = (0u32, 0u32, true);
    loop {
        let got = read(initial_handle(0), &mut buffer);
        if got < 0 {
            libivoire::exit(1);
        }
        if got == 0 {
            break;
        }
        for &byte in &buffer[..got as usize] {
            shape_ok &= byte == b'A' + (count % 26) as u8;
            sum += u32::from(byte);
            count += 1;
        }
    }
    libivoire::exit(if count == 10_400 && sum == 806_000 && shape_ok { 0 } else { 2 })
}
