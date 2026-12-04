//! Software walk of a user page-table tree and `copy_from_user` / `copy_to_user`.
//!
//! Pure code (`core` only, no `unsafe`, no `crate::` imports) so it runs on the host against a simulated memory
//! (`rustc --test`). The kernel instantiates `PhysMem` over the direct map. The descriptor fields are decoded here with
//! their own bit positions (not shared with the encoder in `pagetable.rs`): a mistake in one is not mirrored in the other.
//!
//! Contract (single CPU): `translate_range` walks the tree once and returns the physical chunks of the whole range; the
//! copy then runs over exactly those chunks. Nothing is copied unless the entire range was validated, so a failing call
//! has no partial effect. Callers must not free or remap frames between the walk and the copy (IRQs masked or no
//! preemption point between them; with SMP this becomes a lock, see the lot-7 limits).

/// User virtual addresses are 39 bits wide (T0SZ = 25). Single source of truth for the walker.
pub const VA_BITS: u32 = 39;
pub const PAGE: u64 = 4096;
/// Longest range one call may copy: bounds the work done with IRQs masked.
pub const MAX_COPY: usize = 4096;
/// A range of `MAX_COPY` bytes touches at most this many pages.
const MAX_CHUNKS: usize = MAX_COPY / PAGE as usize + 1;

const ADDRESS_MASK: u64 = 0x0000_ffff_ffff_f000;
const VALID: u64 = 1 << 0;
const NOT_BLOCK: u64 = 1 << 1; // table (levels 1-2) or page (level 3) when set
const ATTR_INDEX: (u32, u64) = (2, 0b111);
const ATTR_NORMAL: u64 = 1; // MAIR index 1 = Normal write-back (see `pagetable.rs`)
const AP_EL0: u64 = 1 << 6; // AP[1]: accessible at EL0
const AP_RDONLY: u64 = 1 << 7; // AP[2]: read only
const AF: u64 = 1 << 10;
const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;
const TABLE_AP: u64 = 0b11 << 61; // APTable
const TABLE_UXN: u64 = 1 << 60;
const TABLE_PXN: u64 = 1 << 59;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Exec,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Address at or above 2^39, below the first user page, or arithmetic overflow.
    OutOfRange,
    TooLong,
    NotMapped,
    /// Mapped, but not for this access (kernel page, read-only, no-execute).
    Permission,
    /// Descriptor the kernel never builds: block at a leaf level, `AF = 0`, non-Normal memory, restricting table bits.
    BadDescriptor,
    /// The descriptor points outside the RAM the frame allocator manages.
    NotRam,
}

pub trait PhysMem {
    /// Read the 8-byte table entry at `pa` (None: not readable memory).
    fn read_u64(&self, pa: u64) -> Option<u64>;
    /// True when the frame at `pa` belongs to RAM managed by the frame allocator.
    fn is_ram_frame(&self, pa: u64) -> bool;
    fn read(&self, pa: u64, out: &mut [u8]);
    fn write(&mut self, pa: u64, data: &[u8]);
}

/// First user page. Page 0 is never mapped.
pub const USER_MIN: u64 = PAGE;

fn check_va(va: u64) -> Result<(), Fault> {
    if va < USER_MIN || va >> VA_BITS != 0 { Err(Fault::OutOfRange) } else { Ok(()) }
}

