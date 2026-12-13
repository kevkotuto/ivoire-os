//! The kernel's file system service: one in-memory tree (`tmpfs.rs`) reached only through `Node` capabilities, and the system
//! calls that use them (`openat`, `pread`, `pwrite`, `fstat`, `readdir`, `mkdir`, `unlink`, `ftruncate`; `spawn_file` lives
//! with `spawn`). The tree is filled at first use from the programs the kernel carries (`/bin/<name>`).
//!
//! Authority: a process sees only the directories it was given. Resolving a path never leaves the directory capability
//! (`..` is refused), and the rights of the result can only be a subset of the directory's rights.
use alloc::vec::Vec;

use crate::arch::{self, Frame};
use crate::caps::{rights, Handle, Object};
use crate::locale::{self, Language};
use crate::process::{cap_error, with_current};
use crate::sysabi::{self, err};
use crate::tmpfs::{Fs, FsError, Kind, NodeId, MAX_FILE, NAME_MAX, PATH_MAX};
use crate::uaccess;

static mut FS: Option<Fs> = None;
/// Open files (a node and a cursor): what `read`/`write` on a file capability act on.
static mut FILES: crate::openfiles::Table = crate::openfiles::Table::new();
#[derive(Clone, Copy)]
enum Persistence {
    Writable(u64),
    ReadOnly(u64),
}

/// Génération connue et possibilité de sauvegarder sur le disque validé au démarrage.
static mut PERSISTENCE: Persistence = Persistence::ReadOnly(0);

const DESKTOP_ACCOUNT_NAME: &[u8] = b"desktop.account";

/// The second virtio-blk device as a `persist::Disk`.
#[derive(Default)]
struct FsDisk {
    #[cfg(feature = "test-persist-cut")]
    cut_at: Option<u8>,
}

impl crate::tmpfs::persist::Disk for FsDisk {
    fn sectors(&self) -> u64 {
        crate::blk::sectors_of(1).unwrap_or(0)
    }
    fn read(&mut self, sector: u64, out: &mut [u8]) -> Result<(), ()> {
        crate::blk::read_from(1, sector, out).map_err(|_| ())
    }
    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), ()> {
        crate::blk::write_to(1, sector, data).map_err(|_| ())
    }
    fn flush(&mut self) -> Result<(), ()> {
        crate::blk::flush_of(1).map_err(|_| ())
    }

    #[cfg(feature = "test-persist-cut")]
    fn checkpoint(&mut self, point: crate::tmpfs::persist::CommitPoint) {
        let stage = *self.cut_at.get_or_insert_with(|| {
            // Avec un nombre impair de secteurs, le dernier est hors des deux
            // zones natives. Seul le banc écrit ce secteur de commande.
            let sectors = crate::blk::sectors_of(1).unwrap_or(0);
            let mut control = [0; crate::blk::SECTOR];
            if sectors >= 7 && sectors % 2 == 1
                && crate::blk::read_from(1, sectors - 1, &mut control).is_ok()
                && control.starts_with(b"IVCUT1\0\0")
            {
                control[8]
            } else {
                0
            }
        });
        if stage == point as u8 {
            crate::uart::number("persistance_point_coupure", u64::from(stage));
            arch::halt();
        }
    }
}

/// Run `body` on the file system (created and filled on first use). IRQs are masked: single CPU, no re-entry.
pub fn with_fs<R>(body: impl FnOnce(&mut Fs) -> R) -> R {
    let saved = arch::irq_save();
    // Safety: single CPU, IRQs masked; the reference does not escape `body`.
    let slot = unsafe { &mut *core::ptr::addr_of_mut!(FS) };
    if slot.is_none() {
        *slot = Some(boot_fs());
    }
    let result = body(slot.as_mut().expect("just created"));
    arch::irq_restore(saved);
    result
}

fn with_files<R>(body: impl FnOnce(&mut crate::openfiles::Table) -> R) -> R {
    let saved = arch::irq_save();
    // Safety: single CPU, IRQs masked; the reference does not escape `body`.
    let result = body(unsafe { &mut *core::ptr::addr_of_mut!(FILES) });
    arch::irq_restore(saved);
    result
}

/// Number of open files (self-tests check that nothing is left behind).
pub fn live_open_files() -> usize {
    with_files(|files| files.used())
}

/// One more capability refers to the open file (`cap_dup`, inheritance by a child).
pub fn retain_file(id: crate::openfiles::FileId) {
    with_files(|files| files.retain(id));
}

/// A capability to an open file is gone; the last one closes the file node.
pub fn release_file(id: crate::openfiles::FileId) {
    if let Some(node) = with_files(|files| files.release(id)) {
        release(NodeId { slot: node.slot, serial: node.serial });
    }
}

