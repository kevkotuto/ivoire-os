//! Locks for several cores. Pure (`core` atomics only, no `unsafe`), so the host can run it with real threads.
//!
//! `TicketLock` is first come, first served (no core starves another, which a test-and-set lock would allow). `RecursiveLock`
//! adds an owner and a depth, **per core, never per thread**: a kernel thread that migrates between cores cannot own it, and a
//! core that already holds it may take it again (the kernel nests its critical sections). A lock can also be taken with a
//! bounded wait (a loop of `try_lock`, nothing queued): a core that waits too long learns who holds it, so a deadlock becomes a
//! message naming the holder instead of a silent hang.
#![allow(dead_code)]

use core::sync::atomic::{AtomicU32, Ordering};

/// No owner. Core ids are small numbers (the affinity fields of `MPIDR_EL1` folded into 24 bits), never this value.
pub const NO_OWNER: u32 = u32::MAX;

pub struct TicketLock {
    next: AtomicU32,
    serving: AtomicU32,
}

impl TicketLock {
    pub const fn new() -> TicketLock {
        TicketLock { next: AtomicU32::new(0), serving: AtomicU32::new(0) }
    }

    /// Takes a ticket and waits for its turn, calling `pause` between looks (on a real core: a hint to the processor).
    pub fn lock(&self, mut pause: impl FnMut()) {
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        while self.serving.load(Ordering::Acquire) != ticket {
            pause();
        }
    }

    pub fn try_lock(&self) -> bool {
        let serving = self.serving.load(Ordering::Relaxed);
        self.next.compare_exchange(serving, serving.wrapping_add(1), Ordering::Acquire, Ordering::Relaxed).is_ok()
    }

    pub fn unlock(&self) {
        self.serving.store(self.serving.load(Ordering::Relaxed).wrapping_add(1), Ordering::Release);
    }

    pub fn is_locked(&self) -> bool {
        self.next.load(Ordering::Relaxed) != self.serving.load(Ordering::Relaxed)
    }
}

pub struct RecursiveLock {
    ticket: TicketLock,
    owner: AtomicU32,
    /// Written only by the owner.
    depth: AtomicU32,
}

impl RecursiveLock {
    pub const fn new() -> RecursiveLock {
        RecursiveLock { ticket: TicketLock::new(), owner: AtomicU32::new(NO_OWNER), depth: AtomicU32::new(0) }
    }

    pub fn owner(&self) -> u32 {
        self.owner.load(Ordering::Relaxed)
    }

    pub fn depth(&self) -> u32 {
        self.depth.load(Ordering::Relaxed)
    }

