//! Inventaire des en-têtes RAR monovolume (RAR 5.0 format, RARLAB, et
//! technote RAR 3.93 pour la structure historique utilisée par RAR4).

const RAR4: &[u8] = b"Rar!\x1a\x07\x00";
const RAR5: &[u8] = b"Rar!\x1a\x07\x01\x00";
const TRUNCATED: &str = "archive RAR tronquee";
const MALFORMED: &str = "en-tete RAR invalide";
const CHECKSUM: &str = "CRC d'en-tete RAR incorrect";
const ENCRYPTED: &str = "archive RAR chiffree";
const VOLUMES: &str = "archive RAR multivolume non prise en charge";

/// Visite les noms de fichiers et de répertoires, même avec données compressées.
/// Le CRC des en-têtes est vérifié. Les données des fichiers sont sautées.
/// RAR4 présente les noms historiques sous forme d'octets, avec le nom de
/// repli pour les champs qui combinent un nom historique et de l'Unicode.
/// Les archives SFX, chiffrées, multivolume ou sans bloc de fin sont exclues.
/// Le visiteur peut recevoir des noms avant qu'une erreur ultérieure soit détectée.
pub fn list(data: &[u8], visit: &mut impl FnMut(&[u8])) -> Result<(), &'static str> {
    walk(data, &mut |member| visit(member.name))
}

/// Livre le contenu d'un fichier stocké après validation des en-têtes et du CRC.
pub fn read(data: &[u8], name: &[u8], output: &mut impl FnMut(&[u8])) -> Result<(), &'static str> {
    let mut selected = None;
    let mut duplicate = false;
    walk(data, &mut |member| {
        if member.name == name {
            duplicate |= selected.replace(member).is_some();
        }
    })?;
    if duplicate {
        return Err("nom de membre RAR ambigu");
    }
    let member = selected.ok_or("membre RAR introuvable")?;
    if !member.regular {
        return Err("le membre RAR n'est pas un fichier ordinaire");
    }
    if !member.stored {
        return Err("compression du membre RAR non prise en charge");
    }
    if member.unpacked_size != Some(member.data.len() as u64) {
        return Err("taille du membre RAR stocke invalide");
    }
    match member.crc {
        Some(expected) if crc32(member.data) != expected => {
            return Err("CRC des donnees RAR incorrect");
        }
        None if !member.data.is_empty() => return Err("CRC32 du membre RAR absent"),
        _ => {}
    }
    output(member.data);
    Ok(())
}

struct Member<'a> {
    name: &'a [u8],
    data: &'a [u8],
    unpacked_size: Option<u64>,
    crc: Option<u32>,
    regular: bool,
    stored: bool,
}

fn walk<'a>(data: &'a [u8], visit: &mut impl FnMut(Member<'a>)) -> Result<(), &'static str> {
    if let Some(archive) = data.strip_prefix(RAR5) {
        list5(archive, visit)
    } else if let Some(archive) = data.strip_prefix(RAR4) {
        list4(archive, visit)
    } else if RAR5.starts_with(data) || RAR4.starts_with(data) {
        Err(TRUNCATED)
    } else {
        Err("signature RAR non reconnue")
    }
}

fn take<'a>(data: &mut &'a [u8], size: usize) -> Result<&'a [u8], &'static str> {
    let (head, tail) = data.split_at_checked(size).ok_or(TRUNCATED)?;
    *data = tail;
    Ok(head)
}

fn vint(data: &mut &[u8], max_bytes: u32) -> Result<u64, &'static str> {
    let mut result = 0;
    for index in 0..max_bytes {
        let byte = take(data, 1)?[0];
        let low = u64::from(byte & 0x7f);
        if index == 9 && low > 1 {
            return Err(MALFORMED);
        }
        result |= low << (7 * index);
        if byte & 0x80 == 0 {
            return Ok(result);
        }
    }
    Err(MALFORMED)
}

fn size(value: u64) -> Result<usize, &'static str> {
    usize::try_from(value).map_err(|_| TRUNCATED)
}

