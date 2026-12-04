//! Memory sweep over the whole `brk` heap (256 pages = 1 MiB, the kernel's maximum), 8 bytes at a time.
//! `bench_mem write [ticks]`: passes that store a u64 per word. `bench_mem read [ticks]`: passes that sum the words.
//! The first pass also pays for the first touch of every page (brk maps them); the other passes are steady state.
#![no_std]
#![no_main]

use libivoire::brk;

#[path = "../bench_common.rs"]
mod common;

const WORDS: usize = 256 * 4096 / 8;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let (mode, window) = common::mode_and_ticks(&mut block, common::DEFAULT_TICKS);
    let (name, writing): (&[u8], bool) = match mode {
        b"write" => (b"mem_write", true),
        b"read" => (b"mem_read", false),
        _ => common::usage(b"usage: bench_mem write|read [ticks]"),
    };
    let base = brk(0);
    if base <= 0 || brk(base as u64 + (WORDS * 8) as u64) < 0 {
        libivoire::complain(b"bench_mem", b"brk failed");
        libivoire::exit(1);
    }
    let heap = base as *mut u64;
    let mut sum = 0u64;
    let start = common::sync_tick();
    let mut passes = 0u64;
    loop {
        // Safety: [base, base + 1 MiB) was just mapped read/write by brk and belongs to this process alone.
        unsafe {
            if writing {
                for word in 0..WORDS {
                    core::ptr::write_volatile(heap.add(word), (word as u64) ^ passes);
                }
            } else {
                for word in 0..WORDS {
                    sum = sum.wrapping_add(core::ptr::read_volatile(heap.add(word)));
                }
            }
        }
        passes += 1;
        let elapsed = common::now() - start;
        if elapsed >= window {
            core::hint::black_box(sum);
            common::emit(name, passes * (WORDS as u64) * 8, elapsed, b"bytes");
        }
    }
}
