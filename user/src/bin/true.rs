//! `true`: exit 0.
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    libivoire::exit(0)
}