fn word(data: &[u8]) -> u32 {
    u32::from_le_bytes([data[0], data[1], data[2], data[3]])
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = 0_u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

struct Header5<'a> {
    kind: u64,
    flags: u64,
    data: &'a [u8],
    body: &'a [u8],
    extra: &'a [u8],
}

fn header5<'a>(archive: &mut &'a [u8]) -> Result<Header5<'a>, &'static str> {
    let crc = word(take(archive, 4)?);
    let crc_data = *archive;
    let header_size = size(vint(archive, 3)?)?;
    let mut body = take(archive, header_size)?;
    if crc32(&crc_data[..crc_data.len() - archive.len()]) != crc {
        return Err(CHECKSUM);
    }
    let kind = vint(&mut body, 10)?;
    let flags = vint(&mut body, 10)?;
    if flags & 0x18 != 0 {
        return Err(VOLUMES);
    }
    let extra_size = if flags & 1 != 0 {
        size(vint(&mut body, 10)?)?
    } else {
        0
    };
    let data_size = if flags & 2 != 0 {
        size(vint(&mut body, 10)?)?
    } else {
        0
    };
    let extra_offset = body.len().checked_sub(extra_size).ok_or(MALFORMED)?;
    let (body, extra) = body.split_at(extra_offset);
    let data = take(archive, data_size)?;
    Ok(Header5 {
        kind,
        flags,
        data,
        body,
        extra,
    })
}

fn extra5(mut extra: &[u8], file_or_service: bool) -> Result<bool, &'static str> {
    let mut redirected = false;
    while !extra.is_empty() {
        let length = size(vint(&mut extra, 10)?)?;
        let mut record = take(&mut extra, length)?;
        let kind = vint(&mut record, 10)?;
        if file_or_service && kind == 1 {
            return Err(ENCRYPTED);
        }
        redirected |= file_or_service && kind == 5;
    }
    Ok(redirected)
}

fn file5(header: Header5<'_>) -> Result<Member<'_>, &'static str> {
    let redirected = extra5(header.extra, true)?;
    let mut body = header.body;
    let flags = vint(&mut body, 10)?;
    let unpacked_size = vint(&mut body, 10)?;
    vint(&mut body, 10)?; // Attributs.
    if flags & 2 != 0 {
        take(&mut body, 4)?; // Date de modification.
    }
    let crc = if flags & 4 != 0 {
        Some(word(take(&mut body, 4)?))
    } else {
        None
    };
    let compression = vint(&mut body, 10)?;
    vint(&mut body, 10)?; // Système d'origine.
    let length = size(vint(&mut body, 10)?)?;
    let name = take(&mut body, length)?;
    if !body.is_empty()
        || name.is_empty()
        || name.contains(&0)
        || core::str::from_utf8(name).is_err()
    {
        return Err(MALFORMED);
    }
    Ok(Member {
        name,
        data: header.data,
        unpacked_size: (flags & 8 == 0).then_some(unpacked_size),
        crc,
        regular: flags & 1 == 0 && !redirected,
        stored: compression & 0x0380 == 0,
    })
}

fn list5<'a>(
    mut archive: &'a [u8],
    visit: &mut impl FnMut(Member<'a>),
) -> Result<(), &'static str> {
    let mut main = header5(&mut archive)?;
    if main.kind == 4 {
        return Err(ENCRYPTED);
    }
    if main.kind != 1 || !main.data.is_empty() {
        return Err(MALFORMED);
    }
    let flags = vint(&mut main.body, 10)?;
    if flags & 3 != 0 {
        return Err(VOLUMES);
    }
    if !main.body.is_empty() {
        return Err(MALFORMED);
    }
    extra5(main.extra, false)?;
    loop {
        let mut header = header5(&mut archive)?;
        match header.kind {
            2 => visit(file5(header)?),
            3 => {
                file5(header)?;
            }
            4 => return Err(ENCRYPTED),
            5 => {
                if vint(&mut header.body, 10)? & 1 != 0 {
                    return Err(VOLUMES);
                }
                if !header.data.is_empty() || !header.body.is_empty() || !header.extra.is_empty() {
                    return Err(MALFORMED);
                }
                // Les outils tiers peuvent ajouter des données après le bloc de fin.
                return Ok(());
            }
            1 => return Err(MALFORMED),
            _ if header.flags & 4 != 0 => {
                extra5(header.extra, false)?;
            }
            _ => return Err("type d'en-tete RAR5 non pris en charge"),
        }
    }
}

