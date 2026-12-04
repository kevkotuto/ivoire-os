//! Inspection et lecture de volumes bruts en espace utilisateur.

#[path = "volume_ntfs.rs"]
mod ntfs_reader;

const FAT_ERROR: &str = "volume FAT32 invalide";
const EXFAT_ERROR: &str = "volume exFAT invalide";
const NTFS_ERROR: &str = "volume NTFS invalide";
const CHAIN_ERROR: &str = "chaine de clusters FAT32 invalide";
const EXFAT_CHAIN_ERROR: &str = "chaine de clusters exFAT invalide";
const EXFAT_ENTRY_ERROR: &str = "entrees de repertoire exFAT invalides";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Fat32,
    Ntfs,
    ExFat,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fat32 => "FAT32",
            Self::Ntfs => "NTFS",
            Self::ExFat => "exFAT",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClusterLayout {
    kind: Kind,
    fat_offset: u64,
    data_offset: u64,
    sector_bytes: u32,
    cluster_bytes: u32,
    last_cluster: u32,
    root_cluster: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Volume {
    pub kind: Kind,
    pub bytes_per_sector: u32,
    pub sectors_per_cluster: u32,
    pub total_sectors: u64,
    pub cluster_count: u64,
    pub serial: u64,
    pub root_cluster: Option<u32>,
    pub mft_cluster: Option<u64>,
    layout: Option<ClusterLayout>,
    ntfs: Option<ntfs_reader::Layout>,
}

fn field<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(field(data, at)?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(field(data, at)?))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(field(data, at)?))
}

fn boot_signature(boot: &[u8]) -> bool {
    boot.get(510..512) == Some(b"\x55\xaa")
}

fn boot_jump(boot: &[u8]) -> bool {
    matches!(boot.get(..3), Some([0xe9, _, _] | [0xeb, _, 0x90]))
}

fn volume_bytes(bytes_per_sector: u32, total_sectors: u64, size: u64) -> Option<u64> {
    if !matches!(bytes_per_sector, 512 | 1024 | 2048 | 4096) || total_sectors == 0 {
        return None;
    }
    let bytes = u64::from(bytes_per_sector).checked_mul(total_sectors)?;
    (bytes <= size).then_some(bytes)
}

/// `boot` commence à l'octet zéro du volume brut et `size` est la taille
/// intégrale du fichier image. Les 512 premiers octets suffisent à l'inspection.
pub fn inspect(boot: &[u8], size: u64) -> Result<Volume, &'static str> {
    match boot.get(3..11) {
        Some(b"EXFAT   ") => return exfat(boot, size).ok_or(EXFAT_ERROR),
        Some(b"NTFS    ") => return ntfs(boot, size).ok_or(NTFS_ERROR),
        _ => {}
    }
    let fat32_bpb = boot_jump(boot)
        && boot_signature(boot)
        && u16_at(boot, 17) == Some(0)
        && u16_at(boot, 22) == Some(0)
        && u32_at(boot, 36).is_some_and(|value| value != 0);
    if fat32_bpb || boot.get(82..90) == Some(b"FAT32   ") {
        return fat32(boot, size).ok_or(FAT_ERROR);
    }
    Err("format de volume inconnu")
}

