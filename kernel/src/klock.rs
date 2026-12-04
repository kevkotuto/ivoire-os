//! The kernel lock (lot 16c): one recursive lock, owned by a **core**, held by every piece of kernel code that runs on a
//! participating core. The entry macro of `vectors.S` takes it after saving the frame (`kernel_enter`) and gives one level
//! back before restoring it (`kernel_exit`); `sched::swap` sets its depth to the resumed context's (`set_depth`). Code at EL0
//! and the idle thread run without it.
//!
//! The rule checked at every `eret` of a participating core: the depth it holds (0 when it does not own the lock) equals
//! `resume_depth` of that core, the depth of the context that resumes, and it is 0 towards EL0. `resume_depth` is 0 before
//! the scheduler exists (the interrupt phase takes real ticks then), 1 once the boot context is adopted, and the resumed
//! thread's depth after each switch.
//!
//! Participation (16c-2a): only the boot core. Secondaries run test jobs whose paths (`smp::secondary_irq`,
//! `smp::secondary_fault`) touch per-core atomics only; they must never own the lock. Decided by the core id (MPIDR), never
//! by `TPIDR_EL1`. Lot 16c-2b makes them participate.
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::arch::Frame;
use crate::fdt::MAX_CPUS;
use crate::spin::{RecursiveLock, NO_OWNER};

pub static KLOCK: RecursiveLock = RecursiveLock::new();
/// The boot core's id, noted first thing in `rust_kernel_main`. Before that only the boot core runs, so `UNSET` counts as it.
static BOOT_CORE_ID: AtomicU32 = AtomicU32::new(UNSET);
const UNSET: u32 = NO_OWNER - 1;
/// The depth each core must hold at its next `eret`, by scheduler core index (in `.data`: valid in the scenarios that leave
/// the BSS dirty).
#[unsafe(link_section = ".data.klock")]
static RESUME_DEPTH: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(0) }; MAX_CPUS];

pub fn note_boot_core() {
    BOOT_CORE_ID.store(crate::smp::core_id(), Relaxed);
}

pub fn me() -> u32 {
    crate::smp::core_id()
}

/// Does the calling core take the kernel lock?
pub fn participates() -> bool {
    let boot = BOOT_CORE_ID.load(Relaxed);
    boot == UNSET || boot == me()
}

/// The depth the calling core holds (0 when another core, or nobody, owns the lock).
pub fn held() -> u32 {
    if KLOCK.owner() == me() { KLOCK.depth() } else { 0 }
}

/// The scheduler core index of the calling participant: 0, the boot core, until lot 16c-2b.
pub fn model_core() -> usize {
    0
}

/// The context that resumes at the next `eret` of scheduler core `core` holds `depth` levels (switches, boot adoption).
pub fn set_resume_depth(core: usize, depth: u32) {
    RESUME_DEPTH[core].store(depth, Relaxed);
}

pub fn resume_depth(core: usize) -> u32 {
    RESUME_DEPTH[core].load(Relaxed)
}

/// Fatal unless the calling core holds the lock (the shared kernel state is only touched under it).
pub fn assert_held() {
    if !participates() {
        crate::fatal_panic("klock_non_participant");
    }
    if KLOCK.owner() != me() {
        crate::fatal_panic("klock_not_held");
    }
}

/// Called by the entry macro of `vectors.S` right after `SAVE_FRAME`, interrupts masked.
#[unsafe(no_mangle)]
extern "C" fn kernel_enter() {
    if participates() {
        KLOCK.lock(me(), core::hint::spin_loop);
    }
}

/// Called by the entry macro right before `RESTORE_FRAME`: gives back the entry's level and checks the rule above against the
/// frame about to be restored (the scheduler may have exchanged it). A second check does not come from the depth bookkeeping
/// at all: by its kind, a kernel thread resumes holding the lock, a user or idle thread without it.
#[unsafe(no_mangle)]
extern "C" fn kernel_exit(frame: *const Frame) {
    let me = me();
    if !participates() {
        if KLOCK.owner() == me {
            crate::fatal_panic("klock_owned_by_non_participant");
        }
        return;
    }
    let by_kind = crate::sched::resumes_holding_lock();
    if KLOCK.unlock(me).is_err() {
        crate::fatal_panic("klock_exit_not_owner");
    }
    // Safety: the frame the vector saved, possibly exchanged by the scheduler; read only.
    let to_el0 = unsafe { (*frame).spsr } & 0xf == 0;
    let held = held();
    if held != RESUME_DEPTH[model_core()].load(Relaxed) || (to_el0 && held != 0) {
        crate::fatal_panic("klock_depth");
    }
    if by_kind.is_some_and(|kernel| kernel != (held > 0)) {
        crate::fatal_panic("klock_depth_kind");
    }
}
