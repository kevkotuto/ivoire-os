use super::*;
use std::{collections::BTreeMap, path::Path, process::Command};

#[path = "volume.rs"]
#[allow(dead_code)]
mod reader;

const ORIGINAL: &[u8] = b"IVOIRE.TXT";
const NEW: &[u8] = b"nouveau.txt";
const CONTENT: &[u8] = b"Fichier neuf depuis Ivoire OS\n";
const FAULT: &str = "coupure simulee";

pub(super) struct Overlay<'a> {
    media: &'a [u8],
    durable: BTreeMap<u64, Sector>,
    pending: BTreeMap<u64, Sector>,
    cut: Option<usize>,
    tear: bool,
    operations: usize,
}

impl<'a> Overlay<'a> {
    pub(super) fn new(media: &'a [u8]) -> Self {
        Self {
            media,
            durable: BTreeMap::new(),
            pending: BTreeMap::new(),
            cut: None,
            tear: false,
            operations: 0,
        }
    }
    fn restart(&mut self) {
        self.pending.clear();
        self.cut = None;
    }
    fn checkpoint(&mut self) -> Result<(), &'static str> {
        let index = self.operations;
        self.operations += 1;
        if self.cut == Some(index) {
            Err(FAULT)
        } else {
            Ok(())
        }
    }
}

impl Target for Overlay<'_> {
    fn size(&self) -> u64 {
        self.media.len() as u64
    }

    fn read(&mut self, mut offset: u64, mut dst: &mut [u8]) -> Result<(), &'static str> {
        while !dst.is_empty() {
            let sector = offset / SECTOR as u64;
            let within = offset as usize % SECTOR;
            let count = dst.len().min(SECTOR - within);
            let image = self
                .pending
                .get(&sector)
                .or_else(|| self.durable.get(&sector));
            let start = offset as usize;
            let bytes = match image {
                Some(block) => &block[within..within + count],
                None => self.media.get(start..start + count).ok_or("hors image")?,
            };
            dst[..count].copy_from_slice(bytes);
            offset += count as u64;
            dst = &mut dst[count..];
        }
        Ok(())
    }

    fn write(&mut self, offset: u64, src: &[u8]) -> Result<(), &'static str> {
        assert_eq!(offset % SECTOR as u64, 0);
        let sector = offset / SECTOR as u64;
        let src: Sector = src.try_into().unwrap();
        if let Err(error) = self.checkpoint() {
            if self.tear {
                let mut old = [0; SECTOR];
                self.read(offset, &mut old)?;
                old[..SECTOR / 2].copy_from_slice(&src[..SECTOR / 2]);
                self.durable.insert(sector, old);
            }
            return Err(error);
        }
        self.pending.insert(sector, src);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        self.checkpoint()?;
        self.durable.append(&mut self.pending);
        Ok(())
    }
}

fn fixture(format: &str) -> Vec<u8> {
    let source = Path::new(file!())
        .ancestors()
        .nth(4)
        .unwrap()
        .join("tests/fixtures")
        .join(format!("{format}-ivoire-test.img.gz"));
    let output = Command::new("gzip")
        .arg("-dc")
        .arg(source)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn file(target: &mut impl Target, name: &[u8]) -> Result<Vec<u8>, &'static str> {
    let boot = read(target, 0)?;
    let volume = reader::inspect(&boot, target.size())?;
    let mut bytes = vec![0; MAX_EXPORT_BYTES];
    let len = reader::read_root_file(&volume, name, &mut bytes, |at, dst| target.read(at, dst))?;
    Ok(bytes[..len].to_vec())
}

fn no_writes(testing: &Overlay<'_>) {
    assert_eq!(testing.operations, 0);
    assert!(testing.pending.is_empty());
    assert!(testing.durable.is_empty());
}

#[test]
fn create_and_read_without_overwriting_real_fixtures() {
    for format in ["fat32", "exfat"] {
        let media = fixture(format);
        let mut disk = Overlay::new(&media);
        let original = file(&mut disk, ORIGINAL).unwrap();
        assert_eq!(
            export(&mut disk, b"ivoire.txt", CONTENT),
            Err(NAME_EXISTS),
            "{format}"
        );
        no_writes(&disk);
        assert_eq!(
            export(&mut disk, b"../OUPS.TXT", CONTENT),
            Err("nom ASCII 8.3 attendu")
        );
        no_writes(&disk);
        assert!(export(&mut disk, NEW, b"").is_err());
        no_writes(&disk);
        export(&mut disk, NEW, CONTENT).unwrap();
        disk.restart();
        assert_eq!(file(&mut disk, ORIGINAL).unwrap(), original, "{format}");
        assert_eq!(file(&mut disk, NEW).unwrap(), CONTENT, "{format}");
        let previous = disk.durable.clone();
        let operations = disk.operations;
        assert_eq!(
            export(&mut disk, b"NOUVEAU.TXT", b"autre"),
            Err(NAME_EXISTS),
            "{format}"
        );
        assert_eq!(disk.operations, operations);
        assert_eq!(disk.durable, previous);
    }
}

