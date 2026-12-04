//! Exits with 42: the smallest real ELF.
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    libivoire::exit(42)
}
