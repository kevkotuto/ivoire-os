//! zip archive.zip file... (flat archive, original basenames).
#![no_std]
#![no_main]

#[path = "../archive_io.rs"]
mod archive_io;
#[path = "../fsutil.rs"]
mod fsutil;
use libivoire::archive::zip_write::Writer;
use libivoire::{argv, complain, exit, stdio};

static mut INPUT: [u8; 128 * 1024] = [0; 128 * 1024];
static mut ARCHIVE: [u8; 64 * 1024] = [0; 64 * 1024];

fn run<'a>(output: &[u8], paths: impl Iterator<Item = &'a [u8]>) -> Result<(), &'static str> {
    // Owned exclusively by this single-threaded command.
    let (input, archive) = unsafe { (&mut *(&raw mut INPUT), &mut *(&raw mut ARCHIVE)) };
    let mut writer = Writer::new(archive);
    for path in paths {
        writer.add(fsutil::basename(path), archive_io::load(path, input)?)?;
    }
    let len = writer.finish()?;
    let (dir, name) = match output.strip_prefix(b"/") {
        Some(path) => (stdio::ROOT, path),
        None => (stdio::CWD, output),
    };
    archive_io::create(dir, name, &archive[..len])
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block).skip(1);
    let output = words.next();
    let mut paths = words.peekable();
    let Some(output) = output.filter(|_| paths.peek().is_some()) else {
        complain(b"zip", b"zip archive.zip fichier...");
        exit(2)
    };
    if let Err(error) = run(output, paths) {
        archive_io::report(output, error);
        exit(1);
    }
    exit(0)
}
