//! Virtio split virtqueue (the driver side) and the virtio-mmio register map. Pure: the queue lives in "guest memory" behind the
//! `GuestMem` trait, so the whole protocol is exercised on the host against a model of the device, and the kernel instantiates it
//! over the direct map. No `unsafe`, `core` only.
//!
//! Protocol recap (virtio 1.x, split ring): a descriptor table (16 bytes per entry: address, length, flags, next), an *available*
//! ring the driver fills with chain heads, and a *used* ring the device fills with `(head, bytes written)`. The driver keeps its
//! own free list of descriptors. All indices are free-running `u16` counters.
#![allow(dead_code)]

pub const DESC_NEXT: u16 = 1;
pub const DESC_WRITE: u16 = 2;

/// Register offsets of a virtio-mmio device, version 2 ("modern").
pub mod mmio {
    pub const MAGIC: usize = 0x000;
    pub const VERSION: usize = 0x004;
    pub const DEVICE_ID: usize = 0x008;
    pub const VENDOR_ID: usize = 0x00c;
    pub const DEVICE_FEATURES: usize = 0x010;
    pub const DEVICE_FEATURES_SEL: usize = 0x014;
    pub const DRIVER_FEATURES: usize = 0x020;
    pub const DRIVER_FEATURES_SEL: usize = 0x024;
    pub const QUEUE_SEL: usize = 0x030;
    pub const QUEUE_NUM_MAX: usize = 0x034;
    pub const QUEUE_NUM: usize = 0x038;
    pub const QUEUE_READY: usize = 0x044;
    pub const QUEUE_NOTIFY: usize = 0x050;
    pub const INTERRUPT_STATUS: usize = 0x060;
    pub const INTERRUPT_ACK: usize = 0x064;
    pub const STATUS: usize = 0x070;
    pub const QUEUE_DESC_LOW: usize = 0x080;
    pub const QUEUE_DESC_HIGH: usize = 0x084;
    pub const QUEUE_DRIVER_LOW: usize = 0x090;
    pub const QUEUE_DRIVER_HIGH: usize = 0x094;
    pub const QUEUE_DEVICE_LOW: usize = 0x0a0;
    pub const QUEUE_DEVICE_HIGH: usize = 0x0a4;
    pub const CONFIG: usize = 0x100;

    pub const MAGIC_VALUE: u32 = 0x7472_6976; // "virt"
    pub const STATUS_ACKNOWLEDGE: u32 = 1;
    pub const STATUS_DRIVER: u32 = 2;
    pub const STATUS_DRIVER_OK: u32 = 4;
    pub const STATUS_FEATURES_OK: u32 = 8;
    pub const STATUS_FAILED: u32 = 128;
    /// Feature bit 32 (`VIRTIO_F_VERSION_1`), as bit 0 of feature word 1.
    pub const F_VERSION_1_WORD1: u32 = 1;
}

pub trait GuestMem {
    fn read_u16(&self, address: u64) -> u16;
    fn read_u32(&self, address: u64) -> u32;
    fn read_u64(&self, address: u64) -> u64;
    fn write_u16(&mut self, address: u64, value: u16);
    fn write_u32(&mut self, address: u64, value: u32);
    fn write_u64(&mut self, address: u64, value: u64);
    /// Order the stores above before the ones that follow (a `dmb` on real hardware).
    fn fence(&mut self);
}

/// Byte layout of a queue of `size` entries inside one contiguous region (`size` must be a power of two, at most 32768).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub size: u16,
    pub avail: u64,
    pub used: u64,
    pub total: u64,
}

