//! Mise à jour hors ligne d'images NTFS préparées. La cible doit être une
//! copie exclusive que l'appelant peut écarter après une E/S incertaine.
use crate::volume_export::Target;

const SECTOR: usize = 512;
const CLUSTER: usize = 4096;
const RECORD: usize = 1024;
const INVALID: &str = "structure NTFS invalide ou non prise en charge";
const OFFLINE: &str = "volume NTFS non prepare : journal, miroir ou etat du volume";
const FILE: &str = "seul un fichier racine resident simple de meme taille est remplacable";
type Result<T> = core::result::Result<T, &'static str>;

fn le<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N]> {
    data.get(at..)
        .and_then(|tail| tail.first_chunk::<N>())
        .copied()
        .ok_or(INVALID)
}

fn word(data: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(le(data, at)?))
}

fn dword(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(le(data, at)?))
}

fn qword(data: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(le(data, at)?))
}

fn fixup(bytes: &mut [u8], minimum: usize) -> Result<usize> {
    let start = usize::from(word(bytes, 4)?);
    let count = usize::from(word(bytes, 6)?);
    let end = start + 2 * count;
    let marker = word(bytes, start)?;
    if start < minimum
        || start % 2 != 0
        || count != bytes.len() / SECTOR + 1
        || end > SECTOR - 2
        || matches!(marker, 0 | 0xffff)
    {
        return Err(INVALID);
    }
    for index in 1..count {
        let tail = index * SECTOR - 2;
        if word(bytes, tail)? != marker {
            return Err(INVALID);
        }
        let saved = le::<2>(bytes, start + 2 * index)?;
        bytes[tail..tail + 2].copy_from_slice(&saved);
    }
    Ok(end)
}

fn attributes<'a>(
    bytes: &'a [u8; RECORD],
    mut visit: impl FnMut(u32, usize, &'a [u8]) -> Result<()>,
) -> Result<()> {
    let mut at = usize::from(word(bytes, 20)?);
    let count = usize::from(word(bytes, 6)?);
    let used = dword(bytes, 24)? as usize;
    if at < usize::from(word(bytes, 4)?) + 2 * count || at % 8 != 0 || used > RECORD {
        return Err(INVALID);
    }
    let bytes = &bytes[..used];
    loop {
        let kind = dword(bytes, at)?;
        if kind == u32::MAX {
            return Ok(());
        }
        let length = dword(bytes, at + 4)? as usize;
        let attr = bytes
            .get(at..at.checked_add(length).ok_or(INVALID)?)
            .ok_or(INVALID)?;
        let minimum = match attr.get(8) {
            Some(0) => 24,
            Some(1) => 64,
            _ => return Err(INVALID),
        };
        if length < minimum || length % 8 != 0 || kind == 0x20 {
            return Err(INVALID);
        }
        visit(kind, at, attr)?;
        at += length;
    }
}

fn name(attr: &[u8]) -> Result<&[u8]> {
    let size = 2 * usize::from(attr[9]);
    if size == 0 {
        return Ok(b"");
    }
    let start = usize::from(word(attr, 10)?);
    let minimum = if attr[8] == 0 { 24 } else { 64 };
    if start < minimum
        || start + size > usize::from(word(attr, if attr[8] == 0 { 20 } else { 32 })?)
    {
        return Err(INVALID);
    }
    attr.get(start..start + size).ok_or(INVALID)
}

fn resident(attr: &[u8]) -> Result<&[u8]> {
    let start = usize::from(word(attr, 20)?);
    let length = dword(attr, 16)? as usize;
    if attr[8] != 0 || start < 24 || word(attr, 12)? != 0 {
        return Err(INVALID);
    }
    attr.get(start..start.checked_add(length).ok_or(INVALID)?)
        .ok_or(INVALID)
}

#[derive(Clone, Copy)]
struct Extent {
    start: u64,
    allocated: u64,
    length: u64,
}

impl Extent {
    fn overlaps(self, other: Self) -> bool {
        self.start < other.start + other.allocated && other.start < self.start + self.allocated
    }
}

