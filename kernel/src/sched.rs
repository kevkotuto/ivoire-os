//! Kernel threads: the glue between the pure scheduler (`sched_core`), the register frames and the guarded stacks.
//!
//! A context switch is a **frame swap at exception exit**: the handler has saved the interrupted context as a
//! 272-byte frame on the (per-CPU) exception stack; the scheduler copies it into the outgoing thread's slot and
//! loads the incoming thread's frame in its place; the vector's `eret` then resumes the incoming thread. Threads run
//! on `SP_EL0` (their own guarded stack), exceptions on `SP_EL1`, as since lot 3. Voluntary switches are `svc`.
use core::arch::asm;
use core::cell::{Cell, UnsafeCell};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::{Relaxed, SeqCst}};

use crate::arch::{self, Frame};
use crate::klock::{self, KLOCK};
use crate::fdt::MAX_CPUS;
use crate::sched_core::{Core, Join, Kind, Tid, WaitQueue, IDLE, NONE};
use crate::vmm::{self, KStack};

pub const MAX_THREADS: usize = 64;
/// SPSR for a new thread: EL1t (uses `SP_EL0`), IRQs unmasked, D/A/F masked.
const INITIAL_SPSR: u64 = 0x344;

pub const SVC_YIELD: u16 = 0;
const SVC_WAIT: u16 = 1;
const SVC_SLEEP: u16 = 4;
pub const SVC_EXIT: u16 = 2;
const SVC_JOIN: u16 = 3;

const ZERO_FRAME: Frame = Frame { x: [0; 31], sp_el0: 0, elr: 0, spsr: 0 };
/// The only core that schedules until lot 16c-2 (the model is per core; the glue does not pass the calling core yet).
const BOOT_CORE: usize = 0;

type Sched = Core<MAX_THREADS, MAX_CPUS>;

static mut CORE: Sched = Sched::new();
static mut FRAMES: [Frame; MAX_THREADS] = [ZERO_FRAME; MAX_THREADS];
static mut STACKS: [Option<KStack>; MAX_THREADS] = [None; MAX_THREADS];
/// Scheduler ticks each thread has been running when the tick fired (fairness statistics).
static RUN_TICKS: [AtomicU32; MAX_THREADS] = [const { AtomicU32::new(0) }; MAX_THREADS];
static TICK_ORIGIN: AtomicU64 = AtomicU64::new(0);
static TICK_PERIOD: AtomicU64 = AtomicU64::new(1);
static NEXT_COMPARE: AtomicU64 = AtomicU64::new(0);
static PREEMPT: AtomicBool = AtomicBool::new(true);
/// The boot context has been adopted: from now on the scheduler tables are only touched under the kernel lock.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Run `body` with exclusive access to the scheduler tables: the kernel lock is held (checked once the scheduler runs) and
/// IRQs are masked (exception handlers already are), so no other core and no interrupt handler can reach them meanwhile.
fn with<R>(body: impl FnOnce(&mut Sched, &mut [Frame; MAX_THREADS], &mut [Option<KStack>; MAX_THREADS]) -> R) -> R {
    if STARTED.load(Relaxed) {
        klock::assert_held();
    }
    let saved = arch::irq_save();
    // Safety: kernel lock held (or, before `init` completes, only the boot core runs), IRQs masked: no other reference to
    // these statics exists while `body` runs.
    let result = unsafe {
        body(&mut *core::ptr::addr_of_mut!(CORE), &mut *core::ptr::addr_of_mut!(FRAMES), &mut *core::ptr::addr_of_mut!(STACKS))
    };
    arch::irq_restore(saved);
    result
}

#[derive(Debug, PartialEq, Eq)]
pub enum SchedError {
    NoStack,
    NoSlot,
    Invalid,
}

extern "C" fn idle_entry(_: usize) {
    loop {
        // The idle thread resumes without the kernel lock (depth 0). It takes it only around the reaper, interrupts masked,
        // so it never leaves the CPU holding it, and gives it back completely before waiting.
        let saved = arch::irq_save();
        KLOCK.lock(klock::me(), core::hint::spin_loop);
        reap_detached();
        if KLOCK.unlock(klock::me()) != Ok(true) {
            crate::fatal_panic("klock_idle");
        }
        arch::irq_restore(saved);
        // Safety: wait for an interrupt; nothing else to do when no thread is runnable.
        unsafe { asm!("wfi", options(nomem, nostack)) };
    }
}

