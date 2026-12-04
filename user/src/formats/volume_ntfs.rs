//! Lecture NTFS résidente en parcourant le premier segment déclaré de la MFT.

use super::{field, u16_at, u32_at, u64_at};

const RECORD_ERROR: &str = "enregistrement MFT invalide";
const FIXUP_ERROR: &str = "fixup MFT invalide";
const MAPPING_ERROR: &str = "premier segment MFT invalide ou incompatible";
const RECORD_LIMIT: u64 = 1024;
const ROOT_RECORD: u64 = 5;
const FIRST_USER_RECORD: u64 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Layout {
    pub(super) mft_cluster: u64,
    pub(super) cluster_bytes: u64,
    pub(super) record_size: u64,
    pub(super) cluster_count: u64,
}

fn fixup(record: &mut [u8]) -> Result<usize, &'static str> {
    // L'USA protège chaque unité NTFS de 512 octets, indépendamment du BPB.
    let start = usize::from(u16_at(record, 4).ok_or(FIXUP_ERROR)?);
    let count = usize::from(u16_at(record, 6).ok_or(FIXUP_ERROR)?);
    let end = start + count * 2;
    if start < 48 || start % 2 != 0 || count != record.len() / 512 + 1 || end > 510 {
        return Err(FIXUP_ERROR);
    }
    let marker: [u8; 2] = field(record, start).ok_or(FIXUP_ERROR)?;
    if marker == [0, 0] || marker == [0xff, 0xff] {
        return Err(FIXUP_ERROR);
    }
    for number in 1..count {
        let tail = number * 512 - 2;
        let replacement: [u8; 2] = field(record, start + number * 2).ok_or(FIXUP_ERROR)?;
        let bytes = record.get_mut(tail..tail + 2).ok_or(FIXUP_ERROR)?;
        if bytes != marker {
            return Err(FIXUP_ERROR);
        }
        bytes.copy_from_slice(&replacement);
    }
    Ok(end)
}

struct Record<'a> {
    sequence: u16,
    flags: u16,
    base_reference: u64,
    attributes: &'a [u8],
}

fn current_record(record: &mut [u8], expected: u64) -> Result<Option<Record<'_>>, &'static str> {
    if !record.starts_with(b"FILE") {
        return if record.iter().all(|&byte| byte == 0) {
            Ok(None)
        } else {
            Err(RECORD_ERROR)
        };
    }
    let usa_end = fixup(record)?;
    let flags = u16_at(record, 22).ok_or(RECORD_ERROR)?;
    if flags & 1 == 0 {
        return Ok(None);
    }
    let sequence = u16_at(record, 16).ok_or(RECORD_ERROR)?;
    let start = usize::from(u16_at(record, 20).ok_or(RECORD_ERROR)?);
    let used = u32_at(record, 24).ok_or(RECORD_ERROR)? as usize;
    if sequence == 0
        || start < usa_end
        || start % 8 != 0
        || used.saturating_sub(start) < 4
        || u32_at(record, 28) != Some(record.len() as u32)
        || u64::from(u32_at(record, 44).ok_or(RECORD_ERROR)?) != expected
    {
        return Err(RECORD_ERROR);
    }
    Ok(Some(Record {
        sequence,
        flags,
        base_reference: u64_at(record, 32).ok_or(RECORD_ERROR)?,
        attributes: record.get(start..used).ok_or(RECORD_ERROR)?,
    }))
}

fn next_attribute<'a>(attributes: &mut &'a [u8]) -> Result<Option<(u32, &'a [u8])>, &'static str> {
    let kind = u32_at(attributes, 0).ok_or(RECORD_ERROR)?;
    if kind == u32::MAX {
        return Ok(None);
    }
    let size = u32_at(attributes, 4).ok_or(RECORD_ERROR)? as usize;
    let (attr, rest) = attributes.split_at_checked(size).ok_or(RECORD_ERROR)?;
    if size % 8 != 0
        || !matches!(attr.get(8), Some(0) if size >= 24)
            && !matches!(attr.get(8), Some(1) if size >= 64)
    {
        return Err(RECORD_ERROR);
    }
    *attributes = rest;
    Ok(Some((kind, attr)))
}

fn resident(attr: &[u8]) -> Result<&[u8], &'static str> {
    if attr[8] != 0 || attr[9] != 0 || u16_at(attr, 12) != Some(0) {
        return Err("attribut resident NTFS incompatible");
    }
    let size = u32_at(attr, 16).ok_or(RECORD_ERROR)? as usize;
    let start = usize::from(u16_at(attr, 20).ok_or(RECORD_ERROR)?);
    if start < 24 {
        return Err(RECORD_ERROR);
    }
    attr.get(start..start.checked_add(size).ok_or(RECORD_ERROR)?)
        .ok_or(RECORD_ERROR)
}