fn positive(bytes: &[u8]) -> Result<u64> {
    let mut full = [0; 8];
    full.get_mut(..bytes.len())
        .ok_or(INVALID)?
        .copy_from_slice(bytes);
    Ok(u64::from_le_bytes(full))
}

fn extent(attr: &[u8], volume: u64) -> Result<Extent> {
    if attr[8] != 1 || word(attr, 12)? != 0 || qword(attr, 16)? != 0 || word(attr, 34)? != 0 {
        return Err(INVALID);
    }
    let offset = usize::from(word(attr, 32)?);
    let runs = attr.get(offset..).filter(|_| offset >= 64).ok_or(INVALID)?;
    let code = *runs.first().ok_or(INVALID)?;
    let count_bytes = usize::from(code & 15);
    let offset_bytes = usize::from(code >> 4);
    if !(1..=8).contains(&count_bytes) || !(1..=8).contains(&offset_bytes) {
        return Err(INVALID);
    }
    let end = 1 + count_bytes + offset_bytes;
    let address = runs.get(1 + count_bytes..end).ok_or(INVALID)?;
    if runs.get(end) != Some(&0) || address.last().is_none_or(|byte| byte & 0x80 != 0) {
        return Err(INVALID);
    }
    let clusters = positive(&runs[1..1 + count_bytes])?;
    let start = positive(address)?
        .checked_mul(CLUSTER as u64)
        .ok_or(INVALID)?;
    let allocated = clusters.checked_mul(CLUSTER as u64).ok_or(INVALID)?;
    let length = qword(attr, 48)?;
    if start < CLUSTER as u64
        || qword(attr, 24)?.checked_add(1) != Some(clusters)
        || allocated != qword(attr, 40)?
        || length == 0
        || length > allocated
        || qword(attr, 56)? != length
        || start.checked_add(allocated).is_none_or(|end| end > volume)
    {
        return Err(INVALID);
    }
    Ok(Extent {
        start,
        allocated,
        length,
    })
}

fn read_record(target: &mut impl Target, mft: Extent, number: u64) -> Result<[u8; RECORD]> {
    let position = number.checked_mul(RECORD as u64).ok_or(INVALID)?;
    if position
        .checked_add(RECORD as u64)
        .is_none_or(|end| end > mft.length)
    {
        return Err(INVALID);
    }
    let mut record = [0; RECORD];
    target.read(mft.start + position, &mut record)?;
    Ok(record)
}

fn decode_record(record: &mut [u8; RECORD], number: u64, flags: u16) -> Result<()> {
    if !record.starts_with(b"FILE")
        || qword(record, 8)? != 0
        || word(record, 16)? == 0
        || word(record, 22)? != flags
        || dword(record, 28)? as usize != RECORD
        || qword(record, 32)? != 0
        || u64::from(dword(record, 44)?) != number
    {
        return Err(INVALID);
    }
    fixup(record, 48)?;
    Ok(())
}

fn system_extent(record: &[u8; RECORD], attribute: u32, limit: u64) -> Result<Extent> {
    let mut result = None;
    attributes(record, |kind, _, attr| {
        if kind == attribute && name(attr)?.is_empty() {
            if result.replace(extent(attr, limit)?).is_some() {
                return Err(INVALID);
            }
        }
        Ok(())
    })?;
    result.ok_or(INVALID)
}

fn filename(value: &[u8]) -> Result<&[u8]> {
    let units = usize::from(*value.get(64).ok_or(INVALID)?);
    if value.get(65).is_none_or(|&namespace| namespace > 3) || value.len() != 66 + 2 * units {
        return Err(INVALID);
    }
    Ok(&value[66..])
}

fn same_name(units: &[u8], ascii: &[u8]) -> bool {
    units.len() == 2 * ascii.len()
        && units
            .chunks_exact(2)
            .zip(ascii)
            .all(|(unit, byte)| unit[1] == 0 && byte.eq_ignore_ascii_case(&unit[0]))
}