    /// Takes the lock for core `me`; nesting is counted.
    pub fn lock(&self, me: u32, pause: impl FnMut()) {
        debug_assert!(me != NO_OWNER);
        if self.owner.load(Ordering::Relaxed) == me {
            self.depth.store(self.depth.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
            return;
        }
        self.ticket.lock(pause);
        self.owner.store(me, Ordering::Relaxed);
        self.depth.store(1, Ordering::Relaxed);
    }

    /// Takes the lock without waiting; false when another core holds it.
    pub fn try_lock(&self, me: u32) -> bool {
        if self.owner.load(Ordering::Relaxed) == me {
            self.depth.store(self.depth.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
            return true;
        }
        if !self.ticket.try_lock() {
            return false;
        }
        self.owner.store(me, Ordering::Relaxed);
        self.depth.store(1, Ordering::Relaxed);
        true
    }

    /// Bounded wait for the diagnostic path: tries `max_pauses` times, and `Err(holder)` names the core that held the lock when the
    /// wait ran out. Nothing is queued while it waits (it is a loop of `try_lock`), so giving up leaves the lock exactly as it was;
    /// the price is that a caller using this form is not served in order.
    pub fn lock_bounded(&self, me: u32, mut pause: impl FnMut(), max_pauses: u64) -> Result<(), u32> {
        for _ in 0..=max_pauses {
            if self.try_lock(me) {
                return Ok(());
            }
            pause();
        }
        Err(self.owner.load(Ordering::Relaxed))
    }

    /// Leaves one level. Only the owner may call it: the outermost call releases the lock. Returns true when it did.
    /// A core that is not the owner is a bug in the caller (`false` and nothing changes; the kernel treats it as fatal).
    pub fn unlock(&self, me: u32) -> Result<bool, ()> {
        if self.owner.load(Ordering::Relaxed) != me || self.depth.load(Ordering::Relaxed) == 0 {
            return Err(());
        }
        let depth = self.depth.load(Ordering::Relaxed) - 1;
        self.depth.store(depth, Ordering::Relaxed);
        if depth == 0 {
            self.owner.store(NO_OWNER, Ordering::Relaxed);
            self.ticket.unlock();
            return Ok(true);
        }
        Ok(false)
    }

    /// Takes the lock away from whoever holds it (the last thing a dying kernel does before it prints: nobody else will).
    pub fn force_unlock(&self) {
        self.owner.store(NO_OWNER, Ordering::Relaxed);
        self.depth.store(0, Ordering::Relaxed);
        let next = self.ticket.next.load(Ordering::Relaxed);
        self.ticket.serving.store(next, Ordering::Release);
    }

    /// Saves the nesting of the core that owns the lock and releases it completely (a thread that goes to sleep while holding
    /// the lock must not keep the other cores out). `restore` takes it back at the same depth.
    pub fn release_all(&self, me: u32) -> Result<u32, ()> {
        if self.owner.load(Ordering::Relaxed) != me {
            return Err(());
        }
        let depth = self.depth.load(Ordering::Relaxed);
        self.depth.store(0, Ordering::Relaxed);
        self.owner.store(NO_OWNER, Ordering::Relaxed);
        self.ticket.unlock();
        Ok(depth)
    }

    /// The owner sets its nesting to `depth` (the kernel lock follows the thread that resumes: see `sched_core::switch_depth`).
    /// `depth ≥ 1` keeps the lock, 0 releases it. Only the owner may call it.
    pub fn set_depth(&self, me: u32, depth: u32) -> Result<(), ()> {
        if self.owner.load(Ordering::Relaxed) != me || self.depth.load(Ordering::Relaxed) == 0 {
            return Err(());
        }
        if depth == 0 {
            self.depth.store(0, Ordering::Relaxed);
            self.owner.store(NO_OWNER, Ordering::Relaxed);
            self.ticket.unlock();
        } else {
            self.depth.store(depth, Ordering::Relaxed);
        }
        Ok(())
    }

    pub fn restore(&self, me: u32, depth: u32, pause: impl FnMut()) {
        self.ticket.lock(pause);
        self.owner.store(me, Ordering::Relaxed);
        self.depth.store(depth, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::UnsafeCell;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;
    use std::thread;

    /// A counter that is only safe to touch under the lock: a read, a deliberate pause, a write. Without mutual exclusion
    /// increments are lost (this is what the "lock omitted" mutant relies on).
    struct Shared {
        value: UnsafeCell<u64>,
    }
    unsafe impl Sync for Shared {}
    impl Shared {
        fn bump(&self) {
            // Safety: callers hold the lock; the test is about exactly that.
            unsafe {
                let read = *self.value.get();
                thread::yield_now();
                *self.value.get() = read + 1;
            }
        }
    }

    #[test]
    fn mutual_exclusion_ticket() {
        let lock = Arc::new(TicketLock::new());
        let shared = Arc::new(Shared { value: UnsafeCell::new(0) });
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let (lock, shared) = (lock.clone(), shared.clone());
                thread::spawn(move || {
                    for _ in 0..2000 {
                        lock.lock(std::hint::spin_loop);
                        shared.bump();
                        lock.unlock();
                    }
                })
            })
            .collect();
        handles.into_iter().for_each(|h| h.join().unwrap());
        assert_eq!(unsafe { *shared.value.get() }, 8000);
    }

    #[test]
    fn without_the_lock_increments_are_lost() {
        // the witness for the test above: the same loop with no lock loses increments, so a lock that does nothing cannot pass it
        let shared = Arc::new(Shared { value: UnsafeCell::new(0) });
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let shared = shared.clone();
                thread::spawn(move || {
                    for _ in 0..2000 {
                        shared.bump();
                    }
                })
            })
            .collect();
        handles.into_iter().for_each(|h| h.join().unwrap());
        assert!(unsafe { *shared.value.get() } < 8000);
    }

