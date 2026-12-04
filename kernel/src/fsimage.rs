//! Serialised form of the file system: a pre-order list of records, protected by a CRC. Lives inside `tmpfs.rs` (`tmpfs::image`)
//! so that it shares its host test run. The decoder treats the bytes as hostile: every length is checked against what is left,
//! every name goes through the same validation as `create`, depth and counts are bounded, nothing is accepted twice, and any
//! excess byte is an error. A decoded image either becomes a complete `Fs` or an error; there is no partial result.
use alloc::vec::Vec;

use super::{Fs, Kind, NodeId, MAX_FILE, MAX_NODES, MAX_TOTAL, NAME_MAX};

pub const MAGIC: u32 = 0x4d49_5649; // "IVIM"
pub const VERSION: u32 = 1;
const HEADER: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    Truncated,
    BadMagic,
    BadVersion,
    /// A record that cannot be part of a valid tree (bad depth, kind, name, duplicate, size).
    BadRecord,
    /// More nodes or bytes than a file system may hold.
    TooBig,
    /// Bytes left after the last record, or a count that does not match.
    Trailing,
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut value = i as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 != 0 { (value >> 1) ^ 0xedb8_8320 } else { value >> 1 };
            bit += 1;
        }
        table[i] = value;
        i += 1;
    }
    table
};

/// CRC-32 (IEEE 802.3, reflected, as zlib's `crc32`).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc = (crc >> 8) ^ CRC_TABLE[((crc ^ u32::from(byte)) & 0xff) as usize];
    }
    !crc
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// The whole tree below the root, in pre-order. Never fails: the limits of `Fs` keep every field in range.
pub fn serialize(fs: &Fs) -> Vec<u8> {
    let mut records: Vec<u8> = Vec::new();
    let mut count = 0u32;
    // iterative walk: (directory, next entry index, depth of its children)
    let mut stack: Vec<(NodeId, usize, u16)> = alloc::vec![(fs.root(), 0, 1)];
    while let Some((dir, index, depth)) = stack.pop() {
        let Ok(Some((name, kind))) = fs.readdir(dir, index) else { continue };
        stack.push((dir, index + 1, depth));
        let Ok(child) = fs.lookup(dir, name) else { continue };
        records.extend_from_slice(&depth.to_le_bytes());
        records.push(if kind == Kind::File { 1 } else { 2 });
        records.push(name.len() as u8);
        records.extend_from_slice(name);
        count += 1;
        match kind {
            Kind::File => {
                let size = fs.stat(child).map_or(0, |s| s.size);
                push_u32(&mut records, size as u32);
                let start = records.len();
                records.resize(start + size, 0);
                let _ = fs.read(child, 0, &mut records[start..]);
            }
            Kind::Dir => stack.push((child, 0, depth + 1)),
        }
    }
    let mut image = Vec::with_capacity(HEADER + records.len());
    push_u32(&mut image, MAGIC);
    push_u32(&mut image, VERSION);
    push_u32(&mut image, count);
    push_u32(&mut image, 0);
    image.extend_from_slice(&records);
    image
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], ImageError> {
        let end = self.at.checked_add(count).ok_or(ImageError::Truncated)?;
        let slice = self.bytes.get(self.at..end).ok_or(ImageError::Truncated)?;
        self.at = end;
        Ok(slice)
    }
    fn u16(&mut self) -> Result<u16, ImageError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().map_err(|_| ImageError::Truncated)?))
    }
    fn u32(&mut self) -> Result<u32, ImageError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().map_err(|_| ImageError::Truncated)?))
    }
    fn u8(&mut self) -> Result<u8, ImageError> {
        Ok(self.take(1)?[0])
    }
}

