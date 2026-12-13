//! Scheduler state machine: threads in a fixed table, one FIFO ready queue shared by every core, a sorted sleep list, wait
//! queues, one idle thread per core. The desktop can grant an input sleeper
//! one early dispatch between ordinary dispatches on its pinned core.
//!
//! Pure and allocation-free: threads are indices (`Tid`) and every list is intrusive through the table, so the
//! scheduler (which runs inside exception handlers) never allocates or frees. The glue (`sched.rs`) owns the
//! register frames and stacks; this module only decides *who runs next* and keeps every thread in exactly one place:
//! running on one core, the ready queue, one wait queue, the sleep list, or the zombie state.
//!
//! Several cores: every operation names the core `c` it runs on, and `current` is per core. Callers serialise the operations
//! (the kernel lock), so the model needs no atomics. A core takes the first ready thread it may run: a thread can be pinned
//! to one core (each idle thread to its own core; kernel threads to core 0 until lot 16d). Each thread also keeps the depth
//! of the kernel lock it held when it left the CPU; `switch_depth` exchanges it at every switch.
#![allow(dead_code)]

pub type Tid = u8;
pub const NONE: Tid = 0xff;
/// Slot 0 is the idle thread of core 0: always runnable, never queued, run only when nothing else is ready. The idle thread
/// of core `c ≥ 1` is slot `N − c` (`idle_of`): ordinary threads keep the slots `1..=N − C`, so their ids do not depend on
/// the number of cores.
pub const IDLE: Tid = 0;
/// A thread that any core may run.
pub const ANY_CORE: u8 = 0xff;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    Free,
    Ready,
    Running,
    Blocked,
    Sleeping,
    Zombie,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Runs in the kernel, so under the kernel lock: it starts at depth 1. Pinned to core 0 (lot 16c).
    Kernel,
    /// Starts at EL0, without the lock (depth 0). Any core may run it.
    User,
}

/// FIFO of blocked threads (head, tail), linked through `Slot::next`.
#[cfg(any(test,feature="desktop-session"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service { Input, Network }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WaitQueue {
    head: Tid,
    tail: Tid,
}

impl WaitQueue {
    pub const fn new() -> WaitQueue {
        WaitQueue { head: NONE, tail: NONE }
    }
    pub fn is_empty(&self) -> bool {
        self.head == NONE
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Slot {
    #[cfg(any(test,feature="desktop-session"))]
    service: Option<Service>,
    #[cfg(any(test,feature="desktop-session"))]
    wakes: u32,
    state: State,
    next: Tid,
    wake_at: u64,
    exit_code: i64,
    /// Threads waiting for this one to exit (at most one: a second joiner is refused).
    joiners: WaitQueue,
    /// Nobody will join this thread: its resources are reclaimed by `take_detached_zombie`.
    detached: bool,
    /// The only core allowed to run it, or `ANY_CORE`.
    pinned: u8,
    /// Its context is at EL0: it always resumes without the kernel lock.
    user: bool,
    /// Depth of the kernel lock the thread held when it left the CPU (what the core must hold again when it resumes).
    /// Meaningful only while the thread is off the CPU: the depth of a running thread is the core's.
    depth: u32,
}

const EMPTY: Slot =
    Slot {
        #[cfg(any(test,feature="desktop-session"))]
        service: None,
        #[cfg(any(test,feature="desktop-session"))]
        wakes: 0,
        state: State::Free, next: NONE, wake_at: 0, exit_code: 0, joiners: WaitQueue::new(), detached: false, pinned: ANY_CORE, user: false, depth: 0 };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// The target had exited. Its slot stays a zombie until `release`: the caller reclaims the stack first, in one
    /// critical section with the release, so the slot can never be reused while its stack is still being freed.
    Done(i64),
    /// The caller was blocked until the target exits; call again when resumed.
    Blocked(Tid, Tid),
    /// No such joinable thread (free slot, itself, an idle thread, or out of range).
    Invalid,
}

/// `N` thread slots, `C` cores.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Core<const N: usize, const C: usize> {
    #[cfg(any(test,feature="desktop-session"))]
    input_credit: bool,
    slots: [Slot; N],
    ready: WaitQueue,
    sleepers: Tid,
    current: [Tid; C],
}

impl<const N: usize, const C: usize> Core<N, C> {
    /// Every idle thread is `Ready` (outside every queue) and pinned to its core; no core runs anything yet.
    pub const fn new() -> Core<N, C> {
        assert!(C >= 1 && C < N && N <= NONE as usize);
        let mut slots = [EMPTY; N];
        let mut c = 0;
        while c < C {
            let idle = Self::idle_of(c) as usize;
            slots[idle].state = State::Ready;
            slots[idle].pinned = c as u8;
            c += 1;
        }
        Core {
            #[cfg(any(test,feature="desktop-session"))]
            input_credit: true,
            slots, ready: WaitQueue::new(), sleepers: NONE, current: [NONE; C] }
    }

    pub const fn idle_of(c: usize) -> Tid {
        if c == 0 { IDLE } else { (N - c) as Tid }
    }

    pub fn is_idle(tid: Tid) -> bool {
        tid == IDLE || (tid as usize > N - C && (tid as usize) < N)
    }

    pub fn current(&self, c: usize) -> Tid {
        self.current[c]
    }

    /// The core running `tid`, if any.
    pub fn core_of(&self, tid: Tid) -> Option<usize> {
        self.current.iter().position(|&t| t == tid && t != NONE)
    }

    pub fn state(&self, tid: Tid) -> State {
        self.slots.get(tid as usize).map_or(State::Free, |s| s.state)
    }

    pub fn is_user(&self, tid: Tid) -> bool {
        self.slots.get(tid as usize).is_some_and(|s| s.user && s.state != State::Free)
    }

    /// Earliest deadline of the sleep list.
    pub fn next_deadline(&self) -> Option<u64> {
        (self.sleepers != NONE).then(|| self.slots[self.sleepers as usize].wake_at)
    }

    pub fn depth(&self, tid: Tid) -> u32 {
        self.slots.get(tid as usize).map_or(0, |s| s.depth)
    }

    pub fn exit_code(&self, tid: Tid) -> Option<i64> {
        self.slots.get(tid as usize).filter(|s| s.state == State::Zombie).map(|s| s.exit_code)
    }

    pub fn ready_count(&self) -> usize {
        let mut count = 0;
        let mut at = self.ready.head;
        while at != NONE {
            count += 1;
            at = self.slots[at as usize].next;
        }
        count
    }

    pub fn live_threads(&self) -> usize {
        (0..N).filter(|&i| !Self::is_idle(i as Tid) && self.slots[i].state != State::Free).count()
    }

    fn free_slot(&self) -> Option<Tid> {
        (1..=N - C).find(|&i| self.slots[i].state == State::Free).map(|i| i as Tid)
    }

    fn eligible(&self, tid: Tid, c: usize) -> bool {
        let pinned = self.slots[tid as usize].pinned;
        pinned == ANY_CORE || pinned as usize == c
    }

    fn push(&mut self, queue: &mut WaitQueue, tid: Tid) {
        self.slots[tid as usize].next = NONE;
        if queue.tail == NONE {
            queue.head = tid;
        } else {
            self.slots[queue.tail as usize].next = tid;
        }
        queue.tail = tid;
    }

    fn pop(&mut self, queue: &mut WaitQueue) -> Option<Tid> {
        let tid = queue.head;
        if tid == NONE {
            return None;
        }
        queue.head = self.slots[tid as usize].next;
        if queue.head == NONE {
            queue.tail = NONE;
        }
        self.slots[tid as usize].next = NONE;
        Some(tid)
    }

