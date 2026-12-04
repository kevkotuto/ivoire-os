//! Sous-ensemble FAT32 miroir, avec entrée courte à la racine.
use super::*;

const FAT_MASK: u32 = 0x0fff_ffff;
const EOC: u32 = 0x0fff_fff8;
const CLEAN: u32 = 1 << 27;
const NO_HARD_ERROR: u32 = 1 << 26;

struct Layout {
    reserved: u64,
    fats: u32,
    fat_sectors: u64,
    sectors: u32,
    data_start: u64,
    last: u32,
    root: u32,
    fsinfo: [u64; 2],
}

impl Layout {
    fn parse(boot: &Sector, size: u64) -> Result<Self, &'static str> {
        let reserved = u64::from(u16_at(boot, 14));
        let fats = u32::from(boot[16]);
        let fat_sectors = u64::from(u32_at(boot, 36));
        let sectors = u32::from(boot[13]);
        let total = u64::from(u32_at(boot, 32));
        let info = u64::from(u16_at(boot, 48));
        let backup = u64::from(u16_at(boot, 50));
        if !matches!(boot[..3], [0xe9, _, _] | [0xeb, _, 0x90])
            || u16_at(boot, 11) != SECTOR as u16
            || !sectors.is_power_of_two()
            || sectors > 128
            || !matches!(fats, 1 | 2)
            || fat_sectors == 0
            || total > size / SECTOR as u64
            || u16_at(boot, 17) != 0
            || u16_at(boot, 19) != 0
            || u16_at(boot, 22) != 0
            || u16_at(boot, 40) != 0
            || u16_at(boot, 42) != 0
            || info == 0
            || backup <= info
            || backup + info >= reserved
        {
            return Err(INVALID);
        }
        let data_start = reserved + u64::from(fats) * fat_sectors;
        let clusters = total.checked_sub(data_start).ok_or(INVALID)? / u64::from(sectors);
        let root = u32_at(boot, 44);
        if !(65_525..=0x0fff_ffee).contains(&clusters)
            || fat_sectors * (SECTOR as u64 / 4) < clusters + 2
            || !(2..=clusters as u32 + 1).contains(&root)
        {
            return Err(INVALID);
        }
        Ok(Self {
            reserved,
            fats,
            fat_sectors,
            sectors,
            data_start,
            last: clusters as u32 + 1,
            root,
            fsinfo: [info, backup + info],
        })
    }

    fn sector(&self, cluster: u32) -> Result<u64, &'static str> {
        if !(2..=self.last).contains(&cluster) {
            return Err(INVALID);
        }
        Ok(self.data_start + u64::from(cluster - 2) * u64::from(self.sectors))
    }

    fn fat_lba(&self, copy: u32, cluster: u32) -> u64 {
        self.reserved + u64::from(copy) * self.fat_sectors + u64::from(cluster / 128)
    }

    fn fat_entry(&self, target: &mut impl Target, cluster: u32) -> Result<u32, &'static str> {
        let offset = (cluster % 128) as usize * 4;
        let first = u32_at(&read(target, self.fat_lba(0, cluster))?, offset) & FAT_MASK;
        if self.fats == 2
            && u32_at(&read(target, self.fat_lba(1, cluster))?, offset) & FAT_MASK != first
        {
            return Err(INVALID);
        }
        Ok(first)
    }

    fn write_entry(
        &self,
        target: &mut impl Target,
        cluster: u32,
        value: u32,
    ) -> Result<(), &'static str> {
        let offset = (cluster % 128) as usize * 4;
        for copy in 0..self.fats {
            let at = self.fat_lba(copy, cluster);
            let mut sector = read(target, at)?;
            let entry = (u32_at(&sector, offset) & !FAT_MASK) | value;
            put32(&mut sector, offset, entry);
            write(target, at, &sector)?;
        }
        Ok(())
    }

    fn write_chain(
        &self,
        target: &mut impl Target,
        clusters: core::ops::Range<u32>,
    ) -> Result<(), &'static str> {
        let mut first = clusters.start;
        while first < clusters.end {
            let end = clusters.end.min((first / 128 + 1) * 128);
            for copy in 0..self.fats {
                let lba = self.fat_lba(copy, first);
                let mut sector = read(target, lba)?;
                for cluster in first..end {
                    let offset = (cluster % 128) as usize * 4;
                    let reserved = u32_at(&sector, offset) & !FAT_MASK;
                    let next = if cluster + 1 == clusters.end {
                        FAT_MASK
                    } else {
                        cluster + 1
                    };
                    put32(&mut sector, offset, reserved | next);
                }
                write(target, lba, &sector)?;
            }
            first = end;
        }
        Ok(())
    }
}