/// First code of every thread: `x0 = argument`, `x1 = entry`.
extern "C" fn thread_trampoline(arg: usize, entry: usize) -> ! {
    // Safety: `entry` was an `extern "C" fn(usize)` when the thread was created.
    let function: extern "C" fn(usize) = unsafe { core::mem::transmute(entry) };
    function(arg);
    exit(0)
}

fn prepare(frame: &mut Frame, stack: &KStack, entry: extern "C" fn(usize), arg: usize) {
    *frame = ZERO_FRAME;
    frame.x[0] = arg as u64;
    frame.x[1] = entry as *const () as usize as u64;
    frame.sp_el0 = stack.top;
    frame.elr = thread_trampoline as *const () as usize as u64;
    frame.spsr = INITIAL_SPSR;
}

/// Turn the running boot context into thread 1 and create the idle thread (slot 0). Call once, after the VMM.
pub fn init() -> Result<Tid, SchedError> {
    static INITIALISED: AtomicBool = AtomicBool::new(false);
    if INITIALISED.swap(true, SeqCst) {
        return Err(SchedError::Invalid);
    }
    // The boot context must be running on SP_EL0 (boot.S arranged it): its frames are saved/restored as EL1t.
    if arch::registers()[1] != 0 {
        return Err(SchedError::Invalid);
    }
    let idle_stack = vmm::alloc_stack().ok_or(SchedError::NoStack)?;
    let adopted = with(|core, frames, stacks| {
        prepare(&mut frames[IDLE as usize], &idle_stack, idle_entry, 0);
        stacks[IDLE as usize] = Some(idle_stack);
        let tid = core.adopt_current(BOOT_CORE).ok_or(SchedError::NoSlot)?;
        // The boot context becomes a kernel thread at depth 1: it takes the kernel lock here, IRQs masked, in the same
        // critical section as the adoption (an interrupt in between would see a lock without a thread).
        KLOCK.lock(klock::me(), core::hint::spin_loop);
        klock::set_resume_depth(BOOT_CORE, 1);
        Ok(tid)
    });
    STARTED.store(adopted.is_ok(), Relaxed);
    adopted
}

/// Create a runnable thread running `entry(arg)` on its own guarded stack. It starts when the scheduler picks it.
pub fn spawn(entry: extern "C" fn(usize), arg: usize) -> Result<Tid, SchedError> {
    reap_detached();
    let stack = vmm::alloc_stack().ok_or(SchedError::NoStack)?;
    let created = with(|core, frames, stacks| {
        let tid = core.spawn(Kind::Kernel)?;
        debug_assert!(stacks[tid as usize].is_none(), "a reused slot must have given its stack back");
        prepare(&mut frames[tid as usize], &stack, entry, arg);
        stacks[tid as usize] = Some(stack);
        Some(tid)
    });
    match created {
        Some(tid) => Ok(tid),
        None => {
            vmm::free_stack(&stack);
            Err(SchedError::NoSlot)
        }
    }
}

/// Create a runnable thread whose first context is the given user frame (EL0t). It has no kernel stack: everything it
/// does in the kernel runs on the exception stack, one event at a time.
pub fn spawn_user(frame: Frame) -> Result<Tid, SchedError> {
    reap_detached();
    with(|core, frames, stacks| {
        let tid = core.spawn(Kind::User).ok_or(SchedError::NoSlot)?;
        debug_assert!(stacks[tid as usize].is_none(), "a reused slot must have given its stack back");
        frames[tid as usize] = frame;
        Ok(tid)
    })
}

/// Like `spawn`, but nobody will join the thread: its stack and slot are reclaimed by the reaper after it exits.
pub fn spawn_detached(entry: extern "C" fn(usize), arg: usize) -> Result<Tid, SchedError> {
    let tid = spawn(entry, arg)?;
    with(|core, _, _| core.set_detached(tid));
    Ok(tid)
}

/// Put the calling *user* thread to sleep until tick `wake_at` from inside its system-call handler (its context is saved and
/// another thread runs). `false` when it cannot sleep (idle).
pub fn sleep_user(frame: &mut Frame, wake_at: u64) -> bool {
    with(|core, frames, _| match core.sleep_current(BOOT_CORE, wake_at) {
        Some((previous, next)) => {
            swap(core, frames, previous, next, frame);
            true
        }
        None => false,
    })
}

