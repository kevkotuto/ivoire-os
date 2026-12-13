//! Processes (lot 7.2a): one EL0 thread per process, its own address space, entered and left through vectors 8..11.
//!
//! **Pseudo-PAN**: the first thing every EL0 entry does is park TTBR0 on the empty page; the process's own TTBR0 is
//! installed only on the way back, for the thread whose frame is *actually* about to be restored (after any frame swap).
//! A stray kernel dereference of a user pointer therefore faults instead of silently working.
//!
//! **Exit**: the address space is destroyed in the exit/kill handler itself, so the table of live processes never holds a
//! dead one (no tid-reuse race with `wait`). What survives is the thread's exit code, which encodes the outcome:
//! a user `exit(code)` is truncated to 32 bits; a kill is `KILL_TAG | EC`, a value no `exit` can produce.
//!
//! Syscall ABI v0 (provisional; the stable ABI is lot 7.3): `svc #0`, number in `x8` (all 64 bits), argument `x0`,
//! result in `x0`: 0 exit(code), 1 yield, 2 getpid; anything else is -ENOSYS.
use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Relaxed, SeqCst}};

use crate::arch::{self, pagetable::Perm, Frame};
use crate::aspace::AddressSpace;
use crate::caps::{rights, CapError, CapTable, Handle, Object};
use crate::locale::{self, Language};
use crate::pipes::{self, PipeId, PipeTable};
use crate::procs::{Kill, ProcId, ProcTable};
use crate::sysabi::{self, err};
use crate::sched::{self, WaitList, MAX_THREADS, SVC_EXIT, SVC_YIELD};
use crate::sched_core::Tid;
use crate::uart;

/// EL0t, D/A/F masked, IRQs unmasked.
pub const INITIAL_SPSR: u64 = 0x340;
pub const ENOSYS: i64 = -38;
pub use crate::sysabi::{SYS_EXIT, SYS_GETPID, SYS_YIELD};
/// Test-only (refused with -ENOSYS unless a self-test armed it): rewrite the first instruction of the caller's own code
/// page at `x0` into `mov x0, #x1`, with the instruction-cache synchronisation a loader would do.
pub const SYS_TEST_PATCH_CODE: u64 = 0x100;
/// Exit codes at or above this value mean "killed by the kernel"; the low bits hold the exception class.
pub const KILL_TAG: i64 = 1 << 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Code(i64),
    Killed { ec: u64 },
}

pub fn decode(code: i64) -> Exit {
    if code >= KILL_TAG { Exit::Killed { ec: (code - KILL_TAG) as u64 } } else { Exit::Code(code) }
}

pub(crate) struct Process {
    pub(crate) space: AddressSpace,
    /// `TPIDR_EL0` is per thread state EL0 may write freely: saved on entry, restored on return, zero at creation.
    tpidr: u64,
    /// Unforgeable handles to kernel objects: the only authority the process has (no ambient console access).
    pub(crate) caps: CapTable,
    /// `None` follows the current system default, including later changes to that default.
    language_override: Option<Language>,
    heap: sysabi::Heap,
    libraries: alloc::vec::Vec<LoadedLibrary>,
    /// Identity in the process table (stable, unlike the thread id).
    id: ProcId,
    /// Children this process may still create; a child gets half of what remains (bounds recursion). A child that ends gives its
    /// place back to its parent: the budget bounds the number of *live* children, not the number ever created.
    budget: u8,
    /// Who created this process with `spawn` (and was charged for it); `None` for processes the kernel started.
    parent: Option<ProcId>,
}

/// Identities of all processes, and one list of parked waiters per table slot.
static mut PTABLE: ProcTable<MAX_THREADS> = ProcTable::new();
static WAITERS: [WaitList; MAX_THREADS] = [const { WaitList::new() }; MAX_THREADS];
/// Pipes, and the lists of processes parked on them (blocked readers, blocked writers).
const MAX_PIPES: usize = 16;
static mut PIPES: PipeTable<MAX_PIPES> = PipeTable::new();
/// Every list a process can be parked on while it waits for I/O: pipe readers `0..16`, pipe writers `16..32`, sockets `32..64`.
pub(crate) const IO_LISTS: usize = 64;
pub(crate) const LIST_PIPE_WRITERS: u8 = 16;
pub(crate) const LIST_SOCKETS: u8 = 32;
static IO_WAIT: [WaitList; IO_LISTS] = [const { WaitList::new() }; IO_LISTS];

/// Wake everything parked on I/O list `list` (they re-run their call and re-check: spurious wake-ups are harmless).
pub(crate) fn wake_io(list: u8) {
    IO_WAIT[usize::from(list)].wake_all();
}

pub(crate) fn with_pipes<R>(body: impl FnOnce(&mut PipeTable<MAX_PIPES>) -> R) -> R {
    let saved = arch::irq_save();
    // Safety: single CPU, IRQs masked; the reference does not escape `body`.
    let result = body(unsafe { &mut *core::ptr::addr_of_mut!(PIPES) });
    arch::irq_restore(saved);
    result
}

pub fn pipes_used() -> usize {
    with_pipes(|table| table.used())
}

pub(crate) fn wake_pipe(slot: u8, wake: pipes::Wake) {
    if wake.readers {
        wake_io(slot);
    }
    if wake.writers {
        wake_io(LIST_PIPE_WRITERS + slot);
    }
}

/// A capability to `object` with rights `held` now exists: the object counts one more reference.
pub(crate) fn retain(object: Object, held: u32) {
    match object {
        Object::Process { slot, serial } => {
            with_ptable(|table| table.add_ref(ProcId { slot, serial }));
        }
        Object::Pipe { slot, serial } => {
            with_pipes(|table| table.retain(PipeId { slot, serial }, held & rights::READ != 0, held & rights::WRITE != 0));
        }
        Object::Node { slot, serial } => crate::vfs::retain(crate::tmpfs::NodeId { slot, serial }),
        Object::Socket { slot, serial } => crate::sockets::retain(crate::sockets::SockId { slot, serial }),
        Object::File { slot, serial } => crate::vfs::retain_file(crate::openfiles::FileId { slot, serial }),
        Object::Console | Object::Spawner | Object::Net | Object::Volume | Object::VolumeWriter | Object::SshAdminConfig => {}
    }
}

/// A capability to `object` with rights `held` is gone. The last reference frees a finished process's entry or a pipe; blocked
/// readers/writers are woken when the opposite end disappears (end of file / broken pipe).
pub(crate) fn release(object: Object, held: u32) {
    match object {
        Object::Process { slot, serial } => {
            with_ptable(|table| table.drop_ref(ProcId { slot, serial }));
        }
        Object::Pipe { slot, serial } => {
            let wake = with_pipes(|table| table.release(PipeId { slot, serial }, held & rights::READ != 0, held & rights::WRITE != 0));
            wake_pipe(slot, wake);
        }
        Object::Node { slot, serial } => crate::vfs::release(crate::tmpfs::NodeId { slot, serial }),
        Object::Socket { slot, serial } => crate::sockets::release(crate::sockets::SockId { slot, serial }),
        Object::File { slot, serial } => crate::vfs::release_file(crate::openfiles::FileId { slot, serial }),
        Object::Console | Object::Spawner | Object::Net | Object::Volume | Object::SshAdminConfig => {}
        Object::VolumeWriter => crate::vfs::volume_writer::release(),
    }
}

/// Self-test evidence: how many times a `wait` really parked its thread (and was restarted when woken).
static PARKS: AtomicU64 = AtomicU64::new(0);

fn with_ptable<R>(body: impl FnOnce(&mut ProcTable<MAX_THREADS>) -> R) -> R {
    let saved = arch::irq_save();
    // Safety: single CPU, IRQs masked; the reference does not escape `body`.
    let result = body(unsafe { &mut *core::ptr::addr_of_mut!(PTABLE) });
    arch::irq_restore(saved);
    result
}

