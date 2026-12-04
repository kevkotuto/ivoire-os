//! Instruction-cache coherence from EL0: `patched` is a function in a page of its own that the kernel rewrites between
//! calls (a `mov x0, #n; ret`). The function runs hot first, so its lines are in the instruction cache when the kernel
//! rewrites it. Exit code = number of calls that still returned an old value (0 = coherent).
#![no_std]
#![no_main]

core::arch::global_asm!(
    ".section .text.patched,\"ax\"",
    ".balign 4096",
    ".global patched",
    "patched:",
    "mov x0, #0",
    "ret",
    ".balign 4096",
    ".text",
);

unsafe extern "C" {
    fn patched() -> u64;
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let address = patched as *const () as usize as u64;
    let mut stale = 0;
    for round in 1..=64u64 {
        // Warm up: the old instruction is fetched many times so its cache line is certainly resident.
        for _ in 0..200 {
            // Safety: calls a leaf function of this program that clobbers only x0.
            core::hint::black_box(unsafe { patched() });
        }
        if libivoire::syscall2(libivoire::SYS_TEST_PATCH_CODE, address, round) != 0 {
            libivoire::exit(1000); // the kernel refused the patch: not armed or bad address
        }
        // Safety: as above.
        if unsafe { patched() } != round {
            stale += 1;
        }
    }
    libivoire::exit(stale)
}