    #[cfg(any(test,feature="desktop-session"))]
    pub fn register_service(&mut self,service:Service) -> bool {
        let tid = self.current[0];
        if tid==NONE || Self::is_idle(tid) || self.is_user(tid) || self.slots[tid as usize].pinned!=0 {
            return false;
        }
        self.slots[tid as usize].service=Some(service);
        true
    }

    #[cfg(any(test,feature="desktop-session"))]
    pub fn service(&self,tid:Tid)->Option<(Service,u32)>{
        let s=self.slots.get(tid as usize)?;
        Some((s.service?,s.wakes))
    }

    fn make_ready(&mut self, tid: Tid) {
        #[cfg(any(test,feature="desktop-session"))]
        {
            let slot=&mut self.slots[tid as usize];
            if slot.state==State::Sleeping && slot.service.is_some() {
                slot.wakes=slot.wakes.wrapping_add(1);
                // Never promote a yield, duplicate IRQ or ordinary time slice.
                if slot.service==Some(Service::Input) && self.input_credit && !self.ready.is_empty() {
                    slot.state=State::Ready;
                    slot.next=self.ready.head;
                    self.ready.head=tid;
                    self.input_credit=false;
                    return;
                }
            }
        }
        self.slots[tid as usize].state = State::Ready;
        let mut ready = self.ready;
        self.push(&mut ready, tid);
        self.ready = ready;
    }

    /// Unlink the first ready thread that core `c` may run (FIFO among the eligible ones).
    fn take_ready(&mut self, c: usize) -> Option<Tid> {
        let (mut before, mut at) = (NONE, self.ready.head);
        while at != NONE && !self.eligible(at, c) {
            before = at;
            at = self.slots[at as usize].next;
        }
        if at == NONE {
            return None;
        }
        let next = self.slots[at as usize].next;
        if before == NONE {
            self.ready.head = next;
        } else {
            self.slots[before as usize].next = next;
        }
        if self.ready.tail == at {
            self.ready.tail = before;
        }
        self.slots[at as usize].next = NONE;
        Some(at)
    }

    /// Is there a ready thread that core `c` may run? (Its idle thread checks this before waiting for an interrupt.)
    pub fn has_ready_for(&self, c: usize) -> bool {
        let mut at = self.ready.head;
        while at != NONE {
            if self.eligible(at, c) {
                return true;
            }
            at = self.slots[at as usize].next;
        }
        false
    }

    /// The context running now on core `c` (the boot context) becomes a kernel thread pinned to `c`, at lock depth 1 (it takes
    /// the kernel lock explicitly).
    pub fn adopt_current(&mut self, c: usize) -> Option<Tid> {
        if c >= C || self.current[c] != NONE {
            return None;
        }
        let tid = self.free_slot()?;
        self.slots[tid as usize] = Slot { state: State::Running, pinned: c as u8, depth: 1, ..EMPTY };
        self.current[c] = tid;
        Some(tid)
    }

    /// Core `c ≥ 1` comes up: it is already running its idle loop, so its idle thread is running.
    pub fn bring_up(&mut self, c: usize) -> Option<Tid> {
        let idle = Self::idle_of(c);
        if c == 0 || c >= C || self.current[c] != NONE || self.slots[idle as usize].state != State::Ready {
            return None;
        }
        self.slots[idle as usize].state = State::Running;
        self.current[c] = idle;
        Some(idle)
    }

    /// A new runnable thread at the back of the ready queue.
    pub fn spawn(&mut self, kind: Kind) -> Option<Tid> {
        let tid = self.free_slot()?;
        self.slots[tid as usize] = match kind {
            Kind::Kernel => Slot { pinned: 0, depth: 1, ..EMPTY },
            Kind::User => Slot { user: true, ..EMPTY },
        };
        self.make_ready(tid);
        Some(tid)
    }

    /// Choose and install the next thread of core `c`: the first ready thread it may run, else its own idle thread.
    fn schedule_next(&mut self, c: usize) -> Tid {
        let next = self.take_ready(c).unwrap_or(Self::idle_of(c));
        #[cfg(any(test,feature="desktop-session"))]
        if c==0 && !Self::is_idle(next) && self.slots[next as usize].service!=Some(Service::Input) {
            self.input_credit=true;
        }
        self.slots[next as usize].state = State::Running;
        self.current[c] = next;
        next
    }

    /// Core `c` has switched from `previous` to `next` (the result of a scheduling operation) while holding the kernel lock
    /// at depth `held`, the exception entry being handled included. Returns the depth to hold for `next`, entry included: the
    /// outgoing thread keeps `held − 1`. `None` (and nothing changes) for a caller bug: an entry without the lock, `next` not
    /// the thread now running on `c`, `previous` still running, or a thread that may not keep the lock off the CPU — a user
    /// thread (it resumes at EL0) or an idle thread (it takes the lock only with interrupts masked).
    pub fn switch_depth(&mut self, c: usize, previous: Tid, next: Tid, held: u32) -> Option<u32> {
        if held == 0 || c >= C || self.current[c] != next {
            return None;
        }
        if previous == next {
            return Some(held);
        }
        let outgoing = self.slots.get(previous as usize)?;
        let keeps_no_lock = outgoing.user || Self::is_idle(previous);
        if outgoing.state == State::Running || (keeps_no_lock && held != 1) {
            return None;
        }
        self.slots[previous as usize].depth = held - 1;
        Some(self.slots[next as usize].depth + 1)
    }

    /// Give up the CPU but stay runnable. Returns `(previous, next)`; equal when nothing else is ready, and `(NONE, NONE)`
    /// (nothing changes) on a core that runs nothing yet.
    pub fn yield_now(&mut self, c: usize) -> (Tid, Tid) {
        let prev = self.current[c];
        if prev == NONE {
            return (NONE, NONE);
        }
        if Self::is_idle(prev) {
            self.slots[prev as usize].state = State::Ready;
        } else {
            self.make_ready(prev);
        }
        (prev, self.schedule_next(c))
    }

    /// Block the current thread at the back of `queue` and run something else. An idle thread cannot block.
    pub fn block_current(&mut self, c: usize, queue: &mut WaitQueue) -> Option<(Tid, Tid)> {
        let prev = self.current[c];
        if Self::is_idle(prev) || prev == NONE {
            return None;
        }
        self.slots[prev as usize].state = State::Blocked;
        self.push(queue, prev);
        Some((prev, self.schedule_next(c)))
    }

    /// The longest-waiting thread of `queue` becomes ready.
    pub fn wake_one(&mut self, queue: &mut WaitQueue) -> Option<Tid> {
        let tid = self.pop(queue)?;
        self.make_ready(tid);
        Some(tid)
    }

    pub fn wake_all(&mut self, queue: &mut WaitQueue) -> usize {
        let mut count = 0;
        while self.wake_one(queue).is_some() {
            count += 1;
        }
        count
    }

    /// Sleep until `wake_at` (absolute tick count, compared modulo 2^64). Equal deadlines wake in arrival order.
    pub fn sleep_current(&mut self, c: usize, wake_at: u64) -> Option<(Tid, Tid)> {
        let prev = self.current[c];
        if Self::is_idle(prev) || prev == NONE {
            return None;
        }
        self.slots[prev as usize].state = State::Sleeping;
        self.slots[prev as usize].wake_at = wake_at;
        let mut before = NONE;
        let mut at = self.sleepers;
        // Stop before the first sleeper whose deadline is strictly later.
        while at != NONE && (self.slots[at as usize].wake_at.wrapping_sub(wake_at) as i64) <= 0 {
            before = at;
            at = self.slots[at as usize].next;
        }
        self.slots[prev as usize].next = at;
        if before == NONE {
            self.sleepers = prev;
        } else {
            self.slots[before as usize].next = prev;
        }
        Some((prev, self.schedule_next(c)))
    }