#[test]
fn interruptions_never_publish_incomplete_contents() {
    let content: Vec<_> = (0..MAX_EXPORT_BYTES)
        .map(|index| (index % 251) as u8)
        .collect();
    for (format, absent) in [
        ("fat32", "fichier absent a la racine FAT32"),
        ("exfat", "fichier absent a la racine exFAT"),
    ] {
        let media = fixture(format);
        let mut clean = Overlay::new(&media);
        let original = file(&mut clean, ORIGINAL).unwrap();
        assert_eq!(
            export(&mut clean, NEW, &vec![0; MAX_EXPORT_BYTES + 1]),
            Err("export limite a 64 Kio")
        );
        no_writes(&clean);
        export(&mut clean, NEW, &content).unwrap();
        clean.restart();
        assert_eq!(file(&mut clean, NEW).unwrap(), content);
        for tear in [false, true] {
            for cut in 0..clean.operations {
                let mut disk = Overlay::new(&media);
                disk.cut = Some(cut);
                disk.tear = tear;
                assert_eq!(
                    export(&mut disk, NEW, &content),
                    Err(FAULT),
                    "{format} {cut} {tear}"
                );
                disk.restart();
                assert_eq!(
                    file(&mut disk, ORIGINAL).unwrap(),
                    original,
                    "{format} {cut} {tear}"
                );
                let result = file(&mut disk, NEW);
                assert!(
                    result.as_deref() == Ok(content.as_slice()) || result == Err(absent),
                    "{format} {cut} {tear}: {:?}",
                    result.as_ref().map(Vec::len)
                );
            }
        }
    }
}

#[test]
fn fragmented_free_space_is_refused_without_writes() {
    for format in ["fat32", "exfat"] {
        let mut media = fixture(format);
        let cluster_bytes = if format == "fat32" {
            let reserved = usize::from(u16_at(&media, 14));
            let fat_sectors = u32_at(&media, 36) as usize;
            let sectors_per_cluster = usize::from(media[13]);
            let fats = usize::from(media[16]);
            let count = (u32_at(&media, 32) as usize - (reserved + fats * fat_sectors))
                / sectors_per_cluster;
            for copy in 0..fats {
                let base = (reserved + copy * fat_sectors) * SECTOR;
                for cluster in (3..=count + 1).step_by(2) {
                    put32(&mut media, base + cluster * 4, 0x0fff_ffff);
                }
            }
            sectors_per_cluster * SECTOR
        } else {
            let heap = u32_at(&media, 88) as usize;
            let root_cluster = u32_at(&media, 96) as usize;
            let cluster_bytes = SECTOR << media[109];
            let count = u32_at(&media, 92) as usize;
            let root = heap * SECTOR + (root_cluster - 2) * cluster_bytes;
            let bitmap = media[root..root + cluster_bytes]
                .chunks_exact(32)
                .find(|entry| entry[0] == 0x81)
                .unwrap();
            let bitmap_first = u32_at(bitmap, 20) as usize;
            let bitmap = heap * SECTOR + (bitmap_first - 2) * cluster_bytes;
            for bit in (1..count).step_by(2) {
                media[bitmap + bit / 8] |= 1 << (bit % 8);
            }
            cluster_bytes
        };
        let mut disk = Overlay::new(&media);
        assert_eq!(
            export(&mut disk, NEW, &vec![0x55; cluster_bytes + 1]),
            Err(NO_CLUSTER),
            "{format}"
        );
        no_writes(&disk);
    }
}

#[test]
fn interrupted_metadata_is_marked_and_blocks_the_next_export() {
    for format in ["fat32", "exfat"] {
        let media = fixture(format);
        let mut disk = Overlay::new(&media);
        let sectors = if format == "fat32" {
            media[13] as usize
        } else {
            1usize << media[109]
        };
        // Après les données et deux écritures miroir du marqueur, couper
        // la première écriture d'allocation. Le dernier flush est celui du marqueur.
        disk.cut = Some(sectors + 4);
        assert_eq!(export(&mut disk, NEW, CONTENT), Err(FAULT));
        disk.restart();
        let operations = disk.operations;
        let before = disk.durable.clone();
        assert_eq!(export(&mut disk, NEW, CONTENT), Err(DIRTY), "{format}");
        assert_eq!(disk.operations, operations);
        assert_eq!(disk.durable, before);
    }
}