/// A sleeping thread becomes ready now (used to let a `kill` take effect on a sleeper).
pub fn wake_sleeper(tid: Tid) -> bool {
    with(|core, _, _| core.wake_sleeper(tid))
}

/// Wake a sleeping kernel thread from a device IRQ. If the CPU was idle, dispatch before returning from the exception.
pub fn wake_sleeper_from_irq(frame: &mut Frame, tid: Tid) {
    with(|core, frames, _| {
        if let Some((previous, next)) = core.wake_sleeper_from_irq(BOOT_CORE, tid) {
            swap(core, frames, previous, next, frame);
        }
    });
}

/// Is the scheduler tick running (can anything sleep)?
pub fn ticks_running() -> bool {
    crate::irq::SCHEDULER_TICK.load(Relaxed) != 0
}

/// Nobody will join thread `tid`: the reaper reclaims it after it exits (user processes started by `spawn`).
pub fn detach(tid: Tid) -> bool {
    with(|core, _, _| core.set_detached(tid))
}

/// Reclaim the stacks and slots of detached threads that have exited. Runs in thread context (never in a handler):
/// from `spawn`, from the idle thread, or on demand.
pub fn reap_detached() {
    with(|core, _, stacks| {
        while let Some(tid) = core.take_detached_zombie() {
            if let Some(stack) = stacks[tid as usize].take() {
                vmm::free_stack(&stack);
            }
            core.release(tid);
        }
    });
}

/// By its kind, does the thread about to resume on this core hold the kernel lock (a kernel thread), or not (a user or idle
/// thread)? `None` before the scheduler runs. An oracle for `klock::kernel_exit` independent of `switch_depth`.
pub fn resumes_holding_lock() -> Option<bool> {
    if !STARTED.load(Relaxed) {
        return None;
    }
    with(|core, _, _| {
        let tid = core.current(BOOT_CORE);
        Some(!Sched::is_idle(tid) && !core.is_user(tid))
    })
}

pub fn current() -> Tid {
    with(|core, _, _| core.current(BOOT_CORE))
}

pub fn live_threads() -> usize {
    with(|core, _, _| core.live_threads())
}

/// États publics des processus utilisateurs vivants, indexés par leur identifiant getpid().
pub fn task_states() -> [u8; crate::sysabi::TASK_SNAPSHOT_SLOTS] {
    use crate::sched_core::State;
    use crate::sysabi::{TASK_BLOCKED, TASK_READY, TASK_RUNNING, TASK_SLEEPING, TASK_SNAPSHOT_SLOTS};

    const _: () = assert!(MAX_THREADS == TASK_SNAPSHOT_SLOTS);
    with(|core, _, _| {
        core::array::from_fn(|index| {
            let tid = index as Tid;
            if !core.is_user(tid) {
                return 0;
            }
            match core.state(tid) {
                State::Ready => TASK_READY,
                State::Running => TASK_RUNNING,
                State::Blocked => TASK_BLOCKED,
                State::Sleeping => TASK_SLEEPING,
                State::Free | State::Zombie => 0,
            }
        })
    })
}

/// Give the CPU to the next runnable thread (round robin).
pub fn yield_now() {
    // Safety: the vector saves and restores every register; nothing is clobbered.
    unsafe { asm!("svc #0", options(nostack)) };
}

pub fn exit(code: i64) -> ! {
    // Safety: never returns; the exiting thread's frame is dropped by the scheduler.
    unsafe { asm!("svc #2", in("x0") code, options(noreturn, nostack)) }
}

/// Wait for `target` to exit; returns its exit code and releases its stack.
pub fn join(target: Tid) -> Result<i64, SchedError> {
    loop {
        let (status, code): (u64, i64);
        // Safety: the handler writes the status into x0 and the exit code into x1 of the saved frame.
        unsafe { asm!("svc #3", inout("x0") target as u64 => status, out("x1") code, options(nostack)) };
        match status {
            0 => {
                // The target is a zombie that already left the CPU. Give back its stack and free its slot in ONE
                // critical section: the slot cannot be reused (and a new thread cannot get that stack) in between.
                let released = with(|core, _, stacks| {
                    if let Some(stack) = stacks[target as usize].take() {
                        vmm::free_stack(&stack);
                    }
                    core.release(target)
                });
                return if released { Ok(code) } else { Err(SchedError::Invalid) };
            }
            1 => continue, // we were blocked and have been woken: ask again
            _ => return Err(SchedError::Invalid),
        }
    }
}