fn fat32(boot: &[u8], size: u64) -> Option<Volume> {
    if !boot_jump(boot)
        || !boot_signature(boot)
        || u16_at(boot, 17)? != 0
        || u16_at(boot, 19)? != 0
        || u16_at(boot, 22)? != 0
        || u16_at(boot, 42)? != 0
    {
        return None;
    }
    let bytes_per_sector = u32::from(u16_at(boot, 11)?);
    let sectors_per_cluster = u32::from(boot[13]);
    let cluster_bytes = bytes_per_sector.checked_mul(sectors_per_cluster)?;
    let reserved = u64::from(u16_at(boot, 14)?);
    let fat_count = u64::from(boot[16]);
    let total_sectors = u64::from(u32_at(boot, 32)?);
    let fat_length = u64::from(u32_at(boot, 36)?);
    volume_bytes(bytes_per_sector, total_sectors, size)?;
    if !sectors_per_cluster.is_power_of_two()
        || cluster_bytes > 64 * 1024
        || reserved == 0
        || fat_count == 0
        || fat_length == 0
    {
        return None;
    }
    let first_data = reserved + fat_count * fat_length;
    let cluster_count = total_sectors.checked_sub(first_data)? / u64::from(sectors_per_cluster);
    if !(65_525..=0x0fff_ffee).contains(&cluster_count)
        || fat_length * u64::from(bytes_per_sector) / 4 < cluster_count + 2
    {
        return None;
    }
    let last_cluster = cluster_count as u32 + 1;
    let root_cluster = u32_at(boot, 44)?;
    let flags = u16_at(boot, 40)?;
    let active = if flags & 0x80 == 0 {
        0
    } else {
        u64::from(flags & 0x0f)
    };
    if !(2..=last_cluster).contains(&root_cluster) || active >= fat_count {
        return None;
    }
    let serial = if matches!(boot[66], 0x28 | 0x29) {
        u64::from(u32_at(boot, 67)?)
    } else {
        0
    };
    Some(Volume {
        kind: Kind::Fat32,
        bytes_per_sector,
        sectors_per_cluster,
        total_sectors,
        cluster_count,
        serial,
        root_cluster: Some(root_cluster),
        mft_cluster: None,
        ntfs: None,
        layout: Some(ClusterLayout {
            kind: Kind::Fat32,
            fat_offset: (reserved + active * fat_length) * u64::from(bytes_per_sector),
            data_offset: first_data * u64::from(bytes_per_sector),
            sector_bytes: bytes_per_sector,
            cluster_bytes,
            last_cluster,
            root_cluster,
        }),
    })
}

fn exfat(boot: &[u8], size: u64) -> Option<Volume> {
    if !boot_signature(boot)
        || !boot.starts_with(b"\xeb\x76\x90")
        || boot[11..64].iter().any(|&byte| byte != 0)
        || boot[105] != 1
    {
        return None;
    }
    let sector_shift = u32::from(boot[108]);
    let cluster_shift = u32::from(boot[109]);
    if !(9..=12).contains(&sector_shift) || sector_shift + cluster_shift > 25 {
        return None;
    }
    let bytes_per_sector = 1u32 << sector_shift;
    let sectors_per_cluster = 1u32 << cluster_shift;
    let total_sectors = u64_at(boot, 72)?;
    let bytes = volume_bytes(bytes_per_sector, total_sectors, size)?;
    let fat_offset = u64::from(u32_at(boot, 80)?);
    let fat_length = u64::from(u32_at(boot, 84)?);
    let heap = u64::from(u32_at(boot, 88)?);
    let cluster_count = u64::from(u32_at(boot, 92)?);
    let root_cluster = u32_at(boot, 96)?;
    let fat_count = u64::from(boot[110]);
    let active = u64::from(u16_at(boot, 106)? & 1);
    let heap_capacity = total_sectors.checked_sub(heap)? / u64::from(sectors_per_cluster);
    if bytes < 1024 * 1024
        || fat_offset < 24
        || !matches!(fat_count, 1 | 2)
        || active >= fat_count
        || fat_offset + fat_length * fat_count > heap
        || cluster_count == 0
        || cluster_count != heap_capacity.min(0xffff_fff5)
        || fat_length * u64::from(bytes_per_sector) / 4 < cluster_count + 2
        || !(2..=cluster_count + 1).contains(&u64::from(root_cluster))
    {
        return None;
    }
    Some(Volume {
        kind: Kind::ExFat,
        bytes_per_sector,
        sectors_per_cluster,
        total_sectors,
        cluster_count,
        serial: u64::from(u32_at(boot, 100)?),
        root_cluster: Some(root_cluster),
        mft_cluster: None,
        ntfs: None,
        layout: Some(ClusterLayout {
            kind: Kind::ExFat,
            fat_offset: (fat_offset + active * fat_length) * u64::from(bytes_per_sector),
            data_offset: heap * u64::from(bytes_per_sector),
            sector_bytes: bytes_per_sector,
            cluster_bytes: bytes_per_sector * sectors_per_cluster,
            last_cluster: cluster_count as u32 + 1,
            root_cluster,
        }),
    })
}

