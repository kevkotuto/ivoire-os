//! Writes to its own `.rodata`: the kernel must kill the process (data abort, permission).
#![no_std]
#![no_main]

static RODATA: [u8; 4] = [1, 2, 3, 4];

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    // Safety: deliberately invalid: the write must fault.
    unsafe { core::ptr::write_volatile(core::hint::black_box(&RODATA as *const [u8; 4] as *mut u8), 9) };
    libivoire::exit(0)
}
