//! Narrow ivlib v1 ELF profile: one immutable PIC page, named C function exports.
//! ELF metadata is inspected as file bytes and is never executable or mapped into EL0.
use alloc::vec::Vec;

pub const MAX_FILE: usize = 64 * 1024;
pub const MAX_NAME: usize = 63;
const MAX_EXPORTS: usize = 32;
const PAGE: u64 = 4096;

pub struct Export {
    name: [u8; MAX_NAME],
    len: u8,
    offset: u16,
}
pub struct Exports(Vec<Export>);
impl Exports {
    pub fn find(&self, name: &[u8]) -> Option<u64> {
        self.0
            .iter()
            .find(|entry| &entry.name[..usize::from(entry.len)] == name)
            .map(|entry| u64::from(entry.offset))
    }
}
pub struct Library<'a> {
    pub code: &'a [u8],
    pub exports: Exports,
}

fn short(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}
fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}
fn wide(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}
fn chunk(bytes: &[u8], start: u64, count: u64) -> Option<&[u8]> {
    bytes.get(usize::try_from(start).ok()?..usize::try_from(start.checked_add(count)?).ok()?)
}
fn section<'a>(data: &'a [u8], h: &[u8]) -> Option<&'a [u8]> {
    chunk(data, wide(h, 24)?, wide(h, 32)?)
}

pub fn parse(data: &[u8]) -> Option<Library<'_>> {
    if data.len() > MAX_FILE
        || !data.starts_with(b"\x7fELF\x02\x01\x01\x00")
        || short(data, 16)? != 3
        || short(data, 18)? != 183
        || word(data, 20)? != 1
        || wide(data, 24)? != 0
        || wide(data, 32)? != 64
        || short(data, 52)? != 64
        || short(data, 54)? != 56
        || short(data, 56)? != 2
        || short(data, 58)? != 64
    {
        return None;
    }
    let ph = chunk(data, 64, 112)?;
    let (load, metadata) = ph.split_at(56);
    let size = wide(load, 32)?;
    if word(load, 0)? != 1
        || word(load, 4)? != 5
        || wide(load, 8)? != PAGE
        || wide(load, 16)? != PAGE
        || size == 0
        || size > PAGE
        || wide(load, 40)? != size
        || wide(load, 48)? != PAGE
        || word(metadata, 0)? != 0
        || word(metadata, 4)? != 4
    {
        return None;
    }
    let code = chunk(data, PAGE, size)?;
    let metadata_at = wide(metadata, 8)?;
    let metadata_end = metadata_at.checked_add(wide(metadata, 32)?)?;
    if metadata_at < PAGE + size || metadata_end > data.len() as u64 {
        return None;
    }
    let count = u64::from(short(data, 60)?);
    if !(4..=32).contains(&count) {
        return None;
    }
    let table = chunk(data, wide(data, 40)?, count * 64)?;
    let mut text_index = None;
    let mut symbols = None;
    for (index, h) in table.chunks_exact(64).enumerate() {
        let kind = word(h, 4)?;
        let flags = wide(h, 8)?;
        if flags & 0x400 != 0 || matches!(kind, 4 | 9 | 19) {
            return None;
        } // TLS, RELA, REL, RELR
        if flags & 2 == 0 {
            continue;
        }
        if kind == 1 && flags == 6 {
            if text_index.replace(index).is_some()
                || wide(h, 16)? != PAGE
                || wide(h, 24)? != PAGE
                || wide(h, 32)? != size
            {
                return None;
            }
            continue;
        }
        let start = wide(h, 24)?;
        if start < metadata_at || start.checked_add(wide(h, 32)?)? > metadata_end {
            return None;
        }
        match kind {
            11 if flags == 2 && wide(h, 56)? == 24 && symbols.is_none() => symbols = Some(h),
            3 | 5 | 0x6fff_fff6 | 0x6fff_fffd | 0x6fff_ffff if flags == 2 => (),
            6 if flags == 3 => {
                let entries = section(data, h)?;
                if !entries.len().is_multiple_of(16) {
                    return None;
                }
                for tag in entries.chunks_exact(16) {
                    // Only descriptive tags produced by the SDK/linker. No imports or relocations.
                    if !matches!(
                        wide(tag, 0)?,
                        0 | 4
                            | 5
                            | 6
                            | 10
                            | 11
                            | 14
                            | 16
                            | 30
                            | 0x6fff_fef5
                            | 0x6fff_fff0
                            | 0x6fff_fffc
                            | 0x6fff_fffd
                    ) {
                        return None;
                    }
                }
            }
            _ => return None,
        }
    }
    let text_index = text_index?;
    let h = symbols?;
    let strings_h = table.chunks_exact(64).nth(word(h, 40)? as usize)?;
    if word(strings_h, 4)? != 3 || wide(strings_h, 8)? != 2 {
        return None;
    }
    let strings = section(data, strings_h)?;
    let symbols = section(data, h)?;
    if !symbols.len().is_multiple_of(24)
        || symbols.len() > 24 * (MAX_EXPORTS + 1)
        || symbols.get(..24)? != [0u8; 24]
    {
        return None;
    }
    let mut exports = Exports(Vec::new());
    exports.0.try_reserve_exact(symbols.len() / 24 - 1).ok()?;
    for sym in symbols[24..].chunks_exact(24) {
        if sym[4] != 0x12 || sym[5] != 0 || usize::from(short(sym, 6)?) != text_index {
            return None;
        }
        let tail = strings.get(word(sym, 0)? as usize..)?;
        let n = tail.iter().take(MAX_NAME + 1).position(|b| *b == 0)?;
        let name = &tail[..n];
        if !name.starts_with(b"ivlib_")
            || !name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
            || exports.find(name).is_some()
        {
            return None;
        }
        let offset = wide(sym, 8)?.checked_sub(PAGE)?;
        let length = wide(sym, 16)?;
        if offset % 4 != 0 || length == 0 || offset.checked_add(length)? > size {
            return None;
        }
        let mut entry = Export {
            name: [0; MAX_NAME],
            len: n as u8,
            offset: offset as u16,
        };
        entry.name[..n].copy_from_slice(name);
        exports.0.push(entry);
    }
    exports.find(b"ivlib_abi_version")?;
    Some(Library { code, exports })
}
