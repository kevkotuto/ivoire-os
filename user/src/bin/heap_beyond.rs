//! Touches the page just past the break's mapped pages: the kernel must kill the process (data abort).
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let start = libivoire::brk(0) as u64;
    libivoire::brk(start + 4096);
    // Safety: deliberately invalid: `start + 4096` is not mapped.
    unsafe { core::ptr::write_volatile((start + 4096) as *mut u64, 1) };
    libivoire::exit(0)
}