/// Desktop redirection, relative to the personal directory. Returns one
/// open-file reference. The shell grants READ for stdin or WRITE for stdout
/// and releases its reference after the child has inherited its own.
#[cfg(feature = "desktop-session")]
pub(crate) fn shell_file(path: &[u8], write: bool, append: bool) -> Result<Object, ()> {
    use crate::openfiles::{MAX_OPEN, NodeRef};
    if (append && !write) || path.len() > PATH_MAX || path.starts_with(b"/") || path.ends_with(b"/") {
        return Err(());
    }
    // Match tmpfs walk semantics for "." and repeated separators. Never
    // expose the internal recovery directory through an alternate spelling.
    let parts = path.split(|&b| b == b'/').filter(|s| !s.is_empty() && *s != b".");
    if parts.clone().next() == Some(&b".bac-ivoire"[..]) || parts.count() > crate::tmpfs::MAX_DEPTH {
        return Err(());
    }
    with_fs(|fs| with_files(|files| {
        // Resolve and acquire under the same IRQ mask. Check capacity before
        // creating or truncating a target, even on a saturated open table.
        if files.used() == MAX_OPEN { return Err(()); }
        let home = crate::desktop_files::ensure_home(fs).map_err(|_| ())?;
        // walk_parent rejects ".." in every component, including the leaf.
        let (parent, name) = fs.walk_parent(home, path).map_err(|_| ())?;
        let node = match fs.lookup(parent, name) {
            Ok(id) if fs.stat(id).map_err(|_| ())?.kind == Kind::File => id,
            Err(FsError::NotFound) if write => fs.create(parent, name, Kind::File).map_err(|_| ())?,
            _ => return Err(()),
        };
        fs.open(node).map_err(|_| ())?;
        let Some(id) = files.create(NodeRef { slot: node.slot, serial: node.serial }, append) else {
            fs.close(node);
            return Err(());
        };
        if write && !append && fs.truncate(node, 0).is_err() {
            let _ = files.release(id);
            fs.close(node);
            return Err(());
        }
        Ok(Object::File { slot: id.slot, serial: id.serial })
    }))
}

/// `read` on a file capability: up to `out.len()` bytes at the cursor, which moves by what was read; 0 at the end.
pub fn file_read(id: crate::openfiles::FileId, out: &mut [u8]) -> Result<usize, u64> {
    let saved = arch::irq_save(); // cursor and data change together or not at all
    let result = (|| {
        let view = with_files(|files| files.get(id)).ok_or(sysabi::EBADF)?;
        let at = usize::try_from(view.cursor).map_err(|_| sysabi::EINVAL)?;
        let node = NodeId { slot: view.node.slot, serial: view.node.serial };
        let count = with_fs(|fs| fs.read(node, at, out)).map_err(fs_errno)?;
        with_files(|files| files.set_cursor(id, view.cursor + count as u64));
        Ok(count)
    })();
    arch::irq_restore(saved);
    result
}

/// `write` on a file capability: all of `data` (or an error, nothing written) at the cursor, or at the end of the file for an
/// append open; the cursor moves to the end of what was written. The end is read and written under one mask: two appenders
/// never overwrite each other.
pub fn file_write(id: crate::openfiles::FileId, data: &[u8]) -> Result<usize, u64> {
    let saved = arch::irq_save();
    let result = (|| {
        let view = with_files(|files| files.get(id)).ok_or(sysabi::EBADF)?;
        let node = NodeId { slot: view.node.slot, serial: view.node.serial };
        let at = if view.append {
            with_fs(|fs| fs.stat(node)).map_err(fs_errno)?.size
        } else {
            usize::try_from(view.cursor).map_err(|_| sysabi::EINVAL)?
        };
        let count = with_fs(|fs| fs.write(node, at, data)).map_err(fs_errno)?;
        with_files(|files| files.set_cursor(id, (at + count) as u64));
        Ok(count)
    })();
    arch::irq_restore(saved);
    result
}

/// The file system at boot: the last committed image of the disk if there is one, else an empty tree; `/bin` is always the
/// programs of *this* kernel (an old image must not run old programs), and `/tmp` exists.
fn boot_fs() -> Fs {
    use crate::tmpfs::persist::Load;

    let (mut fs, notice) = match crate::tmpfs::persist::load(&mut FsDisk::default()) {
        Ok(Load::Loaded { fs, generation, recovered }) => {
            // Safety: single CPU, IRQs masked by the caller.
            unsafe { PERSISTENCE = loaded_persistence(&fs, generation, recovered) };
            (fs, recovered.then_some(("FS: recovered persistent copy\n", "FS: copie persistante recuperee\n")))
        }
        Ok(Load::Empty) => {
            unsafe { PERSISTENCE = disk_persistence(0) };
            (Fs::new(), None)
        }
        Ok(Load::ReadOnly { fs, generation }) => {
            unsafe { PERSISTENCE = Persistence::ReadOnly(generation) };
            (fs, Some(("FS: persistent copy is read-only\n", "FS: copie persistante en lecture seule\n")))
        }
        Err(_) => {
            unsafe { PERSISTENCE = Persistence::ReadOnly(0) };
            (Fs::new(), Some(("FS: persistence unavailable, using RAM\n", "FS: persistance indisponible, travail en RAM\n")))
        }
    };
    locale::load(stored_language(&fs));
    if let Some((english, french)) = notice {
        crate::uart::text(match locale::system() {
            Language::English => english,
            Language::French => french,
        });
    }
    let root = fs.root();
    if let Ok(old) = fs.lookup(root, b"bin") {
        // empty the directory (names first: unlinking while listing would skip entries)
        let mut names: Vec<Vec<u8>> = Vec::new();
        let mut index = 0;
        while let Ok(Some((name, _))) = fs.readdir(old, index) {
            names.push(name.to_vec());
            index += 1;
        }
        for name in names {
            let _ = fs.unlink(old, &name);
        }
        let _ = fs.unlink(root, b"bin");
    }
    if let Ok(bin) = fs.create(root, b"bin", Kind::Dir) {
        for (name, bytes) in crate::programs::all() {
            if let Ok(file) = fs.create(bin, name.as_bytes(), Kind::File) {
                let _ = fs.write(file, 0, bytes);
            }
        }
    }
    // Install the catalog for the actual binaries bundled in this kernel on every boot.
    // Other files in /etc belong to the persistent tree.
    if let Ok(etc) = fs.lookup(root, b"etc").or_else(|_| fs.create(root, b"etc", Kind::Dir)) {
        let name = b"app-versions.tsv";
        let catalog = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/app-versions.tsv"));
        if let Ok(node) = fs.lookup(etc, name).or_else(|_| fs.create(etc, name, Kind::File)) {
            if fs.truncate(node, 0).is_ok() {
                let _ = fs.write(node, 0, catalog);
            }
        }
    }
    let _ = fs.create(root, b"tmp", Kind::Dir);
    fs
}

