//! A child with whatever capability 0 its parent passed: exit 0 = it could write, 3 = no such handle, 4 = no WRITE right.
#![no_std]
#![no_main]

use libivoire::{initial_handle, write, EBADF, EPERM};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let result = write(initial_handle(0), b"child\n");
    libivoire::exit(match result {
        6 => 0,
        EBADF => 3,
        EPERM => 4,
        _ => 5,
    })
}
