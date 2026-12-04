//! Écriture exFAT 1.0 monomiroir, fichiers contigus.
use super::*;

const EOC: u32 = u32::MAX;
const BOOT_BACKUP: u64 = 12;
const DIRTY_FLAG: u16 = 2;
const BITS_PER_SECTOR: u32 = (SECTOR * 8) as u32;

struct Layout {
    fat: u64,
    heap: u64,
    clusters: u32,
    sectors: u32,
    root: u32,
}

impl Layout {
    fn parse(boot: &Sector, size: u64) -> Result<Self, &'static str> {
        let total = u64_at(boot, 72);
        let fat = u64::from(u32_at(boot, 80));
        let fat_length = u64::from(u32_at(boot, 84));
        let heap = u64::from(u32_at(boot, 88));
        let clusters = u32_at(boot, 92);
        let root = u32_at(boot, 96);
        if !boot.starts_with(b"\xeb\x76\x90EXFAT   ")
            || boot[11..64].iter().any(|&byte| byte != 0)
            || u16_at(boot, 104) != 0x0100
            || boot[108] != 9
            || boot[109] > 7
            || boot[110] != 1
            || !matches!(boot[112], 0..=100 | 0xff)
            || fat < 24
            || fat_length == 0
            || fat + fat_length > heap
            || total > size / SECTOR as u64
            || total < 2048
            || !(1..=0xffff_fff5).contains(&clusters)
            || !(2..=clusters + 1).contains(&root)
            || fat_length * (SECTOR as u64 / 4) < u64::from(clusters) + 2
        {
            return Err(INVALID);
        }
        let sectors = 1 << boot[109];
        if (total.checked_sub(heap).ok_or(INVALID)? / u64::from(sectors)).min(0xffff_fff5)
            != u64::from(clusters)
        {
            return Err(INVALID);
        }
        Ok(Self {
            fat,
            heap,
            clusters,
            sectors,
            root,
        })
    }

    fn sector(&self, cluster: u32) -> Result<u64, &'static str> {
        if !(2..=self.clusters + 1).contains(&cluster) {
            return Err(INVALID);
        }
        Ok(self.heap + u64::from(cluster - 2) * u64::from(self.sectors))
    }

    fn fat_entry(&self, target: &mut impl Target, cluster: u32) -> Result<u32, &'static str> {
        let sector = read(target, self.fat + u64::from(cluster / 128))?;
        Ok(u32_at(&sector, (cluster % 128) as usize * 4))
    }
}

fn boot_region(target: &mut impl Target, at: u64) -> Result<Sector, &'static str> {
    let first = read(target, at)?;
    if u16_at(&first, 106) != 0 {
        return Err(DIRTY);
    }
    let mut checksum = 0u32;
    for i in 0..11 {
        let sector = if i == 0 { first } else { read(target, at + i)? };
        for (offset, &byte) in sector.iter().enumerate() {
            if i != 0 || !matches!(offset, 106 | 107 | 112) {
                checksum = checksum.rotate_right(1).wrapping_add(u32::from(byte));
            }
        }
    }
    let signature = read(target, at + 11)?;
    if !signature
        .chunks_exact(4)
        .all(|word| u32_at(word, 0) == checksum)
    {
        return Err(INVALID);
    }
    Ok(first)
}

#[derive(Clone, Copy)]
struct SystemFile {
    first: u32,
    bytes: u64,
}

impl SystemFile {
    fn entry(entry: &[u8]) -> Self {
        Self {
            first: u32_at(entry, 20),
            bytes: u64_at(entry, 24),
        }
    }

    fn extent(
        self,
        layout: &Layout,
        target: &mut impl Target,
    ) -> Result<core::ops::Range<u32>, &'static str> {
        let count = self
            .bytes
            .div_ceil(u64::from(layout.sectors) * SECTOR as u64);
        if count == 0 || count > 4096 {
            return Err(INVALID);
        }
        let end = self.first.checked_add(count as u32).ok_or(INVALID)?;
        layout.sector(self.first)?;
        layout.sector(end - 1)?;
        for cluster in self.first..end {
            let expected = if cluster + 1 == end { EOC } else { cluster + 1 };
            if layout.fat_entry(target, cluster)? != expected {
                return Err("grappes systeme exFAT non contigues ou invalides");
            }
        }
        Ok(self.first..end)
    }
}