fn stored_language(fs: &Fs) -> Option<Language> {
    let node = fs.walk(fs.root(), b"etc/langue").ok()?;
    let size = fs.stat(node).ok()?.size;
    let mut bytes = [0; 3];
    let record = bytes.get_mut(..size)?;
    let count = fs.read(node, 0, record).ok()?;
    Language::from_record(&record[..count])
}

/// Write the whole tree to the disk as a new generation. Returns the generation, or the errno.
pub fn sync() -> Result<u64, u64> {
    with_fs(|fs| sync_fs(fs, None))
}

/// Commit within an existing VFS critical section without reentering `with_fs`.
pub(crate) fn sync_fs(fs: &Fs, progress: Option<&mut dyn FnMut()>) -> Result<u64, u64> {
    // Safety: single CPU, IRQs masked by `with_fs`.
    let Persistence::Writable(previous) = (unsafe { PERSISTENCE }) else {
        return Err(sysabi::EIO);
    };
    let mut disk = FsDisk::default();
    let result = match progress {
        Some(progress) => crate::tmpfs::persist::commit_observed(&mut disk, fs, previous, progress),
        None => crate::tmpfs::persist::commit(&mut disk, fs, previous),
    };
    match result {
        Ok(generation) => {
            // Safety: as above.
            unsafe { PERSISTENCE = Persistence::Writable(generation) };
            Ok(generation)
        }
        Err(crate::tmpfs::persist::PersistError::TooBig) => Err(sysabi::ENOSPC),
        Err(_) => Err(sysabi::EIO),
    }
}

#[cfg(feature = "desktop-session")]
pub(crate) enum DesktopAccountRecord<const N: usize> {
    Missing,
    Present([u8; N], usize),
    Invalid,
    Unavailable,
}

#[cfg(feature = "desktop-session")]
fn can_enroll() -> bool {
    // Only within with_fs, with IRQs masked.
    unsafe { matches!(PERSISTENCE, Persistence::Writable(_)) }
}

#[cfg(feature = "desktop-session")]
pub(crate) fn desktop_account_record<const N: usize>() -> DesktopAccountRecord<N> {
    use DesktopAccountRecord::{Invalid, Missing, Present, Unavailable};
    with_fs(|fs| {
        let node = match fs.lookup(fs.root(), DESKTOP_ACCOUNT_NAME) {
            Ok(node) => node,
            Err(FsError::NotFound) if can_enroll() => return Missing,
            Err(_) => return Unavailable,
        };
        if !fs.stat(node).is_ok_and(|stat| stat.kind == Kind::File && stat.size <= N) {
            return Invalid;
        }
        let mut record = [0; N];
        match fs.read(node, 0, &mut record) {
            Ok(count) => Present(record,count),
            _ => Invalid,
        }
    })
}

#[cfg(feature = "desktop-session")]
pub(crate) fn replace_desktop_account_record(old:&[u8], new:&[u8])->Result<(),u64>{
    with_fs(|fs|{
        let Persistence::Writable(previous) = (unsafe { PERSISTENCE }) else {
            return Err(sysabi::EIO);
        };
        let root=fs.root();
        let node=fs.lookup(root,DESKTOP_ACCOUNT_NAME).map_err(fs_errno)?;
        if read_whole_fs(fs,node)? != old {return Err(sysabi::EIO)}
        let result=write_preference(fs,root,DESKTOP_ACCOUNT_NAME,new,None);
        if result==Err(sysabi::EIO) {
            unsafe { PERSISTENCE=Persistence::ReadOnly(previous) };
        }
        result
    })
}

/// Create the first account and commit it before granting the session.
#[cfg(feature = "desktop-session")]
pub(crate) fn create_desktop_account_record(record: &[u8]) -> Result<(), u64> {
    with_fs(|fs| {
        let Persistence::Writable(previous) = (unsafe { PERSISTENCE }) else {
            return Err(sysabi::EIO);
        };
        let root = fs.root();
        let node = fs.create(root, DESKTOP_ACCOUNT_NAME, Kind::File).map_err(fs_errno)?;
        let result = fs.write(node, 0, record).map_err(fs_errno).and_then(|_| sync_fs(fs, None));
        if let Err(error) = result {
            fs.unlink(root, DESKTOP_ACCOUNT_NAME).expect("remove uncommitted account");
            if error == sysabi::EIO {
                // A failed flush may leave the commit visible on disk. Reload
                // at the next boot before allowing any other account creation.
                unsafe { PERSISTENCE = Persistence::ReadOnly(previous) };
            }
            return Err(error);
        }
        Ok(())
    })
}

