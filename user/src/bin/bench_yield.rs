//! Context switches through `yield`.
//! `bench_yield alone [ticks]`: `yield` with no other runnable process (system call plus scheduler pass, no switch).
//! `bench_yield pair [ticks]`: must be the LAST stage of `bench_yield peer | bench_yield pair`: two runnable processes
//! yield to each other, so (nearly) every yield is a switch. The peer writes one byte to the pipe every 65536 yields (a
//! pipe holds 4096 bytes, so it never fills in a window) and stops when that write fails because the measurer has exited.
#![no_std]
#![no_main]

use libivoire::{stdio, write_all, yield_now};

#[path = "../bench_common.rs"]
mod common;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let (mode, window) = common::mode_and_ticks(&mut block, common::DEFAULT_TICKS);
    let name: &[u8] = match mode {
        b"peer" => loop {
            for _ in 0..65536 {
                yield_now();
            }
            if !write_all(stdio::STDOUT, b".") {
                libivoire::exit(0);
            }
        },
        b"alone" => b"yield_alone",
        b"pair" => b"yield_pair",
        _ => common::usage(b"usage: bench_yield alone|pair [ticks]  (pair: bench_yield peer | bench_yield pair)"),
    };
    let start = common::sync_tick();
    let mut yields = 0u64;
    loop {
        for _ in 0..1024 {
            yield_now();
        }
        yields += 1024;
        let elapsed = common::now() - start;
        if elapsed >= window {
            common::emit(name, yields, elapsed, b"yields");
        }
    }
}
