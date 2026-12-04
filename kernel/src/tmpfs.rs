//! An in-memory file system: directories and files in a table of nodes, reached through capabilities (never through a global
//! path namespace). Pure logic on top of `alloc` (no `unsafe`), host-testable.
//!
//! Rules that matter for security: a path is resolved **relative to a directory capability** and may never leave it (`..` is
//! refused, there are no symbolic links and no absolute paths); names are bytes without `/`, at most `NAME_MAX` long, never `.`
//! or `..`; a node is freed only when no directory entry and no open capability points at it (an unlinked file stays readable
//! through the handles that already have it); a node identity is `(slot, serial)` so a stale handle cannot reach a recycled slot.
//! Memory is bounded: total file bytes, file size, nodes, directory entries.
#![allow(dead_code)]

#[cfg(test)]
extern crate alloc;

use alloc::vec::Vec;

/// Serialised form (records + CRC) and its crash-safe placement on a disk.
#[path = "fsimage.rs"]
pub mod image;
#[path = "fspersist.rs"]
pub mod persist;
#[cfg(test)]
#[path = "desktop_files.rs"]
mod desktop_files;


pub const NAME_MAX: usize = 63;
pub const PATH_MAX: usize = 255;
pub const MAX_NODES: usize = 256;
pub const MAX_ENTRIES: usize = 64;
pub const MAX_FILE: usize = 1 << 20;
pub const MAX_TOTAL: usize = 4 << 20;
pub const MAX_DEPTH: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeId {
    pub slot: u32,
    pub serial: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsError {
    /// Stale or never-issued node identity.
    Stale,
    NotFound,
    Exists,
    NotDir,
    IsDir,
    NotEmpty,
    /// Empty path, over-long name or path, `..`, a NUL byte, too deep.
    BadPath,
    /// Out of nodes, entries or bytes.
    NoSpace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub kind: Kind,
    pub size: usize,
    pub links: u32,
}

struct Entry {
    name: [u8; NAME_MAX],
    len: u8,
    child: u32,
}

/// Directory entry and positions kept until the VFS has committed a move.
pub(crate) struct MovedEntry {
    from: NodeId,
    from_index: usize,
    to: NodeId,
    to_index: usize,
    original: Entry,
}

struct Node {
    used: bool,
    serial: u32,
    kind: Kind,
    /// Directory entries pointing here (the root counts one: nothing can remove it).
    links: u32,
    /// Capabilities currently open on the node.
    opens: u32,
    data: Vec<u8>,
    entries: Vec<Entry>,
}

pub struct Fs {
    nodes: Vec<Node>,
    next_serial: u32,
    bytes: usize,
    namespace_revision: u64,
}

fn valid_name(name: &[u8]) -> bool {
    !name.is_empty() && name.len() <= NAME_MAX && name != b"." && name != b".." && !name.iter().any(|&b| b == b'/' || b == 0)
}

impl Fs {
    pub fn new() -> Fs {
        let mut fs = Fs { nodes: Vec::new(), next_serial: 1, bytes: 0, namespace_revision: 0 };
        let root = fs.alloc(Kind::Dir).expect("the first node always fits");
        fs.nodes[root as usize].links = 1;
        fs
    }

    pub fn root(&self) -> NodeId {
        NodeId { slot: 0, serial: self.nodes[0].serial }
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn live_nodes(&self) -> usize {
        self.nodes.iter().filter(|n| n.used).count()
    }

    pub(crate) fn next_serial(&self) -> u32 {
        self.next_serial
    }

    pub(crate) fn namespace_revision(&self) -> u64 {
        self.namespace_revision
    }

    /// A replacement tree invalidates any view built from the previous live namespace.
    pub(crate) fn rebase_namespace_revision(&mut self, previous: u64) {
        self.namespace_revision = previous.wrapping_add(1);
    }

    fn namespace_changed(&mut self) {
        self.namespace_revision = self.namespace_revision.wrapping_add(1);
    }

    fn alloc(&mut self, kind: Kind) -> Result<u32, FsError> {
        let slot = match self.nodes.iter().position(|n| !n.used) {
            Some(slot) => slot,
            None if self.nodes.len() < MAX_NODES => {
                self.nodes.push(Node { used: false, serial: 0, kind: Kind::File, links: 0, opens: 0, data: Vec::new(), entries: Vec::new() });
                self.nodes.len() - 1
            }
            None => return Err(FsError::NoSpace),
        };
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        let node = &mut self.nodes[slot];
        *node = Node { used: true, serial, kind, links: 0, opens: 0, data: Vec::new(), entries: Vec::new() };
        Ok(slot as u32)
    }

    fn node(&self, id: NodeId) -> Result<&Node, FsError> {
        self.nodes.get(id.slot as usize).filter(|n| n.used && n.serial == id.serial).ok_or(FsError::Stale)
    }

    fn node_mut(&mut self, id: NodeId) -> Result<&mut Node, FsError> {
        self.nodes.get_mut(id.slot as usize).filter(|n| n.used && n.serial == id.serial).ok_or(FsError::Stale)
    }

    fn id_of(&self, slot: u32) -> NodeId {
        NodeId { slot, serial: self.nodes[slot as usize].serial }
    }

    pub fn stat(&self, id: NodeId) -> Result<Stat, FsError> {
        let node = self.node(id)?;
        Ok(Stat { kind: node.kind, size: if node.kind == Kind::File { node.data.len() } else { node.entries.len() }, links: node.links })
    }

    pub fn lookup(&self, dir: NodeId, name: &[u8]) -> Result<NodeId, FsError> {
        let node = self.node(dir)?;
        if node.kind != Kind::Dir {
            return Err(FsError::NotDir);
        }
        if !valid_name(name) {
            return Err(FsError::BadPath);
        }
        node.entries
            .iter()
            .find(|e| &e.name[..e.len as usize] == name)
            .map(|e| self.id_of(e.child))
            .ok_or(FsError::NotFound)
    }

    /// Resolve `path` below `dir`: components separated by `/`, empty components and `.` skipped, `..` refused.
    pub fn walk(&self, dir: NodeId, path: &[u8]) -> Result<NodeId, FsError> {
        if path.len() > PATH_MAX || path.contains(&0) {
            return Err(FsError::BadPath);
        }
        let mut here = dir;
        self.node(here)?;
        let mut parts = path.split(|&b| b == b'/').filter(|part| !part.is_empty() && *part != b".");
        // The depth is judged on the whole path first: a deep path is malformed whether or not its first components exist.
        if parts.clone().count() > MAX_DEPTH || parts.clone().any(|part| part == b"..") {
            return Err(FsError::BadPath); // `..` is refused wherever it appears, even behind a component that does not exist
        }
        for part in &mut parts {
            here = self.lookup(here, part)?;
        }
        Ok(here)
    }

    /// Split `path` into the directory part (resolved) and the last name.
    pub fn walk_parent<'a>(&self, dir: NodeId, path: &'a [u8]) -> Result<(NodeId, &'a [u8]), FsError> {
        let trimmed = path.strip_suffix(b"/").unwrap_or(path);
        let (parent_path, name) = match trimmed.iter().rposition(|&b| b == b'/') {
            Some(at) => (&trimmed[..at], &trimmed[at + 1..]),
            None => (&trimmed[..0], trimmed),
        };
        if !valid_name(name) {
            return Err(FsError::BadPath);
        }
        let parent = self.walk(dir, parent_path)?;
        if self.node(parent)?.kind != Kind::Dir {
            return Err(FsError::NotDir);
        }
        Ok((parent, name))
    }

    pub fn create(&mut self, dir: NodeId, name: &[u8], kind: Kind) -> Result<NodeId, FsError> {
        if !valid_name(name) {
            return Err(FsError::BadPath);
        }
        let parent = self.node(dir)?;
        if parent.kind != Kind::Dir {
            return Err(FsError::NotDir);
        }
        if parent.entries.iter().any(|e| &e.name[..e.len as usize] == name) {
            return Err(FsError::Exists);
        }
        if parent.entries.len() >= MAX_ENTRIES {
            return Err(FsError::NoSpace);
        }
        let slot = self.alloc(kind)?;
        self.nodes[slot as usize].links = 1;
        let mut entry = Entry { name: [0; NAME_MAX], len: name.len() as u8, child: slot };
        entry.name[..name.len()].copy_from_slice(name);
        self.nodes[dir.slot as usize].entries.push(entry);
        self.namespace_changed();
        Ok(self.id_of(slot))
    }

    /// Move a linked node, keeping its identity and open handles. Nothing is overwritten.
    pub(crate) fn move_entry(
        &mut self, from: NodeId, name: &[u8], to: NodeId, new_name: &[u8],
    ) -> Result<MovedEntry, FsError> {
        let child = self.lookup(from, name)?;
        match self.lookup(to, new_name) {
            Ok(_) => return Err(FsError::Exists),
            Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let destination = &self.node(to)?.entries;
        if from != to && destination.len() == MAX_ENTRIES {
            return Err(FsError::NoSpace);
        }
        if self.node(child)?.kind == Kind::Dir {
            let mut pending = alloc::vec![child.slot];
            while let Some(slot) = pending.pop() {
                if slot == to.slot {
                    return Err(FsError::BadPath);
                }
                pending.extend(self.nodes[slot as usize].entries.iter().map(|entry| entry.child));
            }
        }
        let source = &self.nodes[from.slot as usize].entries;
        let from_index = source.iter().position(|entry| entry.child == child.slot).expect("linked source");
        let to_index = if from == to { from_index } else { destination.len() };
        if from != to {
            self.nodes[to.slot as usize].entries.try_reserve(1).map_err(|_| FsError::NoSpace)?;
        }
        let original = self.nodes[from.slot as usize].entries.remove(from_index);
        let mut entry = Entry { name: [0; NAME_MAX], len: new_name.len() as u8, child: child.slot };
        entry.name[..new_name.len()].copy_from_slice(new_name);
        self.nodes[to.slot as usize].entries.insert(to_index, entry);
        self.namespace_changed();
        Ok(MovedEntry { from, from_index, to, to_index, original })
    }

    /// Undo the move while the VFS lock is still held and neither directory has changed.
    pub(crate) fn undo_move(&mut self, moved: MovedEntry) {
        self.nodes[moved.to.slot as usize].entries.remove(moved.to_index);
        self.nodes[moved.from.slot as usize].entries.insert(moved.from_index, moved.original);
        self.namespace_changed();
    }

    /// Let the persistence layer see a snapshot without this entry and its subtree.
    pub(crate) fn without_entry<T>(
        &mut self, dir: NodeId, name: &[u8], snapshot: impl FnOnce(&Self) -> T,
    ) -> Result<T, FsError> {
        let child = self.lookup(dir, name)?;
        let entries = &mut self.nodes[dir.slot as usize].entries;
        let index = entries.iter().position(|entry| entry.child == child.slot).expect("linked entry");
        let entry = entries.remove(index);
        let result = snapshot(self);
        self.nodes[dir.slot as usize].entries.insert(index, entry);
        Ok(result)
    }

    /// Permanently unlink a subtree. Open files live until their last capability closes.
    pub(crate) fn unlink_tree(&mut self, dir: NodeId, name: &[u8]) -> Result<(), FsError> {
        let child = self.lookup(dir, name)?;
        let mut pending = [0; MAX_NODES];
        pending[0] = child.slot;
        let mut len = 1;
        self.nodes[dir.slot as usize].entries.retain(|entry| entry.child != child.slot);
        while len != 0 {
            len -= 1;
            let slot = pending[len];
            let node = &mut self.nodes[slot as usize];
            for entry in core::mem::take(&mut node.entries) {
                pending[len] = entry.child;
                len += 1;
            }
            node.links -= 1;
            self.collect(slot);
        }
        self.namespace_changed();
        Ok(())
    }

    /// Remove the directory entry `name`; a directory must be empty. The node itself goes when nothing refers to it any more.
    pub fn unlink(&mut self, dir: NodeId, name: &[u8]) -> Result<(), FsError> {
        let child = self.lookup(dir, name)?;
        if self.node(child)?.kind == Kind::Dir && !self.node(child)?.entries.is_empty() {
            return Err(FsError::NotEmpty);
        }
        let parent = self.node_mut(dir)?;
        parent.entries.retain(|e| e.child != child.slot);
        self.nodes[child.slot as usize].links -= 1;
        self.collect(child.slot);
        self.namespace_changed();
        Ok(())
    }

    fn collect(&mut self, slot: u32) {
        let node = &mut self.nodes[slot as usize];
        if node.used && node.links == 0 && node.opens == 0 {
            self.bytes -= node.data.len();
            *node = Node { used: false, serial: node.serial, kind: Kind::File, links: 0, opens: 0, data: Vec::new(), entries: Vec::new() };
        }
    }

    /// A capability now refers to the node (it survives `unlink` while open).
    pub fn open(&mut self, id: NodeId) -> Result<(), FsError> {
        self.node_mut(id)?.opens += 1;
        Ok(())
    }

    pub fn close(&mut self, id: NodeId) {
        if let Ok(node) = self.node_mut(id) {
            node.opens = node.opens.saturating_sub(1);
            self.collect(id.slot);
        }
    }

    pub fn read(&self, id: NodeId, offset: usize, out: &mut [u8]) -> Result<usize, FsError> {
        let node = self.node(id)?;
        if node.kind != Kind::File {
            return Err(FsError::IsDir);
        }
        let end = node.data.len();
        if offset >= end {
            return Ok(0);
        }
        let count = out.len().min(end - offset);
        out[..count].copy_from_slice(&node.data[offset..offset + count]);
        Ok(count)
    }

    /// Write at `offset`, growing the file (a gap is zero filled). All or nothing: nothing changes when it would not fit.
    pub fn write(&mut self, id: NodeId, offset: usize, data: &[u8]) -> Result<usize, FsError> {
        let node = self.node(id)?;
        if node.kind != Kind::File {
            return Err(FsError::IsDir);
        }
        let end = offset.checked_add(data.len()).ok_or(FsError::NoSpace)?;
        if end > MAX_FILE {
            return Err(FsError::NoSpace);
        }
        let growth = end.saturating_sub(node.data.len());
        if self.bytes + growth > MAX_TOTAL {
            return Err(FsError::NoSpace);
        }
        let node = &mut self.nodes[id.slot as usize];
        if end > node.data.len() {
            node.data.resize(end, 0);
        }
        node.data[offset..end].copy_from_slice(data);
        self.bytes += growth;
        Ok(data.len())
    }

    pub fn truncate(&mut self, id: NodeId, size: usize) -> Result<(), FsError> {
        let node = self.node(id)?;
        if node.kind != Kind::File {
            return Err(FsError::IsDir);
        }
        if size > MAX_FILE {
            return Err(FsError::NoSpace);
        }
        let old = node.data.len();
        if size > old && self.bytes + (size - old) > MAX_TOTAL {
            return Err(FsError::NoSpace);
        }
        self.nodes[id.slot as usize].data.resize(size, 0);
        self.bytes = self.bytes - old + size;
        Ok(())
    }

    /// The `index`-th entry name of a directory (stable between modifications), with its kind.
    pub fn readdir(&self, dir: NodeId, index: usize) -> Result<Option<(&[u8], Kind)>, FsError> {
        let node = self.node(dir)?;
        if node.kind != Kind::Dir {
            return Err(FsError::NotDir);
        }
        Ok(node.entries.get(index).map(|e| (&e.name[..e.len as usize], self.nodes[e.child as usize].kind)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fs() -> (Fs, NodeId) {
        let fs = Fs::new();
        let root = fs.root();
        (fs, root)
    }

    #[test]
    fn create_walk_read_write() {
        let (mut fs, root) = fs();
        let bin = fs.create(root, b"bin", Kind::Dir).unwrap();
        let file = fs.create(bin, b"hello", Kind::File).unwrap();
        assert_eq!(fs.write(file, 0, b"hello world").unwrap(), 11);
        assert_eq!(fs.walk(root, b"bin/hello"), Ok(file));
        assert_eq!(fs.walk(root, b"/bin//./hello/"), Ok(file), "empty components, `.` and a trailing slash are ignored");
        let mut out = [0u8; 32];
        assert_eq!(fs.read(file, 6, &mut out).unwrap(), 5);
        assert_eq!(&out[..5], b"world");
        assert_eq!(fs.read(file, 11, &mut out).unwrap(), 0);
        assert_eq!(fs.read(file, 999, &mut out).unwrap(), 0);
        assert_eq!(fs.stat(file), Ok(Stat { kind: Kind::File, size: 11, links: 1 }));
        // a write past the end leaves a zero-filled gap
        fs.write(file, 20, b"!").unwrap();
        assert_eq!(fs.stat(file).unwrap().size, 21);
        assert_eq!(fs.read(file, 11, &mut out[..9]).unwrap(), 9);
        assert_eq!(&out[..9], &[0; 9]);
    }

    #[test]
    fn a_reextended_file_does_not_publish_its_old_tail() {
        let (mut fs, root) = fs();
        let file = fs.create(root, b"document", Kind::File).unwrap();
        fs.write(file, 0, b"ABancien").unwrap();
        fs.truncate(file, 2).unwrap();
        fs.truncate(file, 8).unwrap();

        let restored = image::deserialize(&image::serialize(&fs)).unwrap();
        let restored_file = restored.lookup(restored.root(), b"document").unwrap();
        for (tree, id) in [(&fs, file), (&restored, restored_file)] {
            let mut bytes = [0xff; 8];
            assert_eq!(tree.read(id, 0, &mut bytes), Ok(8));
            assert_eq!(&bytes, b"AB\0\0\0\0\0\0");
        }
    }

    #[test]
    fn paths_cannot_escape_or_be_malformed() {
        let (mut fs, root) = fs();
        let dir = fs.create(root, b"d", Kind::Dir).unwrap();
        fs.create(root, b"secret", Kind::File).unwrap();
        assert_eq!(fs.walk(dir, b".."), Err(FsError::BadPath));
        assert_eq!(fs.walk(dir, b"../secret"), Err(FsError::BadPath));
        assert_eq!(fs.walk(dir, b"x/../../secret"), Err(FsError::BadPath));
        assert_eq!(fs.walk(dir, b"a\0b"), Err(FsError::BadPath));
        assert_eq!(fs.walk(dir, &[b'a'; PATH_MAX + 1]), Err(FsError::BadPath));
        assert_eq!(fs.walk(dir, b"/secret"), Err(FsError::NotFound), "an absolute path is relative to the capability, not to the root");
        assert_eq!(fs.create(root, b"..", Kind::Dir), Err(FsError::BadPath));
        assert_eq!(fs.create(root, b".", Kind::Dir), Err(FsError::BadPath));
        assert_eq!(fs.create(root, b"", Kind::File), Err(FsError::BadPath));
        assert_eq!(fs.create(root, b"a/b", Kind::File), Err(FsError::BadPath));
        assert_eq!(fs.create(root, &[b'n'; NAME_MAX + 1], Kind::File), Err(FsError::BadPath));
        let deep = b"a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a";
        assert_eq!(fs.walk(root, deep), Err(FsError::BadPath), "more than MAX_DEPTH components");
    }

    #[test]
    fn exists_notdir_isdir_notempty() {
        let (mut fs, root) = fs();
        let dir = fs.create(root, b"d", Kind::Dir).unwrap();
        let file = fs.create(dir, b"f", Kind::File).unwrap();
        assert_eq!(fs.create(root, b"d", Kind::File), Err(FsError::Exists));
        assert_eq!(fs.create(file, b"x", Kind::File), Err(FsError::NotDir));
        assert_eq!(fs.lookup(file, b"x"), Err(FsError::NotDir));
        assert_eq!(fs.write(dir, 0, b"x"), Err(FsError::IsDir));
        assert_eq!(fs.read(dir, 0, &mut [0; 1]), Err(FsError::IsDir));
        assert_eq!(fs.unlink(root, b"d"), Err(FsError::NotEmpty));
        assert_eq!(fs.unlink(dir, b"f"), Ok(()));
        assert_eq!(fs.unlink(root, b"d"), Ok(()));
        assert_eq!(fs.unlink(root, b"d"), Err(FsError::NotFound));
        assert_eq!(fs.live_nodes(), 1, "only the root is left");
    }

    #[test]
    fn an_unlinked_file_lives_while_open_and_its_slot_is_not_confused() {
        let (mut fs, root) = fs();
        let file = fs.create(root, b"f", Kind::File).unwrap();
        fs.write(file, 0, b"data").unwrap();
        fs.open(file).unwrap();
        fs.unlink(root, b"f").unwrap();
        assert_eq!(fs.walk(root, b"f"), Err(FsError::NotFound));
        let mut out = [0u8; 4];
        assert_eq!(fs.read(file, 0, &mut out), Ok(4), "still readable through the open handle");
        assert_eq!(fs.bytes(), 4);
        fs.close(file);
        assert_eq!((fs.live_nodes(), fs.bytes()), (1, 0), "the last close frees the node and its bytes");
        // the slot is reused by a new node: the old identity is stale
        let newer = fs.create(root, b"g", Kind::File).unwrap();
        assert_eq!(newer.slot, file.slot);
        assert_ne!(newer.serial, file.serial);
        assert_eq!(fs.read(file, 0, &mut out), Err(FsError::Stale));
        assert_eq!(fs.write(file, 0, b"x"), Err(FsError::Stale));
        assert_eq!(fs.stat(file), Err(FsError::Stale));
    }

    #[test]
    fn limits_are_enforced_without_partial_effects() {
        let (mut fs, root) = fs();
        let file = fs.create(root, b"big", Kind::File).unwrap();
        let chunk = alloc::vec![1u8; MAX_FILE];
        assert_eq!(fs.write(file, 0, &chunk), Ok(MAX_FILE));
        assert_eq!(fs.write(file, MAX_FILE, b"x"), Err(FsError::NoSpace), "past the file size limit");
        assert_eq!(fs.write(file, usize::MAX, b"x"), Err(FsError::NoSpace), "offset overflow");
        assert_eq!(fs.stat(file).unwrap().size, MAX_FILE);
        // total bytes: four files of MAX_FILE fill MAX_TOTAL, a fifth byte does not fit anywhere
        for name in [&b"b"[..], b"c", b"d"] {
            let f = fs.create(root, name, Kind::File).unwrap();
            fs.write(f, 0, &chunk).unwrap();
        }
        assert_eq!(fs.bytes(), MAX_TOTAL);
        let extra = fs.create(root, b"e", Kind::File).unwrap();
        assert_eq!(fs.write(extra, 0, b"x"), Err(FsError::NoSpace));
        assert_eq!(fs.stat(extra).unwrap().size, 0, "a refused write changed nothing");
        assert_eq!(fs.truncate(extra, 1), Err(FsError::NoSpace));
        // overwriting inside an existing file needs no new space
        assert_eq!(fs.write(file, 0, b"zz"), Ok(2));
        assert_eq!(fs.truncate(file, 10), Ok(()));
        assert_eq!(fs.bytes(), MAX_TOTAL - MAX_FILE + 10);
        assert_eq!(fs.write(extra, 0, b"x"), Ok(1), "truncation gave the space back");
    }

    #[test]
    fn directory_and_node_limits() {
        let (mut fs, root) = fs();
        for i in 0..MAX_ENTRIES {
            fs.create(root, format!("f{i}").as_bytes(), Kind::File).unwrap();
        }
        assert_eq!(fs.create(root, b"one-too-many", Kind::File), Err(FsError::NoSpace));
        let mut count = 0;
        while let Ok(Some(_)) = fs.readdir(root, count) {
            count += 1;
        }
        assert_eq!(count, MAX_ENTRIES);
        let sub = fs.create(root, b"x", Kind::Dir);
        assert!(sub.is_err());
        fs.unlink(root, b"f0").unwrap();
        let sub = fs.create(root, b"x", Kind::Dir).unwrap();
        // fill the node table through nested directories
        let mut made = fs.live_nodes();
        let mut dir = sub;
        'outer: loop {
            for i in 0..MAX_ENTRIES {
                match fs.create(dir, format!("n{i}").as_bytes(), Kind::Dir) {
                    Ok(next) => {
                        made += 1;
                        dir = next;
                        if made > MAX_NODES + 1 {
                            panic!("node limit not enforced");
                        }
                        continue 'outer;
                    }
                    Err(FsError::NoSpace) => break 'outer,
                    Err(e) => panic!("{e:?}"),
                }
            }
        }
        assert_eq!(fs.live_nodes(), MAX_NODES);
    }

    #[test]
    fn readdir_lists_names_and_kinds() {
        let (mut fs, root) = fs();
        fs.create(root, b"a", Kind::File).unwrap();
        fs.create(root, b"b", Kind::Dir).unwrap();
        assert_eq!(fs.readdir(root, 0), Ok(Some((&b"a"[..], Kind::File))));
        assert_eq!(fs.readdir(root, 1), Ok(Some((&b"b"[..], Kind::Dir))));
        assert_eq!(fs.readdir(root, 2), Ok(None));
        let file = fs.lookup(root, b"a").unwrap();
        assert_eq!(fs.readdir(file, 0), Err(FsError::NotDir));
    }

    #[test]
    fn walk_parent_splits_the_last_component() {
        let (mut fs, root) = fs();
        let d = fs.create(root, b"d", Kind::Dir).unwrap();
        assert_eq!(fs.walk_parent(root, b"d/name"), Ok((d, &b"name"[..])));
        assert_eq!(fs.walk_parent(root, b"name"), Ok((root, &b"name"[..])));
        assert_eq!(fs.walk_parent(root, b"d/sub/"), Ok((d, &b"sub"[..])));
        assert_eq!(fs.walk_parent(root, b"d/.."), Err(FsError::BadPath));
        assert_eq!(fs.walk_parent(root, b"missing/x"), Err(FsError::NotFound));
        assert_eq!(fs.walk_parent(root, b""), Err(FsError::BadPath));
        assert_eq!(fs.walk_parent(root, b"/"), Err(FsError::BadPath));
    }

    #[test]
    fn fuzz_against_a_model() {
        use std::collections::BTreeMap;
        let (mut fs, root) = fs();
        let mut model: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
        let mut state = 0xdead_beef_1234_5678u64;
        let mut rnd = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..20_000 {
            let name = format!("f{}", rnd() % 12).into_bytes();
            match rnd() % 5 {
                0 => {
                    let r = fs.create(root, &name, Kind::File);
                    assert_eq!(r.is_ok(), !model.contains_key(&name));
                    if r.is_ok() {
                        model.insert(name, Vec::new());
                    }
                }
                1 => {
                    let r = fs.unlink(root, &name);
                    assert_eq!(r.is_ok(), model.remove(&name).is_some());
                }
                2 => {
                    let data: Vec<u8> = (0..rnd() % 200).map(|_| rnd() as u8).collect();
                    let offset = (rnd() % 300) as usize;
                    if let Ok(id) = fs.walk(root, &name) {
                        fs.write(id, offset, &data).unwrap();
                        let m = model.get_mut(&name).unwrap();
                        if !data.is_empty() || offset > m.len() {
                            if m.len() < offset + data.len() { m.resize(offset + data.len(), 0); }
                            m[offset..offset + data.len()].copy_from_slice(&data);
                        }
                    } else {
                        assert!(!model.contains_key(&name));
                    }
                }
                _ => {
                    if let Ok(id) = fs.walk(root, &name) {
                        let m = &model[&name];
                        let mut out = vec![0u8; m.len() + 5];
                        let n = fs.read(id, 0, &mut out).unwrap();
                        assert_eq!(&out[..n], &m[..]);
                    }
                }
            }
        }
        assert_eq!(fs.bytes(), model.values().map(Vec::len).sum::<usize>());
    }
}