/// A syscall passes its write-authorized node. `None` is the trusted local desktop action.
pub(crate) fn set_system_language(language: Language, authority: Option<NodeId>) -> Result<(), u64> {
    set_language(language, authority, None)
}

/// The desktop observer runs during I/O with IRQs masked. It may only update its own framebuffer view.
#[cfg(feature = "desktop")]
pub(crate) fn set_desktop_language(language: Language, progress: &mut dyn FnMut()) -> Result<(), u64> {
    set_language(language, None, Some(progress))
}

fn set_language(language: Language, authority: Option<NodeId>, progress: Option<&mut dyn FnMut()>) -> Result<(), u64> {
    with_fs(|fs| {
        let root = fs.root();
        if authority.is_some_and(|node| node != root) {
            return Err(sysabi::EPERM);
        }
        if !matches!(unsafe { PERSISTENCE }, Persistence::Writable(_)) {
            return Err(sysabi::EIO);
        }
        let (etc, created) = match fs.lookup(root, b"etc") {
            Ok(etc) => (etc, false),
            Err(FsError::NotFound) => (fs.create(root, b"etc", Kind::Dir).map_err(fs_errno)?, true),
            Err(error) => return Err(fs_errno(error)),
        };
        let result = write_preference(fs, etc, b"langue", language.record(), progress);
        if result.is_ok() {
            locale::publish(language);
        } else if created {
            // The file transaction rolled back, so the directory is still empty.
            fs.unlink(root, b"etc").expect("rollback of the newly created locale directory");
        }
        result
    })
}

fn write_preference(fs: &mut Fs, etc: NodeId, name: &[u8], bytes: &[u8], progress: Option<&mut dyn FnMut()>) -> Result<(), u64> {
    let (node, previous) = match fs.lookup(etc, name) {
        Ok(node) => {
            let previous = read_whole_fs(fs, node)?;
            (node, Some(previous))
        }
        Err(FsError::NotFound) => (fs.create(etc, name, Kind::File).map_err(fs_errno)?, None),
        Err(error) => return Err(fs_errno(error)),
    };
    let update = fs.write(node, 0, bytes).and_then(|_| fs.truncate(node, bytes.len())).map_err(fs_errno);
    if let Err(errno) = update.and_then(|()| sync_fs(fs, progress)) {
        if let Some(previous) = previous {
            // The same inode retains its buffer capacity, including after a truncation. These
            // operations restore the original byte count without needing more storage or memory.
            fs.write(node, 0, &previous).expect("restore preference file contents");
            fs.truncate(node, previous.len()).expect("restore preference file size");
        } else {
            fs.unlink(etc, name).expect("remove uncommitted preference file");
        }
        return Err(errno);
    }
    Ok(())
}

pub(crate) use desktop_preference as network_preference;
pub(crate) use set_desktop_preference as set_network_preference;

pub(crate) fn desktop_preference(name: &[u8]) -> Result<Vec<u8>, u64> {
    with_fs(|fs| {
        let etc = fs.lookup(fs.root(), b"etc").map_err(fs_errno)?;
        let node = fs.lookup(etc, name).map_err(fs_errno)?;
        if fs.stat(node).map_err(fs_errno)?.size > 4096 {
            return Err(sysabi::EINVAL);
        }
        read_whole_fs(fs, node)
    })
}

pub(crate) fn set_desktop_preference(name: &[u8], bytes: &[u8]) -> Result<(), u64> {
    if bytes.len() > 4096 {
        return Err(sysabi::EINVAL);
    }
    with_fs(|fs| {
        let etc = fs.lookup(fs.root(), b"etc").map_err(fs_errno)?;
        write_preference(fs, etc, name, bytes, None)
    })
}

fn disk_persistence(generation: u64) -> Persistence {
    if crate::blk::durable_writes(1) {
        Persistence::Writable(generation)
    } else {
        Persistence::ReadOnly(generation)
    }
}

fn loaded_persistence(fs: &Fs, generation: u64, recovered: bool) -> Persistence {
    // The recovered copy can predate the first account commit. Preserve the
    // evidence of a newer copy even if another service attempts a VFS sync.
    if cfg!(feature = "desktop-session") && recovered && fs.lookup(fs.root(), DESKTOP_ACCOUNT_NAME).is_err() {
        return Persistence::ReadOnly(generation);
    }
    disk_persistence(generation)
}

/// Generation of the last commit (0 before the first).
pub fn generation() -> u64 {
    // Safety: a plain word read on a single CPU.
    with_fs(|_| match unsafe { PERSISTENCE } {
        Persistence::Writable(generation) | Persistence::ReadOnly(generation) => generation,
    })
}

/// Inspect the on-disk snapshot using the same checksum and tree validation as startup.
#[cfg(feature = "desktop-session")]
pub fn inspect_snapshot() -> alloc::string::String {
    use crate::tmpfs::persist::{load, Load};
    match load(&mut FsDisk::default()) {
        Ok(Load::Empty) => "Volume vierge".into(),
        Ok(Load::Loaded { generation, recovered, .. }) => {
            if recovered { alloc::format!("Copie de secours vérifiée : génération {generation}") }
            else { alloc::format!("Arborescence et CRC vérifiés : génération {generation}") }
        }
        Ok(Load::ReadOnly { generation, .. }) => alloc::format!("Lecture seule : génération {generation} vérifiée"),
        Err(error) => alloc::format!("Vérification du volume impossible : {error:?}"),
    }
}