    /// Make a sleeping thread ready now (it is taken out of the sleepers list). `false` when it is not sleeping.
    pub fn wake_sleeper(&mut self, tid: Tid) -> bool {
        if tid as usize >= N || self.slots[tid as usize].state != State::Sleeping {
            return false;
        }
        let mut before = NONE;
        let mut at = self.sleepers;
        while at != NONE && at != tid {
            before = at;
            at = self.slots[at as usize].next;
        }
        if at != tid {
            return false;
        }
        let next = self.slots[tid as usize].next;
        if before == NONE {
            self.sleepers = next;
        } else {
            self.slots[before as usize].next = next;
        }
        self.slots[tid as usize].next = NONE;
        self.make_ready(tid);
        true
    }

    /// An external interrupt makes its sleeper ready immediately. Only idle gives up its current quantum.
    pub fn wake_sleeper_from_irq(&mut self, c: usize, tid: Tid) -> Option<(Tid, Tid)> {
        if self.wake_sleeper(tid) && Self::is_idle(self.current[c]) && self.has_ready_for(c) {
            Some(self.yield_now(c))
        } else {
            None
        }
    }

    /// Timer tick of core `c` at tick count `now`: due sleepers become ready (any core's tick drains the one list). Returns
    /// true when the thread running on `c` should be replaced (a thread that `c` may run is ready: each tick is one quantum).
    pub fn tick(&mut self, c: usize, now: u64) -> bool {
        while self.sleepers != NONE && (now.wrapping_sub(self.slots[self.sleepers as usize].wake_at) as i64) >= 0 {
            let tid = self.sleepers;
            self.sleepers = self.slots[tid as usize].next;
            self.slots[tid as usize].next = NONE;
            self.make_ready(tid);
        }
        self.has_ready_for(c)
    }

    /// The current thread of core `c` exits with `code`: it becomes a zombie, its joiners wake, another thread runs.
    pub fn exit_current(&mut self, c: usize, code: i64) -> Option<(Tid, Tid)> {
        let prev = self.current[c];
        if Self::is_idle(prev) || prev == NONE {
            return None;
        }
        self.slots[prev as usize].state = State::Zombie;
        self.slots[prev as usize].exit_code = code;
        let mut joiners = self.slots[prev as usize].joiners;
        self.wake_all(&mut joiners);
        self.slots[prev as usize].joiners = joiners;
        Some((prev, self.schedule_next(c)))
    }

    /// Mark a thread as detached (nobody will join it). A zombie detached later is picked up by the reaper.
    pub fn set_detached(&mut self, tid: Tid) -> bool {
        match self.slots.get_mut(tid as usize) {
            Some(slot) if slot.state != State::Free && !Self::is_idle(tid) => {
                slot.detached = true;
                true
            }
            _ => false,
        }
    }

    /// A detached zombie waiting for its resources to be reclaimed (the caller then calls `release`).
    pub fn take_detached_zombie(&self) -> Option<Tid> {
        (1..=N - C).find(|&i| self.slots[i].state == State::Zombie && self.slots[i].detached).map(|i| i as Tid)
    }

    /// Free a zombie's slot. `false` when it is not a zombie (already released: a stale or duplicate join).
    pub fn release(&mut self, tid: Tid) -> bool {
        match self.slots.get(tid as usize) {
            Some(slot) if slot.state == State::Zombie && !Self::is_idle(tid) => {
                self.slots[tid as usize] = EMPTY;
                true
            }
            _ => false,
        }
    }

    /// Make every sleeping thread ready (used when the tick stops: nobody must sleep forever).
    pub fn wake_all_sleepers(&mut self) -> usize {
        let mut count = 0;
        while self.sleepers != NONE {
            let tid = self.sleepers;
            self.sleepers = self.slots[tid as usize].next;
            self.slots[tid as usize].next = NONE;
            self.make_ready(tid);
            count += 1;
        }
        count
    }

    pub fn sleeping_count(&self) -> usize {
        self.slots.iter().filter(|s| s.state == State::Sleeping).count()
    }

    /// Collect an exited thread, or wait for it. One joiner per thread: a second one is refused (`Invalid`).
    pub fn join(&mut self, c: usize, target: Tid) -> Join {
        let me = self.current[c];
        let invalid = target as usize >= N || Self::is_idle(target) || target == me || self.slots[target as usize].state == State::Free;
        if invalid {
            return Join::Invalid;
        }
        if self.slots[target as usize].detached {
            return Join::Invalid;
        }
        if self.slots[target as usize].state == State::Zombie {
            return Join::Done(self.slots[target as usize].exit_code);
        }
        if Self::is_idle(me) || me == NONE || !self.slots[target as usize].joiners.is_empty() {
            return Join::Invalid;
        }
        let mut joiners = self.slots[target as usize].joiners;
        let switched = self.block_current(c, &mut joiners);
        self.slots[target as usize].joiners = joiners;
        match switched {
            Some((prev, next)) => Join::Blocked(prev, next),
            None => Join::Invalid,
        }
    }

