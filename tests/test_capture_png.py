"""Decode the native screenshot encoder independently with Python's PNG/DEFLATE primitives."""
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
import zlib
from tools.arm64 import ROOT


class CapturePng(unittest.TestCase):
    def test_pixels_bounds_and_size_limit(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            source = folder / "check.rs"
            source.write_text('''
extern crate alloc;
#[path="KERNEL/tmpfs.rs"] mod tmpfs;
#[path="KERNEL/capture_png.rs"] mod png;
#[path="KERNEL/desktop_capture.rs"] mod desk;
mod desktop_files {
    use crate::tmpfs::*;
    pub fn ensure_home(fs:&mut Fs) -> Result<NodeId,FsError> {
        fs.lookup(fs.root(),b"home").or_else(|_|fs.create(fs.root(),b"home",Kind::Dir))
    }
}
mod vfs {
    use crate::tmpfs::*;
    use std::cell::{Cell,RefCell};
    thread_local! { static FS:RefCell<Fs>=RefCell::new(Fs::new()); pub static FAIL:Cell<bool>=Cell::new(false); }
    pub fn with_fs<R>(f: impl FnOnce(&mut Fs)->R)->R { FS.with_borrow_mut(f) }
    pub fn fs_errno(_:FsError)->u64 { 28 }
    pub fn sync_fs(_: &Fs,_:Option<&mut dyn FnMut()>) ->Result<u64,u64> {
        if FAIL.get(){Err(5)}else{Ok(1)}
    }
}
mod sysabi { pub const ENOSPC:u64=28; pub const ENOMEM:u64=12; pub const EINVAL:u64=22; }
fn main() {
    let mut frame = vec![0; 131*52];
    for (i,px) in frame.iter_mut().enumerate() {
        let x = (i % 131) as u32; let y = (i / 131) as u32;
        *px = 0xee000000 | ((x * 5 % 256) << 16) | ((y * 7 % 256) << 8) | ((x ^ y) % 256);
    }
    assert_eq!(png::encode(130,0,2,1,131,&frame), Err(22));
    assert_eq!(png::encode(0,usize::MAX,1,2,131,&frame), Err(22));
    assert_eq!(png::encode(0,0,0,1,131,&frame), Err(22));
    std::fs::write("crop.png", png::encode(13,5,97,39,131,&frame).unwrap()).unwrap();
    desk::save(13,5,97,39,131,&frame).unwrap();
    desk::save(0,0,1,1,131,&frame).unwrap();
    vfs::FAIL.set(true);
    assert_eq!(desk::save(0,0,1,1,131,&frame), Err(5));
    vfs::with_fs(|fs| {
        let png = std::fs::read("crop.png").unwrap();
        let original = fs.walk(fs.root(),b"home/Capture-001.png").unwrap();
        let mut bytes=vec![0;png.len()]; fs.read(original,0,&mut bytes).unwrap();
        assert_eq!(bytes,png);
        assert!(fs.walk(fs.root(),b"home/Capture-002.png").is_ok());
        assert!(fs.walk(fs.root(),b"home/Capture-003.png").is_err());
    });
    let mut wide = vec![0x112233u32; 2400*1440];
    std::fs::write("solid.png", png::encode(0,0,2400,1440,2400,&wide).unwrap()).unwrap();
    let mut seed=0x12345678u32;
    for px in &mut wide { seed^=seed<<13; seed^=seed>>17; seed^=seed<<5; *px=seed; }
    assert_eq!(png::encode(0,0,2400,1440,2400,&wide), Err(28));
}
'''.replace("KERNEL", str(ROOT / "kernel/src")))
            driver = folder / "check"
            subprocess.run(["rustc", "--edition=2024", "-O", str(source), "-o", str(driver)], check=True)
            subprocess.run([driver], cwd=folder, check=True)
            for name, w, h in (("crop", 97, 39), ("solid", 2400, 1440)):
                data = (folder / f"{name}.png").read_bytes()
                self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
                offset = 8
                chunks = {}
                while offset < len(data):
                    size, tag = struct.unpack_from(">I4s", data, offset)
                    part = data[offset+8:offset+8+size]
                    crc, = struct.unpack_from(">I", data, offset+8+size)
                    self.assertEqual(zlib.crc32(tag + part), crc)
                    chunks[tag] = part
                    offset += size + 12
                self.assertEqual(list(chunks), [b"IHDR", b"IDAT", b"IEND"])
                self.assertEqual(struct.unpack(">IIBBBBB", chunks[b"IHDR"]), (w,h,8,2,0,0,0))
                filtered = zlib.decompress(chunks[b"IDAT"])
                stride = 1 + 3*w
                self.assertEqual(len(filtered), stride*h)
                previous = bytes(3*w)
                for y in range(h):
                    line = filtered[y*stride:(y+1)*stride]
                    mode = line[0]
                    self.assertIn(mode, (1,2))
                    raw = bytearray(line[1:])
                    if mode == 2:
                        raw = bytes((a+b)&255 for a,b in zip(raw,previous))
                    else:
                        for i in range(3,len(raw)):
                            raw[i]=(raw[i]+raw[i-3])&255
                    expected = bytes.fromhex("112233")*w if name == "solid" else bytes(
                        c for x in range(13,13+w) for c in ((x*5)%256, ((y+5)*7)%256, x^(y+5)))
                    self.assertTrue(raw == expected, f"pixels {name}, ligne {y}")
                    previous = raw