fn unsigned_le(bytes: &[u8]) -> Option<u64> {
    let mut value = [0; 8];
    value.get_mut(..bytes.len())?.copy_from_slice(bytes);
    Some(u64::from_le_bytes(value))
}

fn mft_readable_bytes(layout: Layout, attr: &[u8]) -> Option<(u64, u64)> {
    if attr[8] != 1 || u16_at(attr, 12)? != 0 || u64_at(attr, 16)? != 0 || attr[34] != 0 {
        return None;
    }
    let run_offset = usize::from(u16_at(attr, 32)?);
    if run_offset < 64 {
        return None;
    }
    let run = attr.get(run_offset..)?;
    let len_width = usize::from(*run.first()? & 0xf);
    let lcn_width = usize::from(run[0] >> 4);
    if !(1..=8).contains(&len_width) || !(1..=8).contains(&lcn_width) {
        return None;
    }
    let lcn_bytes = run.get(1 + len_width..1 + len_width + lcn_width)?;
    if lcn_bytes.last()? & 0x80 != 0 || unsigned_le(lcn_bytes)? != layout.mft_cluster {
        return None;
    }
    let clusters = unsigned_le(run.get(1..1 + len_width)?)?;
    let vcn_end = u64_at(attr, 24)?.checked_add(1)?;
    let allocated = u64_at(attr, 40)?;
    let data_size = u64_at(attr, 48)?;
    let initialized = u64_at(attr, 56)?;
    // Le premier segment doit être physiquement dans le volume et inclus dans
    // l'étendue déclarée. Au-delà, il faut décoder d'autres mapping pairs.
    if clusters == 0
        || clusters > vcn_end
        || layout.mft_cluster.checked_add(clusters)? > layout.cluster_count
        || vcn_end.checked_mul(layout.cluster_bytes)? > allocated
        || initialized > data_size
        || data_size > allocated
        || initialized % layout.record_size != 0
        || ((*run.get(1 + len_width + lcn_width)? == 0) != (clusters == vcn_end))
    {
        return None;
    }
    Some((
        initialized.min(clusters.checked_mul(layout.cluster_bytes)?),
        initialized,
    ))
}

fn same_root_name(attr: &[u8], name: &[u8], root_sequence: u16) -> Result<bool, &'static str> {
    let value = resident(attr)?;
    let length = usize::from(*value.get(64).ok_or(RECORD_ERROR)?);
    let filename = value.get(66..66 + length * 2).ok_or(RECORD_ERROR)?;
    let root_reference = (u64::from(root_sequence) << 48) | ROOT_RECORD;
    if u64_at(value, 0) != Some(root_reference) || length != name.len() {
        return Ok(false);
    }
    Ok(name
        .iter()
        .zip(filename.chunks_exact(2))
        .all(|(ascii, unit)| unit[1] == 0 && ascii.eq_ignore_ascii_case(&unit[0])))
}

fn read_candidate(
    record: Record<'_>,
    name: &[u8],
    root_sequence: u16,
    out: &mut [u8],
) -> Result<Option<usize>, &'static str> {
    if record.base_reference != 0 || record.flags & 2 != 0 {
        return Ok(None);
    }
    let mut attributes = record.attributes;
    let mut matching = false;
    let mut data = None;
    let mut unsupported = record.flags & !1 != 0;
    while let Some((kind, attr)) = next_attribute(&mut attributes)? {
        match kind {
            0x20 | 0xc0 => unsupported = true, // $ATTRIBUTE_LIST ou $REPARSE_POINT
            0x30 => matching |= same_root_name(attr, name, root_sequence)?,
            0x80 if attr[9] == 0 => {
                if data.replace(attr).is_some() {
                    unsupported = true;
                }
            }
            _ => {}
        }
    }
    if !matching {
        return Ok(None);
    }
    if unsupported {
        return Err("variante du fichier NTFS non prise en charge");
    }
    let attr = data.ok_or("donnees NTFS absentes ou hors enregistrement")?;
    if attr[8] != 0 {
        return Err("donnees NTFS non residentes non prises en charge");
    }
    let value = resident(attr)?;
    out.get_mut(..value.len())
        .ok_or("fichier NTFS trop grand")?
        .copy_from_slice(value);
    Ok(Some(value.len()))
}

