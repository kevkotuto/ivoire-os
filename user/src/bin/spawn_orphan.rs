//! Starts a child, closes its only capability and exits at once: the child outlives its parent and is cleaned up alone.
#![no_std]
#![no_main]

use libivoire::{cap_close, check, initial_handle, program, spawn};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let child = spawn(initial_handle(1), program::YIELD_THEN_EXIT, &[]);
    check!(1, child > 0 && cap_close(child as u64) == 0);
    libivoire::exit(0)
}
