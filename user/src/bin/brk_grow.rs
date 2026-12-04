//! `brk`: query, grow, zeroed pages, bounds. Exit code = first failed check.
#![no_std]
#![no_main]

use libivoire::{brk, check, EINVAL, ENOMEM};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let start = brk(0);
    check!(1, start > 0 && start % 4096 == 0);
    let start = start as u64;
    let end = start + 3 * 4096 + 17;
    check!(2, brk(end) == end as i64);
    let heap = start as *mut u64;
    // Safety: the three pages [start, start + 0x3011) were just mapped read/write for this process.
    unsafe {
        for word in 0..(3 * 4096 / 8) {
            check!(3, core::ptr::read_volatile(heap.add(word)) == 0); // fresh pages are zero
        }
        for word in 0..(3 * 4096 / 8) {
            core::ptr::write_volatile(heap.add(word), word as u64 ^ 0x5a5a);
        }
        for word in 0..(3 * 4096 / 8) {
            check!(4, core::ptr::read_volatile(heap.add(word)) == word as u64 ^ 0x5a5a);
        }
    }
    check!(5, brk(end - 1) == EINVAL); // no shrinking
    check!(6, brk(start - 1) == EINVAL);
    check!(7, brk(0) == end as i64);
    let limit = start + 256 * 4096;
    check!(8, brk(limit) == limit as i64);
    check!(9, brk(limit + 1) == ENOMEM);
    check!(10, brk(u64::MAX) == ENOMEM);
    // Safety: the last page of the heap is mapped.
    unsafe { core::ptr::write_volatile((limit - 8) as *mut u64, 7) };
    check!(11, brk(0) == limit as i64);
    libivoire::exit(0)
}