fn short_lfn(entry: &[u8], name: &Name) -> bool {
    // Un nom 8.3 tient dans une seule entrée LFN de treize unités UTF-16.
    if entry[0] != 0x41 {
        return false;
    }
    let slots = [1usize, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
    let prefix = slots.iter().zip(name.spelling()).all(|(&at, &b)| {
        let unit = u16_at(entry, at);
        unit != 0 && (unit >= 128 || (unit as u8).eq_ignore_ascii_case(&b))
    });
    prefix && u16_at(entry, slots[name.length]) == 0
}

fn root_slot(
    layout: &Layout,
    target: &mut impl Target,
    name: &Name,
) -> Result<(u64, usize), &'static str> {
    let mut cluster = layout.root;
    let mut waiting_for_short = false;
    for _ in 0..MAX_DIRECTORY_SECTORS / layout.sectors {
        let base = layout.sector(cluster)?;
        let next = layout.fat_entry(target, cluster)?;
        if next < EOC {
            layout.sector(next)?;
        }
        for sector in base..base + u64::from(layout.sectors) {
            let image = read(target, sector)?;
            for (i, entry) in image.chunks_exact(32).enumerate() {
                match entry[0] {
                    0 => {
                        if waiting_for_short {
                            return Err(INVALID);
                        }
                        return (i < 15).then_some((sector, i)).ok_or(DIR_FULL);
                    }
                    0xe5 if waiting_for_short => return Err(INVALID),
                    0xe5 => {}
                    _ if entry[11] == 0x0f => {
                        if short_lfn(entry, name) {
                            return Err(NAME_EXISTS);
                        }
                        waiting_for_short = true;
                    }
                    _ => {
                        if entry[..11].eq_ignore_ascii_case(&name.short) {
                            return Err(NAME_EXISTS);
                        }
                        waiting_for_short = false;
                    }
                }
            }
        }
        if next >= EOC {
            return Err(DIR_FULL);
        }
        cluster = next;
    }
    Err("repertoire racine FAT32 trop grand")
}

fn free_run(
    layout: &Layout,
    target: &mut impl Target,
    needed: u32,
) -> Result<core::ops::Range<u32>, &'static str> {
    // La recherche est bornée à 8192 secteurs de FAT. Comparer les copies lues.
    let end = (layout.last / 128).min(8191);
    let mut run = 0;
    for group in 0..=end {
        let first = read(target, layout.fat_lba(0, group * 128))?;
        if layout.fats == 2 {
            let second = read(target, layout.fat_lba(1, group * 128))?;
            for (a, b) in first.chunks_exact(4).zip(second.chunks_exact(4)) {
                if u32_at(a, 0) & FAT_MASK != u32_at(b, 0) & FAT_MASK {
                    return Err(INVALID);
                }
            }
        }
        for (i, entry) in first.chunks_exact(4).enumerate() {
            let cluster = group * 128 + i as u32;
            if (2..=layout.last).contains(&cluster) && u32_at(entry, 0) & FAT_MASK == 0 {
                run += 1;
                if run == needed {
                    return Ok(cluster + 1 - needed..cluster + 1);
                }
            } else {
                run = 0;
            }
        }
    }
    Err(NO_CLUSTER)
}

fn prepare_info(
    target: &mut impl Target,
    layout: &Layout,
    count: u32,
) -> Result<[Sector; 2], &'static str> {
    let mut result = [[0; SECTOR]; 2];
    for (info, at) in result.iter_mut().zip(layout.fsinfo) {
        *info = read(target, at)?;
        if u32_at(info, 0) != 0x4161_5252
            || u32_at(info, 484) != 0x6141_7272
            || u32_at(info, 508) != 0xaa55_0000
        {
            return Err(INVALID);
        }
    }
    let previous = u32_at(&result[0], 488);
    let free = if (count..layout.last).contains(&previous) {
        previous - count
    } else {
        u32::MAX // Nombre inconnu : calculé à nouveau par le prochain lecteur.
    };
    for info in &mut result {
        put32(info, 488, free);
        put32(info, 492, u32::MAX);
    }
    Ok(result)
}

pub(super) fn export(
    target: &mut impl Target,
    boot: &Sector,
    name: &Name,
    data: &[u8],
) -> Result<(), &'static str> {
    let layout = Layout::parse(boot, target.size())?;
    let count = data.len().div_ceil(layout.sectors as usize * SECTOR) as u32;
    let backup = read(target, u64::from(u16_at(boot, 50)))?;
    if backup[..90] != boot[..90] || backup[510..] != boot[510..] {
        return Err(INVALID);
    }
    let state = layout.fat_entry(target, 1)?;
    if state & (CLEAN | NO_HARD_ERROR) != (CLEAN | NO_HARD_ERROR) {
        return Err(DIRTY);
    }
    let (directory, index) = root_slot(&layout, target, name)?;
    let clusters = free_run(&layout, target, count)?;
    let cluster = clusters.start;
    let info = prepare_info(target, &layout, count)?;
    let mut image = read(target, directory)?;
    let offset = index * 32;
    image[offset + 32..offset + 64].fill(0);
    let entry = &mut image[offset..offset + 32];
    entry.fill(0);
    entry[..11].copy_from_slice(&name.short);
    entry[11] = 0x20;
    for timestamp in [16, 18, 24] {
        put16(entry, timestamp, 0x21);
    }
    put16(entry, 20, (cluster >> 16) as u16);
    put16(entry, 26, cluster as u16);
    put32(entry, 28, data.len() as u32);

    data_to_clusters(
        target,
        layout.sector(cluster)?,
        layout.sectors * count,
        data,
    )?;
    layout.write_entry(target, 1, state & !CLEAN)?;
    target.flush()?;
    layout.write_chain(target, clusters)?;
    for (at, image) in layout.fsinfo.into_iter().zip(info) {
        write(target, at, &image)?;
    }
    target.flush()?;
    publish_directory(target, directory, image, offset)?;
    layout.write_entry(target, 1, state)?;
    target.flush()
}