/// Walk the tree for the page containing `va` and return the physical address of the page (not of the byte).
pub fn translate_page<M: PhysMem>(mem: &M, root: u64, va: u64, access: Access) -> Result<u64, Fault> {
    check_va(va)?;
    if root % PAGE != 0 || !mem.is_ram_frame(root) {
        return Err(Fault::NotRam);
    }
    let mut table = root;
    let indices = [(va >> 30) & 511, (va >> 21) & 511, (va >> 12) & 511];
    for (level, index) in indices.iter().enumerate() {
        let entry = mem.read_u64(table + index * 8).ok_or(Fault::NotMapped)?; // `table` is page aligned RAM, index < 512
        if entry & VALID == 0 {
            return Err(Fault::NotMapped);
        }
        if entry & NOT_BLOCK == 0 {
            return Err(Fault::BadDescriptor); // blocks are never used for user memory
        }
        let next = entry & ADDRESS_MASK;
        if level < 2 {
            if entry & (TABLE_AP | TABLE_UXN | TABLE_PXN) != 0 {
                return Err(Fault::BadDescriptor);
            }
            if !mem.is_ram_frame(next) {
                return Err(Fault::NotRam);
            }
            table = next;
            continue;
        }
        if entry & AF == 0 || (entry >> ATTR_INDEX.0) & ATTR_INDEX.1 != ATTR_NORMAL {
            return Err(Fault::BadDescriptor);
        }
        if entry & AP_EL0 == 0 {
            return Err(Fault::Permission);
        }
        match access {
            Access::Read => {}
            Access::Write if entry & AP_RDONLY != 0 => return Err(Fault::Permission),
            Access::Write => {}
            Access::Exec if entry & UXN != 0 => return Err(Fault::Permission),
            Access::Exec => {}
        }
        // Writable and executable at once is never built (and SCTLR.WXN would refuse to run it): the walker agrees.
        if entry & AP_RDONLY == 0 && entry & UXN == 0 {
            return Err(Fault::BadDescriptor);
        }
        // A user page the kernel could also execute would break the PXN rule.
        if entry & PXN == 0 {
            return Err(Fault::BadDescriptor);
        }
        if !mem.is_ram_frame(next) {
            return Err(Fault::NotRam);
        }
        return Ok(next);
    }
    unreachable!("the walk returns at level 3")
}

/// The physical pieces of `[va, va + len)`, in order. `len == 0` is an empty range whatever `va` is.
#[derive(Clone, Copy, Debug)]
pub struct Chunks {
    pieces: [(u64, usize); MAX_CHUNKS],
    count: usize,
}

impl Chunks {
    pub fn as_slice(&self) -> &[(u64, usize)] {
        &self.pieces[..self.count]
    }
}

/// Validate and translate the whole range with a single walk per page.
pub fn translate_range<M: PhysMem>(mem: &M, root: u64, va: u64, len: usize, access: Access) -> Result<Chunks, Fault> {
    let mut chunks = Chunks { pieces: [(0, 0); MAX_CHUNKS], count: 0 };
    if len == 0 {
        return Ok(chunks);
    }
    if len > MAX_COPY {
        return Err(Fault::TooLong);
    }
    let end = va.checked_add(len as u64).ok_or(Fault::OutOfRange)?;
    check_va(va)?;
    if end > 1 << VA_BITS {
        return Err(Fault::OutOfRange);
    }
    let mut cursor = va;
    while cursor < end {
        let page = translate_page(mem, root, cursor & !(PAGE - 1), access)?;
        let offset = cursor & (PAGE - 1);
        let piece = core::cmp::min(PAGE - offset, end - cursor) as usize;
        chunks.pieces[chunks.count] = (page + offset, piece);
        chunks.count += 1;
        cursor += piece as u64;
    }
    Ok(chunks)
}

pub fn copy_from_user<M: PhysMem>(mem: &M, root: u64, va: u64, out: &mut [u8]) -> Result<(), Fault> {
    let chunks = translate_range(mem, root, va, out.len(), Access::Read)?;
    let mut done = 0;
    for &(pa, size) in chunks.as_slice() {
        mem.read(pa, &mut out[done..done + size]);
        done += size;
    }
    Ok(())
}