pub const fn layout(size: u16) -> Option<Layout> {
    if size == 0 || !size.is_power_of_two() || size > 32768 {
        return None;
    }
    let n = size as u64;
    let avail = 16 * n; // the descriptor table comes first, 16-byte entries
    let avail_end = avail + 6 + 2 * n; // flags, idx, ring[n], used_event
    let used = (avail_end + 3) & !3; // the used ring is 4-byte aligned
    let total = used + 6 + 8 * n; // flags, idx, ring[n] of (id, len), avail_event
    Some(Layout { size, avail, used, total })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueError {
    /// Not enough free descriptors for the chain.
    Full,
    /// An empty chain, or one longer than the queue.
    BadChain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Buffer {
    pub address: u64,
    pub length: u32,
    /// The device writes into this buffer (otherwise it only reads it).
    pub device_writes: bool,
}

/// The driver's view of one split queue. `MAX` bounds the queue size (bookkeeping arrays).
pub struct VirtQueue<const MAX: usize> {
    base: u64,
    layout: Layout,
    /// Head of the free-descriptor list, linked through the `next` field of free descriptors.
    free_head: u16,
    free: u16,
    avail_idx: u16,
    last_used: u16,
    /// Chain length per head, so that completion frees exactly the right descriptors.
    chain_len: [u16; MAX],
}

impl<const MAX: usize> VirtQueue<MAX> {
    /// Initialise the rings in `mem` at `base` (the memory must be zeroed by the caller) and the free list.
    pub fn new<M: GuestMem>(mem: &mut M, base: u64, size: u16) -> Option<VirtQueue<MAX>> {
        let layout = layout(size)?;
        if usize::from(size) > MAX {
            return None;
        }
        for index in 0..size {
            mem.write_u16(base + 16 * u64::from(index) + 14, index.wrapping_add(1)); // desc[i].next = i + 1
        }
        Some(VirtQueue { base, layout, free_head: 0, free: size, avail_idx: 0, last_used: 0, chain_len: [0; MAX] })
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn free_descriptors(&self) -> u16 {
        self.free
    }

    pub fn in_flight(&self) -> u16 {
        self.avail_idx.wrapping_sub(self.last_used)
    }

    /// Snapshot the completed chains without freeing descriptors. Reject a device index that
    /// moves farther than the number of outstanding chains or the capacity of the used ring.
    #[cfg(any(feature = "local-input", test))]
    pub fn checked_used_count<M: GuestMem>(&self, mem: &M) -> Option<u16> {
        let used = mem.read_u16(self.base + self.layout.used + 2);
        let count = used.wrapping_sub(self.last_used);
        (count <= self.in_flight().min(self.layout.size)).then_some(count)
    }

    fn desc(&self, index: u16) -> u64 {
        self.base + 16 * u64::from(index)
    }

    /// Queue a chain of buffers and make it visible to the device (the caller then notifies the device). Returns the head.
    pub fn push<M: GuestMem>(&mut self, mem: &mut M, buffers: &[Buffer]) -> Result<u16, QueueError> {
        if buffers.is_empty() || buffers.len() > usize::from(self.layout.size) {
            return Err(QueueError::BadChain);
        }
        if (buffers.len() as u16) > self.free {
            return Err(QueueError::Full);
        }
        let head = self.free_head;
        let mut at = head;
        for (position, buffer) in buffers.iter().enumerate() {
            let last = position + 1 == buffers.len();
            let next = mem.read_u16(self.desc(at) + 14); // the free list link, read before it is overwritten
            let flags = (if buffer.device_writes { DESC_WRITE } else { 0 }) | (if last { 0 } else { DESC_NEXT });
            mem.write_u64(self.desc(at), buffer.address);
            mem.write_u32(self.desc(at) + 8, buffer.length);
            mem.write_u16(self.desc(at) + 12, flags);
            if last {
                self.free_head = next;
            } else {
                mem.write_u16(self.desc(at) + 14, next); // the chain follows the free list order
                at = next;
            }
        }
        self.free -= buffers.len() as u16;
        self.chain_len[usize::from(head)] = buffers.len() as u16;
        // Publish: ring entry first, then (after a fence) the index the device looks at.
        let slot = self.avail_idx % self.layout.size;
        mem.write_u16(self.base + self.layout.avail + 4 + 2 * u64::from(slot), head);
        mem.fence();
        self.avail_idx = self.avail_idx.wrapping_add(1);
        mem.write_u16(self.base + self.layout.avail + 2, self.avail_idx);
        mem.fence();
        Ok(head)
    }

    /// The next completed chain, if any: `(head, bytes the device wrote)`. Its descriptors go back to the free list.
    pub fn pop_used<M: GuestMem>(&mut self, mem: &mut M) -> Option<(u16, u32)> {
        let device_idx = mem.read_u16(self.base + self.layout.used + 2);
        if device_idx == self.last_used {
            return None;
        }
        mem.fence();
        let slot = self.last_used % self.layout.size;
        let entry = self.base + self.layout.used + 4 + 8 * u64::from(slot);
        self.last_used = self.last_used.wrapping_add(1);
        let head = u16::try_from(mem.read_u32(entry)).ok()?;
        let written = mem.read_u32(entry + 4);
        if head >= self.layout.size || self.chain_len[usize::from(head)] == 0 {
            return None; // a device that completes something never submitted: ignore (the caller sees no completion)
        }
        // Return the chain to the free list: walk it, then link its tail to the old head.
        let length = self.chain_len[usize::from(head)];
        self.chain_len[usize::from(head)] = 0;
        let mut tail = head;
        for _ in 1..length {
            tail = mem.read_u16(self.desc(tail) + 14);
        }
        mem.write_u16(self.desc(tail) + 14, self.free_head);
        self.free_head = head;
        self.free += length;
        Some((head, written))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Guest memory as a byte vector.
    struct Ram(Vec<u8>);

    impl GuestMem for Ram {
        fn read_u16(&self, a: u64) -> u16 {
            u16::from_le_bytes(self.0[a as usize..a as usize + 2].try_into().unwrap())
        }
        fn read_u32(&self, a: u64) -> u32 {
            u32::from_le_bytes(self.0[a as usize..a as usize + 4].try_into().unwrap())
        }
        fn read_u64(&self, a: u64) -> u64 {
            u64::from_le_bytes(self.0[a as usize..a as usize + 8].try_into().unwrap())
        }
        fn write_u16(&mut self, a: u64, v: u16) {
            self.0[a as usize..a as usize + 2].copy_from_slice(&v.to_le_bytes());
        }
        fn write_u32(&mut self, a: u64, v: u32) {
            self.0[a as usize..a as usize + 4].copy_from_slice(&v.to_le_bytes());
        }
        fn write_u64(&mut self, a: u64, v: u64) {
            self.0[a as usize..a as usize + 8].copy_from_slice(&v.to_le_bytes());
        }
        fn fence(&mut self) {}
    }

    /// A model of the device: consumes the available ring, follows each chain, reports `len` and completes it.
    struct Device {
        base: u64,
        layout: Layout,
        seen: u16,
        used: u16,
    }

    impl Device {
        fn new(base: u64, size: u16) -> Device {
            Device { base, layout: layout(size).unwrap(), seen: 0, used: 0 }
        }

        /// Process every available chain; `len_of` decides what the device claims to have written. Returns the chains seen
        /// as lists of `(address, length, flags)`.
        fn run(&mut self, ram: &mut Ram, len_of: impl Fn(&[(u64, u32, u16)]) -> u32) -> Vec<Vec<(u64, u32, u16)>> {
            let mut done = vec![];
            while self.seen != ram.read_u16(self.base + self.layout.avail + 2) {
                let slot = self.seen % self.layout.size;
                let head = ram.read_u16(self.base + self.layout.avail + 4 + 2 * u64::from(slot));
                let mut chain = vec![];
                let mut at = head;
                loop {
                    let d = self.base + 16 * u64::from(at);
                    let (address, length, flags, next) = (ram.read_u64(d), ram.read_u32(d + 8), ram.read_u16(d + 12), ram.read_u16(d + 14));
                    chain.push((address, length, flags));
                    assert!(chain.len() <= usize::from(self.layout.size), "a descriptor loop");
                    if flags & DESC_NEXT == 0 {
                        break;
                    }
                    at = next;
                }
                let entry = self.base + self.layout.used + 4 + 8 * u64::from(self.used % self.layout.size);
                ram.write_u32(entry, u32::from(head));
                ram.write_u32(entry + 4, len_of(&chain));
                self.used = self.used.wrapping_add(1);
                ram.write_u16(self.base + self.layout.used + 2, self.used);
                self.seen = self.seen.wrapping_add(1);
                done.push(chain);
            }
            done
        }
    }

    fn buf(address: u64, length: u32, device_writes: bool) -> Buffer {
        Buffer { address, length, device_writes }
    }

    #[test]
    fn layout_is_aligned_and_sized() {
        assert!(layout(0).is_none() && layout(3).is_none() && layout(65535).is_none());
        let l = layout(16).unwrap();
        assert_eq!((l.avail, l.used), (256, 256 + 6 + 32 + 2)); // 296 is already 4-aligned
        assert_eq!(l.used % 4, 0);
        assert_eq!(l.total, l.used + 6 + 128);
        let odd = layout(1).unwrap(); // 16 + 8 = 24 -> already aligned; with size 2: 32 + 10 = 42 -> 44
        assert_eq!(odd.used % 4, 0);
        assert_eq!(layout(2).unwrap().used, 44);
        for shift in 0..15 {
            let l = layout(1 << shift).unwrap();
            assert_eq!(l.used % 4, 0);
            assert!(l.avail % 2 == 0 && l.avail >= 16 * u64::from(l.size));
        }
    }

    #[test]
    fn one_request_round_trip() {
        let mut ram = Ram(vec![0; 4096]);
        let mut q = VirtQueue::<16>::new(&mut ram, 0, 16).unwrap();
        let head = q.push(&mut ram, &[buf(0x1000, 16, false), buf(0x2000, 512, true), buf(0x3000, 1, true)]).unwrap();
        assert_eq!((q.free_descriptors(), q.in_flight()), (13, 1));
        assert_eq!(q.pop_used(&mut ram), None, "the device has not answered");
        let mut device = Device::new(0, 16);
        let seen = device.run(&mut ram, |_| 513);
        assert_eq!(seen, vec![vec![(0x1000, 16, DESC_NEXT), (0x2000, 512, DESC_NEXT | DESC_WRITE), (0x3000, 1, DESC_WRITE)]]);
        assert_eq!(q.pop_used(&mut ram), Some((head, 513)));
        assert_eq!((q.free_descriptors(), q.in_flight()), (16, 0));
        assert_eq!(q.pop_used(&mut ram), None);
    }

    #[test]
    fn full_queue_and_bad_chains_are_refused_without_effect() {
        let mut ram = Ram(vec![0; 4096]);
        let mut q = VirtQueue::<4>::new(&mut ram, 0, 4).unwrap();
        assert_eq!(q.push(&mut ram, &[]), Err(QueueError::BadChain));
        assert_eq!(q.push(&mut ram, &[buf(1, 1, false); 5]), Err(QueueError::BadChain));
        q.push(&mut ram, &[buf(1, 1, false); 3]).unwrap();
        let before = ram.0.clone();
        assert_eq!(q.push(&mut ram, &[buf(2, 2, false); 2]), Err(QueueError::Full));
        assert_eq!(ram.0, before, "a refused chain writes nothing");
        assert_eq!(q.free_descriptors(), 1);
        q.push(&mut ram, &[buf(3, 3, true)]).unwrap();
        assert_eq!(q.free_descriptors(), 0);
        assert!(VirtQueue::<4>::new(&mut ram, 0, 8).is_none(), "bigger than the bookkeeping arrays");
        assert!(VirtQueue::<4>::new(&mut ram, 0, 3).is_none(), "not a power of two");
    }

    #[test]
    fn descriptors_never_leak_or_alias_under_random_traffic() {
        let mut ram = Ram(vec![0; 1 << 14]);
        let mut q = VirtQueue::<32>::new(&mut ram, 0, 32).unwrap();
        let mut device = Device::new(0, 32);
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut outstanding: std::collections::BTreeMap<u16, Vec<u64>> = Default::default();
        let mut tag = 0u64;
        for round in 0..20_000 {
            if rnd() % 3 != 0 {
                let count = 1 + (rnd() % 5) as usize;
                let chain: Vec<Buffer> = (0..count).map(|_| { tag += 1; buf(tag, 8, rnd() % 2 == 0) }).collect();
                match q.push(&mut ram, &chain) {
                    Ok(head) => {
                        assert!(!outstanding.contains_key(&head), "round {round}: head {head} is already in flight");
                        outstanding.insert(head, chain.iter().map(|b| b.address).collect());
                    }
                    Err(QueueError::Full) => assert!(q.free_descriptors() < count as u16),
                    Err(e) => panic!("{e:?}"),
                }
            }
            if rnd() % 2 == 0 {
                for chain in device.run(&mut ram, |c| c.len() as u32) {
                    assert!(!chain.is_empty());
                }
                while let Some((head, written)) = q.pop_used(&mut ram) {
                    let sent = outstanding.remove(&head).expect("completion of a chain that was never submitted");
                    assert_eq!(written as usize, sent.len());
                }
            }
            let held: u16 = outstanding.values().map(|c| c.len() as u16).sum();
            assert_eq!(q.free_descriptors() + held, 32, "round {round}: descriptors were lost or invented");
        }
        // drain: everything comes back and the whole ring is free again
        device.run(&mut ram, |_| 0);
        while q.pop_used(&mut ram).is_some() {}
        assert_eq!(q.free_descriptors(), 32);
    }

    #[test]
    fn the_free_running_indices_survive_wraparound() {
        let mut ram = Ram(vec![0; 4096]);
        let mut q = VirtQueue::<4>::new(&mut ram, 0, 4).unwrap();
        let mut device = Device::new(0, 4);
        for i in 0..70_000u32 {
            let head = q.push(&mut ram, &[buf(u64::from(i), 1, true)]).unwrap();
            device.run(&mut ram, |_| i);
            assert_eq!(q.checked_used_count(&ram), Some(1));
            assert_eq!(q.pop_used(&mut ram), Some((head, i)));
        }
        assert_eq!(q.in_flight(), 0);
    }

    #[test]
    fn used_snapshot_cannot_exceed_outstanding_chains() {
        let mut ram = Ram(vec![0; 4096]);
        let mut q = VirtQueue::<4>::new(&mut ram, 0, 4).unwrap();
        let used = q.layout().used;
        q.push(&mut ram, &[buf(256, 8, true), buf(264, 8, true)]).unwrap();
        assert_eq!(q.checked_used_count(&ram), Some(0));
        ram.write_u16(used + 2, 1);
        assert_eq!(q.checked_used_count(&ram), Some(1));
        ram.write_u16(used + 2, 2);
        assert_eq!(q.checked_used_count(&ram), None, "two descriptors are only one chain");
        ram.write_u16(used + 2, u16::MAX);
        assert_eq!(q.checked_used_count(&ram), None, "the index cannot move backwards");
        assert_eq!(q.free_descriptors(), 2);
    }

    #[test]
    fn a_batch_cannot_complete_the_same_unreposted_head_twice() {
        let mut ram = Ram(vec![0; 4096]);
        let mut q = VirtQueue::<4>::new(&mut ram, 0, 4).unwrap();
        let first = q.push(&mut ram, &[buf(256, 8, true)]).unwrap();
        q.push(&mut ram, &[buf(264, 8, true)]).unwrap();
        let used = q.layout().used;
        for entry in [used + 4, used + 12] {
            ram.write_u32(entry, u32::from(first));
            ram.write_u32(entry + 4, 8);
        }
        ram.write_u16(used + 2, 2);
        assert_eq!(q.checked_used_count(&ram), Some(2));
        assert_eq!(q.pop_used(&mut ram), Some((first, 8)));
        assert_eq!(q.pop_used(&mut ram), None);
        assert_eq!(q.free_descriptors(), 3);
    }

    #[test]
    fn a_completion_cannot_truncate_a_device_id_into_a_live_head() {
        let mut ram = Ram(vec![0; 4096]);
        let mut q = VirtQueue::<1>::new(&mut ram, 0, 1).unwrap();
        let head = q.push(&mut ram, &[buf(256, 16, true)]).unwrap();
        let used = q.layout().used;
        ram.write_u32(used + 4, u32::from(head) + 65536);
        ram.write_u32(used + 8, 16);
        ram.write_u16(used + 2, 1);
        assert_eq!(q.pop_used(&mut ram), None);
        assert_eq!(q.free_descriptors(), 0);
    }

    #[test]
    fn a_completion_nobody_asked_for_is_ignored() {
        let mut ram = Ram(vec![0; 4096]);
        let mut q = VirtQueue::<4>::new(&mut ram, 0, 4).unwrap();
        let l = q.layout();
        // forge a completion of descriptor 2 that was never submitted, and one with an out-of-range head
        ram.write_u32(l.used + 4, 2);
        ram.write_u32(l.used + 8, 99);
        ram.write_u32(l.used + 12, 77);
        ram.write_u32(l.used + 16, 99);
        ram.write_u16(l.used + 2, 2);
        assert_eq!(q.pop_used(&mut ram), None);
        assert_eq!(q.pop_used(&mut ram), None);
        assert_eq!(q.free_descriptors(), 4, "the free list was not corrupted");
        assert!(q.push(&mut ram, &[buf(1, 1, false); 4]).is_ok());
    }
}