fn ntfs(boot: &[u8], size: u64) -> Option<Volume> {
    if !boot_signature(boot) || !boot_jump(boot) {
        return None;
    }
    let bytes_per_sector = u32::from(u16_at(boot, 11)?);
    let sectors_per_cluster = match boot[13] {
        n @ 1..=128 if n.is_power_of_two() => u32::from(n),
        n @ 244..=255 => 1u32 << (n as i8).unsigned_abs(),
        _ => return None,
    };
    let total_sectors = u64_at(boot, 40)?;
    let bytes = volume_bytes(bytes_per_sector, total_sectors, size)?;
    let cluster_count = total_sectors / u64::from(sectors_per_cluster);
    let cluster_bytes = u64::from(bytes_per_sector) * u64::from(sectors_per_cluster);
    let mft_cluster = u64_at(boot, 48)?;
    let mft_mirror = u64_at(boot, 56)?;
    let record_size = match boot[64] as i8 {
        n @ 1..=127 => cluster_bytes * n as u64,
        n @ -31..=-1 => 1u64 << n.unsigned_abs(),
        _ => return None,
    };
    if cluster_bytes > 2 * 1024 * 1024
        || record_size < 512
        || !record_size.is_power_of_two()
        || mft_cluster == 0
        || mft_mirror == 0
        || mft_cluster >= cluster_count
        || mft_mirror >= cluster_count
    {
        return None;
    }
    for cluster in [mft_cluster, mft_mirror] {
        if (cluster * cluster_bytes).checked_add(record_size)? > bytes {
            return None;
        }
    }
    Some(Volume {
        kind: Kind::Ntfs,
        bytes_per_sector,
        sectors_per_cluster,
        total_sectors,
        cluster_count,
        serial: u64_at(boot, 72)?,
        root_cluster: None,
        mft_cluster: Some(mft_cluster),
        layout: None,
        ntfs: Some(ntfs_reader::Layout {
            mft_cluster,
            cluster_bytes,
            record_size,
            cluster_count,
        }),
    })
}

fn short_name(name: &[u8]) -> Option<[u8; 11]> {
    let mut parts = name.split(|&byte| byte == b'.');
    let stem = parts.next()?;
    let extension = parts.next().unwrap_or(b"");
    if stem.is_empty()
        || stem.len() > 8
        || extension.len() > 3
        || parts.next().is_some()
        || name.last() == Some(&b'.')
    {
        return None;
    }
    if stem
        .iter()
        .chain(extension)
        .any(|byte| !byte.is_ascii_alphanumeric() && !b"!#$%&'()-@^_`{}~".contains(byte))
    {
        return None;
    }
    let mut result = [b' '; 11];
    result[..stem.len()].copy_from_slice(stem);
    result[8..8 + extension.len()].copy_from_slice(extension);
    result.make_ascii_uppercase();
    Some(result)
}

impl ClusterLayout {
    fn chain_error(self) -> &'static str {
        if self.kind == Kind::ExFat {
            EXFAT_CHAIN_ERROR
        } else {
            CHAIN_ERROR
        }
    }

    fn cluster_offset(self, cluster: u32) -> Result<u64, &'static str> {
        if !(2..=self.last_cluster).contains(&cluster) {
            return Err(self.chain_error());
        }
        Ok(self.data_offset + u64::from(cluster - 2) * u64::from(self.cluster_bytes))
    }

    fn next_cluster(
        self,
        cluster: u32,
        read: &mut impl FnMut(u64, &mut [u8]) -> Result<(), &'static str>,
    ) -> Result<Option<u32>, &'static str> {
        let mut entry = [0; 4];
        read(self.fat_offset + u64::from(cluster) * 4, &mut entry)?;
        let value = u32::from_le_bytes(entry);
        let (next, end) = if self.kind == Kind::ExFat {
            (value, u32::MAX)
        } else {
            (value & 0x0fff_ffff, 0x0fff_fff8)
        };
        if next >= end {
            Ok(None)
        } else if next != cluster && (2..=self.last_cluster).contains(&next) {
            Ok(Some(next))
        } else {
            Err(self.chain_error())
        }
    }
}

/// Lit un fichier régulier à la racine. Les noms ASCII sont comparés sans tenir
/// compte de la casse. FAT32 utilise les noms 8.3 et NTFS les données résidentes
/// des enregistrements dans le premier segment de la MFT.
/// `read_at` remplit exactement la plage demandée ou renvoie son erreur d'E/S.
/// Après une erreur, `out` peut contenir un préfixe et doit rester un tampon de travail.
pub fn read_root_file(
    volume: &Volume,
    name: &[u8],
    out: &mut [u8],
    mut read_at: impl FnMut(u64, &mut [u8]) -> Result<(), &'static str>,
) -> Result<usize, &'static str> {
    if let Some(ntfs) = volume.ntfs {
        return ntfs_reader::read_root_file(ntfs, name, out, &mut read_at);
    }
    let layout = volume.layout.ok_or("geometrie de volume invalide")?;
    match layout.kind {
        Kind::Fat32 => read_fat32_root_file(layout, name, out, &mut read_at),
        Kind::ExFat => read_exfat_root_file(layout, name, out, &mut read_at),
        Kind::Ntfs => Err("geometrie de volume invalide"),
    }
}