/// Self-test hook: forget the in-memory tree and read the disk again (what a reboot does), returning the generation found.
pub fn reload_from_disk() -> Option<u64> {
    use crate::tmpfs::persist::Load;

    let saved = arch::irq_save();
    // Safety: single CPU, IRQs masked.
    let result = unsafe {
        let previous_revision = (&*core::ptr::addr_of!(FS)).as_ref().map_or(0, Fs::namespace_revision);
        let loaded = crate::tmpfs::persist::load(&mut FsDisk::default());
        match loaded {
            Ok(Load::Loaded { mut fs, generation, recovered }) => {
                locale::load(stored_language(&fs));
                fs.rebase_namespace_revision(previous_revision);
                PERSISTENCE = loaded_persistence(&fs, generation, recovered);
                *core::ptr::addr_of_mut!(FS) = Some(fs);
                Some(generation)
            }
            Ok(Load::ReadOnly { mut fs, generation }) => {
                locale::load(stored_language(&fs));
                fs.rebase_namespace_revision(previous_revision);
                *core::ptr::addr_of_mut!(FS) = Some(fs);
                PERSISTENCE = Persistence::ReadOnly(generation);
                Some(generation)
            }
            Ok(Load::Empty) => {
                PERSISTENCE = disk_persistence(0);
                None
            }
            Err(_) => {
                PERSISTENCE = Persistence::ReadOnly(0);
                None
            }
        }
    };
    arch::irq_restore(saved);
    result
}

/// The root directory as a capability (all rights): what the first process of the system is handed.
pub fn root_cap() -> (Object, u32) {
    let root = with_fs(|fs| fs.root());
    (Object::Node { slot: root.slot, serial: root.serial }, rights::READ | rights::WRITE | rights::EXEC | rights::DUP)
}

pub fn retain(id: NodeId) {
    with_fs(|fs| {
        let _ = fs.open(id);
    });
}

pub fn release(id: NodeId) {
    with_fs(|fs| fs.close(id));
}

pub fn live_nodes() -> usize {
    with_fs(|fs| fs.live_nodes())
}

pub fn bytes_used() -> usize {
    with_fs(|fs| fs.bytes())
}

/// The whole content of a file (for `spawn_file`), or the errno.
pub fn read_whole(id: NodeId) -> Result<Vec<u8>, u64> {
    with_fs(|fs| read_whole_fs(fs, id))
}

/// Size check and snapshot share the VFS lock.
pub(crate) fn read_ivlib(id: NodeId) -> Result<Vec<u8>, u64> {
    with_fs(|fs| {
        if fs.stat(id).map_err(fs_errno)?.size > crate::ivlib::MAX_FILE {
            return Err(sysabi::EINVAL);
        }
        read_whole_fs(fs, id)
    })
}

