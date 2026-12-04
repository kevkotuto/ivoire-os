//! Yields twenty times, then exits with 9: gives a waiter something to wait for.
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    for _ in 0..20 {
        libivoire::yield_now();
    }
    libivoire::exit(9)
}