fn read_fat32_root_file(
    fat: ClusterLayout,
    name: &[u8],
    out: &mut [u8],
    read_at: &mut impl FnMut(u64, &mut [u8]) -> Result<(), &'static str>,
) -> Result<usize, &'static str> {
    let name = short_name(name).ok_or("nom court FAT32 invalide")?;
    let sectors_per_cluster = fat.cluster_bytes / fat.sector_bytes;
    let sector_bytes = fat.sector_bytes as usize;
    let mut sector_buffer = [0; 4096];
    let buffer = sector_buffer.get_mut(..sector_bytes).ok_or(FAT_ERROR)?;
    let mut directory_cluster = fat.root_cluster;
    let max_directory_clusters = (2 * 1024 * 1024 / fat.cluster_bytes).min(fat.last_cluster - 1);
    for _ in 0..max_directory_clusters {
        let directory = fat.cluster_offset(directory_cluster)?;
        for sector in 0..sectors_per_cluster {
            let offset = directory + u64::from(sector) * sector_bytes as u64;
            read_at(offset, buffer)?;
            for entry in buffer.chunks_exact(32) {
                if entry[0] == 0 {
                    return Err("fichier absent a la racine FAT32");
                }
                if entry[0] != 0xe5 && entry[11] & 0xd8 == 0 && entry[..11] == name {
                    let high = u32::from(u16_at(entry, 20).ok_or(FAT_ERROR)?);
                    let low = u32::from(u16_at(entry, 26).ok_or(FAT_ERROR)?);
                    let first = ((high << 16) | low) & 0x0fff_ffff;
                    let size = u32_at(entry, 28).ok_or(FAT_ERROR)? as usize;
                    let output = out.get_mut(..size).ok_or("fichier FAT32 trop grand")?;
                    return read_file(fat, first, size, false, output, read_at);
                }
            }
        }
        directory_cluster = fat
            .next_cluster(directory_cluster, read_at)?
            .ok_or("fichier absent a la racine FAT32")?;
    }
    Err(CHAIN_ERROR)
}

struct ExFatDirectory<'a, F> {
    layout: ClusterLayout,
    read_at: &'a mut F,
    cluster: u32,
    cluster_offset: u32,
    sector: [u8; 4096],
    cursor: usize,
    budget: u32,
}

impl<F: FnMut(u64, &mut [u8]) -> Result<(), &'static str>> ExFatDirectory<'_, F> {
    fn validate_boot_region(&mut self) -> Result<(), &'static str> {
        let sector_bytes = self.layout.sector_bytes as usize;
        let sector = &mut self.sector[..sector_bytes];
        let mut sum = 0u32;
        for index in 0..12 {
            (self.read_at)((index * sector_bytes) as u64, sector)?;
            if index == 11 {
                if sector.chunks_exact(4).any(|word| word != sum.to_le_bytes()) {
                    return Err("somme de controle du volume exFAT invalide");
                }
                break;
            }
            for (at, &byte) in sector.iter().enumerate() {
                if index != 0 || !matches!(at, 106 | 107 | 112) {
                    sum = sum.rotate_right(1).wrapping_add(u32::from(byte));
                }
            }
        }
        Ok(())
    }

    fn next_entry(&mut self) -> Result<Option<[u8; 32]>, &'static str> {
        let sector_bytes = self.layout.sector_bytes as usize;
        if self.cursor == sector_bytes {
            if self.cluster_offset == self.layout.cluster_bytes {
                let Some(next) = self.layout.next_cluster(self.cluster, self.read_at)? else {
                    return Ok(None);
                };
                self.cluster = next;
                self.cluster_offset = 0;
            }
            self.budget = self
                .budget
                .checked_sub(self.layout.sector_bytes)
                .ok_or("repertoire racine exFAT trop grand")?;
            let at = self.layout.cluster_offset(self.cluster)? + u64::from(self.cluster_offset);
            (self.read_at)(at, &mut self.sector[..sector_bytes])?;
            self.cluster_offset += self.layout.sector_bytes;
            self.cursor = 0;
        }
        let entry: [u8; 32] = field(&self.sector, self.cursor).ok_or(EXFAT_ENTRY_ERROR)?;
        self.cursor += 32;
        Ok((entry[0] != 0).then_some(entry))
    }
}

