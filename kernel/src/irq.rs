//! Interrupt phase: GICv2 + EL1 physical timer. The handler counts, never blocks, never allocates.
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

#[cfg(target_os = "none")]
unsafe extern "C" {
    /// Register-integrity check around a timer IRQ (see `frame_check.S`); returns a mismatch bitmask.
    fn irq_frame_check(ticks: *const u32) -> u64;
}

use crate::arch::{self, timer};
use crate::drivers::gicv2 as gic;
use crate::platform::TIMER_INTID;

pub const TICKS_WANTED: u32 = 10;
/// Tick period: 10 ms.
const HZ: u64 = 100;

static TICKS: AtomicU32 = AtomicU32::new(0);
static EARLY: AtomicU32 = AtomicU32::new(0);
static ONE_SHOT: AtomicU32 = AtomicU32::new(0);
/// AND of `DAIF[9:6]` over every handler entry (all ones until a tick is seen): one tick that ran with
/// IRQs unmasked clears a bit for good.
static DAIF_SEEN: AtomicU64 = AtomicU64::new(u64::MAX);
/// Number of handler entries (so that "no tick seen" is not confused with "every tick was masked").
static ENTRIES: AtomicU32 = AtomicU32::new(0);
static LAST: AtomicU64 = AtomicU64::new(0);
static PERIOD: AtomicU64 = AtomicU64::new(0);

/// Values printed by the boot diagnostics (all deterministic except under injected faults).
#[derive(Default)]
pub struct Report {
    pub cntfrq: u64,
    pub gic: [u32; 3],
    pub masked_seen: u32,
    pub late_delivery: u32,
    pub ticks: u32,
    pub early: u32,
    pub daif: u64,
    pub frame_mismatch: u64,
    pub failure: &'static str,
}

/// IRQ handler, called with IRQs masked by the hardware. Order matters: IAR, sample the counter,
/// rearm or stop the timer (this clears ISTATUS), then EOIR; an early EOI would re-pend a level IRQ.
/// While the scheduler tick is running every timer interrupt is a tick (set by `sched::start_ticks`).
pub static SCHEDULER_TICK: AtomicU32 = AtomicU32::new(0);

pub fn on_irq(frame: &mut arch::Frame) -> Result<(), u32> {
    let entry = timer::counter();
    ENTRIES.fetch_add(1, Relaxed);
    DAIF_SEEN.fetch_and(arch::daif() | !0x3c0, Relaxed);
    let raw = gic::acknowledge();
    let id = raw & 0x3ff;
    if id == gic::SPURIOUS {
        return Ok(()); // spurious: no end-of-interrupt
    }
    if id < 16 {
        // a software interrupt sent by another core (lot 16b)
        crate::smp::on_ipi(id);
        gic::end_of_interrupt(raw);
        return Ok(());
    }
    if id != TIMER_INTID {
        if let Some(rx_ready) = crate::net::acknowledge_rx_irq(id) {
            gic::end_of_interrupt(raw);
            if rx_ready {
                crate::sockets::on_net_irq(frame);
            }
            return Ok(());
        }
        #[cfg(feature = "local-input")]
        if let Some(input_ready) = crate::input::acknowledge_irq(id) {
            gic::end_of_interrupt(raw);
            if input_ready {
                crate::input::on_irq(frame);
            }
            return Ok(());
        }
        return Err(id);
    }
    if SCHEDULER_TICK.load(Relaxed) != 0 {
        // Re-arm first (this clears the timer condition), end the interrupt, then let the scheduler decide.
        crate::sched::rearm_tick();
        gic::end_of_interrupt(raw);
        crate::sched::on_tick(frame);
        return Ok(());
    }
    let ticks = TICKS.fetch_add(1, Relaxed) + 1;
    if ONE_SHOT.load(Relaxed) == 0 {
        let last = LAST.swap(entry, Relaxed);
        if entry.wrapping_sub(last) < PERIOD.load(Relaxed) {
            EARLY.fetch_add(1, Relaxed);
        }
    }
    if ONE_SHOT.load(Relaxed) != 0 || ticks >= TICKS_WANTED {
        timer::stop();
    } else {
        timer::start(PERIOD.load(Relaxed));
    }
    gic::end_of_interrupt(raw);
    Ok(())
}

