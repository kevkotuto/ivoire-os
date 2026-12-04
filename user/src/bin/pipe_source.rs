//! Capability 0 = write end of a pipe. Writes 400 rounds of the alphabet (10400 bytes: more than a pipe holds, so it blocks
//! when the pipe is full and restarts when a reader makes room) and exits 0.
#![no_std]
#![no_main]

use libivoire::{initial_handle, write_all};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut round = [0u8; 26];
    for (i, byte) in round.iter_mut().enumerate() {
        *byte = b'a' + i as u8;
    }
    for _ in 0..400 {
        if !write_all(initial_handle(0), &round) {
            libivoire::exit(1);
        }
    }
    libivoire::exit(0)
}
