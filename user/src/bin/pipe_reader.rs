//! Capability 0 = read end. Blocks in `read` (the parent never writes): only `kill` ends it.
#![no_std]
#![no_main]

use libivoire::{initial_handle, read};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut buffer = [0u8; 8];
    let got = read(initial_handle(0), &mut buffer);
    libivoire::exit(if got == 0 { 0 } else { 1 }) // end of file would be 0: the test never lets it happen
}
