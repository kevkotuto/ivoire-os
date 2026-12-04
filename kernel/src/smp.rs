//! Secondary processors (lot 16a): start every other core listed in the device tree with PSCI `CPU_ON`, give each its own guarded
//! stacks, let it take the page tables the boot processor is running on, and park it. Nothing is scheduled on them yet (lots
//! 16b-16c): they only prove they are alive, in their own stacks, and say who they are.
//!
//! The boot processor writes one `BootRecord` per core and cleans it to memory (the core starts with the MMU and caches off and
//! reads it by physical address); the core answers through `REPORTS` (atomics, written with the MMU on). A core that does not
//! come up within `TIMEOUT_SECONDS` is reported as failed, never waited for forever.
use core::arch::asm;
use core::ptr::{addr_of, addr_of_mut};
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::timer;
use crate::fdt::{Cpus, PsciConduit, MAX_CPUS};
use crate::{dtb, fdt, vmm};

/// PSCI 0.2+ `CPU_ON` (SMC64 calling convention, also used through `hvc`).
const PSCI_CPU_ON: u64 = 0xC400_0003;
const PSCI_ALREADY_ON: i64 = -4;
const TIMEOUT_SECONDS: u64 = 5;
/// The affinity fields of `MPIDR_EL1` (the bits a device tree `reg` describes).
const MPIDR_AFFINITY: u64 = 0x0000_00ff_00ff_ffff;
const KERNEL_BASE: u64 = 0xFFFF_FF80_0000_0000;

/// What a secondary core reads (by physical address, MMU off) to join. The layout is shared with `secondary_entry`.
#[repr(C, align(64))]
#[derive(Clone, Copy)]
struct BootRecord {
    ttbr0_boot: u64,
    ttbr1: u64,
    mair: u64,
    tcr: u64,
    sctlr: u64,
    ttbr0_final: u64,
    vbar: u64,
    sp_el1: u64,
    sp_el0: u64,
    index: u64,
    /// Written by `secondary_entry` / `secondary_high` as they go (1 entered, 2 MMU on, 3 stacks set; 0xe1 unexpected entry state).
    stage: u64,
    _pad: [u64; 5],
}

const EMPTY_RECORD: BootRecord = BootRecord { ttbr0_boot: 0, ttbr1: 0, mair: 0, tcr: 0, sctlr: 0, ttbr0_final: 0, vbar: 0, sp_el1: 0, sp_el0: 0, index: 0, stage: 0, _pad: [0; 5] };

static mut RECORDS: [BootRecord; MAX_CPUS] = [EMPTY_RECORD; MAX_CPUS];

/// What a core publishes once it runs: all zero until `state` is 1 (release/acquire pair).
struct Report {
    state: AtomicU64,
    mpidr: AtomicU64,
    sp_el0: AtomicU64,
    sp_el1: AtomicU64,
    /// The translation regime the core itself reads back: SCTLR, TCR, MAIR, TTBR0, TTBR1, VBAR, CPACR.
    regs: [AtomicU64; 7],
    /// `PAR_EL1` of an address translation of the core's own stack (must be Normal write-back) and of a low address (must fault).
    par_stack: AtomicU64,
    par_low: AtomicU64,
}

#[allow(clippy::declare_interior_mutable_const)]
const ZERO: AtomicU64 = AtomicU64::new(0);
const NEW_REPORT: Report = Report { state: ZERO, mpidr: ZERO, sp_el0: ZERO, sp_el1: ZERO, regs: [ZERO; 7], par_stack: ZERO, par_low: ZERO };
static REPORTS: [Report; MAX_CPUS] = [NEW_REPORT; MAX_CPUS];

/// The stacks given to each core (`low..top`), kept for the report and the self-test.
#[derive(Clone, Copy, Default)]
struct Stacks {
    el0: (u64, u64),
    el1: (u64, u64),
    emergency: (u64, u64),
}
static mut STACKS: [Stacks; MAX_CPUS] = [Stacks { el0: (0, 0), el1: (0, 0), emergency: (0, 0) }; MAX_CPUS];
static mut CPUS: Cpus = Cpus { mpidr: [0; MAX_CPUS], count: 0, psci: None };
static BOOT_INDEX: AtomicU64 = AtomicU64::new(0);