fn index_header(data: &[u8], at: usize, minimum: usize, branch: bool) -> Result<&[u8]> {
    let first = dword(data, at)? as usize;
    let used = dword(data, at + 4)? as usize;
    let allocated = dword(data, at + 8)? as usize;
    if first < 16
        || first % 8 != 0
        || first > used
        || used > allocated
        || data.len().saturating_sub(at) < allocated
        || at + first < minimum
        || dword(data, at + 12)? != u32::from(branch)
    {
        return Err(INVALID);
    }
    data.get(at + first..at + used).ok_or(INVALID)
}

fn walk_leaf<'a>(
    mut entries: &'a [u8],
    directory: u64,
    mut visit: impl FnMut(u64, &[u8], &'a [u8]) -> Result<()>,
) -> Result<()> {
    loop {
        let length = usize::from(word(entries, 8)?);
        let key_size = usize::from(word(entries, 10)?);
        let flags = dword(entries, 12)?;
        let (entry, rest) = entries.split_at_checked(length).ok_or(INVALID)?;
        if flags == 2 && length == 16 && key_size == 0 && rest.is_empty() {
            return Ok(());
        }
        if flags != 0 || length != (16 + key_size).next_multiple_of(8) {
            return Err(INVALID);
        }
        let key = entry.get(16..16 + key_size).ok_or(INVALID)?;
        if qword(key, 0)? != directory {
            return Err(INVALID);
        }
        visit(qword(entry, 0)?, filename(key)?, key)?;
        entries = rest;
    }
}

struct Index<'a> {
    root: &'a [u8],
    block: Option<Extent>,
    bitmap: Option<&'a [u8]>,
}

fn index(record: &[u8; RECORD], limit: u64) -> Result<Index<'_>> {
    let mut root = None;
    let mut block = None;
    let mut bitmap = None;
    attributes(record, |kind, _, attr| {
        if !matches!(kind, 0x90 | 0xa0 | 0xb0) {
            return Ok(());
        }
        if name(attr)? != [b'$', 0, b'I', 0, b'3', 0, b'0', 0] {
            return Err(INVALID);
        }
        let duplicate = match kind {
            0x90 => root.replace(resident(attr)?).is_some(),
            0xa0 => block.replace(extent(attr, limit)?).is_some(),
            _ => bitmap.replace(resident(attr)?).is_some(),
        };
        if duplicate { Err(INVALID) } else { Ok(()) }
    })?;
    let root = root.ok_or(INVALID)?;
    if dword(root, 0)? != 0x30
        || dword(root, 4)? != 1
        || dword(root, 8)? as usize != CLUSTER
        || dword(root, 12)? != 1
    {
        return Err(INVALID);
    }
    Ok(Index {
        root,
        block,
        bitmap,
    })
}

fn check_offline(
    target: &mut impl Target,
    mft: Extent,
    mirror: Extent,
    log: Extent,
    limit: u64,
) -> Result<()> {
    if mirror.allocated != CLUSTER as u64
        || mirror.length != CLUSTER as u64
        || log.length > 8 * 1024 * 1024
        || log.length < CLUSTER as u64
        || log.length % CLUSTER as u64 != 0
        || mft.overlaps(mirror)
        || mft.overlaps(log)
        || mirror.overlaps(log)
    {
        return Err(OFFLINE);
    }
    let mut first = [0; CLUSTER];
    let mut second = [0; CLUSTER];
    target.read(mft.start, &mut first)?;
    target.read(mirror.start, &mut second)?;
    if first != second {
        return Err(OFFLINE);
    }
    let mut volume = read_record(target, mft, 3)?;
    decode_record(&mut volume, 3, 1)?;
    let mut clean = false;
    attributes(&volume, |kind, _, attr| {
        if kind == 0x70 {
            if clean
                || !name(attr)?.is_empty()
                || resident(attr)? != [0, 0, 0, 0, 0, 0, 0, 0, 3, 1, 0, 0]
            {
                return Err(OFFLINE);
            }
            clean = true;
        }
        Ok(())
    })?;
    if !clean {
        return Err(OFFLINE);
    }
    let mut extend = read_record(target, mft, 11)?;
    decode_record(&mut extend, 11, 3)?;
    let extend_index = index(&extend, limit)?;
    if extend_index.block.is_some() || extend_index.bitmap.is_some() {
        return Err(OFFLINE);
    }
    let directory = (u64::from(word(&extend, 16)?) << 48) | 11;
    walk_leaf(
        index_header(extend_index.root, 16, 32, false)?,
        directory,
        |_, units, _| {
            if [b"$ObjId".as_slice(), b"$Quota", b"$Reparse"]
                .iter()
                .any(|name| same_name(units, name))
            {
                Ok(())
            } else {
                Err(OFFLINE) // $UsnJrnl, $RmMetadata et autres extensions.
            }
        },
    )?;
    for offset in (0..log.length).step_by(CLUSTER) {
        target.read(log.start + offset, &mut first)?;
        if first.iter().any(|&byte| byte != 0xff) {
            return Err(OFFLINE);
        }
    }
    Ok(())
}

