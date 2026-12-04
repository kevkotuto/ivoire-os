//! Open files: a file node plus a cursor, shared by every capability that was duplicated or inherited from the same open.
//! Pure (`core` only, no `unsafe`); the kernel (`vfs.rs`) owns the one table and does the I/O.
//!
//! This is what `read`/`write` on a file capability act on, so that a shell can hand a file to a child as its stdin or stdout
//! (`cmd < f > g`): the child just reads and writes. Two opens of the same file have two cursors (the usual semantics); a
//! capability copied by `cap_dup` or passed to a child shares the cursor: a parent that writes, starts a child that
//! writes through the capability it was given, then writes again gets the three pieces one after the other. Identity is `(slot, serial)` like pipes and processes: a stale handle never reaches a recycled entry.
//! The table holds one reference on the file node for as long as the entry lives (`release` hands the node back to its caller
//! when the last capability goes).
#![allow(dead_code)]

pub const MAX_OPEN: usize = 64;

/// The file node an entry is about (the file system's `NodeId`, kept as plain numbers so that this module stands alone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeRef {
    pub slot: u32,
    pub serial: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId {
    pub slot: u8,
    pub serial: u32,
}

#[derive(Clone, Copy)]
struct Entry {
    used: bool,
    serial: u32,
    node: NodeRef,
    cursor: u64,
    append: bool,
    refs: u32,
}

const EMPTY: Entry = Entry { used: false, serial: 0, node: NodeRef { slot: 0, serial: 0 }, cursor: 0, append: false, refs: 0 };

/// What `get` reports: the node, where the next read or write starts, and whether writes go to the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub node: NodeRef,
    pub cursor: u64,
    pub append: bool,
}

pub struct Table {
    entries: [Entry; MAX_OPEN],
    next_serial: u32,
}

impl Table {
    pub const fn new() -> Table {
        Table { entries: [EMPTY; MAX_OPEN], next_serial: 1 }
    }

    /// A new open with one reference (the capability the caller is about to create). `None` when the table is full.
    pub fn create(&mut self, node: NodeRef, append: bool) -> Option<FileId> {
        let slot = self.entries.iter().position(|e| !e.used)?;
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        self.entries[slot] = Entry { used: true, serial, node, cursor: 0, append, refs: 1 };
        Some(FileId { slot: slot as u8, serial })
    }

    fn entry(&mut self, id: FileId) -> Option<&mut Entry> {
        self.entries.get_mut(id.slot as usize).filter(|e| e.used && e.serial == id.serial)
    }

    /// One more capability refers to the open (`cap_dup`, a child's inherited capability).
    pub fn retain(&mut self, id: FileId) {
        if let Some(entry) = self.entry(id) {
            entry.refs += 1;
        }
    }

    /// A capability is gone. When it was the last one the entry is freed and its node is returned, so the caller can drop the
    /// reference the entry held on it.
    pub fn release(&mut self, id: FileId) -> Option<NodeRef> {
        let entry = self.entry(id)?;
        entry.refs -= 1;
        if entry.refs == 0 {
            entry.used = false;
            return Some(entry.node);
        }
        None
    }

    pub fn get(&mut self, id: FileId) -> Option<View> {
        self.entry(id).map(|e| View { node: e.node, cursor: e.cursor, append: e.append })
    }

    pub fn set_cursor(&mut self, id: FileId, cursor: u64) {
        if let Some(entry) = self.entry(id) {
            entry.cursor = cursor;
        }
    }