/// Why a core did not come up: the PSCI return code (0 = accepted) and the last stage the core wrote.
#[derive(Clone, Copy, Debug, Default)]
pub struct Failure {
    pub psci: i64,
    pub stage: u64,
}
static mut FAILURES: [Failure; MAX_CPUS] = [Failure { psci: 0, stage: 0 }; MAX_CPUS];

pub fn failure(index: usize) -> Failure {
    // Safety: written by the boot core before the self-tests run.
    unsafe { (*addr_of!(FAILURES)).get(index).copied().unwrap_or_default() }
}

unsafe extern "C" {
    /// Physical address of `secondary_entry` (see boot.S).
    static secondary_entry_pa: u64;
}

/// What a core needs to find without asking anyone: reached through `TPIDR_EL1`. The layout is shared with `vectors.S` (offset 8,
/// the emergency stack) and `secondary_restart` (offsets 0, 16, 24).
#[repr(C)]
pub struct PerCpu {
    /// Position in the device-tree list.
    pub index: u64,
    /// Top of the stack used for a fault taken while already on the exception stack.
    pub emerg_top: u64,
    pub el1_top: u64,
    pub el0_top: u64,
    pub core_id: u64,
}

static mut PERCPU: [PerCpu; MAX_CPUS] = [const { PerCpu { index: 0, emerg_top: 0, el1_top: 0, el0_top: 0, core_id: 0 } }; MAX_CPUS];

unsafe extern "C" {
    static __emerg_top: u8;
    fn secondary_restart(per_cpu: *const PerCpu) -> !;
}

/// Gives the calling core its `PerCpu` and points `TPIDR_EL1` at it.
fn install_percpu(index: usize, emerg_top: u64, el1_top: u64, el0_top: u64) {
    let entry = PerCpu { index: index as u64, emerg_top, el1_top, el0_top, core_id: u64::from(core_id()) };
    // Safety: each core writes only its own entry, before it uses it.
    unsafe {
        (*addr_of_mut!(PERCPU))[index] = entry;
        let pointer = addr_of!(PERCPU) as usize as u64 + (index * core::mem::size_of::<PerCpu>()) as u64;
        asm!("msr TPIDR_EL1, {0}", "isb", in(reg) pointer, options(nomem, nostack));
    }
}

/// The calling core's `PerCpu`, once `bring_up` has installed it.
pub fn this_cpu() -> Option<&'static PerCpu> {
    let pointer: u64;
    // Safety: system register read at EL1.
    unsafe { asm!("mrs {0}, TPIDR_EL1", out(reg) pointer, options(nomem, nostack, preserves_flags)) };
    // Safety: non-zero values are only ever written by `install_percpu`, and point into the static array.
    (pointer != 0).then(|| unsafe { &*(pointer as *const PerCpu) })
}

/// A number that tells the cores apart without any set-up: the affinity fields of `MPIDR_EL1` folded into 24 bits.
pub fn core_id() -> u32 {
    let m = mpidr();
    ((m & 0xff) | ((m >> 8) & 0xff) << 8 | ((m >> 16) & 0xff) << 16) as u32
}