fn exfat_checksum(sum: u16, entry: &[u8; 32], primary: bool) -> u16 {
    entry.iter().enumerate().fold(sum, |sum, (at, &byte)| {
        if primary && (at == 2 || at == 3) {
            return sum;
        }
        sum.rotate_right(1).wrapping_add(u16::from(byte))
    })
}

fn read_exfat_root_file(
    layout: ClusterLayout,
    name: &[u8],
    out: &mut [u8],
    read_at: &mut impl FnMut(u64, &mut [u8]) -> Result<(), &'static str>,
) -> Result<usize, &'static str> {
    if name.is_empty()
        || name.len() > 255
        || matches!(name, b"." | b"..")
        || name
            .iter()
            .any(|byte| !(0x20..=0x7e).contains(byte) || b"\"*/:<>?\\|".contains(byte))
    {
        return Err("nom ASCII exFAT invalide");
    }
    let mut directory = ExFatDirectory {
        layout,
        read_at,
        cluster: layout.root_cluster,
        cluster_offset: 0,
        sector: [0; 4096],
        cursor: layout.sector_bytes as usize,
        budget: 2 * 1024 * 1024,
    };
    directory.validate_boot_region()?;
    while let Some(primary) = directory.next_entry()? {
        if primary[0] != 0x85 {
            continue;
        }
        let count = usize::from(primary[1]);
        let stream = directory.next_entry()?.ok_or(EXFAT_ENTRY_ERROR)?;
        let name_length = usize::from(stream[3]);
        let name_entries = name_length.div_ceil(15);
        if stream[0] != 0xc0 || stream[1] & 1 == 0 || name_length == 0 || count <= name_entries {
            return Err(EXFAT_ENTRY_ERROR);
        }
        let mut checksum = exfat_checksum(exfat_checksum(0, &primary, true), &stream, false);
        let mut matching = name.len() == name_length;
        for index in 0..count - 1 {
            let entry = directory.next_entry()?.ok_or(EXFAT_ENTRY_ERROR)?;
            checksum = exfat_checksum(checksum, &entry, false);
            if index < name_entries {
                if entry[0] != 0xc1 {
                    return Err(EXFAT_ENTRY_ERROR);
                }
                if matching {
                    let start = index * 15;
                    let expected = &name[start..(start + 15).min(name_length)];
                    matching =
                        expected
                            .iter()
                            .zip(entry[2..].chunks_exact(2))
                            .all(|(ascii, utf16)| {
                                utf16[1] == 0 && ascii.eq_ignore_ascii_case(&utf16[0])
                            });
                }
            } else if entry[0] & 0xe0 != 0xe0 {
                return Err(EXFAT_ENTRY_ERROR);
            }
        }
        if u16_at(&primary, 2) != Some(checksum) {
            return Err(EXFAT_ENTRY_ERROR);
        }
        if !matching || u16_at(&primary, 4).ok_or(EXFAT_ENTRY_ERROR)? & 0x10 != 0 {
            continue;
        }
        let first = u32_at(&stream, 20).ok_or(EXFAT_ENTRY_ERROR)?;
        let size = u64_at(&stream, 24).ok_or(EXFAT_ENTRY_ERROR)?;
        let initialized = u64_at(&stream, 8).ok_or(EXFAT_ENTRY_ERROR)?;
        let contiguous = stream[1] & 2 != 0;
        if initialized > size || (size == 0) != (first == 0) || size == 0 && contiguous {
            return Err(EXFAT_ENTRY_ERROR);
        }
        let size = usize::try_from(size).map_err(|_| "fichier exFAT trop grand")?;
        let output = out.get_mut(..size).ok_or("fichier exFAT trop grand")?;
        return read_file(
            layout,
            first,
            initialized as usize,
            contiguous,
            output,
            directory.read_at,
        );
    }
    Err("fichier absent a la racine exFAT")
}