fn read_whole_fs(fs: &Fs, id: NodeId) -> Result<Vec<u8>, u64> {
    let stat = fs.stat(id).map_err(fs_errno)?;
    if stat.kind != Kind::File || stat.size > MAX_FILE {
        return Err(sysabi::EINVAL);
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(stat.size).map_err(|_| sysabi::ENOMEM)?;
    bytes.resize(stat.size, 0);
    fs.read(id, 0, &mut bytes).map_err(fs_errno)?;
    Ok(bytes)
}

pub(crate) fn fs_errno(error: FsError) -> u64 {
    match error {
        FsError::Stale => sysabi::EBADF,
        FsError::NotFound => sysabi::ENOENT,
        FsError::Exists => sysabi::EEXIST,
        FsError::NotDir => sysabi::ENOTDIR,
        FsError::IsDir => sysabi::EISDIR,
        FsError::NotEmpty => sysabi::ENOTEMPTY,
        FsError::BadPath => sysabi::EINVAL,
        FsError::NoSpace => sysabi::ENOSPC,
    }
}

pub const O_WRITE: u64 = rights::WRITE as u64;
pub const O_READ: u64 = rights::READ as u64;
pub const O_EXEC: u64 = rights::EXEC as u64;
pub const O_CREATE: u64 = 0x100;
pub const O_TRUNC: u64 = 0x200;
pub const O_DIR: u64 = 0x400;
pub const O_EXCL: u64 = 0x800;
/// The result is an open-file capability (node + cursor, usable with `read`/`write`) instead of a node capability.
pub const O_STREAM: u64 = 0x1000;
/// With `O_STREAM` and `WRITE`: every write goes to the end of the file.
pub const O_APPEND: u64 = 0x2000;
const O_ALL: u64 = O_WRITE | O_READ | O_EXEC | O_CREATE | O_TRUNC | O_DIR | O_EXCL | O_STREAM | O_APPEND;

/// Longest read or write per call (the same bound as pipes and the console).
const IO_MAX: usize = sysabi::WRITE_MAX;

pub fn syscall(frame: &mut Frame) {
    let a = [frame.x[0], frame.x[1], frame.x[2], frame.x[3]];
    frame.x[0] = match frame.x[8] {
        sysabi::SYS_OPENAT => openat(a),
        sysabi::SYS_PREAD => pread(a),
        sysabi::SYS_PWRITE => pwrite(a),
        sysabi::SYS_FSTAT => fstat(a),
        sysabi::SYS_READDIR => readdir(a),
        sysabi::SYS_MKDIR => path_op(a, PathOp::Mkdir),
        sysabi::SYS_UNLINK => path_op(a, PathOp::Unlink),
        sysabi::SYS_FTRUNCATE => ftruncate(a),
        sysabi::SYS_FSYNC => fsync(a),
        sysabi::SYS_VOLUME_EJECT => eject_volume(a[0]),
        sysabi::SYS_VOLUME_EXPORT => volume_writer::control(a[0], a[1]),
        _ => err(sysabi::ENOSYS),
    };
}

/// A node capability's id, provided it carries `needed`; otherwise the negative errno.
fn node_of(process: &crate::process::Process, raw: u64, needed: u32) -> Result<(NodeId, u32), u64> {
    let handle = sysabi::handle(raw).ok_or(sysabi::EBADF)?;
    match process.caps.require(Handle(handle), needed) {
        Ok(Object::Node { slot, serial }) => {
            let held = process.caps.lookup(Handle(handle)).map(|(_, held)| held).unwrap_or(0);
            Ok((NodeId { slot, serial }, held))
        }
        Ok(_) => Err(sysabi::EBADF),
        Err(error) => Err(0u64.wrapping_sub(cap_error(error))),
    }
}

/// Copy a path out of the process (bounded, no NUL).
fn user_path(process: &crate::process::Process, ptr: u64, len: u64, out: &mut [u8; PATH_MAX]) -> Result<usize, u64> {
    if len == 0 || len > PATH_MAX as u64 {
        return Err(sysabi::EINVAL);
    }
    let len = len as usize;
    uaccess::copy_from_user(&process.space, ptr, &mut out[..len]).map_err(|_| sysabi::EFAULT)?;
    Ok(len)
}

fn done(result: Option<Result<u64, u64>>) -> u64 {
    match result {
        Some(Ok(value)) => value,
        Some(Err(errno)) => err(errno),
        None => err(sysabi::EBADF),
    }
}

fn desktop_account_path(fs: &Fs, dir: NodeId, path: &[u8]) -> bool {
    dir == fs.root()
        && path.split(|&byte| byte == b'/').find(|part| !part.is_empty() && *part != b".") == Some(DESKTOP_ACCOUNT_NAME)
}

fn openat([raw_dir, ptr, len, flags]: [u64; 4]) -> u64 {
    if flags & !O_ALL != 0 {
        return err(sysabi::EINVAL);
    }
    done(with_current(|process| -> Result<u64, u64> {
        let wanted = (flags & (O_WRITE | O_READ | O_EXEC)) as u32;
        let need_on_dir = rights::READ | (if flags & (O_CREATE | O_TRUNC) != 0 { rights::WRITE } else { 0 }) | wanted;
        let (dir, held) = node_of(process, raw_dir, rights::READ)?;
        if held & need_on_dir != need_on_dir {
            return Err(sysabi::EPERM); // a directory capability only hands out rights it has
        }
        if flags & O_TRUNC != 0 && wanted & rights::WRITE == 0 {
            return Err(sysabi::EINVAL);
        }
        let stream = flags & O_STREAM != 0;
        if stream && (flags & (O_DIR | O_EXEC) != 0 || wanted & (rights::READ | rights::WRITE) == 0) {
            return Err(sysabi::EINVAL);
        }
        if flags & O_APPEND != 0 && (!stream || wanted & rights::WRITE == 0) {
            return Err(sysabi::EINVAL);
        }
        if !process.caps.has_free() || (stream && with_files(|files| files.used()) == crate::openfiles::MAX_OPEN) {
            return Err(sysabi::EMFILE);
        }
        let mut raw = [0u8; PATH_MAX];
        let len = user_path(process, ptr, len, &mut raw)?;
        let path = &raw[..len];
        let node = with_fs(|fs| -> Result<NodeId, FsError> {
            if desktop_account_path(fs, dir, path) {
                return Err(FsError::NotFound);
            }
            let node = if flags & O_CREATE != 0 {
                let (parent, name) = fs.walk_parent(dir, path)?;
                match fs.lookup(parent, name) {
                    Ok(_) if flags & O_EXCL != 0 => return Err(FsError::Exists),
                    Ok(existing) => existing,
                    Err(FsError::NotFound) => fs.create(parent, name, Kind::File)?,
                    Err(other) => return Err(other),
                }
            } else {
                fs.walk(dir, path)?
            };
            let kind = fs.stat(node)?.kind;
            if flags & O_DIR != 0 && kind != Kind::Dir {
                return Err(FsError::NotDir);
            }
            if stream && kind != Kind::File {
                return Err(FsError::IsDir);
            }
            if flags & O_TRUNC != 0 {
                fs.truncate(node, 0)?;
            }
            Ok(node)
        })
        .map_err(fs_errno)?;
        if stream {
            // The open file holds its own reference on the node; the capability is the open's first reference.
            let granted = (wanted & (rights::READ | rights::WRITE)) | (held & rights::DUP);
            let id = with_fs(|fs| fs.open(node)).map_err(fs_errno).and_then(|()| {
                let created = with_files(|files| files.create(crate::openfiles::NodeRef { slot: node.slot, serial: node.serial }, flags & O_APPEND != 0));
                created.ok_or_else(|| {
                    release(node);
                    sysabi::EMFILE
                })
            })?;
            return match process.caps.insert(Object::File { slot: id.slot, serial: id.serial }, granted) {
                Ok(handle) => Ok(u64::from(handle.0)),
                Err(_) => {
                    release_file(id);
                    Err(sysabi::EMFILE)
                }
            };
        }
        let object = Object::Node { slot: node.slot, serial: node.serial };
        let granted = wanted | (held & rights::DUP);
        crate::process::retain(object, granted);
        let handle = process.caps.insert(object, granted).map_err(|_| sysabi::EMFILE)?;
        Ok(u64::from(handle.0))
    }))
}

// Le profil de laboratoire énumère ses disques au démarrage. Une capacité
// délivrée pour ce support reste invalide après son éjection.
static VOLUME_EJECTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn eject_volume(raw: u64) -> u64 {
    done(with_current(|process| {
        let handle = sysabi::handle(raw).ok_or(sysabi::EBADF)?;
        match process.caps.require(Handle(handle), rights::EJECT) {
            Ok(Object::Volume) => {
                // Les appels VFS synchrones sont sérialisés sous le verrou du noyau.
                if volume_writer::busy() { return Err(sysabi::EAGAIN); }
                if VOLUME_EJECTED.swap(true, core::sync::atomic::Ordering::AcqRel) {
                    return Err(sysabi::ENODEV);
                }
                Ok(0)
            }
            Ok(_) => Err(sysabi::EBADF),
            Err(error) => Err(0u64.wrapping_sub(cap_error(error))),
        }
    }))
}

pub(super) fn lab_volume_size() -> Result<u64, u64> {
    if VOLUME_EJECTED.load(core::sync::atomic::Ordering::Acquire) {
        return Err(sysabi::ENODEV);
    }
    crate::blk::sectors_of(crate::blk::LAB_VOLUME).map_err(|_| sysabi::ENODEV)?
        .checked_mul(crate::blk::SECTOR as u64).ok_or(sysabi::EIO)
}

fn read_lab_volume(offset: u64, buffer: &mut [u8]) -> Result<usize, u64> {
    use crate::blk::{LAB_VOLUME, SECTOR};
    let count = (buffer.len() as u64).min(lab_volume_size()?.saturating_sub(offset)) as usize;
    if count == 0 {
        return Ok(0);
    }
    let within = (offset % SECTOR as u64) as usize;
    let end = within + count;
    let mut sectors = [0; 2 * SECTOR];
    let aligned = end.div_ceil(SECTOR) * SECTOR;
    let bounce = sectors.get_mut(..aligned).ok_or(sysabi::EIO)?;
    crate::blk::read_from(LAB_VOLUME, offset / SECTOR as u64, bounce).map_err(|_| sysabi::EIO)?;
    buffer[..count].copy_from_slice(&bounce[within..end]);
    Ok(count)
}

fn pread([raw, ptr, len, offset]: [u64; 4]) -> u64 {
    done(with_current(|process| -> Result<u64, u64> {
        let handle = sysabi::handle(raw).ok_or(sysabi::EBADF)?;
        let object = match process.caps.require(Handle(handle), rights::READ) {
            Ok(object @ (Object::Node { .. } | Object::Volume | Object::VolumeWriter)) => object,
            Ok(_) => return Err(sysabi::EBADF),
            Err(error) => return Err(0u64.wrapping_sub(cap_error(error))),
        };
        let wanted = (len as usize).min(IO_MAX);
        if wanted > 0 && !uaccess::writable(&process.space, ptr, wanted) {
            return Err(sysabi::EFAULT);
        }
        let mut buffer = [0u8; IO_MAX];
        let count = match object {
            Object::Node { slot, serial } => {
                let offset = usize::try_from(offset).map_err(|_| sysabi::EINVAL)?;
                with_fs(|fs| fs.read(NodeId { slot, serial }, offset, &mut buffer[..wanted])).map_err(fs_errno)?
            }
            Object::Volume if volume_writer::busy() => return Err(sysabi::EAGAIN),
            Object::Volume | Object::VolumeWriter => read_lab_volume(offset, &mut buffer[..wanted])?,
            _ => return Err(sysabi::EBADF),
        };
        if count > 0 {
            uaccess::copy_to_user(&process.space, ptr, &buffer[..count]).map_err(|_| sysabi::EFAULT)?;
        }
        Ok(count as u64)
    }))
}

#[path = "volume_writer.rs"]
pub(crate) mod volume_writer;

fn pwrite([raw, ptr, len, offset]: [u64; 4]) -> u64 {
    done(with_current(|process| -> Result<u64, u64> {
        if volume_writer::holds_writer(process, raw) {
            return volume_writer::write_sector(process, ptr, len, offset);
        }
        let (node, _) = node_of(process, raw, rights::WRITE)?;
        let wanted = (len as usize).min(IO_MAX);
        let mut buffer = [0u8; IO_MAX];
        if wanted > 0 {
            uaccess::copy_from_user(&process.space, ptr, &mut buffer[..wanted]).map_err(|_| sysabi::EFAULT)?;
        }
        let offset = usize::try_from(offset).map_err(|_| sysabi::EINVAL)?;
        let count = with_fs(|fs| fs.write(node, offset, &buffer[..wanted])).map_err(fs_errno)?;
        Ok(count as u64)
    }))
}

/// `fstat(handle, out_ptr)` : type (1 fichier, 2 dossier, 3 volume), taille (octets ou entrées), liens.
fn fstat([raw, out, ..]: [u64; 4]) -> u64 {
    done(with_current(|process| -> Result<u64, u64> {
        let handle = sysabi::handle(raw).ok_or(sysabi::EBADF)?;
        let object = match process.caps.require(Handle(handle), 0) {
            Ok(object @ (Object::Node { .. } | Object::Volume | Object::VolumeWriter)) => object,
            Ok(_) => return Err(sysabi::EBADF),
            Err(error) => return Err(0u64.wrapping_sub(cap_error(error))),
        };
        if !uaccess::writable(&process.space, out, 24) {
            return Err(sysabi::EFAULT);
        }
        let (kind, size, links) = match object {
            Object::Node { slot, serial } => {
                let stat = with_fs(|fs| fs.stat(NodeId { slot, serial })).map_err(fs_errno)?;
                (if stat.kind == Kind::File { 1u64 } else { 2 }, stat.size as u64, u64::from(stat.links))
            }
            Object::Volume | Object::VolumeWriter => {
                process.caps.require(Handle(handle), rights::READ)
                    .map_err(|error| 0u64.wrapping_sub(cap_error(error)))?;
                (3, lab_volume_size()?, 0)
            }
            _ => return Err(sysabi::EBADF),
        };
        let mut bytes = [0u8; 24];
        bytes[..8].copy_from_slice(&kind.to_le_bytes());
        bytes[8..16].copy_from_slice(&size.to_le_bytes());
        bytes[16..].copy_from_slice(&links.to_le_bytes());
        uaccess::copy_to_user(&process.space, out, &bytes).map_err(|_| sysabi::EFAULT)?;
        Ok(0)
    }))
}

/// `readdir(dir, index, out_ptr)`: the `index`-th entry as 64 bytes of NUL-padded name then a u64 kind; returns the name
/// length, 0 past the last entry.
fn readdir([raw, index, out, _]: [u64; 4]) -> u64 {
    done(with_current(|process| -> Result<u64, u64> {
        let (node, _) = node_of(process, raw, rights::READ)?;
        if !uaccess::writable(&process.space, out, 72) {
            return Err(sysabi::EFAULT);
        }
        let index = usize::try_from(index).map_err(|_| sysabi::EINVAL)?;
        let entry = with_fs(|fs| user_directory_entry(fs, node, index).map(|e| e.map(|(name, kind)| {
            let mut bytes = [0u8; 72];
            bytes[..name.len()].copy_from_slice(name);
            bytes[64..].copy_from_slice(&(if kind == Kind::File { 1u64 } else { 2 }).to_le_bytes());
            (bytes, name.len())
        })))
        .map_err(fs_errno)?;
        match entry {
            Some((bytes, length)) => {
                debug_assert!(length <= NAME_MAX);
                uaccess::copy_to_user(&process.space, out, &bytes).map_err(|_| sysabi::EFAULT)?;
                Ok(length as u64)
            }
            None => Ok(0),
        }
    }))
}

fn user_directory_entry(fs: &Fs, dir: NodeId, index: usize) -> Result<Option<(&[u8], Kind)>, FsError> {
    if dir != fs.root() {
        return fs.readdir(dir, index);
    }
    let mut remaining = index;
    for position in 0..crate::tmpfs::MAX_ENTRIES {
        let Some((name, kind)) = fs.readdir(dir, position)? else { break };
        if name != DESKTOP_ACCOUNT_NAME {
            if remaining == 0 {
                return Ok(Some((name, kind)));
            }
            remaining -= 1;
        }
    }
    Ok(None)
}

enum PathOp {
    Mkdir,
    Unlink,
}

fn path_op([raw, ptr, len, _]: [u64; 4], op: PathOp) -> u64 {
    done(with_current(|process| -> Result<u64, u64> {
        let (dir, _) = node_of(process, raw, rights::READ | rights::WRITE)?;
        let mut path = [0u8; PATH_MAX];
        let len = user_path(process, ptr, len, &mut path)?;
        with_fs(|fs| -> Result<(), FsError> {
            if desktop_account_path(fs, dir, &path[..len]) {
                return Err(FsError::NotFound);
            }
            let (parent, name) = fs.walk_parent(dir, &path[..len])?;
            match op {
                PathOp::Mkdir => fs.create(parent, name, Kind::Dir).map(|_| ()),
                PathOp::Unlink => fs.unlink(parent, name),
            }
        })
        .map_err(fs_errno)?;
        Ok(0)
    }))
}

fn ftruncate([raw, size, ..]: [u64; 4]) -> u64 {
    done(with_current(|process| -> Result<u64, u64> {
        let (node, _) = node_of(process, raw, rights::WRITE)?;
        let size = usize::try_from(size).map_err(|_| sysabi::EINVAL)?;
        with_fs(|fs| fs.truncate(node, size)).map_err(fs_errno)?;
        Ok(0)
    }))
}

/// `fsync(handle)`: commit the whole file system to its disk; returns the new generation. Needs `WRITE` on the node capability
/// (whoever may change the tree may make it durable).
fn fsync([raw, ..]: [u64; 4]) -> u64 {
    done(with_current(|process| -> Result<u64, u64> {
        if volume_writer::holds_writer(process, raw) { return volume_writer::flush(); }
        node_of(process, raw, rights::WRITE)?;
        sync()
    }))
}
