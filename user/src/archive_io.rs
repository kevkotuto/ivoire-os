//! File operations shared by the archive commands. Create outputs exclusively and clean up a failed write.
use libivoire::{cap_close, fstat, open, open_node, openat, pread, pwrite, unlink};

pub fn load<'a>(path: &[u8], buffer: &'a mut [u8]) -> Result<&'a [u8], &'static str> {
    let fd = open_node(path, open::READ);
    if fd < 0 {
        return Err("ouverture du fichier impossible");
    }
    let mut stat = [0; 3];
    let result = (|| {
        if fstat(fd as u64, &mut stat) < 0 || stat[0] != 1 {
            return Err("fichier attendu");
        }
        let size = usize::try_from(stat[1]).map_err(|_| "fichier trop grand")?;
        let data = buffer.get_mut(..size).ok_or("fichier trop grand")?;
        let mut at = 0;
        while at < size {
            let count = pread(fd as u64, &mut data[at..], at as u64);
            if count <= 0 {
                return Err("lecture incomplete");
            }
            at += count as usize;
        }
        Ok(size)
    })();
    cap_close(fd as u64);
    result.map(|len| &buffer[..len])
}

pub fn create(dir: u64, name: &[u8], data: &[u8]) -> Result<(), &'static str> {
    let fd = openat(dir, name, open::WRITE | open::CREATE | open::EXCL);
    if fd < 0 {
        return Err("creation impossible (destination existante ou inaccessible)");
    }
    let mut at = 0;
    while at < data.len() {
        let done = pwrite(fd as u64, &data[at..], at as u64);
        if done <= 0 {
            break;
        }
        at += done as usize;
    }
    cap_close(fd as u64);
    if at == data.len() {
        return Ok(());
    }
    unlink(dir, name);
    Err("ecriture incomplete")
}

#[path = "formats_i18n.rs"]
mod formats_i18n;

pub fn report(file: &[u8], error: &'static str) {
    libivoire::complain(
        file,
        formats_i18n::translated(libivoire::locale::language(), error).as_bytes(),
    );
}
