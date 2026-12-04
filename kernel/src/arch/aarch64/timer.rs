//! EL1 physical timer (CNTP): the architected timer wired to PPI 14 / INTID 30 on QEMU `virt`.
use core::arch::asm;

pub fn frequency() -> u64 {
    let value: u64;
    // Safety: CNTFRQ_EL0 is readable at EL1.
    unsafe { asm!("mrs {0}, CNTFRQ_EL0", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Physical counter, ordered after earlier instructions by the `isb`.
pub fn counter() -> u64 {
    let value: u64;
    // Safety: CNTPCT_EL0 is readable at EL1.
    unsafe { asm!("isb", "mrs {0}, CNTPCT_EL0", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Start the timer: fire once `ticks` counter ticks from now (ENABLE = 1, IMASK = 0).
pub fn start(ticks: u64) {
    // Safety: programs the EL1 physical timer registers, which nothing else uses. No `nomem`: ordered
    // with respect to the surrounding stores to state the interrupt handler reads.
    unsafe { asm!("msr CNTP_TVAL_EL0, {0}", "msr CNTP_CTL_EL0, {1}", "isb", in(reg) ticks, in(reg) 1u64, options(nostack)) };
}

/// Fire when the physical counter reaches `compare` (ENABLE = 1, IMASK = 0). Re-arming with `previous + period`
/// keeps the tick free of accumulated drift, whatever the interrupt latency.
pub fn start_at(compare: u64) {
    // Safety: programs the EL1 physical timer registers, which nothing else uses (see `start`).
    unsafe { asm!("msr CNTP_CVAL_EL0, {0}", "msr CNTP_CTL_EL0, {1}", "isb", in(reg) compare, in(reg) 1u64, options(nostack)) };
}

/// Disable the timer so its interrupt line is deasserted: always do this before the end-of-interrupt.
/// (ISTATUS is UNKNOWN while ENABLE = 0; on real hardware the GIC may need time to see the line drop, which
/// TCG hides: see the limits in the lot status.)
pub fn stop() {
    // Safety: see `start`.
    unsafe { asm!("msr CNTP_CTL_EL0, xzr", "isb", options(nostack)) };
}

/// `CNTP_CTL_EL0.ISTATUS`: the timer condition is met (set even when IMASK = 1).
pub fn fired() -> bool {
    let value: u64;
    // Safety: system register read at EL1.
    unsafe { asm!("mrs {0}, CNTP_CTL_EL0", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value & 0b100 != 0
}
