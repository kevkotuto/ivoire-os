//! Byte pipes: a bounded ring buffer with reference-counted read and write ends. Pure (no `unsafe`, `core` only).
//!
//! Semantics (the usual ones, stated because the ABI relies on them): `read` returns what is there, `Eof` once the buffer is
//! empty and no write end is left, `Empty` (the caller parks) while writers remain; `write` stores what fits, `Full` (the caller
//! parks) when nothing fits and readers remain, `Broken` when no read end is left. A pipe is freed when its last end goes.
//! Identity is `(slot, serial)` like processes: a stale handle never reaches a recycled pipe.
#![allow(dead_code)]

pub const CAPACITY: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PipeId {
    pub slot: u8,
    pub serial: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    Got(usize),
    /// Nothing yet, writers remain: park and retry.
    Empty,
    /// Nothing left and no writer: end of file.
    Eof,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    Wrote(usize),
    /// No room, readers remain: park and retry.
    Full,
    /// No reader left.
    Broken,
}

/// Who to wake after an operation (the kernel owns the wait lists).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Wake {
    pub readers: bool,
    pub writers: bool,
}

struct Pipe {
    used: bool,
    serial: u32,
    readers: u32,
    writers: u32,
    head: usize,
    len: usize,
    data: [u8; CAPACITY],
}

pub struct PipeTable<const N: usize> {
    pipes: [Pipe; N],
    next_serial: u32,
}

impl<const N: usize> PipeTable<N> {
    pub const fn new() -> PipeTable<N> {
        const EMPTY: Pipe = Pipe { used: false, serial: 0, readers: 0, writers: 0, head: 0, len: 0, data: [0; CAPACITY] };
        PipeTable { pipes: [EMPTY; N], next_serial: 1 }
    }

    pub fn used(&self) -> usize {
        self.pipes.iter().filter(|p| p.used).count()
    }

    /// A new pipe with one read end and one write end already counted (the two capabilities the creator receives).
    pub fn create(&mut self) -> Option<PipeId> {
        let slot = self.pipes.iter().position(|p| !p.used)?;
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        let pipe = &mut self.pipes[slot];
        pipe.used = true;
        pipe.serial = serial;
        pipe.readers = 1;
        pipe.writers = 1;
        pipe.head = 0;
        pipe.len = 0;
        Some(PipeId { slot: slot as u8, serial })
    }

    fn get(&mut self, id: PipeId) -> Option<&mut Pipe> {
        self.pipes.get_mut(id.slot as usize).filter(|p| p.used && p.serial == id.serial)
    }

    pub fn exists(&self, id: PipeId) -> bool {
        self.pipes.get(id.slot as usize).is_some_and(|p| p.used && p.serial == id.serial)
    }

    pub fn id_at(&self, slot: u8) -> Option<PipeId> {
        self.pipes.get(slot as usize).filter(|p| p.used).map(|p| PipeId { slot, serial: p.serial })
    }

    /// `(readers, writers)` still referencing the pipe.
    pub fn ends(&self, id: PipeId) -> Option<(u32, u32)> {
        self.pipes.get(id.slot as usize).filter(|p| p.used && p.serial == id.serial).map(|p| (p.readers, p.writers))
    }

    pub fn buffered(&self, id: PipeId) -> Option<usize> {
        self.pipes.get(id.slot as usize).filter(|p| p.used && p.serial == id.serial).map(|p| p.len)
    }

    /// A capability with these rights now points at the pipe.
    pub fn retain(&mut self, id: PipeId, reader: bool, writer: bool) -> bool {
        match self.get(id) {
            Some(pipe) => {
                pipe.readers += u32::from(reader);
                pipe.writers += u32::from(writer);
                true
            }
            None => false,
        }
    }

    /// A capability with these rights stopped pointing at the pipe. The pipe is freed with its last end; the result says who
    /// must be woken (blocked readers see `Eof` when the last writer leaves, blocked writers see `Broken` when the last reader does).
    pub fn release(&mut self, id: PipeId, reader: bool, writer: bool) -> Wake {
        let Some(pipe) = self.get(id) else { return Wake::default() };
        pipe.readers = pipe.readers.saturating_sub(u32::from(reader));
        pipe.writers = pipe.writers.saturating_sub(u32::from(writer));
        let wake = Wake { readers: writer && pipe.writers == 0, writers: reader && pipe.readers == 0 };
        if pipe.readers == 0 && pipe.writers == 0 {
            pipe.used = false;
        }
        wake
    }

    pub fn write(&mut self, id: PipeId, data: &[u8]) -> Option<(Write, Wake)> {
        let pipe = self.get(id)?;
        if pipe.readers == 0 {
            return Some((Write::Broken, Wake::default()));
        }
        if data.is_empty() {
            return Some((Write::Wrote(0), Wake::default()));
        }
        let room = CAPACITY - pipe.len;
        if room == 0 {
            return Some((Write::Full, Wake::default()));
        }
        let count = room.min(data.len());
        for (offset, &byte) in data[..count].iter().enumerate() {
            pipe.data[(pipe.head + pipe.len + offset) % CAPACITY] = byte;
        }
        pipe.len += count;
        Some((Write::Wrote(count), Wake { readers: true, writers: false }))
    }