/// Process table entries in use (a leak check for the self-tests) and parked waits since boot.
pub fn proc_table_used() -> usize {
    with_ptable(|table| table.used())
}

pub fn park_count() -> u64 {
    PARKS.load(Relaxed)
}

static mut PROCS: [Option<Process>; MAX_THREADS] = [const { None }; MAX_THREADS];

fn with_procs<R>(body: impl FnOnce(&mut [Option<Process>; MAX_THREADS]) -> R) -> R {
    let saved = arch::irq_save();
    // Safety: single CPU, IRQs masked; the reference does not escape `body`.
    let result = body(unsafe { &mut *core::ptr::addr_of_mut!(PROCS) });
    arch::irq_restore(saved);
    result
}

// SCTLR_EL1 bits EL0 must not control: UCI(26) E0E(24) nTWE(18) nTWI(16) UCT(15) DZE(14) UMA(9); SA0(4) must be set.
const SCTLR_CLEAR: u64 = (1 << 26) | (1 << 24) | (1 << 18) | (1 << 16) | (1 << 15) | (1 << 14) | (1 << 9);
const SCTLR_SET: u64 = 1 << 4;
const MDSCR_TDCC: u64 = 1 << 12;

/// Close every EL0 side door once: no counters, no cache maintenance, no DAIF, no WFI/WFE, no debug channel, SP alignment checked.
fn init_el0_state() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, SeqCst) {
        return;
    }
    reset_el0_state();
}

/// Program the EL0-facing registers (also callable again by the self-test after it dirtied them).
pub fn reset_el0_state() {
    // Safety: EL1 system register writes at start of the first process.
    unsafe {
        asm!("mrs {t}, SCTLR_EL1", "bic {t}, {t}, {clear}", "orr {t}, {t}, {set}", "msr SCTLR_EL1, {t}", "isb",
             "msr CNTKCTL_EL1, xzr", "msr PMUSERENR_EL0, xzr",
             "mrs {t}, MDSCR_EL1", "orr {t}, {t}, {tdcc}", "msr MDSCR_EL1, {t}", "isb",
             t = out(reg) _, clear = in(reg) SCTLR_CLEAR, set = in(reg) SCTLR_SET, tdcc = in(reg) MDSCR_TDCC, options(nostack));
    }
}

/// `[SCTLR_EL1, CNTKCTL_EL1, PMUSERENR_EL0, MDSCR_EL1, CPACR_EL1]` as programmed (for the self-test).
pub fn el0_state() -> [u64; 5] {
    let (a, b, c, d, e): (u64, u64, u64, u64, u64);
    // Safety: EL1 system register reads.
    unsafe {
        asm!("mrs {a}, SCTLR_EL1", "mrs {b}, CNTKCTL_EL1", "mrs {c}, PMUSERENR_EL0", "mrs {d}, MDSCR_EL1", "mrs {e}, CPACR_EL1",
             a = out(reg) a, b = out(reg) b, c = out(reg) c, d = out(reg) d, e = out(reg) e, options(nomem, nostack));
    }
    [a, b, c, d, e]
}

/// Self-test helper: set `bits` in SCTLR_EL1 (simulates UNKNOWN reset values).
pub fn dirty_el0_state(bits: u64) {
    // Safety: EL1 system register write; the bits are the ones EL0 must not control (no effect on kernel execution).
    unsafe { asm!("mrs {t}, SCTLR_EL1", "orr {t}, {t}, {b}", "msr SCTLR_EL1, {t}", "isb", t = out(reg) _, b = in(reg) bits, options(nostack)) };
}

/// Create a process: `space` already holds its code and stack. The thread is runnable at once. On failure the space is returned.
pub fn create(space: AddressSpace, entry: u64, sp: u64) -> Result<Tid, AddressSpace> {
    create_with(space, entry, sp, sysabi::Heap { start: 0, cur: 0, mapped: 0, limit: 0 }, &[], 0).map(|(tid, _)| tid)
}

/// Like `create`, with a heap region for `brk` and the capabilities the process starts with. They occupy slots `0..n` in
/// the order given, so their handles are `(1 << 16) | index` (documented in the ABI): the process is handed nothing else.
pub fn create_with(
    space: AddressSpace, entry: u64, sp: u64, heap: sysabi::Heap, initial: &[(Object, u32)], budget: u8,
) -> Result<(Tid, ProcId), AddressSpace> {
    create_with_language(space, entry, sp, heap, initial, budget, None)
}

fn create_with_language(
    space: AddressSpace, entry: u64, sp: u64, heap: sysabi::Heap, initial: &[(Object, u32)], budget: u8,
    language_override: Option<Language>,
) -> Result<(Tid, ProcId), AddressSpace> {
    let mut caps = CapTable::new();
    for &(object, held) in initial {
        if caps.insert(object, held).is_err() {
            return Err(space);
        }
    }
    init_el0_state();
    let frame = Frame { x: [0; 31], sp_el0: sp, elr: entry, spsr: INITIAL_SPSR };
    let saved = arch::irq_save();
    if with_ptable(|table| table.used() == MAX_THREADS) {
        arch::irq_restore(saved);
        return Err(space);
    }
    // The thread must not run before its table entry exists: IRQs stay masked until both are done.
    let result = match sched::spawn_user(frame) {
        Ok(tid) => match with_ptable(|table| table.create(tid)) {
            Some(id) => {
                // Every capability handed over at creation is one more reference to its target.
                caps.for_each(|object, held| retain(object, held));
                with_procs(|table| {
                    debug_assert!(table[tid as usize].is_none(), "a live process under a fresh tid");
                    table[tid as usize] = Some(Process { space, tpidr: 0, caps, language_override, heap, libraries: alloc::vec::Vec::new(), id, budget, parent: None });
                });
                Ok((tid, id))
            }
            None => crate::fatal_panic("proc_table_full_after_check"), // `create_with` checked the room first
        },
        Err(_) => Err(space),
    };
    arch::irq_restore(saved);
    result
}

/// Wait for the process to end (it is already destroyed by then) and report how.
pub fn wait(tid: Tid) -> Option<Exit> {
    sched::join(tid).ok().map(decode)
}

// ----------------------------------------------------------------------------------------------------------------
// Pseudo-PAN instrumentation: when armed with a user VA, every EL0 entry records whether the kernel could translate it.

/// Kill messages go to the console, except while the self-tests run (their transcript is exact and they read `Exit`).
static QUIET: AtomicBool = AtomicBool::new(false);

pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, SeqCst);
}

static PROBE_VA: AtomicU64 = AtomicU64::new(0);
/// Faulted probes per entry kind (0 = synchronous, 1 = IRQ) and probes that *succeeded* (a pseudo-PAN violation).
static PROBE_FAULTED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static PROBE_VIOLATIONS: AtomicU64 = AtomicU64::new(0);
/// Positive control: right after a process is installed the *same* probe must succeed (otherwise a probe that always
/// fails would make `violations == 0` meaningless).
static PROBE_WITNESS: AtomicU64 = AtomicU64::new(0);
static PROBE_WITNESS_BAD: AtomicU64 = AtomicU64::new(0);
/// `SPSR` of the most recent EL0 entry (the test asserts D/A/F are still masked).
static LAST_ENTRY_SPSR: AtomicU64 = AtomicU64::new(0);

pub fn probe_arm(va: u64) {
    PROBE_FAULTED[0].store(0, Relaxed);
    PROBE_FAULTED[1].store(0, Relaxed);
    PROBE_VIOLATIONS.store(0, Relaxed);
    PROBE_WITNESS.store(0, Relaxed);
    PROBE_WITNESS_BAD.store(0, Relaxed);
    PROBE_VA.store(va, SeqCst);
}

