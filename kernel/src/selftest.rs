//! In-kernel self-tests. Every test prints `SELFTEST <name> PASS|FAIL`, in a fixed order the host checks exactly.
//! Allocator tests run on a private allocator over an arena taken from the global one, so a failure cannot
//! cascade into later tests.
use core::ptr::{addr_of, read_volatile, write_volatile};

use crate::memory::{self, DirectMap};
use crate::platform::{phys_to_virt, KERNEL_BASE};
use crate::pmm::{FrameAllocator, FrameMem, PmmError, FRAME, POISON};
use crate::heap::{Heap, HeapError, Pages, PAGE};
use crate::arch::pagetable::{walk_dynamic, Perm, Walk, VA_LIMIT};
use crate::{arch, aspace, dtb, fdt, kalloc, sched, uart, vmm};
use crate::aspace::{AddressSpace, AspaceError};
use crate::el0_tests as el0;
use crate::blk_tests as blk;
use crate::net_tests as net;
use crate::loader_tests as elf;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering::SeqCst};
use crate::arch::timer;
use crate::sched::{KMutex, KSemaphore, WaitList};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

unsafe extern "C" {
    static __image_start: u8;
    static __image_end: u8;
}

pub struct Test {
    pub name: &'static str,
    pub run: fn() -> bool,
}

pub const TESTS: &[Test] = &[
    Test { name: "boot_tables", run: boot_tables },
    Test { name: "fp_trapped", run: fp_trapped },
    Test { name: "low_half_unmapped", run: low_half_unmapped },
    Test { name: "direct_map", run: direct_map },
    Test { name: "dtb_header", run: dtb_header },
    Test { name: "dtb_memory", run: dtb_memory },
    Test { name: "pmm_zone", run: pmm_zone },
    Test { name: "pmm_exhaustion", run: pmm_exhaustion },
    Test { name: "pmm_basic", run: pmm_basic },
    Test { name: "pmm_alignment_and_range", run: pmm_alignment_and_range },
    Test { name: "pmm_double_free", run: pmm_double_free },
    Test { name: "pmm_foreign_free", run: pmm_foreign_free },
    Test { name: "pmm_contiguous", run: pmm_contiguous },
    Test { name: "pmm_poison_after_free", run: pmm_poison_after_free },
    Test { name: "pmm_use_after_free", run: pmm_use_after_free },
    Test { name: "pmm_fragmentation", run: pmm_fragmentation },
    Test { name: "heap_basic", run: heap_basic },
    Test { name: "heap_classes", run: heap_classes },
    Test { name: "heap_large", run: heap_large },
    Test { name: "heap_no_leak", run: heap_no_leak },
    Test { name: "heap_double_free", run: heap_double_free },
    Test { name: "heap_invalid_free", run: heap_invalid_free },
    Test { name: "heap_use_after_free", run: heap_use_after_free },
    Test { name: "heap_corrupt_link", run: heap_corrupt_link },
    Test { name: "heap_realloc", run: heap_realloc },
    Test { name: "heap_reentrancy", run: heap_reentrancy },
    Test { name: "heap_fuzz", run: heap_fuzz },
    Test { name: "heap_oom", run: heap_oom },
    Test { name: "vmm_map_unmap", run: vmm_map_unmap },
    Test { name: "vmm_descriptors", run: vmm_descriptors },
    Test { name: "vmm_stack_guards", run: vmm_stack_guards },
    Test { name: "vmm_stack_isolation", run: vmm_stack_isolation },
    Test { name: "vmm_no_leak", run: vmm_no_leak },
    Test { name: "sched_init", run: sched_init },
    Test { name: "thread_yield_order", run: thread_yield_order },
    Test { name: "thread_registers_preserved", run: thread_registers_preserved },
    Test { name: "thread_exit_codes", run: thread_exit_codes },
    Test { name: "thread_stack_is_own_and_guarded", run: thread_stack_is_own_and_guarded },
    Test { name: "thread_lifecycle_no_leak", run: thread_lifecycle_no_leak },
    Test { name: "thread_table_exhaustion", run: thread_table_exhaustion },
    Test { name: "thread_second_joiner_refused", run: thread_second_joiner_refused },
    Test { name: "thread_detached_reaped", run: thread_detached_reaped },
    #[cfg(not(feature = "no-irq"))]
    Test { name: "sched_preempts_busy_loop", run: sched_preempts_busy_loop },
    #[cfg(not(feature = "no-irq"))]
    Test { name: "sched_fair_share", run: sched_fair_share },
    #[cfg(not(feature = "no-irq"))]
    Test { name: "sched_sleep", run: sched_sleep },
    Test { name: "sched_mutex_excludes", run: sched_mutex_excludes },
    Test { name: "sched_semaphore", run: sched_semaphore },
    Test { name: "sched_wake_all", run: sched_wake_all },
    #[cfg(not(feature = "no-irq"))]
    Test { name: "sched_idle_runs", run: sched_idle_runs },
    #[cfg(not(feature = "no-irq"))]
    Test { name: "sched_ticks_stop", run: sched_ticks_stop },
    Test { name: "aspace_map_decode", run: aspace_map_decode },
    Test { name: "aspace_el0_permissions", run: aspace_el0_permissions },
    Test { name: "aspace_isolation", run: aspace_isolation },
    Test { name: "aspace_no_leak", run: aspace_no_leak },
    Test { name: "aspace_asid_rollover", run: aspace_asid_rollover },
    Test { name: "blk_probe", run: blk::blk_probe },
    Test { name: "blk_read_pattern", run: blk::blk_read_pattern },
    Test { name: "blk_write_readback", run: blk::blk_write_readback },
    Test { name: "blk_range_errors", run: blk::blk_range_errors },
    Test { name: "blk_device_error", run: blk::blk_device_error },
    Test { name: "blk_two_devices", run: blk::blk_two_devices },
    Test { name: "blk_no_leak", run: blk::blk_no_leak },
    Test { name: "net_probe", run: net::net_probe },
    Test { name: "net_arp_round_trip", run: net::net_arp_round_trip },
    Test { name: "net_bad_frames", run: net::net_bad_frames },
    Test { name: "net_no_leak", run: net::net_no_leak },
    Test { name: "net_ping_gateway", run: net::net_ping_gateway },
    Test { name: "net_tcp_refused", run: net::net_tcp_refused },
    Test { name: "el0_syscall_exit", run: el0::el0_syscall_exit },
    Test { name: "el0_getpid_yield", run: el0::el0_getpid_yield },
    Test { name: "el0_enosys", run: el0::el0_enosys },
    Test { name: "el0_regs_clean", run: el0::el0_regs_clean },
    Test { name: "el0_sctlr", run: el0::el0_sctlr },
    Test { name: "el0_faults", run: el0::el0_faults },
    Test { name: "el0_pseudo_pan", run: el0::el0_pseudo_pan },
    Test { name: "el0_data_isolation", run: el0::el0_data_isolation },
    Test { name: "el0_no_leak", run: el0::el0_no_leak },
    #[cfg(not(feature = "no-irq"))]
    Test { name: "el0_preempt", run: el0::el0_preempt },
    Test { name: "elf_exit", run: elf::elf_exit },
    Test { name: "elf_data_bss", run: elf::elf_data_bss },
    Test { name: "elf_rodata_write_kills", run: elf::elf_rodata_write_kills },
    Test { name: "elf_refusals_leave_nothing", run: elf::elf_refusals_leave_nothing },
    Test { name: "elf_no_leak", run: elf::elf_no_leak },
    Test { name: "uaccess_oracle", run: elf::uaccess_oracle },
    Test { name: "elf_oom_leaves_nothing", run: elf::elf_oom_leaves_nothing },
    Test { name: "icache_coherence", run: elf::icache_coherence },
    Test { name: "sys_caps", run: elf::sys_caps },
    Test { name: "sys_no_console_no_output", run: elf::sys_no_console_no_output },
    Test { name: "sys_write_bounds", run: elf::sys_write_bounds },
    Test { name: "sys_brk", run: elf::sys_brk },
    Test { name: "sdk_println", run: elf::sdk_println },
    Test { name: "user_stack_overflow", run: elf::user_stack_overflow },
    Test { name: "sys_spawn_wait", run: elf::sys_spawn_wait },
    Test { name: "fs_contract", run: elf::fs_contract },
    Test { name: "file_stream_contract", run: elf::file_stream_contract },
    Test { name: "tools_contract", run: elf::tools_contract },
    Test { name: "tools2_contract", run: elf::tools2_contract },
    Test { name: "fs_persist_round_trip", run: elf::fs_persist_round_trip },
    Test { name: "pipe_contract", run: elf::pipe_contract },
    #[cfg(not(feature = "no-irq"))]
    Test { name: "sys_sleep_try_wait", run: elf::sys_sleep_try_wait },
    Test { name: "sock_contract", run: elf::sock_contract },
    Test { name: "pipe_pipeline", run: elf::pipe_pipeline },
    Test { name: "pipe_blocked_reader_killed", run: elf::pipe_blocked_reader_killed },
    Test { name: "sys_kill_and_park", run: elf::sys_kill_and_park },
    Test { name: "sys_spawn_quota", run: elf::sys_spawn_quota },
    Test { name: "sys_orphans_and_cycles", run: elf::sys_orphans_and_cycles },
    Test { name: "smp_bringup", run: smp_bringup },
    Test { name: "smp_secondary_faults", run: smp_secondary_faults },
    Test { name: "smp_console_stress", run: smp_console_stress },
    Test { name: "smp_ipi", run: smp_ipi },
    Test { name: "klock_depths", run: klock_depths },
    #[cfg(not(feature = "no-irq"))]
    Test { name: "klock_nested_preempted", run: klock_nested_preempted },
    Test { name: "console_masks_irqs", run: console_masks_irqs },
];

/// The kernel lock follows the contexts (lot 16c-2a): the boot thread and a new kernel thread hold it at depth 1, and a thread
/// switched out and back finds its depth again. (`kernel_exit` checks the exact depth at every `eret`, including 0 towards
/// EL0 and the idle thread; this test reads the levels in place.)
fn klock_depths() -> bool {
    use crate::klock;
    static SEEN: AtomicU64 = AtomicU64::new(u64::MAX);
    static PARTNER_RAN: AtomicBool = AtomicBool::new(false);
    extern "C" fn probe(_: usize) {
        let first = klock::held();
        sched::yield_now(); // the partner is ready: a real switch, out and back
        let switched = PARTNER_RAN.load(SeqCst);
        SEEN.store(u64::from(first) << 8 | u64::from(klock::held()) | u64::from(switched) << 16, SeqCst);
    }
    extern "C" fn partner(_: usize) {
        PARTNER_RAN.store(true, SeqCst);
    }
    PARTNER_RAN.store(false, SeqCst);
    let boot = (klock::held(), klock::resume_depth(0), klock::KLOCK.owner() == klock::me());
    let (Ok(p), Ok(q)) = (sched::spawn(probe, 0), sched::spawn(partner, 0)) else { return false };
    let joined = sched::join(p) == Ok(0) && sched::join(q) == Ok(0);
    boot == (1, 1, true) && joined && SEEN.load(SeqCst) == (1 << 16 | 1 << 8 | 1) && klock::held() == 1 && klock::resume_depth(0) == 1
}