    pub fn read(&mut self, id: PipeId, out: &mut [u8]) -> Option<(Read, Wake)> {
        let pipe = self.get(id)?;
        if out.is_empty() {
            return Some((Read::Got(0), Wake::default()));
        }
        if pipe.len == 0 {
            return Some((if pipe.writers == 0 { Read::Eof } else { Read::Empty }, Wake::default()));
        }
        let count = pipe.len.min(out.len());
        for (offset, slot) in out[..count].iter_mut().enumerate() {
            *slot = pipe.data[(pipe.head + offset) % CAPACITY];
        }
        pipe.head = (pipe.head + count) % CAPACITY;
        pipe.len -= count;
        Some((Read::Got(count), Wake { readers: false, writers: true }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> (PipeTable<4>, PipeId) {
        let mut table = PipeTable::<4>::new();
        let id = table.create().unwrap();
        (table, id)
    }

    #[test]
    fn bytes_come_out_in_order_across_the_wrap() {
        let (mut table, id) = table();
        let mut expected = std::collections::VecDeque::new();
        let mut state = 0x1234_5678u32;
        let mut next = move || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            state >> 8
        };
        for _ in 0..20_000 {
            if next() % 2 == 0 {
                let data: Vec<u8> = (0..next() % 700).map(|_| next() as u8).collect();
                match table.write(id, &data).unwrap().0 {
                    Write::Wrote(n) => expected.extend(&data[..n]),
                    Write::Full => assert_eq!(expected.len(), CAPACITY),
                    Write::Broken => panic!("a reader exists"),
                }
            } else {
                let mut out = vec![0u8; (next() % 700) as usize];
                match table.read(id, &mut out).unwrap().0 {
                    Read::Got(n) => {
                        for byte in &out[..n] {
                            assert_eq!(Some(*byte), expected.pop_front());
                        }
                        assert!(n == out.len() || expected.is_empty(), "a short read means the buffer is drained");
                    }
                    Read::Empty => assert!(expected.is_empty()),
                    Read::Eof => panic!("a writer exists"),
                }
            }
            assert_eq!(table.buffered(id), Some(expected.len()));
        }
    }

    #[test]
    fn eof_only_when_drained_and_writerless() {
        let (mut table, id) = table();
        assert_eq!(table.read(id, &mut [0; 8]).unwrap().0, Read::Empty);
        table.write(id, b"abc").unwrap();
        // the write end closes with data still buffered: the reader gets the data first, then end of file
        assert_eq!(table.release(id, false, true), Wake { readers: true, writers: false });
        let mut out = [0u8; 8];
        assert_eq!(table.read(id, &mut out).unwrap().0, Read::Got(3));
        assert_eq!(&out[..3], b"abc");
        assert_eq!(table.read(id, &mut out).unwrap().0, Read::Eof);
        assert_eq!(table.read(id, &mut out).unwrap().0, Read::Eof, "end of file is stable");
    }

    #[test]
    fn writing_without_readers_is_broken_and_full_blocks() {
        let (mut table, id) = table();
        assert_eq!(table.write(id, &[1u8; CAPACITY + 10]).unwrap().0, Write::Wrote(CAPACITY));
        assert_eq!(table.write(id, b"x").unwrap().0, Write::Full);
        let mut out = [0u8; 100];
        let (got, wake) = table.read(id, &mut out).unwrap();
        assert_eq!((got, wake), (Read::Got(100), Wake { readers: false, writers: true }), "reading makes room: wake writers");
        assert_eq!(table.write(id, &[2u8; 500]).unwrap().0, Write::Wrote(100));
        assert_eq!(table.release(id, true, false), Wake { readers: false, writers: true }, "the last reader leaves: blocked writers must wake");
        assert_eq!(table.write(id, b"x").unwrap().0, Write::Broken);
        assert_eq!(table.write(id, b"").unwrap().0, Write::Broken, "no reader: even an empty write reports it");
    }

    #[test]
    fn reference_counts_and_freeing() {
        let (mut table, id) = table();
        assert_eq!(table.ends(id), Some((1, 1)));
        assert!(table.retain(id, true, false) && table.retain(id, false, true));
        assert_eq!(table.ends(id), Some((2, 2)));
        assert_eq!(table.release(id, true, false), Wake::default(), "another reader remains");
        assert_eq!(table.release(id, false, true), Wake::default());
        assert_eq!(table.used(), 1);
        table.release(id, true, true);
        assert_eq!(table.used(), 0, "the last end frees the pipe");
        assert!(!table.exists(id));
        assert_eq!(table.release(id, true, true), Wake::default(), "a double release is harmless");
        assert!(table.read(id, &mut [0; 1]).is_none() && table.write(id, b"x").is_none());
    }

    #[test]
    fn a_stale_id_never_reaches_a_recycled_pipe() {
        let (mut table, old) = table();
        table.write(old, b"secret").unwrap();
        table.release(old, true, true);
        let fresh = table.create().unwrap();
        assert_eq!(fresh.slot, old.slot);
        assert_ne!(fresh.serial, old.serial);
        assert!(table.read(old, &mut [0; 8]).is_none());
        assert!(!table.retain(old, true, false));
        let mut out = [0u8; 8];
        assert_eq!(table.read(fresh, &mut out).unwrap().0, Read::Empty, "no leftover bytes from the previous pipe");
    }

    #[test]
    fn table_exhaustion_is_reported() {
        let mut table = PipeTable::<2>::new();
        assert!(table.create().is_some() && table.create().is_some());
        assert!(table.create().is_none());
    }
}
