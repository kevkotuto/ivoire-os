//! Capability 0 = Spawner (SPAWN|DUP). Spawns itself while the budget lasts and reports the depth reached:
//! exit code = 1 + the child's exit code, or 0 when it can no longer spawn (the first refusal ends the chain).
#![no_std]
#![no_main]

use libivoire::{program, rights, spawn, wait, EAGAIN};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let spawner = libivoire::initial_handle(0);
    let handle = spawn(spawner, program::RECURSE, &[(spawner, rights::SPAWN | rights::DUP)]);
    if handle == EAGAIN {
        libivoire::exit(0);
    }
    if handle < 0 {
        libivoire::exit(100 + (-handle) as i32);
    }
    let mut status = 0i64;
    if wait(handle as u64, &mut status) != 0 {
        libivoire::exit(99);
    }
    libivoire::exit(1 + status as i32)
}
