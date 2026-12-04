use core::arch::asm;

#[path = "mmu.rs"] pub mod mmu;
#[path = "timer.rs"] pub mod timer;
#[path = "pagetable.rs"] pub mod pagetable;

#[cfg(target_os = "none")]
core::arch::global_asm!(
    include_str!("boot.S"),
    poison = const cfg!(any(feature = "poison-bss", feature = "missing-bss-clear")) as u8,
    skip_clear = const cfg!(feature = "missing-bss-clear") as u8,
);
#[cfg(target_os = "none")]
core::arch::global_asm!(include_str!("vectors.S"));
#[cfg(target_os = "none")]
core::arch::global_asm!(include_str!("frame_check.S"));
#[cfg(target_os = "none")]
core::arch::global_asm!(include_str!("thread_regcheck.S"));
#[cfg(target_os = "none")]
core::arch::global_asm!(include_str!("el0_programs.S"));
#[cfg(all(target_os = "none", any(feature = "test-trap", feature = "test-double-fault",
    feature = "test-exception-stack-overflow")))]
core::arch::global_asm!(include_str!("trap.S"));
#[cfg(all(target_os = "none", any(
    feature = "test-fault-low-identity", feature = "test-fault-stack-guard", feature = "test-fault-stack-top-guard",
    feature = "test-fault-write-text", feature = "test-fault-write-rodata", feature = "test-fault-exec-data",
    feature = "test-fault-wxn-exec", feature = "test-fault-unmapped", feature = "test-fault-null",
    feature = "witness-rodata-rw", feature = "test-stack-overflow", feature = "test-double-fault",
    feature = "test-exception-stack-overflow", feature = "test-thread-stack-overflow", feature = "test-fault-write-dtb", feature = "test-fault-past-dtb")))]
core::arch::global_asm!(include_str!("faults.S"));

pub fn registers() -> [u64; 4] {
    let (el, spsel, sp, sctlr);
    // Safety: called at EL1, on AArch64, with a valid aligned kernel stack.
    unsafe {
        asm!("mrs {0}, CurrentEL", "mrs {1}, SPSel", "mov {2}, sp", "mrs {3}, SCTLR_EL1",
             out(reg) el, out(reg) spsel, out(reg) sp, out(reg) sctlr,
             options(nomem, nostack, preserves_flags));
    }
    [el, spsel, sp, sctlr]
}

pub fn halt() -> ! {
    loop {
        // Safety: privileged wait at EL1; no interrupts are enabled in this lot.
        unsafe { asm!("wfi", options(nomem, nostack, preserves_flags)) };
    }
}

/// Current stack pointer (SP_EL1 inside a handler, SP_EL0 in kernel code).
pub fn sp() -> u64 {
    let value: u64;
    // Safety: reads the stack pointer register only.
    unsafe { asm!("mov {0}, sp", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// DAIF as stored in `[9:6]` of the register value (D, A, I, F).
pub fn daif() -> u64 {
    let value: u64;
    // Safety: system register read at EL1.
    unsafe { asm!("mrs {0}, DAIF", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Unmask IRQs and synchronize so a pending interrupt can be taken (`isb` is required by the architecture).
pub fn irq_unmask() {
    // Safety: the caller owns the interrupt state. No `nomem`: the asm is a compiler barrier, so earlier
    // stores to state shared with the handler cannot be moved after the point where IRQs become deliverable.
    unsafe { asm!("msr daifclr, #2", "isb", options(nostack)) };
}

pub fn irq_mask() {
    // Safety: masking is always sound; `isb` makes it effective before the next instruction, and the asm is
    // a compiler barrier (no `nomem`) so later loads of handler state are not hoisted above it.
    unsafe { asm!("msr daifset, #2", "isb", options(nostack)) };
}

/// Mask IRQs and return the previous DAIF value (for a critical section on this CPU).
pub fn irq_save() -> u64 {
    let saved: u64;
    // Safety: system register access at EL1; the asm is a compiler barrier (no `nomem`).
    unsafe { asm!("mrs {0}, DAIF", "msr daifset, #2", "isb", out(reg) saved, options(nostack)) };
    saved
}

/// Restore the DAIF value returned by `irq_save`.
pub fn irq_restore(saved: u64) {
    // Safety: restores exactly the state `irq_save` observed.
    unsafe { asm!("msr DAIF, {0}", "isb", in(reg) saved, options(nostack)) };
}

#[allow(dead_code)]
pub fn fiq_unmask() {
    // Safety: see `irq_unmask`.
    unsafe { asm!("msr daifclr, #1", "isb", options(nostack)) };
}

/// Saved register state of an interrupted context (see `vectors.S`, 272 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct Frame {
    pub x: [u64; 31],
    pub sp_el0: u64,
    pub elr: u64,
    pub spsr: u64,
}

const _: () = assert!(core::mem::size_of::<Frame>() == 272);