/// Exchange the interrupted context in `frame` for the next thread's, if the scheduler chose another one, and the kernel lock
/// depth with it: the outgoing thread keeps its own, the core now holds the incoming thread's (plus the entry being handled,
/// which `kernel_exit` gives back).
fn swap(core: &mut Sched, frames: &mut [Frame; MAX_THREADS], previous: Tid, next: Tid, frame: &mut Frame) {
    if previous != next {
        let depth = core.switch_depth(BOOT_CORE, previous, next, klock::held()).unwrap_or_else(|| crate::fatal_panic("klock_switch"));
        if KLOCK.set_depth(klock::me(), depth).is_err() {
            crate::fatal_panic("klock_switch_not_owner");
        }
        klock::set_resume_depth(BOOT_CORE, depth - 1);
        frames[previous as usize] = *frame;
        *frame = frames[next as usize];
    }
}

/// `(lowest usable address, top)` of a thread's stack, if it has one.
pub fn stack_of(tid: Tid) -> Option<(u64, u64)> {
    with(|_, _, stacks| stacks.get(tid as usize).copied().flatten().map(|s| (s.low, s.top)))
}

/// Handler of `svc #imm` from kernel threads (vector 0 of the current-EL/SP0 group). Runs with IRQs masked.
pub fn on_svc(frame: &mut Frame, imm: u16) {
    with(|core, frames, _| match imm {
        SVC_YIELD => {
            let (previous, next) = core.yield_now(BOOT_CORE);
            swap(core, frames, previous, next, frame);
        }
        SVC_EXIT => {
            if let Some((previous, next)) = core.exit_current(BOOT_CORE, frame.x[0] as i64) {
                swap(core, frames, previous, next, frame);
            }
        }
        SVC_WAIT => {
            // x0 = the wait queue. Enqueue + switch happen here, atomically with respect to every interrupt.
            // Safety: the pointer comes from `WaitList::wait_while`, which passes its own queue.
            let queue = unsafe { &mut *(frame.x[0] as *mut WaitQueue) };
            frame.x[0] = 0;
            if let Some((previous, next)) = core.block_current(BOOT_CORE, queue) {
                swap(core, frames, previous, next, frame);
            }
        }
        SVC_SLEEP => {
            if crate::irq::SCHEDULER_TICK.load(Relaxed) == 0 {
                frame.x[0] = 1; // the clock is not running: refuse instead of sleeping forever
                return;
            }
            // "At least n whole ticks": the current tick is partly gone. Saturating: a huge `n` is a long sleep, not a wrap.
            let wake_at = now_ticks().saturating_add(frame.x[0]).saturating_add(1);
            frame.x[0] = 0;
            if let Some((previous, next)) = core.sleep_current(BOOT_CORE, wake_at) {
                swap(core, frames, previous, next, frame);
            }
        }
        SVC_JOIN => match core.join(BOOT_CORE, frame.x[0] as Tid) {
            Join::Done(code) => {
                frame.x[0] = 0;
                frame.x[1] = code as u64;
            }
            Join::Blocked(previous, next) => {
                frame.x[0] = 1; // resume path: "woken, ask again"
                swap(core, frames, previous, next, frame);
            }
            Join::Invalid => frame.x[0] = 2,
        },
        _ => crate::fatal_panic("bad_svc"),
    });
}

// ----------------------------------------------------------------------------------------------------------------
// Time, preemption, sleeping, waiting.

use crate::arch::timer;

/// Scheduler ticks since `start_ticks`, derived from the counter (never from counting interrupts: ticks may coalesce).
pub fn now_ticks() -> u64 {
    (timer::counter().wrapping_sub(TICK_ORIGIN.load(Relaxed))) / TICK_PERIOD.load(Relaxed).max(1)
}

/// Start the 10 ms scheduler tick and unmask interrupts for the calling thread. Idempotent.
pub fn start_ticks() {
    if crate::irq::SCHEDULER_TICK.load(SeqCst) != 0 {
        return; // already running
    }
    let period = timer::frequency() / 100;
    TICK_PERIOD.store(period, Relaxed);
    // The origin is fixed by the first start ever: tick counts (and sleepers' deadlines) stay meaningful across stop/start.
    if TICK_ORIGIN.load(Relaxed) == 0 {
        TICK_ORIGIN.store(timer::counter(), Relaxed);
    }
    let first = timer::counter() + period;
    NEXT_COMPARE.store(first, Relaxed);
    crate::irq::SCHEDULER_TICK.store(1, SeqCst);
    timer::start_at(first);
    arch::irq_unmask();
}

