//! The desktop's personal directory and restorable trash, backed by the native VFS.
use alloc::string::String;
use alloc::vec::Vec;

#[cfg(test)]
use super as tmpfs;
#[cfg(not(test))]
use crate::tmpfs;
use tmpfs::{Fs, FsError, Kind, MAX_NODES, NAME_MAX, NodeId};

const HOME: &[u8] = b"home";
const BIN: &[u8] = b".bac-ivoire";
const ORIGIN: &[u8] = b"chemin";
const OBJECT: &[u8] = b"objet";
const MAX_PATH: usize = MAX_NODES * (NAME_MAX + 1);
const MAX_PREVIEW: usize = 4096;

/// Fold case and French diacritics for matching, while leaving the displayed name intact.
pub(crate) fn folded(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for ch in text.chars().flat_map(char::to_lowercase) {
        let base = match ch {
            'à' | 'â' | 'ä' => 'a',
            'ç' => 'c',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ÿ' => 'y',
            'æ' => {
                result.push_str("ae");
                continue;
            }
            'œ' => {
                result.push_str("oe");
                continue;
            }
            '\u{0300}' | '\u{0301}' | '\u{0302}' | '\u{0308}' | '\u{0327}' => continue,
            other => other,
        };
        result.push(base);
    }
    result
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub name: Vec<u8>,
    /// Relative to the personal directory, or the bucket's opaque key in the trash.
    pub path: Vec<u8>,
    pub kind: Kind,
    pub original_path: Option<Vec<u8>>,
}

struct IndexedEntry {
    normalized_name: String,
    normalized_path: String,
    entry: Entry,
}

/// A desktop session's name index. Paths and normalized names are reused between keystrokes.
pub(crate) struct Index {
    revision: Option<u64>,
    entries: Vec<IndexedEntry>,
}

impl Index {
    pub(crate) const fn new() -> Self {
        Self {
            revision: None,
            entries: Vec::new(),
        }
    }

    fn refresh(&mut self, fs: &mut Fs) -> Result<(), FsError> {
        if self.revision == Some(fs.namespace_revision()) {
            return Ok(());
        }
        let home = ensure_home(fs)?;
        self.entries = index_entries(fs, home)?;
        self.revision = Some(fs.namespace_revision());
        Ok(())
    }

    fn matches(&self, query: &str) -> Vec<Entry> {
        // Match terms in any order. A folder alone must not flood the result
        // list with its descendants. Explicit paths may also match directly.
        let mut terms = query.split_whitespace().peekable();
        if terms.peek().is_none() { return Vec::new(); }
        let mut hits = Vec::new();
        for item in &self.entries {
            let name = item.normalized_name.as_str();
            let rank = if name == query { 0 }
                else if name.split_once('.').is_some_and(|(stem,_)| stem == query) { 1 }
                else if name.starts_with(query) { 2 }
                else if name.contains(query) { 3 }
                else if terms.clone().all(|t| name.contains(t)) { 4 }
                else if (query.contains('/') || terms.clone().any(|t| name.contains(t)))
                    && terms.clone().all(|t| item.normalized_path.contains(t)) { 5 }
                else { continue };
            hits.push((rank, item));
        }
        hits.sort_unstable_by_key(|(rank, item)| (*rank, item.normalized_name.len(),
            &item.normalized_path, &item.entry.path));
        hits.into_iter().map(|(_,item)| item.entry.clone()).collect()
    }