/// A kernel thread preempted by the tick inside a nested section (depth 2) gets exactly that depth back after another thread ran.
#[cfg(not(feature = "no-irq"))]
fn klock_nested_preempted() -> bool {
    use crate::klock::{self, KLOCK};
    static SEEN: AtomicU64 = AtomicU64::new(u64::MAX);
    static OTHER_RAN: AtomicBool = AtomicBool::new(false);
    extern "C" fn nester(_: usize) {
        let saved = arch::irq_save();
        KLOCK.lock(klock::me(), core::hint::spin_loop);
        arch::irq_restore(saved);
        // No kernel call: only the tick can let the other thread run.
        let deadline = timer::counter() + timer::frequency() * 2;
        while !OTHER_RAN.load(SeqCst) && timer::counter() < deadline {
            core::hint::spin_loop();
        }
        let held = klock::held();
        let saved = arch::irq_save();
        let released_one = KLOCK.unlock(klock::me()) == Ok(false);
        arch::irq_restore(saved);
        SEEN.store(u64::from(held) | u64::from(OTHER_RAN.load(SeqCst)) << 8 | u64::from(released_one) << 9, SeqCst);
    }
    extern "C" fn other(_: usize) {
        OTHER_RAN.store(true, SeqCst);
    }
    OTHER_RAN.store(false, SeqCst);
    sched::start_ticks();
    let (Ok(n), Ok(o)) = (sched::spawn(nester, 0), sched::spawn(other, 0)) else { return false };
    let joined = sched::join(n) == Ok(0) && sched::join(o) == Ok(0);
    sched::stop_ticks();
    joined && SEEN.load(SeqCst) == (2 | 1 << 8 | 1 << 9)
}

/// The console is held with interrupts masked (a preempted holder would keep it while the kernel lock moves on). Checked from a
/// context where interrupts are unmasked, so a `locked` that does not mask them cannot pass.
fn console_masks_irqs() -> bool {
    let saved = arch::daif();
    arch::irq_unmask();
    let unmasked_before = arch::daif() & (1 << 7) == 0;
    let masked_inside = uart::locked(|| arch::daif() & (1 << 7) != 0);
    let unmasked_after = arch::daif() & (1 << 7) == 0;
    arch::irq_restore(saved);
    unmasked_before && masked_inside && unmasked_after
}

/// Jobs run **on** a secondary core: each deliberate fault must be the fault the translation regime promises, taken by that core
/// (its id is in the report), and the core must be able to run the next job afterwards. This is what shows that the regime a
/// secondary copied is really enforced there, not just that its registers read back the same.
fn smp_secondary_faults() -> bool {
    use crate::smp::{self, Outcome};
    let Some(target) = (0..smp::cpu_count()).find(|&i| smp::cpu(i).is_some_and(|c| !c.boot)) else { return true }; // one core: nothing to run elsewhere
    let Some(cpu) = smp::cpu(target) else { return false };
    let mut step = 0;
    let mut last = (0, Outcome::Silent);
    let passed = check_secondary_faults(target, &cpu, |job| {
        step += 1;
        last = (job, smp::run_on(target, job));
        last.1
    });
    if !passed {
        uart::number("smp_fault_target", target as u64);
        uart::number("smp_fault_step", step);
        uart::number("smp_fault_job", last.0);
        match last.1 {
            Outcome::Silent => uart::number("smp_fault_offline", 1),
            Outcome::TimedOut { pending } => uart::number("smp_fault_pending_job", pending),
            Outcome::Done(result) => uart::number("smp_fault_completed", result),
            Outcome::Faulted { vector, esr, elr, far, core, sp } => {
                for (key, value) in [("smp_fault_vector", vector), ("smp_fault_esr", esr),
                                     ("smp_fault_elr", elr), ("smp_fault_far", far),
                                     ("smp_fault_core", core), ("smp_fault_sp", sp)] {
                    uart::number(key, value);
                }
            }
        }
    }
    passed
}

fn check_secondary_faults(target: usize, cpu: &crate::smp::CpuInfo, mut run: impl FnMut(u64) -> crate::smp::Outcome) -> bool {
    use crate::smp::{self, Outcome};
    let me = u64::from(cpu.mpidr);
    let core_id = (me & 0xff) | ((me >> 8) & 0xff) << 8 | ((me >> 16) & 0xff) << 16;
    let faulted = |outcome: Outcome| match outcome {
        Outcome::Faulted { vector, esr, far, core, sp, .. } if vector == 0 && core == core_id && sp > cpu.stack_el1.0 && sp <= cpu.stack_el1.1 => Some((esr, far)),
        _ => None,
    };
    let ec = |esr: u64| esr >> 26;
    let dfsc = |esr: u64| esr & 0x3f;
    // 0. a job that does not fault completes, and the core knows who it is
    if run(smp::JOB_NOP) != Outcome::Done(1) { return false; }
    let Outcome::Done(who) = run(smp::JOB_WHO) else { return false };
    if who >> 56 != target as u64 || (who & 0x00ff_ffff_ffff_ffff) != (cpu.stack_emergency.1 & 0x00ff_ffff_ffff_ffff) { return false; }
    // 1. a read of the boot image's physical address: TTBR0 is the empty table, translation fault at level 1
    let Some((esr, far)) = faulted(run(smp::JOB_LOW_READ)) else { return false };
    if ec(esr) != 0x25 || dfsc(esr) != 0x05 || far != 0x4008_1000 { return false; }
    // 2. a write to read-only data: permission fault at level 3, caused by a write
    let Some((esr, _)) = faulted(run(smp::JOB_WRITE_RODATA)) else { return false };
    if ec(esr) != 0x25 || dfsc(esr) != 0x0f || esr & (1 << 6) == 0 { return false; }
    // 3. execution from a data page (W^X): instruction abort, permission fault at level 3
    let Some((esr, _)) = faulted(run(smp::JOB_EXEC_DATA)) else { return false };
    if ec(esr) != 0x21 || dfsc(esr) != 0x0f { return false; }
    // 4. floating point traps (the kernel saves no FP state: CPACR keeps it off)
    let Some((esr, _)) = faulted(run(smp::JOB_FP)) else { return false };
    if ec(esr) != 0x07 { return false; }
    // 5. just under its own stack: the guard page is unmapped, translation fault at level 3 at exactly that address
    let Some((esr, far)) = faulted(run(smp::JOB_STACK_GUARD)) else { return false };
    if ec(esr) != 0x25 || dfsc(esr) != 0x07 || far != cpu.stack_el0.0 - 8 { return false; }
    // 6. a breakpoint instruction is reported with its number
    let Some((esr, _)) = faulted(run(smp::JOB_BRK)) else { return false };
    if ec(esr) != 0x3c || esr & 0xffff != 0x5a { return false; }
    // 7. a fault taken on the exception stack runs on THIS core's emergency stack (not the boot core's, not the exception stack)
    match run(smp::JOB_DOUBLE) {
        Outcome::Faulted { vector, core, sp, .. } if (4..8).contains(&vector) && core == core_id && sp > cpu.stack_emergency.0 && sp <= cpu.stack_emergency.1 => {}
        _ => return false,
    }
    // 8. three hundred more faults in a row: every one is reported the same way, so the stacks start again from their tops each
    // time (a stack pointer that drifted down by a few hundred bytes per fault would run into its guard long before)
    for _ in 0..300 {
        let Some((esr, _)) = faulted(run(smp::JOB_BRK)) else { return false };
        if ec(esr) != 0x3c { return false; }
    }
    run(smp::JOB_NOP) == Outcome::Done(1)
}

/// Software interrupts between cores: each IPI reaches exactly the core it was sent to, once, with its number; the other cores
/// see nothing; a parked core that sleeps in `wfe` is woken by it; many of them in a row all arrive.
fn smp_ipi() -> bool {
    use crate::smp;
    let count = smp::cpu_count();
    let secondaries: [Option<usize>; crate::fdt::MAX_CPUS] = core::array::from_fn(|i| (i < count && smp::cpu(i).is_some_and(|c| !c.boot)).then_some(i));
    if secondaries.iter().all(Option::is_none) { return smp::stray_irqs() == 0; } // one core: nothing to ring
    let frequency = crate::arch::timer::frequency();
    let wait = |condition: &dyn Fn() -> bool| {
        let end = crate::arch::timer::counter() + frequency / 2;
        while !condition() {
            if crate::arch::timer::counter() > end { return false; }
            core::hint::spin_loop();
        }
        true
    };
    let before: [u64; crate::fdt::MAX_CPUS] = core::array::from_fn(smp::ipi_count);
    for target in secondaries.iter().flatten().copied() {
        for round in 1..=20u64 {
            let sent = 3 + (round % 5) as u32; // different SGI numbers
            if !smp::send_ipi(target, sent) { return false; }
            if !wait(&|| smp::ipi_count(target) == before[target] + round) { return false; }
            if smp::ipi_last(target) != u64::from(sent) { return false; }
        }
    }
    // each target got exactly its 20; the boot core and any core never rung got none; nothing stray arrived anywhere
    let exact = (0..count).all(|i| smp::ipi_count(i) == before[i] + if secondaries[i].is_some() { 20 } else { 0 });
    if !exact || smp::stray_irqs() != 0 { return false; }
    // An interrupt that is not a software interrupt (the timer, PPI 30) reaches a secondary core: it is handled, ended, and
    // counted as stray (so a counter that never counts could not pass the check above), and the core carries on.
    let Some(target) = secondaries.iter().flatten().copied().next() else { return false };
    matches!(smp::run_on(target, smp::JOB_STRAY), smp::Outcome::Done(n) if n >= 1)
        && smp::stray_irqs() >= 1
        && smp::run_on(target, smp::JOB_NOP) == smp::Outcome::Done(1)
}

/// Every core prints lines at the same time; the console lock must keep each one whole. The lines are checked by the host
/// (`tests/test_smp.py`): header, core, sequence and a filler of that core's digit, nothing else inside.
fn smp_console_stress() -> bool {
    use crate::smp::{self, Outcome};
    let count = smp::cpu_count();
    let mut posted = [None; crate::fdt::MAX_CPUS];
    for index in 0..count {
        if smp::cpu(index).is_some_and(|c| !c.boot) {
            posted[index] = smp::post(index, smp::JOB_STRESS);
            if posted[index].is_none() { return false; }
        }
    }
    let me = smp::this_cpu().map_or(0, |cpu| cpu.index);
    for sequence in 0..smp::STRESS_LINES {
        smp::stress_line(me, sequence);
    }
    (0..count).all(|index| posted[index].is_none_or(|baseline| smp::finish(index, baseline) == Outcome::Done(smp::STRESS_LINES)))
}

