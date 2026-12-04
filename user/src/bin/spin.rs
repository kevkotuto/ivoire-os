//! Never exits (yielding all the time): only `kill` ends it.
#![no_std]
#![no_main]

extern crate libivoire; // the panic handler lives there

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    // Never exits, but hands the CPU back every round: the tests run without a timer tick.
    loop {
        libivoire::yield_now();
    }
}
