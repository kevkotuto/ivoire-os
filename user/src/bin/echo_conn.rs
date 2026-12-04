//! One connection of the echo service. Capability 0 = the connected socket. Echoes everything until the peer closes, exits 0.
#![no_std]
#![no_main]

use libivoire::{initial_handle, read, write_all};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let socket = initial_handle(0);
    let mut buffer = [0u8; 256];
    loop {
        let count = read(socket, &mut buffer);
        if count == 0 {
            libivoire::exit(0); // the peer closed: end of the conversation
        }
        if count < 0 || !write_all(socket, &buffer[..count as usize]) {
            libivoire::exit(1);
        }
    }
}