/// Stop the tick and mask interrupts: the world is exactly as before `start_ticks`.
pub fn stop_ticks() {
    arch::irq_mask();
    timer::stop();
    crate::irq::SCHEDULER_TICK.store(0, SeqCst);
    // Nobody may sleep forever on a clock that no longer runs.
    with(|core, _, _| core.wake_all_sleepers());
}

/// Disable (or re-enable) preemption by the tick; sleepers still wake. Used by tests that need a fixed interleaving.
pub fn set_preemption(on: bool) {
    PREEMPT.store(on, SeqCst);
}

pub fn run_ticks(tid: Tid) -> u32 {
    RUN_TICKS.get(tid as usize).map_or(0, |t| t.load(Relaxed))
}

/// Delivered timer samples for the active and idle scheduler threads.
#[cfg(feature = "desktop-session")]
pub(crate) fn activity_samples() -> (u32, u32) {
    let mut busy: u32 = 0;
    let mut idle: u32 = 0;
    for (index, ticks) in RUN_TICKS.iter().enumerate() {
        let total = if Sched::is_idle(index as Tid) { &mut idle } else { &mut busy };
        *total = total.wrapping_add(ticks.load(Relaxed));
    }
    (busy, idle)
}

/// Called from the timer interrupt (before `eret`): next compare value, no drift.
pub fn rearm_tick() {
    let period = TICK_PERIOD.load(Relaxed);
    let mut next = NEXT_COMPARE.load(Relaxed) + period;
    // After a long masked section (or a loaded host) the compare value can already be in the past: resynchronise
    // instead of firing a burst of back-to-back ticks.
    let now = timer::counter();
    if next <= now {
        next = now + period;
    }
    NEXT_COMPARE.store(next, Relaxed);
    timer::start_at(next);
}

/// One scheduler tick: wake due sleepers and, if someone else is ready, replace the running thread (round robin).
pub fn on_tick(frame: &mut Frame) {
    let now = now_ticks();
    with(|core, frames, _| {
        if let Some(counter) = RUN_TICKS.get(core.current(BOOT_CORE) as usize) {
            counter.fetch_add(1, Relaxed);
        }
        let reschedule = core.tick(BOOT_CORE, now);
        // Idle must always give way, even with preemption off; a running thread only when preemption is on.
        if reschedule && (PREEMPT.load(Relaxed) || Sched::is_idle(core.current(BOOT_CORE))) {
            let (previous, next) = core.yield_now(BOOT_CORE);
            swap(core, frames, previous, next, frame);
        }
    });
}

/// Sleep for at least `ticks` whole scheduler ticks (the tick must be running).
/// Returns `false` (without sleeping) when the scheduler tick is not running.
pub fn sleep_ticks(ticks: u64) -> bool {
    let status: u64;
    // Safety: the handler writes the status (0 = slept, 1 = refused) into x0; the swap preserves everything else.
    unsafe { asm!("svc #4", inout("x0") ticks => status, options(nostack)) };
    status == 0
}

/// A FIFO of blocked threads that can be shared (`static`). Waiting is atomic with the condition check.
pub struct WaitList(UnsafeCell<WaitQueue>);

// Safety: every access runs with IRQs masked on the only CPU.
unsafe impl Sync for WaitList {}

impl WaitList {
    pub const fn new() -> WaitList {
        WaitList(UnsafeCell::new(WaitQueue::new()))
    }

    /// Block while `condition()` holds. The check and the enqueue are one atomic step: a wake-up between them is
    /// impossible because the `svc` is taken with interrupts masked and the handler does the enqueue.
    pub fn wait_while(&self, condition: impl Fn() -> bool) {
        let saved = arch::irq_save();
        while condition() {
            // Safety: x0 carries our own queue; the handler dequeues nothing, only enqueues the caller and switches.
            unsafe { asm!("svc #1", inout("x0") self.0.get() as u64 => _, options(nostack)) };
        }
        arch::irq_restore(saved);
    }

    /// The longest-waiting thread becomes ready; its id is returned.
    pub fn wake_one(&self) -> Option<Tid> {
        // Safety (queue): IRQs are masked inside `with`.
        with(|core, _, _| core.wake_one(unsafe { &mut *self.0.get() }))
    }