fn checksum(bytes: &[u8]) -> u16 {
    bytes
        .iter()
        .enumerate()
        .filter(|(i, _)| !matches!(i, 2 | 3))
        .fold(0u16, |sum, (_, &byte)| {
            sum.rotate_right(1).wrapping_add(u16::from(byte))
        })
}

fn matches_name(set: &[u8], name: &Name) -> Result<bool, &'static str> {
    let stream = &set[32..64];
    let length = usize::from(stream[3]);
    let entries = length.div_ceil(15);
    if stream[0] != 0xc0 || stream[1] & 1 == 0 || length == 0 || set.len() != (2 + entries) * 32 {
        return Err(INVALID);
    }
    let mut same = length == name.length;
    let mut index = 0;
    for entry in set[64..].chunks_exact(32) {
        if entry[0] != 0xc1 || entry[1] != 0 {
            return Err(INVALID);
        }
        for word in entry[2..].chunks_exact(2) {
            let unit = u16_at(word, 0);
            if index >= length {
                if unit != 0 {
                    return Err(INVALID);
                }
                continue;
            }
            if unit == 0 {
                return Err(INVALID);
            }
            // Les correspondances hors ASCII sont traitées comme potentiellement équivalentes.
            same &= unit >= 128
                || name
                    .spelling()
                    .get(index)
                    .is_some_and(|&b| (unit as u8).eq_ignore_ascii_case(&b));
            index += 1;
        }
    }
    Ok(same)
}

struct Root {
    lba: u64,
    offset: usize,
    image: Sector,
    bitmap: SystemFile,
    upcase: SystemFile,
    upcase_hash: u32,
}

fn root_slot(layout: &Layout, target: &mut impl Target, name: &Name) -> Result<Root, &'static str> {
    if layout.fat_entry(target, layout.root)? != EOC {
        return Err("repertoire racine exFAT multigrappe non pris en charge");
    }
    let base = layout.sector(layout.root)?;
    let (mut bitmap, mut upcase) = (None, None);
    for lba in base..base + u64::from(layout.sectors) {
        let image = read(target, lba)?;
        let mut offset = 0;
        while offset < SECTOR {
            let entry = &image[offset..offset + 32];
            match entry[0] {
                0 => {
                    if offset + 128 > SECTOR {
                        return Err(DIR_FULL);
                    }
                    let (upcase, upcase_hash) = upcase.ok_or(INVALID)?;
                    return Ok(Root {
                        lba,
                        offset,
                        image,
                        bitmap: bitmap.ok_or(INVALID)?,
                        upcase,
                        upcase_hash,
                    });
                }
                0x81 if bitmap.is_none() && entry[1] == 0 => {
                    bitmap = Some(SystemFile::entry(entry))
                }
                0x82 if upcase.is_none() => {
                    upcase = Some((SystemFile::entry(entry), u32_at(entry, 4)))
                }
                0x83 => {} // Étiquette du volume
                0x85 => {
                    let count = usize::from(entry[1]);
                    if count < 2 {
                        return Err(INVALID);
                    }
                    let bytes = (count + 1) * 32;
                    let set = image
                        .get(offset..offset + bytes)
                        .ok_or("ensemble exFAT intersectoriel non pris en charge")?;
                    if checksum(set) != u16_at(set, 2) {
                        return Err(INVALID);
                    }
                    if matches_name(set, name)? {
                        return Err(NAME_EXISTS);
                    }
                    offset += bytes;
                    continue;
                }
                deleted if deleted & 0x80 == 0 => {}
                _ => return Err(INVALID),
            }
            offset += 32;
        }
    }
    Err(DIR_FULL)
}