/// Every core of the device tree runs, is who the tree says it is, and stands on its own stacks (disjoint, guarded by the stack
/// allocator); the boot core is the one running this test. With one core (`-smp 1`) it only checks that the list is read.
fn smp_bringup() -> bool {
    let count = crate::smp::cpu_count();
    if count == 0 {
        return false;
    }
    let mut ranges: [(u64, u64); 3 * crate::fdt::MAX_CPUS] = [(0, 0); 3 * crate::fdt::MAX_CPUS];
    let mut used = 0;
    let mut boots = 0;
    for index in 0..count {
        let Some(cpu) = crate::smp::cpu(index) else { return false };
        if !cpu.online || cpu.mpidr != cpu.expected_mpidr {
            return false;
        }
        if cpu.boot {
            boots += 1;
            if cpu.mpidr != crate::smp::mpidr() {
                return false;
            }
            continue;
        }
        // The core read its own translation regime back: the same as the boot core's (SCTLR with WXN, TCR, MAIR, TTBR0 empty,
        // TTBR1, VBAR, CPACR with FP trapped), its own stack is Normal write-back memory, and the low half of the address space
        // is gone (a translation of the boot image's physical address faults).
        let Some(boot_core) = (0..count).filter_map(crate::smp::cpu).find(|c| c.boot) else { return false };
        if cpu.regs != boot_core.regs || (cpu.par_stack & 1) != 0 || (cpu.par_stack >> 56) != 0xff || (cpu.par_low & 1) != 1 {
            return false;
        }
        let inside = |sp: u64, (low, top): (u64, u64)| low != 0 && low < top && sp > low && sp <= top && sp % 16 == 0;
        if !inside(cpu.sp_el0, cpu.stack_el0) || !inside(cpu.sp_el1, cpu.stack_el1) {
            return false;
        }
        ranges[used] = cpu.stack_el0;
        ranges[used + 1] = cpu.stack_el1;
        ranges[used + 2] = cpu.stack_emergency;
        used += 3;
    }
    // no two stacks overlap, and no two cores share an identity
    for a in 0..used {
        for b in a + 1..used {
            if ranges[a].0 < ranges[b].1 && ranges[b].0 < ranges[a].1 {
                return false;
            }
        }
    }
    (0..count).all(|a| (a + 1..count).all(|b| crate::smp::cpu(a).map(|x| x.mpidr) != crate::smp::cpu(b).map(|x| x.mpidr)))
        && boots == 1
        && crate::smp::second_start_refused()
}

/// Run every test; returns the number of failures.
pub fn run_all() -> usize {
    let mut failures = 0;
    crate::process::set_quiet(true);
    for test in TESTS {
        let passed = (test.run)();
        uart::text("SELFTEST ");
        uart::text(test.name);
        uart::text(if passed { " PASS\n" } else { " FAIL\n" });
        failures += usize::from(!passed);
    }
    crate::process::set_quiet(false);
    failures
}

fn word(pa: u64, index: u64) -> u64 {
    // Safety: `pa` is a frame of the RAM zone owned by the test, reached through the direct map.
    unsafe { read_volatile((phys_to_virt(pa) as *const u64).add(index as usize)) }
}

fn poke(pa: u64, index: u64, value: u64) {
    // Safety: as in `word`.
    unsafe { write_volatile((phys_to_virt(pa) as *mut u64).add(index as usize), value) };
}

