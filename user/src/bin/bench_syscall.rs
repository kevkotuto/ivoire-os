//! `bench_syscall [ticks]`: system call throughput, `getpid` in a loop (the cheapest call: no capability, no copy).
//! The clock is read once per 1024 calls, so its own cost is under 0.1 %.
#![no_std]
#![no_main]

#[path = "../bench_common.rs"]
mod common;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let (_, window) = common::mode_and_ticks(&mut block, common::DEFAULT_TICKS);
    let start = common::sync_tick();
    let mut calls = 0u64;
    loop {
        for _ in 0..1024 {
            core::hint::black_box(libivoire::getpid());
        }
        calls += 1024;
        let elapsed = common::now() - start;
        if elapsed >= window {
            common::emit(b"syscall_getpid", calls, elapsed, b"calls");
        }
    }
}