fn verify_upcase(
    layout: &Layout,
    target: &mut impl Target,
    file: SystemFile,
    expected: u32,
) -> Result<(), &'static str> {
    if file.bytes % 2 != 0 || file.bytes > 128 * 1024 {
        return Err(INVALID);
    }
    let start = layout.sector(file.first)?;
    let mut hash = 0u32;
    let mut position = 0u32;
    let mut skip = false;
    for i in 0..file.bytes.div_ceil(SECTOR as u64) {
        let sector = read(target, start + i)?;
        let length = (file.bytes - i * SECTOR as u64).min(SECTOR as u64) as usize;
        for word in sector[..length].chunks_exact(2) {
            for &byte in word {
                hash = hash.rotate_right(1).wrapping_add(u32::from(byte));
            }
            let value = u16_at(word, 0);
            if skip {
                let end = position + u32::from(value);
                if value == 0 || end > 65536 || (position < 123 && end > 97) {
                    return Err(INVALID);
                }
                position = end;
                skip = false;
            } else if position >= 65536 {
                return Err(INVALID);
            } else if value == u16::MAX && position != 65535 {
                skip = true;
            } else {
                if position < 128 && value != u16::from((position as u8).to_ascii_uppercase()) {
                    return Err(INVALID);
                }
                position += 1;
            }
        }
    }
    if skip || position != 65536 || hash != expected {
        return Err(INVALID);
    }
    Ok(())
}

fn check_allocated(
    target: &mut impl Target,
    bitmap: u64,
    cluster: u32,
) -> Result<(), &'static str> {
    let bit = (cluster - 2) as usize;
    let sector = read(target, bitmap + (bit / (SECTOR * 8)) as u64)?;
    if sector[(bit / 8) % SECTOR] & (1 << (bit % 8)) == 0 {
        return Err(INVALID);
    }
    Ok(())
}

fn free_run(
    layout: &Layout,
    target: &mut impl Target,
    bitmap: u64,
    size: u64,
    needed: u32,
) -> Result<core::ops::Range<u32>, &'static str> {
    let mut run = 0;
    let mut fat_sector = [0; SECTOR];
    let mut cached_fat_lba = u64::MAX;
    for i in 0..size.div_ceil(SECTOR as u64).min(256) {
        let sector = read(target, bitmap + i)?;
        for (offset, &byte) in sector.iter().enumerate() {
            if byte == 0xff {
                run = 0;
                continue;
            }
            for bit in 0..8 {
                let cluster = i as u32 * BITS_PER_SECTOR + offset as u32 * 8 + bit + 2;
                if cluster > layout.clusters + 1 {
                    return Err(NO_CLUSTER);
                }
                if byte & (1 << bit) != 0 {
                    run = 0;
                    continue;
                }
                let lba = layout.fat + u64::from(cluster / 128);
                if lba != cached_fat_lba {
                    fat_sector = read(target, lba)?;
                    cached_fat_lba = lba;
                }
                if u32_at(&fat_sector, (cluster % 128) as usize * 4) != 0 {
                    run = 0;
                    continue;
                }
                run += 1;
                if run == needed {
                    return Ok(cluster + 1 - needed..cluster + 1);
                }
            }
        }
    }
    Err(NO_CLUSTER)
}

fn write_bitmap(
    target: &mut impl Target,
    bitmap: u64,
    clusters: core::ops::Range<u32>,
) -> Result<(), &'static str> {
    let mut first = clusters.start - 2;
    while first < clusters.end - 2 {
        let group = first / BITS_PER_SECTOR;
        let end = (clusters.end - 2).min((group + 1) * BITS_PER_SECTOR);
        let lba = bitmap + u64::from(group);
        let mut sector = read(target, lba)?;
        for bit in first..end {
            sector[(bit / 8) as usize % SECTOR] |= 1 << (bit % 8);
        }
        write(target, lba, &sector)?;
        first = end;
    }
    Ok(())
}

fn new_entry(name: &Name, cluster: u32, data: &[u8]) -> [u8; 96] {
    let mut entry = [0; 96];
    entry[0] = 0x85;
    entry[1] = 2;
    put16(&mut entry, 4, 0x20);
    for at in [8, 12, 16] {
        put32(&mut entry, at, 0x0021_0000); // 1er janvier 1980
    }
    entry[32] = 0xc0;
    entry[33] = 3; // AllocationPossible, NoFatChain
    entry[35] = name.length as u8;
    let mut hash = 0u16;
    for &byte in name.spelling() {
        hash = hash
            .rotate_right(1)
            .wrapping_add(u16::from(byte))
            .rotate_right(1);
    }
    put16(&mut entry, 36, hash);
    put64(&mut entry, 40, data.len() as u64);
    put32(&mut entry, 52, cluster);
    put64(&mut entry, 56, data.len() as u64);
    entry[64] = 0xc1;
    for (i, &byte) in name.spelling().iter().enumerate() {
        entry[66 + i * 2] = byte;
    }
    let hash = checksum(&entry);
    put16(&mut entry, 2, hash);
    entry
}