/// Take `frames` (≤ 256) contiguous frames from the global allocator, give them to a private allocator for the
/// test, then hand them back.
fn with_arena(frames: u64, body: impl FnOnce(&mut FrameAllocator<'_>, &mut DirectMap) -> bool) -> bool {
    let mut mem = DirectMap;
    let Some(Ok(base)) = memory::with_allocator(|global| global.alloc_contiguous(frames, &DirectMap)) else { return false };
    let (mut used, mut reserved, mut poisoned) = ([0u64; 4], [0u64; 4], [0u64; 4]);
    let passed = match FrameAllocator::new(base, frames, &mut used, &mut reserved, &mut poisoned) {
        Ok(mut arena) => {
            arena.set_checks(!cfg!(feature = "missing-pmm-poison"), !cfg!(feature = "missing-double-free-check"));
            body(&mut arena, &mut mem)
        }
        Err(_) => false,
    };
    let returned = memory::with_allocator(|global| (0..frames).all(|i| global.free(base + i * FRAME, &mut DirectMap).is_ok()));
    returned == Some(true) && passed
}

unsafe extern "C" {
    static boot_l1_low: u64;
    static boot_l1_high: u64;
    static empty_ttbr0: u64;
}

/// The transitional boot tables, now unused, must still hold exactly the descriptors boot.S meant to write: 1 GiB
/// blocks, Normal RWX for RAM (identity in TTBR0, direct map in TTBR1) with UXN set, Device RW/XN below 1 GiB.
fn boot_tables() -> bool {
    let low = addr_of!(boot_l1_low);
    let high = addr_of!(boot_l1_high);
    // Safety: two page-aligned BSS tables written once by boot.S; read-only here.
    let (low, high) = unsafe { ((0..4).map(|i| read_volatile(low.add(i))).collect4(), (0..4).map(|i| read_volatile(high.add(i))).collect4()) };
    const RAM_RWX: u64 = 0x4000_0705;
    const UXN: u64 = 1 << 54;
    const DEVICE: u64 = 0x401 | (3 << 53);
    // The page TTBR0 points at must stay empty: any entry written there would map low addresses again.
    let empty = addr_of!(empty_ttbr0);
    // Safety: one page-aligned BSS page; read-only here.
    let empty_is_zero = (0..512).all(|i| unsafe { read_volatile(empty.add(i)) } == 0);
    low == [0, RAM_RWX, 0, 0] && high == [DEVICE, RAM_RWX | UXN, 0, 0] && empty_is_zero
}

trait Collect4 {
    fn collect4(self) -> [u64; 4];
}

impl<I: Iterator<Item = u64>> Collect4 for I {
    fn collect4(mut self) -> [u64; 4] {
        [self.next().unwrap_or(1), self.next().unwrap_or(1), self.next().unwrap_or(1), self.next().unwrap_or(1)]
    }
}

/// Ask the MMU (`AT S1E1R`): with TTBR0 disabled every low address is a level-0 translation fault (FST 0x04), while
/// the same physical pages are reached through the direct map.
/// CPACR_EL1.FPEN = 0b00: an FP/SIMD instruction at EL1 or EL0 traps, so nothing can silently use (and corrupt, across
/// context switches) registers the 272-byte frame does not save.
fn fp_trapped() -> bool {
    let cpacr: u64;
    // Safety: system register read.
    unsafe { core::arch::asm!("mrs {0}, CPACR_EL1", out(reg) cpacr, options(nomem, nostack, preserves_flags)) };
    (cpacr >> 20) & 0b11 == 0
}

fn low_half_unmapped() -> bool {
    let image = addr_of!(__image_start) as usize as u64 - KERNEL_BASE;
    // TTBR0 holds the empty page: a low address walks it and faults at level 1; non-canonical addresses select no TTBR (level 0).
    let low = [0, 0x4000_0000, image, image + 0x2000, 0x0900_0000, 0x0800_0000]
        .iter()
        .all(|&va| arch::mmu::at_read(va) == Err(0x05));
    low && [KERNEL_BASE - FRAME, 1 << 63].iter().all(|&va| arch::mmu::at_read(va) == Err(0x04))
}

fn direct_map() -> bool {
    let image = addr_of!(__image_start) as usize as u64 - KERNEL_BASE;
    let translates = |pa: u64| arch::mmu::at_read(phys_to_virt(pa)) == Ok(pa);
    // RAM pages, the DTB page, the UART and the GIC pages are all reachable at KERNEL_BASE + PA; the hole is not.
    let mapped = [image, image + 0x1000, 0x4000_0000, 0x4020_0000, 0x4700_0000, 0x0900_0000, 0x0800_0000, 0x0801_0000]
        .iter()
        .all(|&pa| translates(pa));
    let Some(end) = memory::with_allocator(|global| global.end()) else { return false };
    let holes = [0x0900_1000, end, 0x8000_0000].iter().all(|&pa| arch::mmu::at_read(phys_to_virt(pa)).is_err());
    // Content seen through the direct map is the content the allocator's memory model sees.
    let content = with_arena(2, |arena, mem| {
        let Ok(frame) = arena.alloc(mem) else { return false };
        mem.fill(frame, 0x1357_9bdf_0246_8ace);
        word(frame, 0) == 0x1357_9bdf_0246_8ace && arch::mmu::at_read(phys_to_virt(frame)) == Ok(frame)
    });
    mapped && holes && content && translates(end - FRAME)
}

fn dtb_header() -> bool {
    let Some(blob) = dtb::blob() else { return false };
    let size = dtb::size();
    // Parse the header, then walk the whole structure: every node, property and string of the real blob is validated.
    (40..=fdt::MAX_TOTAL_SIZE).contains(&size) && blob.len() == size as usize
        && fdt::Fdt::parse(blob).and_then(|tree| tree.walk(|_| Ok(()))).is_ok()
}

fn dtb_memory() -> bool {
    let Some(blob) = dtb::blob() else { return false };
    match fdt::Fdt::parse(blob).and_then(|tree| tree.memory()) {
        Ok(memory) => memory.count == 1 && memory.regions[0].0 == 0x4000_0000 && memory.reserved_count == 0
            && if cfg!(feature = "desktop") { memory.regions[0].1 >= 4 << 20 } else { memory.regions[0].1 == 128 << 20 },
        Err(_) => false,
    }
}

fn pmm_zone() -> bool {
    let (image_start, image_end) = (addr_of!(__image_start) as usize as u64 - KERNEL_BASE, addr_of!(__image_end) as usize as u64 - KERNEL_BASE);
    let (storage_low, storage_high) = memory::storage_bounds();
    let Some(size) = dtb::blob().and_then(|blob| fdt::Fdt::parse(blob).ok()?.memory().ok()).map(|m| m.regions[0].1) else { return false; };
    // Compare the live allocator to the independent firmware description and profile cap.
    let expected_bytes = if cfg!(feature = "desktop") { size.min(512 << 20) & !((2 << 20) - 1) } else { size.min(128 << 20) };
    memory::with_allocator(|global| {
        global.base() == 0x4000_0000 && global.frames() == expected_bytes / FRAME && global.end() == 0x4000_0000 + expected_bytes
            && global.reserved_frames() == (image_end - 0x4000_0000) / FRAME
            // Boot-time allocations (the VMM's tables, the idle thread's stack) account for the rest: a handful at most.
            && global.free_frames() + global.reserved_frames() <= global.frames()
            // (each secondary core takes three guarded stacks of eight frames and a few table pages, see `smp.rs`)
            && global.frames() - global.free_frames() - global.reserved_frames() <= 16 + 28 * (crate::smp::cpu_count().saturating_sub(1) as u64)
            && global.is_reserved(0x4000_0000) && global.is_reserved(image_start) && global.is_reserved(image_end - FRAME)
            && !global.is_reserved(image_end) && global.is_free(image_end + (64 + 28 * (crate::smp::cpu_count().saturating_sub(1) as u64)) * FRAME) // the first frames went to boot-time tables and to the secondary cores' stacks
            && storage_low >= image_start + KERNEL_BASE && storage_high <= image_end + KERNEL_BASE
    }) == Some(true)
}

/// Exhaust a private allocator spanning the whole free zone, then give everything back. Bitmap work only: poison is
/// off and no frame memory is touched, so the real allocator's poison state is left exactly as it was.
fn pmm_exhaustion() -> bool {
    let image_end = addr_of!(__image_end) as usize as u64 - KERNEL_BASE;
    let Some(end) = memory::with_allocator(|global| global.end()) else { return false };
    // Use bounded stack bitmaps even when the desktop has 512 MiB.
    let mut start = image_end;
    while start < end {
        let frames = ((end - start) / FRAME).min(32768);
        if !exhaust_slice(start, frames) { return false; }
        start += frames * FRAME;
    }
    true
}

fn exhaust_slice(image_end: u64, frames: u64) -> bool {
    let (mut used, mut reserved, mut poisoned) = ([0u64; 512], [0u64; 512], [0u64; 512]);
    let Ok(mut zone) = FrameAllocator::new(image_end, frames, &mut used, &mut reserved, &mut poisoned) else { return false };
    zone.set_checks(false, !cfg!(feature = "missing-double-free-check"));
    let mut mem = DirectMap;
    let mut count = 0u64;
    let mut previous = image_end;
    let mut ok = true;
    while let Ok(next) = zone.alloc(&mem) {
        ok &= next == previous + if count == 0 { 0 } else { FRAME }; // one zone, no holes: strictly ascending from its base
        previous = next;
        count += 1;
    }
    ok &= count == frames && zone.free_frames() == 0 && zone.alloc(&mem) == Err(PmmError::NoMemory);
    for index in 0..count {
        ok &= zone.free(image_end + index * FRAME, &mut mem).is_ok();
    }
    ok && zone.free_frames() == frames && zone.alloc(&mem) == Ok(image_end)
}

fn pmm_basic() -> bool {
    with_arena(64, |arena, mem| {
        let mut seen = [0u64; 64];
        for slot in seen.iter_mut() {
            match arena.alloc(mem) {
                Ok(pa) if pa % FRAME == 0 && pa >= arena.base() && pa < arena.end() => *slot = pa,
                _ => return false,
            }
        }
        let mut sorted = seen;
        sorted.sort_unstable();
        let distinct = sorted.windows(2).all(|pair| pair[0] != pair[1]);
        let exhausted = arena.alloc(mem) == Err(PmmError::NoMemory) && arena.free_frames() == 0;
        let freed = seen.iter().all(|&pa| arena.free(pa, mem).is_ok());
        distinct && exhausted && freed && arena.free_frames() == 64 && arena.alloc(mem).is_ok()
    })
}

fn pmm_alignment_and_range() -> bool {
    with_arena(16, |arena, mem| {
        let (base, end) = (arena.base(), arena.end());
        arena.free(base + 1, mem) == Err(PmmError::Misaligned)
            && arena.free(base - FRAME, mem) == Err(PmmError::OutOfZone)
            && arena.free(end, mem) == Err(PmmError::OutOfZone)
            && arena.free(u64::MAX & !(FRAME - 1), mem) == Err(PmmError::OutOfZone)
    })
}

fn pmm_double_free() -> bool {
    with_arena(8, |arena, mem| {
        let Ok(frame) = arena.alloc(mem) else { return false };
        arena.free(frame, mem).is_ok() && arena.free(frame, mem) == Err(PmmError::NotAllocated)
    })
}

fn pmm_foreign_free() -> bool {
    let reserved_rejected = with_arena(16, |arena, mem| {
        arena.reserve(arena.base(), arena.base() + 4 * FRAME);
        arena.free(arena.base(), mem) == Err(PmmError::Reserved) && arena.free(arena.base() + 3 * FRAME, mem) == Err(PmmError::Reserved)
    });
    // The real allocator refuses frames of the kernel image and of the DTB zone, without touching them.
    let image_start = addr_of!(__image_start) as usize as u64 - KERNEL_BASE;
    let global = memory::with_allocator(|global| {
        global.free(image_start, &mut DirectMap) == Err(PmmError::Reserved)
            && global.free(0x4000_0000, &mut DirectMap) == Err(PmmError::Reserved)
    });
    reserved_rejected && global == Some(true)
}

fn pmm_contiguous() -> bool {
    with_arena(40, |arena, mem| {
        let mut frames = [0u64; 40];
        for slot in frames.iter_mut() {
            let Ok(pa) = arena.alloc(mem) else { return false };
            *slot = pa;
        }
        for (index, &pa) in frames.iter().enumerate() {
            if index % 2 == 0 && arena.free(pa, mem).is_err() {
                return false;
            }
        }
        let before = arena.free_frames();
        let atomic = arena.alloc_contiguous(2, mem) == Err(PmmError::NoMemory) && arena.free_frames() == before;
        for (index, &pa) in frames.iter().enumerate() {
            if index % 2 == 1 && arena.free(pa, mem).is_err() {
                return false;
            }
        }
        let run = arena.alloc_contiguous(32, mem);
        atomic && run == Ok(arena.base()) && arena.free_frames() == 8
            && arena.alloc_contiguous(9, mem) == Err(PmmError::NoMemory) && arena.alloc_contiguous(8, mem).is_ok()
    })
}

fn pmm_poison_after_free() -> bool {
    with_arena(8, |arena, mem| {
        let Ok(frame) = arena.alloc(mem) else { return false };
        mem.fill(frame, 0x5a5a_5a5a_5a5a_5a5a);
        arena.free(frame, mem).is_ok() && (0..FRAME / 8).all(|index| word(frame, index) == POISON)
    })
}

fn pmm_use_after_free() -> bool {
    with_arena(8, |arena, mem| {
        // Control: free then allocate again without writing must succeed (no false positive).
        let (Ok(control), Ok(victim)) = (arena.alloc(mem), arena.alloc(mem)) else { return false };
        if arena.free(control, mem).is_err() || arena.alloc(mem) != Ok(control) {
            return false;
        }
        // A write after free, to the very last word with a value that is not the pattern, must be caught.
        if arena.free(victim, mem).is_err() {
            return false;
        }
        poke(victim, FRAME / 8 - 1, 0x1234);
        // The damaged frame is quarantined for good; the allocation that met it succeeds with another frame.
        let next = arena.alloc(mem);
        next.is_ok_and(|frame| frame != victim) && arena.quarantined_frames() == 1 && arena.is_reserved(victim)
            && arena.free(victim, mem) == Err(PmmError::Reserved)
    })
}

fn pmm_fragmentation() -> bool {
    with_arena(64, |arena, mem| {
        let mut frames = [0u64; 64];
        for slot in frames.iter_mut() {
            let Ok(pa) = arena.alloc(mem) else { return false };
            *slot = pa;
        }
        for index in (0..64).step_by(2) {
            if arena.free(frames[index], mem).is_err() {
                return false;
            }
        }
        let fragmented = arena.alloc_contiguous(2, mem) == Err(PmmError::NoMemory) && arena.free_frames() == 32;
        for index in (1..64).step_by(2) {
            if arena.free(frames[index], mem).is_err() {
                return false;
            }
        }
        fragmented && arena.alloc_contiguous(64, mem) == Ok(arena.base())
    })
}

// ----------------------------------------------------------------------------------------------------------------
// Kernel heap. Allocator-level tests use a private heap over an arena of frames, so a failure cannot corrupt the
// global heap; `heap_basic` and `heap_no_leak` exercise the real global allocator.

/// A fixed arena of up to 64 contiguous frames, handed out page by page (first fit) to a private heap.
struct ArenaPages {
    base: usize,
    used: [bool; 64],
    pages: usize,
}

impl Pages for ArenaPages {
    fn alloc(&mut self, count: usize) -> Option<usize> {
        let start = (0..=self.pages.checked_sub(count)?).find(|&s| self.used[s..s + count].iter().all(|&u| !u))?;
        self.used[start..start + count].iter_mut().for_each(|u| *u = true);
        Some(self.base + start * PAGE)
    }

    fn owns(&self, address: usize) -> bool {
        address >= self.base && address < self.base + self.pages * PAGE
    }

    fn free(&mut self, address: usize, count: usize) -> bool {
        let Some(start) = address.checked_sub(self.base).filter(|o| o % PAGE == 0).map(|o| o / PAGE) else { return false };
        if start + count > self.pages || !self.used[start..start + count].iter().all(|&u| u) {
            return false;
        }
        self.used[start..start + count].iter_mut().for_each(|u| *u = false);
        true
    }
}

fn pages_in_use(heap: &mut Heap<ArenaPages>) -> usize {
    heap.pages_mut().used.iter().filter(|&&u| u).count()
}

fn with_heap(pages: usize, body: impl FnOnce(&mut Heap<ArenaPages>) -> bool) -> bool {
    let Some(Ok(pa)) = memory::with_allocator(|global| global.alloc_contiguous(pages as u64, &DirectMap)) else { return false };
    let mut heap = Heap::new(ArenaPages { base: phys_to_virt(pa) as usize, used: [false; 64], pages });
    heap.set_checks(!cfg!(feature = "missing-heap-poison"), !cfg!(feature = "missing-heap-double-free-check"));
    let passed = body(&mut heap);
    let returned = memory::with_allocator(|global| (0..pages as u64).all(|i| global.free(pa + i * FRAME, &mut DirectMap).is_ok()));
    returned == Some(true) && passed
}

fn heap_basic() -> bool {
    let boxed = Box::new([7u8; 100]);
    let mut numbers: Vec<u64> = Vec::new();
    for i in 0..1000u64 {
        numbers.push(i * i);
    }
    let mut text = String::new();
    for i in 0..50 {
        text.push_str("ivoire-");
        text.push((b'a' + (i % 26) as u8) as char);
    }
    boxed.iter().all(|&b| b == 7) && numbers.iter().enumerate().all(|(i, &n)| n == (i * i) as u64)
        && text.len() == 50 * 8 && text.starts_with("ivoire-a") && text.ends_with("ivoire-x")
}

fn heap_classes() -> bool {
    with_heap(32, |heap| {
        let mut blocks: Vec<(*mut u8, usize, usize, u8)> = Vec::new();
        let mut tag = 1u8;
        for class in crate::heap::CLASSES {
            for size in [class / 2 + 1, class] {
                for align in [1usize, 8, 16, class] {
                    let block = heap.alloc(size, align);
                    if block.is_null() || block as usize % align != 0 || block as usize % class != 0 {
                        return false;
                    }
                    // Safety: a block just returned by the heap, `size` bytes.
                    unsafe { core::ptr::write_bytes(block, tag, size) };
                    blocks.push((block, size, align, tag));
                    tag += 1;
                }
            }
        }
        // Safety: reads only the blocks written above.
        let intact = blocks.iter().all(|&(b, size, _, tag)| (0..size).all(|i| unsafe { *b.add(i) } == tag));
        let freed = blocks.iter().all(|&(b, size, align, _)| heap.free(b, size, align) == Ok(()));
        intact && freed && pages_in_use(heap) == 0
    })
}

fn heap_large() -> bool {
    with_heap(48, |heap| {
        let sizes = [2049usize, 5000, 33000];
        let mut blocks: Vec<(*mut u8, usize)> = Vec::new();
        for (i, &size) in sizes.iter().enumerate() {
            let block = heap.alloc(size, 8);
            if block.is_null() || (size > 2048 && block as usize % PAGE != 0) {
                return false;
            }
            // Safety: a block just returned by the heap.
            unsafe { core::ptr::write_bytes(block, 0x30 + i as u8, size) };
            blocks.push((block, size));
        }
        // Safety: reads only the blocks written above.
        let intact = blocks.iter().enumerate().all(|(i, &(b, size))| (0..size).all(|j| unsafe { *b.add(j) } == 0x30 + i as u8));
        // A free with the wrong size cannot release part of a block (the header records its exact length).
        let wrong_size_refused = heap.free(blocks[2].0, 5000, 8) == Err(HeapError::Invalid)
            && heap.free(blocks[1].0, 33000, 8) == Err(HeapError::Invalid);
        let freed = blocks.iter().all(|&(b, size)| heap.free(b, size, 8) == Ok(()));
        intact && wrong_size_refused && freed && pages_in_use(heap) == 0 && heap.large_pages == 0
    })
}

/// Real global heap: a balanced workload returns every frame to the physical allocator.
fn heap_no_leak() -> bool {
    let before = memory::with_allocator(|g| g.free_frames());
    let blocks_before = kalloc::HEAP.stats().0;
    {
        let mut boxes: Vec<Box<[u8]>> = Vec::new();
        for i in 0..300usize {
            let size = 1 + (i * 37) % 3000;
            boxes.push(alloc::vec![(i % 251) as u8; size].into_boxed_slice());
        }
        let ok = boxes.iter().enumerate().all(|(i, b)| b.iter().all(|&x| x == (i % 251) as u8));
        if !ok {
            return false;
        }
        let mut big: Vec<u32> = Vec::new();
        for i in 0..20_000u32 {
            big.push(i);
        }
        if big[19_999] != 19_999 {
            return false;
        }
    }
    memory::with_allocator(|g| g.free_frames()) == before && kalloc::HEAP.stats().0 == blocks_before
}

fn heap_double_free() -> bool {
    with_heap(4, |heap| {
        let (a, keep) = (heap.alloc(64, 8), heap.alloc(64, 8));
        let _ = keep;
        !a.is_null() && heap.free(a, 64, 8) == Ok(()) && heap.free(a, 64, 8) == Err(HeapError::DoubleFree)
    })
}

fn heap_invalid_free() -> bool {
    with_heap(4, |heap| {
        let a = heap.alloc(100, 8);
        if a.is_null() {
            return false;
        }
        let page = (a as usize & !(PAGE - 1)) as *mut u8;
        heap.free(a.wrapping_add(1), 100, 8) == Err(HeapError::Invalid)
            && heap.free(a.wrapping_add(64), 100, 8) == Err(HeapError::Invalid)
            && heap.free(a, 300, 8) == Err(HeapError::Invalid)
            && heap.free(page, 100, 8) == Err(HeapError::Invalid)
            && heap.free(core::ptr::null_mut(), 100, 8) == Err(HeapError::Invalid)
            // Pointers outside the page source (low half, other pages) are rejected before any header is read.
            && heap.free(0x1000 as *mut u8, 64, 8) == Err(HeapError::Invalid)
            && heap.free(0x10 as *mut u8, 3000, 8) == Err(HeapError::Invalid)
            && heap.free(a, 4000, 8) == Err(HeapError::Invalid)
            && heap.free(a, 100, 8) == Ok(())
    })
}

fn heap_use_after_free() -> bool {
    with_heap(4, |heap| {
        let (a, keep) = (heap.alloc(64, 8), heap.alloc(64, 8));
        if a.is_null() || keep.is_null() || heap.free(a, 64, 8).is_err() {
            return false;
        }
        // Control: free, then allocate again without writing: the very same slot comes back, nothing is quarantined.
        let again = heap.alloc(64, 8);
        if again != a || heap.quarantined_slots != 0 || heap.free(again, 64, 8).is_err() {
            return false;
        }
        // A write to the last byte after free must be caught: the slot is quarantined, the allocation moves on.
        // Safety: deliberate write into a freed slot of the private heap's own page.
        unsafe { core::ptr::write_volatile(a.add(10), 0x41) };
        let next = heap.alloc(64, 8);
        // ... and the quarantined slot never comes back, even through a (double) free of it.
        !next.is_null() && next != a && heap.quarantined_slots == 1 && heap.free(a, 64, 8) == Err(HeapError::DoubleFree)
    })
}

/// A write to the free-list link of a freed slot must not turn into a wild access or a duplicate block.
fn heap_corrupt_link() -> bool {
    with_heap(4, |heap| {
        let (a, keep) = (heap.alloc(64, 8), heap.alloc(64, 8));
        if a.is_null() || keep.is_null() || heap.free(a, 64, 8).is_err() {
            return false;
        }
        // Safety: deliberate write into the last two bytes (the link) of a freed slot of the private heap's page.
        unsafe { core::ptr::write_unaligned(a.add(62) as *mut u16, 0x7fff) };
        let base = heap.pages_mut().base;
        let mut seen: Vec<*mut u8> = alloc::vec![keep];
        for _ in 0..80 {
            let block = heap.alloc(64, 8);
            if block.is_null() {
                break;
            }
            if (block as usize) < base || (block as usize) >= base + 4 * PAGE || seen.contains(&block) {
                return false;
            }
            seen.push(block);
        }
        heap.quarantined_slots >= 1
    })
}

/// Same class: the very same block; different class or large: content preserved.
fn heap_realloc() -> bool {
    use alloc::alloc::{alloc, dealloc, realloc, Layout};
    let Ok(l40) = Layout::from_size_align(40, 8) else { return false };
    // Safety: standard GlobalAlloc usage with consistent layouts; every block is freed with its final layout.
    unsafe {
        let p = alloc(l40);
        if p.is_null() {
            return false;
        }
        core::ptr::write_bytes(p, 0x5a, 40);
        let same = realloc(p, l40, 60);
        let grown = realloc(same, Layout::from_size_align_unchecked(60, 8), 100);
        let large = realloc(grown, Layout::from_size_align_unchecked(100, 8), 5000);
        let shrunk = realloc(large, Layout::from_size_align_unchecked(5000, 8), 24);
        let ok = same == p && !grown.is_null() && !large.is_null() && !shrunk.is_null()
            && (0..24).all(|i| *shrunk.add(i) == 0x5a);
        dealloc(shrunk, Layout::from_size_align_unchecked(24, 8));
        ok
    }
}

fn heap_reentrancy() -> bool {
    kalloc::HEAP.refuses_reentrant_allocation()
}

fn heap_fuzz() -> bool {
    with_heap(60, |heap| {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut live: Vec<(*mut u8, usize, usize, u8)> = Vec::new();
        for _ in 0..2000 {
            if live.is_empty() || next() % 5 < 3 {
                let size = if next() % 10 < 8 { 1 + (next() % 2048) as usize } else { 2049 + (next() % 9000) as usize };
                let align = [1usize, 8, 16, 64, 256][(next() % 5) as usize];
                let block = heap.alloc(size, align);
                if block.is_null() {
                    continue;
                }
                let tag = (next() % 250) as u8 + 1;
                if block as usize % align != 0 {
                    return false;
                }
                // Safety: a block just returned by the heap.
                unsafe { core::ptr::write_bytes(block, tag, size) };
                live.push((block, size, align, tag));
            } else {
                let index = (next() as usize) % live.len();
                let (block, size, align, tag) = live.swap_remove(index);
                // Safety: reads a block this test still owns.
                if !(0..size).all(|i| unsafe { *block.add(i) } == tag) || heap.free(block, size, align) != Ok(()) {
                    return false;
                }
            }
        }
        // Safety: reads blocks this test still owns.
        let intact = live.iter().all(|&(b, size, _, tag)| (0..size).all(|i| unsafe { *b.add(i) } == tag));
        let freed = live.iter().all(|&(b, size, align, _)| heap.free(b, size, align) == Ok(()));
        intact && freed && pages_in_use(heap) == 0
    })
}

fn heap_oom() -> bool {
    with_heap(3, |heap| {
        let mut blocks: Vec<*mut u8> = Vec::new();
        loop {
            let block = heap.alloc(1024, 8);
            if block.is_null() {
                break;
            }
            blocks.push(block);
        }
        let exhausted = blocks.len() == 9 && heap.alloc(4 * PAGE, 8).is_null();
        let freed = blocks.iter().all(|&b| heap.free(b, 1024, 8) == Ok(()));
        exhausted && freed && pages_in_use(heap) == 0 && !heap.alloc(2 * PAGE, 8).is_null()
    })
}

// ----------------------------------------------------------------------------------------------------------------
// Kernel virtual memory manager and guarded stacks.

/// A window address far from any stack slot, for plain map/unmap tests.
const PROBE: u64 = vmm::WINDOW_BASE + 0x2000_0000;

fn frame_zeroed() -> Option<u64> {
    memory::with_allocator(|g| g.alloc_zeroed(&mut DirectMap))?.ok()
}

fn frame_release(pa: u64) -> bool {
    memory::with_allocator(|g| g.free(pa, &mut DirectMap).is_ok()) == Some(true)
}

/// Decode a kernel address in the live tables with the independent walker (tables created at run time included).
fn live_walk(va: u64) -> Walk {
    let (root, _, _) = arch::mmu::expected_registers();
    // Safety: descriptors hold physical addresses, reachable through the direct map.
    walk_dynamic(|pa| unsafe { read_volatile(phys_to_virt(pa) as *const u64) }, root, va & (VA_LIMIT - 1))
}

fn vmm_map_unmap() -> bool {
    let Some(pa) = frame_zeroed() else { return false };
    let ok = vmm::map(PROBE, pa, Perm::Rw) == Ok(())
        && vmm::map(PROBE, pa, Perm::Rw) == Err(vmm::VmmError::AlreadyMapped)
        && vmm::map(PROBE + 1, pa, Perm::Rw) == Err(vmm::VmmError::OutOfRange)
        && vmm::map(vmm::WINDOW_BASE - PAGE as u64, pa, Perm::Rw) == Err(vmm::VmmError::OutOfRange)
        && arch::mmu::at_read(PROBE) == Ok(pa)
        && {
            // Safety: the page was just mapped read/write to a frame we own.
            unsafe { write_volatile(PROBE as *mut u64, 0x0123_4567_89ab_cdef) };
            word(pa, 0) == 0x0123_4567_89ab_cdef // the same bytes through the direct map
        }
        && vmm::unmap(PROBE) == Some(pa)
        && arch::mmu::at_read(PROBE) == Err(0x07)
        && vmm::unmap(PROBE).is_none()
        && vmm::unmap(PROBE + 0x1000).is_none();
    frame_release(pa) && ok
}

/// The tables built at run time decode (independently of the VMM) as read/write, never executable, level-3 pages.
fn vmm_descriptors() -> bool {
    let Some(pa) = frame_zeroed() else { return false };
    let mapped = vmm::map(PROBE, pa, Perm::Rw) == Ok(());
    let rw = live_walk(PROBE) == (Walk::Mapped { pa, perm: Perm::Rw, level: 3 });
    let unmapped = vmm::unmap(PROBE) == Some(pa);
    let gone = live_walk(PROBE) == (Walk::Fault { level: 3 });
    // A 2 MiB region of the window that was never used has no level-3 table: fault at level 2.
    let untouched = live_walk(vmm::WINDOW_BASE + 0x3fe0_0000) == (Walk::Fault { level: 2 });
    // The direct map is a different region: not affected.
    // (first address past the 4 MiB image window: ordinary RAM, a 2 MiB read-write block)
    let direct = matches!(live_walk(phys_to_virt(0x4040_0000)), Walk::Mapped { perm: Perm::Rw, .. });
    frame_release(pa) && mapped && rw && unmapped && gone && untouched && direct
}

fn vmm_stack_guards() -> bool {
    let Some(stack) = vmm::alloc_stack() else { return false };
    let guard = vmm::GUARD_SIZE;
    let data_ok = (0..vmm::STACK_PAGES as u64).all(|i| arch::mmu::at_read(stack.low + i * PAGE as u64).is_ok())
        && arch::mmu::at_read(stack.top - 8).is_ok() && stack.top % 16 == 0 && stack.top - stack.low == vmm::STACK_SIZE;
    // Both guards: every page, first and last byte, is a level-3 translation fault.
    let faults = |va: u64| arch::mmu::at_read(va) == Err(0x07);
    let below = faults(stack.low - 1) && faults(stack.low - 8) && faults(stack.low - guard) && faults(stack.low - guard / 2);
    let above = faults(stack.top) && faults(stack.top + 8) && faults(stack.top + guard - 1) && faults(stack.top + guard / 2);
    vmm::free_stack(&stack);
    // Released: the data pages are gone too.
    let released = faults(stack.low) && faults(stack.top - 8);
    data_ok && below && above && released
}

fn vmm_stack_isolation() -> bool {
    let (Some(a), Some(b)) = (vmm::alloc_stack(), vmm::alloc_stack()) else { return false };
    // Slots come out lowest first, so the second stack sits above the first, a full slot (guards included) apart.
    let disjoint = a.slot < b.slot && a.top + vmm::GUARD_SIZE <= b.low - vmm::GUARD_SIZE;
    // Stacks arrive zeroed; writes to one are invisible in the other.
    // Safety: both stacks are mapped read/write and owned by this test.
    let zeroed = unsafe { (0..(vmm::STACK_SIZE / 8) as usize).all(|i| read_volatile((a.low as *const u64).add(i)) == 0 && read_volatile((b.low as *const u64).add(i)) == 0) };
    let isolated = unsafe {
        for i in 0..512usize {
            write_volatile((a.low as *mut u64).add(i), 0xaaaa_0000 + i as u64);
            write_volatile((b.top as *mut u64).sub(i + 1), 0xbbbb_0000 + i as u64);
        }
        (0..512usize).all(|i| read_volatile((a.low as *const u64).add(i)) == 0xaaaa_0000 + i as u64
            && read_volatile((b.top as *const u64).sub(i + 1)) == 0xbbbb_0000 + i as u64)
    };
    let (low_a, slot_a) = (a.low, a.slot);
    vmm::free_stack(&a);
    vmm::free_stack(&b);
    // Lowest free slot first: the same address comes back, with fresh zeroed memory.
    let again = vmm::alloc_stack();
    let reused = again.is_some_and(|s| s.low == low_a && s.slot == slot_a
        && unsafe { (0..512usize).all(|i| read_volatile((s.low as *const u64).add(i)) == 0) });
    if let Some(s) = again {
        vmm::free_stack(&s);
    }
    disjoint && zeroed && isolated && reused
}

/// Steady state: stacks come and go with no frame, slot or page-table page left behind.
fn vmm_no_leak() -> bool {
    let Some(warm) = vmm::alloc_stack() else { return false };
    vmm::free_stack(&warm); // creates the level-3 table once; tables are kept for good
    let frames = memory::with_allocator(|g| g.free_frames());
    let (tables, slots) = (vmm::table_pages(), vmm::used_slots());
    for round in 0..100 {
        let mut held: Vec<vmm::KStack> = Vec::new();
        for _ in 0..(1 + round % 4) {
            match vmm::alloc_stack() {
                Some(stack) => held.push(stack),
                None => return false,
            }
        }
        for stack in held.iter().rev() {
            vmm::free_stack(stack);
        }
    }
    memory::with_allocator(|g| g.free_frames()) == frames && vmm::table_pages() == tables && vmm::used_slots() == slots
}

// ----------------------------------------------------------------------------------------------------------------
// Threads and the scheduler (cooperative: no timer tick yet, so every switch is a deliberate `yield`/`join`).

unsafe extern "C" {
    fn regcheck_a() -> u64;
    fn regcheck_b() -> u64;
}

static LOG: [AtomicU8; 32] = [const { AtomicU8::new(0) }; 32];
static LOG_LEN: AtomicUsize = AtomicUsize::new(0);
static RESULT_A: AtomicU64 = AtomicU64::new(u64::MAX);
static RESULT_B: AtomicU64 = AtomicU64::new(u64::MAX);
static SEEN_SP: AtomicU64 = AtomicU64::new(0);

fn log_push(byte: u8) {
    let at = LOG_LEN.fetch_add(1, SeqCst);
    if at < LOG.len() {
        LOG[at].store(byte, SeqCst);
    }
}

fn sched_init() -> bool {
    sched::current() == 1 && sched::live_threads() == 1
}

extern "C" fn logger(id: usize) {
    for _ in 0..4 {
        log_push(id as u8);
        sched::yield_now();
    }
}

/// Three threads yield in turn: the interleaving is exactly round robin.
fn thread_yield_order() -> bool {
    LOG_LEN.store(0, SeqCst);
    let ids = [b'A', b'B', b'C'].map(|c| sched::spawn(logger, c as usize));
    let [Ok(a), Ok(b), Ok(c)] = ids else { return false };
    let joined = sched::join(a) == Ok(0) && sched::join(b) == Ok(0) && sched::join(c) == Ok(0);
    let expected = b"ABCABCABCABC";
    joined && LOG_LEN.load(SeqCst) == expected.len() && expected.iter().enumerate().all(|(i, &byte)| LOG[i].load(SeqCst) == byte)
}

extern "C" fn regcheck_thread_a(_: usize) {
    // Safety: assembly that preserves the callee-saved registers and yields through `svc`.
    RESULT_A.store(unsafe { regcheck_a() }, SeqCst);
}

extern "C" fn regcheck_thread_b(_: usize) {
    // Safety: as above, with a different pattern.
    RESULT_B.store(unsafe { regcheck_b() }, SeqCst);
}

/// Every register, NZCV and SP survive a switch to a thread that overwrites all of them.
fn thread_registers_preserved() -> bool {
    RESULT_A.store(u64::MAX, SeqCst);
    RESULT_B.store(u64::MAX, SeqCst);
    let (Ok(a), Ok(b)) = (sched::spawn(regcheck_thread_a, 0), sched::spawn(regcheck_thread_b, 0)) else { return false };
    sched::join(a) == Ok(0) && sched::join(b) == Ok(0) && RESULT_A.load(SeqCst) == 0 && RESULT_B.load(SeqCst) == 0
}

extern "C" fn exiter(_: usize) {
    sched::exit(1234)
}

fn thread_exit_codes() -> bool {
    let Ok(tid) = sched::spawn(exiter, 0) else { return false };
    sched::join(tid) == Ok(1234)
        && sched::join(tid) == Err(sched::SchedError::Invalid) // joined once only
        && sched::join(sched::current()) == Err(sched::SchedError::Invalid)
        && sched::join(60) == Err(sched::SchedError::Invalid)
        && sched::join(200) == Err(sched::SchedError::Invalid)
        && sched::join(0) == Err(sched::SchedError::Invalid) // the idle thread is not joinable
}

extern "C" fn report_sp(_: usize) {
    SEEN_SP.store(arch::sp(), SeqCst);
}

/// A thread runs on a stack of its own, inside the mapped range, with the guards around it unmapped.
fn thread_stack_is_own_and_guarded() -> bool {
    SEEN_SP.store(0, SeqCst);
    let Ok(tid) = sched::spawn(report_sp, 0) else { return false };
    let Some((low, top)) = sched::stack_of(tid) else { return false };
    let guards = arch::mmu::at_read(low - 8) == Err(0x07) && arch::mmu::at_read(top) == Err(0x07)
        && arch::mmu::at_read(low).is_ok() && arch::mmu::at_read(top - 8).is_ok();
    let joined = sched::join(tid) == Ok(0);
    let sp = SEEN_SP.load(SeqCst);
    let (boot_low, boot_top) = (arch::sp() & !0xffff, arch::sp() | 0xffff);
    guards && joined && sp >= low && sp <= top && !(sp >= boot_low && sp <= boot_top) && sched::stack_of(tid).is_none()
}

extern "C" fn noop(_: usize) {}

/// Frames, stack slots, page-table pages and thread slots all come back after many short-lived threads.
fn thread_lifecycle_no_leak() -> bool {
    let frames = || memory::with_allocator(|g| g.free_frames());
    let before = (frames(), vmm::used_slots(), vmm::table_pages(), kalloc::HEAP.stats(), sched::live_threads());
    for round in 0..40usize {
        let mut batch = [None; 5];
        for slot in batch.iter_mut().take(1 + round % 5) {
            match sched::spawn(noop, 0) {
                Ok(tid) => *slot = Some(tid),
                Err(_) => return false,
            }
        }
        for tid in batch.iter().flatten() {
            if sched::join(*tid) != Ok(0) {
                return false;
            }
        }
    }
    (frames(), vmm::used_slots(), vmm::table_pages(), kalloc::HEAP.stats(), sched::live_threads()) == before
}

/// The thread table fills up cleanly (the failed spawn gives its stack back) and drains completely.
fn thread_table_exhaustion() -> bool {
    let frames = || memory::with_allocator(|g| g.free_frames());
    let (before, slots, tables) = (frames(), vmm::used_slots(), vmm::table_pages());
    let before: Option<u64> = before;
    // A fixed array, not a `Vec`: a heap page held during the measurement would look like a leak.
    let mut tids = [0u8; sched::MAX_THREADS];
    let mut count = 0usize;
    loop {
        match sched::spawn(noop, 0) {
            Ok(tid) => {
                tids[count] = tid;
                count += 1;
            }
            Err(sched::SchedError::NoSlot) => break,
            Err(_) => return false,
        }
    }
    let full = count == sched::MAX_THREADS - 1 - crate::fdt::MAX_CPUS && sched::spawn(noop, 0).is_err() && vmm::used_slots() == slots + count;
    let drained = tids[..count].iter().all(|&tid| sched::join(tid) == Ok(0));
    // Level-3 page tables created for the extra slots are kept for good: they are the only frames not returned.
    let kept = (vmm::table_pages() - tables) as u64;
    full && drained && sched::live_threads() == 1 && frames() == before.map(|b| b - kept) && vmm::used_slots() == slots
}

// ----------------------------------------------------------------------------------------------------------------
// Preemption, sleeping, waiting and locking (the 10 ms scheduler tick is started and stopped inside each test).

static STOP: AtomicBool = AtomicBool::new(false);
static COUNTERS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Spins without ever calling the kernel: only the timer tick can take the CPU away from it.
extern "C" fn spinner(index: usize) {
    while !STOP.load(SeqCst) {
        COUNTERS[index].fetch_add(1, SeqCst);
    }
}

fn sched_preempts_busy_loop() -> bool {
    COUNTERS[0].store(0, SeqCst);
    STOP.store(false, SeqCst);
    sched::start_ticks();
    let Ok(tid) = sched::spawn(spinner, 0) else { return false };
    // The boot thread spins too, without any kernel call: the spinner can only run if the tick preempts us.
    let deadline = timer::counter() + timer::frequency() * 2;
    while COUNTERS[0].load(SeqCst) == 0 && timer::counter() < deadline {
        core::hint::spin_loop();
    }
    let progressed = COUNTERS[0].load(SeqCst) > 0;
    STOP.store(true, SeqCst);
    let joined = sched::join(tid) == Ok(0);
    sched::stop_ticks();
    progressed && joined
}

/// Three identical spinners share the CPU: counted in scheduler ticks, each gets roughly a third.
fn sched_fair_share() -> bool {
    STOP.store(false, SeqCst);
    sched::start_ticks();
    let ids = [0usize, 1, 2].map(|i| sched::spawn(spinner, i));
    let [Ok(a), Ok(b), Ok(c)] = ids else { return false };
    let base = [sched::run_ticks(a), sched::run_ticks(b), sched::run_ticks(c)];
    if !sched::sleep_ticks(40) {
        return false;
    }
    STOP.store(true, SeqCst);
    let got = [sched::run_ticks(a) - base[0], sched::run_ticks(b) - base[1], sched::run_ticks(c) - base[2]];
    let joined = [a, b, c].iter().all(|&tid| sched::join(tid) == Ok(0));
    sched::stop_ticks();
    let total: u32 = got.iter().sum();
    let (min, max) = (*got.iter().min().unwrap_or(&0), *got.iter().max().unwrap_or(&0));
    // 40 ticks were available; allow generous slack for host timing, but nobody starves and nobody hogs.
    joined && total >= 25 && min >= total / 6 && max <= total / 2 + 1
}

extern "C" fn sleeper(packed: usize) {
    let _ = sched::sleep_ticks((packed & 0xff) as u64);
    log_push((packed >> 8) as u8);
}

fn sched_sleep() -> bool {
    sched::start_ticks();
    let period = timer::frequency() / 100;
    // Call `sleep` late in a tick (nine tenths gone): a deadline that forgets the partly elapsed tick wakes about 0.9 tick
    // early, which no interrupt latency can hide (the middle of the tick let an early deadline survive: measured).
    let tick = sched::now_ticks();
    while sched::now_ticks() == tick {
        core::hint::spin_loop();
    }
    let middle = timer::counter() + period * 9 / 10;
    while timer::counter() < middle {
        core::hint::spin_loop();
    }
    let started = timer::counter();
    if !sched::sleep_ticks(5) {
        return false;
    }
    let elapsed = timer::counter() - started;
    let long_enough = elapsed >= 5 * period && elapsed < 80 * period;
    // Three sleepers wake in deadline order, whatever the order they went to sleep in.
    LOG_LEN.store(0, SeqCst);
    let ids = [(b'A', 6usize), (b'B', 2), (b'C', 4)].map(|(c, t)| sched::spawn(sleeper, (c as usize) << 8 | t));
    let [Ok(a), Ok(b), Ok(c)] = ids else { return false };
    let joined = sched::join(a) == Ok(0) && sched::join(b) == Ok(0) && sched::join(c) == Ok(0);
    sched::stop_ticks();
    let ordered = LOG_LEN.load(SeqCst) == 3 && (0..3).map(|i| LOG[i].load(SeqCst)).eq(*b"BCA");
    long_enough && joined && ordered
}

static MUTEX: KMutex = KMutex::new();
static SHARED: AtomicU64 = AtomicU64::new(0);
const WORKERS: usize = 4;
const ROUNDS: u64 = 50;

/// Read, yield, write: a deliberate interleaving point inside the critical section.
fn racy_increment() {
    let value = SHARED.load(SeqCst);
    sched::yield_now();
    SHARED.store(value + 1, SeqCst);
}

extern "C" fn locked_worker(_: usize) {
    for _ in 0..ROUNDS {
        MUTEX.lock();
        racy_increment();
        MUTEX.unlock();
    }
}

extern "C" fn unlocked_worker(_: usize) {
    for _ in 0..ROUNDS {
        racy_increment();
    }
}

fn run_workers(entry: extern "C" fn(usize)) -> Option<u64> {
    SHARED.store(0, SeqCst);
    let mut ids = [0u8; WORKERS];
    for slot in ids.iter_mut() {
        *slot = sched::spawn(entry, 0).ok()?;
    }
    for &tid in &ids {
        if sched::join(tid) != Ok(0) {
            return None;
        }
    }
    Some(SHARED.load(SeqCst))
}

/// With the mutex the count is exact; the same code without it loses updates (the control: the test can fail).
fn sched_mutex_excludes() -> bool {
    if !cfg!(feature = "no-irq") {
        sched::start_ticks();
    }
    let total = WORKERS as u64 * ROUNDS;
    let locked = run_workers(locked_worker);
    let unlocked = run_workers(unlocked_worker);
    if !cfg!(feature = "no-irq") {
        sched::stop_ticks();
    }
    locked == Some(total) && matches!(unlocked, Some(n) if n < total) && MUTEX.owner() == crate::sched_core::NONE
}

static SEMAPHORE: KSemaphore = KSemaphore::new(0);
static CONSUMED: AtomicU64 = AtomicU64::new(0);

extern "C" fn consumer(_: usize) {
    for _ in 0..100 {
        SEMAPHORE.wait();
        CONSUMED.fetch_add(1, SeqCst);
    }
}

extern "C" fn producer(_: usize) {
    for i in 0..100 {
        SEMAPHORE.post();
        if i % 3 == 0 {
            sched::yield_now();
        }
    }
}

/// 100 posts and 100 waits across two threads: nothing lost, nobody stuck, and no unit left over.
fn sched_semaphore() -> bool {
    CONSUMED.store(0, SeqCst);
    if !cfg!(feature = "no-irq") {
        sched::start_ticks();
    }
    // The consumer goes first and blocks on an empty semaphore: the wake-up path, not just the counter.
    let (Ok(c), Ok(p)) = (sched::spawn(consumer, 0), sched::spawn(producer, 0)) else { return false };
    let joined = sched::join(c) == Ok(0) && sched::join(p) == Ok(0);
    if !cfg!(feature = "no-irq") {
        sched::stop_ticks();
    }
    joined && CONSUMED.load(SeqCst) == 100 && SEMAPHORE.count() == 0
}

static GATE: AtomicBool = AtomicBool::new(false);
static GATE_WAITERS: WaitList = WaitList::new();
static PASSED: AtomicU64 = AtomicU64::new(0);

extern "C" fn gate_waiter(_: usize) {
    GATE_WAITERS.wait_while(|| !GATE.load(SeqCst));
    PASSED.fetch_add(1, SeqCst);
}

fn sched_wake_all() -> bool {
    GATE.store(false, SeqCst);
    PASSED.store(0, SeqCst);
    let mut ids = [0u8; 4];
    for slot in ids.iter_mut() {
        let Ok(tid) = sched::spawn(gate_waiter, 0) else { return false };
        *slot = tid;
    }
    // Let every waiter run up to its wait (cooperative switches only: no tick).
    for _ in 0..8 {
        sched::yield_now();
    }
    let none_passed = PASSED.load(SeqCst) == 0;
    GATE.store(true, SeqCst);
    let woken = GATE_WAITERS.wake_all();
    let joined = ids.iter().all(|&tid| sched::join(tid) == Ok(0));
    none_passed && woken == 4 && joined && PASSED.load(SeqCst) == 4 && GATE_WAITERS.wake_one().is_none()
}

/// With only the boot thread asleep, the idle thread (wfi) gets the CPU and hands it back at the wake-up tick.
fn sched_idle_runs() -> bool {
    sched::start_ticks();
    let before = sched::run_ticks(crate::sched_core::IDLE);
    if !sched::sleep_ticks(6) {
        return false;
    }
    let idle_ticks = sched::run_ticks(crate::sched_core::IDLE) - before;
    sched::stop_ticks();
    idle_ticks >= 3
}

fn sched_ticks_stop() -> bool {
    sched::start_ticks();
    if !sched::sleep_ticks(2) {
        return false;
    }
    sched::stop_ticks();
    let count = || (0..4u8).map(sched::run_ticks).sum::<u32>();
    let before = count();
    let until = timer::counter() + timer::frequency() / 20; // 50 ms: five ticks would have fired
    while timer::counter() < until {
        core::hint::spin_loop();
    }
    count() == before && arch::daif() & 0x80 != 0 && !timer::fired()
}

static GATE2: AtomicBool = AtomicBool::new(false);
static GATE2_WAITERS: WaitList = WaitList::new();
static JOIN_RESULT: AtomicU64 = AtomicU64::new(u64::MAX);
static JOIN_TARGET: AtomicU8 = AtomicU8::new(0);

extern "C" fn gated(_: usize) {
    GATE2_WAITERS.wait_while(|| !GATE2.load(SeqCst));
}

extern "C" fn joiner(_: usize) {
    JOIN_RESULT.store(if sched::join(JOIN_TARGET.load(SeqCst)) == Ok(0) { 0 } else { 1 }, SeqCst);
}

/// One joiner per thread: while a thread is already waiting for the target, a second `join` is refused.
fn thread_second_joiner_refused() -> bool {
    GATE2.store(false, SeqCst);
    JOIN_RESULT.store(u64::MAX, SeqCst);
    let (Ok(target), Ok(first)) = (sched::spawn(gated, 0), sched::spawn(joiner, 0)) else { return false };
    JOIN_TARGET.store(target, SeqCst);
    for _ in 0..8 {
        sched::yield_now(); // the target blocks on the gate, the first joiner blocks in `join`
    }
    let refused = sched::join(target) == Err(sched::SchedError::Invalid);
    GATE2.store(true, SeqCst);
    let woken = GATE2_WAITERS.wake_all();
    let finished = sched::join(first) == Ok(0);
    refused && woken == 1 && finished && JOIN_RESULT.load(SeqCst) == 0 && sched::live_threads() == 1
}

/// Detached threads need no join: the reaper gives back their stacks and slots (levels of tables aside).
fn thread_detached_reaped() -> bool {
    let frames = || memory::with_allocator(|g| g.free_frames()).unwrap_or(0);
    let (before, slots, tables) = (frames(), vmm::used_slots(), vmm::table_pages());
    for _ in 0..30 {
        if sched::spawn_detached(noop, 0).is_err() {
            return false;
        }
    }
    let mut rounds = 0;
    while sched::live_threads() > 1 && rounds < 200 {
        sched::yield_now();
        sched::reap_detached();
        rounds += 1;
    }
    let kept = (vmm::table_pages() - tables) as u64;
    sched::live_threads() == 1 && frames() + kept == before && vmm::used_slots() == slots
        && sched::join(sched::MAX_THREADS as u8 - 1) == Err(sched::SchedError::Invalid)
}

// ----------------------------------------------------------------------------------------------------------------
// User address spaces (TTBR0): construction, hardware view from EL0, isolation between spaces, no leaks.

const UVA: u64 = 0x40_0000;

fn user_walk(root: u64, va: u64) -> Walk {
    walk_dynamic(|pa| unsafe { read_volatile(phys_to_virt(pa) as *const u64) }, root, va)
}

fn aspace_map_decode() -> bool {
    let Some(mut space) = AddressSpace::create() else { return false };
    let perms = [Perm::UserRw, Perm::UserRo, Perm::UserRx];
    let mut frames = [0u64; 3];
    for (i, perm) in perms.iter().enumerate() {
        match space.map_zeroed(UVA + i as u64 * 0x1000, *perm) {
            Ok(frame) => frames[i] = frame,
            Err(_) => return false,
        }
    }
    // The independent decoder sees exactly what was asked for, including nG/PXN/UXN.
    let decoded = perms.iter().enumerate().all(|(i, perm)| {
        matches!(user_walk(space.root(), UVA + i as u64 * 0x1000),
                 Walk::Mapped { pa, perm: got, level: 3 } if pa == frames[i] && got == *perm)
    });
    // Neighbour pages stay unmapped; refusals are exact and change nothing.
    let holes = matches!(user_walk(space.root(), UVA + 3 * 0x1000), Walk::Fault { level: 3 })
        && matches!(user_walk(space.root(), UVA + 0x20_0000), Walk::Fault { level: 2 })
        && matches!(user_walk(space.root(), 0x8000_0000), Walk::Fault { level: 1 });
    let before = (space.leaf_frames(), space.table_frames());
    let refused = space.map_zeroed(UVA, Perm::UserRw) == Err(AspaceError::AlreadyMapped)
        && space.map_zeroed(UVA + 0x10, Perm::UserRw) == Err(AspaceError::OutOfRange)
        && space.map_zeroed(0, Perm::UserRw) == Err(AspaceError::OutOfRange)
        && space.map_zeroed(0x7f_0000_0000, Perm::UserRw) == Err(AspaceError::OutOfRange)
        && space.map_zeroed(UVA + 0x9000, Perm::Rw) == Err(AspaceError::NotUserPermission)
        && space.map_zeroed(UVA + 0x9000, Perm::RwProbe) == Err(AspaceError::NotUserPermission);
    let zeroed = frames.iter().all(|&f| (0..512).all(|w| word(f, w) == 0));
    let unchanged = (space.leaf_frames(), space.table_frames()) == before && before == (3, 3);
    space.destroy();
    decoded && holes && refused && zeroed && unchanged
}

fn aspace_el0_permissions() -> bool {
    let Some(mut space) = AddressSpace::create() else { return false };
    let mut ok = true;
    let mut frames = [0u64; 3];
    for (i, perm) in [Perm::UserRw, Perm::UserRo, Perm::UserRx].iter().enumerate() {
        match space.map_zeroed(UVA + i as u64 * 0x1000, *perm) {
            Ok(frame) => frames[i] = frame,
            Err(_) => ok = false,
        }
    }
    // With TTBR0 on the empty page the kernel sees nothing at a user address (pseudo-PAN) ...
    ok &= arch::mmu::at_read(UVA) == Err(0x05);
    space.activate();
    // ... and with the space active, EL0 can read all three, write only the RW page; the unmapped page faults at level 3.
    ok &= (0..3).all(|i| aspace::at_el0(UVA + i * 0x1000, false) == Ok(frames[i as usize]));
    ok &= aspace::at_el0(UVA, true) == Ok(frames[0]);
    ok &= aspace::at_el0(UVA + 0x1000, true).is_err() && aspace::at_el0(UVA + 0x2000, true).is_err();
    ok &= aspace::at_el0(UVA + 0x3000, false) == Err(0x07);
    // The kernel's own memory is not reachable from EL0 (the direct map has no EL0 permission).
    ok &= aspace::at_el0(phys_to_virt(0x4000_0000), false).is_err();
    AddressSpace::deactivate();
    ok &= aspace::at_el0(UVA, false) == Err(0x05);
    space.destroy();
    ok
}

fn ttbr0() -> u64 {
    let value: u64;
    // Safety: system register read.
    unsafe { core::arch::asm!("mrs {0}, TTBR0_EL1", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

fn aspace_isolation() -> bool {
    let (Some(mut a), Some(mut b)) = (AddressSpace::create(), AddressSpace::create()) else { return false };
    let (Ok(fa), Ok(fb)) = (a.map_zeroed(UVA, Perm::UserRw), b.map_zeroed(UVA, Perm::UserRw)) else { return false };
    // B also maps a page A does not have.
    let Ok(only_b) = b.map_zeroed(UVA + 0x1000, Perm::UserRw) else { return false };
    a.activate();
    let asid_a = ttbr0() >> 48;
    let sees_a = aspace::at_el0(UVA, false) == Ok(fa) && aspace::at_el0(UVA + 0x1000, false) == Err(0x07);
    b.activate();
    let asid_b = ttbr0() >> 48;
    let sees_b = aspace::at_el0(UVA, false) == Ok(fb) && aspace::at_el0(UVA + 0x1000, false) == Ok(only_b);
    a.activate();
    let back_to_a = aspace::at_el0(UVA, false) == Ok(fa) && aspace::at_el0(UVA + 0x1000, false) == Err(0x07);
    let tagged = asid_a != 0 && asid_b != 0 && asid_a != asid_b && (ttbr0() >> 48) == asid_a
        && (ttbr0() & 0x0000_ffff_ffff_f000) == a.root();
    AddressSpace::deactivate();
    a.destroy();
    b.destroy();
    // The shared empty TTBR0 page must still be entirely zero (a stray kernel write would give every process a mapping).
    let empty_zero = (0..512).all(|w| word(arch::mmu::expected_registers().1, w) == 0);
    empty_zero && fa != fb && sees_a && sees_b && back_to_a && tagged && ttbr0() == arch::mmu::expected_registers().1
}

fn aspace_no_leak() -> bool {
    let frames = memory::with_allocator(|g| g.free_frames());
    // 600 create/map/activate/destroy cycles: more than two rollovers of the 255 ASIDs of one generation.
    for round in 0..600u64 {
        let Some(mut space) = AddressSpace::create() else { return false };
        for page in 0..(1 + round % 5) {
            // Spread over several L2/L3 tables so table pages are created and freed too.
            let va = UVA + page * 0x20_0000 + (round % 3) * 0x1000;
            if space.map_zeroed(va, if page % 2 == 0 { Perm::UserRw } else { Perm::UserRx }).is_err() {
                return false;
            }
        }
        space.activate();
        let live = ttbr0() & 0x0000_ffff_ffff_f000 == space.root() && ttbr0() >> 48 != 0;
        space.destroy();
        if !live || ttbr0() != arch::mmu::expected_registers().1 {
            return false;
        }
    }
    memory::with_allocator(|g| g.free_frames()) == frames
}

fn aspace_asid_rollover() -> bool {
    // 300 live spaces (more than the 255 ASIDs of a generation), each with its own marked frame at the same VA.
    let mut spaces: Vec<(AddressSpace, u64)> = Vec::new();
    for i in 0..300u64 {
        let Some(mut space) = AddressSpace::create() else { return false };
        let Ok(frame) = space.map_zeroed(UVA, Perm::UserRw) else { return false };
        mem_mark(frame, 0xA5A5_0000_0000_0000 | i);
        spaces.push((space, frame));
    }
    let mut ok = true;
    // Activate in order (a rollover happens near the 255th), then again in reverse: every space must see only its own frame.
    for pass in 0..2 {
        for k in 0..spaces.len() {
            let i = if pass == 0 { k } else { spaces.len() - 1 - k };
            spaces[i].0.activate();
            let frame = spaces[i].1;
            ok &= aspace::at_el0(UVA, false) == Ok(frame) && word(frame, 0) == 0xA5A5_0000_0000_0000 | i as u64;
            ok &= ttbr0() & 0x0000_ffff_ffff_f000 == spaces[i].0.root() && ttbr0() >> 48 != 0;
        }
    }
    AddressSpace::deactivate();
    for (space, _) in spaces {
        space.destroy();
    }
    ok
}

fn mem_mark(pa: u64, value: u64) {
    // Safety: a frame we own, reached through the direct map.
    unsafe { write_volatile(phys_to_virt(pa) as *mut u64, value) };
}
