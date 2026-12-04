//! ZIP mono-volume classique. Les noms sont lus dans le répertoire central.
//! L'accès à un membre vérifie également son en-tête local, sa taille et son CRC.
use miniz_oxide::inflate::{
    TINFLStatus,
    core::{
        DecompressorOxide, decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    },
};

const BAD: &str = "archive ZIP invalide ou tronquee";
fn u16le(d: &[u8], at: usize) -> Result<usize, &'static str> {
    Ok(u16::from_le_bytes(*d.get(at..).and_then(|s| s.first_chunk()).ok_or(BAD)?) as usize)
}
fn u32le(d: &[u8], at: usize) -> Result<u32, &'static str> {
    Ok(u32::from_le_bytes(
        *d.get(at..).and_then(|s| s.first_chunk()).ok_or(BAD)?,
    ))
}

struct Entry<'a> {
    name: &'a [u8],
    bytes: &'a [u8],
    size: usize,
    method: usize,
    crc: u32,
    unix_kind: usize,
}

fn walk<'a>(
    data: &'a [u8],
    mut visit: impl FnMut(Entry<'a>) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let last = data.len().checked_sub(22).ok_or(BAD)?;
    let end = (last.saturating_sub(65535)..=last)
        .rev()
        .find(|&i| data[i..].starts_with(b"PK\x05\x06") && u16le(data, i + 20) == Ok(last - i))
        .ok_or(BAD)?;
    let trailer = &data[end..];
    let count = u16le(trailer, 10)?;
    if u32le(trailer, 4)? != 0 || u16le(trailer, 8)? != count {
        return Err("ZIP multivolume non pris en charge");
    }
    let start = u32le(trailer, 16)? as usize;
    let mut central = data.get(start..end).ok_or(BAD)?;
    if central.len() != u32le(trailer, 12)? as usize {
        return Err(BAD);
    }
    for _ in 0..count {
        if !central.starts_with(b"PK\x01\x02") || u16le(central, 34)? != 0 {
            return Err(BAD);
        }
        let flags = u16le(central, 8)?;
        if flags & !0x80e != 0 {
            return Err("options ZIP non prises en charge (dont chiffrement)");
        }
        let method = u16le(central, 10)?;
        let crc = u32le(central, 16)?;
        let packed = u32le(central, 20)? as usize;
        let size = u32le(central, 24)? as usize;
        let n = u16le(central, 28)?;
        let name = central
            .get(46..46 + n)
            .filter(|n| !n.is_empty())
            .ok_or(BAD)?;
        let local = data.get((u32le(central, 42)? as usize)..start).ok_or(BAD)?;
        if !local.starts_with(b"PK\x03\x04")
            || u16le(local, 6)? != flags
            || u16le(local, 8)? != method
            || u16le(local, 26)? != n
            || local.get(30..30 + n) != Some(name)
        {
            return Err(BAD);
        }
        if flags & 8 == 0
            && (u32le(local, 14)? != crc
                || u32le(local, 18)? as usize != packed
                || u32le(local, 22)? as usize != size)
        {
            return Err(BAD);
        }
        let body = local.get(30 + n + u16le(local, 28)?..).ok_or(BAD)?;
        let bytes = body.get(..packed).ok_or(BAD)?;
        visit(Entry {
            name,
            bytes,
            size,
            method,
            crc,
            unix_kind: if central[5] == 3 {
                (u32le(central, 38)? >> 28) as usize
            } else {
                0
            },
        })?;
        central = central
            .get(46 + n + u16le(central, 30)? + u16le(central, 32)?..)
            .ok_or(BAD)?;
    }
    if central.is_empty() { Ok(()) } else { Err(BAD) }
}

pub fn list(data: &[u8], visit: &mut impl FnMut(&[u8])) -> Result<(), &'static str> {
    walk(data, |_| Ok(()))?;
    walk(data, |entry| {
        visit(entry.name);
        Ok(())
    })
}

pub fn read(
    data: &[u8],
    scratch: &mut [u8],
    name: &[u8],
    output: &mut impl FnMut(&[u8]),
) -> Result<(), &'static str> {
    let mut found = None;
    let mut duplicate = false;
    walk(data, |entry| {
        if entry.name == name {
            duplicate |= found.replace(entry).is_some();
        }
        Ok(())
    })?;
    if duplicate {
        return Err("nom ZIP ambigu");
    }
    let entry = found.ok_or("membre ZIP absent")?;
    if name.ends_with(b"/") {
        return Err("le membre ZIP est un repertoire");
    }
    output(decode(&entry, scratch)?);
    Ok(())
}

fn decode<'a>(entry: &Entry<'a>, scratch: &'a mut [u8]) -> Result<&'a [u8], &'static str> {
    let decoded = match entry.method {
        0 => entry.bytes,
        8 => {
            let dst = scratch
                .get_mut(..entry.size)
                .ok_or("membre ZIP trop grand")?;
            let mut state = DecompressorOxide::new();
            let (status, consumed, written) = decompress(
                &mut state,
                entry.bytes,
                dst,
                0,
                TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
            );
            if status != TINFLStatus::Done || consumed != entry.bytes.len() || written != dst.len()
            {
                return Err(BAD);
            }
            dst
        }
        _ => return Err("compression ZIP non prise en charge"),
    };
    if decoded.len() != entry.size || super::targz::crc32(decoded) != entry.crc {
        return Err("integrite ZIP invalide");
    }
    Ok(decoded)
}

/// Walk ordinary files and directories. Reject links/devices before creating an output.
#[allow(dead_code)]
pub fn extract<'a>(
    data: &'a [u8],
    scratch: &mut [u8],
    mut save: impl FnMut(&'a [u8], bool, &[u8]) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    walk(data, |entry| {
        let directory = entry.name.ends_with(b"/");
        if entry.unix_kind != 0 && entry.unix_kind != if directory { 4 } else { 8 } {
            return Err("type de membre ZIP non pris en charge");
        }
        let name = entry.name.strip_suffix(b"/").unwrap_or(entry.name);
        if !safe_name(name) || (directory && entry.size != 0) {
            return Err("chemin ZIP invalide");
        }
        save(name, directory, decode(&entry, scratch)?)
    })
}

pub fn safe_name(name: &[u8]) -> bool {
    name.len() <= 255
        && !name
            .iter()
            .any(|&b| b < 32 || b == 127 || b == b'\\' || b == b':')
        && name
            .split(|&b| b == b'/')
            .all(|part| !part.is_empty() && part.len() <= 63 && part != b"." && part != b"..")
}
