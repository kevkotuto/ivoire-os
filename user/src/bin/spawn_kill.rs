//! Killing running and parked processes, and a wait that really blocks and restarts. Capabilities: 0 = Console, 1 = Spawner.
//! Exit code = number of the first failed check.
#![no_std]
#![no_main]

use libivoire::{check, initial_handle, kill, program, rights, spawn, wait, yield_now, KILLED_BY_CAPABILITY};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let spawner = initial_handle(1);
    let mut status = 0i64;
    // a running child that never ends is killed
    let a = spawn(spawner, program::SPIN, &[]);
    check!(1, a > 0);
    let a = a as u64;
    check!(2, kill(a) == 0);
    check!(3, wait(a, &mut status) == 0 && status == KILLED_BY_CAPABILITY);
    // a child parked in `wait` for a process that never ends is killed while parked
    let spinner = spawn(spawner, program::SPIN, &[]);
    check!(4, spinner > 0);
    let spinner = spinner as u64;
    let waiter = spawn(spawner, program::WAIT_CAP0, &[(spinner, rights::WAIT)]);
    check!(5, waiter > 0);
    let waiter = waiter as u64;
    for _ in 0..50 {
        yield_now(); // let the waiter run and park
    }
    check!(6, kill(waiter) == 0);
    check!(7, wait(waiter, &mut status) == 0 && status == KILLED_BY_CAPABILITY);
    check!(8, kill(spinner) == 0);
    check!(9, wait(spinner, &mut status) == 0 && status == KILLED_BY_CAPABILITY);
    // a waiter that blocks, is woken when its target exits, restarts its call and relays the status (9)
    let target = spawn(spawner, program::YIELD_THEN_EXIT, &[]);
    check!(10, target > 0);
    let relay = spawn(spawner, program::WAIT_CAP0, &[(target as u64, rights::WAIT)]);
    check!(11, relay > 0);
    check!(12, wait(relay as u64, &mut status) == 0 && status == 9);
    check!(13, wait(target as u64, &mut status) == 0 && status == 9); // the target's status is still readable
    libivoire::exit(0)
}