fn read_file(
    fat: ClusterLayout,
    mut cluster: u32,
    mut initialized: usize,
    contiguous: bool,
    out: &mut [u8],
    read_at: &mut impl FnMut(u64, &mut [u8]) -> Result<(), &'static str>,
) -> Result<usize, &'static str> {
    let mut chunks = out.chunks_mut(fat.cluster_bytes as usize).peekable();
    while let Some(chunk) = chunks.next() {
        let offset = fat.cluster_offset(cluster)?;
        let prefix = chunk.len().min(initialized);
        let (readable, zeroes) = chunk.split_at_mut(prefix);
        if prefix != 0 {
            read_at(offset, readable)?;
        }
        zeroes.fill(0);
        initialized -= prefix;
        if contiguous {
            if chunks.peek().is_some() {
                cluster = cluster.checked_add(1).ok_or(fat.chain_error())?;
            }
            continue;
        }
        let next = fat.next_cluster(cluster, read_at)?;
        if chunks.peek().is_some() {
            cluster = next.ok_or(fat.chain_error())?;
        } else if next.is_some() {
            return Err(fat.chain_error());
        }
    }
    Ok(out.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(data: &mut [u8], at: usize, value: &[u8]) {
        data[at..at + value.len()].copy_from_slice(value);
    }

    fn sector() -> [u8; 512] {
        let mut boot = [0; 512];
        put(&mut boot, 0, b"\xeb\x58\x90");
        put(&mut boot, 510, b"\x55\xaa");
        boot
    }

    fn fat_fixture() -> [u8; 512] {
        let mut boot = sector();
        let total = 32 + 2 * 520 + 66_500u32;
        put(&mut boot, 11, &512u16.to_le_bytes());
        boot[13] = 1;
        put(&mut boot, 14, &32u16.to_le_bytes());
        boot[16] = 2;
        put(&mut boot, 32, &total.to_le_bytes());
        put(&mut boot, 36, &520u32.to_le_bytes());
        put(&mut boot, 40, &0x81u16.to_le_bytes());
        put(&mut boot, 44, &2u32.to_le_bytes());
        boot[66] = 0x29;
        put(&mut boot, 67, &123u32.to_le_bytes());
        put(&mut boot, 82, b"FAT32   ");
        boot
    }

    #[test]
    fn fat32_uses_cluster_count_and_validates_its_geometry() {
        let mut boot = fat_fixture();
        let bytes = u64::from(u32_at(&boot, 32).unwrap()) * 512;
        let volume = inspect(&boot, bytes).unwrap();
        assert_eq!(volume.kind, Kind::Fat32);
        assert_eq!(volume.root_cluster, Some(2));
        assert_eq!(volume.cluster_count, 66_500);
        assert_eq!(volume.serial, 123);
        assert_eq!(volume.layout.unwrap().fat_offset, (32 + 520) * 512);
        assert_eq!(inspect(&boot, bytes - 1), Err(FAT_ERROR));
        assert_eq!(inspect(&boot[..511], bytes), Err(FAT_ERROR));
        put(&mut boot, 82, b"IGNORED!");
        assert_eq!(inspect(&boot, bytes).unwrap().kind, Kind::Fat32);
        boot[13] = 2;
        assert_eq!(inspect(&boot, bytes), Err(FAT_ERROR));
    }

    #[test]
    fn fat32_reads_a_fragmented_file_in_a_multicluster_root() {
        let volume = inspect(&fat_fixture(), 40 * 1024 * 1024).unwrap();
        let fat = volume.layout.unwrap();
        let mut entries = [0; 512];
        put(&mut entries, 0, b"FILE    TXT");
        entries[11] = 0x20;
        put(&mut entries, 26, &5u16.to_le_bytes());
        put(&mut entries, 28, &600u32.to_le_bytes());
        let fat_data = |cycle: bool, offset: u64, data: &mut [u8]| {
            if offset == fat.cluster_offset(2).unwrap() {
                data.fill(0xe5);
            } else if offset == fat.cluster_offset(3).unwrap() {
                data.copy_from_slice(&entries);
            } else if offset == fat.cluster_offset(5).unwrap() {
                data.fill(b'A');
            } else if offset == fat.cluster_offset(9).unwrap() {
                data.fill(b'B');
            } else if offset == fat.fat_offset + 8 {
                data.copy_from_slice(&3u32.to_le_bytes());
            } else if offset == fat.fat_offset + 20 {
                data.copy_from_slice(&9u32.to_le_bytes());
            } else if offset == fat.fat_offset + 36 {
                let next = if cycle { 5u32 } else { 0xffff_ffff };
                data.copy_from_slice(&next.to_le_bytes());
            } else {
                return Err("lecture inattendue du test");
            }
            Ok(())
        };
        let mut output = [0; 601];
        let read = |offset, data: &mut [u8]| fat_data(false, offset, data);
        assert_eq!(
            read_root_file(&volume, b"file.txt", &mut output, read),
            Ok(600)
        );
        assert_eq!(output[..512], [b'A'; 512]);
        assert_eq!(output[512..600], [b'B'; 88]);
        assert_eq!(output[600], 0);
        output.fill(0);
        let unavailable = "support momentanement indisponible";
        assert_eq!(
            read_root_file(&volume, b"file.txt", &mut output, |offset, data| {
                if offset == fat.cluster_offset(9).unwrap() {
                    Err(unavailable)
                } else {
                    read(offset, data)
                }
            }),
            Err(unavailable)
        );
        assert_eq!(output[..512], [b'A'; 512]);
        assert_eq!(output[512..], [0; 89]);
        assert_eq!(
            read_root_file(&volume, b"file.txt", &mut output[..599], read),
            Err("fichier FAT32 trop grand")
        );
        assert_eq!(
            read_root_file(&volume, b"x.txt", &mut output, read),
            Err("fichier absent a la racine FAT32")
        );
        assert_eq!(
            read_root_file(&volume, b"../x.txt", &mut output, read),
            Err("nom court FAT32 invalide")
        );
        let cyclic = |offset, data: &mut [u8]| fat_data(true, offset, data);
        assert_eq!(
            read_root_file(&volume, b"file.txt", &mut output, cyclic),
            Err(CHAIN_ERROR)
        );
    }

    fn exfat_fixture() -> [u8; 512] {
        let mut boot = sector();
        put(&mut boot, 0, b"\xeb\x76\x90EXFAT   ");
        put(&mut boot, 72, &8192u64.to_le_bytes());
        for (at, value) in [
            (80, 24u32),
            (84, 8),
            (88, 64),
            (92, 1016),
            (96, 4),
            (100, 123),
        ] {
            put(&mut boot, at, &value.to_le_bytes());
        }
        put(&mut boot, 104, b"\0\x01\0\0\x09\x03\x01");
        boot
    }

    #[test]
    fn exfat_checks_sector_shifts_and_the_cluster_heap() {
        let mut boot = exfat_fixture();
        let bytes = 8192 * 512;
        let volume = inspect(&boot, bytes).unwrap();
        assert_eq!(volume.kind, Kind::ExFat);
        assert_eq!(volume.root_cluster, Some(4));
        assert_eq!(volume.bytes_per_sector, 512);
        assert_eq!(volume.sectors_per_cluster, 8);
        assert_eq!(inspect(&boot, bytes - 1), Err(EXFAT_ERROR));
        assert_eq!(inspect(&boot[..511], bytes), Err(EXFAT_ERROR));
        boot[109] = 255;
        assert_eq!(inspect(&boot, bytes), Err(EXFAT_ERROR));
        boot[109] = 3;
        put(&mut boot, 96, &1024u32.to_le_bytes());
        assert_eq!(inspect(&boot, bytes), Err(EXFAT_ERROR));
    }

    #[test]
    fn exfat_reads_file_sets_across_clusters_and_zeroes_the_unwritten_tail() {
        let boot = exfat_fixture();
        let volume = inspect(&boot, 8192 * 512).unwrap();
        let checksum = (0..5632)
            .filter(|at| !matches!(at, 106 | 107 | 112))
            .map(|at| u32::from(*boot.get(at).unwrap_or(&0)))
            .fold(0u32, |sum, byte| sum.rotate_right(1).wrapping_add(byte));
        let layout = volume.layout.unwrap();
        let mut out = [0xcc; 4500];
        let name = b"VOYAGE-TERMINAL.TXT";
        for contiguous in [false, true] {
            let mut primary = [0; 32];
            primary[0] = 0x85;
            primary[1] = 3;
            let mut stream = [0; 32];
            stream[0] = 0xc0;
            stream[1] = if contiguous { 3 } else { 1 };
            stream[3] = name.len() as u8;
            put(&mut stream, 8, &4120u64.to_le_bytes());
            put(&mut stream, 20, &7u32.to_le_bytes());
            put(&mut stream, 24, &4500u64.to_le_bytes());
            let mut names = [[0; 32]; 2];
            for (part, entry) in name.chunks(15).zip(&mut names) {
                entry[0] = 0xc1;
                for (index, &letter) in part.iter().enumerate() {
                    entry[2 + 2 * index] = letter;
                }
            }
            let sum = exfat_checksum(exfat_checksum(0, &primary, true), &stream, false);
            let sum = names
                .iter()
                .fold(sum, |sum, entry| exfat_checksum(sum, entry, false));
            put(&mut primary, 2, &sum.to_le_bytes());
            let mut first = [0x05; 4096];
            put(&mut first, 4096 - 32, &primary);
            let mut second = [0; 512];
            put(&mut second, 0, &stream);
            put(&mut second, 32, &names[0]);
            put(&mut second, 64, &names[1]);
            let directory = layout.cluster_offset(4).unwrap();
            let next_directory = layout.cluster_offset(6).unwrap();
            let first_data = layout.cluster_offset(7).unwrap();
            let last_data = layout
                .cluster_offset(if contiguous { 8 } else { 9 })
                .unwrap();
            let read = |bad_entry: bool, bad_boot: bool, offset: u64, dst: &mut [u8]| {
                if offset == 0 {
                    dst.copy_from_slice(&boot);
                } else if offset < 11 * 512 {
                    dst.fill(0);
                } else if offset == 11 * 512 {
                    for word in dst.chunks_exact_mut(4) {
                        word.copy_from_slice(&(checksum ^ u32::from(bad_boot)).to_le_bytes());
                    }
                } else if (directory..directory + 4096).contains(&offset) {
                    let start = (offset - directory) as usize;
                    dst.copy_from_slice(&first[start..start + dst.len()]);
                } else if offset == layout.fat_offset + 16 {
                    dst.copy_from_slice(&6u32.to_le_bytes());
                } else if offset == next_directory {
                    dst.copy_from_slice(&second);
                    if bad_entry {
                        dst[64 + 4] ^= 1;
                    }
                } else if offset == first_data {
                    assert_eq!(dst.len(), 4096);
                    dst.fill(b'A');
                } else if offset == last_data {
                    assert_eq!(dst.len(), 24);
                    dst.fill(b'B');
                } else if !contiguous && offset == layout.fat_offset + 28 {
                    dst.copy_from_slice(&9u32.to_le_bytes());
                } else if !contiguous && offset == layout.fat_offset + 36 {
                    dst.copy_from_slice(&u32::MAX.to_le_bytes());
                } else {
                    return Err("lecture inattendue du test");
                }
                Ok(())
            };
            assert_eq!(
                read_root_file(&volume, b"voyage-terminal.txt", &mut out, |at, dst| read(
                    false, false, at, dst
                )),
                Ok(4500)
            );
            assert_eq!(out[..4096], [b'A'; 4096]);
            assert_eq!(out[4096..4120], [b'B'; 24]);
            assert_eq!(out[4120..], [0; 380]);
            let unavailable = "support momentanement indisponible";
            assert_eq!(
                read_root_file(&volume, name, &mut out, |at, dst| {
                    if at == last_data {
                        Err(unavailable)
                    } else {
                        read(false, false, at, dst)
                    }
                }),
                Err(unavailable)
            );
            assert_eq!(
                read_root_file(&volume, name, &mut out, |at, dst| read(
                    true, false, at, dst
                )),
                Err(EXFAT_ENTRY_ERROR)
            );
            assert_eq!(
                read_root_file(&volume, name, &mut out, |at, dst| read(
                    false, true, at, dst
                )),
                Err("somme de controle du volume exFAT invalide")
            );
        }
    }

    #[test]
    fn ntfs_checks_mft_locations_and_representation_of_cluster_sizes() {
        let mut boot = sector();
        put(&mut boot, 3, b"NTFS    ");
        put(&mut boot, 11, &512u16.to_le_bytes());
        boot[13] = (-3i8) as u8;
        put(&mut boot, 40, &8191u64.to_le_bytes());
        put(&mut boot, 48, &4u64.to_le_bytes());
        put(&mut boot, 56, &511u64.to_le_bytes());
        boot[64] = (-10i8) as u8;
        put(&mut boot, 72, &456u64.to_le_bytes());
        let bytes = 8192 * 512;
        let volume = inspect(&boot, bytes).unwrap();
        assert_eq!(volume.kind, Kind::Ntfs);
        assert_eq!(volume.mft_cluster, Some(4));
        assert_eq!(volume.cluster_count, 1023);
        assert_eq!(volume.serial, 456);
        assert_eq!(inspect(&boot[..511], bytes), Err(NTFS_ERROR));
        boot[13] = 8;
        assert_eq!(inspect(&boot, bytes), Ok(volume));
        put(&mut boot, 56, &u64::MAX.to_le_bytes());
        assert_eq!(inspect(&boot, bytes), Err(NTFS_ERROR));
        assert_eq!(inspect(&sector(), bytes), Err("format de volume inconnu"));
    }
}