    pub fn used(&self) -> usize {
        self.entries.iter().filter(|e| e.used).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE: NodeRef = NodeRef { slot: 3, serial: 7 };

    #[test]
    fn create_get_and_cursor() {
        let mut table = Table::new();
        let id = table.create(NODE, false).unwrap();
        assert_eq!(table.get(id), Some(View { node: NODE, cursor: 0, append: false }));
        table.set_cursor(id, 42);
        assert_eq!(table.get(id).unwrap().cursor, 42);
        assert_eq!(table.used(), 1);
    }

    #[test]
    fn append_flag_is_kept() {
        let mut table = Table::new();
        let id = table.create(NODE, true).unwrap();
        assert!(table.get(id).unwrap().append);
    }

    #[test]
    fn a_shared_open_shares_its_cursor() {
        let mut table = Table::new();
        let id = table.create(NODE, false).unwrap();
        table.retain(id); // cap_dup or a child's copy: the same FileId
        table.set_cursor(id, 10);
        assert_eq!(table.get(id).unwrap().cursor, 10);
    }

    #[test]
    fn two_opens_have_two_cursors() {
        let mut table = Table::new();
        let a = table.create(NODE, false).unwrap();
        let b = table.create(NODE, false).unwrap();
        table.set_cursor(a, 5);
        assert_eq!(table.get(b).unwrap().cursor, 0);
        assert_ne!(a, b);
    }

    #[test]
    fn the_node_comes_back_only_with_the_last_reference() {
        let mut table = Table::new();
        let id = table.create(NODE, false).unwrap();
        table.retain(id);
        table.retain(id);
        assert_eq!(table.release(id), None);
        assert_eq!(table.release(id), None);
        assert_eq!(table.used(), 1);
        assert_eq!(table.release(id), Some(NODE));
        assert_eq!(table.used(), 0);
    }

    #[test]
    fn a_stale_handle_never_reaches_a_recycled_entry() {
        let mut table = Table::new();
        let old = table.create(NODE, false).unwrap();
        assert_eq!(table.release(old), Some(NODE));
        let new = table.create(NodeRef { slot: 9, serial: 9 }, true).unwrap();
        assert_eq!(new.slot, old.slot, "the slot is reused");
        assert_ne!(new.serial, old.serial);
        assert_eq!(table.get(old), None);
        table.retain(old); // ignored
        table.set_cursor(old, 99); // ignored
        assert_eq!(table.release(old), None);
        assert_eq!(table.get(new), Some(View { node: NodeRef { slot: 9, serial: 9 }, cursor: 0, append: true }));
        assert_eq!(table.used(), 1);
    }

    #[test]
    fn a_double_release_does_not_free_somebody_elses_open() {
        let mut table = Table::new();
        let id = table.create(NODE, false).unwrap();
        assert_eq!(table.release(id), Some(NODE));
        assert_eq!(table.release(id), None);
        let other = table.create(NODE, false).unwrap();
        assert_eq!(table.release(id), None);
        assert!(table.get(other).is_some());
    }

    #[test]
    fn a_fresh_entry_starts_at_zero_whatever_the_slot_held_before() {
        let mut table = Table::new();
        let first = table.create(NODE, true).unwrap();
        table.set_cursor(first, 1000);
        table.release(first);
        let second = table.create(NODE, false).unwrap();
        assert_eq!(table.get(second), Some(View { node: NODE, cursor: 0, append: false }));
    }

    #[test]
    fn the_table_fills_up_and_recovers() {
        let mut table = Table::new();
        let ids: std::vec::Vec<_> = (0..MAX_OPEN).map(|_| table.create(NODE, false).unwrap()).collect();
        assert_eq!(table.create(NODE, false), None);
        assert_eq!(table.used(), MAX_OPEN);
        assert_eq!(table.release(ids[10]), Some(NODE));
        let again = table.create(NODE, false).unwrap();
        assert_eq!(again.slot, 10);
        for id in ids.iter().filter(|id| id.slot != 10) {
            assert_eq!(table.release(*id), Some(NODE));
        }
        assert_eq!(table.used(), 1);
    }

    #[test]
    fn serials_are_never_zero_and_never_repeat_soon() {
        let mut table = Table::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..1000 {
            let id = table.create(NODE, false).unwrap();
            assert_ne!(id.serial, 0);
            assert!(seen.insert(id.serial));
            table.release(id);
        }
    }
}
