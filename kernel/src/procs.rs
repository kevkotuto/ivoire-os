//! Table of process objects: the stable identity behind a `Process` capability. Pure (no `unsafe`, `core` only).
//!
//! A thread id is reused as soon as the thread is reaped, so it can never name a process for longer than the process lives.
//! A `ProcId` pairs the table slot with a serial number that is never used twice: a capability kept after its process is gone
//! (and after the slot was reused) simply stops resolving (`EBADF`), it never reaches an innocent newcomer.
//!
//! An entry lives while the process runs (`live`) **or** while some capability still points at it (`refs > 0`): the exit status
//! survives until the last capability is closed, then the slot is freed. A process nobody holds a capability to ("orphan") is
//! freed the moment it exits.
#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcId {
    pub slot: u8,
    pub serial: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    used: bool,
    serial: u32,
    live: bool,
    status: i64,
    refs: u32,
    kill: bool,
    /// The thread (table slot of the *waiter*) parked on this process, if any: one waiter at a time.
    waiter: Option<u8>,
    /// The process this one is parked on (so that a kill can wake it from there).
    parked_on: Option<u8>,
    /// The I/O wait list this one is parked on (pipe ends, sockets: see `process::IO_WAIT`), so that a kill can wake it from there.
    parked_io: Option<u8>,
    /// The scheduler thread running the process.
    tid: u8,
}

const EMPTY: Entry = Entry { used: false, serial: 0, live: false, status: 0, refs: 0, kill: false, waiter: None, parked_on: None, parked_io: None, tid: 0 };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kill {
    /// The kill flag is set: the process dies at its next kernel exit (or at once when it is parked and woken).
    Requested,
    /// Already exited: nothing to do (kill is idempotent).
    AlreadyDead,
}

pub struct ProcTable<const N: usize> {
    entries: [Entry; N],
    next_serial: u32,
}

impl<const N: usize> ProcTable<N> {
    pub const fn new() -> ProcTable<N> {
        ProcTable { entries: [EMPTY; N], next_serial: 1 }
    }

    pub fn used(&self) -> usize {
        self.entries.iter().filter(|e| e.used).count()
    }

    /// Register a new live process with no capability pointing at it yet.
    pub fn create(&mut self, tid: u8) -> Option<ProcId> {
        let slot = self.entries.iter().position(|e| !e.used)?;
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        self.entries[slot] = Entry { used: true, serial, live: true, tid, ..EMPTY };
        Some(ProcId { slot: slot as u8, serial })
    }

    fn entry(&self, id: ProcId) -> Option<&Entry> {
        self.entries.get(id.slot as usize).filter(|e| e.used && e.serial == id.serial)
    }

    fn entry_mut(&mut self, id: ProcId) -> Option<&mut Entry> {
        self.entries.get_mut(id.slot as usize).filter(|e| e.used && e.serial == id.serial)
    }

    /// The current identity of table slot `slot`, if used.
    pub fn id_at(&self, slot: u8) -> Option<ProcId> {
        self.entries.get(slot as usize).filter(|e| e.used).map(|e| ProcId { slot, serial: e.serial })
    }

    pub fn exists(&self, id: ProcId) -> bool {
        self.entry(id).is_some()
    }

    pub fn is_live(&self, id: ProcId) -> bool {
        self.entry(id).is_some_and(|e| e.live)
    }

    /// `Some(status)` once the process has exited.
    pub fn status(&self, id: ProcId) -> Option<i64> {
        self.entry(id).filter(|e| !e.live).map(|e| e.status)
    }

    pub fn tid(&self, id: ProcId) -> Option<u8> {
        self.entry(id).map(|e| e.tid)
    }

    pub fn refs(&self, id: ProcId) -> Option<u32> {
        self.entry(id).map(|e| e.refs)
    }

    /// A new capability points at the process.
    pub fn add_ref(&mut self, id: ProcId) -> bool {
        match self.entry_mut(id) {
            Some(entry) => {
                entry.refs += 1;
                true
            }
            None => false,
        }
    }