    /// Park the calling *user* thread here from inside its system-call handler: its context (already rewound by the caller
    /// when the call must restart) is saved and another thread runs. `false` when the caller cannot block (idle).
    pub fn park_user(&self, frame: &mut Frame) -> bool {
        // Safety (queue): IRQs are masked inside `with`.
        with(|core, frames, _| match core.block_current(BOOT_CORE, unsafe { &mut *self.0.get() }) {
            Some((previous, next)) => {
                swap(core, frames, previous, next, frame);
                true
            }
            None => false,
        })
    }

    pub fn wake_all(&self) -> usize {
        with(|core, _, _| core.wake_all(unsafe { &mut *self.0.get() }))
    }
}

/// Mutual exclusion with direct hand-off in FIFO order (no barging, no starvation). Not usable from handlers.
pub struct KMutex {
    owner: Cell<Tid>,
    waiters: WaitList,
}

// Safety: all state is touched with IRQs masked on the only CPU.
unsafe impl Sync for KMutex {}

impl KMutex {
    pub const fn new() -> KMutex {
        KMutex { owner: Cell::new(NONE), waiters: WaitList::new() }
    }

    pub fn lock(&self) {
        let me = current();
        let saved = arch::irq_save();
        if self.owner.get() == me {
            crate::fatal_panic("mutex_relock"); // recursive locking would silently unbalance the next unlock
        }
        if self.owner.get() == NONE {
            self.owner.set(me);
        } else {
            // `unlock` hands the mutex to the longest waiter before waking it: waking up means owning.
            self.waiters.wait_while(|| self.owner.get() != me);
        }
        arch::irq_restore(saved);
    }

    pub fn unlock(&self) {
        let me = current();
        let saved = arch::irq_save();
        if self.owner.get() != me {
            crate::fatal_panic("mutex_unlock_by_non_owner");
        }
        self.owner.set(self.waiters.wake_one().unwrap_or(NONE));
        arch::irq_restore(saved);
    }

    pub fn owner(&self) -> Tid {
        self.owner.get()
    }
}

/// Counting semaphore with hand-off: a `post` that finds a waiter gives it the unit directly.
pub struct KSemaphore {
    count: Cell<usize>,
    waiters: WaitList,
}

// Safety: all state is touched with IRQs masked on the only CPU.
unsafe impl Sync for KSemaphore {}

impl KSemaphore {
    pub const fn new(initial: usize) -> KSemaphore {
        KSemaphore { count: Cell::new(initial), waiters: WaitList::new() }
    }

    pub fn wait(&self) {
        let saved = arch::irq_save();
        if self.count.get() > 0 {
            self.count.set(self.count.get() - 1);
        } else {
            // One `svc` and no loop: only `post` wakes us, and it has already given us the unit.
            // Safety: as in `wait_while`.
            unsafe { asm!("svc #1", inout("x0") self.waiters.0.get() as u64 => _, options(nostack)) };
        }
        arch::irq_restore(saved);
    }

    /// Units currently available (waiters are not counted: a unit handed to a waiter never shows here).
    pub fn count(&self) -> usize {
        self.count.get()
    }

    pub fn post(&self) {
        let saved = arch::irq_save();
        if self.waiters.wake_one().is_none() {
            self.count.set(self.count.get() + 1);
        }
        arch::irq_restore(saved);
    }
}

#[cfg(feature="desktop-session")]
pub(crate) fn exited(tid: Tid) -> bool {
    with(|core, _, _| core.exit_code(tid).is_some())
}

#[cfg(feature="desktop-session")]
pub(crate) fn register_service(service: crate::sched_core::Service) {
    with(|core,_,_| { core.register_service(service); });
}

#[cfg(feature="desktop-session")]
pub(crate) fn service_snapshot() -> [Option<(crate::sched_core::Service,u32,u8)>;MAX_THREADS] {
    use crate::sched_core::State;
    with(|core,_,_|core::array::from_fn(|i|{
        let (role,wakes)=core.service(i as Tid)?;
        let state=match core.state(i as Tid) {
            State::Ready=>crate::sysabi::TASK_READY,
            State::Running=>crate::sysabi::TASK_RUNNING,
            State::Blocked=>crate::sysabi::TASK_BLOCKED,
            State::Sleeping=>crate::sysabi::TASK_SLEEPING,
            _=>return None,
        };
        Some((role,wakes,state))
    }))
}