/// Remplace seulement le contenu d'un fichier résident, dans un secteur MFT.
/// Le profil ne crée aucune transaction NTFS et ne garantit pas une écriture
/// atomique si la cible perd la connexion ou l'alimentation.
pub fn export(target: &mut impl Target, requested: &[u8], data: &[u8]) -> Result<()> {
    if requested.is_empty()
        || requested.len() > 255
        || requested[0] == b'$'
        || requested.last().is_some_and(|&b| matches!(b, b'.' | b' '))
        || requested
            .iter()
            .any(|byte| !(0x20..=0x7e).contains(byte) || b"\"*/:<>?\\|".contains(byte))
        || data.len() > SECTOR - 2
    {
        return Err(FILE);
    }
    let mut boot = [0; SECTOR];
    target.read(0, &mut boot)?;
    let capacity = target.size();
    let limit = qword(&boot, 40)?
        .checked_mul(SECTOR as u64)
        .ok_or(INVALID)?;
    if &boot[3..11] != b"NTFS    "
        || word(&boot, 11)? as usize != SECTOR
        || boot[13] != 8
        || boot[64] != 246
        || boot[68] != 1
        || word(&boot, 510)? != 0xaa55
        || limit.checked_add(SECTOR as u64) != Some(capacity)
        || limit < 4 * CLUSTER as u64
    {
        return Err(INVALID);
    }
    let mut backup = [0; SECTOR];
    target.read(limit, &mut backup)?;
    if boot != backup {
        return Err(OFFLINE);
    }
    let mounted = |at| {
        qword(&boot, at)?
            .checked_mul(CLUSTER as u64)
            .filter(|start| *start >= CLUSTER as u64 && *start <= limit - CLUSTER as u64)
            .ok_or(INVALID)
    };
    let first = Extent {
        start: mounted(48)?,
        length: RECORD as u64,
        allocated: CLUSTER as u64,
    };
    let mut record = read_record(target, first, 0)?;
    decode_record(&mut record, 0, 1)?;
    let mft = system_extent(&record, 0x80, limit)?;
    let mft_bitmap = system_extent(&record, 0xb0, limit)?;
    if mft.start != first.start
        || mft.length % RECORD as u64 != 0
        || mft_bitmap.overlaps(mft)
        || mft_bitmap.length < (mft.length / RECORD as u64).div_ceil(8)
    {
        return Err(INVALID);
    }
    let mut mirror = read_record(target, mft, 1)?;
    decode_record(&mut mirror, 1, 1)?;
    let mirror = system_extent(&mirror, 0x80, limit)?;
    if mirror.start != mounted(56)? || mft_bitmap.overlaps(mirror) {
        return Err(OFFLINE);
    }
    let mut log = read_record(target, mft, 2)?;
    decode_record(&mut log, 2, 1)?;
    let log = system_extent(&log, 0x80, limit)?;
    if mft_bitmap.overlaps(log) {
        return Err(OFFLINE);
    }
    check_offline(target, mft, mirror, log, limit)?;

    let mut root = read_record(target, mft, 5)?;
    decode_record(&mut root, 5, 3)?;
    let directory = (u64::from(word(&root, 16)?) << 48) | 5;
    let index = index(&root, limit)?;
    let mut leaf = [0; CLUSTER];
    let entries = if let Some(block) = index.block {
        let branch = index_header(index.root, 16, 32, true)?;
        if block.length != CLUSTER as u64
            || block.allocated != CLUSTER as u64
            || block.overlaps(mft)
            || block.overlaps(mft_bitmap)
            || block.overlaps(mirror)
            || block.overlaps(log)
            || index.bitmap.is_none_or(|bitmap| {
                bitmap.first() != Some(&1) || bitmap[1..].iter().any(|&b| b != 0)
            })
            || branch.len() != 24
            || qword(branch, 0)? != 0
            || word(branch, 8)? != 24
            || word(branch, 10)? != 0
            || dword(branch, 12)? != 3
            || qword(branch, 16)? != 0
        {
            return Err(INVALID);
        }
        target.read(block.start, &mut leaf)?;
        if !leaf.starts_with(b"INDX") || qword(&leaf, 8)? != 0 || qword(&leaf, 16)? != 0 {
            return Err(INVALID);
        }
        let minimum = fixup(&mut leaf, 40)?;
        index_header(&leaf, 24, minimum, false)?
    } else {
        if index.bitmap.is_some() {
            return Err(INVALID);
        }
        index_header(index.root, 16, 32, false)?
    };
    let mut found = None;
    walk_leaf(entries, directory, |reference, units, key| {
        if same_name(units, b"hiberfil.sys") {
            return Err(OFFLINE);
        }
        if same_name(units, requested) && found.replace((reference, key)).is_some() {
            return Err(FILE);
        }
        Ok(())
    })?;
    let (reference, key) = found.ok_or(FILE)?;
    let number = reference & 0x0000_ffff_ffff_ffff;
    if number < 16 || qword(key, 48)? != data.len() as u64 || dword(key, 56)? & !0xa0 != 0 {
        return Err(FILE);
    }
    let original = read_record(target, mft, number)?;
    let mut allocation = [0; 1];
    target.read(mft_bitmap.start + number / 8, &mut allocation)?;
    if allocation[0] & (1 << (number % 8)) == 0 {
        return Err(FILE);
    }
    let mut record = original;
    decode_record(&mut record, number, 1)?;
    if u64::from(word(&record, 16)?) != reference >> 48 || word(&record, 18)? != 1 {
        return Err(FILE);
    }
    let mut have_name = false;
    let mut have_info = false;
    let mut payload = None;
    attributes(&record, |kind, at, attr| {
        if !name(attr)?.is_empty() {
            return Err(FILE);
        }
        match kind {
            0x10 if !have_info => {
                if dword(resident(attr)?, 32)? & !0xa0 != 0 {
                    return Err(FILE);
                }
                have_info = true;
            }
            0x30 if !have_name => {
                let value = resident(attr)?;
                // L'index peut avoir des tailles en cache plus récentes. Le
                // parent, l'espace de noms et le nom désignent le même lien.
                if qword(value, 0)? != directory || value.get(64..) != key.get(64..) {
                    return Err(FILE);
                }
                have_name = true;
            }
            0x50 => {
                resident(attr)?;
            }
            0x80 if payload.is_none() => {
                if resident(attr)?.len() != data.len() {
                    return Err(FILE);
                }
                payload = Some(at + usize::from(word(attr, 20)?));
            }
            _ => return Err(FILE),
        }
        Ok(())
    })?;
    let start = payload.ok_or(FILE)?;
    let end = start + data.len();
    let sector = start / SECTOR * SECTOR;
    if !have_name || !have_info || end > sector + SECTOR - 2 {
        return Err(FILE);
    }
    let offset = mft.start + number * RECORD as u64 + sector as u64;
    let mut actual = [0; SECTOR];
    target.read(offset, &mut actual)?;
    if actual != original[sector..sector + SECTOR] {
        return Err("image NTFS modifiee pendant la preparation");
    }
    let mut changed = actual;
    changed[start - sector..end - sector].copy_from_slice(data);
    if changed != actual {
        target.write(offset, &changed)?;
    }
    target.flush()?;
    target.read(offset, &mut actual)?;
    if actual != changed {
        return Err("verification de l'ecriture NTFS echouee");
    }
    Ok(())
}