    #[cfg(not(test))]
    pub(crate) fn search(&mut self, query: &str) -> Result<Vec<Entry>, u64> {
        let query = folded(query.trim());
        if query.is_empty() {
            return Ok(Vec::new());
        }
        vfs::with_fs(|fs| self.refresh(fs)).map_err(vfs::fs_errno)?;
        Ok(self.matches(&query))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Error {
    Filesystem(FsError),
    Commit(u64),
}

impl From<FsError> for Error {
    fn from(error: FsError) -> Self {
        Self::Filesystem(error)
    }
}

#[cfg(not(test))]
impl Error {
    fn errno(self) -> u64 {
        match self {
            Self::Filesystem(error) => crate::vfs::fs_errno(error),
            Self::Commit(error) => error,
        }
    }
}

fn directory(fs: &Fs, node: NodeId) -> Result<NodeId, FsError> {
    if fs.stat(node)?.kind != Kind::Dir {
        return Err(FsError::NotDir);
    }
    Ok(node)
}

pub(crate) fn ensure_home(fs: &mut Fs) -> Result<NodeId, FsError> {
    let root = fs.root();
    match fs.lookup(root, HOME) {
        Ok(node) => directory(fs, node),
        Err(FsError::NotFound) => {
            let home = fs.create(root, HOME, Kind::Dir)?;
            // An existing personal directory is never repopulated.
            let _ = fs.create(home, b"Documents", Kind::Dir);
            let _ = fs.create(home, "Téléchargements".as_bytes(), Kind::Dir);
            if let Ok(note) = fs.create(home, b"Bienvenue.txt", Kind::File) {
                let _ = fs.write(
                    note,
                    0,
                    "Bienvenue dans ivOS.\nNavi présente vos fichiers personnels.\n"
                        .as_bytes(),
                );
            }
            Ok(home)
        }
        Err(error) => Err(error),
    }
}

fn validate_path(path: &[u8]) -> Result<(), FsError> {
    if path.is_empty() {
        return Ok(());
    }
    if path.len() > MAX_PATH || path.split(|&byte| byte == b'/').next() == Some(BIN) {
        return Err(FsError::BadPath);
    }
    for part in path.split(|&byte| byte == b'/') {
        if part.is_empty()
            || part.len() > NAME_MAX
            || part == b"."
            || part == b".."
            || part.contains(&0)
        {
            return Err(FsError::BadPath);
        }
    }
    Ok(())
}

fn resolve(fs: &Fs, home: NodeId, path: &[u8]) -> Result<NodeId, FsError> {
    validate_path(path)?;
    if path.is_empty() {
        return Ok(home);
    }
    path.split(|&byte| byte == b'/')
        .try_fold(home, |dir, name| fs.lookup(dir, name))
}

fn split_path(path: &[u8]) -> Result<(&[u8], &[u8]), FsError> {
    validate_path(path)?;
    if path.is_empty() {
        return Err(FsError::BadPath);
    }
    match path.iter().rposition(|&byte| byte == b'/') {
        Some(index) => Ok((&path[..index], &path[index + 1..])),
        None => Ok((b"", path)),
    }
}

fn join_path(parent: &[u8], name: &[u8]) -> Vec<u8> {
    let mut path = parent.to_vec();
    if !parent.is_empty() {
        path.push(b'/');
    }
    path.extend_from_slice(name);
    path
}

fn list_at(fs: &Fs, home: NodeId, path: &[u8]) -> Result<Vec<Entry>, FsError> {
    let dir = resolve(fs, home, path)?;
    let mut entries = Vec::new();
    let mut index = 0;
    while let Some((name, kind)) = fs.readdir(dir, index)? {
        index += 1;
        if dir == home && name == BIN {
            continue;
        }
        entries.push(Entry {
            name: name.to_vec(),
            path: join_path(path, name),
            kind,
            original_path: None,
        });
    }
    order(&mut entries);
    Ok(entries)
}

fn order(entries: &mut [Entry]) {
    entries.sort_unstable_by(|a, b| {
        (a.kind == Kind::File, &a.name, &a.path).cmp(&(b.kind == Kind::File, &b.name, &b.path))
    });
}

fn index_entries(fs: &Fs, home: NodeId) -> Result<Vec<IndexedEntry>, FsError> {
    let mut pending = alloc::vec![(home, Vec::new())];
    let mut entries = Vec::new();
    while let Some((dir, path)) = pending.pop() {
        let mut index = 0;
        while let Some((name, kind)) = fs.readdir(dir, index)? {
            index += 1;
            if dir == home && name == BIN {
                continue;
            }
            let child_path = join_path(&path, name);
            if kind == Kind::Dir {
                pending.push((fs.lookup(dir, name)?, child_path.clone()));
            }
            entries.push(Entry {
                name: name.to_vec(),
                path: child_path,
                kind,
                original_path: None,
            });
        }
    }
    order(&mut entries);
    Ok(entries
        .into_iter()
        .map(|entry| IndexedEntry {
            normalized_path: folded(&String::from_utf8_lossy(&entry.path)),
            normalized_name: folded(&String::from_utf8_lossy(&entry.name)),
            entry,
        })
        .collect())
}

fn preview_at(fs: &Fs, home: NodeId, path: &[u8]) -> Result<Vec<u8>, FsError> {
    let node = resolve(fs, home, path)?;
    let stat = fs.stat(node)?;
    if stat.kind != Kind::File {
        return Err(FsError::IsDir);
    }
    let mut data = alloc::vec![0; stat.size.min(MAX_PREVIEW)];
    let count = fs.read(node, 0, &mut data)?;
    data.truncate(count);
    Ok(data)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transfer {
    Copy,
    Cut,
}

#[derive(PartialEq, Eq)]
struct SavedNode {
    parent: usize,
    name: Vec<u8>,
    kind: Kind,
    bytes: Vec<u8>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct FileClip {
    pub(crate) path: Vec<u8>,
    pub(crate) mode: Transfer,
    node: NodeId,
    snapshot: Vec<SavedNode>,
}

/// Use an unused sibling name and keep the filename extension when space permits.
fn duplicate_name(fs: &Fs, dir: NodeId, name: &[u8]) -> Result<Vec<u8>, FsError> {
    let dot = name
        .iter()
        .rposition(|&b| b == b'.')
        .filter(|i| *i != 0)
        .unwrap_or(name.len());
    let (stem, extension) = name.split_at(dot);
    for index in 1..=tmpfs::MAX_ENTRIES + 1 {
        let suffix = if index == 1 {
            String::from(" (copie)")
        } else {
            alloc::format!(" (copie {index})")
        };
        let extension = if extension.len() + suffix.len() < NAME_MAX {
            extension
        } else {
            &[]
        };
        let mut end = stem.len().min(NAME_MAX - suffix.len() - extension.len());
        if let Ok(text) = core::str::from_utf8(stem) {
            while !text.is_char_boundary(end) {
                end -= 1;
            }
        }
        let mut candidate = stem[..end].to_vec();
        candidate.extend_from_slice(suffix.as_bytes());
        candidate.extend_from_slice(extension);
        match fs.lookup(dir, &candidate) {
            Err(FsError::NotFound) => return Ok(candidate),
            Ok(_) => {}
            Err(error) => return Err(error),
        }
    }
    Err(FsError::NoSpace)
}

impl FileClip {
    fn capture(fs: &Fs, home: NodeId, path: &[u8], mode: Transfer) -> Result<Self, FsError> {
        split_path(path)?;
        let node = resolve(fs, home, path)?;
        let mut snapshot = Vec::new();
        if mode == Transfer::Copy {
            // Parents precede their children, so both capture and restore avoid recursion.
            let mut pending = alloc::vec![(node, 0, Vec::new())];
            while let Some((id, parent, name)) = pending.pop() {
                let stat = fs.stat(id)?;
                let mut bytes = Vec::new();
                if stat.kind == Kind::File {
                    bytes.try_reserve_exact(stat.size).map_err(|_| FsError::NoSpace)?;
                    bytes.resize(stat.size, 0);
                    if fs.read(id, 0, &mut bytes)? != stat.size { return Err(FsError::Stale); }
                } else {
                    for index in (0..stat.size).rev() {
                        let (child, _) = fs.readdir(id, index)?.ok_or(FsError::Stale)?;
                        pending.push((fs.lookup(id, child)?, snapshot.len(), child.to_vec()));
                    }
                }
                snapshot.push(SavedNode { parent, name, kind: stat.kind, bytes });
            }
        }
        Ok(Self { path: path.to_vec(), mode, node, snapshot })
    }

    pub(crate) fn storage_bytes(&self) -> usize {
        self.path.capacity() + self.snapshot.capacity() * core::mem::size_of::<SavedNode>()
            + self.snapshot.iter().map(|node| node.bytes.capacity() + node.name.capacity()).sum::<usize>()
    }

    fn rename_at(
        &self,
        fs: &mut Fs,
        home: NodeId,
        name: &[u8],
        commit: impl FnOnce(&Fs) -> Result<(), u64>,
    ) -> Result<(), Error> {
        let (parent_path, old) = split_path(&self.path)?;
        validate_path(&join_path(parent_path, name))?;
        let parent = resolve(fs, home, parent_path)?;
        if fs.lookup(parent, old)? != self.node {
            return Err(FsError::Stale.into());
        }
        if old == name {
            return Ok(());
        }
        let moved = fs.move_entry(parent, old, parent, name)?;
        if let Err(error) = commit(fs) {
            fs.undo_move(moved);
            return Err(Error::Commit(error));
        }
        Ok(())
    }

    /// Restore immutable copies or atomically move the original identity for a cut.
    fn paste_at(
        &self,
        fs: &mut Fs,
        home: NodeId,
        destination: &[u8],
        commit: impl FnOnce(&Fs) -> Result<(), u64>,
    ) -> Result<(), Error> {
        let (parent_path, name) = split_path(&self.path)?;
        let target = directory(fs, resolve(fs, home, destination)?)?;
        validate_path(&join_path(destination, name))?;
        if destination == self.path
            || destination
                .strip_prefix(self.path.as_slice())
                .is_some_and(|tail| tail.starts_with(b"/"))
        {
            return Err(FsError::BadPath.into());
        }
        match self.mode {
            Transfer::Cut => {
                let parent = resolve(fs, home, parent_path)?;
                if fs.lookup(parent, name)? != self.node { return Err(FsError::Stale.into()); }
                if parent == target {
                    return Ok(());
                }
                let moved = fs.move_entry(parent, name, target, name)?;
                if let Err(error) = commit(fs) {
                    fs.undo_move(moved);
                    return Err(Error::Commit(error));
                }
            }
            Transfer::Copy => {
                let sibling_name;
                let name = if parent_path == destination && fs.lookup(target, name).is_ok() {
                    sibling_name = duplicate_name(fs, target, name)?;
                    &sibling_name
                } else {
                    name
                };
                let kind = self.snapshot[0].kind;
                let copy = fs.create(target, name, kind)?;
                let result = self.restore_snapshot(fs, copy)
                    .map_err(Error::from)
                    .and_then(|()| commit(fs).map_err(Error::Commit));
                if let Err(error) = result {
                    fs.unlink_tree(target, name)
                        .expect("remove incomplete clipboard copy");
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn restore_snapshot(&self, fs: &mut Fs, root: NodeId) -> Result<(), FsError> {
        let mut restored = Vec::new();
        restored.try_reserve_exact(self.snapshot.len()).map_err(|_| FsError::NoSpace)?;
        for (index, item) in self.snapshot.iter().enumerate() {
            let id = if index == 0 { root } else {
                fs.create(restored[item.parent], &item.name, item.kind)?
            };
            if !item.bytes.is_empty() { fs.write(id, 0, &item.bytes)?; }
            restored.push(id);
        }
        Ok(())
    }
}

#[cfg(not(test))]
pub(crate) fn capture(path: &[u8], mode: Transfer) -> Result<FileClip, u64> {
    in_home(|fs, home| Ok(FileClip::capture(fs, home, path, mode)?))
}

#[cfg(not(test))]
pub(crate) fn paste(clip: &FileClip, destination: &[u8]) -> Result<(), u64> {
    in_home(|fs, home| clip.paste_at(fs, home, destination, commit_current))
}

#[cfg(not(test))]
pub(crate) fn rename(clip: &FileClip, name: &[u8]) -> Result<(), u64> {
    in_home(|fs, home| clip.rename_at(fs, home, name, commit_current))
}

#[cfg(not(test))]
pub(crate) fn stat(path: &[u8]) -> Result<tmpfs::Stat, u64> {
    in_home(|fs, home| Ok(fs.stat(resolve(fs, home, path)?)?))
}

fn read_bucket(fs: &Fs, bin: NodeId, key: &[u8]) -> Result<(NodeId, Vec<u8>, Kind), FsError> {
    if key.len() != 8 || !key.iter().all(u8::is_ascii_hexdigit) {
        return Err(FsError::BadPath);
    }
    let bucket = fs.lookup(bin, key)?;
    if fs.stat(bucket)?.size != 2 {
        return Err(FsError::BadPath);
    }
    let object = fs.lookup(bucket, OBJECT)?;
    let origin = fs.lookup(bucket, ORIGIN)?;
    let stat = fs.stat(origin)?;
    if stat.kind != Kind::File || stat.size == 0 || stat.size > MAX_PATH {
        return Err(FsError::BadPath);
    }
    let mut path = alloc::vec![0; stat.size];
    fs.read(origin, 0, &mut path)?;
    split_path(&path)?;
    Ok((bucket, path, fs.stat(object)?.kind))
}

fn bin_entries(fs: &Fs, home: NodeId) -> Result<Vec<Entry>, FsError> {
    let bin = match fs.lookup(home, BIN) {
        Ok(bin) => bin,
        Err(FsError::NotFound) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut entries = Vec::new();
    let mut index = 0;
    while let Some((key, _)) = fs.readdir(bin, index)? {
        index += 1;
        if let Ok((_, path, kind)) = read_bucket(fs, bin, key) {
            let (_, name) = split_path(&path)?;
            entries.push(Entry {
                name: name.to_vec(),
                path: key.to_vec(),
                kind,
                original_path: Some(path),
            });
        }
    }
    order(&mut entries);
    Ok(entries)
}

fn trash_at(
    fs: &mut Fs,
    home: NodeId,
    path: &[u8],
    commit: impl FnOnce(&Fs) -> Result<(), u64>,
) -> Result<Vec<u8>, Error> {
    let (parent, name) = split_path(path)?;
    let parent = resolve(fs, home, parent)?;
    fs.lookup(parent, name)?;
    let (bin, created) = match fs.lookup(home, BIN) {
        Ok(bin) => (directory(fs, bin)?, false),
        Err(FsError::NotFound) => (fs.create(home, BIN, Kind::Dir)?, true),
        Err(error) => return Err(error.into()),
    };
    let result = move_to_bin(fs, parent, name, bin, path, commit);
    if result.is_err() && created {
        fs.unlink(home, BIN).expect("empty new trash");
    }
    result
}

fn move_to_bin(
    fs: &mut Fs,
    parent: NodeId,
    name: &[u8],
    bin: NodeId,
    path: &[u8],
    commit: impl FnOnce(&Fs) -> Result<(), u64>,
) -> Result<Vec<u8>, Error> {
    let mut serial = fs.next_serial();
    let (bucket, key) = loop {
        let key = alloc::format!("{serial:08x}");
        match fs.create(bin, key.as_bytes(), Kind::Dir) {
            Ok(bucket) => break (bucket, key),
            Err(FsError::Exists) => serial = serial.wrapping_add(1),
            Err(error) => return Err(error.into()),
        }
    };
    let result = (|| {
        let origin = fs.create(bucket, ORIGIN, Kind::File)?;
        fs.write(origin, 0, path)?;
        let moved = fs.move_entry(parent, name, bucket, OBJECT)?;
        if let Err(error) = commit(fs) {
            fs.undo_move(moved);
            return Err(Error::Commit(error));
        }
        Ok(key.as_bytes().to_vec())
    })();
    if result.is_err() {
        fs.unlink_tree(bin, key.as_bytes())
            .expect("remove uncommitted trash bucket");
    }
    result
}

fn restore_from_bin(
    fs: &mut Fs,
    home: NodeId,
    key: &[u8],
    commit: impl FnOnce(&Fs) -> Result<(), u64>,
) -> Result<(), Error> {
    let bin = fs.lookup(home, BIN)?;
    let (bucket, path, _) = read_bucket(fs, bin, key)?;
    let (parent, name) = split_path(&path)?;
    let parent = resolve(fs, home, parent)?;
    let moved = fs.move_entry(bucket, OBJECT, parent, name)?;
    if let Err(error) = remove_bucket(fs, bin, key, commit) {
        fs.undo_move(moved);
        return Err(error);
    }
    Ok(())
}

fn purge_from_bin(
    fs: &mut Fs,
    home: NodeId,
    key: &[u8],
    commit: impl FnOnce(&Fs) -> Result<(), u64>,
) -> Result<(), Error> {
    let bin = fs.lookup(home, BIN)?;
    read_bucket(fs, bin, key)?;
    remove_bucket(fs, bin, key, commit)
}

fn remove_bucket(
    fs: &mut Fs,
    bin: NodeId,
    key: &[u8],
    commit: impl FnOnce(&Fs) -> Result<(), u64>,
) -> Result<(), Error> {
    fs.without_entry(bin, key, commit)?.map_err(Error::Commit)?;
    fs.unlink_tree(bin, key)
        .expect("remove the committed trash bucket");
    Ok(())
}

#[cfg(not(test))]
use crate::vfs;

#[cfg(not(test))]
fn in_home<T>(action: impl FnOnce(&mut Fs, NodeId) -> Result<T, Error>) -> Result<T, u64> {
    vfs::with_fs(|fs| {
        let home = ensure_home(fs)?;
        action(fs, home)
    })
    .map_err(Error::errno)
}

#[cfg(not(test))]
fn commit_current(fs: &Fs) -> Result<(), u64> {
    vfs::sync_fs(fs, None).map(|_| ())
}

#[cfg(not(test))]
pub(crate) fn home() -> Result<usize, u64> {
    in_home(|_, home| Ok(home.slot as usize))
}

#[cfg(not(test))]
pub(crate) fn list(path: &[u8]) -> Result<Vec<Entry>, u64> {
    in_home(|fs, home| Ok(list_at(fs, home, path)?))
}

#[cfg(not(test))]
pub(crate) fn personal_node(path: &[u8]) -> Result<NodeId, u64> {
    in_home(|fs, home| Ok(resolve(fs, home, path)?))
}

#[cfg(not(test))]
pub(crate) fn media_cache(path:&[u8])->Option<Vec<u8>>{
    use sha2::{Digest,Sha256};
    in_home(|fs,home|{
        let cache=fs.lookup(fs.root(),b"previews")?;
        let node=resolve(fs,home,path)?;
        let size=fs.stat(node)?.size;
        let mut digest=Sha256::new();
        let mut buf=alloc::vec![0;8192];
        let mut offset=0;
        while offset<size {
            let n=fs.read(node,offset,&mut buf)?;
            if n==0{return Ok(None)}
            digest.update(&buf[..n]);
            offset+=n;
        }
        let mut key=[0;64];
        let hex=b"0123456789abcdef";
        for (pair,byte) in key.chunks_exact_mut(2).zip(digest.finalize()){
            pair[0]=hex[(byte>>4) as usize]; pair[1]=hex[(byte&15) as usize];
        }
        let bucket=fs.lookup(cache,&key[..2])?;
        let entry=fs.lookup(bucket,&key[2..])?;
        let stat=fs.stat(entry)?;
        if stat.kind!=Kind::File || stat.size>1<<20{return Ok(None)}
        let mut bytes=alloc::vec![0;stat.size];
        let read=fs.read(entry,0,&mut bytes)?;
        bytes.truncate(read);
        Ok(Some(bytes))
    }).ok().flatten()
}

#[cfg(not(test))]
pub(crate) fn preview(path: &[u8]) -> Result<Vec<u8>, u64> {
    in_home(|fs, home| Ok(preview_at(fs, home, path)?))
}

#[cfg(not(test))]
pub(crate) fn trash(path: &[u8]) -> Result<Vec<u8>, u64> {
    in_home(|fs, home| trash_at(fs, home, path, commit_current))
}

#[cfg(not(test))]
pub(crate) fn bin() -> Result<Vec<Entry>, u64> {
    in_home(|fs, home| Ok(bin_entries(fs, home)?))
}

#[cfg(not(test))]
pub(crate) fn restore(key: &[u8]) -> Result<(), u64> {
    in_home(|fs, home| restore_from_bin(fs, home, key, commit_current))
}

#[cfg(not(test))]
pub(crate) fn purge(key: &[u8]) -> Result<(), u64> {
    in_home(|fs, home| purge_from_bin(fs, home, key, commit_current))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tmpfs::{image, persist};

    struct Disk {
        bytes: Vec<u8>,
        fail_writes: bool,
    }

    impl Disk {
        fn new() -> Self {
            Self {
                bytes: alloc::vec![0; 128 * persist::SECTOR],
                fail_writes: false,
            }
        }

        fn load(&mut self) -> (Fs, u64) {
            match persist::load(self) {
                Ok(persist::Load::Loaded { fs, generation, .. }) => (fs, generation),
                _ => panic!("committed image unavailable"),
            }
        }
    }

    impl persist::Disk for Disk {
        fn sectors(&self) -> u64 {
            (self.bytes.len() / persist::SECTOR) as u64
        }

        fn read(&mut self, sector: u64, out: &mut [u8]) -> Result<(), ()> {
            let start = sector as usize * persist::SECTOR;
            out.copy_from_slice(self.bytes.get(start..start + out.len()).ok_or(())?);
            Ok(())
        }

        fn write(&mut self, sector: u64, bytes: &[u8]) -> Result<(), ()> {
            if self.fail_writes {
                return Err(());
            }
            let start = sector as usize * persist::SECTOR;
            self.bytes
                .get_mut(start..start + bytes.len())
                .ok_or(())?
                .copy_from_slice(bytes);
            Ok(())
        }

        fn flush(&mut self) -> Result<(), ()> {
            Ok(())
        }
    }

    fn write_file(fs: &mut Fs, dir: NodeId, name: &[u8], data: &[u8]) -> NodeId {
        let file = fs.create(dir, name, Kind::File).unwrap();
        fs.write(file, 0, data).unwrap();
        file
    }

    #[test]
    fn clipboard_copies_nested_bytes_and_moves_identity_across_persistence() {
        let mut fs = Fs::new();
        let home = ensure_home(&mut fs).unwrap();
        let folder = fs.create(home, b"A", Kind::Dir).unwrap();
        let source = write_file(&mut fs, folder, b"data.bin", &[0xab; 1400]);
        let documents = fs.lookup(home, b"Documents").unwrap();
        let clip = FileClip::capture(&fs, home, b"A", Transfer::Copy).unwrap();
        assert_eq!(
            clip.paste_at(&mut fs, home, b"A", |_| panic!()),
            Err(FsError::BadPath.into())
        );
        let mut disk = Disk::new();
        clip.paste_at(&mut fs, home, b"Documents", |fs| {
            persist::commit(&mut disk, fs, 0).map(|_| ()).map_err(|_| 5)
        })
        .unwrap();
        assert_eq!(
            preview_at(&disk.load().0, home, b"Documents/A/data.bin").unwrap(),
            [0xab; 1400]
        );
        let clone = resolve(&fs, home, b"Documents/A/data.bin").unwrap();
        assert_ne!(clone, source);
        let clip = FileClip::capture(&fs, home, b"A/data.bin", Transfer::Cut).unwrap();
        assert_eq!(
            clip.paste_at(&mut fs, home, b"Documents", |_| Err(5)),
            Err(Error::Commit(5))
        );
        assert_eq!(resolve(&fs, home, b"A/data.bin"), Ok(source));
        assert_eq!(fs.lookup(documents, b"data.bin"), Err(FsError::NotFound));
        clip.paste_at(&mut fs, home, b"Documents", |_| Ok(()))
            .unwrap();
        assert_eq!(fs.lookup(documents, b"data.bin"), Ok(source));
        assert_eq!(resolve(&fs, home, b"A/data.bin"), Err(FsError::NotFound));
    }

    #[test]
    fn clipboard_rejects_replacements_and_collisions_and_removes_partial_copies() {
        let mut fs = Fs::new();
        let home = ensure_home(&mut fs).unwrap();
        let file = write_file(&mut fs, home, b"a.txt", &[45; 1000]);
        let clip = FileClip::capture(&fs, home, b"a.txt", Transfer::Copy).unwrap();
        let before = fs.bytes();
        assert_eq!(
            clip.paste_at(&mut fs, home, b"Documents", |_| Err(5)),
            Err(Error::Commit(5))
        );
        assert_eq!(fs.bytes(), before);
        clip.paste_at(&mut fs, home, b"", |_| Ok(())).unwrap();
        clip.paste_at(&mut fs, home, b"", |_| Ok(())).unwrap();
        assert_eq!(
            preview_at(&fs, home, b"a (copie 2).txt").unwrap(),
            [45; 1000]
        );
        clip.paste_at(&mut fs, home, b"Documents", |_| Ok(()))
            .unwrap();
        assert_eq!(
            clip.paste_at(&mut fs, home, b"Documents", |_| panic!()),
            Err(FsError::Exists.into())
        );
        assert_eq!(
            clip.rename_at(&mut fs, home, b".bac-ivoire", |_| panic!()),
            Err(FsError::BadPath.into())
        );
        assert_eq!(
            clip.rename_at(&mut fs, home, b"new", |_| Err(5)),
            Err(Error::Commit(5))
        );
        assert_eq!(resolve(&fs, home, b"a.txt"), Ok(file));
        clip.rename_at(&mut fs, home, b"new", |_| Ok(())).unwrap();
        write_file(&mut fs, home, b"a.txt", b"replacement");
        let target = fs.create(home, b"dest", Kind::Dir).unwrap();
        clip.paste_at(&mut fs, home, b"dest", |_| Ok(())).unwrap();
        assert_eq!(preview_at(&fs, target, b"a.txt").unwrap(), [45; 1000]);

    }

    #[test]
    fn clipboard_preserves_versions_binary_bytes_and_empty_directories_after_deletion() {
        let mut fs = Fs::new();
        let home = ensure_home(&mut fs).unwrap();
        let dir = fs.create(home, b"source", Kind::Dir).unwrap();
        fs.create(dir, b"empty", Kind::Dir).unwrap();
        let bytes: Vec<u8> = (0..12000).map(|i| (i % 256) as u8).collect();
        let node = write_file(&mut fs, dir, b"image.bin", &bytes);
        let first = FileClip::capture(&fs, home, b"source", Transfer::Copy).unwrap();
        fs.truncate(node, 0).unwrap();
        fs.write(node, 0, b"updated").unwrap();
        let second = FileClip::capture(&fs, home, b"source", Transfer::Copy).unwrap();
        assert!(first != second);
        let cut = FileClip::capture(&fs, home, b"source", Transfer::Cut).unwrap();
        fs.unlink_tree(home, b"source").unwrap();
        write_file(&mut fs, home, b"source", b"unrelated");
        assert_eq!(cut.paste_at(&mut fs, home, b"Documents", |_| panic!()), Err(FsError::Stale.into()));
        first.paste_at(&mut fs, home, b"Documents", |_| Ok(())).unwrap();
        let restored = resolve(&fs, home, b"Documents/source/image.bin").unwrap();
        let mut actual = alloc::vec![0; bytes.len()];
        assert_eq!(fs.read(restored, 0, &mut actual), Ok(bytes.len()));
        assert_eq!(actual, bytes);
        let empty = resolve(&fs, home, b"Documents/source/empty").unwrap();
        assert_eq!(fs.readdir(empty, 0), Ok(None));
        second.paste_at(&mut fs, home, b"", |_| Ok(())).unwrap();
        assert_eq!(preview_at(&fs, home, b"source (copie)/image.bin").unwrap(), b"updated");
    }

    #[test]
    fn folder_trash_and_restore_round_trip_on_disk_without_replacing_collision() {
        let mut fs = Fs::new();
        let home = ensure_home(&mut fs).unwrap();
        let folder = fs.create(home, b"Archives", Kind::Dir).unwrap();
        let item = write_file(&mut fs, folder, b"note.txt", b"original");
        fs.open(item).unwrap();
        let mut disk = Disk::new();
        trash_at(&mut fs, home, b"Archives", |fs| {
            persist::commit(&mut disk, fs, 0).map(|_| ()).map_err(|_| 5)
        })
        .unwrap();
        assert_eq!(resolve(&fs, home, b"Archives"), Err(FsError::NotFound));
        let mut old = [0; 8];
        assert_eq!(fs.read(item, 0, &mut old), Ok(8));
        assert_eq!(&old, b"original");

        let (mut fs, generation) = disk.load();
        let home = ensure_home(&mut fs).unwrap();
        let entry = bin_entries(&fs, home).unwrap().pop().unwrap();
        assert_eq!(entry.name, b"Archives");
        assert_eq!(entry.original_path.as_deref(), Some(&b"Archives"[..]));
        let other = write_file(&mut fs, home, b"Archives", b"collision");
        let before = image::serialize(&fs);
        assert_eq!(
            restore_from_bin(&mut fs, home, &entry.path, |_| panic!(
                "collision must not commit"
            )),
            Err(FsError::Exists.into()),
        );
        assert_eq!(image::serialize(&fs), before);
        assert_eq!(resolve(&fs, home, b"Archives"), Ok(other));
        fs.unlink(home, b"Archives").unwrap();
        restore_from_bin(&mut fs, home, &entry.path, |fs| {
            persist::commit(&mut disk, fs, generation)
                .map(|_| ())
                .map_err(|_| 5)
        })
        .unwrap();

        let (mut fs, generation) = disk.load();
        let home = ensure_home(&mut fs).unwrap();
        assert_eq!(generation, 2);
        assert!(bin_entries(&fs, home).unwrap().is_empty());
        assert_eq!(
            preview_at(&fs, home, b"Archives/note.txt").unwrap(),
            b"original"
        );
        let bin = fs.lookup(home, BIN).unwrap();
        assert_eq!(fs.stat(bin).unwrap().size, 0);
    }

    #[test]
    fn failed_disk_writes_leave_trash_restore_and_purge_retryable() {
        let mut fs = Fs::new();
        let home = ensure_home(&mut fs).unwrap();
        let folder = fs.create(home, b"Archives", Kind::Dir).unwrap();
        write_file(&mut fs, folder, b"note.txt", b"original");
        let mut disk = Disk::new();
        let generation = persist::commit(&mut disk, &fs, 0).unwrap();
        disk.fail_writes = true;
        let before = image::serialize(&fs);
        assert_eq!(
            trash_at(&mut fs, home, b"Archives", |fs| persist::commit(
                &mut disk, fs, generation
            )
            .map(|_| ())
            .map_err(|_| 5)),
            Err(Error::Commit(5)),
        );
        assert_eq!(image::serialize(&fs), before);
        assert_eq!(image::serialize(&disk.load().0), before);
        disk.fail_writes = false;
        trash_at(&mut fs, home, b"Archives", |fs| {
            persist::commit(&mut disk, fs, generation)
                .map(|_| ())
                .map_err(|_| 5)
        })
        .unwrap();
        let entry = bin_entries(&fs, home).unwrap().pop().unwrap();
        let before = image::serialize(&fs);
        disk.fail_writes = true;
        let mut commit = |fs: &Fs| {
            persist::commit(&mut disk, fs, generation + 1)
                .map(|_| ())
                .map_err(|_| 5)
        };
        assert_eq!(
            restore_from_bin(&mut fs, home, &entry.path, &mut commit),
            Err(Error::Commit(5))
        );
        assert_eq!(image::serialize(&fs), before);
        assert_eq!(
            purge_from_bin(&mut fs, home, &entry.path, commit),
            Err(Error::Commit(5))
        );
        assert_eq!(image::serialize(&fs), before);
        assert_eq!(image::serialize(&disk.load().0), before);
        disk.fail_writes = false;
        purge_from_bin(&mut fs, home, &entry.path, |fs| {
            persist::commit(&mut disk, fs, generation + 1)
                .map(|_| ())
                .map_err(|_| 5)
        })
        .unwrap();
        let (mut back, _) = disk.load();
        let home = ensure_home(&mut back).unwrap();
        assert!(bin_entries(&back, home).unwrap().is_empty());
        let mut index = Index::new();
        index.refresh(&mut back).unwrap();
        assert!(index.matches("note").is_empty());
        assert_eq!(back.live_nodes(), fs.live_nodes());
        assert_eq!(back.bytes(), fs.bytes());
    }

    #[test]
    fn search_is_current_and_confined_to_personal_names_and_preview_is_bounded() {
        let mut fs = Fs::new();
        let home = ensure_home(&mut fs).unwrap();
        let root = fs.root();
        write_file(&mut fs, root, b"secret-root", b"outside");
        let docs = fs.lookup(home, b"Documents").unwrap();
        let mut index = Index::new();
        index.refresh(&mut fs).unwrap();
        assert!(index.matches("etude").is_empty());
        let file = write_file(
            &mut fs,
            docs,
            "Étude personnelle".as_bytes(),
            &alloc::vec![b'x'; MAX_PREVIEW + 10],
        );
        let name = "Documents/Étude personnelle";
        index.refresh(&mut fs).unwrap();
        assert_eq!(index.matches("etude")[0].path, name.as_bytes());
        assert_eq!(
            preview_at(&fs, home, name.as_bytes()).unwrap(),
            alloc::vec![b'x'; MAX_PREVIEW]
        );
        let cached_entries = index.entries.as_ptr();
        fs.write(file, 0, b"contenu").unwrap();
        index.refresh(&mut fs).unwrap();
        assert_eq!(index.entries.as_ptr(), cached_entries);
        assert!(index.matches("secret").is_empty());
        assert!(index.matches("contenu").is_empty());
        assert_eq!(
            preview_at(&fs, home, b"../secret-root"),
            Err(FsError::BadPath)
        );
        assert_eq!(
            preview_at(&fs, home, b"/secret-root"),
            Err(FsError::BadPath)
        );
        fs.move_entry(
            docs,
            "Étude personnelle".as_bytes(),
            docs,
            "Ébauche".as_bytes(),
        )
        .unwrap();
        index.refresh(&mut fs).unwrap();
        assert!(index.matches("etude").is_empty());
        assert_eq!(
            index.matches("ebauche")[0].path,
            "Documents/Ébauche".as_bytes()
        );
        trash_at(&mut fs, home, "Documents/Ébauche".as_bytes(), |_| Ok(())).unwrap();
        index.refresh(&mut fs).unwrap();
        assert!(index.matches("ebauche").is_empty());
        assert!(
            list_at(&fs, home, b"")
                .unwrap()
                .iter()
                .all(|entry| entry.name != BIN)
        );
        assert_eq!(list_at(&fs, home, BIN), Err(FsError::BadPath));
        let entry = bin_entries(&fs, home).unwrap().pop().unwrap();
        fs.unlink(home, b"Documents").unwrap();
        assert_eq!(
            restore_from_bin(&mut fs, home, &entry.path, |_| Ok(())),
            Err(FsError::NotFound.into())
        );
        assert_eq!(bin_entries(&fs, home).unwrap(), [entry]);
    }

    #[test]
    fn ranked_terms_and_exact_undo_follow_namespace_changes() {
        let mut fs = Fs::new();
        let home = ensure_home(&mut fs).unwrap();
        let docs = fs.lookup(home, b"Documents").unwrap();
        write_file(&mut fs, docs, "Étude 2026.pdf".as_bytes(), b"");
        write_file(&mut fs, home, b"etude.txt", b"");
        write_file(&mut fs, home, b"mon-etude", b"");
        let mut index = Index::new();
        index.refresh(&mut fs).unwrap();
        assert_eq!(index.matches("etude")[0].name, b"etude.txt");
        assert_eq!(index.matches("2026 documents etude").len(), 1);
        assert_eq!(index.matches("documents").len(), 1);
        let key = trash_at(&mut fs, home, b"etude.txt", |_| Ok(())).unwrap();
        index.refresh(&mut fs).unwrap();
        assert!(index.matches("etude.txt").is_empty());
        restore_from_bin(&mut fs, home, &key, |_| Ok(())).unwrap();
        index.refresh(&mut fs).unwrap();
        assert_eq!(index.matches("etude.txt").len(), 1);
    }

    #[test]
    fn accent_and_case_variants_find_the_displayed_name() {
        let mut fs = Fs::new();
        let home = ensure_home(&mut fs).unwrap();
        write_file(&mut fs, home, b"facade.txt", b"");
        let mut index = Index::new();
        index.refresh(&mut fs).unwrap();
        for query in [
            "telechargements",
            "TÉLÉCHARGEMENTS",
            "Te\u{0301}le\u{0301}chargements",
        ] {
            let entries = index.matches(&folded(query));
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].name, "Téléchargements".as_bytes());
            assert_eq!(entries[0].path, "Téléchargements".as_bytes());
        }
        assert_eq!(index.matches(&folded("FAÇADE"))[0].name, b"facade.txt");
        assert_eq!(folded("Œil, Æther et Aÿ"), "oeil, aether et ay");
    }

    #[test]
    fn reloading_a_different_tree_with_the_same_node_count_invalidates_the_index() {
        let mut fs = Fs::new();
        let home = ensure_home(&mut fs).unwrap();
        write_file(&mut fs, home, b"avant", b"");
        let mut index = Index::new();
        index.refresh(&mut fs).unwrap();
        assert_eq!(index.matches("avant").len(), 1);

        let mut other = Fs::new();
        let other_home = ensure_home(&mut other).unwrap();
        write_file(&mut other, other_home, b"apres", b"");
        let mut loaded = image::deserialize(&image::serialize(&other)).unwrap();
        assert_eq!(loaded.namespace_revision(), fs.namespace_revision());
        loaded.rebase_namespace_revision(fs.namespace_revision());
        index.refresh(&mut loaded).unwrap();
        assert!(index.matches("avant").is_empty());
        assert_eq!(index.matches("apres").len(), 1);
        loaded.unlink(other_home, b"apres").unwrap();
        index.refresh(&mut loaded).unwrap();
        assert!(index.matches("apres").is_empty());
    }
}
