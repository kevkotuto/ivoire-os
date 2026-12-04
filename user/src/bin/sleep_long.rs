//! Sleeps (almost) for ever: only `kill` ends it early.
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    libivoire::sleep_ticks(1_000_000);
    libivoire::exit(0)
}