pub fn copy_to_user<M: PhysMem>(mem: &mut M, root: u64, va: u64, data: &[u8]) -> Result<(), Fault> {
    let chunks = translate_range(mem, root, va, data.len(), Access::Write)?;
    let mut done = 0;
    for &(pa, size) in chunks.as_slice() {
        mem.write(pa, &data[done..done + size]);
        done += size;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const RAM_LO: u64 = 0x4000_0000;
    const RAM_HI: u64 = 0x4800_0000;

    #[derive(Default)]
    struct Sim {
        pages: HashMap<u64, Vec<u8>>,
        next: u64,
    }

    impl Sim {
        fn new() -> Sim {
            Sim { pages: HashMap::new(), next: RAM_LO + 0x10_0000 }
        }
        fn frame(&mut self) -> u64 {
            let pa = self.next;
            self.next += PAGE;
            self.pages.insert(pa, vec![0; PAGE as usize]);
            pa
        }
        fn put(&mut self, table: u64, index: u64, value: u64) {
            let page = self.pages.get_mut(&table).unwrap();
            page[(index * 8) as usize..(index * 8 + 8) as usize].copy_from_slice(&value.to_le_bytes());
        }
        fn get(&self, table: u64, index: u64) -> u64 {
            let page = &self.pages[&table];
            u64::from_le_bytes(page[(index * 8) as usize..(index * 8 + 8) as usize].try_into().unwrap())
        }
        /// Test-local encoder with literal bit values (independent of the kernel's encoder and of the decoder's names).
        fn map(&mut self, root: u64, va: u64, descriptor_flags: u64) -> u64 {
            let (i1, i2, i3) = ((va >> 30) & 511, (va >> 21) & 511, (va >> 12) & 511);
            let mut table = root;
            for index in [i1, i2] {
                let entry = self.get(table, index);
                table = if entry & 1 == 0 {
                    let next = self.frame();
                    self.put(table, index, next | 0b11);
                    next
                } else {
                    entry & 0x0000_ffff_ffff_f000
                };
            }
            let frame = self.frame();
            self.put(table, i3, frame | descriptor_flags);
            frame
        }
    }

    impl PhysMem for Sim {
        fn read_u64(&self, pa: u64) -> Option<u64> {
            let base = pa & !(PAGE - 1);
            let page = self.pages.get(&base)?;
            let o = (pa - base) as usize;
            Some(u64::from_le_bytes(page[o..o + 8].try_into().unwrap()))
        }
        fn is_ram_frame(&self, pa: u64) -> bool {
            (RAM_LO..RAM_HI).contains(&pa) && pa % PAGE == 0
        }
        fn read(&self, pa: u64, out: &mut [u8]) {
            let base = pa & !(PAGE - 1);
            let o = (pa - base) as usize;
            out.copy_from_slice(&self.pages[&base][o..o + out.len()]);
        }
        fn write(&mut self, pa: u64, data: &[u8]) {
            let base = pa & !(PAGE - 1);
            let o = (pa - base) as usize;
            self.pages.get_mut(&base).unwrap()[o..o + data.len()].copy_from_slice(data);
        }
    }

    // page = valid|page(0b11) ; AttrIndx 1 << 2 ; SH inner 0b11 << 8 ; AF 1 << 10 ; nG 1 << 11
    const BASE: u64 = 0b11 | (1 << 2) | (0b11 << 8) | (1 << 10) | (1 << 11);
    const RW: u64 = BASE | (1 << 6) | (1 << 53) | (1 << 54); // AP=01 (EL0 rw), PXN, UXN
    const RO: u64 = BASE | (1 << 6) | (1 << 7) | (1 << 53) | (1 << 54);
    const RX: u64 = BASE | (1 << 6) | (1 << 7) | (1 << 53);
    const KERNEL_ONLY: u64 = BASE | (1 << 53) | (1 << 54); // AP[1] = 0

    fn setup() -> (Sim, u64) {
        let mut sim = Sim::new();
        let root = sim.frame();
        (sim, root)
    }

    #[test]
    fn single_and_multi_page_round_trip() {
        let (mut sim, root) = setup();
        for page in 0..3u64 {
            sim.map(root, 0x40_0000 + page * PAGE, RW);
        }
        for (va, len) in [(0x40_0000u64, 1usize), (0x40_0ff0, 0x20), (0x40_0fff, 2), (0x40_0000, 4096), (0x40_0800, 4096)] {
            let data: Vec<u8> = (0..len).map(|i| (i * 7 + 1) as u8).collect();
            copy_to_user(&mut sim, root, va, &data).unwrap();
            let mut back = vec![0; len];
            copy_from_user(&sim, root, va, &mut back).unwrap();
            assert_eq!(back, data, "va {va:#x} len {len}");
        }
    }

    #[test]
    fn a_range_with_an_unmapped_page_fails_without_any_write() {
        let (mut sim, root) = setup();
        sim.map(root, 0x40_0000, RW);
        sim.map(root, 0x40_2000, RW); // 0x40_1000 left unmapped
        let before = sim.pages.clone();
        assert_eq!(copy_to_user(&mut sim, root, 0x40_0f00, &[0xAA; 0x400]), Err(Fault::NotMapped));
        assert_eq!(copy_to_user(&mut sim, root, 0x40_0800, &[0xAA; 4096]), Err(Fault::NotMapped));
        assert_eq!(sim.pages, before, "no byte may change");
        // the mirror case: valid last page, invalid first
        assert_eq!(copy_to_user(&mut sim, root, 0x40_1f00, &[0xBB; 0x200]), Err(Fault::NotMapped));
        assert_eq!(sim.pages, before);
    }

    #[test]
    fn permissions_per_access() {
        let (mut sim, root) = setup();
        sim.map(root, 0x40_0000, RO);
        sim.map(root, 0x40_1000, RX);
        sim.map(root, 0x40_2000, KERNEL_ONLY);
        let mut one = [0u8; 1];
        assert!(copy_from_user(&sim, root, 0x40_0000, &mut one).is_ok());
        assert!(copy_from_user(&sim, root, 0x40_1000, &mut one).is_ok());
        assert_eq!(copy_to_user(&mut sim, root, 0x40_0000, &[1]), Err(Fault::Permission));
        assert_eq!(copy_to_user(&mut sim, root, 0x40_1000, &[1]), Err(Fault::Permission));
        assert_eq!(copy_from_user(&sim, root, 0x40_2000, &mut one), Err(Fault::Permission));
        assert_eq!(copy_to_user(&mut sim, root, 0x40_2000, &[1]), Err(Fault::Permission));
        assert!(translate_page(&sim, root, 0x40_1000, Access::Exec).is_ok());
        assert_eq!(translate_page(&sim, root, 0x40_0000, Access::Exec), Err(Fault::Permission));
    }

    #[test]
    fn addresses_are_checked_before_any_index_is_computed() {
        let (mut sim, root) = setup();
        sim.map(root, 0x1000, RW);
        let mut one = [0u8; 1];
        // 2^39 + 0x1000 must not alias 0x1000
        assert_eq!(copy_from_user(&sim, root, (1 << 39) + 0x1000, &mut one), Err(Fault::OutOfRange));
        assert_eq!(translate_page(&sim, root, (1 << 39) + 0x1000, Access::Read), Err(Fault::OutOfRange)); // the page walk itself
        assert_eq!(translate_page(&sim, root, 0x1000, Access::Read).is_ok(), true);
        assert_eq!(copy_from_user(&sim, root, 0, &mut one), Err(Fault::OutOfRange)); // page 0
        assert_eq!(copy_from_user(&sim, root, 0xfff, &mut one), Err(Fault::OutOfRange));
        assert_eq!(copy_from_user(&sim, root, 0xffff_ff80_0000_1000, &mut one), Err(Fault::OutOfRange)); // kernel half
        assert_eq!(copy_from_user(&sim, root, u64::MAX, &mut one), Err(Fault::OutOfRange));
        assert_eq!(translate_range(&sim, root, u64::MAX - 3, 8, Access::Read).unwrap_err(), Fault::OutOfRange);
        // the range may not cross the top of the space
        assert_eq!(translate_range(&sim, root, (1 << 39) - 4, 8, Access::Read).unwrap_err(), Fault::OutOfRange);
        assert_eq!(translate_range(&sim, root, 0x1000, MAX_COPY + 1, Access::Read).unwrap_err(), Fault::TooLong);
        assert_eq!(translate_range(&sim, root, 0x1000, usize::MAX, Access::Read).unwrap_err(), Fault::TooLong);
    }

    #[test]
    fn zero_length_is_a_success_for_any_pointer() {
        let (sim, root) = setup();
        for va in [0, 1, u64::MAX, 0xffff_ff80_0000_0000, 1 << 40] {
            assert!(copy_from_user(&sim, root, va, &mut []).is_ok());
        }
    }

    #[test]
    fn descriptors_the_kernel_never_builds_are_refused() {
        let (mut sim, root) = setup();
        sim.map(root, 0x40_0000, RW & !(1 << 10)); // AF = 0
        sim.map(root, 0x40_1000, (RW & !(0b111 << 2)) | (0 << 2)); // device memory
        sim.map(root, 0x40_2000, RW & !(1 << 53)); // PXN clear
        let mut one = [0u8; 1];
        for va in [0x40_0000, 0x40_1000, 0x40_2000] {
            assert_eq!(copy_from_user(&sim, root, va, &mut one), Err(Fault::BadDescriptor), "{va:#x}");
        }
        // restricting table attributes
        let frame = sim.map(root, 0x80_0000, RW);
        let _ = frame;
        let l1 = sim.get(root, 0);
        sim.put(root, 0, l1 | (1 << 61));
        assert_eq!(copy_from_user(&sim, root, 0x80_0000, &mut one), Err(Fault::BadDescriptor));
        sim.put(root, 0, l1);
        assert!(copy_from_user(&sim, root, 0x80_0000, &mut one).is_ok());
        sim.put(root, 0, l1);
        // every restricting table bit, at level 1 and level 2
        let l2 = sim.get(root, 0) & ADDRESS_MASK;
        let l2_entry = sim.get(l2, 4);
        let l2_entry_0 = sim.get(l2, 0);
        for bit in [59u32, 60, 61, 62] {
            sim.put(root, 0, l1 | (1 << bit));
            assert_eq!(copy_from_user(&sim, root, 0x80_0000, &mut one), Err(Fault::BadDescriptor), "L1 bit {bit}");
            sim.put(root, 0, l1);
            sim.put(l2, 4, l2_entry);
            let l2_index = (0x80_0000u64 >> 21) & 511;
            let original = sim.get(l2, l2_index);
            sim.put(l2, l2_index, original | (1 << bit));
            assert_eq!(translate_page(&sim, root, 0x80_0000, Access::Exec), Err(Fault::BadDescriptor), "L2 bit {bit}");
            sim.put(l2, l2_index, original);
        }
        assert_eq!(sim.get(l2, 0), l2_entry_0);
        assert!(copy_from_user(&sim, root, 0x80_0000, &mut one).is_ok());
        // a block descriptor at level 2
        let l2 = sim.get(root, 0) & ADDRESS_MASK;
        sim.put(l2, 4, 0x4000_0000 | 0b01 | (1 << 10));
        assert_eq!(copy_from_user(&sim, root, 4 << 21, &mut one), Err(Fault::BadDescriptor));
    }

    #[test]
    fn writable_and_executable_is_refused_and_tables_must_be_ram() {
        let (mut sim, root) = setup();
        sim.map(root, 0x40_0000, RW & !(1 << 54)); // writable and executable
        let mut one = [0u8; 1];
        assert_eq!(translate_page(&sim, root, 0x40_0000, Access::Exec), Err(Fault::BadDescriptor));
        assert_eq!(copy_to_user(&mut sim, root, 0x40_0000, &[1]), Err(Fault::BadDescriptor));
        // a table descriptor pointing at the UART page, and a misaligned root
        sim.put(root, 0, 0x0900_0000 | 0b11);
        assert_eq!(copy_from_user(&sim, root, 0x40_0000, &mut one), Err(Fault::NotRam));
        assert_eq!(copy_from_user(&sim, root + 8, 0x40_0000, &mut one), Err(Fault::NotRam));
        assert_eq!(copy_from_user(&sim, 0x0900_0000, 0x40_0000, &mut one), Err(Fault::NotRam));
    }

    #[test]
    fn a_descriptor_pointing_outside_ram_is_refused() {
        let (mut sim, root) = setup();
        let frame = sim.map(root, 0x40_0000, RW);
        let (i1, i2, i3) = (0u64, 2u64, 0u64);
        let l2 = sim.get(root, i1) & ADDRESS_MASK;
        let l3 = sim.get(l2, i2) & ADDRESS_MASK;
        let _ = frame;
        sim.put(l3, i3, 0x0900_0000 | RW); // the UART page
        let mut one = [0u8; 1];
        assert_eq!(copy_from_user(&sim, root, 0x40_0000, &mut one), Err(Fault::NotRam));
        sim.put(l3, i3, 0x0 | RW);
        assert_eq!(copy_from_user(&sim, root, 0x40_0000, &mut one), Err(Fault::NotRam));
    }

    #[test]
    fn fuzz_against_a_flat_model() {
        let (mut sim, root) = setup();
        let mut mapped = [false; 8];
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut rnd = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for (i, slot) in mapped.iter_mut().enumerate() {
            if rnd() % 4 != 0 {
                sim.map(root, 0x10_0000 + i as u64 * PAGE, RW);
                *slot = true;
            }
        }
        let mut model = vec![0u8; 8 * PAGE as usize];
        for _ in 0..20_000 {
            let va = 0x10_0000 - 64 + rnd() % (8 * PAGE + 128);
            let len = core::cmp::min((rnd() % 700) as usize * (1 + (rnd() % 8) as usize), MAX_COPY);
            let data: Vec<u8> = (0..len).map(|_| rnd() as u8).collect();
            let inside = va >= 0x10_0000 && va + len as u64 <= 0x10_0000 + 8 * PAGE;
            let expect_ok = len == 0
                || (inside && {
                    let first = ((va - 0x10_0000) / PAGE) as usize;
                    let last = ((va + len as u64 - 1 - 0x10_0000) / PAGE) as usize;
                    (first..=last).all(|p| mapped[p])
                });
            let before = sim.pages.clone();
            let write = copy_to_user(&mut sim, root, va, &data);
            assert_eq!(write.is_ok(), expect_ok, "va {va:#x} len {len}");
            if expect_ok {
                let o = (va.wrapping_sub(0x10_0000)) as usize;
                if len > 0 {
                    model[o..o + len].copy_from_slice(&data);
                }
                let mut back = vec![0; len];
                copy_from_user(&sim, root, va, &mut back).unwrap();
                assert_eq!(back, data);
                // independent check: the physical frames themselves match the flat model
                for (p, &is_mapped) in mapped.iter().enumerate() {
                    if is_mapped {
                        let (a, b) = (p * PAGE as usize, (p + 1) * PAGE as usize);
                        let mut frame = vec![0; PAGE as usize];
                        copy_from_user(&sim, root, 0x10_0000 + a as u64, &mut frame).unwrap();
                        assert_eq!(frame, model[a..b], "page {p}");
                    }
                }
            } else {
                assert_eq!(sim.pages, before, "failed write changed memory");
            }
        }
    }
}