/// Bounded wait: never longer than 1.5 s of counter time.
fn wait_until(frequency: u64, mut condition: impl FnMut() -> bool) -> bool {
    let end = timer::counter() + frequency * 3 / 2;
    while !condition() {
        if timer::counter() > end {
            return false;
        }
        core::hint::spin_loop();
    }
    true
}

/// Run the three checks of the specification. The first failing check decides the result.
pub fn run_phase() -> Report {
    let mut report = Report { failure: "ok", ..Report::default() };
    let frequency = timer::frequency();
    report.cntfrq = frequency;
    PERIOD.store(frequency / HZ, Relaxed);
    DAIF_SEEN.store(u64::MAX, Relaxed);
    ENTRIES.store(0, Relaxed);
    gic::reset();
    if !cfg!(feature = "missing-gic-enable") {
        gic::enable(TIMER_INTID);
    }
    report.gic = gic::observe();

    // 1. Masked window: the timer fires (ISTATUS) while IRQs are masked and no handler may run.
    TICKS.store(0, Relaxed);
    ONE_SHOT.store(1, Relaxed);
    if !cfg!(feature = "missing-timer-enable") {
        timer::start(frequency / 200);
    }
    if cfg!(feature = "missing-irq-mask") {
        arch::irq_unmask();
    }
    if !wait_until(frequency, || timer::fired() || TICKS.load(Relaxed) > 0) {
        report.failure = "timer_failed";
        return finish(report);
    }
    report.masked_seen = TICKS.load(Relaxed);
    if report.masked_seen != 0 {
        report.failure = "irq_failed";
        return finish(report);
    }

    // 2. Unmask: the pending interrupt must now be delivered, exactly once.
    arch::irq_unmask();
    wait_until(frequency, || TICKS.load(Relaxed) > 0);
    // Stay unmasked for two more periods: a duplicate delivery of the same interrupt would show up here.
    let linger = timer::counter() + 2 * PERIOD.load(Relaxed);
    while timer::counter() < linger {
        core::hint::spin_loop();
    }
    report.late_delivery = TICKS.load(Relaxed);
    arch::irq_mask();
    if report.late_delivery != 1 {
        report.failure = "irq_failed";
        return finish(report);
    }

    // 3. Periodic ticks: exactly TICKS_WANTED, none earlier than the period.
    TICKS.store(0, Relaxed);
    EARLY.store(0, Relaxed);
    ONE_SHOT.store(0, Relaxed);
    LAST.store(timer::counter(), Relaxed);
    timer::start(PERIOD.load(Relaxed));
    arch::irq_unmask();
    wait_until(frequency, || TICKS.load(Relaxed) >= TICKS_WANTED);
    arch::irq_mask();
    report.ticks = TICKS.load(Relaxed);
    report.early = EARLY.load(Relaxed);
    if report.ticks != TICKS_WANTED || report.early != 0 {
        report.failure = "irq_failed";
        return finish(report);
    }

    // 4. Frame integrity: every register, NZCV and SP survive an interrupt taken in the middle of a spin loop.
    TICKS.store(0, Relaxed);
    ONE_SHOT.store(1, Relaxed);
    timer::start(PERIOD.load(Relaxed) / 2);
    // Safety: the assembly saves and restores every callee-saved register, takes the IRQ with the timer
    // armed above and returns with IRQs masked again.
    #[cfg(target_os = "none")]
    { report.frame_mismatch = unsafe { irq_frame_check(TICKS.as_ptr()) }; }
    if report.frame_mismatch != 0 {
        report.failure = "irq_failed";
    }
    finish(report)
}

/// Leave the timer stopped and IRQs masked whatever happened.
fn finish(mut report: Report) -> Report {
    arch::irq_mask();
    timer::stop();
    report.daif = if ENTRIES.load(Relaxed) == 0 { 0 } else { DAIF_SEEN.load(Relaxed) & 0x3c0 };
    report
}