    /// A capability to the process was closed. Returns true when the entry was freed.
    pub fn drop_ref(&mut self, id: ProcId) -> bool {
        let slot = id.slot as usize;
        match self.entry_mut(id) {
            Some(entry) => {
                entry.refs = entry.refs.saturating_sub(1);
                let free = !entry.live && entry.refs == 0;
                if free {
                    self.entries[slot] = EMPTY;
                }
                free
            }
            None => false,
        }
    }

    /// The process exited with `status`. Frees the entry at once when nobody holds a capability to it.
    /// Returns the parked waiter to wake, if any.
    pub fn exit(&mut self, id: ProcId, status: i64) -> Option<u8> {
        let slot = id.slot as usize;
        let entry = self.entry_mut(id)?;
        entry.live = false;
        entry.status = status;
        entry.kill = false;
        let waiter = entry.waiter.take();
        let free = entry.refs == 0;
        if free {
            self.entries[slot] = EMPTY;
        }
        waiter
    }

    pub fn request_kill(&mut self, id: ProcId) -> Option<Kill> {
        let entry = self.entry_mut(id)?;
        if !entry.live {
            return Some(Kill::AlreadyDead);
        }
        entry.kill = true;
        Some(Kill::Requested)
    }

    pub fn kill_pending(&self, id: ProcId) -> bool {
        self.entry(id).is_some_and(|e| e.live && e.kill)
    }

    /// `waiter` parks on `target`. One waiter at a time: `false` when another one is already parked there.
    pub fn park(&mut self, waiter: ProcId, target: ProcId) -> bool {
        match self.entry(target).map(|e| e.waiter) {
            Some(None) => {}
            Some(Some(slot)) if slot == waiter.slot => {}
            _ => return false,
        }
        if !self.exists(waiter) {
            return false;
        }
        if let Some(entry) = self.entry_mut(target) {
            entry.waiter = Some(waiter.slot);
        }
        if let Some(entry) = self.entry_mut(waiter) {
            entry.parked_on = Some(target.slot);
        }
        true
    }

    /// The waiter left its parking (woken, or killed): forget it on both sides.
    pub fn unpark(&mut self, waiter: ProcId) {
        let Some(target_slot) = self.entry(waiter).and_then(|e| e.parked_on) else { return };
        if let Some(entry) = self.entry_mut(waiter) {
            entry.parked_on = None;
        }
        if let Some(target) = self.entries.get_mut(target_slot as usize) {
            if target.waiter == Some(waiter.slot) {
                target.waiter = None;
            }
        }
    }

    /// Record (or clear) that `id` is parked on I/O wait list number `list`.
    pub fn set_parked_io(&mut self, id: ProcId, list: Option<u8>) {
        if let Some(entry) = self.entry_mut(id) {
            entry.parked_io = list;
        }
    }

    pub fn parked_io(&self, id: ProcId) -> Option<u8> {
        self.entry(id).and_then(|e| e.parked_io)
    }

