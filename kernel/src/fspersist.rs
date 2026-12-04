//! Crash-safe placement of a file-system image on a disk (`tmpfs::persist`): two superblock slots and two image areas, written
//! alternately. A commit writes the new image into the area the *older* generation used, flushes, and only then writes the
//! superblock of the new generation (slot = generation % 2) and flushes again. `load` takes the newest fully verified copy.
//! La première création scelle son intention avant d'écrire l'image. Sans copie valide, un disque ambigu reste protégé
//! contre les nouvelles écritures. Le secteur du premier superbloc remplace durablement les sceaux de création.
use alloc::vec::Vec;

use super::image::{self, crc32};
use super::Fs;

pub const SECTOR: usize = 512;
/// Largest transfer the block driver takes in one request.
const CHUNK: usize = 8 * SECTOR;
const SUPER_MAGIC: u32 = 0x4253_5649; // "IVSB"
const SUPER_VERSION: u32 = 1;
const INIT_STAMP_OFFSETS: [usize; 2] = [32, SECTOR / 2 + 32];
const INIT_BODY: [u8; 8] = *b"IVIN\x01\x00\x00\x00";
const IMAGE_HEADER: usize = 16;
const MAX_IMAGE_BYTES: usize = IMAGE_HEADER + super::MAX_TOTAL + super::MAX_NODES * (8 + super::NAME_MAX);

pub trait Disk {
    fn sectors(&self) -> u64;
    fn read(&mut self, sector: u64, out: &mut [u8]) -> Result<(), ()>;
    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), ()>;
    /// Make everything written so far durable.
    fn flush(&mut self) -> Result<(), ()>;
    #[cfg(feature = "test-persist-cut")]
    fn checkpoint(&mut self, _point: CommitPoint) {}
}