    /// Every non-free slot is in exactly one place, every queue is acyclic and consistent, each running thread runs on exactly
    /// one core that may run it. Used by tests.
    pub fn check_invariants(&self, queues: &[&WaitQueue]) -> Result<(), &'static str> {
        let mut seen = [0u8; N];
        let walk = |head: Tid, tail: Tid, expected: State, name: &'static str, seen: &mut [u8; N]| -> Result<(), &'static str> {
            let (mut at, mut last, mut steps) = (head, NONE, 0);
            while at != NONE {
                steps += 1;
                if steps > N {
                    return Err("cycle in a list");
                }
                if self.slots[at as usize].state != expected {
                    return Err(name);
                }
                seen[at as usize] += 1;
                last = at;
                at = self.slots[at as usize].next;
            }
            if last != tail {
                return Err("tail does not match the last element");
            }
            Ok(())
        };
        walk(self.ready.head, self.ready.tail, State::Ready, "ready list holds a non-ready thread", &mut seen)?;
        walk(self.sleepers, self.last_sleeper(), State::Sleeping, "sleep list holds a non-sleeping thread", &mut seen)?;
        for queue in queues {
            walk(queue.head, queue.tail, State::Blocked, "wait queue holds a non-blocked thread", &mut seen)?;
        }
        for slot in self.slots.iter().filter(|s| s.state != State::Free) {
            walk(slot.joiners.head, slot.joiners.tail, State::Blocked, "a joiner is not blocked", &mut seen)?;
        }
        let mut running_on = [0u8; N];
        for (c, &tid) in self.current.iter().enumerate() {
            if tid == NONE {
                continue;
            }
            if tid as usize >= N {
                return Err("a core runs an out-of-range thread");
            }
            running_on[tid as usize] += 1;
            if self.slots[tid as usize].state != State::Running {
                return Err("the current thread is not running");
            }
            if !self.eligible(tid, c) {
                return Err("a core runs a thread pinned to another core");
            }
        }
        for (tid, slot) in self.slots.iter().enumerate() {
            let queued = seen[tid];
            let idle = Self::is_idle(tid as Tid);
            if idle && !matches!(slot.state, State::Ready | State::Running) {
                return Err("an idle thread is neither ready nor running");
            }
            if idle && slot.pinned as usize != (0..C).find(|&c| Self::idle_of(c) == tid as Tid).unwrap_or(usize::MAX) {
                return Err("an idle thread is not pinned to its own core");
            }
            if slot.state != State::Free && slot.pinned != ANY_CORE && slot.pinned as usize >= C {
                return Err("a thread is pinned to a core that does not exist");
            }
            if slot.state != State::Free && !idle && !slot.user && slot.pinned == ANY_CORE {
                return Err("a kernel thread is not pinned (lot 16c)");
            }
            let off_cpu = matches!(slot.state, State::Ready | State::Blocked | State::Sleeping);
            if off_cpu && (slot.user || idle) && slot.depth != 0 {
                return Err("a user or idle thread left the CPU holding the kernel lock");
            }
            if off_cpu && !slot.user && !idle && slot.depth == 0 {
                return Err("a kernel thread left the CPU without the kernel lock");
            }
            match slot.state {
                State::Free | State::Zombie if queued != 0 => return Err("free or zombie thread is queued"),
                State::Running if queued != 0 || running_on[tid] != 1 => return Err("running thread is queued or not current on exactly one core"),
                State::Ready if !idle && queued != 1 => return Err("ready thread is not in the ready queue exactly once"),
                State::Ready if idle && queued != 0 => return Err("idle thread is queued"),
                State::Sleeping if queued != 1 => return Err("sleeper is not in the sleep list exactly once"),
                State::Blocked if queued != 1 => return Err("blocked thread is not in exactly one wait queue"),
                _ => {}
            }
        }
        // Sleepers are sorted by deadline.
        let mut at = self.sleepers;
        while at != NONE {
            let next = self.slots[at as usize].next;
            if next != NONE && (self.slots[next as usize].wake_at.wrapping_sub(self.slots[at as usize].wake_at) as i64) < 0 {
                return Err("sleep list is not sorted");
            }
            at = next;
        }
        Ok(())
    }

    fn last_sleeper(&self) -> Tid {
        let mut at = self.sleepers;
        let mut last = NONE;
        while at != NONE {
            last = at;
            at = self.slots[at as usize].next;
        }
        last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_wakeup_precedes_backlog_without_starving_normal_work() {
        let mut core:Core<8,1>=Core::new();
        let boot=core.adopt_current(0).unwrap();
        let input=core.spawn(Kind::Kernel).unwrap();
        let a=core.spawn(Kind::User).unwrap();
        let b=core.spawn(Kind::User).unwrap();
        assert_eq!(core.yield_now(0),(boot,input));
        assert!(core.register_service(Service::Input));
        assert_eq!(core.sleep_current(0,9),Some((input,a)));
        assert!(!core.register_service(Service::Input));
        assert_eq!(core.wake_sleeper_from_irq(0,input),None);
        assert!(!core.wake_sleeper(input));
        assert_eq!(core.yield_now(0),(a,input));
        assert_eq!(core.sleep_current(0,10),Some((input,b)));
        assert!(core.tick(0,10));
        assert_eq!(core.yield_now(0),(b,input));
        assert_eq!(core.yield_now(0),(input,boot));
        assert_eq!(core.yield_now(0),(boot,a));
        assert_eq!(core.service(input),Some((Service::Input,2)));
        core.check_invariants(&[]).unwrap();
    }

    #[test]
    fn round_robin_order_idle_and_alone() {
        let mut core: Core<8, 1> = Core::new();
        let boot = core.adopt_current(0).unwrap();
        let (a, b) = (core.spawn(Kind::Kernel).unwrap(), core.spawn(Kind::Kernel).unwrap());
        assert_eq!((boot, a, b), (1, 2, 3));
        assert_eq!(core.yield_now(0), (1, 2));
        assert_eq!(core.yield_now(0), (2, 3));
        assert_eq!(core.yield_now(0), (3, 1));
        assert_eq!(core.yield_now(0), (1, 2), "strict FIFO rotation");
        core.check_invariants(&[]).unwrap();
        // Alone: yielding keeps running the same thread, idle is never picked while someone is ready.
        let mut alone: Core<4, 1> = Core::new();
        let only = alone.adopt_current(0).unwrap();
        assert_eq!(alone.yield_now(0), (only, only));
        // Nobody ready after the last thread blocks: idle runs.
        let mut q = WaitQueue::new();
        assert_eq!(alone.block_current(0, &mut q), Some((only, IDLE)));
        assert_eq!(alone.current(0), IDLE);
        assert_eq!(alone.block_current(0, &mut q), None, "idle cannot block");
        assert_eq!(alone.wake_one(&mut q), Some(only));
        assert!(alone.tick(0, 0), "a ready thread preempts idle at the next tick");
        assert_eq!(alone.yield_now(0), (IDLE, only));
        alone.check_invariants(&[&q]).unwrap();
    }

    #[test]
    fn irq_wakes_a_sleeper_and_only_reschedules_idle() {
        let mut core: Core<8, 1> = Core::new();
        let netd = core.adopt_current(0).unwrap();
        let user = core.spawn(Kind::User).unwrap();
        assert_eq!(core.sleep_current(0, 20), Some((netd, user)));
        assert_eq!(core.wake_sleeper_from_irq(0, netd), None);
        assert_eq!(core.current(0), user);
        assert_eq!(core.sleeping_count(), 0);
        assert_eq!(core.wake_sleeper_from_irq(0, netd), None, "duplicate IRQ");
        assert_eq!(core.ready_count(), 1);

        assert_eq!(core.sleep_current(0, 10), Some((user, netd)));
        assert_eq!(core.sleep_current(0, 20), Some((netd, IDLE)));
        assert_eq!(core.wake_sleeper_from_irq(0, netd), Some((IDLE, netd)));
        assert_eq!(core.switch_depth(0, IDLE, netd, 1), Some(2));
        assert!(!core.tick(0, 9));
        assert!(core.tick(0, 10), "the unrelated sleeper keeps its deadline");
        assert_eq!(core.yield_now(0), (netd, user));
        core.check_invariants(&[]).unwrap();
    }

    #[test]
    fn wait_queues_are_fifo_and_wake_all_wakes_everyone() {
        let mut core: Core<8, 1> = Core::new();
        core.adopt_current(0).unwrap();
        let ids: Vec<Tid> = (0..4).map(|_| core.spawn(Kind::Kernel).unwrap()).collect();
        let mut q = WaitQueue::new();
        // 1 blocks, then 2, 3, 4 each run and block in arrival order.
        let mut order = vec![];
        for _ in 0..5 {
            let (prev, _) = core.block_current(0, &mut q).unwrap();
            order.push(prev);
        }
        assert_eq!(order, vec![1, ids[0], ids[1], ids[2], ids[3]]);
        assert_eq!(core.current(0), IDLE);
        core.check_invariants(&[&q]).unwrap();
        assert_eq!(core.wake_one(&mut q), Some(1));
        assert_eq!(core.wake_one(&mut q), Some(ids[0]));
        assert_eq!(core.wake_all(&mut q), 3);
        assert!(q.is_empty() && core.wake_one(&mut q).is_none());
        assert_eq!(core.ready_count(), 5);
        core.check_invariants(&[&q]).unwrap();
    }

    #[test]
    fn sleepers_wake_in_deadline_order_and_never_early() {
        let mut core: Core<8, 1> = Core::new();
        core.adopt_current(0).unwrap();
        let ids: Vec<Tid> = (0..3).map(|_| core.spawn(Kind::Kernel).unwrap()).collect();
        assert_eq!(core.sleep_current(0, 30).unwrap().0, 1);
        assert_eq!(core.sleep_current(0, 10).unwrap().0, ids[0]);
        assert_eq!(core.sleep_current(0, 10).unwrap().0, ids[1], "equal deadlines keep arrival order");
        assert_eq!(core.sleep_current(0, 20).unwrap().0, ids[2]);
        assert_eq!(core.current(0), IDLE);
        core.check_invariants(&[]).unwrap();
        assert!(!core.tick(0, 9), "nobody due before tick 10");
        assert!(core.tick(0, 10));
        assert_eq!(core.ready_count(), 2);
        assert_eq!(core.yield_now(0), (IDLE, ids[0]));
        assert_eq!(core.yield_now(0), (ids[0], ids[1]));
        assert!(core.tick(0, 25) && core.ready_count() >= 2);
        core.tick(0, 30);
        assert_eq!(core.live_threads(), 4);
        core.check_invariants(&[]).unwrap();
        // Deadlines are compared modulo 2^64: a wrapped counter still orders correctly.
        let mut wrap: Core<4, 1> = Core::new();
        wrap.adopt_current(0).unwrap();
        let w = wrap.spawn(Kind::Kernel).unwrap();
        wrap.sleep_current(0, u64::MAX - 1).unwrap();
        wrap.sleep_current(0, 3).unwrap();
        assert!(!wrap.tick(0, u64::MAX - 2));
        assert!(wrap.tick(0, u64::MAX));
        assert_eq!(wrap.ready_count(), 1);
        assert!(wrap.tick(0, 3) && wrap.ready_count() == 2);
        let _ = w;
    }

    #[test]
    fn exit_join_and_slot_reuse() {
        let mut core: Core<4, 1> = Core::new();
        let boot = core.adopt_current(0).unwrap();
        let a = core.spawn(Kind::Kernel).unwrap();
        assert_eq!(core.join(0, boot), Join::Invalid, "a thread cannot join itself");
        assert_eq!(core.join(0, IDLE), Join::Invalid);
        assert_eq!(core.join(0, 3), Join::Invalid, "free slot");
        assert_eq!(core.join(0, 200), Join::Invalid);
        // boot joins `a` before it exited: blocked; `a` runs and exits: boot is ready again.
        assert_eq!(core.join(0, a), Join::Blocked(boot, a));
        assert_eq!(core.exit_current(0, 42), Some((a, boot)), "the joiner is woken and runs next");
        assert_eq!(core.exit_code(a), Some(42));
        assert_eq!(core.join(0, a), Join::Done(42));
        assert_eq!(core.state(a), State::Zombie, "the slot is only freed by `release`, after the stack is reclaimed");
        assert!(core.release(a) && !core.release(a), "release is single-shot");
        assert_eq!(core.state(a), State::Free);
        assert_eq!(core.join(0, a), Join::Invalid, "joined once only");
        let b = core.spawn(Kind::Kernel).unwrap();
        assert_eq!(b, a, "the slot is reused once released");
        core.check_invariants(&[]).unwrap();
        // Exiting with nobody waiting leaves a zombie that a later join collects immediately.
        assert_eq!(core.yield_now(0).1, b);
        assert_eq!(core.exit_current(0, -7).map(|x| x.0), Some(b));
        assert_eq!(core.join(0, b), Join::Done(-7));
        assert!(core.release(b));
        assert_eq!(core.exit_current(0, 0).map(|x| x.1), Some(IDLE), "the last thread exits: idle runs");
        assert_eq!(core.exit_current(0, 0), None, "idle never exits");
    }

    #[test]
    fn a_second_joiner_is_refused_and_detached_zombies_are_reaped() {
        let mut core: Core<6, 1> = Core::new();
        let boot = core.adopt_current(0).unwrap();
        let (target, other) = (core.spawn(Kind::Kernel).unwrap(), core.spawn(Kind::Kernel).unwrap());
        assert_eq!(core.join(0, target), Join::Blocked(boot, target));
        assert_eq!(core.state(boot), State::Blocked);
        assert_eq!(core.yield_now(0), (target, other));
        assert_eq!(core.join(0, target), Join::Invalid, "only one joiner per thread");
        // detached threads cannot be joined; once they exit the reaper finds them
        assert!(core.set_detached(other) && !core.set_detached(IDLE) && !core.set_detached(5));
        assert_eq!(core.join(0, other), Join::Invalid);
        assert_eq!(core.take_detached_zombie(), None);
        let (prev, _) = core.exit_current(0, 9).unwrap();
        assert_eq!(prev, other);
        assert_eq!(core.take_detached_zombie(), Some(other));
        assert!(core.release(other) && core.take_detached_zombie().is_none());
        // sleepers can all be released at once
        let mut sl: Core<5, 1> = Core::new();
        sl.adopt_current(0).unwrap();
        let t = sl.spawn(Kind::Kernel).unwrap();
        sl.sleep_current(0, 100).unwrap();
        sl.sleep_current(0, 200).unwrap();
        assert_eq!(sl.sleeping_count(), 2);
        assert_eq!(sl.wake_all_sleepers(), 2);
        assert_eq!((sl.sleeping_count(), sl.ready_count()), (0, 2));
        let _ = t;
        sl.check_invariants(&[]).unwrap();
    }

    #[test]
    fn table_exhaustion_is_reported() {
        let mut core: Core<4, 1> = Core::new();
        core.adopt_current(0).unwrap();
        assert!(core.spawn(Kind::Kernel).is_some() && core.spawn(Kind::Kernel).is_some());
        assert!(core.spawn(Kind::Kernel).is_none() && core.adopt_current(0).is_none());
    }

    /// Random operations against a straightforward model of who is where.
    #[test]
    fn fuzz_invariants_and_fifo_against_a_model() {
        let mut state = 0xfeed_face_cafe_beefu64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..20 {
            let mut core: Core<12, 1> = Core::new();
            core.adopt_current(0).unwrap();
            let mut queues = [WaitQueue::new(), WaitQueue::new()];
            let mut model_ready: Vec<Tid> = vec![];
            let mut model_q: [Vec<Tid>; 2] = [vec![], vec![]];
            let mut now = 0u64;
            for _ in 0..3000 {
                let current = core.current(0);
                match next() % 9 {
                    0 => {
                        if let Some(t) = core.spawn(Kind::Kernel) {
                            model_ready.push(t);
                        }
                    }
                    1 => {
                        let (prev, nxt) = core.yield_now(0);
                        if prev != IDLE {
                            model_ready.push(prev);
                        }
                        let expected = if model_ready.is_empty() { IDLE } else { model_ready.remove(0) };
                        assert_eq!(nxt, expected, "FIFO ready queue");
                    }
                    2 | 3 => {
                        let i = (next() % 2) as usize;
                        let result = core.block_current(0, &mut queues[i]);
                        if current == IDLE {
                            assert!(result.is_none());
                        } else {
                            model_q[i].push(current);
                            let expected = if model_ready.is_empty() { IDLE } else { model_ready.remove(0) };
                            assert_eq!(result.unwrap().1, expected);
                        }
                    }
                    4 | 5 => {
                        let i = (next() % 2) as usize;
                        let woken = core.wake_one(&mut queues[i]);
                        if model_q[i].is_empty() {
                            assert!(woken.is_none());
                        } else {
                            let expected = model_q[i].remove(0);
                            assert_eq!(woken, Some(expected), "FIFO wait queue");
                            model_ready.push(expected);
                        }
                    }
                    6 => {
                        now += next() % 3;
                        core.tick(0, now);
                        // sleepers are not modelled here (separate test): none exist
                    }
                    7 => {
                        if current != IDLE {
                            if let Some((_, nxt)) = core.exit_current(0, 1) {
                                let expected = if model_ready.is_empty() { IDLE } else { model_ready.remove(0) };
                                assert_eq!(nxt, expected);
                                // collect the zombie right away so the slot returns to the pool
                                assert_eq!(core.join(0, current), Join::Done(1));
                                assert!(core.release(current));
                            }
                        }
                    }
                    _ => {
                        let i = (next() % 2) as usize;
                        let all = core.wake_all(&mut queues[i]);
                        assert_eq!(all, model_q[i].len());
                        model_ready.extend(model_q[i].drain(..));
                    }
                }
                core.check_invariants(&[&queues[0], &queues[1]]).unwrap();
                assert_eq!(core.ready_count(), model_ready.len());
            }
        }
    }

    #[test]
    fn a_sleeper_can_be_woken_early_from_anywhere_in_the_list() {
        let mut core = Core::<8, 1>::new();
        let main = core.adopt_current(0).unwrap();
        let tids: Vec<Tid> = (0..4).map(|_| core.spawn(Kind::Kernel).unwrap()).collect();
        // each thread runs in turn and goes to sleep with deadlines 10, 20, 30, 40
        for (i, &tid) in tids.iter().enumerate() {
            while core.current(0) != tid {
                core.yield_now(0);
            }
            core.sleep_current(0, 10 * (i as u64 + 1));
        }
        let _ = main;
        assert_eq!(core.sleeping_count(), 4);
        // wake the middle one, then the first, then the last: the others keep their order and deadlines
        assert!(core.wake_sleeper(tids[2]));
        assert!(core.wake_sleeper(tids[0]));
        assert!(!core.wake_sleeper(tids[0]), "already awake");
        assert!(!core.wake_sleeper(7), "never created");
        assert!(!core.wake_sleeper(200), "out of range");
        assert_eq!(core.sleeping_count(), 2);
        assert!(core.wake_sleeper(tids[3]));
        assert_eq!(core.sleeping_count(), 1);
        // the remaining sleeper still wakes at its own deadline
        assert!(!core.tick(0, 19) || core.sleeping_count() == 1);
        core.tick(0, 20);
        assert_eq!(core.sleeping_count(), 0);
        assert!(core.check_invariants(&[]).is_ok());
    }

    #[test]
    fn idle_ids_are_fixed_and_ordinary_ids_do_not_depend_on_the_core_count() {
        type One = Core<8, 1>;
        type Four = Core<8, 4>;
        assert_eq!((0..4).map(Four::idle_of).collect::<Vec<_>>(), vec![0, 7, 6, 5]);
        assert!(Four::is_idle(5) && !Four::is_idle(4) && !One::is_idle(7) && One::is_idle(0));
        let (mut one, mut four) = (One::new(), Four::new());
        assert_eq!(one.adopt_current(0), Some(1));
        assert_eq!(four.adopt_current(0), Some(1), "the boot thread keeps id 1 whatever the number of cores");
        assert_eq!((one.spawn(Kind::User), four.spawn(Kind::User)), (Some(2), Some(2)));
        assert_eq!((four.spawn(Kind::User), four.spawn(Kind::User)), (Some(3), Some(4)));
        assert_eq!(four.spawn(Kind::User), None, "the idle slots are never handed out");
        assert_eq!(four.bring_up(1), Some(7));
        assert_eq!(four.bring_up(1), None, "a core comes up once");
        assert_eq!(four.bring_up(0), None, "core 0 adopts the boot context instead");
        assert_eq!((four.current(1), four.core_of(7), four.core_of(1), four.core_of(2)), (7, Some(1), Some(0), None));
        assert_eq!(four.join(0, 7), Join::Invalid, "an idle thread cannot be joined");
        assert!(!four.set_detached(7) && !four.release(7));
        assert_eq!(four.live_threads(), 4);
        four.check_invariants(&[]).unwrap();
        one.check_invariants(&[]).unwrap();
    }

    #[test]
    fn pinned_threads_stay_on_their_core_and_user_threads_migrate() {
        let mut core: Core<10, 2> = Core::new();
        let boot = core.adopt_current(0).unwrap();
        let idle1 = core.bring_up(1).unwrap();
        let k = core.spawn(Kind::Kernel).unwrap();
        let (u1, u2) = (core.spawn(Kind::User).unwrap(), core.spawn(Kind::User).unwrap());
        // ready: k u1 u2. Core 1 skips the kernel thread; core 0 takes it.
        let mut q = WaitQueue::new();
        assert_eq!(core.sleep_current(1, 5), None, "the idle thread of core 1 never sleeps");
        assert_eq!(core.exit_current(1, 0), None, "nor exits");
        assert_eq!(core.block_current(1, &mut q), None, "nor blocks");
        assert_eq!(core.yield_now(1), (idle1, u1));
        assert_eq!(core.bring_up(1), None, "a core that runs a thread is up");
        assert_eq!(core.yield_now(0), (boot, k));
        assert_eq!(core.yield_now(1), (u1, u2)); // ready: boot u1
        assert_eq!(core.yield_now(1), (u2, u1), "boot is ahead but pinned to core 0"); // ready: boot u2
        assert_eq!(core.yield_now(0), (k, boot)); // ready: u2 k
        assert_eq!(core.yield_now(0), (boot, u2), "u2 ran on core 1, now on core 0");
        assert_eq!(core.core_of(u2), Some(0));
        core.check_invariants(&[]).unwrap();
        // ready: k boot. Nothing there for core 1: it keeps its thread, then falls back to its own idle thread.
        assert!(!core.tick(1, 0));
        assert_eq!(core.yield_now(1), (u1, u1));
        assert_eq!(core.block_current(1, &mut q), Some((u1, idle1)), "core 1 runs its own idle thread, never idle 0");
        assert!(core.tick(0, 0) && !core.has_ready_for(1));
        // The eligible thread is the tail of the queue: the tail moves back to the previous element.
        assert_eq!(core.wake_one(&mut q), Some(u1)); // ready: k boot u1
        assert_eq!(core.yield_now(1), (idle1, u1));
        core.check_invariants(&[&q]).unwrap();
        let fresh = core.spawn(Kind::User).unwrap();
        core.check_invariants(&[&q]).unwrap();
        assert_eq!(core.yield_now(1), (u1, fresh)); // ready was: k boot fresh u1
        assert_eq!(core.yield_now(0), (u2, k));
        core.check_invariants(&[&q]).unwrap();
    }

    #[test]
    fn the_lock_depth_follows_each_thread_across_switches() {
        let mut core: Core<7, 2> = Core::new();
        let boot = core.adopt_current(0).unwrap();
        let idle1 = core.bring_up(1).unwrap();
        let (k, u) = (core.spawn(Kind::Kernel).unwrap(), core.spawn(Kind::User).unwrap());
        assert_eq!((core.depth(k), core.depth(u)), (1, 0), "kernel threads start under the lock, user threads without it");
        assert!(core.is_user(u) && !core.is_user(k) && !core.is_user(boot));
        // boot is in a nested section (depth 2) when the tick fires: 3 with the entry
        assert_eq!(core.yield_now(0), (boot, k));
        assert_eq!(core.switch_depth(0, boot, k, 3), Some(2), "k resumes at 1, plus the entry");
        assert_eq!(core.depth(boot), 2);
        assert_eq!(core.yield_now(0), (k, u));
        assert_eq!(core.switch_depth(0, k, u, 2), Some(1), "towards EL0 only the entry is held: the eret releases it");
        assert_eq!(core.yield_now(0), (u, boot));
        assert_eq!(core.switch_depth(0, u, boot, 2), None, "a user thread cannot leave the CPU holding the lock");
        assert_eq!(core.depth(u), 0, "and the refusal changes nothing");
        assert_eq!(core.switch_depth(0, u, boot, 1), Some(3), "boot gets its nested depth back");
        assert_eq!(core.switch_depth(0, boot, boot, 3), Some(3), "no switch, no change");
        assert_eq!(core.switch_depth(0, k, boot, 0), None, "an entry that does not hold the lock is refused");
        assert_eq!(core.switch_depth(0, k, u, 2), None, "u is not what core 0 runs now");
        assert_eq!(core.switch_depth(0, idle1, boot, 2), None, "idle1 is still running on core 1");
        assert_eq!(core.switch_depth(2, k, boot, 2), None, "no such core");
        assert_eq!(core.yield_now(1), (idle1, u));
        assert_eq!(core.switch_depth(1, idle1, u, 2), None, "an idle thread never leaves holding the lock");
        assert_eq!(core.switch_depth(1, idle1, u, 1), Some(1));
        core.check_invariants(&[]).unwrap();
        // a core that runs nothing yet neither yields nor switches
        let mut down: Core<7, 2> = Core::new();
        down.adopt_current(0).unwrap();
        assert_eq!(down.yield_now(1), (NONE, NONE));
        assert_eq!(down.core_of(NONE), None, "a core that is down runs nothing");
        assert_eq!((down.adopt_current(2), down.bring_up(2)), (None, None), "no such core");
        down.check_invariants(&[]).unwrap();
    }

    /// Every interleaving on 2 cores, explored to a fixed point (time is capped so the state space is finite), with the
    /// kernel lock simulated: a core enters the kernel only when the lock is free or already its own, the depth is exchanged
    /// by `switch_depth` at each switch, and a ghost table records the depth each thread left with. In every reachable state:
    /// the scheduler invariants hold, a core holds the lock exactly while it runs a kernel thread, each resumed context finds
    /// the depth it left with, no due sleeper survives a tick (whichever core takes it), and a core that switches to its idle
    /// thread had nothing it could run.
    #[test]
    fn exhaustive_two_cores_with_the_kernel_lock() {
        use std::collections::HashSet;
        use std::hash::{DefaultHasher, Hash, Hasher};
        const N: usize = 6;
        const FREE: u8 = 0xff;
        const TIME_CAP: u64 = 2;
        const MAX_STATES: usize = 4_000_000;
        type Model = Core<N, 2>;
        #[derive(Clone, PartialEq, Eq, Hash)]
        struct World {
            core: Model,
            queue: WaitQueue,
            owner: u8,
            held: [u32; 2],
            ghost: [u32; N],
            kernel: [bool; N],
            last_core: [u8; N],
            now: u64,
        }
        #[derive(Clone, Copy, Debug)]
        enum Op {
            Tick,
            Yield,
            Block,
            Wake,
            Sleep,
            WakeSleeper,
            Exit,
            Join,
            SpawnUser,
            SpawnKernel,
            Nest,
            Unnest,
            IdleReap,
            BringUp,
        }
        const OPS: [Op; 14] = [
            Op::Tick,
            Op::Yield,
            Op::Block,
            Op::Wake,
            Op::Sleep,
            Op::WakeSleeper,
            Op::Exit,
            Op::Join,
            Op::SpawnUser,
            Op::SpawnKernel,
            Op::Nest,
            Op::Unnest,
            Op::IdleReap,
            Op::BringUp,
        ];
        #[derive(Default, Debug)]
        struct Seen {
            contended: bool,
            migrated: bool,
            nested_switch: bool,
            reaped: bool,
            both_cores_at_el0: bool,
            joined_while_blocked: bool,
            woken_by_core_1_tick: bool,
            late_bring_up_with_work: bool,
        }
        fn check(w: &World, seen: &mut Seen) -> Result<(), String> {
            w.core.check_invariants(&[&w.queue])?;
            for c in 0..2 {
                let cur = w.core.current(c);
                let kernel = cur != NONE && !Model::is_idle(cur) && w.kernel[cur as usize];
                if kernel != (w.held[c] > 0) || (w.owner == c as u8) != (w.held[c] > 0) {
                    return Err(format!("core {c} runs {cur} (kernel {kernel}) holding depth {} (owner {})", w.held[c], w.owner));
                }
            }
            let at_el0 = |c: usize| {
                let t = w.core.current(c);
                t != NONE && !Model::is_idle(t) && !w.kernel[t as usize]
            };
            seen.both_cores_at_el0 |= at_el0(0) && at_el0(1);
            Ok(())
        }
        fn step(w: &World, c: usize, op: Op, seen: &mut Seen) -> Result<Option<World>, String> {
            let mut w = w.clone();
            let me = c as u8;
            let cur = w.core.current(c);
            if cur == NONE {
                // only a core that is down can come up (core 1, while its idle loop starts)
                if !matches!(op, Op::BringUp) {
                    return Ok(None);
                }
                seen.late_bring_up_with_work |= w.core.ready_count() > 0;
                w.core.bring_up(c).ok_or("bring_up refused a core that is down")?;
                check(&w, seen)?;
                return Ok(Some(w));
            }
            let idle = Model::is_idle(cur);
            let kernel = !idle && w.kernel[cur as usize];
            match op {
                Op::BringUp => return Ok(None),
                // a kernel thread enters or leaves a nested locked section (no exception entry)
                Op::Nest if kernel && w.held[c] < 2 => w.held[c] += 1,
                Op::Unnest if kernel && w.held[c] > 1 => w.held[c] -= 1,
                // the idle thread takes the lock itself, interrupts masked, around the reaper, and gives it back before `wfi`
                Op::IdleReap if idle => {
                    if w.owner != FREE {
                        seen.contended = true;
                        return Ok(None);
                    }
                    while let Some(t) = w.core.take_detached_zombie() {
                        assert!(w.core.release(t));
                        (w.ghost[t as usize], w.last_core[t as usize], w.kernel[t as usize]) = (0, FREE, false);
                        seen.reaped = true;
                    }
                }
                Op::Nest | Op::Unnest | Op::IdleReap => return Ok(None),
                _ if idle && !matches!(op, Op::Tick) => return Ok(None), // the idle thread only takes interrupts
                _ => {
                    if w.owner != FREE && w.owner != me {
                        seen.contended = true; // this core spins on the lock: no step for it here
                        return Ok(None);
                    }
                    w.owner = me;
                    let before = w.held[c];
                    w.held[c] += 1;
                    let switched = match op {
                        Op::Tick => {
                            w.now = (w.now + 1).min(TIME_CAP);
                            let sleeping = w.core.sleeping_count();
                            let reschedule = w.core.tick(c, w.now);
                            if w.core.next_deadline().is_some_and(|d| (w.now.wrapping_sub(d) as i64) >= 0) {
                                return Err(format!("a due sleeper survived the tick of core {c}"));
                            }
                            seen.woken_by_core_1_tick |= c == 1 && w.core.sleeping_count() < sleeping;
                            if reschedule { Some(w.core.yield_now(c)) } else { None }
                        }
                        Op::Yield => Some(w.core.yield_now(c)),
                        Op::Block => {
                            let mut q = w.queue;
                            let r = w.core.block_current(c, &mut q);
                            w.queue = q;
                            r
                        }
                        Op::Wake => {
                            let mut q = w.queue;
                            w.core.wake_one(&mut q);
                            w.queue = q;
                            None
                        }
                        Op::Sleep => {
                            let at = (w.now + 1).min(TIME_CAP);
                            w.core.sleep_current(c, at)
                        }
                        Op::WakeSleeper => {
                            if let Some(t) = (0..N as Tid).find(|&t| w.core.state(t) == State::Sleeping) {
                                assert!(w.core.wake_sleeper(t));
                            }
                            None
                        }
                        Op::Exit => w.core.exit_current(c, 0),
                        Op::Join => {
                            // join the first thread that can be joined (the non-detached ones: boot and k)
                            let target = (1..N as Tid).find(|&t| t != cur && !Model::is_idle(t) && w.core.state(t) != State::Free);
                            match target.map(|t| (t, w.core.join(c, t))) {
                                Some((t, Join::Done(_))) => {
                                    assert!(w.core.release(t));
                                    (w.ghost[t as usize], w.last_core[t as usize], w.kernel[t as usize]) = (0, FREE, false);
                                    None
                                }
                                Some((_, Join::Blocked(prev, next))) => {
                                    seen.joined_while_blocked = true;
                                    Some((prev, next))
                                }
                                _ => None,
                            }
                        }
                        Op::SpawnUser | Op::SpawnKernel => {
                            let kernel = matches!(op, Op::SpawnKernel);
                            if let Some(t) = w.core.spawn(if kernel { Kind::Kernel } else { Kind::User }) {
                                w.core.set_detached(t);
                                (w.ghost[t as usize], w.kernel[t as usize], w.last_core[t as usize]) = (kernel as u32, kernel, FREE);
                            }
                            None
                        }
                        Op::Nest | Op::Unnest | Op::IdleReap | Op::BringUp => unreachable!(),
                    };
                    if let Some((prev, next)) = switched {
                        if Model::is_idle(next) && w.core.has_ready_for(c) {
                            return Err(format!("core {c} went idle with a thread it may run ready"));
                        }
                        if prev != next {
                            w.held[c] = w.core.switch_depth(c, prev, next, w.held[c]).ok_or("switch_depth refused a legal switch")?;
                            w.ghost[prev as usize] = before;
                            seen.nested_switch |= before >= 2;
                            let n = next as usize;
                            seen.migrated |= !Model::is_idle(next) && w.last_core[n] != FREE && w.last_core[n] != me;
                        }
                    }
                    // eret
                    w.held[c] -= 1;
                    let resumed = w.core.current(c);
                    let expected = if resumed == cur { before } else { w.ghost[resumed as usize] };
                    if w.held[c] != expected {
                        return Err(format!("core {c} resumes {resumed} at depth {} but it left at {expected}", w.held[c]));
                    }
                    if w.held[c] == 0 {
                        w.owner = FREE;
                    }
                    // Canonical form (fewer states): only threads off the CPU carry a ghost depth; only user threads a core.
                    w.ghost[resumed as usize] = 0;
                    if !Model::is_idle(resumed) && !w.kernel[resumed as usize] {
                        w.last_core[resumed as usize] = me;
                    }
                }
            }
            // Dead fields do not make a new state: the deadline of a thread that does not sleep, the depth of a running one.
            for slot in w.core.slots.iter_mut() {
                if slot.state != State::Sleeping {
                    slot.wake_at = 0;
                }
                if slot.state == State::Running {
                    slot.depth = 0;
                }
            }
            check(&w, seen)?;
            Ok(Some(w))
        }

        // Core 1 starts down: it comes up at any point of the exploration.
        let mut start = World {
            core: Model::new(),
            queue: WaitQueue::new(),
            owner: 0,
            held: [1, 0],
            ghost: [0; N],
            kernel: [false; N],
            last_core: [FREE; N],
            now: 0,
        };
        let boot = start.core.adopt_current(0).unwrap();
        let k = start.core.spawn(Kind::Kernel).unwrap();
        let u = start.core.spawn(Kind::User).unwrap();
        start.core.set_detached(u);
        for (t, kernel) in [(boot, true), (k, true), (u, false)] {
            (start.ghost[t as usize], start.kernel[t as usize]) = (kernel as u32, kernel);
        }
        start.ghost[boot as usize] = 0; // running: its depth is the core's
        let mut seen = Seen::default();
        check(&start, &mut seen).unwrap();
        // Visited states are kept as 64-bit fingerprints (a million full states would weigh a gigabyte on the host). A collision
        // could only drop a state from the exploration, with a probability around 10^-7 at this size.
        let fingerprint = |w: &World| {
            let mut h = DefaultHasher::new();
            w.hash(&mut h);
            h.finish()
        };
        let mut visited = HashSet::from([fingerprint(&start)]);
        let mut frontier = vec![start];
        while let Some(w) = frontier.pop() {
            for c in 0..2 {
                for op in OPS {
                    match step(&w, c, op, &mut seen) {
                        Err(e) => panic!("core {c} {op:?}: {e}"),
                        Ok(Some(next)) => {
                            assert!(visited.len() < MAX_STATES, "state space larger than expected");
                            if visited.insert(fingerprint(&next)) {
                                frontier.push(next);
                            }
                        }
                        Ok(None) => {}
                    }
                }
            }
        }
        eprintln!("{} states, {seen:?}", visited.len());
        assert!(visited.len() > 10_000, "the exploration must not be vacuous");
        let Seen { contended, migrated, nested_switch, reaped, both_cores_at_el0, joined_while_blocked, woken_by_core_1_tick, late_bring_up_with_work } = seen;
        assert!(
            contended && migrated && nested_switch && reaped && both_cores_at_el0 && joined_while_blocked && woken_by_core_1_tick && late_bring_up_with_work,
            "coverage: {seen:?}"
        );
    }

    /// Random operations on 3 cores against a model of the shared queue: each core takes the first ready thread it may run.
    #[test]
    fn fuzz_three_cores_against_a_model_of_the_shared_queue() {
        const N: usize = 16;
        type Model = Core<N, 3>;
        let mut state = 0x0123_4567_89ab_cdefu64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let pick = |ready: &mut Vec<Tid>, pins: &[Option<usize>; N], c: usize| -> Tid {
            match ready.iter().position(|&t| pins[t as usize].is_none_or(|p| p == c)) {
                Some(i) => ready.remove(i),
                None => Model::idle_of(c),
            }
        };
        for _ in 0..20 {
            let mut core = Model::new();
            let mut pins: [Option<usize>; N] = [None; N];
            pins[core.adopt_current(0).unwrap() as usize] = Some(0);
            core.bring_up(1).unwrap();
            core.bring_up(2).unwrap();
            let mut queue = WaitQueue::new();
            let (mut model_ready, mut model_q): (Vec<Tid>, Vec<Tid>) = (vec![], vec![]);
            for _ in 0..3000 {
                let c = (next() % 3) as usize;
                let cur = core.current(c);
                let idle = Model::is_idle(cur);
                match next() % 6 {
                    0 => {
                        let kind = if next() % 2 == 0 { Kind::Kernel } else { Kind::User };
                        if let Some(t) = core.spawn(kind) {
                            pins[t as usize] = (kind == Kind::Kernel).then_some(0);
                            model_ready.push(t);
                        }
                    }
                    1 => {
                        if !idle {
                            model_ready.push(cur);
                        }
                        assert_eq!(core.yield_now(c), (cur, pick(&mut model_ready, &pins, c)));
                    }
                    2 => match core.block_current(c, &mut queue) {
                        None => assert!(idle),
                        Some((prev, now)) => {
                            model_q.push(prev);
                            assert_eq!(now, pick(&mut model_ready, &pins, c));
                        }
                    },
                    3 => {
                        let woken = core.wake_one(&mut queue);
                        assert_eq!(woken, (!model_q.is_empty()).then(|| model_q.remove(0)));
                        model_ready.extend(woken);
                    }
                    4 => {
                        if let Some((prev, now)) = core.exit_current(c, 3) {
                            assert_eq!(now, pick(&mut model_ready, &pins, c));
                            assert_eq!(core.join(c, prev), Join::Done(3));
                            assert!(core.release(prev));
                        } else {
                            assert!(idle);
                        }
                    }
                    _ => {
                        let eligible = model_ready.iter().any(|&t| pins[t as usize].is_none_or(|p| p == c));
                        assert_eq!(core.tick(c, 0), eligible);
                    }
                }
                core.check_invariants(&[&queue]).unwrap();
                assert_eq!(core.ready_count(), model_ready.len());
            }
        }
    }
}
