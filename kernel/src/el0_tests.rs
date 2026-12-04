//! In-kernel self-tests of lot 7.2a: real EL0 programs (assembly in `arch/aarch64/el0_programs.S`) run in user address spaces.
//! Every test reads the `Exit` the kernel reports, never the console.
use core::ptr::{copy_nonoverlapping, read_volatile};

use crate::arch::{self, pagetable::Perm};
use crate::aspace::{self, AddressSpace};
use crate::memory;
use crate::platform::phys_to_virt;
use crate::process::{self, Exit};
use crate::sched;
use crate::sched_core::Tid;

const EXIT42: usize = 0;
const GETPID_YIELD: usize = 1;
const ENOSYS: usize = 2;
const REGS_CLEAN: usize = 3;
const SPIN: usize = 4;
const COUNTER_YIELD: usize = 5;
const YIELDER: usize = 6;
const PATTERN_WRITE: usize = 7;
const PATTERN_READ: usize = 8;
const YIELD_ONCE: usize = 9;
const F_WRITE_KERNEL: usize = 10;
const F_READ_KERNEL: usize = 11;
const F_READ_UART: usize = 12;
const F_EXEC_DATA: usize = 13;
const F_EXEC_STACK: usize = 14;
const F_NULL: usize = 15;
const F_UNMAPPED: usize = 16;
const F_WRITE_OWN_RX: usize = 17;
const F_FP: usize = 18;
const F_UDF: usize = 19;
const F_BRK: usize = 20;
const F_MRS_CNTVCT: usize = 21;
const F_MRS_CTR: usize = 22;
const F_DC_ZVA: usize = 23;
const F_IC_IALLU: usize = 24;
const F_DAIFSET: usize = 25;
const F_WFI: usize = 26;
const F_TPIDRRO: usize = 27;
const F_SP_KERNEL_SVC: usize = 28;
const UNALIGNED_SP: usize = 29;
const PROGRAM_COUNT: usize = 30;

unsafe extern "C" {
    static el0_program_table: [[u64; 2]; PROGRAM_COUNT];
}

const CODE_VA: u64 = 0x40_0000;
const DATA_VA: u64 = 0x40_1000;
const STACK_LOW: u64 = 0x4f_f000;
const STACK_TOP: u64 = 0x50_0000;

fn program(index: usize) -> &'static [u8] {
    // Safety: the table is emitted by the assembler next to the programs; `index < PROGRAM_COUNT`.
    let [start, end] = unsafe { read_volatile(core::ptr::addr_of!(el0_program_table[index])) };
    // Safety: `start..end` is a range of the kernel image (read-only data).
    unsafe { core::slice::from_raw_parts(start as *const u8, (end - start) as usize) }
}

/// Build the address space of program `index` (code RX, data RW, stack RW) and start it.
fn spawn(index: usize) -> Option<Tid> {
    let bytes = program(index);
    let mut space = AddressSpace::create()?;
    let built = (|| {
        let code = space.map_zeroed(CODE_VA, Perm::UserRx).ok()?;
        // Safety: a frame this address space owns, reached through the direct map; the program fits one page.
        unsafe { copy_nonoverlapping(bytes.as_ptr(), phys_to_virt(code) as *mut u8, bytes.len()) };
        aspace::sync_icache(code);
        space.map_zeroed(DATA_VA, Perm::UserRw).ok()?;
        space.map_zeroed(STACK_LOW, Perm::UserRw).ok()?;
        Some(())
    })();
    if built.is_none() {
        space.destroy();
        return None;
    }
    match process::create(space, CODE_VA, STACK_TOP) {
        Ok(tid) => Some(tid),
        Err(space) => {
            space.destroy();
            None
        }
    }
}

fn run(index: usize) -> Option<Exit> {
    process::wait(spawn(index)?)
}

fn free_frames() -> Option<u64> {
    memory::with_allocator(|g| g.free_frames())
}

pub fn el0_syscall_exit() -> bool {
    let ok = run(EXIT42) == Some(Exit::Code(42));
    // The entry saved a state in which D/A/F are still masked (the initial SPSR was not just zero).
    ok && process::last_entry_spsr() & 0x3c0 == 0x340
}

pub fn el0_getpid_yield() -> bool {
    // Two yielding processes and one counting process share the CPU: each reports its own tid, the counter its count.
    let (Some(a), Some(b), Some(c)) = (spawn(GETPID_YIELD), spawn(GETPID_YIELD), spawn(COUNTER_YIELD)) else { return false };
    let (ra, rb, rc) = (process::wait(a), process::wait(b), process::wait(c)); // join all: no short circuit
    ra == Some(Exit::Code(i64::from(a))) && rb == Some(Exit::Code(i64::from(b))) && rc == Some(Exit::Code(600_000)) && a != b
}

pub fn el0_enosys() -> bool {
    // x8 = 0x1_0000_0002 (a 32-bit truncation would be getpid), x8 = u64::MAX, and svc #5: -38 each.
    run(ENOSYS) == Some(Exit::Code(-114))
}

pub fn el0_regs_clean() -> bool {
    run(REGS_CLEAN) == Some(Exit::Code(7))
}