pub(super) fn export(
    target: &mut impl Target,
    boot: &Sector,
    name: &Name,
    data: &[u8],
) -> Result<(), &'static str> {
    let layout = Layout::parse(boot, target.size())?;
    let count = data.len().div_ceil(layout.sectors as usize * SECTOR) as u32;
    let mut main = boot_region(target, 0)?;
    let mut backup = boot_region(target, BOOT_BACKUP)?;
    if main[..112] != backup[..112] || main[113..] != backup[113..] {
        return Err(INVALID);
    }
    let mut root = root_slot(&layout, target, name)?;
    if root.bitmap.bytes != u64::from(layout.clusters).div_ceil(8) {
        return Err(INVALID);
    }
    let bitmap_extent = root.bitmap.extent(&layout, target)?;
    let upcase_extent = root.upcase.extent(&layout, target)?;
    if bitmap_extent.contains(&layout.root)
        || upcase_extent.contains(&layout.root)
        || (bitmap_extent.start < upcase_extent.end && upcase_extent.start < bitmap_extent.end)
    {
        return Err(INVALID);
    }
    verify_upcase(&layout, target, root.upcase, root.upcase_hash)?;
    let bitmap = layout.sector(root.bitmap.first)?;
    for cluster in bitmap_extent
        .chain(upcase_extent)
        .chain(core::iter::once(layout.root))
    {
        check_allocated(target, bitmap, cluster)?;
    }
    let clusters = free_run(&layout, target, bitmap, root.bitmap.bytes, count)?;
    let cluster = clusters.start;
    root.image[root.offset..root.offset + 96].copy_from_slice(&new_entry(name, cluster, data));
    root.image[root.offset + 96..root.offset + 128].fill(0);

    data_to_clusters(
        target,
        layout.sector(cluster)?,
        layout.sectors * count,
        data,
    )?;
    put16(&mut main, 106, DIRTY_FLAG);
    put16(&mut backup, 106, DIRTY_FLAG);
    main[112] = 0xff;
    backup[112] = 0xff;
    write(target, 0, &main)?;
    write(target, BOOT_BACKUP, &backup)?;
    target.flush()?;
    // NoFatChain : le bitmap est l'unique table d'allocation qui change.
    write_bitmap(target, bitmap, clusters)?;
    target.flush()?;
    publish_directory(target, root.lba, root.image, root.offset)?;
    put16(&mut main, 106, 0);
    put16(&mut backup, 106, 0);
    write(target, BOOT_BACKUP, &backup)?;
    write(target, 0, &main)?;
    target.flush()
}

#[cfg(test)]
mod tests {
    use super::super::tests::Overlay;
    use super::*;

    #[test]
    fn contiguous_run_can_cross_a_bitmap_sector() {
        let layout = Layout {
            fat: 2,
            heap: 50,
            clusters: 4128,
            sectors: 1,
            root: 2,
        };
        let bitmap = 40;
        let start = bitmap as usize * SECTOR;
        let mut disk = vec![0; 42 * SECTOR];
        disk[start..start + SECTOR].fill(0xff);
        disk[start + SECTOR - 1] = 0x3f;
        disk[start + SECTOR] = 0x80;
        let mut disk = Overlay::new(&disk);

        let needed = 4;
        let span = free_run(
            &layout,
            &mut disk,
            bitmap,
            u64::from(layout.clusters).div_ceil(8),
            needed,
        )
        .unwrap();
        assert_eq!(span, 4096..4100);
        write_bitmap(&mut disk, bitmap, span).unwrap();
        disk.flush().unwrap();
        assert_eq!(read(&mut disk, bitmap).unwrap(), [0xff; SECTOR]);
        let following = read(&mut disk, bitmap + 1).unwrap();
        assert_eq!(following[0], 0x83);
        assert!(following[1..].iter().all(|&byte| byte == 0));
    }
}