/// `MPIDR_EL1` of the calling core, affinity bits only.
pub fn mpidr() -> u64 {
    let value: u64;
    // Safety: system register read at EL1.
    unsafe { asm!("mrs {0}, MPIDR_EL1", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value & MPIDR_AFFINITY
}

/// `SP_EL1` cannot be read with `mrs` at EL1 (it is an EL2 register): select it with `SPSel` for one instruction, then go back.
/// IRQs are masked by the caller (the first thing a secondary core does, and the boot core before the tick starts).
fn read_sp_el1() -> u64 {
    let value: u64;
    // Safety: no stack access between the two `msr`; an exception taken in the window would select SP_EL1 itself and `eret` back.
    unsafe { asm!("msr spsel, #1", "mov {0}, sp", "msr spsel, #0", out(reg) value, options(nomem)) };
    value
}

fn translate(address: u64) -> u64 {
    let par: u64;
    // Safety: address translation instruction at EL1; it reads the tables and writes PAR_EL1.
    unsafe { asm!("at s1e1r, {va}", "isb", "mrs {par}, PAR_EL1", va = in(reg) address, par = out(reg) par, options(nostack)) };
    par
}

/// The registers that define the translation regime of the calling core, read back from the hardware.
fn regime() -> [u64; 7] {
    let mut out = [0u64; 7];
    // Safety: system register reads at EL1.
    unsafe {
        asm!("mrs {0}, SCTLR_EL1", out(reg) out[0], options(nomem, nostack));
        asm!("mrs {0}, TCR_EL1", out(reg) out[1], options(nomem, nostack));
        asm!("mrs {0}, MAIR_EL1", out(reg) out[2], options(nomem, nostack));
        asm!("mrs {0}, TTBR0_EL1", out(reg) out[3], options(nomem, nostack));
        asm!("mrs {0}, TTBR1_EL1", out(reg) out[4], options(nomem, nostack));
        asm!("mrs {0}, VBAR_EL1", out(reg) out[5], options(nomem, nostack));
        asm!("mrs {0}, CPACR_EL1", out(reg) out[6], options(nomem, nostack));
    }
    out
}

fn publish(report: &Report) {
    report.mpidr.store(mpidr(), Ordering::Relaxed);
    report.sp_el0.store(crate::arch::sp(), Ordering::Relaxed);
    report.sp_el1.store(read_sp_el1(), Ordering::Relaxed);
    for (slot, value) in report.regs.iter().zip(regime()) {
        slot.store(value, Ordering::Relaxed);
    }
    report.par_stack.store(translate(crate::arch::sp()), Ordering::Relaxed);
    report.par_low.store(translate(0x4008_1000), Ordering::Relaxed); // the boot image's physical address: only TTBR0 could reach it
    report.state.store(1, Ordering::Release);
}

/// Where a secondary core lands after `secondary_entry` has enabled the MMU. Never returns.
#[unsafe(no_mangle)]
extern "C" fn secondary_main(index: u64) -> ! {
    let i = (index as usize).min(MAX_CPUS - 1);
    // Safety: written by the boot core before this core was started.
    let stacks = unsafe { (*addr_of!(STACKS))[i] };
    install_percpu(i, stacks.emergency.1, stacks.el1.1, stacks.el0.1);
    // The GIC is on (the boot core did that before starting us): our own interface and software interrupts.
    GIC_TARGET[i].store(u64::from(crate::drivers::gicv2::init_core()), Ordering::Release);
    publish(&REPORTS[i]);
    secondary_idle(index)
}

/// What a parked core does: wait for a job (test jobs, for now), run it, say it is done. A job that faults ends in
/// `secondary_fault`, which records the fault and comes back here with fresh stacks.
#[unsafe(no_mangle)]
extern "C" fn secondary_idle(index: u64) -> ! {
    let i = (index as usize).min(MAX_CPUS - 1);
    // Safety: unmask IRQs on this core: software interrupts from the other cores are the only ones that can arrive here.
    unsafe { asm!("msr daifclr, #2", options(nomem, nostack)) };
    loop {
        let job = JOBS[i].swap(0, Ordering::Acquire);
        if job == 0 {
            // Safety: wait for a job publication or an interrupt.
            unsafe { asm!("wfe", options(nomem, nostack)) };
            continue;
        }
        let result = run_job(i, job);
        DONE[i].store(result, Ordering::Relaxed);
        DONE_COUNT[i].fetch_add(1, Ordering::Release);
    }
}

// ------------------------------------------------------------------------------------------------ software interrupts

/// Software interrupts (SGIs) received by each core, and the number of the last.
static IPI_COUNT: [AtomicU64; MAX_CPUS] = [ZERO; MAX_CPUS];
static IPI_LAST: [AtomicU64; MAX_CPUS] = [ZERO; MAX_CPUS];
/// Interrupts a secondary core took that were not software interrupts: always a bug.
static STRAY_IRQ: AtomicU64 = AtomicU64::new(0);
/// Each core's bit in a GIC target list.
static GIC_TARGET: [AtomicU64; MAX_CPUS] = [ZERO; MAX_CPUS];

/// A software interrupt arrived on the calling core.
pub fn on_ipi(id: u32) {
    if let Some(cpu) = this_cpu() {
        IPI_LAST[cpu.index as usize].store(u64::from(id), Ordering::Relaxed);
        IPI_COUNT[cpu.index as usize].fetch_add(1, Ordering::Release);
    }
}

/// IRQ vector on a secondary core: acknowledge, count, end. `false` on the boot core (the usual path handles it).
pub fn secondary_irq() -> bool {
    let Some(cpu) = this_cpu() else { return false };
    if cpu.index == BOOT_INDEX.load(Ordering::Relaxed) || cpu.el0_top == 0 {
        return false;
    }
    let raw = crate::drivers::gicv2::acknowledge();
    let id = raw & 0x3ff;
    if id == crate::drivers::gicv2::SPURIOUS {
        return true;
    }
    if id < 16 {
        on_ipi(id);
    } else {
        if id == 30 {
            timer::stop(); // a level interrupt: silence the source first, or it fires again the moment it is ended
        }
        STRAY_IRQ.fetch_add(1, Ordering::Relaxed);
    }
    crate::drivers::gicv2::end_of_interrupt(raw);
    true
}

/// Rings core `index` with software interrupt `id`. `false` if that core never said which interface it is.
pub fn send_ipi(index: usize, id: u32) -> bool {
    let target = GIC_TARGET.get(index).map_or(0, |t| t.load(Ordering::Acquire));
    if target == 0 {
        return false;
    }
    crate::drivers::gicv2::send_sgi(target as u32, id);
    true
}

pub fn ipi_count(index: usize) -> u64 {
    IPI_COUNT.get(index).map_or(0, |c| c.load(Ordering::Acquire))
}

pub fn ipi_last(index: usize) -> u64 {
    IPI_LAST.get(index).map_or(0, |c| c.load(Ordering::Relaxed))
}

pub fn stray_irqs() -> u64 {
    STRAY_IRQ.load(Ordering::Relaxed)
}

// ------------------------------------------------------------------------------------------------ jobs run on other cores

pub const JOB_NOP: u64 = 1;
pub const JOB_LOW_READ: u64 = 2;
pub const JOB_WRITE_RODATA: u64 = 3;
pub const JOB_EXEC_DATA: u64 = 4;
pub const JOB_FP: u64 = 5;
pub const JOB_STACK_GUARD: u64 = 6;
pub const JOB_BRK: u64 = 7;
/// Reports the core's `PerCpu` (index and emergency stack top), packed for the caller.
pub const JOB_WHO: u64 = 8;
/// A fault taken while `SP_EL1` is selected: it must land on this core's own emergency stack.
pub const JOB_DOUBLE: u64 = 9;
/// Prints `STRESS_LINES` lines on the console at the same time as the other cores (see `selftest::smp_console_stress`).
pub const JOB_STRESS: u64 = 10;
pub const STRESS_LINES: u64 = 40;
/// Makes the core take a timer interrupt (PPI 30), which is not a software interrupt: it must be counted as stray, once handled.
pub const JOB_STRAY: u64 = 11;

/// One line of the console stress: a header, the core and the sequence number in hex, then a filler made of the core's digit. The
/// lock keeps it in one piece; without it another core's characters land in the middle and the checker rejects the line.
pub fn stress_line(core: u64, sequence: u64) {
    crate::uart::locked(|| {
        crate::uart::text("STRESS ");
        crate::uart::byte(b"0123456789abcdef"[(core & 15) as usize]);
        crate::uart::byte(b' ');
        crate::uart::byte(b"0123456789abcdef"[((sequence >> 4) & 15) as usize]);
        crate::uart::byte(b"0123456789abcdef"[(sequence & 15) as usize]);
        crate::uart::byte(b' ');
        for _ in 0..48 {
            crate::uart::byte(b"0123456789abcdef"[(core & 15) as usize]);
        }
        crate::uart::text("\n");
    });
}

static JOBS: [AtomicU64; MAX_CPUS] = [ZERO; MAX_CPUS];
static DONE: [AtomicU64; MAX_CPUS] = [ZERO; MAX_CPUS];
static DONE_COUNT: [AtomicU64; MAX_CPUS] = [ZERO; MAX_CPUS];
static FAULT_COUNT: [AtomicU64; MAX_CPUS] = [ZERO; MAX_CPUS];
static FAULT_REPORT: [[AtomicU64; 6]; MAX_CPUS] = [const { [ZERO; 6] }; MAX_CPUS];

static READ_ONLY: u64 = 0x1357_9bdf;
static mut WRITABLE: u64 = 0;

fn run_job(index: usize, job: u64) -> u64 {
    // Safety (all the deliberate accesses below): each one is *meant* to fault; the handler records it and the core restarts.
    unsafe {
        match job {
            JOB_NOP => 1,
            JOB_LOW_READ => core::ptr::read_volatile(0x4008_1000 as *const u64),
            JOB_WRITE_RODATA => {
                core::ptr::write_volatile(addr_of!(READ_ONLY) as *mut u64, 1);
                0
            }
            JOB_EXEC_DATA => {
                let target: extern "C" fn() = core::mem::transmute(addr_of!(WRITABLE) as usize);
                target();
                0
            }
            JOB_FP => {
                asm!(".inst 0x9e6703e0", options(nomem, nostack)); // fmov d0, xzr (the softfloat target has no FP assembler)
                0
            }
            JOB_STACK_GUARD => {
                let low = (*addr_of!(STACKS))[index].el0.0;
                core::ptr::read_volatile((low - 8) as *const u64)
            }
            JOB_BRK => {
                asm!("brk #0x5a", options(nomem, nostack));
                0
            }
            JOB_WHO => this_cpu().map_or(0, |cpu| (cpu.index << 56) | (cpu.emerg_top & 0x00ff_ffff_ffff_ffff)),
            JOB_DOUBLE => {
                asm!("msr spsel, #1", "ldr {t}, [{a}]", a = in(reg) 0x4008_1000u64, t = out(reg) _, options(nostack));
                0
            }
            JOB_STRAY => {
                let before = STRAY_IRQ.load(Ordering::Relaxed);
                crate::drivers::gicv2::enable_local(30);
                timer::start(timer::frequency() / 100);
                let end = timer::counter() + timer::frequency() / 2;
                while STRAY_IRQ.load(Ordering::Relaxed) == before && timer::counter() < end {
                    core::hint::spin_loop();
                }
                timer::stop();
                crate::drivers::gicv2::disable_local(30);
                STRAY_IRQ.load(Ordering::Relaxed) - before
            }
            JOB_STRESS => {
                let me = this_cpu().map_or(0, |cpu| cpu.index);
                for sequence in 0..STRESS_LINES {
                    stress_line(me, sequence);
                }
                STRESS_LINES
            }
            _ => 0,
        }
    }
}

/// What came of a job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done(u64),
    /// The core took a fault: vector, ESR, ELR, FAR and the id of the core that took it.
    Faulted { vector: u64, esr: u64, elr: u64, far: u64, core: u64, sp: u64 },
    /// No online core accepted the request.
    Silent,
    /// The core did not answer in time. A nonzero mailbox still contains an unclaimed job.
    TimedOut { pending: u64 },
}

fn wake_job_receivers() {
    // Safety: complete publication before waking cores that wait in WFE.
    unsafe { asm!("dsb ish", "sev", options(nostack)) };
}

/// Hands `job` to secondary core `index` without waiting; `finish` collects the answer with the value returned here.
pub fn post(index: usize, job: u64) -> Option<(u64, u64)> {
    if index >= MAX_CPUS || REPORTS[index].state.load(Ordering::Acquire) != 1 {
        return None;
    }
    let baseline = (DONE_COUNT[index].load(Ordering::Acquire), FAULT_COUNT[index].load(Ordering::Acquire));
    JOBS[index].store(job, Ordering::Release);
    wake_job_receivers();
    Some(baseline)
}

/// Runs `job` on secondary core `index` and waits (bounded) for it to finish or fault.
pub fn run_on(index: usize, job: u64) -> Outcome {
    match post(index, job) {
        Some(baseline) => finish(index, baseline),
        None => Outcome::Silent,
    }
}

/// Waits (bounded) for the job posted when `baseline` was taken.
pub fn finish(index: usize, (done, faults): (u64, u64)) -> Outcome {
    let frequency = timer::frequency();
    let start = timer::counter();
    let deadline = start + TIMEOUT_SECONDS * frequency;
    let wake_interval = (frequency / 100).max(1);
    let mut wake_at = start + wake_interval;
    loop {
        if FAULT_COUNT[index].load(Ordering::Acquire) != faults {
            let r = &FAULT_REPORT[index];
            return Outcome::Faulted {
                vector: r[0].load(Ordering::Relaxed),
                esr: r[1].load(Ordering::Relaxed),
                elr: r[2].load(Ordering::Relaxed),
                far: r[3].load(Ordering::Relaxed),
                core: r[4].load(Ordering::Relaxed),
                sp: r[5].load(Ordering::Relaxed),
            };
        }
        if DONE_COUNT[index].load(Ordering::Acquire) != done {
            return Outcome::Done(DONE[index].load(Ordering::Relaxed));
        }
        let now = timer::counter();
        if now > deadline {
            return Outcome::TimedOut { pending: JOBS[index].load(Ordering::Acquire) };
        }
        // QEMU MTTCG can lose a SEV while a vCPU enters WFE (QEMU #4670).
        // Retry the notification every 10 ms while the original job is unclaimed.
        if now >= wake_at {
            if JOBS[index].load(Ordering::Acquire) != 0 {
                wake_job_receivers();
            }
            wake_at = now + wake_interval;
        }
        core::hint::spin_loop();
    }
}

/// Called first by the fatal exception handler: when the fault happened on a secondary core, record it and restart that core
/// (it never returns); on the boot core it returns and the usual fatal path goes on.
pub fn secondary_fault(vector: u64, esr: u64, elr: u64, far: u64) {
    let Some(cpu) = this_cpu() else { return };
    if cpu.index == BOOT_INDEX.load(Ordering::Relaxed) || cpu.el0_top == 0 {
        return;
    }
    let i = cpu.index as usize;
    let r = &FAULT_REPORT[i];
    for (slot, value) in r.iter().zip([vector, esr, elr, far, cpu.core_id, crate::arch::sp()]) {
        slot.store(value, Ordering::Relaxed);
    }
    FAULT_COUNT[i].fetch_add(1, Ordering::Release);
    // Safety: `cpu` is this core's own entry; the routine resets both stacks and re-enters `secondary_idle`.
    unsafe { secondary_restart(cpu) }
}

fn psci_cpu_on(conduit: PsciConduit, target: u64, entry: u64, context: u64) -> i64 {
    let mut result = PSCI_CPU_ON;
    // Safety: the SMC calling convention preserves nothing but the stack and the callee-saved registers; the C ABI clobber
    // list says exactly that.
    unsafe {
        match conduit {
            PsciConduit::Hvc => asm!("hvc #0", inout("x0") result, in("x1") target, in("x2") entry, in("x3") context, clobber_abi("C"), options(nostack)),
            PsciConduit::Smc => asm!("smc #0", inout("x0") result, in("x1") target, in("x2") entry, in("x3") context, clobber_abi("C"), options(nostack)),
        }
    }
    result as i64
}

/// Clean a range to the point of coherency so a core running with caches off reads what was written.
fn clean_to_memory(start: u64, len: u64) {
    let mut address = start & !63;
    // Safety: cache maintenance by address on mapped kernel memory.
    unsafe {
        while address < start + len {
            asm!("dc cvac, {0}", in(reg) address, options(nostack));
            address += 64;
        }
        asm!("dsb sy", options(nostack));
    }
}

fn live(register: &str) -> u64 {
    let value: u64;
    // Safety: system register reads at EL1.
    unsafe {
        match register {
            "ttbr1" => asm!("mrs {0}, TTBR1_EL1", out(reg) value, options(nomem, nostack)),
            "ttbr0" => asm!("mrs {0}, TTBR0_EL1", out(reg) value, options(nomem, nostack)),
            "tcr" => asm!("mrs {0}, TCR_EL1", out(reg) value, options(nomem, nostack)),
            "mair" => asm!("mrs {0}, MAIR_EL1", out(reg) value, options(nomem, nostack)),
            "sctlr" => asm!("mrs {0}, SCTLR_EL1", out(reg) value, options(nomem, nostack)),
            _ => asm!("mrs {0}, VBAR_EL1", out(reg) value, options(nomem, nostack)),
        }
    }
    value
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmpError {
    /// The device tree does not describe the processors, or not the boot one.
    NoCpuList,
    /// More than one core and no usable PSCI.
    NoPsci,
    NoStack,
}

#[derive(Clone, Copy, Debug)]
pub struct Summary {
    /// Cores in the device tree (the boot core included).
    pub expected: usize,
    /// Cores running, the boot core included.
    pub online: usize,
    /// Secondary cores that PSCI refused or that never answered.
    pub failed: usize,
    /// A second `CPU_ON` for a core already running was refused with `ALREADY_ON` (PSCI -4), as the firmware must.
    pub second_start_refused: bool,
}

/// Start every secondary core. Called once, by the boot core, with the final page tables live and the stack allocator ready.
pub fn bring_up() -> Result<Summary, SmpError> {
    let blob = dtb::blob().ok_or(SmpError::NoCpuList)?;
    let cpus = fdt::Fdt::parse(blob).and_then(|tree| tree.cpus()).map_err(|_| SmpError::NoCpuList)?;
    let me = mpidr();
    let boot = cpus.mpidr[..cpus.count].iter().position(|&m| m == me & MPIDR_AFFINITY).ok_or(SmpError::NoCpuList)?;
    // Safety: single core at this point (the others are not started yet); the statics are private to this module.
    unsafe { *addr_of_mut!(CPUS) = cpus };
    BOOT_INDEX.store(boot as u64, Ordering::Relaxed);
    install_percpu(boot, addr_of!(__emerg_top) as usize as u64, 0, 0);
    // The boot core's interface was enabled by `irq::run_phase`; its bit in a target list is read the same way.
    GIC_TARGET[boot].store(u64::from(crate::drivers::gicv2::init_core()), Ordering::Release);
    publish(&REPORTS[boot]);
    let mut summary = Summary { expected: cpus.count, online: 1, failed: 0, second_start_refused: true };
    if cpus.count <= 1 {
        return Ok(summary);
    }
    let conduit = cpus.psci.ok_or(SmpError::NoPsci)?;
    // Safety: a constant written by the linker (the physical address of the entry code).
    let entry = unsafe { core::ptr::read_volatile(addr_of!(secondary_entry_pa)) };
    // The identity table used while the MMU is switched on: the boot processor's own, still in place.
    let (_, empty_ttbr0, _) = crate::arch::mmu::expected_registers();
    let identity = boot_identity_table();
    let frequency = timer::frequency();
    for index in 0..cpus.count {
        if index == boot {
            continue;
        }
        let (stack0, stack1, stack2) = (
            vmm::alloc_stack().ok_or(SmpError::NoStack)?,
            vmm::alloc_stack().ok_or(SmpError::NoStack)?,
            vmm::alloc_stack().ok_or(SmpError::NoStack)?,
        );
        // Safety: private statics; the target core is not running yet, so nothing else reads them.
        unsafe {
            (*addr_of_mut!(STACKS))[index] = Stacks { el0: (stack0.low, stack0.top), el1: (stack1.low, stack1.top), emergency: (stack2.low, stack2.top) };
            (*addr_of_mut!(RECORDS))[index] = BootRecord {
                ttbr0_boot: identity,
                ttbr1: live("ttbr1"),
                mair: live("mair"),
                tcr: live("tcr"),
                sctlr: live("sctlr"),
                ttbr0_final: if live("ttbr0") == empty_ttbr0 { empty_ttbr0 } else { live("ttbr0") },
                vbar: live("vbar"),
                sp_el1: stack1.top,
                sp_el0: stack0.top,
                index: index as u64,
                stage: 0,
                _pad: [0; 5],
            };
        }
        let record = addr_of!(RECORDS) as usize as u64 + (index * core::mem::size_of::<BootRecord>()) as u64;
        clean_to_memory(record, core::mem::size_of::<BootRecord>() as u64);
        let code = psci_cpu_on(conduit, cpus.mpidr[index], entry, record - KERNEL_BASE);
        // SAFETY of the read below: the entry code writes the stage with the MMU off (straight to memory)
        if code != 0 {
            summary.failed += 1;
            // Safety: private static.
            unsafe { (*addr_of_mut!(FAILURES))[index] = Failure { psci: code, stage: 0 } };
            continue;
        }
        let deadline = timer::counter() + TIMEOUT_SECONDS * frequency;
        while REPORTS[index].state.load(Ordering::Acquire) == 0 {
            if timer::counter() > deadline {
                summary.failed += 1;
                // The stage was written by the core with its caches off: drop our copy of the line, then read memory.
                // Safety: cache maintenance and a read of the private record.
                let stage = unsafe {
                    let at = (addr_of!(RECORDS) as usize + index * core::mem::size_of::<BootRecord>() + 80) as u64;
                    asm!("dc civac, {0}", "dsb sy", in(reg) at, options(nostack));
                    core::ptr::read_volatile(at as *const u64)
                };
                // Safety: private static.
                unsafe { (*addr_of_mut!(FAILURES))[index] = Failure { psci: 0, stage } };
                break;
            }
            core::hint::spin_loop();
        }
        if REPORTS[index].state.load(Ordering::Acquire) == 1 {
            summary.online += 1;
            // a core that runs cannot be started again
            summary.second_start_refused &= psci_cpu_on(conduit, cpus.mpidr[index], entry, record - KERNEL_BASE) == PSCI_ALREADY_ON;
        }
    }
    Ok(summary)
}

unsafe extern "C" {
    static boot_l1_low: u8;
}

fn boot_identity_table() -> u64 {
    addr_of!(boot_l1_low) as usize as u64 - KERNEL_BASE
}

/// What the self-test and the log need about core `index` (device tree order).
#[derive(Clone, Copy, Debug)]
pub struct CpuInfo {
    pub online: bool,
    pub mpidr: u64,
    pub sp_el0: u64,
    pub sp_el1: u64,
    pub stack_el0: (u64, u64),
    pub stack_el1: (u64, u64),
    pub stack_emergency: (u64, u64),
    pub expected_mpidr: u64,
    pub boot: bool,
    /// SCTLR, TCR, MAIR, TTBR0, TTBR1, VBAR, CPACR as that core reads them back.
    pub regs: [u64; 7],
    pub par_stack: u64,
    pub par_low: u64,
}

static SECOND_START_REFUSED: AtomicU64 = AtomicU64::new(1);

/// Called once by the boot core with the summary of `bring_up`.
pub fn record_summary(summary: &Summary) {
    SECOND_START_REFUSED.store(u64::from(summary.second_start_refused), Ordering::Relaxed);
}

pub fn second_start_refused() -> bool {
    SECOND_START_REFUSED.load(Ordering::Relaxed) == 1
}

pub fn cpu_count() -> usize {
    // Safety: written once before any other core runs, read-only afterwards.
    unsafe { (*addr_of!(CPUS)).count }
}

pub fn cpu(index: usize) -> Option<CpuInfo> {
    if index >= cpu_count() {
        return None;
    }
    let report = &REPORTS[index];
    // Safety: as above.
    let (stacks, expected) = unsafe { ((*addr_of!(STACKS))[index], (*addr_of!(CPUS)).mpidr[index]) };
    Some(CpuInfo {
        online: report.state.load(Ordering::Acquire) == 1,
        mpidr: report.mpidr.load(Ordering::Relaxed),
        sp_el0: report.sp_el0.load(Ordering::Relaxed),
        sp_el1: report.sp_el1.load(Ordering::Relaxed),
        stack_el0: stacks.el0,
        stack_el1: stacks.el1,
        stack_emergency: stacks.emergency,
        expected_mpidr: expected,
        boot: index as u64 == BOOT_INDEX.load(Ordering::Relaxed),
        regs: core::array::from_fn(|i| report.regs[i].load(Ordering::Relaxed)),
        par_stack: report.par_stack.load(Ordering::Relaxed),
        par_low: report.par_low.load(Ordering::Relaxed),
    })
}