pub fn el0_faults() -> bool {
    const KILLED: [(usize, u64); 18] = [
        (F_WRITE_KERNEL, 0x24), (F_READ_KERNEL, 0x24), (F_READ_UART, 0x24), (F_EXEC_DATA, 0x20), (F_EXEC_STACK, 0x20),
        (F_NULL, 0x24), (F_UNMAPPED, 0x24), (F_WRITE_OWN_RX, 0x24), (F_FP, 0x07), (F_UDF, 0x00), (F_BRK, 0x3c),
        (F_MRS_CNTVCT, 0x18), (F_MRS_CTR, 0x18), (F_DC_ZVA, 0x18), (F_IC_IALLU, 0x00), (F_DAIFSET, 0x18), (F_WFI, 0x01),
        (F_TPIDRRO, 0x00),
        // UNALIGNED_SP (SA0 -> EC 0x26) is NOT here: QEMU TCG does not enforce the EL0 SP alignment check (the program
        // survived: exit 99). The SA0 bit itself is asserted by `el0_sctlr`; the behaviour is for the HVF profile.
    ];
    let mut ok = true;
    for (index, ec) in KILLED {
        let got = run(index);
        if got != Some(Exit::Killed { ec }) {
            crate::uart::number("el0_fault_program", index as u64);
            crate::uart::number("el0_fault_expected_ec", ec);
            crate::uart::number("el0_fault_exit_code", match got { Some(Exit::Code(c)) => c as u64, Some(Exit::Killed { ec }) => 0x1000 + ec, None => u64::MAX });
            ok = false;
        }
        // The kernel is intact: an innocent process still runs right after every kill.
        ok &= run(EXIT42) == Some(Exit::Code(42));
    }
    // SP_EL0 pointing into the kernel is harmless: the kernel never uses it for a system call.
    ok && run(F_SP_KERNEL_SVC) == Some(Exit::Code(9))
}

/// The SCTLR bits EL0 must not control, written out here on purpose (not shared with the kernel's constant): UCI 26, E0E 24,
/// nTWE 18, nTWI 16, UCT 15, DZE 14, UMA 9.
const EL0_FORBIDDEN: u64 = (1 << 26) | (1 << 24) | (1 << 18) | (1 << 16) | (1 << 15) | (1 << 14) | (1 << 9);

pub fn el0_sctlr() -> bool {
    let _ = run(EXIT42); // the first process closes the EL0 side doors
    let [sctlr, cntkctl, pmuserenr, mdscr, cpacr] = process::el0_state();
    let programmed = sctlr & EL0_FORBIDDEN == 0 && sctlr & (1 << 4) != 0 && cntkctl == 0 && pmuserenr == 0
        && mdscr & (1 << 12) != 0 && cpacr == 0;
    // Reset values are UNKNOWN on real hardware: dirty every forbidden bit, then the kernel must clear them again.
    process::dirty_el0_state(EL0_FORBIDDEN);
    process::reset_el0_state();
    let [after, ..] = process::el0_state();
    programmed && after & EL0_FORBIDDEN == 0 && after & (1 << 4) != 0
}

pub fn el0_pseudo_pan() -> bool {
    // The probe asks the hardware, at every EL0 entry, whether the kernel could read the process's own code page.
    process::probe_arm(CODE_VA);
    let exit = run(YIELD_ONCE);
    let (sync, _, violations, witness, witness_bad) = process::probe_take();
    // Positive control: the same probe succeeds right after the process is installed (it is not a probe that always fails).
    exit == Some(Exit::Code(0)) && sync >= 2 && violations == 0 && witness >= 2 && witness_bad == 0
}

pub fn el0_data_isolation() -> bool {
    // A process fills its data page and stack with a pattern and dies; the next one finds zeros in recycled frames.
    run(PATTERN_WRITE) == Some(Exit::Code(0)) && run(PATTERN_READ) == Some(Exit::Code(0))
}

pub fn el0_no_leak() -> bool {
    let _ = run(EXIT42);
    let (frames, threads, generation) = (free_frames(), sched::live_threads(), aspace::asid_generation());
    // 300 processes (more than the 255 ASIDs of a generation): normal exits and kills alike.
    for round in 0..300 {
        let expected = if round % 10 == 9 { Some(Exit::Killed { ec: 0x24 }) } else { Some(Exit::Code(42)) };
        if run(if round % 10 == 9 { F_NULL } else { EXIT42 }) != expected {
            return false;
        }
    }
    // The 300 activations exhausted a generation of ASIDs at least once, and recycled ASIDs leak nothing across it.
    free_frames() == frames && sched::live_threads() == threads && aspace::asid_generation() > generation
        && run(PATTERN_READ) == Some(Exit::Code(0))
}

/// A busy user loop is preempted by the tick; the kernel then runs with TTBR0 on the empty page, and no `x0` is lost.
pub fn el0_preempt() -> bool {
    sched::start_ticks();
    process::probe_arm(CODE_VA);
    let programs = [SPIN, SPIN, COUNTER_YIELD, YIELDER, YIELDER];
    let tids = programs.map(spawn);
    let all_started = tids.iter().all(Option::is_some);
    // This kernel thread sleeps: the tick interrupts EL0 code (vector 9), swaps to us, and TTBR0 must be the empty page.
    let slept = all_started && sched::sleep_ticks(3);
    let kernel_regime = ttbr0_is_empty();
    // Join every process that exists (no early return: nothing may leak into the next test), then restore the globals.
    let results = tids.map(|tid| tid.and_then(process::wait));
    sched::stop_ticks();
    let (_, irq_entries, violations, witness, witness_bad) = process::probe_take();
    slept && kernel_regime && violations == 0 && irq_entries > 0 && witness > 0 && witness_bad == 0
        && results == [Some(Exit::Code(0)), Some(Exit::Code(0)), Some(Exit::Code(600_000)), Some(Exit::Code(0)), Some(Exit::Code(0))]
}

fn ttbr0_is_empty() -> bool {
    let value: u64;
    // Safety: system register read.
    unsafe { core::arch::asm!("mrs {0}, TTBR0_EL1", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value == arch::mmu::expected_registers().1
}
