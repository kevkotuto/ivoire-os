//! Physical frame allocator: a bitmap over one zone, with poison-on-free and quarantine.
//!
//! Pure code (no `unsafe`, `core` only). Frame memory is reached through [`FrameMem`] so the host can test it
//! against a byte vector and the kernel can later swap in a direct-map translation (`phys_to_virt`).
//!
//! Four zone-relative bit planes, one bit per frame:
//! * `used`     — occupied: allocated, reserved, quarantined, or padding past the end of the zone;
//! * `reserved` — permanently unavailable (image, DTB, firmware ranges, quarantined frames);
//! * `poisoned` — the poison pattern is *guaranteed* present (0 = no check is made on allocation).

#![allow(dead_code)]

pub const FRAME: u64 = 4096;
pub const POISON: u64 = 0xdede_dede_dede_dede;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PmmError {
    Misaligned,
    OutOfZone,
    /// The frame is permanently reserved (kernel image, DTB, quarantine): never freeable.
    Reserved,
    /// Double free, or freeing a frame that is not allocated.
    NotAllocated,
    NoMemory,
    /// The bit-plane storage handed to `new` is too small for the zone.
    StorageTooSmall,
}

/// Access to the content of a frame by physical address.
pub trait FrameMem {
    /// Store `pattern` in every 64-bit word of the frame.
    fn fill(&mut self, pa: u64, pattern: u64);
    /// True if every 64-bit word of the frame equals `pattern`.
    fn verify(&self, pa: u64, pattern: u64) -> bool;
}

pub struct FrameAllocator<'a> {
    base: u64,
    frames: u64,
    used: &'a mut [u64],
    reserved: &'a mut [u64],
    poisoned: &'a mut [u64],
    free: u64,
    reserved_frames: u64,
    quarantined: u64,
    /// Invariant: every frame below `hint` is occupied, so `alloc` is exact first-fit and never misses a free frame.
    hint: u64,
    poison_on_free: bool,
    check_double_free: bool,
}

fn words(frames: u64) -> usize {
    frames.div_ceil(64) as usize
}

fn get(plane: &[u64], index: u64) -> bool {
    plane[(index / 64) as usize] >> (index % 64) & 1 == 1
}

fn set(plane: &mut [u64], index: u64, value: bool) {
    let (word, bit) = ((index / 64) as usize, index % 64);
    if value {
        plane[word] |= 1 << bit;
    } else {
        plane[word] &= !(1 << bit);
    }
}