    #[test]
    fn mutual_exclusion_recursive_with_nesting() {
        let lock = Arc::new(RecursiveLock::new());
        let shared = Arc::new(Shared { value: UnsafeCell::new(0) });
        let handles: Vec<_> = (0..4u32)
            .map(|me| {
                let (lock, shared) = (lock.clone(), shared.clone());
                thread::spawn(move || {
                    for _ in 0..1000 {
                        lock.lock(me, std::hint::spin_loop);
                        lock.lock(me, std::hint::spin_loop); // nested
                        shared.bump();
                        assert_eq!(lock.unlock(me), Ok(false));
                        assert_eq!(lock.unlock(me), Ok(true));
                    }
                })
            })
            .collect();
        handles.into_iter().for_each(|h| h.join().unwrap());
        assert_eq!(unsafe { *shared.value.get() }, 4000);
        assert_eq!((lock.owner(), lock.depth()), (NO_OWNER, 0));
    }

    #[test]
    fn tickets_are_served_in_order() {
        let lock = Arc::new(TicketLock::new());
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        lock.lock(|| {});
        let handles: Vec<_> = (0..4usize)
            .map(|i| {
                let (mine, order) = (lock.clone(), order.clone());
                // the threads take their tickets one after the other: wait until the previous one has taken its own
                let handle = thread::spawn(move || {
                    mine.lock(std::hint::spin_loop);
                    order.lock().unwrap().push(i);
                    mine.unlock();
                });
                while lock.next.load(Ordering::Relaxed) < (i as u32) + 2 {
                    thread::yield_now();
                }
                handle
            })
            .collect();
        lock.unlock();
        handles.into_iter().for_each(|h| h.join().unwrap());
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3]);
    }

    #[test]
    fn nesting_counts_and_only_the_owner_releases() {
        let lock = RecursiveLock::new();
        lock.lock(7, || {});
        lock.lock(7, || {});
        lock.lock(7, || {});
        assert_eq!((lock.owner(), lock.depth()), (7, 3));
        assert_eq!(lock.unlock(8), Err(())); // not the owner
        assert_eq!((lock.owner(), lock.depth()), (7, 3));
        assert_eq!(lock.unlock(7), Ok(false));
        assert_eq!(lock.unlock(7), Ok(false));
        assert!(lock.ticket.is_locked());
        assert_eq!(lock.unlock(7), Ok(true));
        assert!(!lock.ticket.is_locked());
        assert_eq!(lock.unlock(7), Err(())); // already free
    }

    #[test]
    fn try_lock_does_not_wait_and_does_not_steal() {
        let lock = RecursiveLock::new();
        assert!(lock.try_lock(1));
        assert!(lock.try_lock(1)); // nested
        assert!(!lock.try_lock(2));
        assert_eq!(lock.unlock(1), Ok(false));
        assert_eq!(lock.unlock(1), Ok(true));
        assert!(lock.try_lock(2));
        assert_eq!(lock.owner(), 2);
    }

    #[test]
    fn a_bounded_wait_names_the_holder_and_leaves_the_lock_usable() {
        let lock = Arc::new(RecursiveLock::new());
        lock.lock(5, || {});
        let waiter = {
            let lock = lock.clone();
            thread::spawn(move || lock.lock_bounded(9, std::hint::spin_loop, 10_000))
        };
        // the waiter gives up while 5 still holds the lock, and leaves nothing queued behind
        assert_eq!(waiter.join().unwrap(), Err(5));
        assert_eq!((lock.owner(), lock.depth()), (5, 1));
        assert_eq!(lock.lock_bounded(5, || {}, 0), Ok(())); // the owner nests without waiting
        assert_eq!(lock.unlock(5), Ok(false));
        assert_eq!(lock.unlock(5), Ok(true));
        // nothing is stuck behind the abandoned ticket
        let done = Arc::new(AtomicUsize::new(0));
        let again = {
            let (lock, done) = (lock.clone(), done.clone());
            thread::spawn(move || {
                lock.lock(3, std::hint::spin_loop);
                done.store(1, Ordering::SeqCst);
                lock.unlock(3).unwrap();
            })
        };
        again.join().unwrap();
        assert_eq!(done.load(Ordering::SeqCst), 1);
        assert_eq!((lock.owner(), lock.depth()), (NO_OWNER, 0));
    }

    #[test]
    fn release_all_and_restore_keep_the_depth() {
        let lock = RecursiveLock::new();
        lock.lock(4, || {});
        lock.lock(4, || {});
        assert_eq!(lock.release_all(3), Err(())); // not the owner
        assert_eq!(lock.release_all(4), Ok(2));
        assert!(!lock.ticket.is_locked(), "another core can take it while the owner sleeps");
        assert!(lock.try_lock(6));
        assert_eq!(lock.unlock(6), Ok(true));
        lock.restore(4, 2, || {});
        assert_eq!((lock.owner(), lock.depth()), (4, 2));
        assert_eq!(lock.unlock(4), Ok(false));
        assert_eq!(lock.unlock(4), Ok(true));
    }

    #[test]
    fn force_unlock_frees_a_lock_held_by_a_dead_core() {
        let lock = RecursiveLock::new();
        lock.lock(2, || {});
        lock.force_unlock();
        assert_eq!((lock.owner(), lock.depth()), (NO_OWNER, 0));
        assert!(lock.try_lock(8));
        assert_eq!(lock.unlock(8), Ok(true));
        // with cores queued behind the dead holder (two tickets nobody will serve), the dying core still gets the lock at once:
        // the others stay out, which is what the fatal path wants (only the dying core prints)
        lock.lock(2, || {});
        lock.ticket.next.fetch_add(2, Ordering::Relaxed);
        lock.force_unlock();
        assert!(!lock.ticket.is_locked());
        assert!(lock.try_lock(8));
    }

    #[test]
    fn set_depth_keeps_or_releases_and_only_for_the_owner() {
        let lock = RecursiveLock::new();
        assert_eq!(lock.set_depth(1, 2), Err(()), "nobody holds it");
        lock.lock(1, || {});
        assert_eq!(lock.set_depth(2, 3), Err(()), "not the owner");
        assert_eq!(lock.set_depth(1, 3), Ok(()));
        assert_eq!((lock.owner(), lock.depth()), (1, 3));
        assert!(!lock.try_lock(2), "a deeper depth is still held");
        assert_eq!(lock.unlock(1), Ok(false));
        assert_eq!(lock.unlock(1), Ok(false));
        assert_eq!(lock.unlock(1), Ok(true), "three levels after set_depth(3)");
        lock.lock(1, || {});
        lock.lock(1, || {});
        assert_eq!(lock.set_depth(1, 1), Ok(()), "shallower");
        assert_eq!(lock.unlock(1), Ok(true));
        lock.lock(1, || {});
        assert_eq!(lock.set_depth(1, 0), Ok(()), "0 releases");
        assert_eq!((lock.owner(), lock.depth()), (NO_OWNER, 0));
        assert!(!lock.ticket.is_locked());
        assert!(lock.try_lock(2), "another core gets it at once");
        assert_eq!(lock.unlock(2), Ok(true));
    }

    /// The kernel's use: each "core" enters (lock), switches its depth to the resumed context's (set_depth), leaves (unlock). Four
    /// threads stand for four cores; a context resumed at depth 0 must leave the lock free for the others, and the counter
    /// bumped under the lock stays exact.
    #[test]
    fn enter_switch_leave_keeps_mutual_exclusion() {
        let lock = Arc::new(RecursiveLock::new());
        let shared = Arc::new(Shared { value: UnsafeCell::new(0) });
        let handles: Vec<_> = (0..4u32)
            .map(|me| {
                let (lock, shared) = (lock.clone(), shared.clone());
                thread::spawn(move || {
                    for round in 0..1000u32 {
                        lock.lock(me, std::hint::spin_loop); // entry from EL0
                        shared.bump();
                        let resumed = round % 3; // the context that resumes held 0, 1 or 2 levels
                        lock.set_depth(me, resumed + 1).unwrap();
                        shared.bump();
                        for _ in 0..=resumed {
                            lock.unlock(me).unwrap(); // eret, then the resumed context leaves its own sections
                        }
                    }
                })
            })
            .collect();
        handles.into_iter().for_each(|h| h.join().unwrap());
        assert_eq!(unsafe { *shared.value.get() }, 8000);
        assert_eq!((lock.owner(), lock.depth()), (NO_OWNER, 0));
    }

    #[test]
    fn ticket_counters_wrap_around() {
        let lock = TicketLock::new();
        lock.next.store(u32::MAX - 1, Ordering::Relaxed);
        lock.serving.store(u32::MAX - 1, Ordering::Relaxed);
        for _ in 0..5 {
            lock.lock(|| {});
            lock.unlock();
        }
        assert!(!lock.is_locked());
    }
}
