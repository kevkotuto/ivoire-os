//! Inspection des exécutables, lecture des archives et images de volume depuis un processus isolé.
#![no_std]
#![no_main]
#[path = "../formats/application.rs"]
mod application;
#[path = "../formats/rar.rs"]
mod rar;
#[path = "../formats/targz.rs"]
mod targz;
#[path = "../formats/volume.rs"]
mod volume;
#[path = "../formats/zip.rs"]
mod zip;
#[path = "../formats_i18n.rs"]
mod formats_i18n;

use core::fmt::{self, Write};
use libivoire::locale::{Language, language};
use libivoire::{argv, cap_close, complain, exit, fstat, open, open_node, pread, stdio, write_all};

const INPUT_LIMIT: usize = 64 * 1024;
const OUTPUT_LIMIT: usize = 128 * 1024;
static mut INPUT: [u8; INPUT_LIMIT] = [0; INPUT_LIMIT];
static mut WORK: [u8; OUTPUT_LIMIT] = [0; OUTPUT_LIMIT];

fn emit(bytes: &[u8]) {
    if !write_all(stdio::STDOUT, bytes) {
        exit(1);
    }
}
struct Console;
impl Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        emit(text.as_bytes());
        Ok(())
    }
}

fn display_name(name: &[u8]) {
    // Escape terminal controls and non-ASCII bytes. Read emits the exact original bytes.
    let mut remaining = name;
    while !remaining.is_empty() {
        let safe = remaining
            .iter()
            .take_while(|&&b| (b' '..=b'~').contains(&b) && b != b'\\')
            .count();
        emit(&remaining[..safe]);
        let Some((&byte, tail)) = remaining[safe..].split_first() else {
            break;
        };
        if byte == b'\\' {
            emit(b"\\\\");
        } else {
            let _ = write!(Console, "\\x{byte:02x}");
        }
        remaining = tail;
    }
    emit(b"\n");
}

fn exact(fd: u64, mut at: u64, mut buf: &mut [u8]) -> Result<(), &'static str> {
    while !buf.is_empty() {
        let n = pread(fd, buf, at);
        let count = match n {
            -5 => return Err("erreur d'E/S pendant la lecture"), // EIO
            -19 => return Err("support indisponible pendant la lecture"), // ENODEV
            0 => return Err("lecture incomplete : fin inattendue du support"),
            n if n < 0 => return Err("lecture refusee par le noyau"),
            n if n as u64 > buf.len() as u64 => return Err("taille de lecture invalide"),
            n => n as usize,
        };
        at = at
            .checked_add(count as u64)
            .ok_or("position de lecture invalide")?;
        buf = &mut buf[count..];
    }
    Ok(())
}

fn inspect(fd: u64, size: u64, disk: bool, member: Option<&[u8]>, locale: Language) -> Result<(), &'static str> {
    // _start calls inspect once; this single-threaded user process owns both BSS buffers.
    let (input, work) = unsafe { (&mut *(&raw mut INPUT), &mut *(&raw mut WORK)) };
    if disk {
        let n = size.min(4096) as usize;
        exact(fd, 0, &mut input[..n])?;
        let layout = volume::inspect(&input[..n], size)?;
        if let Some(name) = member {
            let n = volume::read_root_file(&layout, name, work, |at, dst| exact(fd, at, dst))?;
            // Le tampon peut contenir un préfixe après un échec. Seule une lecture intégrale est émise.
            emit(&work[..n]);
        } else {
            let (sectors, bytes_per_sector, sectors_per_cluster) = match locale {
                Language::French => ("secteurs", "octets/secteur", "secteurs/cluster"),
                Language::English => ("sectors", "bytes/sector", "sectors/cluster"),
            };
            let _ = writeln!(Console, "{} | {} {sectors} | {} {bytes_per_sector} | {} {sectors_per_cluster}",
                layout.kind.label(), layout.total_sectors, layout.bytes_per_sector, layout.sectors_per_cluster);
        }
        return Ok(());
    }
    let len = usize::try_from(size)
        .ok()
        .filter(|&n| n <= input.len())
        .ok_or("fichier superieur a 64 Kio")?;
    let bytes = &mut input[..len];
    exact(fd, 0, bytes)?;
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        match member {
            Some(n) => zip::read(bytes, work, n, &mut emit),
            None => zip::list(bytes, &mut display_name),
        }
    } else if bytes.starts_with(b"Rar!\x1a\x07") {
        match member {
            Some(n) => rar::read(bytes, n, &mut emit),
            None => {
                rar::list(bytes, &mut |_| {})?;
                rar::list(bytes, &mut display_name)
            }
        }
    } else if bytes.starts_with(b"\x1f\x8b") {
        match member {
            Some(n) => targz::read(bytes, work, n, &mut emit),
            None => targz::list(bytes, work, &mut display_name),
        }
    } else if member.is_some() {
        Err("format sans lecteur de membres")
    } else {
        let format = application::inspect(bytes)?;
        emit(formats_i18n::translated(locale, format).as_bytes());
        emit(b"\n");
        Ok(())
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let locale = language();
    let mut block = [0; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let first = words.next();
    let disk = first == Some(b"--volume");
    let path = if disk { words.next() } else { first };
    let member = words.next();
    let Some(path) = path.filter(|_| words.next().is_none()) else {
        let usage = match locale {
            Language::French => "usage : lire [--volume] fichier [membre] ou lire --volume @volume [membre]",
            Language::English => "usage: lire [--volume] file [member] or lire --volume @volume [member]",
        };
        complain(b"lire", usage.as_bytes());
        exit(2);
    };
    let lab = disk && path == b"@volume";
    let fd = if lab { stdio::VOLUME as i64 } else { open_node(path, open::READ) };
    if fd < 0 {
        complain(path, libivoire::error_text(fd));
        exit(1);
    }
    let mut stat = [0u64; 3];
    let expected_kind = if lab { libivoire::VOLUME_KIND } else { 1 };
    let result = if fstat(fd as u64, &mut stat) != 0 || stat[0] != expected_kind {
        Err(if lab { "volume de laboratoire indisponible" } else { "fichier attendu" })
    } else {
        inspect(fd as u64, stat[1], disk, member, locale)
    };
    cap_close(fd as u64);
    if let Err(msg) = result {
        complain(path, formats_i18n::translated(locale, msg).as_bytes());
        exit(1);
    }
    exit(0)
}
