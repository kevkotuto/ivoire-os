//! Checks `.rodata`, initialised `.data` and zeroed `.bss` as seen from EL0; exit code 0 = all correct.
#![no_std]
#![no_main]

static RODATA: [u8; 4] = [1, 2, 3, 4];
static mut DATA: [u32; 4] = [0xdead_beef, 2, 3, 4];
static mut BSS: [u64; 1024] = [0; 1024];

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    // Safety: single thread, no aliasing: the statics are only touched here.
    let code = unsafe {
        // Volatile reads: the compiler must not fold the initial values away, they have to come from the loaded image.
        let data = core::ptr::addr_of_mut!(DATA) as *mut u32;
        let bss = core::ptr::addr_of_mut!(BSS) as *mut u64;
        if core::hint::black_box(RODATA)[3] != 4 {
            1
        } else if core::ptr::read_volatile(data) != 0xdead_beef || core::ptr::read_volatile(data.add(3)) != 4 {
            2
        } else if (0..1024).any(|i| core::ptr::read_volatile(bss.add(i)) != 0) {
            3
        } else {
            core::ptr::write_volatile(bss.add(1023), 7);
            core::ptr::write_volatile(data.add(1), 9);
            if core::ptr::read_volatile(bss.add(1023)) == 7 && core::ptr::read_volatile(data.add(1)) == 9 { 0 } else { 4 }
        }
    };
    libivoire::exit(code)
}