/// Rebuild a file system from an image (the CRC of the bytes is the caller's business: it lives in the superblock).
pub fn deserialize(bytes: &[u8]) -> Result<Fs, ImageError> {
    let mut reader = Reader { bytes, at: 0 };
    if reader.u32()? != MAGIC {
        return Err(ImageError::BadMagic);
    }
    if reader.u32()? != VERSION {
        return Err(ImageError::BadVersion);
    }
    let count = reader.u32()? as usize;
    if reader.u32()? != 0 {
        return Err(ImageError::BadRecord); // reserved
    }
    if count >= MAX_NODES {
        return Err(ImageError::TooBig);
    }
    let mut fs = Fs::new();
    // directories on the path from the root to the record being read: `path[d - 1]` is the parent of a record at depth `d`
    let mut path: Vec<NodeId> = alloc::vec![fs.root()];
    let mut total = 0usize;
    for _ in 0..count {
        let depth = reader.u16()?;
        let kind = reader.u8()?;
        let name_len = usize::from(reader.u8()?);
        // `path` holds the root and the directories still open: a record may sit at any depth up to one below the deepest open
        // directory (the first child of a directory just read), and never below a file. The path is trimmed to `depth` entries.
        if depth == 0 || usize::from(depth) > path.len() {
            return Err(ImageError::BadRecord);
        }
        path.truncate(usize::from(depth));
        if name_len == 0 || name_len > NAME_MAX {
            return Err(ImageError::BadRecord);
        }
        let name = reader.take(name_len)?;
        let parent = *path.last().ok_or(ImageError::BadRecord)?;
        match kind {
            1 => {
                let size = reader.u32()? as usize;
                if size > MAX_FILE {
                    return Err(ImageError::TooBig);
                }
                total = total.checked_add(size).ok_or(ImageError::TooBig)?;
                if total > MAX_TOTAL {
                    return Err(ImageError::TooBig);
                }
                let data = reader.take(size)?;
                let file = fs.create(parent, name, Kind::File).map_err(|_| ImageError::BadRecord)?;
                if !data.is_empty() {
                    fs.write(file, 0, data).map_err(|_| ImageError::TooBig)?;
                }
            }
            2 => {
                let dir = fs.create(parent, name, Kind::Dir).map_err(|_| ImageError::BadRecord)?;
                path.push(dir);
            }
            _ => return Err(ImageError::BadRecord),
        }
    }
    if reader.at != bytes.len() {
        return Err(ImageError::Trailing);
    }
    Ok(fs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Fs {
        let mut fs = Fs::new();
        let root = fs.root();
        let bin = fs.create(root, b"bin", Kind::Dir).unwrap();
        for (name, data) in [(&b"a"[..], &b"first file"[..]), (b"b", b""), (b"c", &[0xffu8; 700])] {
            let f = fs.create(bin, name, Kind::File).unwrap();
            if !data.is_empty() {
                fs.write(f, 0, data).unwrap();
            }
        }
        let deep = fs.create(bin, b"deep", Kind::Dir).unwrap();
        let deeper = fs.create(deep, b"deeper", Kind::Dir).unwrap();
        let f = fs.create(deeper, b"leaf", Kind::File).unwrap();
        fs.write(f, 3, b"xyz").unwrap();
        fs.create(root, b"empty", Kind::Dir).unwrap();
        let tmp = fs.create(root, b"tmp", Kind::Dir).unwrap();
        let t = fs.create(tmp, b"note", Kind::File).unwrap();
        fs.write(t, 0, b"hello").unwrap();
        fs
    }

    fn listing(fs: &Fs) -> Vec<(Vec<u8>, Kind, Vec<u8>)> {
        let mut out = vec![];
        let mut stack = vec![(fs.root(), Vec::<u8>::new())];
        while let Some((dir, prefix)) = stack.pop() {
            let mut index = 0;
            while let Ok(Some((name, kind))) = fs.readdir(dir, index) {
                let mut path = prefix.clone();
                path.push(b'/');
                path.extend_from_slice(name);
                let child = fs.lookup(dir, name).unwrap();
                let mut data = vec![0u8; if kind == Kind::File { fs.stat(child).unwrap().size } else { 0 }];
                if kind == Kind::File {
                    fs.read(child, 0, &mut data).unwrap();
                } else {
                    stack.push((child, path.clone()));
                }
                out.push((path, kind, data));
                index += 1;
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    #[test]
    fn crc32_matches_the_standard_check_values() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b"The quick brown fox jumps over the lazy dog"), 0x414f_a339);
    }

    #[test]
    fn round_trip_keeps_names_kinds_data_and_order() {
        let fs = sample();
        let image = serialize(&fs);
        let back = deserialize(&image).unwrap();
        assert_eq!(listing(&back), listing(&fs));
        assert_eq!(back.bytes(), fs.bytes());
        assert_eq!(back.live_nodes(), fs.live_nodes());
        // directory order survives (readdir order is part of the observable behaviour)
        let names = |f: &Fs| (0..8).map_while(|i| f.readdir(f.root(), i).unwrap().map(|(n, _)| n.to_vec())).collect::<Vec<_>>();
        assert_eq!(names(&back), names(&fs));
        // serialising the copy gives the very same bytes
        assert_eq!(serialize(&back), image);
    }

    #[test]
    fn an_empty_file_system_round_trips() {
        let fs = Fs::new();
        let image = serialize(&fs);
        assert_eq!(image.len(), HEADER);
        assert_eq!(deserialize(&image).unwrap().live_nodes(), 1);
    }

    #[test]
    fn truncation_at_every_length_is_an_error_never_a_panic() {
        let image = serialize(&sample());
        for cut in 0..image.len() {
            assert!(deserialize(&image[..cut]).is_err(), "cut at {cut}");
        }
        assert!(deserialize(&image).is_ok());
    }

    #[test]
    fn trailing_bytes_and_wrong_counts_are_refused() {
        let image = serialize(&sample());
        let mut more = image.clone();
        more.push(0);
        assert_eq!(deserialize(&more).err(), Some(ImageError::Trailing));
        let mut fewer = image.clone();
        let count = u32::from_le_bytes(fewer[8..12].try_into().unwrap());
        fewer[8..12].copy_from_slice(&(count - 1).to_le_bytes());
        assert!(deserialize(&fewer).is_err(), "a record is left over");
        let mut greater = image;
        greater[8..12].copy_from_slice(&(count + 1).to_le_bytes());
        assert!(deserialize(&greater).is_err(), "a record is missing");
    }

    fn record(depth: u16, kind: u8, name: &[u8], size_and_data: Option<&[u8]>) -> Vec<u8> {
        let mut out = depth.to_le_bytes().to_vec();
        out.push(kind);
        out.push(name.len() as u8);
        out.extend_from_slice(name);
        if let Some(data) = size_and_data {
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    fn image_of(count: u32, records: &[Vec<u8>]) -> Vec<u8> {
        let mut image = MAGIC.to_le_bytes().to_vec();
        image.extend_from_slice(&VERSION.to_le_bytes());
        image.extend_from_slice(&count.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
        for r in records {
            image.extend_from_slice(r);
        }
        image
    }

    #[test]
    fn hostile_trees_are_refused() {
        // a good one first
        let good = image_of(2, &[record(1, 2, b"d", None), record(2, 1, b"f", Some(b"x"))]);
        assert!(deserialize(&good).is_ok());
        // depth jumps: a record two levels below its predecessor, depth zero
        assert_eq!(deserialize(&image_of(2, &[record(1, 2, b"d", None), record(3, 1, b"f", Some(b"x"))])).err(), Some(ImageError::BadRecord));
        assert_eq!(deserialize(&image_of(1, &[record(0, 1, b"f", Some(b""))])).err(), Some(ImageError::BadRecord));
        // a child of a *file* (depth 2 after a file at depth 1)
        assert_eq!(deserialize(&image_of(2, &[record(1, 1, b"f", Some(b"")), record(2, 1, b"g", Some(b""))])).err(), Some(ImageError::BadRecord));
        // duplicates, bad names, bad kinds
        assert_eq!(deserialize(&image_of(2, &[record(1, 1, b"f", Some(b"")), record(1, 1, b"f", Some(b""))])).err(), Some(ImageError::BadRecord));
        for name in [&b".."[..], b".", b"a/b", b"nul\0"] {
            assert_eq!(deserialize(&image_of(1, &[record(1, 1, name, Some(b""))])).err(), Some(ImageError::BadRecord), "{name:?}");
        }
        assert_eq!(deserialize(&image_of(1, &[record(1, 1, b"", Some(b""))])).err(), Some(ImageError::BadRecord));
        assert_eq!(deserialize(&image_of(1, &[record(1, 7, b"x", None)])).err(), Some(ImageError::BadRecord));
        // sizes beyond the limits (the data is not even present)
        let mut huge = record(1, 1, b"f", None);
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(deserialize(&image_of(1, &[huge])).err(), Some(ImageError::TooBig));
        // a node count that could never fit
        assert_eq!(deserialize(&image_of(u32::MAX, &[])).err(), Some(ImageError::TooBig));
        // header problems
        let mut bad_magic = good.clone();
        bad_magic[0] ^= 1;
        assert_eq!(deserialize(&bad_magic).err(), Some(ImageError::BadMagic));
        let mut bad_version = good.clone();
        bad_version[4] = 9;
        assert_eq!(deserialize(&bad_version).err(), Some(ImageError::BadVersion));
        let mut reserved = good;
        reserved[12] = 1;
        assert_eq!(deserialize(&reserved).err(), Some(ImageError::BadRecord));
    }

    #[test]
    fn total_size_is_bounded_across_files() {
        let one = vec![1u8; MAX_FILE];
        let mut records = vec![];
        for i in 0..(MAX_TOTAL / MAX_FILE + 1) {
            records.push(record(1, 1, format!("f{i}").as_bytes(), Some(&one)));
        }
        let count = records.len() as u32;
        assert_eq!(deserialize(&image_of(count, &records)).err(), Some(ImageError::TooBig));
        assert!(deserialize(&image_of(count - 1, &records[..records.len() - 1])).is_ok());
    }

    #[test]
    fn random_bytes_and_mutations_never_panic() {
        let image = serialize(&sample());
        let mut state = 0x1357_9bdf_2468_ace0u64;
        let mut rnd = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..20_000 {
            let mut mutated = image.clone();
            for _ in 0..1 + rnd() % 4 {
                let at = (rnd() as usize) % mutated.len();
                mutated[at] = rnd() as u8;
            }
            if rnd() % 5 == 0 {
                mutated.truncate((rnd() as usize) % (mutated.len() + 1));
            }
            let _ = deserialize(&mutated); // must not panic or hang
        }
        let noise: Vec<u8> = (0..4096).map(|_| rnd() as u8).collect();
        assert!(deserialize(&noise).is_err());
    }
}