impl<'a> FrameAllocator<'a> {
    /// Manage `frames` frames starting at `base` (frame aligned). Each plane needs `ceil(frames / 64)` words.
    pub fn new(
        base: u64,
        frames: u64,
        used: &'a mut [u64],
        reserved: &'a mut [u64],
        poisoned: &'a mut [u64],
    ) -> Result<FrameAllocator<'a>, PmmError> {
        if base % FRAME != 0 {
            return Err(PmmError::Misaligned);
        }
        let needed = words(frames);
        if used.len() < needed || reserved.len() < needed || poisoned.len() < needed {
            return Err(PmmError::StorageTooSmall);
        }
        if frames.checked_mul(FRAME).and_then(|bytes| base.checked_add(bytes)).is_none() {
            return Err(PmmError::OutOfZone);
        }
        for plane in [&mut *used, &mut *reserved, &mut *poisoned] {
            for word in plane.iter_mut() {
                *word = 0;
            }
        }
        // Padding bits past the end of the zone are "occupied" so the scan can never leave the zone.
        for index in frames..(needed as u64 * 64) {
            set(used, index, true);
        }
        Ok(FrameAllocator {
            base, frames, used, reserved, poisoned,
            free: frames, reserved_frames: 0, quarantined: 0, hint: 0,
            poison_on_free: true, check_double_free: true,
        })
    }

    pub fn base(&self) -> u64 { self.base }
    pub fn frames(&self) -> u64 { self.frames }
    pub fn end(&self) -> u64 { self.base + self.frames * FRAME }
    pub fn free_frames(&self) -> u64 { self.free }
    pub fn reserved_frames(&self) -> u64 { self.reserved_frames }
    pub fn quarantined_frames(&self) -> u64 { self.quarantined }

    /// Negative-control knobs. Both default to `true`; turning one off makes the matching defence disappear.
    pub fn set_checks(&mut self, poison_on_free: bool, check_double_free: bool) {
        self.poison_on_free = poison_on_free;
        self.check_double_free = check_double_free;
    }

    fn index(&self, pa: u64) -> Result<u64, PmmError> {
        if pa % FRAME != 0 {
            return Err(PmmError::Misaligned);
        }
        if pa < self.base || pa >= self.end() {
            return Err(PmmError::OutOfZone);
        }
        Ok((pa - self.base) / FRAME)
    }

    pub fn is_free(&self, pa: u64) -> bool {
        self.index(pa).is_ok_and(|i| !get(self.used, i))
    }

    pub fn is_reserved(&self, pa: u64) -> bool {
        self.index(pa).is_ok_and(|i| get(self.reserved, i))
    }

    /// Permanently reserve `[start, end)` (clipped to the zone). Allocated frames in the range become reserved too.
    pub fn reserve(&mut self, start: u64, end: u64) {
        let (start, end) = (start.max(self.base), end.min(self.end()));
        if start >= end {
            return;
        }
        let first = (start - self.base) / FRAME;
        let last = (end - self.base).div_ceil(FRAME);
        for index in first..last {
            if !get(self.reserved, index) {
                set(self.reserved, index, true);
                self.reserved_frames += 1;
            }
            if !get(self.used, index) {
                set(self.used, index, true);
                self.free -= 1;
            }
            set(self.poisoned, index, false);
        }
    }

    /// Check the poison pattern of a free frame. A damaged frame (written to after `free`) is quarantined for good
    /// and the check reports `false`; callers move on to another frame, so one bad frame never fails an allocation.
    fn verify_or_quarantine(&mut self, index: u64, mem: &impl FrameMem) -> bool {
        if get(self.poisoned, index) && !mem.verify(self.base + index * FRAME, POISON) {
            set(self.used, index, true);
            set(self.reserved, index, true);
            set(self.poisoned, index, false);
            self.free -= 1;
            self.reserved_frames += 1;
            self.quarantined += 1;
            return false;
        }
        true
    }

    fn take(&mut self, index: u64) {
        set(self.used, index, true);
        set(self.poisoned, index, false);
        self.free -= 1;
    }

    /// One frame. Its content is the poison pattern (or arbitrary if it was never freed): use `alloc_zeroed`
    /// when zeroes are needed, e.g. for page tables. Damaged free frames met on the way are quarantined.
    pub fn alloc(&mut self, mem: &impl FrameMem) -> Result<u64, PmmError> {
        loop {
            let index = self.find_free(self.hint, 1).ok_or(PmmError::NoMemory)?;
            // Everything up to and including `index` is occupied afterwards, whichever way the check goes.
            self.hint = index + 1;
            if self.verify_or_quarantine(index, mem) {
                self.take(index);
                return Ok(self.base + index * FRAME);
            }
        }
    }

    pub fn alloc_zeroed(&mut self, mem: &mut impl FrameMem) -> Result<u64, PmmError> {
        let pa = self.alloc(mem)?;
        mem.fill(pa, 0);
        Ok(pa)
    }

    /// `count` physically contiguous frames, first fit. Frames are marked only once the whole run has been verified;
    /// a damaged frame found while verifying is quarantined and the search restarts.
    pub fn alloc_contiguous(&mut self, count: u64, mem: &impl FrameMem) -> Result<u64, PmmError> {
        if count == 0 || count > self.frames {
            return Err(PmmError::NoMemory);
        }
        'search: loop {
            let start = self.find_free(0, count).ok_or(PmmError::NoMemory)?;
            for index in start..start + count {
                if !self.verify_or_quarantine(index, mem) {
                    continue 'search;
                }
            }
            for index in start..start + count {
                self.take(index);
            }
            // `hint` is untouched on purpose: free frames may exist below `start` (the run search began at 0).
            return Ok(self.base + start * FRAME);
        }
    }

    /// First index `>= from` beginning a run of `count` free frames.
    fn find_free(&self, from: u64, count: u64) -> Option<u64> {
        if count == 0 || count > self.frames {
            return None;
        }
        let mut index = from;
        while index <= self.frames - count {
            // Skip full words quickly.
            if index % 64 == 0 && self.used[(index / 64) as usize] == u64::MAX {
                index += 64;
                continue;
            }
            match (0..count).find(|&offset| get(self.used, index + offset)) {
                None => return Some(index),
                Some(offset) => index += offset + 1,
            }
        }
        None
    }

    pub fn free(&mut self, pa: u64, mem: &mut impl FrameMem) -> Result<(), PmmError> {
        let index = self.index(pa)?;
        // Reserved frames are rejected before any access to their memory (the DTB zone is not even mapped).
        if get(self.reserved, index) {
            return Err(PmmError::Reserved);
        }
        if self.check_double_free && !get(self.used, index) {
            return Err(PmmError::NotAllocated);
        }
        if self.poison_on_free {
            mem.fill(pa, POISON);
        }
        set(self.poisoned, index, self.poison_on_free);
        if !get(self.used, index) {
            // Only reachable with the double-free defence disabled: keep the counters honest anyway.
            self.free -= 1;
        }
        set(self.used, index, false);
        self.free += 1;
        if index < self.hint {
            self.hint = index;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Host memory model: a byte vector standing for the zone, initialised with noise.
    struct VecMem {
        base: u64,
        bytes: Vec<u8>,
    }

    impl VecMem {
        fn new(base: u64, frames: u64, noise: u8) -> VecMem {
            VecMem { base, bytes: (0..frames * FRAME).map(|i| (i as u8).wrapping_mul(31).wrapping_add(noise)).collect() }
        }
        fn word(&self, pa: u64, index: u64) -> u64 {
            let at = (pa - self.base + index * 8) as usize;
            u64::from_le_bytes(self.bytes[at..at + 8].try_into().unwrap())
        }
        fn poke(&mut self, pa: u64, index: u64, value: u64) {
            let at = (pa - self.base + index * 8) as usize;
            self.bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
    }

    impl FrameMem for VecMem {
        fn fill(&mut self, pa: u64, pattern: u64) {
            for index in 0..FRAME / 8 {
                self.poke(pa, index, pattern);
            }
        }
        fn verify(&self, pa: u64, pattern: u64) -> bool {
            (0..FRAME / 8).all(|index| self.word(pa, index) == pattern)
        }
    }

    struct Planes([Vec<u64>; 3]);
    impl Planes {
        fn new(frames: u64) -> Planes {
            Planes([vec![0; words(frames).max(1)], vec![0; words(frames).max(1)], vec![0; words(frames).max(1)]])
        }
        fn allocator(&mut self, base: u64, frames: u64) -> FrameAllocator<'_> {
            let [a, b, c] = &mut self.0;
            FrameAllocator::new(base, frames, a, b, c).unwrap()
        }
    }

    const BASE: u64 = 0x4010_0000;

    #[test]
    fn basic_cycle_and_exhaustion() {
        for frames in [1u64, 2, 63, 64, 65, 130, 1000] {
            let mut planes = Planes::new(frames);
            let mut mem = VecMem::new(BASE, frames, 7);
            let mut pmm = planes.allocator(BASE, frames);
            let mut got = vec![];
            for _ in 0..frames {
                got.push(pmm.alloc(&mem).unwrap());
            }
            assert_eq!(pmm.alloc(&mem), Err(PmmError::NoMemory), "frames={frames}");
            assert_eq!(pmm.free_frames(), 0);
            let mut sorted = got.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len() as u64, frames);
            assert!(got.iter().all(|&pa| pa % FRAME == 0 && pa >= BASE && pa < BASE + frames * FRAME));
            for &pa in &got {
                pmm.free(pa, &mut mem).unwrap();
            }
            assert_eq!(pmm.free_frames(), frames);
            assert!(pmm.alloc(&mem).is_ok());
        }
    }

    #[test]
    fn errors_are_typed_and_checked_before_touching_memory() {
        let mut planes = Planes::new(16);
        let mut mem = VecMem::new(BASE, 16, 3);
        let mut pmm = planes.allocator(BASE, 16);
        pmm.reserve(BASE, BASE + 3 * FRAME);
        assert_eq!(pmm.free(BASE + 1, &mut mem), Err(PmmError::Misaligned));
        assert_eq!(pmm.free(BASE - FRAME, &mut mem), Err(PmmError::OutOfZone));
        assert_eq!(pmm.free(BASE + 16 * FRAME, &mut mem), Err(PmmError::OutOfZone));
        let snapshot = mem.bytes.clone();
        assert_eq!(pmm.free(BASE + FRAME, &mut mem), Err(PmmError::Reserved));
        assert_eq!(mem.bytes, snapshot, "a rejected free must not touch memory");
        assert_eq!(pmm.free(BASE + 5 * FRAME, &mut mem), Err(PmmError::NotAllocated)); // never allocated
        let a = pmm.alloc(&mem).unwrap();
        assert_eq!(a, BASE + 3 * FRAME, "reserved frames are skipped");
        pmm.free(a, &mut mem).unwrap();
        assert_eq!(pmm.free(a, &mut mem), Err(PmmError::NotAllocated)); // double free
        assert_eq!(pmm.reserved_frames(), 3);
        assert_eq!(pmm.free_frames(), 13);
        assert_eq!(FrameAllocator::new(BASE + 8, 4, &mut [0], &mut [0], &mut [0]).err(), Some(PmmError::Misaligned));
        assert_eq!(FrameAllocator::new(BASE, 65, &mut [0], &mut [0, 0], &mut [0, 0]).err(), Some(PmmError::StorageTooSmall));
    }

    #[test]
    fn poison_is_written_verified_and_quarantines_corruption() {
        let mut planes = Planes::new(8);
        let mut mem = VecMem::new(BASE, 8, 9);
        let mut pmm = planes.allocator(BASE, 8);
        let a = pmm.alloc(&mem).unwrap();
        mem.fill(a, 0x5a5a_5a5a_5a5a_5a5a);
        pmm.free(a, &mut mem).unwrap();
        assert!((0..512).all(|i| mem.word(a, i) == POISON));
        // Write the very last word after free (non-poison): that frame is quarantined, never handed out, and the
        // allocation that met it still succeeds with another frame.
        mem.poke(a, 511, 0x1234);
        let b = pmm.alloc(&mem).unwrap();
        assert_ne!(a, b);
        assert_eq!(pmm.quarantined_frames(), 1);
        assert_eq!(pmm.free_frames(), 6);
        assert!(!pmm.is_free(a) && pmm.is_reserved(a));
        assert_eq!(pmm.free(a, &mut mem), Err(PmmError::Reserved));
        // Control: free then re-allocate without writing succeeds.
        pmm.free(b, &mut mem).unwrap();
        assert_eq!(pmm.alloc(&mem), Ok(b));
    }

    #[test]
    fn reserve_rounds_outwards_and_huge_counts_do_not_overflow() {
        let mut planes = Planes::new(16);
        let mem = VecMem::new(BASE, 16, 8);
        let mut pmm = planes.allocator(BASE, 16);
        pmm.reserve(BASE + 1, BASE + FRAME + 1); // touches frames 0 and 1
        assert_eq!(pmm.reserved_frames(), 2);
        pmm.reserve(BASE + 14 * FRAME + 5, BASE + 40 * FRAME); // clipped to the zone: frames 14 and 15
        assert_eq!(pmm.reserved_frames(), 4);
        pmm.reserve(BASE - 5 * FRAME, BASE); // entirely below: nothing
        pmm.reserve(BASE + 5 * FRAME, BASE + 5 * FRAME); // empty: nothing
        assert_eq!(pmm.reserved_frames(), 4);
        assert_eq!(pmm.free_frames(), 12);
        assert_eq!(pmm.alloc(&mem), Ok(BASE + 2 * FRAME));
        assert_eq!(pmm.alloc_contiguous(u64::MAX, &mem), Err(PmmError::NoMemory));
    }

    #[test]
    fn disabled_poison_means_no_check_and_no_false_positive() {
        let mut planes = Planes::new(8);
        let mut mem = VecMem::new(BASE, 8, 5);
        let mut pmm = planes.allocator(BASE, 8);
        pmm.set_checks(false, true);
        let a = pmm.alloc(&mem).unwrap();
        mem.fill(a, 0x77);
        pmm.free(a, &mut mem).unwrap();
        assert_eq!(mem.word(a, 0), 0x77, "no pattern was written");
        assert_eq!(pmm.alloc(&mem), Ok(a), "and no pattern is demanded: no false Corrupted");
    }

    #[test]
    fn contiguous_allocation_is_atomic() {
        let mut planes = Planes::new(40);
        let mut mem = VecMem::new(BASE, 40, 1);
        let mut pmm = planes.allocator(BASE, 40);
        let singles: Vec<u64> = (0..40).map(|_| pmm.alloc(&mem).unwrap()).collect();
        for (i, &pa) in singles.iter().enumerate() {
            if i % 2 == 0 {
                pmm.free(pa, &mut mem).unwrap();
            }
        }
        let before = pmm.free_frames();
        assert_eq!(pmm.alloc_contiguous(2, &mem), Err(PmmError::NoMemory));
        assert_eq!(pmm.free_frames(), before, "failure leaves counters untouched");
        for (i, &pa) in singles.iter().enumerate() {
            if i % 2 == 1 {
                pmm.free(pa, &mut mem).unwrap();
            }
        }
        let run = pmm.alloc_contiguous(32, &mem).unwrap();
        assert_eq!(run, BASE);
        assert_eq!(pmm.free_frames(), 8);
        // A damaged frame in the middle of the run: nothing is allocated, the bad frame is quarantined.
        let mut planes = Planes::new(16);
        let mut mem = VecMem::new(BASE, 16, 2);
        let mut pmm = planes.allocator(BASE, 16);
        let all: Vec<u64> = (0..16).map(|_| pmm.alloc(&mem).unwrap()).collect();
        for &pa in &all {
            pmm.free(pa, &mut mem).unwrap();
        }
        mem.poke(BASE + 5 * FRAME, 100, 1);
        assert_eq!(pmm.alloc_contiguous(8, &mem), Ok(BASE + 6 * FRAME), "restarts after the quarantine");
        assert_eq!(pmm.free_frames(), 16 - 1 - 8);
        assert_eq!(pmm.quarantined_frames(), 1);
        assert!(pmm.is_reserved(BASE + 5 * FRAME));
        for count in [0, 17, 1 << 20, u64::MAX, u64::MAX - 1, 1 << 63] {
            assert_eq!(pmm.alloc_contiguous(count, &mem), Err(PmmError::NoMemory), "count={count}");
        }
        assert_eq!(pmm.free_frames(), 7);
    }

    #[test]
    fn disabled_double_free_check_keeps_counters_honest_but_loses_the_error() {
        let mut planes = Planes::new(8);
        let mut mem = VecMem::new(BASE, 8, 4);
        let mut pmm = planes.allocator(BASE, 8);
        pmm.set_checks(true, false);
        let a = pmm.alloc(&mem).unwrap();
        pmm.free(a, &mut mem).unwrap();
        assert_eq!(pmm.free(a, &mut mem), Ok(()), "the control: no error is reported");
        assert_eq!(pmm.free_frames(), 8);
    }

    /// Reference model: which frames are free, which hold an armed (guaranteed) poison pattern, and which of
    /// those were damaged. Only an armed frame can be caught: a never-freed frame has no pattern to check.
    #[test]
    fn fuzz_against_a_model() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for frames in [1u64, 5, 63, 64, 65, 200, 1000] {
            for poison in [true, false] {
                let mut planes = Planes::new(frames);
                let mut mem = VecMem::new(BASE, frames, frames as u8);
                let mut pmm = planes.allocator(BASE, frames);
                pmm.set_checks(poison, true);
                let reserved_prefix = frames / 7;
                pmm.reserve(BASE, BASE + reserved_prefix * FRAME);
                let n_frames = frames as usize;
                let mut free: Vec<bool> = (0..frames).map(|i| i >= reserved_prefix).collect();
                let mut armed = vec![false; n_frames];
                let mut dirty = vec![false; n_frames];
                let mut quarantined = vec![false; n_frames];
                let bad = |armed: &Vec<bool>, dirty: &Vec<bool>, i: usize| armed[i] && dirty[i];
                for _ in 0..10_000 {
                    match next() % 6 {
                        0 | 1 => {
                            // Model: quarantine every damaged armed free frame met before the first clean one.
                            let mut expected = None;
                            for i in 0..n_frames {
                                if !free[i] {
                                    continue;
                                }
                                if bad(&armed, &dirty, i) {
                                    free[i] = false;
                                    armed[i] = false;
                                    quarantined[i] = true;
                                } else {
                                    expected = Some(i);
                                    break;
                                }
                            }
                            match pmm.alloc(&mem) {
                                Ok(pa) => {
                                    let i = ((pa - BASE) / FRAME) as usize;
                                    assert_eq!(Some(i), expected, "first clean fit");
                                    free[i] = false;
                                    armed[i] = false;
                                    dirty[i] = false;
                                }
                                Err(PmmError::NoMemory) => assert!(expected.is_none(), "NoMemory with a clean free frame, frames={frames}"),
                                Err(other) => panic!("{other:?}"),
                            }
                        }
                        2 => {
                            let n = 1 + next() % 5;
                            // Model: find the first run; quarantine its first damaged frame and retry; else take it.
                            let taken = loop {
                                let run = (0..frames).find(|&s| s + n <= frames && (s..s + n).all(|i| free[i as usize]));
                                let Some(s) = run else { break None };
                                match (s..s + n).find(|&i| bad(&armed, &dirty, i as usize)) {
                                    Some(culprit) => {
                                        free[culprit as usize] = false;
                                        armed[culprit as usize] = false;
                                        quarantined[culprit as usize] = true;
                                    }
                                    None => break Some(s),
                                }
                            };
                            match (pmm.alloc_contiguous(n, &mem), taken) {
                                (Ok(pa), Some(s)) => {
                                    assert_eq!((pa - BASE) / FRAME, s, "first fit");
                                    for i in s..s + n {
                                        free[i as usize] = false;
                                        armed[i as usize] = false;
                                        dirty[i as usize] = false;
                                    }
                                }
                                (Err(PmmError::NoMemory), None) => {}
                                (other, model) => panic!("{other:?} vs model {model:?}"),
                            }
                        }
                        3 | 4 => {
                            let i = (next() % frames) as usize;
                            let result = pmm.free(BASE + i as u64 * FRAME, &mut mem);
                            if (i as u64) < reserved_prefix || quarantined[i] {
                                assert_eq!(result, Err(PmmError::Reserved));
                            } else if free[i] {
                                assert_eq!(result, Err(PmmError::NotAllocated));
                            } else {
                                assert_eq!(result, Ok(()));
                                free[i] = true;
                                armed[i] = poison;
                                dirty[i] = false; // `free` rewrote the pattern
                            }
                        }
                        _ => {
                            // A write after free (or into a never-used free frame, which cannot be detected).
                            if let Some(i) = (0..n_frames).filter(|&i| free[i]).nth((next() % 4) as usize) {
                                mem.poke(BASE + i as u64 * FRAME, next() % 512, next() | 1);
                                dirty[i] = true;
                            }
                        }
                    }
                    assert_eq!(pmm.free_frames(), free.iter().filter(|&&f| f).count() as u64, "free counter, frames={frames}");
                    assert_eq!(pmm.quarantined_frames(), quarantined.iter().filter(|&&q| q).count() as u64);
                }
            }
        }
    }
}
