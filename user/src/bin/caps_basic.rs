//! Capabilities from EL0. Expects capability 0 = Console with WRITE|DUP. Exit code = number of the first failed check.
#![no_std]
#![no_main]

use libivoire::{cap_close, cap_dup, check, initial_handle, rights, write, EBADF, EINVAL, EPERM};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let console = initial_handle(0);
    check!(1, write(console, b"hi\n") == 3);
    let copy = cap_dup(console, rights::WRITE);
    check!(2, copy >= 0x1_0000);
    let copy = copy as u64;
    check!(3, write(copy, b"d\n") == 2);
    check!(4, cap_dup(copy, rights::WRITE) == EPERM); // the copy has no DUP right
    check!(5, cap_dup(console, rights::WRITE | rights::DUP | rights::KILL) == EPERM); // KILL was never held
    check!(6, cap_dup(console, 1 << 32 | rights::WRITE) == EINVAL); // rights use all 64 bits of the register
    check!(7, cap_close(copy) == 0);
    check!(8, write(copy, b"x") == EBADF); // closed
    check!(9, cap_close(copy) == EBADF);
    check!(10, write(0xdead_beef, b"x") == EBADF); // forged
    check!(11, write(console | 1 << 32, b"x") == EBADF); // the high half is not ignored
    let silent = cap_dup(console, rights::DUP); // reuses the freed slot with a new generation
    check!(12, silent > 0);
    check!(13, write(silent as u64, b"x") == EPERM); // no WRITE right
    check!(14, write(copy, b"x") == EBADF); // the stale handle does not name the new occupant of its slot
    check!(15, cap_dup(0, rights::WRITE) == EBADF); // a zero handle is never valid
    check!(16, libivoire::abi_version() == 1);
    check!(17, libivoire::clock_ticks() >= 0);
    libivoire::exit(0)
}
