//! `sleep_until`, `try_wait` and a kill that reaches a sleeper. Capabilities: 0 = Console, 1 = Spawner. Needs the scheduler tick.
#![no_std]
#![no_main]

use libivoire::{check, clock_ticks, initial_handle, kill, program, sleep_ticks, sleep_until, spawn, try_wait, wait, EAGAIN, KILLED_BY_CAPABILITY};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let spawner = initial_handle(1);
    let mut status = 0i64;
    // sleeping takes at least the asked time (ticks of 10 ms) and not unreasonably more
    let before = clock_ticks();
    check!(1, sleep_ticks(5) == 0);
    let slept = clock_ticks() - before;
    check!(2, (5..=30).contains(&slept));
    check!(3, sleep_until(0) == 0); // a deadline in the past returns at once
    // try_wait does not block: EAGAIN while the child lives, the status once it is gone
    let child = spawn(spawner, program::SPIN, &[]);
    check!(4, child > 0);
    let child = child as u64;
    check!(5, try_wait(child, &mut status) == EAGAIN);
    check!(6, kill(child) == 0 && wait(child, &mut status) == 0 && status == KILLED_BY_CAPABILITY);
    status = 0;
    check!(7, try_wait(child, &mut status) == 0 && status == KILLED_BY_CAPABILITY);
    // a kill reaches a sleeper at once: it does not wait for its deadline (ten million ticks away)
    let sleeper = spawn(spawner, program::SLEEP_LONG, &[]);
    check!(8, sleeper > 0);
    let sleeper = sleeper as u64;
    for _ in 0..10 {
        sleep_ticks(1); // let it start and go to sleep
    }
    check!(9, try_wait(sleeper, &mut status) == EAGAIN);
    let t0 = clock_ticks();
    check!(10, kill(sleeper) == 0 && wait(sleeper, &mut status) == 0 && status == KILLED_BY_CAPABILITY);
    check!(11, clock_ticks() - t0 < 50);
    libivoire::exit(0)
}
