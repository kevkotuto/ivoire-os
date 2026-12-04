//! A parent with capability 0 = Console (WRITE|DUP) and 1 = Spawner (SPAWN|DUP): the whole spawn/wait/kill contract that
//! does not block. Exit code = number of the first failed check.
#![no_std]
#![no_main]

use libivoire::{cap_close, cap_dup, check, initial_handle, kill, program, rights, spawn, wait, EBADF, EINVAL, EPERM};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let (console, spawner) = (initial_handle(0), initial_handle(1));
    let mut status = 0i64;
    let child = spawn(spawner, program::HELLO_EXIT, &[]);
    check!(1, child > 0);
    let child = child as u64;
    check!(2, wait(child, &mut status) == 0 && status == 42);
    status = 0;
    check!(3, wait(child, &mut status) == 0 && status == 42); // the status stays until the capability is closed
    check!(4, kill(child) == 0); // already gone: idempotent
    // a duplicate keeps the process's status alive after the original capability is closed
    let copy = cap_dup(child, rights::WAIT);
    check!(5, copy > 0 && cap_close(child) == 0);
    status = 0;
    check!(6, wait(copy as u64, &mut status) == 0 && status == 42 && wait(child, &mut status) == EBADF);
    check!(19, cap_close(copy as u64) == 0 && wait(copy as u64, &mut status) == EBADF);
    check!(7, spawn(spawner, 99, &[]) == EINVAL);
    check!(8, spawn(0xdead, program::HELLO_EXIT, &[]) == EBADF);
    check!(9, spawn(console, program::HELLO_EXIT, &[]) == EPERM); // a console is not a spawner (no SPAWN right)
    check!(10, spawn(spawner, program::HELLO_EXIT, &[(0xdead, rights::WRITE)]) == EBADF); // forged capability to pass
    check!(11, spawn(spawner, program::HELLO_EXIT, &[(console, rights::WRITE); 9]) == EINVAL); // too many (the limit is 8)
    // a child with no capability cannot write; with a console that has no WRITE right it cannot either
    let c = spawn(spawner, program::CHILD_PROBE, &[]);
    check!(12, c > 0 && wait(c as u64, &mut status) == 0 && status == 3);
    let c = spawn(spawner, program::CHILD_PROBE, &[(console, rights::DUP)]);
    check!(13, c > 0 && wait(c as u64, &mut status) == 0 && status == 4);
    // with a WRITE-only copy of the console it can
    let c = spawn(spawner, program::CHILD_PROBE, &[(console, rights::WRITE)]);
    check!(14, c > 0 && wait(c as u64, &mut status) == 0 && status == 0);
    // rights can only shrink on the way down, and the source must be transmissible
    check!(15, spawn(spawner, program::CHILD_PROBE, &[(console, rights::WRITE | rights::KILL)]) == EPERM);
    let plain = cap_dup(console, rights::WRITE);
    check!(16, plain > 0);
    check!(17, spawn(spawner, program::CHILD_PROBE, &[(plain as u64, rights::WRITE)]) == EPERM); // no DUP on the source
    check!(18, spawn(spawner, program::CHILD_PROBE, &[(console, 1 << 32 | rights::WRITE)]) == EINVAL);
    // a full capability table: the call fails as a whole and nothing is started
    let mut last = 0;
    for _ in 0..40 {
        last = cap_dup(console, rights::WRITE);
        if last < 0 {
            break;
        }
    }
    check!(50, last == libivoire::EMFILE);
    check!(51, spawn(spawner, program::HELLO_EXIT, &[]) == libivoire::EMFILE);
    libivoire::exit(0)
}
