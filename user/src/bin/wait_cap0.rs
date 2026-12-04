//! Waits for the process its capability 0 designates and exits with that process's status (relay). 100+ = error.
#![no_std]
#![no_main]

use libivoire::{initial_handle, wait};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut status = 0i64;
    let result = wait(initial_handle(0), &mut status);
    libivoire::exit(if result == 0 { status as i32 } else { 100 + (-result) as i32 })
}