pub(super) fn read_root_file(
    layout: Layout,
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
        return Err("nom ASCII NTFS invalide");
    }
    let mut buffer = [0; 4096];
    let size = usize::try_from(layout.record_size).map_err(|_| MAPPING_ERROR)?;
    // Le BPB localise le premier cluster; il faut pouvoir lire le record 0
    // avant de décoder la liste des segments de la MFT qu'il contient.
    if layout.record_size > layout.cluster_bytes {
        return Err(MAPPING_ERROR);
    }
    let record = buffer.get_mut(..size).ok_or(MAPPING_ERROR)?;
    let base = layout
        .mft_cluster
        .checked_mul(layout.cluster_bytes)
        .ok_or(MAPPING_ERROR)?;
    read_at(base, record)?;
    let mft = current_record(record, 0)?.ok_or(RECORD_ERROR)?;
    if mft.base_reference != 0 || mft.flags != 1 {
        return Err(RECORD_ERROR);
    }
    let mut attributes = mft.attributes;
    let mut mapping = None;
    while let Some((kind, attr)) = next_attribute(&mut attributes)? {
        if kind == 0x80 && attr[9] == 0 {
            if mapping.is_some() {
                return Err(MAPPING_ERROR);
            }
            mapping = Some(mft_readable_bytes(layout, attr).ok_or(MAPPING_ERROR)?);
        }
    }
    let (bytes, initialized) = mapping.ok_or(MAPPING_ERROR)?;
    let records = bytes / layout.record_size;
    if records <= ROOT_RECORD {
        return Err(MAPPING_ERROR);
    }
    read_at(base + ROOT_RECORD * layout.record_size, record)?;
    let root = current_record(record, ROOT_RECORD)?.ok_or(RECORD_ERROR)?;
    if root.base_reference != 0 || root.flags & 3 != 3 {
        return Err(RECORD_ERROR);
    }
    let root_sequence = root.sequence;
    for number in FIRST_USER_RECORD..records.min(RECORD_LIMIT) {
        read_at(base + number * layout.record_size, record)?;
        if let Some(candidate) = current_record(record, number)? {
            if let Some(size) = read_candidate(candidate, name, root_sequence, out)? {
                return Ok(size);
            }
        }
    }
    if bytes != initialized || records > RECORD_LIMIT {
        return Err("recherche NTFS limitee au premier segment et a 1024 enregistrements MFT");
    }
    Err("fichier absent a la racine NTFS")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: Layout = Layout {
        mft_cluster: 4,
        cluster_bytes: 4096,
        record_size: 1024,
        cluster_count: 128,
    };
    const TARGET: u64 = 16;
    const NOTE: &[u8] = b"donnees residentes\n";

    fn put(data: &mut [u8], at: usize, value: &[u8]) {
        data[at..at + value.len()].copy_from_slice(value);
    }

    fn make_record(number: u64, sequence: u16, flags: u16, attrs: &[u8]) -> [u8; 1024] {
        let mut data = [0; 1024];
        put(&mut data, 0, b"FILE");
        put(&mut data, 4, &48u16.to_le_bytes());
        put(&mut data, 6, &3u16.to_le_bytes());
        put(&mut data, 16, &sequence.to_le_bytes());
        put(&mut data, 20, &56u16.to_le_bytes());
        put(&mut data, 22, &flags.to_le_bytes());
        put(&mut data, 24, &(60u32 + attrs.len() as u32).to_le_bytes());
        put(&mut data, 28, &1024u32.to_le_bytes());
        put(&mut data, 44, &(number as u32).to_le_bytes());
        put(&mut data, 56, attrs);
        put(&mut data, 56 + attrs.len(), &u32::MAX.to_le_bytes());
        let marker = [0xa2, 0x61];
        put(&mut data, 48, &marker);
        for (index, tail) in [510, 1022].into_iter().enumerate() {
            let saved: [u8; 2] = field(&data, tail).unwrap();
            put(&mut data, 50 + index * 2, &saved);
            put(&mut data, tail, &marker);
        }
        data
    }

    fn mft_record() -> [u8; 1024] {
        let mut attr = [0; 72];
        put(&mut attr, 0, &0x80u32.to_le_bytes());
        put(&mut attr, 4, &72u32.to_le_bytes());
        attr[8] = 1;
        put(&mut attr, 24, &5u64.to_le_bytes());
        put(&mut attr, 32, &64u16.to_le_bytes());
        for offset in [40, 48, 56] {
            put(&mut attr, offset, &(24 * 1024u64).to_le_bytes());
        }
        // VCN 0..5 correspond aux LCN 4..9, puis le VCN 5 est au LCN 100.
        put(&mut attr, 64, &[0x11, 5, 4, 0x11, 1, 96, 0]);
        make_record(0, 1, 1, &attr)
    }

    fn note_record(parent_sequence: u16, nonresident: bool) -> [u8; 1024] {
        let mut attributes = [0; 184];
        put(&mut attributes, 0, &0x30u32.to_le_bytes());
        put(&mut attributes, 4, &120u32.to_le_bytes());
        put(&mut attributes, 16, &86u32.to_le_bytes());
        put(&mut attributes, 20, &24u16.to_le_bytes());
        put(
            &mut attributes,
            24,
            &((u64::from(parent_sequence) << 48) | 5).to_le_bytes(),
        );
        let name = b"IVOIRE.TXT";
        attributes[24 + 64] = name.len() as u8;
        attributes[24 + 65] = 1;
        for (index, &byte) in name.iter().enumerate() {
            attributes[24 + 66 + index * 2] = byte;
        }
        let attr = &mut attributes[120..];
        put(attr, 0, &0x80u32.to_le_bytes());
        put(attr, 4, &64u32.to_le_bytes());
        attr[8] = u8::from(nonresident);
        put(attr, 16, &(NOTE.len() as u32).to_le_bytes());
        put(attr, 20, &24u16.to_le_bytes());
        put(attr, 24, NOTE);
        make_record(TARGET, 2, 1, &attributes)
    }

    #[test]
    fn reads_only_current_resident_root_files_with_intact_records() {
        let mft = mft_record();
        let root = make_record(ROOT_RECORD, 7, 3, &[]);
        let read = |candidate: &[u8], offset: u64, dst: &mut [u8]| {
            let number = (offset - 4 * 4096) / 1024;
            assert!(number < 20, "aucune lecture au-delà du premier segment MFT");
            match number {
                0 => dst.copy_from_slice(&mft),
                ROOT_RECORD => dst.copy_from_slice(&root),
                TARGET => dst.copy_from_slice(candidate),
                _ => dst.fill(0),
            }
            Ok(())
        };
        let mut output = [0; 64];
        let mut candidate = note_record(7, false);
        let length = read_root_file(LAYOUT, b"ivoire.txt", &mut output, &mut |at, dst| {
            read(&candidate, at, dst)
        })
        .unwrap();
        assert_eq!(&output[..length], NOTE);
        let unavailable = "support momentanement indisponible";
        assert_eq!(
            read_root_file(LAYOUT, b"ivoire.txt", &mut output, &mut |at, dst| {
                if at == 4 * 4096 + TARGET * 1024 {
                    Err(unavailable)
                } else {
                    read(&candidate, at, dst)
                }
            }),
            Err(unavailable)
        );

        candidate[510] ^= 1;
        assert_eq!(
            read_root_file(LAYOUT, b"ivoire.txt", &mut output, &mut |at, dst| read(
                &candidate, at, dst
            )),
            Err(FIXUP_ERROR)
        );

        let candidate = note_record(6, false);
        assert_eq!(
            read_root_file(LAYOUT, b"ivoire.txt", &mut output, &mut |at, dst| read(
                &candidate, at, dst
            )),
            Err("recherche NTFS limitee au premier segment et a 1024 enregistrements MFT")
        );

        let candidate = note_record(7, true);
        assert_eq!(
            read_root_file(LAYOUT, b"ivoire.txt", &mut output, &mut |at, dst| read(
                &candidate, at, dst
            )),
            Err("donnees NTFS non residentes non prises en charge")
        );
    }
}
