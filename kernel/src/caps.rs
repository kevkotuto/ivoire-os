//! Per-process capability table: unforgeable handles to kernel objects, with rights that can only shrink.
//!
//! A handle packs a slot index and a generation. Closing a slot bumps its generation, so a stale handle (kept after
//! `close`, or copied from a previous occupant of the slot) is refused; a handle made up from thin air almost surely
//! names a free slot or a wrong generation. Pure, allocation-free, no `unsafe`.
#![allow(dead_code)]

pub const MAX_CAPS: usize = 32;

pub mod rights {
    /// Write to a console object.
    pub const WRITE: u32 = 1;
    /// Wait for a process to exit.
    pub const WAIT: u32 = 2;
    /// Terminate a process.
    pub const KILL: u32 = 4;
    /// Duplicate this handle (with equal or fewer rights).
    pub const DUP: u32 = 8;
    /// Create child processes (a spawner object).
    pub const SPAWN: u32 = 16;
    /// Read from a pipe.
    pub const READ: u32 = 32;
    /// Execute a file as a program.
    pub const EXEC: u32 = 64;
    /// Create network sockets.
    pub const NET: u32 = 128;
    /// Révoquer les accès au volume amovible de laboratoire.
    pub const EJECT: u32 = 256;
    pub const ALL: u32 = WRITE | WAIT | KILL | DUP | SPAWN | READ | EXEC | NET | EJECT;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Object {
    Console,
    /// A process, by table slot and serial number (never by thread id: see `procs.rs`).
    Process { slot: u8, serial: u32 },
    /// The authority to create child processes (bounded by the creator's budget).
    Spawner,
    /// One end (or both) of a byte pipe, by table slot and serial number; `READ` and `WRITE` rights select the end.
    Pipe { slot: u8, serial: u32 },
    /// A file or directory of the in-memory file system, by node slot and serial; rights say what may be done with it.
    Node { slot: u32, serial: u32 },
    /// The authority to use the network (create sockets).
    Net,
    /// A TCP socket, by table slot and serial number.
    Socket { slot: u8, serial: u32 },
    /// An open file (a file node and a cursor shared by every copy of the capability), by table slot and serial number.
    File { slot: u8, serial: u32 },
    /// Le troisième disque virtio, accessible uniquement en lecture positionnée.
    Volume,
    /// Session d’écriture exclusive, ni duplicable ni transmissible.
    VolumeWriter,
    /// Configuration SSH fournie au démarrage, accessible par l'appel dédié.
    SshAdminConfig,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle(pub u32);

impl Handle {
    fn new(index: usize, generation: u16) -> Handle {
        Handle((generation as u32) << 16 | index as u32)
    }
    fn index(self) -> usize {
        (self.0 & 0xffff) as usize
    }
    fn generation(self) -> u16 {
        (self.0 >> 16) as u16
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapError {
    /// Not a live handle (never issued, closed, or stale generation).
    Invalid,
    /// The handle lacks the right needed for the operation.
    Denied,
    /// A duplicate may not carry a right the source does not have.
    WouldGrant,
    /// No free slot.
    Full,
}

#[derive(Clone, Copy)]
struct Slot {
    generation: u16,
    entry: Option<(Object, u32)>,
    /// A slot whose generation counter is used up is never handed out again: no handle ever comes back to life.
    retired: bool,
}

/// The rights that mean something for an object (a console cannot be killed, a process cannot be written to).
pub fn valid_rights(object: Object) -> u32 {
    match object {
        Object::Console => rights::WRITE | rights::DUP,
        Object::Process { .. } => rights::WAIT | rights::KILL | rights::DUP,
        Object::Spawner => rights::SPAWN | rights::DUP,
        Object::Pipe { .. } => rights::READ | rights::WRITE | rights::DUP,
        Object::Node { .. } => rights::READ | rights::WRITE | rights::EXEC | rights::DUP,
        Object::Net => rights::NET | rights::DUP,
        Object::Socket { .. } => rights::READ | rights::WRITE | rights::DUP,
        Object::File { .. } => rights::READ | rights::WRITE | rights::DUP,
        Object::Volume => rights::READ | rights::DUP | rights::EJECT | rights::WRITE,
        Object::VolumeWriter => rights::READ | rights::WRITE,
        Object::SshAdminConfig => rights::READ | rights::DUP,
    }
}

impl Slot {
    const EMPTY: Slot = Slot { generation: 1, entry: None, retired: false };

    /// Free the slot; the next occupant gets a new generation, unless the counter is exhausted (then the slot is retired).
    fn release(&mut self) {
        self.entry = None;
        if self.generation == u16::MAX {
            self.retired = true;
        } else {
            self.generation += 1;
        }
    }
}

pub struct CapTable {
    slots: [Slot; MAX_CAPS],
}

impl CapTable {
    pub const fn new() -> CapTable {
        CapTable { slots: [Slot::EMPTY; MAX_CAPS] }
    }

    /// Is there a slot `insert` could use?
    pub fn has_free(&self) -> bool {
        self.slots.iter().any(|s| s.entry.is_none() && !s.retired)
    }

    /// Visit the object and rights of every live capability.
    pub fn for_each(&self, mut visit: impl FnMut(Object, u32)) {
        for slot in &self.slots {
            if let Some((object, held)) = slot.entry {
                visit(object, held);
            }
        }
    }

    /// Number of slots `insert` could use.
    pub fn free_slots(&self) -> usize {
        self.slots.iter().filter(|s| s.entry.is_none() && !s.retired).count()
    }

    pub fn live(&self) -> usize {
        self.slots.iter().filter(|s| s.entry.is_some()).count()
    }

    /// Install a capability (kernel-side only: user space can only duplicate what it already holds).
    pub fn insert(&mut self, object: Object, rights: u32) -> Result<Handle, CapError> {
        let index = self.slots.iter().position(|s| s.entry.is_none() && !s.retired).ok_or(CapError::Full)?;
        self.slots[index].entry = Some((object, rights & valid_rights(object)));
        Ok(Handle::new(index, self.slots[index].generation))
    }

    /// The object and rights behind a live handle.
    pub fn lookup(&self, handle: Handle) -> Result<(Object, u32), CapError> {
        let slot = self.slots.get(handle.index()).ok_or(CapError::Invalid)?;
        match slot.entry {
            Some(entry) if slot.generation == handle.generation() => Ok(entry),
            _ => Err(CapError::Invalid),
        }
    }

    /// The object behind `handle`, provided it carries every right in `needed`.
    pub fn require(&self, handle: Handle, needed: u32) -> Result<Object, CapError> {
        let (object, held) = self.lookup(handle)?;
        if held & needed == needed { Ok(object) } else { Err(CapError::Denied) }
    }

    /// A new handle to the same object with `wanted` rights: needs `DUP`, and never more than the source holds.
    pub fn duplicate(&mut self, handle: Handle, wanted: u32) -> Result<Handle, CapError> {
        let (object, held) = self.lookup(handle)?;
        if held & rights::DUP == 0 {
            return Err(CapError::Denied);
        }
        if wanted & !held != 0 || wanted & !valid_rights(object) != 0 {
            return Err(CapError::WouldGrant);
        }
        self.insert(object, wanted)
    }

    pub fn close(&mut self, handle: Handle) -> Result<(), CapError> {
        self.lookup(handle)?;
        // Generations start at 1, so a zeroed handle is never valid.
        self.slots[handle.index()].release();
        Ok(())
    }

    /// Drop everything (process exit), telling `visit` what each dropped capability pointed at.
    pub fn drain(&mut self, mut visit: impl FnMut(Object, u32)) {
        for index in 0..MAX_CAPS {
            if let Some((object, held)) = self.slots[index].entry {
                visit(object, held);
                self.slots[index].release();
            }
        }
    }

    /// Drop everything (process exit).
    pub fn clear(&mut self) {
        for index in 0..MAX_CAPS {
            if self.slots[index].entry.is_some() {
                self.slots[index].release();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rights::*;

    #[test]
    fn insert_lookup_close_and_stale_handles() {
        let mut table = CapTable::new();
        let console = table.insert(Object::Console, WRITE | DUP).unwrap();
        assert_eq!(table.lookup(console), Ok((Object::Console, WRITE | DUP)));
        assert_eq!(table.require(console, WRITE), Ok(Object::Console));
        assert_eq!(table.require(console, WRITE | KILL), Err(CapError::Denied));
        assert_eq!(table.close(console), Ok(()));
        assert_eq!(table.lookup(console), Err(CapError::Invalid), "a closed handle is dead");
        assert_eq!(table.close(console), Err(CapError::Invalid));
        // the slot is reused with a new generation: the old handle must not name the new object
        let other = table.insert(Object::Process { slot: 7, serial: 1 }, WAIT).unwrap();
        assert_ne!(other, console);
        assert_eq!(table.lookup(console), Err(CapError::Invalid));
        assert_eq!(table.lookup(other), Ok((Object::Process { slot: 7, serial: 1 }, WAIT)));
    }

    #[test]
    fn forged_handles_are_refused() {
        let mut table = CapTable::new();
        let real = table.insert(Object::Console, ALL).unwrap();
        for forged in [0u32, 1, 0xffff_ffff, 0x0001_0000, real.0 ^ 0x1_0000, real.0 + 1, real.0 | 0x8000, 0x0001_0100, u32::MAX - 1] {
            if Handle(forged) == real {
                continue;
            }
            assert_eq!(table.lookup(Handle(forged)), Err(CapError::Invalid), "{forged:#x}");
        }
        assert_eq!(table.lookup(Handle(0)), Err(CapError::Invalid), "a zeroed handle is never valid");
    }

    #[test]
    fn duplicate_can_only_remove_rights() {
        let mut table = CapTable::new();
        let full = table.insert(Object::Process { slot: 1, serial: 1 }, WAIT | KILL | DUP).unwrap();
        let weak = table.duplicate(full, WAIT).unwrap();
        assert_eq!(table.lookup(weak), Ok((Object::Process { slot: 1, serial: 1 }, WAIT)));
        assert_eq!(table.duplicate(weak, WAIT), Err(CapError::Denied), "no DUP right: no further copies");
        assert!(table.duplicate(full, WAIT | KILL | DUP).is_ok(), "equal rights are allowed");
        assert_eq!(table.duplicate(full, WRITE), Err(CapError::WouldGrant), "a right the source lacks cannot be created");
        assert_eq!(table.duplicate(full, 0x100), Err(CapError::WouldGrant), "unknown rights bits are refused");
        assert_eq!(table.duplicate(Handle(5), WAIT), Err(CapError::Invalid));
        // a handle that can duplicate but lost a right cannot get it back through a copy of itself
        let narrow = table.duplicate(full, KILL | DUP).unwrap();
        assert_eq!(table.duplicate(narrow, WAIT | DUP), Err(CapError::WouldGrant));
    }

    #[test]
    fn table_full_and_clear() {
        let mut table = CapTable::new();
        let handles: Vec<Handle> = (0..MAX_CAPS).map(|_| table.insert(Object::Console, WRITE).unwrap()).collect();
        assert_eq!(table.insert(Object::Console, WRITE), Err(CapError::Full));
        assert_eq!(table.live(), MAX_CAPS);
        table.clear();
        assert_eq!(table.live(), 0);
        assert!(handles.iter().all(|&h| table.lookup(h) == Err(CapError::Invalid)), "everything is stale after clear");
        assert!(table.insert(Object::Console, WRITE).is_ok());
    }

    #[test]
    fn a_closed_handle_never_comes_back_to_life() {
        // Repeated open/close of the same slot: the first handle must stay dead for the whole life of the table, including
        // past the 16-bit generation range (the slot is retired instead of wrapping).
        let mut table = CapTable::new();
        let first = table.insert(Object::Console, WRITE).unwrap();
        table.close(first).unwrap();
        let mut slot_zero_uses = 1u32;
        for _ in 0..200_000 {
            let h = table.insert(Object::Console, WRITE).unwrap();
            assert_ne!(h.generation(), 0);
            assert_ne!(h, first, "a stale handle was re-issued");
            assert_eq!(table.lookup(first), Err(CapError::Invalid));
            if h.index() == 0 {
                slot_zero_uses += 1;
            }
            table.close(h).unwrap();
        }
        assert_eq!(slot_zero_uses, 65_535, "slot 0 serves exactly its generations, then is retired");
        assert_eq!(table.lookup(first), Err(CapError::Invalid));
    }

    #[test]
    fn retired_slots_shrink_capacity_and_the_table_reports_full() {
        let mut table = CapTable::new();
        for _ in 0..(MAX_CAPS as u32 * 65_535) {
            let h = table.insert(Object::Console, WRITE).unwrap();
            table.close(h).unwrap();
        }
        assert_eq!(table.insert(Object::Console, WRITE), Err(CapError::Full), "every slot has been used up");
        assert_eq!(table.live(), 0);
    }

    #[test]
    fn drain_reports_every_object_and_empties_the_table() {
        let mut table = CapTable::new();
        let mut seen = vec![];
        table.insert(Object::Console, ALL).unwrap();
        table.insert(Object::Process { slot: 2, serial: 9 }, ALL).unwrap();
        table.insert(Object::Spawner, ALL).unwrap();
        assert!(table.has_free());
        table.drain(|object, _| seen.push(object));
        assert_eq!(seen, vec![Object::Console, Object::Process { slot: 2, serial: 9 }, Object::Spawner]);
        assert_eq!(table.live(), 0);
    }

    #[test]
    fn pipe_ends_are_rights() {
        let mut table = CapTable::new();
        let both = table.insert(Object::Pipe { slot: 1, serial: 5 }, ALL).unwrap();
        assert_eq!(table.lookup(both), Ok((Object::Pipe { slot: 1, serial: 5 }, READ | WRITE | DUP)));
        let read_end = table.duplicate(both, READ).unwrap();
        assert_eq!(table.require(read_end, READ), Ok(Object::Pipe { slot: 1, serial: 5 }));
        assert_eq!(table.require(read_end, WRITE), Err(CapError::Denied), "the read end cannot write");
        assert_eq!(table.duplicate(read_end, READ), Err(CapError::Denied), "no DUP on the narrowed copy");
        assert_eq!(table.duplicate(both, KILL), Err(CapError::WouldGrant));
        let mut seen = vec![];
        table.for_each(|object, held| seen.push((object, held)));
        assert_eq!(seen.len(), 2);
    }

    #[test]
    fn spawner_rights_and_free_slot_query() {
        let mut table = CapTable::new();
        let spawner = table.insert(Object::Spawner, ALL).unwrap();
        assert_eq!(table.lookup(spawner), Ok((Object::Spawner, SPAWN | DUP)));
        assert_eq!(table.duplicate(spawner, WRITE), Err(CapError::WouldGrant));
        let weak = table.duplicate(spawner, SPAWN).unwrap();
        assert_eq!(table.require(weak, SPAWN), Ok(Object::Spawner));
        for _ in 0..MAX_CAPS - 2 {
            table.insert(Object::Console, WRITE).unwrap();
        }
        assert!(!table.has_free());
    }

    #[test]
    fn ssh_admin_config_authority_must_be_granted() {
        let mut admin = CapTable::new();
        let mut other = CapTable::new();
        let config = admin.insert(Object::SshAdminConfig, ALL).unwrap();
        assert_eq!(admin.lookup(config), Ok((Object::SshAdminConfig, READ | DUP)));
        assert_eq!(other.require(config, READ), Err(CapError::Invalid));
        let collision = other.insert(Object::Console, WRITE).unwrap();
        assert_eq!(collision, config);
        assert_eq!(other.require(config, READ), Err(CapError::Denied));
        let worker = admin.duplicate(config, READ).unwrap();
        assert_eq!(admin.require(worker, READ), Ok(Object::SshAdminConfig));
        assert_eq!(admin.require(worker, WRITE), Err(CapError::Denied));
        assert_eq!(admin.duplicate(worker, READ), Err(CapError::Denied));
        assert_eq!(admin.duplicate(config, WRITE), Err(CapError::WouldGrant));
    }

    #[test]
    fn rights_are_masked_by_object_type() {
        let mut table = CapTable::new();
        let console = table.insert(Object::Console, ALL).unwrap();
        assert_eq!(table.lookup(console), Ok((Object::Console, WRITE | DUP)), "no KILL or WAIT on a console");
        let process = table.insert(Object::Process { slot: 3, serial: 1 }, ALL).unwrap();
        assert_eq!(table.lookup(process), Ok((Object::Process { slot: 3, serial: 1 }, WAIT | KILL | DUP)), "no WRITE on a process");
        assert_eq!(table.duplicate(console, KILL), Err(CapError::WouldGrant));
        assert_eq!(table.duplicate(process, WRITE), Err(CapError::WouldGrant));
    }

    /// Random operations against a model of live handles and their rights.
    #[test]
    fn fuzz_against_a_model() {
        let mut state = 0x7777_aaaa_5555_1111u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut table = CapTable::new();
        let mut model: Vec<(Handle, Object, u32)> = vec![];
        let mut dead: Vec<Handle> = vec![];
        for _ in 0..40_000 {
            match next() % 5 {
                0 | 1 => {
                    let object = if next() % 2 == 0 { Object::Console } else { Object::Process { slot: (next() % 4) as u8, serial: 1 } };
                    let rights = (next() as u32) & valid_rights(object);
                    match table.insert(object, rights) {
                        Ok(h) => model.push((h, object, rights)),
                        Err(e) => assert_eq!((e, model.len()), (CapError::Full, MAX_CAPS)),
                    }
                }
                2 => {
                    if !model.is_empty() {
                        let (h, object, held) = model[(next() as usize) % model.len()];
                        let wanted = (next() as u32) & ALL;
                        let result = table.duplicate(h, wanted);
                        if held & DUP == 0 {
                            assert_eq!(result, Err(CapError::Denied));
                        } else if wanted & !held != 0 {
                            assert_eq!(result, Err(CapError::WouldGrant));
                        } else if let Ok(new) = result {
                            model.push((new, object, wanted));
                        } else {
                            assert_eq!(result, Err(CapError::Full));
                        }
                    }
                }
                3 => {
                    if !model.is_empty() {
                        let (h, _, _) = model.remove((next() as usize) % model.len());
                        assert_eq!(table.close(h), Ok(()));
                        dead.push(h);
                    }
                }
                _ => {
                    for &(h, object, held) in &model {
                        assert_eq!(table.lookup(h), Ok((object, held)));
                    }
                    for &h in dead.iter().rev().take(50) {
                        // a dead handle stays invalid for ever: generations never wrap (an exhausted slot is retired)
                        assert_eq!(table.lookup(h), Err(CapError::Invalid));
                    }
                }
            }
            assert_eq!(table.live(), model.len());
        }
    }
}
