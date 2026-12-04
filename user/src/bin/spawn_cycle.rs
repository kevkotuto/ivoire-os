//! A hundred spawn/wait/close cycles: nothing may accumulate in the kernel.
#![no_std]
#![no_main]

use libivoire::{cap_close, check, initial_handle, program, spawn, wait};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let spawner = initial_handle(1);
    let mut status = 0i64;
    for _ in 0..100 {
        let child = spawn(spawner, program::HELLO_EXIT, &[]);
        check!(1, child > 0);
        check!(2, wait(child as u64, &mut status) == 0 && status == 42);
        check!(3, cap_close(child as u64) == 0);
    }
    libivoire::exit(0)
}
