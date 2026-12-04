//! Export d'un petit fichier neuf sur une image de volume dédiée.
#[path = "volume_export_exfat.rs"]
mod exfat;
#[path = "volume_export_fat.rs"]
mod fat;

pub trait Target {
    fn size(&self) -> u64;
    fn read(&mut self, offset: u64, dst: &mut [u8]) -> Result<(), &'static str>;
    fn write(&mut self, offset: u64, src: &[u8]) -> Result<(), &'static str>;
    fn flush(&mut self) -> Result<(), &'static str>;
}

const SECTOR: usize = 512;
const MAX_EXPORT_BYTES: usize = 64 * 1024;
type Sector = [u8; SECTOR];
const NAME_EXISTS: &str = "nom deja utilise a la racine";
const INVALID: &str = "volume non pris en charge ou incoherent";
const DIR_FULL: &str = "aucun emplacement a la racine";
const NO_CLUSTER: &str = "espace contigu libre insuffisant";
const DIRTY: &str = "volume marque comme sale : verification requise";
const MAX_DIRECTORY_SECTORS: u32 = 4096;

struct Name {
    short: [u8; 11],
    spelling: [u8; 12],
    length: usize,
}

impl Name {
    fn parse(name: &[u8]) -> Result<Self, &'static str> {
        let mut parts = name.split(|&byte| byte == b'.');
        let stem = parts.next().unwrap_or_default();
        let extension = parts.next();
        let suffix = extension.unwrap_or_default();
        if stem.is_empty()
            || stem.len() > 8
            || suffix.len() > 3
            || extension.is_some_and(<[u8]>::is_empty)
            || parts.next().is_some()
            || !stem
                .iter()
                .chain(suffix)
                .all(|&b| b.is_ascii_alphanumeric() || b"$%'-_@~`!(){}^#&".contains(&b))
        {
            return Err("nom ASCII 8.3 attendu");
        }
        let mut short = [b' '; 11];
        short[..stem.len()].copy_from_slice(stem);
        short[8..8 + suffix.len()].copy_from_slice(suffix);
        short.make_ascii_uppercase();
        let mut spelling = [0; 12];
        spelling[..name.len()].copy_from_slice(name);
        spelling.make_ascii_uppercase();
        Ok(Self {
            short,
            spelling,
            length: name.len(),
        })
    }

    fn spelling(&self) -> &[u8] {
        &self.spelling[..self.length]
    }
}

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

fn u64_at(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}

fn put16(data: &mut [u8], at: usize, value: u16) {
    data[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put64(data: &mut [u8], at: usize, value: u64) {
    data[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn sector_offset(target: &impl Target, lba: u64) -> Result<u64, &'static str> {
    if lba >= target.size() / SECTOR as u64 {
        return Err(INVALID);
    }
    Ok(lba * SECTOR as u64)
}

fn read(target: &mut impl Target, lba: u64) -> Result<Sector, &'static str> {
    let mut buffer = [0; SECTOR];
    target.read(sector_offset(target, lba)?, &mut buffer)?;
    Ok(buffer)
}

fn write(target: &mut impl Target, lba: u64, sector: &Sector) -> Result<(), &'static str> {
    target.write(sector_offset(target, lba)?, sector)
}

fn data_to_clusters(
    target: &mut impl Target,
    start: u64,
    sectors: u32,
    bytes: &[u8],
) -> Result<(), &'static str> {
    for i in 0..sectors {
        let mut sector = [0; SECTOR];
        let offset = i as usize * SECTOR;
        if let Some(bytes) = bytes.get(offset..) {
            let count = bytes.len().min(SECTOR);
            sector[..count].copy_from_slice(&bytes[..count]);
        }
        write(target, start + u64::from(i), &sector)?;
    }
    target.flush()
}

fn publish_directory(
    target: &mut impl Target,
    lba: u64,
    mut image: Sector,
    first: usize,
) -> Result<(), &'static str> {
    // Conserver d'abord la fin du répertoire à sa place. Une fois toute
    // l'entrée durable, un seul octet ouvre le nouveau fichier à la lecture.
    let entry = core::mem::replace(&mut image[first], 0);
    write(target, lba, &image)?;
    target.flush()?;
    image[first] = entry;
    write(target, lba, &image)?;
    target.flush()
}

/// Un seul rédacteur doit avoir accès au support durant l'export. Une erreur
/// après publication de l'entrée peut laisser le nouveau fichier présent ; la
/// première erreur est renvoyée sans tenter de réécrire les métadonnées.
pub fn export(target: &mut impl Target, name: &[u8], data: &[u8]) -> Result<(), &'static str> {
    let name = Name::parse(name)?;
    if data.is_empty() {
        return Err("fichier vide non pris en charge");
    }
    if data.len() > MAX_EXPORT_BYTES {
        return Err("export limite a 64 Kio");
    }
    let boot = read(target, 0)?;
    if &boot[510..] != b"\x55\xaa" {
        return Err(INVALID);
    }
    match &boot[3..11] {
        b"EXFAT   " => exfat::export(target, &boot, &name, data),
        b"NTFS    " => Err("ecriture NTFS non prise en charge"),
        _ => fat::export(target, &boot, &name, data),
    }
}

#[cfg(test)]
#[path = "volume_export_tests.rs"]
mod tests;
