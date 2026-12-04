//! Export borné vers le support sélectionné, avec confirmation après relecture.
#![no_std]
#![no_main]

#[path = "../formats/ntfs_export.rs"]
mod ntfs_export;
#[path = "../formats/volume.rs"]
mod volume;
#[path = "../formats/volume_export.rs"]
mod volume_export;
#[path = "../formats_i18n.rs"]
mod formats_i18n;

use libivoire::locale::{Language, language};
use libivoire::{
    SYS_VOLUME_EXPORT, argv, cap_close, complain, exit, fstat, fsync, open, open_node, pread,
    pwrite, stdio, syscall2,
};
use volume_export::Target;

const LIMIT: usize = 64 * 1024;
const SECTOR: usize = 512;
static mut SOURCE: [u8; LIMIT] = [0; LIMIT];
static mut VERIFIED: [u8; LIMIT] = [0; LIMIT];

fn read_at(fd: u64, mut offset: u64, mut buf: &mut [u8]) -> Result<(), &'static str> {
    while !buf.is_empty() {
        let n = pread(fd, buf, offset);
        if n <= 0 || n as u64 > buf.len() as u64 {
            return Err("lecture incomplete");
        }
        offset = offset.checked_add(n as u64).ok_or("position invalide")?;
        buf = &mut buf[n as usize..];
    }
    Ok(())
}

struct Disk {
    fd: u64,
    bytes: u64,
}
impl Target for Disk {
    fn size(&self) -> u64 {
        self.bytes
    }
    fn read(&mut self, offset: u64, dst: &mut [u8]) -> Result<(), &'static str> {
        read_at(self.fd, offset, dst)
    }
    fn write(&mut self, offset: u64, src: &[u8]) -> Result<(), &'static str> {
        if offset % SECTOR as u64 != 0 || src.len() != SECTOR {
            return Err("secteur non aligne");
        }
        if pwrite(self.fd, src, offset) == SECTOR as i64 {
            Ok(())
        } else {
            Err("erreur d'ecriture du volume")
        }
    }
    fn flush(&mut self) -> Result<(), &'static str> {
        if fsync(self.fd) == 0 {
            Ok(())
        } else {
            Err("echec de synchronisation du volume")
        }
    }
}

fn run() -> Result<(), &'static str> {
    let mut block = [0; libivoire::argv::ARGS_MAX];
    let mut args = argv(&mut block);
    args.next();
    let mut source = args.next();
    let replace = source == Some(b"--remplacer");
    if replace {
        source = args.next();
    }
    let usage = "usage: exporter [--remplacer] fichier-local @volume NOM.TXT";
    let source = source.ok_or(usage)?;
    if args.next() != Some(b"@volume") {
        return Err(usage);
    }
    let name = args.next().ok_or(usage)?;
    if args.next().is_some() {
        return Err(usage);
    }
    let fd = open_node(source, open::READ);
    if fd < 0 {
        return Err("source locale indisponible");
    }
    // Un seul fil et un seul appel à run pour toute la durée de ce processus.
    let (source_buf, verified) = unsafe { (&mut *(&raw mut SOURCE), &mut *(&raw mut VERIFIED)) };
    let mut stat = [0; 3];
    if fstat(fd as u64, &mut stat) < 0 || stat[0] != 1 || stat[1] == 0 || stat[1] > LIMIT as u64 {
        return Err("fichier local non vide de 64 Kio maximum attendu");
    }
    let source_buf = &mut source_buf[..stat[1] as usize];
    read_at(fd as u64, 0, source_buf)?;
    cap_close(fd as u64);
    let writer = syscall2(SYS_VOLUME_EXPORT, stdio::VOLUME, 0);
    if writer == libivoire::EAGAIN {
        return Err("export deja en cours");
    }
    if writer < 0 {
        return Err("volume indisponible en ecriture");
    }
    let fd = writer as u64;
    if fstat(fd, &mut stat) < 0 {
        return Err("volume retire");
    }
    let mut disk = Disk { fd, bytes: stat[1] };
    let mut boot = [0; SECTOR];
    disk.read(0, &mut boot)?;
    let layout = volume::inspect(&boot, disk.size())?;
    match (layout.kind, replace) {
        (volume::Kind::Ntfs, true) => ntfs_export::export(&mut disk, name, source_buf)?,
        (volume::Kind::Ntfs, false) => {
            return Err("NTFS exige --remplacer et un fichier compatible existant");
        }
        (_, true) => return Err("--remplacer reserve au profil NTFS"),
        (_, false) => volume_export::export(&mut disk, name, source_buf)?,
    }
    let n = volume::read_root_file(&layout, name, verified, |at, buf| disk.read(at, buf))?;
    if verified.get(..n) != Some(source_buf) {
        return Err("copie differente de la source");
    }
    if syscall2(SYS_VOLUME_EXPORT, fd, 1) < 0 {
        return Err("copie non confirmee");
    }
    cap_close(fd);
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let locale = language();
    if let Err(msg) = run() {
        complain(b"exporter", formats_i18n::translated(locale, msg).as_bytes());
        exit(1);
    }
    let done = match locale {
        Language::French => "copie synchronisée et vérifiée\n",
        Language::English => "copy synced and verified\n",
    };
    libivoire::write_all(stdio::STDOUT, done.as_bytes());
    exit(0)
}