/// `(faulted at a synchronous entry, faulted at an IRQ entry, violations, witness successes, witness failures)`; disarms the probe.
pub fn probe_take() -> (u64, u64, u64, u64, u64) {
    PROBE_VA.store(0, SeqCst);
    (PROBE_FAULTED[0].load(Relaxed), PROBE_FAULTED[1].load(Relaxed), PROBE_VIOLATIONS.load(Relaxed),
     PROBE_WITNESS.load(Relaxed), PROBE_WITNESS_BAD.load(Relaxed))
}

pub fn last_entry_spsr() -> u64 {
    LAST_ENTRY_SPSR.load(Relaxed)
}

fn ttbr0_is_empty() -> bool {
    let value: u64;
    // Safety: system register read.
    unsafe { asm!("mrs {0}, TTBR0_EL1", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value == arch::mmu::expected_registers().1
}

fn read_tpidr() -> u64 {
    let value: u64;
    // Safety: system register read.
    unsafe { asm!("mrs {0}, TPIDR_EL0", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// First thing on every entry from EL0: kernel regime (TTBR0 empty) and bookkeeping.
fn enter_kernel(frame: &Frame, kind: usize) {
    AddressSpace::deactivate();
    LAST_ENTRY_SPSR.store(frame.spsr, Relaxed);
    let tpidr = read_tpidr();
    let tid = sched::current();
    with_procs(|table| {
        if let Some(process) = table[tid as usize].as_mut() {
            process.tpidr = tpidr;
        }
    });
    let va = PROBE_VA.load(SeqCst);
    if va != 0 {
        // A translation fault (FST 0x04..=0x07) is the only acceptable answer with TTBR0 on the empty page.
        match arch::mmu::at_read(va) {
            Err(status) if (0x04..=0x07).contains(&status) => PROBE_FAULTED[kind].fetch_add(1, Relaxed),
            _ => PROBE_VIOLATIONS.fetch_add(1, Relaxed),
        };
    }
}

/// Last thing before `eret`, on **every** exit path (also kernel-origin ones: a kernel thread's `svc` or IRQ can swap in a
/// thread whose first context is EL0): if the frame about to be restored is EL0, install *its* process (after any swap).
pub fn before_eret(frame: &mut Frame) {
    loop {
        if frame.spsr & 0x1f != 0 {
            // Back to a kernel thread: TTBR0 must be on the empty page (checked while the probe is armed, i.e. in the tests).
            if PROBE_VA.load(SeqCst) != 0 && !ttbr0_is_empty() {
                PROBE_VIOLATIONS.fetch_add(1, Relaxed);
            }
            return;
        }
        let tid = sched::current();
        // A kill requested through a capability is carried out here, the last moment before this thread would run in EL0
        // again: a ready, preempted or just-woken process dies before executing another instruction.
        let doomed = with_procs(|table| table[tid as usize].as_ref().map(|p| p.id))
            .is_some_and(|id| with_ptable(|table| table.kill_pending(id)));
        if doomed {
            kill(frame, KILL_BY_CAPABILITY, 0, 0); // the frame now belongs to whoever runs next: look at it again
            continue;
        }
        let installed = with_procs(|table| match table[tid as usize].as_mut() {
            Some(process) => {
                process.space.activate();
                let va = PROBE_VA.load(SeqCst);
                if va != 0 {
                    // The process just installed maps the probed address: the kernel must see it now (and only now).
                    if arch::mmu::at_read(va).is_ok() { PROBE_WITNESS.fetch_add(1, Relaxed); } else { PROBE_WITNESS_BAD.fetch_add(1, Relaxed); }
                }
                // Safety: per-thread EL0 registers; TPIDRRO_EL0 is kernel-controlled and zero (no TLS support yet).
                unsafe { asm!("msr TPIDR_EL0, {t}", "msr TPIDRRO_EL0, xzr", t = in(reg) process.tpidr, options(nomem, nostack)) };
                true
            }
            None => false,
        });
        if !installed {
            crate::fatal_panic("el0_without_process");
        }
        return;
    }
}

/// The exception class reported for a process ended by `kill` on a capability (not a hardware class).
pub const KILL_BY_CAPABILITY: u64 = 0x200;

/// End the current process: release its capabilities, publish its status, wake whoever waits for it, destroy its space now,
/// then exit its thread with `code` (frame swapped by the scheduler).
fn terminate(frame: &mut Frame, code: i64) {
    let tid = sched::current();
    if let Some(mut process) = with_procs(|table| table[tid as usize].take()) {
        let id = process.id;
        // A process holds one reference per capability: drop them all (an orphan's entry is freed below).
        process.caps.drain(|object, held| release(object, held));
        with_ptable(|table| {
            table.unpark(id); // killed while parked: leave the waiting list first
            table.set_parked_io(id, None);
        });
        let waiter = with_ptable(|table| table.exit(id, code).and_then(|slot| table.id_at(slot)));
        if let Some(waiter) = waiter {
            with_ptable(|table| table.unpark(waiter));
        }
        WAITERS[id.slot as usize].wake_all();
        // The child's place in its parent's budget is free again (the parent may be gone, or another process by now: check the id).
        if let Some(parent) = process.parent {
            if let Some(parent_tid) = with_ptable(|table| table.tid(parent)) {
                with_procs(|table| {
                    if let Some(entry) = table[usize::from(parent_tid)].as_mut().filter(|p| p.id == parent) {
                        entry.budget = entry.budget.saturating_add(1);
                    }
                });
            }
        }
        process.space.destroy();
    }
    frame.x[0] = code as u64;
    sched::on_svc(frame, SVC_EXIT);
}

fn kill(frame: &mut Frame, ec: u64, esr: u64, far: u64) {
    // FAR_EL1 is only architecturally valid for aborts, PC alignment and watchpoints: anything else (incl. SP alignment,
    // EC 0x26) could leak a stale kernel address.
    let far = if matches!(ec, 0x20 | 0x21 | 0x22 | 0x24 | 0x25 | 0x34 | 0x35) { far } else { 0 };
    if !QUIET.load(Relaxed) {
        uart::number("proc_killed_tid", sched::current() as u64);
        uart::number("proc_killed_ec", ec);
        uart::number("proc_killed_esr", esr);
        uart::number("proc_killed_far", far);
    }
    terminate(frame, KILL_TAG | ec as i64);
}

static TEST_PATCH_ARMED: AtomicBool = AtomicBool::new(false);
static TEST_PATCHES: AtomicU64 = AtomicU64::new(0);

/// Arm or disarm the test-only code-patching system call; returns the number of patches done since the last arming.
pub fn test_patch_arm(on: bool) -> u64 {
    TEST_PATCH_ARMED.store(on, SeqCst);
    if on { TEST_PATCHES.store(0, SeqCst); }
    TEST_PATCHES.load(SeqCst)
}

fn test_patch_code(frame: &mut Frame) {
    let (va, value) = (frame.x[0], frame.x[1]);
    let instruction = (0xd280_0000u32 | ((value as u32 & 0xffff) << 5)).to_le_bytes(); // mov x0, #value
    let done = with_procs(|table| match table[sched::current() as usize].as_ref() {
        Some(process) => crate::uaccess::patch_code(&process.space, va, &instruction).is_ok(),
        None => false,
    });
    if done {
        TEST_PATCHES.fetch_add(1, Relaxed);
    }
    frame.x[0] = if done { 0 } else { -22i64 as u64 };
}

// ----------------------------------------------------------------------------------------------------------------
// Console sink: while the self-tests run, user output is captured here (their transcript is exact); otherwise it goes
// to the UART. Always filtered first (`sysabi::filter`).

const SINK_SIZE: usize = 1024;
static mut SINK: [u8; SINK_SIZE] = [0; SINK_SIZE];
static SINK_LEN: AtomicU64 = AtomicU64::new(0);

static mut LINES: sysabi::LinePrefix = sysabi::LinePrefix::new();

/// Print filtered user bytes, every line prefixed with `[pid] ` (see `sysabi::LinePrefix`): to the UART, or to the sink
/// while the self-tests run.
fn console_emit(pid: u32, bytes: &[u8]) {
    let saved = arch::irq_save();
    let quiet = QUIET.load(Relaxed);
    for &byte in bytes {
        // Safety: single CPU, IRQs masked; the reference does not escape the call.
        unsafe { (*core::ptr::addr_of_mut!(LINES)).feed(pid, byte, |out| if quiet { sink_push(out) } else { uart::byte(out) }) };
    }
    arch::irq_restore(saved);
}

fn sink_push(byte: u8) {
    let len = SINK_LEN.load(SeqCst) as usize;
    if len < SINK_SIZE {
        // Safety: single CPU, IRQs masked by the caller; `len < SINK_SIZE`.
        unsafe { (core::ptr::addr_of_mut!(SINK) as *mut u8).add(len).write(byte) };
        SINK_LEN.store(len as u64 + 1, SeqCst);
    }
}

/// Self-test helper: forget captured output and the open-line state, so the next test starts at a clean line.
pub fn console_reset() {
    let saved = arch::irq_save();
    SINK_LEN.store(0, SeqCst);
    // Safety: single CPU, IRQs masked.
    unsafe { *core::ptr::addr_of_mut!(LINES) = sysabi::LinePrefix::new() };
    arch::irq_restore(saved);
}

/// Self-test helper: the captured console output so far (cleared by the call), truncated to `out`.
pub fn console_take(out: &mut [u8]) -> usize {
    let saved = arch::irq_save();
    let len = (SINK_LEN.swap(0, SeqCst) as usize).min(out.len());
    // Safety: single CPU, IRQs masked; `len <= SINK_SIZE`.
    unsafe { core::ptr::copy_nonoverlapping(core::ptr::addr_of!(SINK) as *const u8, out.as_mut_ptr(), len) };
    arch::irq_restore(saved);
    len
}

/// Run `body` on the calling process. `None` only if the thread has no process (cannot happen from an EL0 system call).
pub(crate) fn with_current<R>(body: impl FnOnce(&mut Process) -> R) -> Option<R> {
    with_procs(|table| table[sched::current() as usize].as_mut().map(body))
}

pub(crate) fn cap_error(error: CapError) -> u64 {
    err(match error {
        CapError::Invalid => sysabi::EBADF,
        CapError::Denied | CapError::WouldGrant => sysabi::EPERM,
        CapError::Full => sysabi::EMFILE,
    })
}

/// Where a blocked I/O call parks (and restarts when woken): an I/O list number (`IO_WAIT`).
#[derive(Clone, Copy)]
struct IoPark(u8);

/// Park the calling process on I/O list `list` and rewind `ELR` so that the call runs again when it is woken; `x0..x5` are
/// intact. Used by pipes and sockets alike.
pub(crate) fn park_on_io(frame: &mut Frame, list: u8) {
    let me = with_current(|process| process.id);
    if let Some(me) = me {
        with_ptable(|table| table.set_parked_io(me, Some(list)));
    }
    frame.elr -= 4;
    PARKS.fetch_add(1, Relaxed);
    if !IO_WAIT[usize::from(list)].park_user(frame) {
        frame.elr += 4;
        frame.x[0] = err(sysabi::EAGAIN);
    }
}

fn park_on_pipe(frame: &mut Frame, park: IoPark) {
    park_on_io(frame, park.0);
}

/// The process is running again (call restarted or finished): it is no longer on any I/O list.
pub(crate) fn unpark_io() {
    if let Some(me) = with_current(|process| process.id) {
        with_ptable(|table| table.set_parked_io(me, None));
    }
}

/// `write(handle, ptr, len)` on a Console or a pipe (right `WRITE`): copies at most `WRITE_MAX` bytes from the process, so a
/// long request is a short write. Console: filtered and printed, nothing printed unless the whole copy succeeded. Pipe: stores
/// what fits (`-EPIPE` without readers); when the pipe is full the caller parks and the call restarts.
fn sys_write(frame: &mut Frame) {
    enum Outcome {
        Console(usize),
        Pipe(PipeId, usize),
        Socket(crate::sockets::SockId, usize),
        File(crate::openfiles::FileId, usize),
        Fail(u64),
    }
    let (raw_handle, ptr, len) = (frame.x[0], frame.x[1], frame.x[2]);
    let Some(handle) = sysabi::handle(raw_handle) else {
        frame.x[0] = err(sysabi::EBADF);
        return;
    };
    let wanted = sysabi::write_len(len);
    let mut buffer = [0u8; sysabi::WRITE_MAX];
    let outcome = with_current(|process| {
        let object = match process.caps.require(Handle(handle), rights::WRITE) {
            Ok(object) => object,
            Err(error) => return Outcome::Fail(cap_error(error)),
        };
        if wanted > 0 && crate::uaccess::copy_from_user(&process.space, ptr, &mut buffer[..wanted]).is_err() {
            return Outcome::Fail(err(sysabi::EFAULT));
        }
        match object {
            Object::Console => Outcome::Console(wanted),
            Object::Pipe { slot, serial } => Outcome::Pipe(PipeId { slot, serial }, wanted),
            Object::Socket { slot, serial } => Outcome::Socket(crate::sockets::SockId { slot, serial }, wanted),
            Object::File { slot, serial } => Outcome::File(crate::openfiles::FileId { slot, serial }, wanted),
            _ => Outcome::Fail(err(sysabi::EBADF)), // a handle to something one cannot write to
        }
    });
    unpark_io();
    match outcome {
        Some(Outcome::Console(count)) => {
            for byte in &mut buffer[..count] {
                *byte = sysabi::filter(*byte);
            }
            console_emit(u32::from(sched::current()), &buffer[..count]);
            frame.x[0] = count as u64;
        }
        Some(Outcome::Pipe(id, count)) => match with_pipes(|table| table.write(id, &buffer[..count])) {
            Some((pipes::Write::Wrote(done), wake)) => {
                wake_pipe(id.slot, wake);
                frame.x[0] = done as u64;
            }
            Some((pipes::Write::Full, _)) => park_on_pipe(frame, IoPark(LIST_PIPE_WRITERS + id.slot)),
            Some((pipes::Write::Broken, _)) => frame.x[0] = err(sysabi::EPIPE),
            None => frame.x[0] = err(sysabi::EBADF),
        },
        Some(Outcome::Socket(id, count)) => match crate::sockets::write(id, &buffer[..count]) {
            crate::sockets::Io::Done(done) => frame.x[0] = done as u64,
            crate::sockets::Io::Wait => park_on_io(frame, crate::sockets::list_of(id)),
            crate::sockets::Io::Fail(errno) => frame.x[0] = err(errno),
        },
        Some(Outcome::File(id, count)) => {
            frame.x[0] = match crate::vfs::file_write(id, &buffer[..count]) {
                Ok(done) => done as u64,
                Err(errno) => err(errno),
            }
        }
        Some(Outcome::Fail(code)) => frame.x[0] = code,
        None => frame.x[0] = err(sysabi::EBADF),
    }
}

/// `pipe(out_ptr)`: creates a pipe and stores `[read_handle, write_handle]` (two u64) at `out_ptr`. Everything that can fail
/// is checked before anything is created. The read end carries `READ|DUP`, the write end `WRITE|DUP`.
fn sys_pipe(out_ptr: u64) -> u64 {
    let result = with_current(|process| -> Result<(), u64> {
        if process.caps.free_slots() < 2 {
            return Err(sysabi::EMFILE);
        }
        if !crate::uaccess::writable(&process.space, out_ptr, 16) {
            return Err(sysabi::EFAULT);
        }
        let id = with_pipes(|table| table.create()).ok_or(sysabi::ENOMEM)?;
        let object = Object::Pipe { slot: id.slot, serial: id.serial };
        // `create` already counts the two ends handed out here, so nothing is retained again.
        let read = process.caps.insert(object, rights::READ | rights::DUP).map_err(|_| sysabi::EMFILE)?;
        let write = process.caps.insert(object, rights::WRITE | rights::DUP).map_err(|_| sysabi::EMFILE)?;
        let mut pair = [0u8; 16];
        pair[..8].copy_from_slice(&u64::from(read.0).to_le_bytes());
        pair[8..].copy_from_slice(&u64::from(write.0).to_le_bytes());
        crate::uaccess::copy_to_user(&process.space, out_ptr, &pair).map_err(|_| sysabi::EFAULT)
    });
    match result {
        Some(Ok(())) => 0,
        Some(Err(errno)) => err(errno),
        None => err(sysabi::EBADF),
    }
}

/// `read(handle, ptr, len)` on a pipe (right `READ`): returns the bytes available (at most 256), 0 at end of file; with an
/// empty pipe and writers left the caller parks and the call restarts. The destination is checked before anything is taken
/// out of the pipe, so a bad pointer consumes nothing.
fn sys_read(frame: &mut Frame) {
    enum Outcome {
        Got(usize),
        Park(IoPark),
        Fail(u64),
    }
    let (raw_handle, ptr, len) = (frame.x[0], frame.x[1], frame.x[2]);
    let Some(handle) = sysabi::handle(raw_handle) else {
        frame.x[0] = err(sysabi::EBADF);
        return;
    };
    let wanted = sysabi::write_len(len);
    let outcome = with_current(|process| {
        let (slot, serial) = match process.caps.require(Handle(handle), rights::READ) {
            Ok(Object::Pipe { slot, serial }) => (slot, serial),
            Ok(Object::Socket { slot, serial }) => {
                if wanted > 0 && !crate::uaccess::writable(&process.space, ptr, wanted) {
                    return Outcome::Fail(err(sysabi::EFAULT));
                }
                let id = crate::sockets::SockId { slot, serial };
                let mut buffer = [0u8; sysabi::WRITE_MAX];
                return match crate::sockets::read(id, &mut buffer[..wanted]) {
                    crate::sockets::Io::Done(count) => {
                        if count > 0 && crate::uaccess::copy_to_user(&process.space, ptr, &buffer[..count]).is_err() {
                            return Outcome::Fail(err(sysabi::EFAULT)); // cannot happen: the range was checked above
                        }
                        Outcome::Got(count)
                    }
                    crate::sockets::Io::Wait => Outcome::Park(IoPark(crate::sockets::list_of(id))),
                    crate::sockets::Io::Fail(errno) => Outcome::Fail(err(errno)),
                };
            }
            Ok(Object::File { slot, serial }) => {
                if wanted > 0 && !crate::uaccess::writable(&process.space, ptr, wanted) {
                    return Outcome::Fail(err(sysabi::EFAULT));
                }
                let mut buffer = [0u8; sysabi::WRITE_MAX];
                return match crate::vfs::file_read(crate::openfiles::FileId { slot, serial }, &mut buffer[..wanted]) {
                    Ok(count) => {
                        if count > 0 && crate::uaccess::copy_to_user(&process.space, ptr, &buffer[..count]).is_err() {
                            return Outcome::Fail(err(sysabi::EFAULT)); // cannot happen: the range was checked above
                        }
                        Outcome::Got(count)
                    }
                    Err(errno) => Outcome::Fail(err(errno)),
                };
            }
            Ok(_) => return Outcome::Fail(err(sysabi::EBADF)),
            Err(error) => return Outcome::Fail(cap_error(error)),
        };
        if wanted > 0 && !crate::uaccess::writable(&process.space, ptr, wanted) {
            return Outcome::Fail(err(sysabi::EFAULT));
        }
        let id = PipeId { slot, serial };
        let mut buffer = [0u8; sysabi::WRITE_MAX];
        match with_pipes(|table| table.read(id, &mut buffer[..wanted])) {
            Some((pipes::Read::Got(count), wake)) => {
                wake_pipe(slot, wake);
                if count > 0 && crate::uaccess::copy_to_user(&process.space, ptr, &buffer[..count]).is_err() {
                    return Outcome::Fail(err(sysabi::EFAULT)); // cannot happen: the range was checked above
                }
                Outcome::Got(count)
            }
            Some((pipes::Read::Eof, _)) => Outcome::Got(0),
            Some((pipes::Read::Empty, _)) => Outcome::Park(IoPark(slot)),
            None => Outcome::Fail(err(sysabi::EBADF)),
        }
    });
    unpark_io();
    match outcome {
        Some(Outcome::Got(count)) => frame.x[0] = count as u64,
        Some(Outcome::Park(park)) => park_on_pipe(frame, park),
        Some(Outcome::Fail(code)) => frame.x[0] = code,
        None => frame.x[0] = err(sysabi::EBADF),
    }
}

fn sys_cap_dup(raw_handle: u64, raw_rights: u64) -> u64 {
    let Some(handle) = sysabi::handle(raw_handle) else { return err(sysabi::EBADF) };
    let Some(wanted) = sysabi::rights(raw_rights) else { return err(sysabi::EINVAL) };
    let duplicated = with_current(|process| {
        let new = process.caps.duplicate(Handle(handle), wanted)?;
        if let Ok((object, held)) = process.caps.lookup(new) {
            retain(object, held); // one more reference to the same object
        }
        Ok(new)
    });
    match duplicated {
        Some(Ok(new)) => u64::from(new.0),
        Some(Err(error)) => cap_error(error),
        None => err(sysabi::EBADF),
    }
}

fn sys_cap_close(raw_handle: u64) -> u64 {
    let Some(handle) = sysabi::handle(raw_handle) else { return err(sysabi::EBADF) };
    let closed = with_current(|process| {
        let held = process.caps.lookup(Handle(handle));
        process.caps.close(Handle(handle))?;
        if let Ok((object, rights_held)) = held {
            release(object, rights_held); // the last reference frees a finished process's entry or a pipe
        }
        Ok(())
    });
    match closed {
        Some(Ok(())) => 0,
        Some(Err(error)) => cap_error(error),
        None => err(sysabi::EBADF),
    }
}

/// `brk(addr)`: `brk(0)` reports the break; growth maps zeroed pages (a failure half way keeps what was mapped, the break
/// does not move and a retry resumes there); shrinking is refused.
fn sys_brk(addr: u64) -> u64 {
    let result = with_current(|process| {
        let plan = sysabi::brk_plan(&process.heap, addr)?;
        let mut at = plan.map_from;
        while at < plan.map_to {
            process.space.map_zeroed(at, Perm::UserRw).map_err(|_| sysabi::ENOMEM)?;
            at += sysabi::PAGE;
            process.heap.mapped = at;
        }
        process.heap.cur = plan.new_cur;
        Ok(plan.new_cur)
    });
    match result {
        Some(Ok(new)) => new,
        Some(Err(errno)) => err(errno),
        None => err(sysabi::EBADF),
    }
}

/// `spawn(spawner, program_id, caps_ptr, count)`: start a built-in program as a child holding exactly the capabilities
/// listed (`count <= 4` pairs of `(handle, rights)`, each source needs `DUP`, rights only shrink). Returns a Process handle
/// (`WAIT|KILL|DUP`). Nothing happens unless the whole call succeeds. The child's own budget is half of what remains.
fn sys_spawn(args: [u64; 4]) -> u64 {
    let [raw_spawner, program, list, count] = args;
    let Some(bytes) = crate::programs::program(program) else { return err(sysabi::EINVAL) };
    spawn_bytes(raw_spawner, bytes, Some(program), list, count)
}

struct LoadedLibrary {
    node: crate::tmpfs::NodeId,
    base: u64,
    exports: crate::ivlib::Exports,
}

/// Install one immutable code page for a validated library. The upper heap
/// boundary is above every executable segment; the stack and guard remain intact.
fn sys_ivlib_symbol(file: u64, name: u64, length: u64) -> u64 {
    let Some(file) = sysabi::handle(file) else {
        return err(sysabi::EBADF);
    };
    if length == 0 || length > crate::ivlib::MAX_NAME as u64 {
        return err(sysabi::EINVAL);
    }
    let result = with_current(|p| -> Result<u64, u64> {
        let node = match p.caps.require(Handle(file), rights::READ | rights::EXEC) {
            Ok(Object::Node { slot, serial }) => crate::tmpfs::NodeId { slot, serial },
            Ok(_) => return Err(sysabi::EBADF),
            Err(e) => return Err(0u64.wrapping_sub(cap_error(e))),
        };
        let mut symbol = [0; crate::ivlib::MAX_NAME];
        let symbol = &mut symbol[..length as usize];
        crate::uaccess::copy_from_user(&p.space, name, symbol).map_err(|_| sysabi::EFAULT)?;
        if let Some(lib) = p.libraries.iter().find(|lib| lib.node == node) {
            return lib
                .exports
                .find(symbol)
                .map(|offset| lib.base + offset)
                .ok_or(sysabi::ENOENT);
        }
        if p.libraries.len() >= 4 {
            return Err(sysabi::ENOMEM);
        }
        let base = p
            .heap
            .limit
            .checked_add(p.libraries.len() as u64 * sysabi::PAGE)
            .ok_or(sysabi::ENOMEM)?;
        if base < crate::elf::USER_MIN
            || base
                .checked_add(sysabi::PAGE)
                .is_none_or(|end| end > crate::elf::IMAGE_LIMIT)
        {
            return Err(sysabi::ENOMEM);
        }
        let bytes = crate::vfs::read_ivlib(node)?;
        let image = crate::ivlib::parse(&bytes).ok_or(sysabi::EINVAL)?;
        let offset = image.exports.find(symbol).ok_or(sysabi::ENOENT)?;
        p.libraries.try_reserve(1).map_err(|_| sysabi::ENOMEM)?;
        let frame = p
            .space
            .map_zeroed(base, Perm::UserRx)
            .map_err(|_| sysabi::ENOMEM)?;
        // Safety: the new frame belongs to this process and contains one page.
        // parse bounds code to that page; only the kernel direct map writes it.
        unsafe {
            core::ptr::copy_nonoverlapping(
                image.code.as_ptr(),
                crate::platform::phys_to_virt(frame) as *mut u8,
                image.code.len(),
            )
        };
        crate::aspace::sync_icache(frame);
        p.libraries.push(LoadedLibrary {
            node,
            base,
            exports: image.exports,
        });
        Ok(base + offset)
    });
    match result {
        Some(Ok(value)) => value,
        Some(Err(e)) => err(e),
        None => err(sysabi::EBADF),
    }
}

/// `spawn_file(spawner, file_handle, caps_ptr, count)`: like `spawn`, but the program is an ELF file the caller can read and
/// execute (rights `READ|EXEC` on the file capability): a path is resolved by `openat`, never by `spawn`.
fn sys_spawn_file(args: [u64; 4]) -> u64 {
    let [raw_spawner, raw_file, list, count] = args;
    let Some(file) = sysabi::handle(raw_file) else { return err(sysabi::EBADF) };
    let image = with_current(|process| match process.caps.require(Handle(file), rights::READ | rights::EXEC) {
        Ok(Object::Node { slot, serial }) => crate::vfs::read_whole(crate::tmpfs::NodeId { slot, serial }),
        Ok(_) => Err(sysabi::EBADF),
        Err(error) => Err(0u64.wrapping_sub(cap_error(error))),
    });
    match image {
        Some(Ok(bytes)) => spawn_bytes(raw_spawner, &bytes, None, list, count),
        Some(Err(errno)) => err(errno),
        None => err(sysabi::EBADF),
    }
}

fn spawn_bytes(raw_spawner: u64, bytes: &[u8], program: Option<u64>, list: u64, count: u64) -> u64 {
    let Some(spawner) = sysabi::handle(raw_spawner) else { return err(sysabi::EBADF) };
    if count > MAX_PASSED_CAPS as u64 {
        return err(sysabi::EINVAL);
    }
    // Phase 1: validate everything and collect what the child will hold (no effect yet).
    let planned = with_current(|process| -> Result<_, u64> {
        match process.caps.require(Handle(spawner), rights::SPAWN) {
            Ok(Object::Spawner) => {}
            Ok(_) => return Err(sysabi::EBADF),
            Err(error) => return Err(0u64.wrapping_sub(cap_error(error))),
        }
        if process.budget == 0 {
            return Err(sysabi::EAGAIN);
        }
        if !process.caps.has_free() {
            return Err(sysabi::EMFILE);
        }
        let mut raw = [0u8; MAX_PASSED_CAPS * 16];
        let wanted = count as usize * 16;
        if wanted > 0 && crate::uaccess::copy_from_user(&process.space, list, &mut raw[..wanted]).is_err() {
            return Err(sysabi::EFAULT);
        }
        let mut passed = [(Object::Console, 0u32); MAX_PASSED_CAPS];
        for index in 0..count as usize {
            let pair = |at: usize| u64::from_le_bytes(raw[index * 16 + at..index * 16 + at + 8].try_into().unwrap_or([0; 8]));
            let handle = sysabi::handle(pair(0)).ok_or(sysabi::EBADF)?;
            let asked = sysabi::rights(pair(8)).ok_or(sysabi::EINVAL)?;
            let (object, held) = process.caps.lookup(Handle(handle)).map_err(|_| sysabi::EBADF)?;
            if held & rights::DUP == 0 || asked & !held != 0 || asked & !crate::caps::valid_rights(object) != 0 {
                return Err(sysabi::EPERM); // not transmissible, or more than the parent holds
            }
            if object == Object::SshAdminConfig {
                #[cfg(feature = "ssh-admin")]
                let allowed = program == Some(crate::programs::SSH_SESSION) && asked == rights::READ;
                #[cfg(not(feature = "ssh-admin"))]
                let allowed = false;
                if !allowed {
                    return Err(sysabi::EPERM);
                }
            }
            if object == Object::Volume {
                use crate::programs::{EXPORTER, LIRE};
                match program {
                    #[cfg(feature = "lab-shell-insecure")]
                    Some(crate::programs::SH | crate::programs::SHD) => {}
                    Some(LIRE) if asked == rights::READ => {}
                    Some(EXPORTER) if asked == (rights::READ | rights::WRITE) => {}
                    _ => return Err(sysabi::EPERM),
                }
            }
            passed[index] = (object, asked);
        }
        Ok((passed, count as usize, process.budget, process.language_override))
    });
    let (passed, passed_count, budget, language_override) = match planned {
        Some(Ok(plan)) => plan,
        Some(Err(errno)) => return err(errno),
        None => return err(sysabi::EBADF),
    };
    // Phase 2: build and start the child (IRQs are masked: nothing can change the parent in between).
    let loaded = match crate::loader::load(bytes) {
        Ok(loaded) => loaded,
        Err(crate::loader::LoadError::Elf(_)) => return err(sysabi::EINVAL),
        Err(_) => return err(sysabi::ENOMEM),
    };
    let remaining = budget - 1;
    let created = create_with_language(
        loaded.space, loaded.entry, loaded.sp, loaded.heap, &passed[..passed_count], remaining / 2, language_override,
    );
    let (tid, child) = match created {
        Ok(pair) => pair,
        Err(space) => {
            space.destroy();
            return err(sysabi::ENOMEM);
        }
    };
    let parent_id = with_current(|process| process.id);
    with_procs(|table| {
        if let Some(entry) = table[tid as usize].as_mut() {
            entry.parent = parent_id; // it was charged to this process: it refunds the place when it ends
        }
    });
    sched::detach(tid); // nobody joins a child: its slot is reclaimed by the reaper, its status lives in the table
    // Phase 3: the parent gets the child's capability and pays for it (a free slot was checked, so this cannot fail).
    let handle = with_current(|process| {
        process.budget = remaining;
        let object = Object::Process { slot: child.slot, serial: child.serial };
        let held = rights::WAIT | rights::KILL | rights::DUP;
        retain(object, held);
        process.caps.insert(object, held)
    });
    match handle {
        Some(Ok(handle)) => u64::from(handle.0),
        _ => crate::fatal_panic("spawn_without_capability_slot"),
    }
}

/// Largest capability list one `spawn` passes.
const MAX_PASSED_CAPS: usize = 8;

/// `wait(handle, status_ptr)`: 0 once the process has exited (its status, `exit` code or `KILL_TAG | class`, is written as 8
/// bytes at `status_ptr` unless that is 0); otherwise the caller **parks** and the call restarts when it is woken
/// (`ELR` is rewound over the `svc`, the arguments are untouched, `x0` is written only on success). The status stays
/// available until the last capability to the process is closed, so waiting twice gives the same answer.
fn sys_wait(frame: &mut Frame, block: bool) {
    let (raw_handle, status_ptr) = (frame.x[0], frame.x[1]);
    let Some(handle) = sysabi::handle(raw_handle) else {
        frame.x[0] = err(sysabi::EBADF);
        return;
    };
    enum Step {
        Done,
        Park(u8),
    }
    let step = with_current(|process| -> Result<Step, u64> {
        let (slot, serial) = match process.caps.require(Handle(handle), rights::WAIT) {
            Ok(Object::Process { slot, serial }) => (slot, serial),
            Ok(_) => return Err(sysabi::EBADF),
            Err(error) => return Err(0u64.wrapping_sub(cap_error(error))),
        };
        let target = ProcId { slot, serial };
        if target == process.id {
            return Err(sysabi::EINVAL); // waiting for yourself could never end
        }
        match with_ptable(|table| table.exists(target).then(|| table.status(target))) {
            None => Err(sysabi::EBADF),
            Some(Some(status)) => {
                if status_ptr != 0 && crate::uaccess::copy_to_user(&process.space, status_ptr, &status.to_le_bytes()).is_err() {
                    return Err(sysabi::EFAULT); // nothing was consumed: the status is still there
                }
                Ok(Step::Done)
            }
            Some(None) if !block => Err(sysabi::EAGAIN), // `try_wait`: still running
            Some(None) => {
                if with_ptable(|table| table.park(process.id, target)) {
                    Ok(Step::Park(slot))
                } else {
                    Err(sysabi::EAGAIN) // somebody else is already waiting for this process
                }
            }
        }
    });
    match step {
        Some(Ok(Step::Done)) => frame.x[0] = 0,
        Some(Ok(Step::Park(slot))) => {
            frame.elr -= 4; // run the `svc` again when woken: the state is re-read then, `x0..x5` are intact
            PARKS.fetch_add(1, Relaxed);
            if !WAITERS[slot as usize].park_user(frame) {
                frame.elr += 4;
                frame.x[0] = err(sysabi::EAGAIN);
            }
        }
        Some(Err(errno)) => frame.x[0] = err(errno),
        None => frame.x[0] = err(sysabi::EBADF),
    }
}

fn sysinfo_bytes() -> [u8; 64] {
    let (free, total) = crate::memory::with_allocator(|g| (g.free_frames(), g.frames())).unwrap_or((0, 0));
    let (sockets, _) = crate::sockets::counts();
    let values = [free, total, sched::live_threads() as u64, proc_table_used() as u64, pipes_used() as u64, sockets as u64, crate::vfs::live_nodes() as u64, sched::now_ticks()];
    let mut bytes = [0u8; 64];
    for (i, v) in values.iter().enumerate() {
        bytes[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
    }
    bytes
}

/// Copy trusted device entropy directly into a writable EL0 range.
fn sys_getrandom(ptr: u64, requested: u64) -> u64 {
    use crate::rng::{self, Error};
    let len = requested.min(rng::MAX_READ as u64) as usize;
    if len == 0 {
        return 0;
    }
    match with_current(|process| {
        if !crate::uaccess::writable(&process.space, ptr, len) {
            return Err(Error::Fault);
        }
        rng::read(len, |bytes| crate::uaccess::copy_to_user(&process.space, ptr, bytes).is_ok())
    }) {
        Some(Ok(count)) => count as u64,
        Some(Err(Error::Missing)) => err(sysabi::ENODEV),
        Some(Err(Error::Pending)) => err(sysabi::EAGAIN),
        Some(Err(Error::Io)) => err(sysabi::EIO),
        Some(Err(Error::NoMemory)) => err(sysabi::ENOMEM),
        Some(Err(Error::Fault)) | None => err(sysabi::EFAULT),
    }
}

/// `sysinfo(out_ptr)` écrit huit compteurs publics sur 64 octets.
fn sys_sysinfo(out: u64) -> u64 {
    let bytes = sysinfo_bytes();
    match with_current(|process| crate::uaccess::copy_to_user(&process.space, out, &bytes)) {
        Some(Ok(())) => 0,
        _ => err(sysabi::EFAULT),
    }
}

/// Le verrou noyau maintient un instantané des compteurs et des états publics des tâches.
fn sys_task_snapshot(out: u64, len: u64) -> u64 {
    if len < sysabi::TASK_SNAPSHOT_BYTES as u64 {
        return err(sysabi::EINVAL);
    }
    let mut bytes = [0; sysabi::TASK_SNAPSHOT_BYTES];
    bytes[..64].copy_from_slice(&sysinfo_bytes());
    bytes[64..].copy_from_slice(&sched::task_states());
    match with_current(|process| crate::uaccess::copy_to_user(&process.space, out, &bytes)) {
        Some(Ok(())) => 0,
        _ => err(sysabi::EFAULT),
    }
}

/// `sleep_until(deadline)`: return once the scheduler tick count reaches `deadline` (absolute, as `clock_ticks` reports it).
/// The deadline is absolute so that a restarted call never sleeps twice: it just compares again. `-ENODEV` when the tick is not
/// running (nothing could ever wake the caller).
fn sys_sleep_until(frame: &mut Frame) {
    let deadline = frame.x[0];
    if sched::now_ticks() >= deadline {
        frame.x[0] = 0;
        return;
    }
    if !sched::ticks_running() {
        frame.x[0] = err(sysabi::ENODEV);
        return;
    }
    frame.elr -= 4; // run the `svc` again when woken: it re-reads the clock
    PARKS.fetch_add(1, Relaxed);
    if !sched::sleep_user(frame, deadline) {
        frame.elr += 4;
        frame.x[0] = err(sysabi::EAGAIN);
    }
}

/// `kill(handle)`: ask the process to die. The flag is consulted before it runs EL0 code again; a parked target is woken
/// so that it dies now instead of waiting for an event that may never come. Idempotent; 0 when it is already gone.
fn sys_kill(raw_handle: u64) -> u64 {
    let Some(handle) = sysabi::handle(raw_handle) else { return err(sysabi::EBADF) };
    let target = with_current(|process| match process.caps.require(Handle(handle), rights::KILL) {
        Ok(Object::Process { slot, serial }) => Ok(ProcId { slot, serial }),
        Ok(_) => Err(sysabi::EBADF),
        Err(error) => Err(0u64.wrapping_sub(cap_error(error))),
    });
    let target = match target {
        Some(Ok(target)) => target,
        Some(Err(errno)) => return err(errno),
        None => return err(sysabi::EBADF),
    };
    request_stop(target)
}

// The caller owns an unjoined child thread. Its slot cannot be reused until
// join or detach. Never take a numeric process ID from the terminal user.
#[cfg(feature="desktop-session")]
pub(crate) fn interrupt_child(tid: Tid) {
    if let Some(id) = with_procs(|p| p[tid as usize].as_ref().map(|child| child.id)) {
        request_stop(id);
    }
}

fn request_stop(target: ProcId) -> u64 {
    match with_ptable(|table| table.request_kill(target).map(|outcome| (outcome, table.parked_on(target), table.parked_io(target)))) {
        Some((Kill::Requested, parked_on, parked_io)) => {
            if let Some(parked_on) = parked_on {
                WAITERS[parked_on as usize].wake_all();
            }
            // a sleeper is woken too: it dies when it is next scheduled, not when its deadline comes
            if let Some(tid) = with_ptable(|table| table.tid(target)) {
                sched::wake_sleeper(tid);
            }
            if let Some(list) = parked_io {
                // a reader, writer or acceptor parked on I/O dies now too (the others woken with it just re-check and park again)
                wake_io(list);
            }
            0
        }
        Some(_) => 0,
        None => err(sysabi::EBADF),
    }
}

#[cfg(feature = "ssh-admin")]
fn sys_admin_ssh_config(raw_handle: u64, out: u64, len: u64) -> u64 {
    let Some(handle) = sysabi::handle(raw_handle) else { return err(sysabi::EBADF) };
    with_current(|process| match process.caps.require(Handle(handle), rights::READ) {
        Ok(Object::SshAdminConfig) if len == crate::ssh_admin::SIZE as u64 => {
            crate::ssh_admin::copy_to(&process.space, out)
        }
        Ok(Object::SshAdminConfig) => err(sysabi::EINVAL),
        Ok(_) => err(sysabi::EBADF),
        Err(error) => cap_error(error),
    }).unwrap_or_else(|| err(sysabi::EBADF))
}

/// Process operations need no capability. Changing the default requires a writable root node.
fn sys_language(operation: u64, raw_root: u64) -> u64 {
    match operation {
        0..=3 => with_current(|process| {
            match operation {
                1 => process.language_override = Some(Language::English),
                2 => process.language_override = Some(Language::French),
                3 => process.language_override = None,
                _ => {}
            }
            process.language_override.unwrap_or_else(locale::system) as u64
        }).unwrap_or_else(|| err(sysabi::EBADF)),
        4 => locale::system() as u64,
        5 | 6 => {
            let Some(root) = sysabi::handle(raw_root) else { return err(sysabi::EBADF); };
            let authority = match with_current(|process| process.caps.require(Handle(root), rights::WRITE)) {
                Some(Ok(Object::Node { slot, serial })) => crate::tmpfs::NodeId { slot, serial },
                Some(Err(error)) => return cap_error(error),
                _ => return err(sysabi::EBADF),
            };
            let language = if operation == 5 { Language::English } else { Language::French };
            crate::vfs::set_system_language(language, Some(authority)).map_or_else(err, |()| language as u64)
        }
        _ => err(sysabi::EINVAL),
    }
}

fn syscall(frame: &mut Frame, esr: u64) {
    if esr & 0xffff != 0 {
        frame.x[0] = ENOSYS as u64;
        return;
    }
    match frame.x[8] {
        SYS_EXIT => terminate(frame, i64::from(frame.x[0] as i32)),
        SYS_YIELD => {
            frame.x[0] = 0; // the result goes into the *caller's* frame, before the scheduler may swap it out
            sched::on_svc(frame, SVC_YIELD);
        }
        SYS_GETPID => frame.x[0] = u64::from(sched::current()),
        sysabi::SYS_CLOCK_TICKS => frame.x[0] = sched::now_ticks(),
        sysabi::SYS_ABI_VERSION => frame.x[0] = sysabi::ABI_VERSION,
        sysabi::SYS_WRITE => sys_write(frame),
        sysabi::SYS_PIPE => frame.x[0] = sys_pipe(frame.x[0]),
        sysabi::SYS_READ => sys_read(frame),
        sysabi::SYS_CAP_DUP => frame.x[0] = sys_cap_dup(frame.x[0], frame.x[1]),
        sysabi::SYS_CAP_CLOSE => frame.x[0] = sys_cap_close(frame.x[0]),
        sysabi::SYS_BRK => frame.x[0] = sys_brk(frame.x[0]),
        sysabi::SYS_SPAWN => frame.x[0] = sys_spawn([frame.x[0], frame.x[1], frame.x[2], frame.x[3]]),
        sysabi::SYS_IVLIB_SYMBOL => frame.x[0] = sys_ivlib_symbol(frame.x[0],frame.x[1],frame.x[2]),
        sysabi::SYS_SPAWN_FILE => frame.x[0] = sys_spawn_file([frame.x[0], frame.x[1], frame.x[2], frame.x[3]]),
        n if (sysabi::SYS_OPENAT..=sysabi::SYS_FTRUNCATE).contains(&n) || matches!(n, sysabi::SYS_FSYNC | sysabi::SYS_VOLUME_EJECT | sysabi::SYS_VOLUME_EXPORT) => crate::vfs::syscall(frame),
        n if (sysabi::SYS_SOCKET..=sysabi::SYS_CONNECT).contains(&n) || n == sysabi::SYS_CONNECT6 => crate::sockets::syscall(frame),
        sysabi::SYS_WAIT => sys_wait(frame, true),
        sysabi::SYS_TRY_WAIT => sys_wait(frame, false),
        sysabi::SYS_SLEEP_UNTIL => sys_sleep_until(frame),
        sysabi::SYS_GETRANDOM => frame.x[0] = sys_getrandom(frame.x[0], frame.x[1]),
        #[cfg(feature = "ssh-admin")]
        sysabi::SYS_ADMIN_SSH_CONFIG => frame.x[0] = sys_admin_ssh_config(frame.x[0], frame.x[1], frame.x[2]),
        sysabi::SYS_LANGUAGE => frame.x[0] = sys_language(frame.x[0], frame.x[1]),
        sysabi::SYS_SYSINFO => frame.x[0] = sys_sysinfo(frame.x[0]),
        sysabi::SYS_TASK_SNAPSHOT => frame.x[0] = sys_task_snapshot(frame.x[0], frame.x[1]),
        sysabi::SYS_KILL => frame.x[0] = sys_kill(frame.x[0]),
        SYS_TEST_PATCH_CODE if TEST_PATCH_ARMED.load(SeqCst) => test_patch_code(frame),
        _ => frame.x[0] = ENOSYS as u64,
    }
}

/// Vector 8: synchronous exception from EL0. Every `EC` the kernel does not serve kills the process, never the kernel.
pub fn on_sync_el0(frame: &mut Frame, esr: u64, far: u64) {
    enter_kernel(frame, 0);
    match esr >> 26 {
        0x15 => syscall(frame, esr),
        ec => kill(frame, ec, esr, far),
    }
    before_eret(frame);
}

/// Vector 9: IRQ taken while EL0 was running (the tick preempts user code like kernel code).
pub fn on_irq_el0(frame: &mut Frame) {
    enter_kernel(frame, 1);
    if crate::irq::on_irq(frame).is_err() {
        crate::fatal_panic("unexpected_irq");
    }
    before_eret(frame);
}

/// Vectors 10 (FIQ) and 11 (SError) from EL0: the process dies.
/// An SError is imprecise (it may stem from earlier kernel activity): the process is killed and ESR_EL1 is logged. Known limit.
pub fn on_async_el0(frame: &mut Frame, vector: u64, esr: u64) {
    enter_kernel(frame, 0);
    kill(frame, 0x100 + vector, esr, 0);
    before_eret(frame);
}
