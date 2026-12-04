//! Capability 0 = read end, 1 = write end. Upper-cases everything it reads until end of file, then exits 0.
#![no_std]
#![no_main]

use libivoire::{initial_handle, read, write_all};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut buffer = [0u8; 100];
    loop {
        let count = read(initial_handle(0), &mut buffer);
        if count < 0 {
            libivoire::exit(1);
        }
        if count == 0 {
            libivoire::exit(0);
        }
        let chunk = &mut buffer[..count as usize];
        chunk.make_ascii_uppercase();
        if !write_all(initial_handle(1), chunk) {
            libivoire::exit(2);
        }
    }
}
