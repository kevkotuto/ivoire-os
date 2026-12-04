//! The kernel gave this process a budget of 3 *live* children. Capabilities: 0 = Console, 1 = Spawner.
//! A child that ends gives its place back; one that is still alive keeps it.
#![no_std]
#![no_main]

use libivoire::{check, initial_handle, kill, program, spawn, wait, EAGAIN};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let spawner = initial_handle(1);
    let mut status = 0i64;
    let mut live = [0u64; 3];
    for (round, slot) in live.iter_mut().enumerate() {
        let child = spawn(spawner, program::SPIN, &[]);
        check!(1 + round as i32, child > 0);
        *slot = child as u64;
    }
    check!(10, spawn(spawner, program::HELLO_EXIT, &[]) == EAGAIN); // three are alive: no fourth
    check!(11, kill(live[0]) == 0 && wait(live[0], &mut status) == 0);
    // the place is free again as soon as the child has ended
    let child = spawn(spawner, program::HELLO_EXIT, &[]);
    check!(12, child > 0 && wait(child as u64, &mut status) == 0 && status == 42);
    // finished children do not count: ten short-lived ones in a row fit in a budget of three
    for _ in 0..10 {
        let child = spawn(spawner, program::HELLO_EXIT, &[]);
        check!(13, child > 0 && wait(child as u64, &mut status) == 0);
    }
    check!(14, kill(live[1]) == 0 && kill(live[2]) == 0);
    check!(15, wait(live[1], &mut status) == 0 && wait(live[2], &mut status) == 0);
    libivoire::exit(0)
}