fn list4<'a>(
    mut archive: &'a [u8],
    visit: &mut impl FnMut(Member<'a>),
) -> Result<(), &'static str> {
    let mut started = false;
    loop {
        let (fixed, _) = archive.split_at_checked(7).ok_or(TRUNCATED)?;
        let crc = u16::from_le_bytes([fixed[0], fixed[1]]);
        let kind = fixed[2];
        let flags = u16::from_le_bytes([fixed[3], fixed[4]]);
        let header_size = usize::from(u16::from_le_bytes([fixed[5], fixed[6]]));
        let header = take(&mut archive, header_size)?;
        if header.len() < 7 || (!started && kind != 0x73) || (started && kind == 0x73) {
            return Err(MALFORMED);
        }
        // Les commentaires intégrés des versions historiques ont un CRC différent.
        if (kind == 0x73 && flags & 2 != 0) || (kind == 0x74 && flags & 8 != 0) {
            return Err("commentaire RAR4 historique non pris en charge");
        }
        if crc32(&header[2..]) as u16 != crc {
            return Err(CHECKSUM);
        }
        match kind {
            0x73 => {
                if header.len() < 13 || flags & 0x8000 != 0 {
                    return Err(MALFORMED);
                }
                if flags & 0x80 != 0 {
                    return Err(ENCRYPTED);
                }
                if flags & 1 != 0 {
                    return Err(VOLUMES);
                }
                started = true;
            }
            0x74 | 0x7a => {
                if flags & 0x404 != 0 {
                    return Err(ENCRYPTED);
                }
                if flags & 3 != 0 {
                    return Err(VOLUMES);
                }
                if flags & 0x8000 == 0 {
                    return Err(MALFORMED);
                }
                let fixed = header.get(..32).ok_or(TRUNCATED)?;
                let name_len = usize::from(u16::from_le_bytes([fixed[26], fixed[27]]));
                let mut rest = &header[32..];
                let mut data_size = u64::from(word(&fixed[7..11]));
                let mut unpacked_size = u64::from(word(&fixed[11..15]));
                if flags & 0x100 != 0 {
                    let big_sizes = take(&mut rest, 8)?;
                    data_size |= u64::from(word(big_sizes)) << 32;
                    unpacked_size |= u64::from(word(&big_sizes[4..8])) << 32;
                }
                let name = take(&mut rest, name_len)?;
                let name = if flags & 0x200 != 0 {
                    // Si le champ est composite, exposer le premier nom sans interpréter le second.
                    match name.iter().position(|&byte| byte == 0) {
                        Some(end) if end + 1 < name.len() => &name[..end],
                        Some(_) => return Err(MALFORMED),
                        None if core::str::from_utf8(name).is_ok() => name,
                        None => return Err(MALFORMED),
                    }
                } else {
                    name
                };
                if name.is_empty() || name.contains(&0) {
                    return Err(MALFORMED);
                }
                let data = take(&mut archive, size(data_size)?)?;
                if kind == 0x74 {
                    let unix_nonregular = fixed[15] == 3 && word(&fixed[28..32]) & 0xf000 != 0x8000;
                    visit(Member {
                        name,
                        data,
                        unpacked_size: Some(unpacked_size),
                        crc: Some(word(&fixed[16..20])),
                        regular: flags & 0xe0 != 0xe0 && !unix_nonregular,
                        stored: fixed[25] == 0x30,
                    });
                }
            }
            0x7b => {
                if flags & 1 != 0 {
                    return Err(VOLUMES);
                }
                let mut body = &header[7..];
                if flags & 2 != 0 {
                    take(&mut body, 4)?;
                }
                if flags & 8 != 0 {
                    take(&mut body, 2)?;
                }
                if flags & 4 != 0 {
                    take(&mut body, 7)?;
                }
                if !body.is_empty() || flags & 0x8000 != 0 {
                    return Err(MALFORMED);
                }
                return Ok(());
            }
            _ if flags & 0x4000 != 0 => {
                if flags & 0x8000 != 0 {
                    let data_size = word(header.get(7..11).ok_or(TRUNCATED)?);
                    take(&mut archive, size(u64::from(data_size))?)?;
                }
            }
            _ => return Err("type d'en-tete RAR4 non pris en charge"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // RAR 6.24: rar a -ma4 -m0 sample4.rar école.txt
    const STORED4: &[u8] = &[
        0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x00, 0xcf, 0x90, 0x73, 0x00, 0x00, 0x0d, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x81, 0xe8, 0x74, 0x20, 0x92, 0x3d, 0x00, 0x09, 0x00, 0x00,
        0x00, 0x09, 0x00, 0x00, 0x00, 0x03, 0x91, 0xc2, 0x6d, 0x29, 0xc5, 0x76, 0x81, 0x5d, 0x14,
        0x30, 0x18, 0x00, 0xa4, 0x81, 0x00, 0x00, 0xc3, 0xa9, 0x63, 0x6f, 0x6c, 0x65, 0x2e, 0x74,
        0x78, 0x74, 0x00, 0x01, 0x00, 0xe9, 0x63, 0x6f, 0x6c, 0x00, 0x65, 0x2e, 0x74, 0x78, 0x00,
        0x74, 0x00, 0xf0, 0x0b, 0x0a, 0x83, 0x49, 0x76, 0x6f, 0x69, 0x72, 0x65, 0x4f, 0x53, 0x0a,
        0xc4, 0x3d, 0x7b, 0x00, 0x40, 0x07, 0x00,
    ];

    // RAR 7.20: rar a -m0 e2e.rar contenu/pays.txt
    const STORED5: &[u8] = &[
        0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x01, 0x00, 0x33, 0x92, 0xb5, 0xe5, 0x0a, 0x01, 0x05,
        0x06, 0x00, 0x05, 0x01, 0x01, 0x80, 0x80, 0x00, 0x3a, 0x76, 0xe8, 0xe8, 0x26, 0x02, 0x02,
        0x89, 0x00, 0x06, 0x89, 0x00, 0xa4, 0x83, 0x02, 0xdb, 0xdf, 0x0e, 0x6b, 0x91, 0xc2, 0x6d,
        0x29, 0x80, 0x00, 0x01, 0x10, 0x63, 0x6f, 0x6e, 0x74, 0x65, 0x6e, 0x75, 0x2f, 0x70, 0x61,
        0x79, 0x73, 0x2e, 0x74, 0x78, 0x74, 0x49, 0x76, 0x6f, 0x69, 0x72, 0x65, 0x4f, 0x53, 0x0a,
        0x1d, 0x77, 0x56, 0x51, 0x03, 0x05, 0x04, 0x00,
    ];

    // RAR 7.20: rar a -m5 compressed-small.rar compressible.txt
    const COMPRESSED5: &[u8] = &[
        0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x01, 0x00, 0xf3, 0xe1, 0x82, 0xeb, 0x0b, 0x01, 0x05,
        0x07, 0x00, 0x06, 0x01, 0x01, 0x80, 0x80, 0x80, 0x00, 0xfd, 0x1f, 0xca, 0x50, 0x26, 0x02,
        0x02, 0x9d, 0x00, 0x06, 0x80, 0x09, 0xa4, 0x83, 0x02, 0xe9, 0xdf, 0x0e, 0x6b, 0x6c, 0xe0,
        0x1a, 0x4a, 0x80, 0x05, 0x01, 0x10, 0x63, 0x6f, 0x6d, 0x70, 0x72, 0x65, 0x73, 0x73, 0x69,
        0x62, 0x6c, 0x65, 0x2e, 0x74, 0x78, 0x74, 0xc5, 0x85, 0x1a, 0x44, 0x02, 0x3f, 0xb2, 0x27,
        0xe9, 0x9e, 0x56, 0x46, 0x83, 0x08, 0x14, 0x77, 0x08, 0x2f, 0xf1, 0xe1, 0x9e, 0xaf, 0xb5,
        0x6c, 0x45, 0x8e, 0xfc, 0xae, 0xb0, 0x1d, 0x77, 0x56, 0x51, 0x03, 0x05, 0x04, 0x00,
    ];

    #[test]
    fn archives_reelles_stockees() {
        for (archive, expected) in [(STORED4, "école.txt"), (STORED5, "contenu/pays.txt")] {
            let mut count = 0;
            list(archive, &mut |name| {
                assert_eq!(name, expected.as_bytes());
                count += 1;
            })
            .unwrap();
            assert_eq!(count, 1);
            read(archive, expected.as_bytes(), &mut |data| {
                assert_eq!(data, b"IvoireOS\n")
            })
            .unwrap();
            assert_eq!(
                read(archive, b"absent.txt", &mut |_| panic!()),
                Err("membre RAR introuvable")
            );
        }
    }

    #[test]
    fn troncature_a_chaque_position() {
        for (archive, name) in [(STORED4, "école.txt"), (STORED5, "contenu/pays.txt")] {
            for length in 0..archive.len() {
                assert!(list(&archive[..length], &mut |_| {}).is_err(), "{length}");
                assert!(read(&archive[..length], name.as_bytes(), &mut |_| panic!()).is_err());
            }
        }
    }

    #[test]
    fn crc_distingue_en_tetes_et_contenu() {
        let mut data = STORED5.to_vec();
        data[RAR5.len() + 7] ^= 1;
        assert_eq!(list(&data, &mut |_| panic!()), Err(CHECKSUM));

        data.copy_from_slice(STORED5);
        let payload = data
            .windows(9)
            .position(|chunk| chunk == b"IvoireOS\n")
            .unwrap();
        data[payload] ^= 1;
        assert_eq!(list(&data, &mut |_| {}), Ok(()));
        assert_eq!(
            read(&data, b"contenu/pays.txt", &mut |_| panic!()),
            Err("CRC des donnees RAR incorrect")
        );
    }

    #[test]
    fn inventorie_un_membre_compresse() {
        let mut count = 0;
        list(COMPRESSED5, &mut |name| {
            assert_eq!(name, b"compressible.txt");
            count += 1;
        })
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(
            read(COMPRESSED5, b"compressible.txt", &mut |_| panic!()),
            Err("compression du membre RAR non prise en charge")
        );
    }

    #[test]
    fn rejet_chiffrement_et_multivolume() {
        let mut encrypted_archive = RAR5.to_vec();
        let header = [5, 4, 0, 0, 0, 0];
        encrypted_archive.extend(crc32(&header).to_le_bytes());
        encrypted_archive.extend(header);
        assert_eq!(list(&encrypted_archive, &mut |_| panic!()), Err(ENCRYPTED));

        let mut archive = STORED4.to_vec();
        let main = &mut archive[RAR4.len()..RAR4.len() + 13];
        for (flags, expected) in [(0x80, ENCRYPTED), (1, VOLUMES)] {
            main[3] = flags;
            let crc = crc32(&main[2..]) as u16;
            main[..2].copy_from_slice(&crc.to_le_bytes());
            // Le corps restant est un emprunt distinct pour le prochain tour.
            assert_eq!(
                list(&[RAR4, main].concat(), &mut |_| panic!()),
                Err(expected)
            );
        }
    }

    #[test]
    fn taille_variable_bornee() {
        let mut max = &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1][..];
        assert_eq!(vint(&mut max, 10), Ok(u64::MAX));
        let mut overflow = &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 2][..];
        assert_eq!(vint(&mut overflow, 10), Err(MALFORMED));
        let mut header_size = &[0x80, 0x80, 0x80, 0][..];
        assert_eq!(vint(&mut header_size, 3), Err(MALFORMED));
    }
}