    /// The table slot of the process `waiter` is parked on.
    pub fn parked_on(&self, waiter: ProcId) -> Option<u8> {
        self.entry(waiter).and_then(|e| e.parked_on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_survives_slot_reuse_by_serial_numbers() {
        let mut table = ProcTable::<4>::new();
        let a = table.create(5).unwrap();
        assert!(table.is_live(a));
        table.exit(a, 3); // orphan (no references): freed at once
        assert!(!table.exists(a));
        let b = table.create(5).unwrap(); // same slot, same tid
        assert_eq!(a.slot, b.slot);
        assert_ne!(a.serial, b.serial);
        assert!(!table.exists(a), "the stale id does not reach the new process");
        assert_eq!(table.request_kill(a), None);
        assert_eq!(table.status(a), None);
        assert!(table.is_live(b));
        assert!(!table.kill_pending(b));
    }

    #[test]
    fn status_survives_until_the_last_reference_is_closed() {
        let mut table = ProcTable::<4>::new();
        let id = table.create(1).unwrap();
        assert!(table.add_ref(id) && table.add_ref(id));
        assert_eq!(table.status(id), None, "still running");
        table.exit(id, -9);
        assert_eq!(table.status(id), Some(-9));
        assert_eq!(table.used(), 1);
        assert!(!table.drop_ref(id));
        assert_eq!(table.status(id), Some(-9), "one reference left");
        assert!(table.drop_ref(id));
        assert_eq!(table.used(), 0);
        assert_eq!(table.status(id), None);
        assert!(!table.drop_ref(id), "dropping a reference twice cannot free someone else's entry");
    }

    #[test]
    fn a_running_process_with_no_references_is_freed_when_it_exits() {
        let mut table = ProcTable::<2>::new();
        let id = table.create(1).unwrap();
        assert_eq!(table.used(), 1);
        table.exit(id, 0);
        assert_eq!(table.used(), 0);
        // a live process is not freed when its last capability goes away
        let id = table.create(2).unwrap();
        table.add_ref(id);
        assert!(!table.drop_ref(id));
        assert_eq!(table.used(), 1);
        table.exit(id, 0);
        assert_eq!(table.used(), 0);
    }

    #[test]
    fn table_exhaustion_is_reported() {
        let mut table = ProcTable::<2>::new();
        assert!(table.create(1).is_some() && table.create(2).is_some());
        assert!(table.create(3).is_none());
    }

    #[test]
    fn kill_is_a_flag_and_is_idempotent() {
        let mut table = ProcTable::<4>::new();
        let id = table.create(1).unwrap();
        table.add_ref(id);
        assert_eq!(table.request_kill(id), Some(Kill::Requested));
        assert!(table.kill_pending(id));
        table.exit(id, 77);
        assert!(!table.kill_pending(id), "the flag dies with the process");
        assert_eq!(table.request_kill(id), Some(Kill::AlreadyDead));
        assert_eq!(table.status(id), Some(77));
    }

    #[test]
    fn one_waiter_at_a_time_and_unparking() {
        let mut table = ProcTable::<4>::new();
        let (child, w1, w2) = (table.create(1).unwrap(), table.create(2).unwrap(), table.create(3).unwrap());
        assert!(table.park(w1, child));
        assert!(table.park(w1, child), "the same waiter restarting its call parks again");
        assert!(!table.park(w2, child), "a second waiter is refused");
        assert_eq!(table.parked_on(w1), Some(child.slot));
        table.unpark(w1);
        assert_eq!(table.parked_on(w1), None);
        assert!(table.park(w2, child), "the slot is free again");
        // the child exits: its waiter is reported so that it can be woken
        table.add_ref(child);
        assert_eq!(table.exit(child, 1), Some(w2.slot));
        assert_eq!(table.exit(w1, 0), None);
    }

    #[test]
    fn a_stale_parking_record_never_clears_the_new_occupant_of_a_slot() {
        let mut table = ProcTable::<4>::new();
        let (child, w1, w2, w3) = (table.create(1).unwrap(), table.create(2).unwrap(), table.create(3).unwrap(), table.create(4).unwrap());
        assert!(table.park(w1, child));
        assert_eq!(table.exit(child, 0), Some(w1.slot)); // no references: the slot is free again, w1's record is stale
        let newcomer = table.create(9).unwrap();
        assert_eq!(newcomer.slot, child.slot);
        assert!(table.park(w2, newcomer));
        table.unpark(w1); // w1 still remembers the old occupant
        assert!(!table.park(w3, newcomer), "w2 is still the waiter of the new occupant");
    }

    #[test]
    fn io_parking_is_recorded_per_process() {
        let mut table = ProcTable::<4>::new();
        let (a, b) = (table.create(1).unwrap(), table.create(2).unwrap());
        table.set_parked_io(a, Some(35));
        assert_eq!((table.parked_io(a), table.parked_io(b)), (Some(35), None));
        table.set_parked_io(a, None);
        assert_eq!(table.parked_io(a), None);
        table.exit(a, 0);
        table.set_parked_io(a, Some(1)); // a dead id records nothing
        assert_eq!(table.parked_io(a), None);
    }

    #[test]
    fn unparking_never_clears_someone_elses_waiter() {
        let mut table = ProcTable::<4>::new();
        let (child, w1, w2) = (table.create(1).unwrap(), table.create(2).unwrap(), table.create(3).unwrap());
        assert!(table.park(w1, child));
        table.unpark(w2); // w2 was never parked
        assert!(!table.park(w2, child), "w1 is still the waiter");
    }
}
