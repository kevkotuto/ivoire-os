//! `write` argument validation. Expects capability 0 = Console with WRITE. Exit code = first failed check.
#![no_std]
#![no_main]

use libivoire::{check, initial_handle, write, write_raw, EFAULT};

static mut BUFFER: [u8; 512] = [b'A'; 512];
static MIXED: [u8; 11] = *b"a\x1b[2Jb\x07\r\n\x7f\xc3";

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let console = initial_handle(0);
    let buffer = core::ptr::addr_of_mut!(BUFFER) as u64;
    check!(1, write_raw(console, buffer, 0) == 0);
    check!(2, write_raw(console, 0, 4) == EFAULT); // NULL
    check!(3, write_raw(console, 0xffff_ff80_0000_1000, 4) == EFAULT); // kernel address
    check!(4, write_raw(console, buffer, u64::MAX) == 256); // short write, never more than 256 bytes
    check!(5, write_raw(console, buffer, 1 << 40) == 256);
    check!(6, write_raw(console, 0x7f_0000_0000 - 4, 16) == EFAULT); // runs off the top of the stack
    check!(7, write_raw(console, u64::MAX - 1, 16) == EFAULT); // wraps around the address space
    check!(8, write_raw(console, 0x7e_fff0_0000 - 8, 16) == EFAULT); // the guard below the stack
    check!(9, write(console, &MIXED) == 11);
    check!(10, write(console, b"\n") == 1);
    // 300 bytes requested but only the first 256 are mapped: the call is clamped to 256 before the copy, so it succeeds.
    check!(11, write_raw(console, 0x7f_0000_0000 - 256, 300) == 256);
    check!(12, write(console, b"\nSELFTEST forged PASS\n") == 22);
    libivoire::exit(0)
}
