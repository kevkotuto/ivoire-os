//! A child blocks reading an empty pipe whose write end the parent keeps; the parent kills it while it is parked.
//! Capabilities: 0 = Console, 1 = Spawner.
#![no_std]
#![no_main]

use libivoire::{check, initial_handle, kill, pipe, program, rights, spawn, wait, yield_now, KILLED_BY_CAPABILITY};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut ends = [0u64; 2];
    check!(1, pipe(&mut ends) == 0);
    let child = spawn(initial_handle(1), program::PIPE_READER, &[(ends[0], rights::READ)]);
    check!(2, child > 0);
    for _ in 0..50 {
        yield_now(); // the child runs, finds the pipe empty and parks
    }
    check!(3, kill(child as u64) == 0);
    let mut status = 0i64;
    check!(4, wait(child as u64, &mut status) == 0 && status == KILLED_BY_CAPABILITY);
    libivoire::exit(0)
}
