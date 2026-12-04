//! Lecture d’archives tar compressées en gzip, sans allocation.
use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{
    DecompressorOxide, decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
};

const BLOCK: usize = 512;
const GZIP: &str = "flux gzip invalide ou tronque";
const GZIP_CRC: &str = "integrite gzip invalide";
const LIMIT: &str = "archive decompressee trop grande";
const TAR: &str = "archive tar invalide ou tronquee";
const TAR_SUM: &str = "somme de controle tar invalide";
const FORMAT: &str = "extension tar non prise en charge";

/// Valide l’archive entière avant d’émettre les noms.
pub fn list(
    data: &[u8],
    scratch: &mut [u8],
    visit: &mut impl FnMut(&[u8]),
) -> Result<(), &'static str> {
    let archive = inflate_gzip(data, scratch)?;
    walk(archive, |_, _, _| {})?;
    walk(archive, |name, _, _| visit(name))
}

/// Lit la dernière entrée du nom demandé, après validation complète de l’archive.
pub fn read(
    data: &[u8],
    scratch: &mut [u8],
    name: &[u8],
    output: &mut impl FnMut(&[u8]),
) -> Result<(), &'static str> {
    let archive = inflate_gzip(data, scratch)?;
    let mut found = None;
    walk(archive, |entry, kind, bytes| {
        if entry == name {
            found = Some((kind, bytes));
        }
    })?;
    let (kind, bytes) = found.ok_or("membre absent de l'archive tar")?;
    if !matches!(kind, 0 | b'0' | b'7') {
        return Err("le membre tar n'est pas un fichier regulier");
    }
    output(bytes);
    Ok(())
}

pub(super) fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

fn gzip_header(data: &[u8]) -> Result<&[u8], &'static str> {
    let (fixed, mut body) = data.split_at_checked(10).ok_or(GZIP)?;
    let flags = fixed[3];
    if fixed[..3] != [0x1f, 0x8b, 8] || flags & 0xe0 != 0 {
        return Err(GZIP);
    }
    if flags & 4 != 0 {
        let (length, rest) = body.split_first_chunk::<2>().ok_or(GZIP)?;
        body = rest
            .get(usize::from(u16::from_le_bytes(*length))..)
            .ok_or(GZIP)?;
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            let end = body.iter().position(|&byte| byte == 0).ok_or(GZIP)?;
            body = &body[end + 1..];
        }
    }
    if flags & 2 != 0 {
        let (checksum, rest) = body.split_first_chunk::<2>().ok_or(GZIP)?;
        if crc32(&data[..data.len() - body.len()]) as u16 != u16::from_le_bytes(*checksum) {
            return Err(GZIP_CRC);
        }
        body = rest;
    }
    Ok(body)
}

fn inflate_gzip<'a>(mut data: &[u8], scratch: &'a mut [u8]) -> Result<&'a [u8], &'static str> {
    if data.is_empty() {
        return Err(GZIP);
    }
    let mut filled = 0;
    let mut state = DecompressorOxide::new();
    while !data.is_empty() {
        let body = gzip_header(data)?;
        let (status, consumed, written) = decompress(
            &mut state,
            body,
            &mut scratch[filled..],
            0,
            TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
        );
        match status {
            TINFLStatus::Done => {}
            TINFLStatus::HasMoreOutput => return Err(LIMIT),
            _ => return Err(GZIP),
        }
        let (checksum, rest) = body[consumed..].split_first_chunk::<4>().ok_or(GZIP)?;
        let (length, rest) = rest.split_first_chunk::<4>().ok_or(GZIP)?;
        if written as u32 != u32::from_le_bytes(*length)
            || crc32(&scratch[filled..filled + written]) != u32::from_le_bytes(*checksum)
        {
            return Err(GZIP_CRC);
        }
        filled += written;
        data = rest;
        // bsdtar peut compléter le dernier bloc gzip par des zéros.
        if data.first() == Some(&0) && data.iter().all(|&byte| byte == 0) {
            break;
        }
        state.init();
    }
    Ok(&scratch[..filled])
}

fn digits(bytes: &[u8], base: usize) -> Option<usize> {
    if bytes.is_empty() {
        return None;
    }
    bytes.iter().try_fold(0usize, |value, &byte| {
        let digit = usize::from(byte.checked_sub(b'0')?);
        if digit >= base {
            return None;
        }
        value.checked_mul(base)?.checked_add(digit)
    })
}

