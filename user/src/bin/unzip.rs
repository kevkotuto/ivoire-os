//! unzip archive.zip [-d directory]. Creation is exclusive and rollback is bounded.
#![no_std]
#![no_main]

#[path = "../archive_io.rs"]
mod archive_io;
use libivoire::archive::zip;
#[path = "../fsops.rs"]
mod fsops;
#[path = "../fsutil.rs"]
mod fsutil;

use libivoire::{argv, cap_close, complain, exit, mkdir, open, open_node, openat, stdio, unlink};

static mut ARCHIVE: [u8; 64 * 1024] = [0; 64 * 1024];
static mut SCRATCH: [u8; 128 * 1024] = [0; 128 * 1024];

fn extract(dir: u64, archive: &[u8], scratch: &mut [u8]) -> Result<(), &'static str> {
    let mut created = [&b""[..]; 128];
    let mut count = 0;
    let mut members = 0;
    let mut expanded = 0;
    let result = zip::extract(archive, scratch, |name, directory, bytes| {
        members += 1;
        expanded += bytes.len();
        if members > 128 || expanded > 4 * 1024 * 1024 {
            return Err("archive trop grande");
        }
        for end in fsutil::Prefixes::new(name) {
            let prefix = &name[..end];
            if count == created.len() {
                return Err("trop de fichiers");
            }
            if directory || end < name.len() {
                match mkdir(dir, prefix) {
                    0 => (),
                    libivoire::EEXIST => {
                        let fd = openat(dir, prefix, open::READ | open::DIR);
                        if fd < 0 {
                            return Err("repertoire attendu");
                        }
                        cap_close(fd as u64);
                        continue;
                    }
                    _ => return Err("creation du repertoire impossible"),
                }
            } else {
                archive_io::create(dir, prefix, bytes)?;
            }
            created[count] = prefix;
            count += 1;
        }
        Ok(())
    });
    if result.is_err() {
        for name in created[..count].iter().rev() {
            unlink(dir, name);
        }
    }
    result
}

fn run(path: &[u8], dest: Option<&[u8]>) -> Result<(), &'static str> {
    // Owned exclusively by this single-threaded command.
    let (input, scratch) = unsafe { (&mut *(&raw mut ARCHIVE), &mut *(&raw mut SCRATCH)) };
    let archive = archive_io::load(path, input)?;
    let Some(dest) = dest else {
        return extract(stdio::CWD, archive, scratch);
    };
    if dest == b"/" {
        return extract(stdio::ROOT, archive, scratch);
    }
    let made = fsops::make_dir(dest);
    if made < 0 && made != libivoire::EEXIST && dest != b"." {
        return Err("creation du repertoire impossible");
    }
    let fd = open_node(dest, open::READ | open::WRITE | open::DIR);
    let result = if fd >= 0 {
        let result = extract(fd as u64, archive, scratch);
        cap_close(fd as u64);
        result
    } else {
        Err("repertoire inaccessible")
    };
    if made == 0 && result.is_err() {
        fsops::remove(dest);
    }
    result
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block).skip(1);
    let path = words.next();
    let option = words.next();
    let dest = words.next();
    let valid = option.is_none() || (option == Some(b"-d") && dest.is_some());
    let Some(path) = path.filter(|_| valid && words.next().is_none()) else {
        complain(b"unzip", b"unzip archive.zip [-d dossier]");
        exit(2)
    };
    if let Err(error) = run(path, dest) {
        archive_io::report(path, error);
        exit(1);
    }
    exit(0)
}