#[cfg(feature = "test-persist-cut")]
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum CommitPoint {
    FirstImageChunk = 1,
    ImageWritten = 2,
    ImageFlushed = 3,
    SuperblockWritten = 4,
    SuperblockFlushed = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersistError {
    /// The disk reported an error.
    Io,
    /// The image does not fit in an area of this disk.
    TooBig,
    /// Disk too small to hold two superblocks and two areas.
    DiskTooSmall,
    /// Aucune génération vérifiable et support impossible à reconnaître comme vierge.
    Corrupt,
    /// La génération maximale a déjà été écrite.
    GenerationExhausted,
}

pub enum Load {
    /// Disque vierge ou première création interrompue avant la validation du superbloc.
    Empty,
    /// Génération intègre, éventuellement la plus ancienne lorsque l'autre copie est endommagée.
    Loaded { fs: Fs, generation: u64, recovered: bool },
    /// Copie récupérée pour lecture, sans autoriser de nouvelles écritures sur ce support.
    ReadOnly { fs: Fs, generation: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Superblock {
    generation: u64,
    length: u64,
    crc: u32,
}

fn area_sectors(disk_sectors: u64) -> u64 {
    disk_sectors.saturating_sub(2) / 2
}

fn area_start(disk_sectors: u64, area: u64) -> u64 {
    2 + area * area_sectors(disk_sectors)
}

fn encode(superblock: &Superblock) -> [u8; SECTOR] {
    let mut sector = [0u8; SECTOR];
    sector[0..4].copy_from_slice(&SUPER_MAGIC.to_le_bytes());
    sector[4..8].copy_from_slice(&SUPER_VERSION.to_le_bytes());
    sector[8..16].copy_from_slice(&superblock.generation.to_le_bytes());
    sector[16..24].copy_from_slice(&superblock.length.to_le_bytes());
    sector[24..28].copy_from_slice(&superblock.crc.to_le_bytes());
    let check = crc32(&sector[..SECTOR - 4]);
    sector[SECTOR - 4..].copy_from_slice(&check.to_le_bytes());
    sector
}

fn decode_fields(sector: &[u8; SECTOR], slot: u64, disk_sectors: u64) -> Option<Superblock> {
    let word = |at: usize| u32::from_le_bytes(sector[at..at + 4].try_into().unwrap_or([0; 4]));
    let long = |at: usize| u64::from_le_bytes(sector[at..at + 8].try_into().unwrap_or([0; 8]));
    if word(0) != SUPER_MAGIC || word(4) != SUPER_VERSION {
        return None;
    }
    let superblock = Superblock { generation: long(8), length: long(16), crc: word(24) };
    // the slot a generation lives in is fixed by the generation: a superblock found in the wrong slot is not ours
    let max_length = area_sectors(disk_sectors).saturating_mul(SECTOR as u64).min(MAX_IMAGE_BYTES as u64);
    if superblock.generation == 0 || superblock.generation % 2 != slot
        || !(IMAGE_HEADER as u64..=max_length).contains(&superblock.length)
    {
        return None;
    }
    Some(superblock)
}

fn decode(sector: &[u8; SECTOR], slot: u64, disk_sectors: u64) -> Option<Superblock> {
    if sector[SECTOR - 4..] != crc32(&sector[..SECTOR - 4]).to_le_bytes() {
        return None;
    }
    decode_fields(sector, slot, disk_sectors)
}

fn initial_sector() -> [u8; SECTOR] {
    let mut sector = [0; SECTOR];
    let checksum = crc32(&INIT_BODY).to_le_bytes();
    for offset in INIT_STAMP_OFFSETS {
        sector[offset..offset + 8].copy_from_slice(&INIT_BODY);
        sector[offset + 8..offset + 12].copy_from_slice(&checksum);
    }
    sector
}

fn initializing(sector: &[u8; SECTOR]) -> bool {
    let expected = initial_sector();
    INIT_STAMP_OFFSETS.iter().any(|&offset| sector[offset..offset + 12] == expected[offset..offset + 12])
}

fn zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|&byte| byte == 0)
}

fn empty_area<D: Disk>(disk: &mut D, area: u64) -> Result<bool, PersistError> {
    let total = disk.sectors();
    let start = area_start(total, area);
    let sectors = area_sectors(total).min(MAX_IMAGE_BYTES.div_ceil(SECTOR) as u64);
    let mut block = [0; CHUNK];
    for offset in (0..sectors).step_by(CHUNK / SECTOR) {
        let size = ((sectors - offset) as usize * SECTOR).min(CHUNK);
        let bytes = &mut block[..size];
        disk.read(start + offset, bytes).map_err(|_| PersistError::Io)?;
        if !zero(bytes) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn read_image<D: Disk>(disk: &mut D, superblock: &Superblock) -> Result<Vec<u8>, PersistError> {
    let start = area_start(disk.sectors(), superblock.generation % 2);
    let length = superblock.length as usize;
    let mut bytes = alloc::vec![0u8; length.div_ceil(SECTOR) * SECTOR];
    for (index, chunk) in bytes.chunks_mut(CHUNK).enumerate() {
        disk.read(start + (index * CHUNK / SECTOR) as u64, chunk).map_err(|_| PersistError::Io)?;
    }
    bytes.truncate(length);
    Ok(bytes)
}

fn verified_image<D: Disk>(disk: &mut D, superblock: &Superblock) -> Result<Option<Fs>, PersistError> {
    let bytes = read_image(disk, superblock)?;
    if crc32(&bytes) != superblock.crc {
        return Ok(None);
    }
    Ok(image::deserialize(&bytes).ok())
}

/// Recharge une copie vérifiable, ou refuse la réinitialisation d'un support ambigu.
pub fn load<D: Disk>(disk: &mut D) -> Result<Load, PersistError> {
    let total = disk.sectors();
    if total < 6 {
        return Err(PersistError::DiskTooSmall);
    }
    let mut slots = [[0; SECTOR]; 2];
    let mut candidates = [None; 2];
    let mut io_error = false;
    let mut recovered = false;
    for (slot, sector) in slots.iter_mut().enumerate() {
        if disk.read(slot as u64, sector).is_err() {
            io_error = true;
            continue;
        }
        candidates[slot] = decode(sector, slot as u64, total);
        recovered |= candidates[slot].is_none() && !zero(sector) && !(slot == 1 && initializing(sector));
    }
    candidates.sort_unstable_by_key(|value| core::cmp::Reverse(value.map(|superblock| superblock.generation)));
    for superblock in candidates.into_iter().flatten() {
        let generation = superblock.generation;
        match verified_image(disk, &superblock) {
            Ok(Some(fs)) if io_error => return Ok(Load::ReadOnly { fs, generation }),
            Ok(Some(fs)) => return Ok(Load::Loaded { fs, generation, recovered }),
            Ok(None) => recovered = true,
            Err(_) => io_error = true,
        }
    }
    if io_error {
        return Err(PersistError::Io);
    }
    if !zero(&slots[0]) || candidates.iter().any(Option::is_some) {
        return Err(PersistError::Corrupt);
    }
    if initializing(&slots[1]) && empty_area(disk, 0)? {
        return Ok(Load::Empty);
    }
    if zero(&slots[1]) && empty_area(disk, 0)? && empty_area(disk, 1)? {
        return Ok(Load::Empty);
    }
    // Une déchirure destructive du tout premier superbloc peut effacer les deux
    // sceaux. Le préfixe restant ne suffit qu'à retrouver une image vérifiable.
    if let Some(first) = decode_fields(&slots[1], 1, total).filter(|block| block.generation == 1) {
        if let Some(fs) = verified_image(disk, &first)? {
            return Ok(Load::ReadOnly { fs, generation: 1 });
        }
    }
    Err(PersistError::Corrupt)
}

/// Write `fs` as generation `previous + 1`; returns the new generation. Nothing the previous generation needs is touched.
pub fn commit<D: Disk>(disk: &mut D, fs: &Fs, previous: u64) -> Result<u64, PersistError> {
    commit_observed(disk, fs, previous, || {})
}

/// Notify the caller between synchronous steps. The observer must not block or enter the VFS.
pub(crate) fn commit_observed<D: Disk>(
    disk: &mut D, fs: &Fs, previous: u64, mut progress: impl FnMut(),
) -> Result<u64, PersistError> {
    let total = disk.sectors();
    if total < 6 {
        return Err(PersistError::DiskTooSmall);
    }
    let bytes = image::serialize(fs);
    if bytes.len() as u64 > area_sectors(total).saturating_mul(SECTOR as u64) {
        return Err(PersistError::TooBig);
    }
    let generation = previous.checked_add(1).ok_or(PersistError::GenerationExhausted)?;
    progress();
    if previous == 0 {
        // Même secteur que le premier superbloc : son écriture enlève les deux sceaux.
        disk.write(1, &initial_sector()).map_err(|_| PersistError::Io)?;
        disk.flush().map_err(|_| PersistError::Io)?;
        progress();
    }
    let start = area_start(total, generation % 2);
    let mut padded = bytes.clone();
    padded.resize(bytes.len().div_ceil(SECTOR) * SECTOR, 0);
    for (index, chunk) in padded.chunks(CHUNK).enumerate() {
        disk.write(start + (index * CHUNK / SECTOR) as u64, chunk).map_err(|_| PersistError::Io)?;
        #[cfg(feature = "test-persist-cut")]
        if index == 0 {
            disk.checkpoint(CommitPoint::FirstImageChunk);
        }
        progress();
    }
    #[cfg(feature = "test-persist-cut")]
    disk.checkpoint(CommitPoint::ImageWritten);
    disk.flush().map_err(|_| PersistError::Io)?; // the image is stable before any superblock points at it
    #[cfg(feature = "test-persist-cut")]
    disk.checkpoint(CommitPoint::ImageFlushed);
    progress();
    let superblock = Superblock { generation, length: bytes.len() as u64, crc: crc32(&bytes) };
    disk.write(generation % 2, &encode(&superblock)).map_err(|_| PersistError::Io)?;
    #[cfg(feature = "test-persist-cut")]
    disk.checkpoint(CommitPoint::SuperblockWritten);
    progress();
    disk.flush().map_err(|_| PersistError::Io)?;
    #[cfg(feature = "test-persist-cut")]
    disk.checkpoint(CommitPoint::SuperblockFlushed);
    Ok(generation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Kind;

    /// A disk in memory that can lose power at any write or flush, optionally tearing the write in progress.
    struct CrashDisk {
        data: Vec<u8>,
        unreadable_sector: Option<u64>,
        /// Index of the operation (write or flush) at which power is lost.
        crash_at: Option<usize>,
        /// What happens to the write in progress at the crash: nothing, its first half, or a corrupted tail.
        torn: Torn,
        operations: usize,
        crashed: bool,
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Torn {
        Lost,
        FirstHalf,
        Garbage,
    }

    impl CrashDisk {
        fn new(sectors: usize) -> CrashDisk {
            CrashDisk { data: vec![0; sectors * SECTOR], unreadable_sector: None, crash_at: None, torn: Torn::Lost,
                operations: 0, crashed: false }
        }
    }

    impl Disk for CrashDisk {
        fn sectors(&self) -> u64 {
            (self.data.len() / SECTOR) as u64
        }
        fn read(&mut self, sector: u64, out: &mut [u8]) -> Result<(), ()> {
            if self.unreadable_sector.is_some_and(|fault| (sector..sector + out.len().div_ceil(SECTOR) as u64).contains(&fault)) {
                return Err(());
            }
            let at = sector as usize * SECTOR;
            out.copy_from_slice(self.data.get(at..at + out.len()).ok_or(())?);
            Ok(())
        }
        fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), ()> {
            if self.crashed {
                return Err(());
            }
            let at = sector as usize * SECTOR;
            if self.crash_at == Some(self.operations) {
                self.crashed = true;
                match self.torn {
                    Torn::Lost => {}
                    Torn::FirstHalf => {
                        let half = data.len() / 2;
                        self.data[at..at + half].copy_from_slice(&data[..half]);
                    }
                    Torn::Garbage => {
                        let half = data.len() / 2;
                        self.data[at..at + half].copy_from_slice(&data[..half]);
                        for byte in &mut self.data[at + half..at + data.len()] {
                            *byte = 0xA5;
                        }
                    }
                }
                return Err(());
            }
            self.operations += 1;
            self.data.get_mut(at..at + data.len()).ok_or(())?.copy_from_slice(data);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), ()> {
            if self.crashed || self.crash_at == Some(self.operations) {
                self.crashed = true;
                return Err(());
            }
            self.operations += 1;
            Ok(())
        }
    }

    fn state(version: u8) -> Fs {
        let mut fs = Fs::new();
        let root = fs.root();
        let dir = fs.create(root, b"etc", Kind::Dir).unwrap();
        let file = fs.create(dir, b"motd", Kind::File).unwrap();
        fs.write(file, 0, &vec![version; 6000 + usize::from(version) * 100]).unwrap();
        for i in 0..u16::from(version) {
            let extra = fs.create(root, format!("f{i}").as_bytes(), Kind::File).unwrap();
            fs.write(extra, 0, &[version; 100]).unwrap();
        }
        fs
    }

    fn same(a: &Fs, b: &Fs) -> bool {
        image::serialize(a) == image::serialize(b)
    }

    fn loaded(disk: &mut CrashDisk) -> (Fs, u64) {
        match load(disk).unwrap() {
            Load::Loaded { fs, generation, .. } => (fs, generation),
            _ => panic!("une génération vérifiable est nécessaire"),
        }
    }

    #[test]
    fn a_blank_disk_has_nothing_and_a_commit_round_trips() {
        let mut disk = CrashDisk::new(256);
        assert!(matches!(load(&mut disk), Ok(Load::Empty)));
        let first = state(1);
        assert_eq!(commit(&mut disk, &first, 0), Ok(1));
        let (first_copy, generation) = loaded(&mut disk);
        assert_eq!(generation, 1);
        assert!(same(&first_copy, &first));
        let second = state(2);
        assert_eq!(commit(&mut disk, &second, 1), Ok(2));
        let (second_copy, generation) = loaded(&mut disk);
        assert_eq!(generation, 2);
        assert!(same(&second_copy, &second));
        // many generations alternate between the two areas
        let mut last = 2;
        for round in 3..20u8 {
            last = commit(&mut disk, &state(round % 7 + 1), last).unwrap();
            let (loaded, generation) = loaded(&mut disk);
            assert_eq!((generation, same(&loaded, &state(round % 7 + 1))), (last, true));
        }
    }

    #[test]
    fn power_loss_at_every_step_leaves_the_old_or_the_new_state_never_anything_else() {
        let old = state(2);
        let new = state(5);
        for torn in [Torn::Lost, Torn::FirstHalf, Torn::Garbage] {
            // count the operations of a clean commit first
            let mut probe = CrashDisk::new(512);
            commit(&mut probe, &old, 0).unwrap();
            let before = probe.operations;
            commit(&mut probe, &new, 1).unwrap();
            let steps = probe.operations - before;
            assert!(steps >= 4, "an image, a flush, a superblock and a flush at least");
            for step in 0..=steps {
                let mut disk = CrashDisk::new(512);
                commit(&mut disk, &old, 0).unwrap();
                disk.operations = 0;
                disk.crash_at = Some(step);
                disk.torn = torn;
                let result = commit(&mut disk, &new, 1);
                // reboot: the disk is whatever it is now, power is back
                disk.crash_at = None;
                disk.crashed = false;
                let (loaded, generation) = loaded(&mut disk);
                if result.is_ok() {
                    assert!(same(&loaded, &new) && generation == 2, "an acknowledged commit must be there (step {step})");
                } else {
                    assert!(same(&loaded, &old) || same(&loaded, &new), "step {step}: neither the old nor the new state");
                    assert_eq!(same(&loaded, &new), generation == 2);
                }
            }
        }
    }

    #[test]
    fn a_volatile_write_cache_discards_everything_after_the_last_completed_flush() {
        struct WriteBack {
            stable: CrashDisk,
            pending: Vec<(u64, Vec<u8>)>,
            flushes_left: usize,
        }

        impl Disk for WriteBack {
            fn sectors(&self) -> u64 { self.stable.sectors() }
            fn read(&mut self, sector: u64, out: &mut [u8]) -> Result<(), ()> {
                self.stable.read(sector, out)
            }
            fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), ()> {
                self.pending.push((sector, data.to_vec()));
                Ok(())
            }
            fn flush(&mut self) -> Result<(), ()> {
                self.flushes_left = self.flushes_left.checked_sub(1).ok_or(())?;
                for (sector, data) in self.pending.drain(..) {
                    self.stable.write(sector, &data)?;
                }
                Ok(())
            }
        }

        let (old, new) = (state(1), state(4));
        for completed in 0..=2 {
            let mut stable = CrashDisk::new(256);
            commit(&mut stable, &old, 0).unwrap();
            let mut disk = WriteBack { stable, pending: Vec::new(), flushes_left: completed };
            let result = commit(&mut disk, &new, 1);
            assert_eq!(result.is_ok(), completed == 2);
            // La coupure efface le cache; seul le support stable redémarre.
            let (fs, generation) = loaded(&mut disk.stable);
            let (expected, sequence) = if completed < 2 { (&old, 1) } else { (&new, 2) };
            assert_eq!(generation, sequence);
            assert!(same(&fs, expected));
        }
    }

    #[test]
    fn every_first_commit_interruption_is_safe() {
        let new = state(3);
        let mut clean = CrashDisk::new(256);
        commit(&mut clean, &new, 0).unwrap();
        assert!(!initializing(clean.data[SECTOR..2 * SECTOR].try_into().unwrap()));
        for torn in [Torn::Lost, Torn::FirstHalf, Torn::Garbage] {
            for step in 0..=clean.operations {
                let mut disk = CrashDisk::new(256);
                disk.crash_at = Some(step);
                disk.torn = torn;
                let result = commit(&mut disk, &new, 0);
                disk.crash_at = None;
                disk.crashed = false;
                match load(&mut disk).unwrap() {
                    Load::Empty => {
                        assert!(result.is_err(), "step {step}");
                        assert_eq!(commit(&mut disk, &new, 0), Ok(1));
                        assert!(same(&loaded(&mut disk).0, &new));
                    }
                    Load::Loaded { fs, generation: 1, .. } => assert!(same(&fs, &new)),
                    Load::ReadOnly { fs, generation: 1 } => {
                        assert!(result.is_err(), "step {step}");
                        assert!(same(&fs, &new));
                    }
                    _ => panic!("step {step}: unexpected generation"),
                }
            }
        }
    }

    #[test]
    fn a_damaged_newest_generation_falls_back_to_the_older_one() {
        let (old, new) = (state(1), state(4));
        let mut disk = CrashDisk::new(256);
        commit(&mut disk, &old, 0).unwrap();
        commit(&mut disk, &new, 1).unwrap();
        // flip one bit anywhere in the newest image: the CRC refuses it and generation 1 is loaded
        let area_two = area_start(256, 0) as usize * SECTOR; // generation 2 lives in area 0
        for offset in [0usize, 7, 100, 1000, 3000] {
            let mut damaged = CrashDisk::new(256);
            damaged.data.copy_from_slice(&disk.data);
            damaged.data[area_two + offset] ^= 0x10;
            match load(&mut damaged).unwrap() {
                Load::Loaded { fs, generation: 1, recovered: true } => assert!(same(&fs, &old)),
                _ => panic!("copie ancienne attendue à l'octet {offset}"),
            }
        }
        // a damaged superblock does the same
        let mut damaged = CrashDisk::new(256);
        damaged.data.copy_from_slice(&disk.data);
        damaged.data[0 * SECTOR + 9] ^= 1; // slot 0 holds generation 2
        let (loaded, generation) = loaded(&mut damaged);
        assert_eq!(generation, 1);
        assert!(same(&loaded, &old));
        // both generations damaged: preserve the disk
        damaged.data[SECTOR + 9] ^= 1;
        assert!(matches!(load(&mut damaged), Err(PersistError::Corrupt)));
    }

    #[test]
    fn missing_superblocks_do_not_hide_used_areas() {
        let mut disk = CrashDisk::new(256);
        commit(&mut disk, &state(1), 0).unwrap();
        disk.data[..2 * SECTOR].fill(0);
        assert!(matches!(load(&mut disk), Err(PersistError::Corrupt)));
    }

    #[test]
    fn unreadable_sectors_do_not_enable_writes() {
        let mut disk = CrashDisk::new(256);
        disk.unreadable_sector = Some(2);
        assert!(matches!(load(&mut disk), Err(PersistError::Io)));
        disk.unreadable_sector = None;
        let old = state(1);
        commit(&mut disk, &old, 0).unwrap();
        commit(&mut disk, &state(2), 1).unwrap();
        for fault in [0, area_start(256, 0)] {
            disk.unreadable_sector = Some(fault);
            match load(&mut disk).unwrap() {
                Load::ReadOnly { fs, generation: 1 } => assert!(same(&fs, &old)),
                _ => panic!("ancienne copie lisible attendue"),
            }
        }
    }

    #[test]
    fn initial_stamps_are_checked_and_only_for_the_first_attempt() {
        let mut disk = CrashDisk::new(256);
        disk.write(1, &initial_sector()).unwrap();
        let area_one = area_start(256, 1) as usize * SECTOR;
        disk.data[area_one] = 42;
        assert!(matches!(load(&mut disk), Ok(Load::Empty)));
        let area_zero = area_start(256, 0) as usize * SECTOR;
        disk.data[area_zero] = 42;
        assert!(matches!(load(&mut disk), Err(PersistError::Corrupt)));
        disk.data[area_zero] = 0;
        for offset in INIT_STAMP_OFFSETS {
            disk.data[SECTOR + offset + 8] ^= 1;
        }
        assert!(matches!(load(&mut disk), Err(PersistError::Corrupt)));
    }

    #[test]
    fn every_single_bit_flip_in_the_used_part_of_the_disk_is_survived() {
        let (old, new) = (state(1), state(2));
        let mut disk = CrashDisk::new(64);
        commit(&mut disk, &old, 0).unwrap();
        commit(&mut disk, &new, 1).unwrap();
        let used: Vec<usize> = (0..disk.data.len()).filter(|&at| disk.data[at] != 0 || at < 2 * SECTOR).collect();
        assert!(!used.is_empty());
        for at in used {
            for bit in [0u8, 3, 7] {
                let mut damaged = CrashDisk::new(64);
                damaged.data.copy_from_slice(&disk.data);
                damaged.data[at] ^= 1 << bit;
                match load(&mut damaged).unwrap() {
                    Load::Loaded { fs, .. } => assert!(same(&fs, &old) || same(&fs, &new), "byte {at} bit {bit}: garbage loaded"),
                    _ => panic!("byte {at} bit {bit}: both generations lost to one flipped bit"),
                }
            }
        }
    }

    #[test]
    fn too_big_and_too_small_are_reported() {
        let mut tiny = CrashDisk::new(4);
        assert_eq!(load(&mut tiny).err(), Some(PersistError::DiskTooSmall));
        assert_eq!(commit(&mut tiny, &state(1), 0).err(), Some(PersistError::DiskTooSmall));
        let mut small = CrashDisk::new(8); // areas of 3 sectors: 1536 bytes
        let before = small.data.clone();
        assert_eq!(commit(&mut small, &state(3), 0).err(), Some(PersistError::TooBig));
        assert_eq!(small.data, before, "an image that does not fit writes nothing");
    }

    #[test]
    fn a_superblock_in_the_wrong_slot_or_with_an_absurd_length_is_ignored() {
        let mut disk = CrashDisk::new(256);
        commit(&mut disk, &state(2), 0).unwrap();
        let (mut one, mut copy) = ([0u8; SECTOR], CrashDisk::new(256));
        copy.data.copy_from_slice(&disk.data);
        one.copy_from_slice(&copy.data[SECTOR..2 * SECTOR]); // generation 1 lives in slot 1
        copy.data.copy_within(SECTOR..2 * SECTOR, 0); // the same superblock copied into slot 0
        copy.data[SECTOR..2 * SECTOR].fill(0); // and removed from its own slot
        assert!(matches!(load(&mut copy), Err(PersistError::Corrupt)), "generation 1 does not belong in slot 0");
        let hostile = Superblock { generation: 3, length: u64::MAX, crc: 0 };
        let mut forged = CrashDisk::new(256);
        forged.data[SECTOR..2 * SECTOR].copy_from_slice(&encode(&hostile));
        assert!(matches!(load(&mut forged), Err(PersistError::Corrupt)), "a length beyond the area is refused before anything is read");
    }
}