fn octal(mut field: &[u8]) -> Option<usize> {
    while let Some(rest) = field.strip_prefix(b" ") {
        field = rest;
    }
    let end = field
        .iter()
        .position(|&byte| byte == 0 || byte == b' ')
        .unwrap_or(field.len());
    let (value, padding) = field.split_at(end);
    if padding.iter().any(|&byte| byte != 0 && byte != b' ') {
        return None;
    }
    digits(value, 8)
}

fn tar_size(field: &[u8]) -> Option<usize> {
    if field[0] & 0x80 == 0 {
        return octal(field);
    }
    // Codage binaire GNU. Les tailles négatives ne décrivent aucun membre.
    if field[0] & 0x40 != 0 {
        return None;
    }
    field[1..]
        .iter()
        .try_fold(usize::from(field[0] & 0x7f), |value, &byte| {
            value.checked_mul(256)?.checked_add(usize::from(byte))
        })
}

#[derive(Default)]
struct Pax<'a> {
    path: Option<&'a [u8]>,
    size: Option<usize>,
}

fn pax_records(mut data: &[u8]) -> Result<Pax<'_>, &'static str> {
    let mut pax = Pax::default();
    while !data.is_empty() {
        let separator = data.iter().position(|&byte| byte == b' ').ok_or(TAR)?;
        let length = digits(&data[..separator], 10).ok_or(TAR)?;
        let (record, rest) = data.split_at_checked(length).ok_or(TAR)?;
        let pair = record
            .get(separator + 1..)
            .and_then(|record| record.strip_suffix(b"\n"))
            .ok_or(TAR)?;
        let equals = pair
            .iter()
            .position(|&byte| byte == b'=')
            .filter(|&i| i > 0)
            .ok_or(TAR)?;
        let value = &pair[equals + 1..];
        match &pair[..equals] {
            b"path" => pax.path = (!value.is_empty()).then_some(value),
            b"size" => {
                pax.size = if value.is_empty() {
                    None
                } else {
                    Some(digits(value, 10).ok_or(TAR)?)
                }
            }
            key if key.starts_with(b"GNU.sparse") || key == b"SCHILY.realsize" => {
                return Err(FORMAT);
            }
            _ => {}
        }
        data = rest;
    }
    Ok(pax)
}

fn nul_field(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len())]
}

fn walk<'a>(
    mut archive: &'a [u8],
    mut visit: impl FnMut(&[u8], u8, &'a [u8]),
) -> Result<(), &'static str> {
    let mut pax = Pax::default();
    let mut long_path = None;
    let mut pending = false;
    loop {
        let (header, tail) = archive.split_first_chunk::<BLOCK>().ok_or(TAR)?;
        if header.iter().all(|&byte| byte == 0) {
            if pending
                || tail.len() < BLOCK
                || tail.len() % BLOCK != 0
                || tail.iter().any(|&byte| byte != 0)
            {
                return Err(TAR);
            }
            return Ok(());
        }
        let sum = header[..148]
            .iter()
            .chain(&header[156..])
            .map(|&byte| usize::from(byte))
            .sum::<usize>()
            + 8 * usize::from(b' ');
        if octal(&header[148..156]) != Some(sum) {
            return Err(TAR_SUM);
        }

        let kind = header[156];
        let extension = matches!(kind, b'x' | b'g' | b'L' | b'K');
        let declared = tar_size(&header[124..136]).ok_or(TAR)?;
        let length = if extension {
            declared
        } else {
            pax.size.unwrap_or(declared)
        };
        let bytes = tail.get(..length).ok_or(TAR)?;
        archive = tail
            .get(length.checked_add(BLOCK - 1).ok_or(TAR)? & !(BLOCK - 1)..)
            .ok_or(TAR)?;
        match kind {
            b'x' => pax = pax_records(bytes)?,
            b'g' => {
                let global = pax_records(bytes)?;
                if global.path.is_some() || global.size.is_some() {
                    return Err(FORMAT);
                }
                continue;
            }
            b'L' => {
                let value = bytes.strip_suffix(b"\0").ok_or(TAR)?;
                if value.is_empty() || value.contains(&0) {
                    return Err(TAR);
                }
                long_path = Some(value);
            }
            b'K' => {} // Le nom de la cible n'intervient pas dans list/read.
            0 | b'0'..=b'7' => {
                let name = nul_field(&header[..100]);
                let prefix = match &header[257..265] {
                    b"ustar\x0000" => nul_field(&header[345..500]),
                    b"ustar  \0" | b"\0\0\0\0\0\0\0\0" => b"",
                    _ => return Err(FORMAT),
                };
                let mut full_path = [0; 256];
                let path = if let Some(path) = pax.path.or(long_path) {
                    path
                } else if !prefix.is_empty() && !name.is_empty() {
                    full_path[..prefix.len()].copy_from_slice(prefix);
                    full_path[prefix.len()] = b'/';
                    let start = prefix.len() + 1;
                    full_path[start..start + name.len()].copy_from_slice(name);
                    &full_path[..start + name.len()]
                } else {
                    name
                };
                if path.is_empty() || path.contains(&0) {
                    return Err(TAR);
                }
                visit(path, kind, bytes);
                pax = Pax::default();
                long_path = None;
            }
            _ => return Err(FORMAT),
        }
        pending = extension;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        format, fs,
        io::Write,
        path::Path,
        process::{Command, Stdio},
        string::ToString,
        vec,
        vec::Vec,
    };

    fn scratch() -> Vec<u8> {
        vec![0; 128 * 1024]
    }

    fn make_archive(format: &str, filename: &str) -> Vec<u8> {
        let temp = Command::new("mktemp").args(["-d"]).output().unwrap();
        assert!(temp.status.success());
        let path = Path::new(std::str::from_utf8(&temp.stdout).unwrap().trim());
        fs::create_dir(path.join("doc")).unwrap();
        fs::write(path.join("doc").join(filename), b"ivoire\0os").unwrap();
        let archive = |format| {
            Command::new("tar")
                .env("COPYFILE_DISABLE", "1")
                .args(["--format", format, "-czf", "-", "-C"])
                .arg(path)
                .arg("doc")
                .output()
                .unwrap()
        };
        let mut output = archive(format);
        if format == "gnu" && !output.status.success() {
            output = archive("gnutar");
        }
        fs::remove_dir_all(path).unwrap();
        assert!(output.status.success(), "{:?}", output);
        output.stdout
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut child = Command::new("gzip")
            .args(["-n", "-c"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(data).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        output.stdout
    }

    #[test]
    fn lists_and_reads_real_ustar_pax_and_gnu_archives() {
        for (format, filename) in [
            ("ustar", "note.txt".to_string()),
            ("pax", "a".repeat(120)),
            ("gnu", "b".repeat(120)),
        ] {
            let data = make_archive(format, &filename);
            let name = format!("doc/{filename}");
            let mut names = Vec::new();
            assert_eq!(
                list(&data, &mut scratch(), &mut |name| names.push(name.to_vec())),
                Ok(())
            );
            assert_eq!(names, [b"doc/".to_vec(), name.as_bytes().to_vec()]);
            let mut result = Vec::new();
            assert_eq!(
                read(&data, &mut scratch(), name.as_bytes(), &mut |bytes| result
                    .extend_from_slice(bytes)),
                Ok(())
            );
            assert_eq!(result, b"ivoire\0os");
            assert!(read(&data, &mut scratch(), b"introuvable", &mut |_| panic!()).is_err());
            assert!(read(&data, &mut scratch(), b"doc/", &mut |_| panic!()).is_err());
        }
    }

    #[test]
    fn gzip_limits_and_checksums_precede_any_output() {
        let compressed = make_archive("ustar", "note.txt");
        let valid = gzip(inflate_gzip(&compressed, &mut scratch()).unwrap());
        assert_eq!(list(&valid, &mut [0; 512], &mut |_| panic!()), Err(LIMIT));
        for offset in [8, 4] {
            let mut damaged = valid.clone();
            damaged[valid.len() - offset] ^= 1;
            assert_eq!(
                list(&damaged, &mut scratch(), &mut |_| panic!()),
                Err(GZIP_CRC)
            );
            assert_eq!(
                read(&damaged, &mut scratch(), b"doc/note.txt", &mut |_| panic!()),
                Err(GZIP_CRC)
            );
        }
        for length in [0, 7, valid.len() - 1] {
            assert!(list(&valid[..length], &mut scratch(), &mut |_| panic!()).is_err());
        }
    }

    #[test]
    fn validates_tar_tail_even_after_the_requested_member() {
        let compressed = make_archive("ustar", "note.txt");
        let mut buffer = scratch();
        let archive = inflate_gzip(&compressed, &mut buffer).unwrap();
        let mut broken = archive.to_vec();
        broken[3 * BLOCK] = 1;
        let damaged = gzip(&broken);
        assert!(read(&damaged, &mut scratch(), b"doc/note.txt", &mut |_| panic!()).is_err());
        assert!(list(&damaged, &mut scratch(), &mut |_| panic!()).is_err());

        let first = gzip(&archive[..750]);
        let second = gzip(&archive[750..]);
        assert_eq!(
            list(&[first, second].concat(), &mut scratch(), &mut |_| {}),
            Ok(())
        );
    }
}
