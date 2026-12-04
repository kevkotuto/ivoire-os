//! Static AArch64 ELF loader front end: validate an executable and describe how to map it. Pure, no `unsafe`.
//!
//! The image is untrusted input. Everything the kernel will later map is checked here: segment bounds and alignment,
//! W^X, overlap at page granularity, user address range, total size, entry point. Anything dynamic (interpreter,
//! dynamic section, TLS) is refused: processes are statically linked.
#![allow(dead_code)]

pub const PAGE: u64 = 4096;
pub const MAX_SEGMENTS: usize = 8;
/// User virtual addresses: page 0 is never mapped; the window ends below the user stack region.
pub const USER_MIN: u64 = 0x1000;
pub const USER_MAX: u64 = 0x0000_007f_0000_0000;
/// Total pages of an image (BSS included): bounds the time the loader spends zeroing and copying.
pub const MAX_IMAGE_PAGES: u64 = 1024;
pub const MAX_IMAGE_BYTES: u64 = MAX_IMAGE_PAGES * PAGE;
/// The user stack: 64 KiB ending at `USER_MAX`, with 1 MiB below it that no segment may touch and nothing maps (a big
/// frame cannot jump over the guard).
pub const STACK_TOP: u64 = USER_MAX;
pub const STACK_SIZE: u64 = 64 * 1024;
pub const STACK_LOW: u64 = STACK_TOP - STACK_SIZE;
pub const STACK_GUARD: u64 = 1024 * 1024;
pub const IMAGE_LIMIT: u64 = STACK_LOW - STACK_GUARD;
/// Largest `brk` heap of a process.
pub const HEAP_MAX_PAGES: u64 = 256;

const PT_LOAD: u32 = 1;
const PT_NOTE: u32 = 4;
const PT_PHDR: u32 = 6;
const PT_GNU_STACK: u32 = 0x6474_e551;
const PT_ARM_ATTRIBUTES: u32 = 0x7000_0003;
const PF_X: u32 = 1;
const PF_W: u32 = 2;
const PF_R: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentPerm {
    Ro,
    Rx,
    Rw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub vaddr: u64,
    pub file_offset: usize,
    pub file_size: usize,
    pub mem_size: u64,
    pub perm: SegmentPerm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image {
    pub entry: u64,
    pub segments: [Segment; MAX_SEGMENTS],
    pub count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfError {
    TooShort,
    BadMagic,
    NotElf64LittleEndian,
    NotExecutable,
    WrongMachine,
    BadVersion,
    BadHeaderSizes,
    BadProgramHeaders,
    /// Interpreter, dynamic section, TLS, or any program header kind this loader does not know.
    Unsupported,
    TooManySegments,
    NoLoadSegments,
    BadAlignment,
    SegmentOutsideFile,
    FileLargerThanMemory,
    OutsideUserRange,
    WritableAndExecutable,
    NotReadable,
    Overlap,
    ImageTooLarge,
    BadEntry,
    ExecutableStack,
    /// The segment reaches the stack or its guard region.
    OverlapsStack,
}

fn le16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?))
}
fn le32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?))
}
fn le64(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(offset..offset.checked_add(8)?)?.try_into().ok()?))
}

fn page_down(value: u64) -> u64 {
    value & !(PAGE - 1)
}
fn page_up(value: u64) -> Option<u64> {
    value.checked_add(PAGE - 1).map(page_down)
}

pub fn parse(bytes: &[u8]) -> Result<Image, ElfError> {
    use ElfError::*;
    if bytes.len() < 64 {
        return Err(TooShort);
    }
    if bytes[..4] != [0x7f, b'E', b'L', b'F'] {
        return Err(BadMagic);
    }
    // EI_CLASS = 2 (64-bit), EI_DATA = 1 (little endian), EI_VERSION = 1, EI_OSABI = 0 (System V) or 3 (GNU/Linux tooling).
    if bytes[4] != 2 || bytes[5] != 1 || bytes[6] != 1 || !matches!(bytes[7], 0 | 3) {
        return Err(NotElf64LittleEndian);
    }
    if le16(bytes, 16) != Some(2) {
        return Err(NotExecutable); // ET_EXEC only: no PIE, no shared objects, no relocatable files
    }
    if le16(bytes, 18) != Some(183) {
        return Err(WrongMachine);
    }
    if le32(bytes, 20) != Some(1) {
        return Err(BadVersion);
    }
    let entry = le64(bytes, 24).ok_or(TooShort)?;
    let phoff = le64(bytes, 32).ok_or(TooShort)?;
    let (ehsize, phentsize, phnum) = (le16(bytes, 52).ok_or(TooShort)?, le16(bytes, 54).ok_or(TooShort)?, le16(bytes, 56).ok_or(TooShort)?);
    if ehsize != 64 || phentsize != 56 {
        return Err(BadHeaderSizes);
    }
    if phnum == 0 || phnum > 16 {
        return Err(BadProgramHeaders);
    }
    let table_end = (phnum as u64).checked_mul(56).and_then(|n| n.checked_add(phoff)).ok_or(BadProgramHeaders)?;
    if phoff < 64 || table_end > bytes.len() as u64 {
        return Err(BadProgramHeaders);
    }
    let empty = Segment { vaddr: 0, file_offset: 0, file_size: 0, mem_size: 0, perm: SegmentPerm::Ro };
    let mut image = Image { entry, segments: [empty; MAX_SEGMENTS], count: 0 };
    let mut total = 0u64;
    for index in 0..phnum as usize {
        let at = phoff as usize + index * 56;
        let (kind, flags) = (le32(bytes, at).ok_or(TooShort)?, le32(bytes, at + 4).ok_or(TooShort)?);
        let (offset, vaddr, filesz, memsz, align) = (
            le64(bytes, at + 8).ok_or(TooShort)?, le64(bytes, at + 16).ok_or(TooShort)?,
            le64(bytes, at + 32).ok_or(TooShort)?, le64(bytes, at + 40).ok_or(TooShort)?, le64(bytes, at + 48).ok_or(TooShort)?,
        );
        match kind {
            PT_LOAD => {}
            PT_NOTE | PT_ARM_ATTRIBUTES | PT_PHDR => continue,
            PT_GNU_STACK => {
                if flags & PF_X != 0 {
                    return Err(ExecutableStack);
                }
                continue;
            }
            _ => return Err(Unsupported),
        }
        if image.count == MAX_SEGMENTS {
            return Err(TooManySegments);
        }
        if align != 0 && (!align.is_power_of_two() || align > 0x1_0000) {
            return Err(BadAlignment);
        }
        // The file offset and the virtual address must agree modulo the page size, or whole pages cannot be mapped.
        if offset % PAGE != vaddr % PAGE || (align > 1 && vaddr % align != offset % align) {
            return Err(BadAlignment);
        }
        if filesz > memsz {
            return Err(FileLargerThanMemory);
        }
        if offset.checked_add(filesz).is_none_or(|end| end > bytes.len() as u64) {
            return Err(SegmentOutsideFile);
        }
        if memsz == 0 {
            continue; // an empty loadable segment maps nothing
        }
        let end = vaddr.checked_add(memsz).ok_or(OutsideUserRange)?;
        if vaddr < USER_MIN || end > USER_MAX {
            return Err(OutsideUserRange);
        }
        if end > IMAGE_LIMIT {
            return Err(OverlapsStack);
        }
        let perm = match (flags & PF_R != 0, flags & PF_W != 0, flags & PF_X != 0) {
            (_, true, true) => return Err(WritableAndExecutable),
            (false, _, _) => return Err(NotReadable),
            (true, true, false) => SegmentPerm::Rw,
            (true, false, true) => SegmentPerm::Rx,
            (true, false, false) => SegmentPerm::Ro,
        };
        // Account for the same complete frames that the loader will map, including a partial first page.
        let mapped_bytes = page_up(end).ok_or(ImageTooLarge)? - page_down(vaddr);
        total = total.checked_add(mapped_bytes).ok_or(ImageTooLarge)?;
        if total > MAX_IMAGE_BYTES {
            return Err(ImageTooLarge);
        }
        image.segments[image.count] = Segment { vaddr, file_offset: offset as usize, file_size: filesz as usize, mem_size: memsz, perm };
        image.count += 1;
    }
    if image.count == 0 {
        return Err(NoLoadSegments);
    }
    // No two segments may share a page (they would need two permissions on one page).
    for a in 0..image.count {
        for b in a + 1..image.count {
            let (sa, sb) = (&image.segments[a], &image.segments[b]);
            let (a0, a1) = (page_down(sa.vaddr), page_up(sa.vaddr + sa.mem_size).ok_or(OutsideUserRange)?);
            let (b0, b1) = (page_down(sb.vaddr), page_up(sb.vaddr + sb.mem_size).ok_or(OutsideUserRange)?);
            if a0 < b1 && b0 < a1 {
                return Err(Overlap);
            }
        }
    }
    // The entry point must be inside the file-backed part of an executable segment.
    let entry_ok = image.segments[..image.count].iter().any(|s| {
        s.perm == SegmentPerm::Rx && entry >= s.vaddr && entry < s.vaddr + s.file_size as u64 && entry % 4 == 0
    });
    if !entry_ok {
        return Err(BadEntry);
    }
    Ok(image)
}

impl Segment {
    /// Number of pages the segment occupies (its first page starts at `vaddr` rounded down).
    pub fn page_count(&self) -> usize {
        ((page_up(self.vaddr + self.mem_size).unwrap_or(0) - page_down(self.vaddr)) / PAGE) as usize
    }

    /// Virtual address of page `n` of the segment.
    pub fn page_va(&self, n: usize) -> u64 {
        page_down(self.vaddr) + n as u64 * PAGE
    }

    /// File bytes landing in page `n`: `(offset inside the page, offset in the file, length)`. Everything else in the
    /// page (head before `vaddr`, tail after the file part, BSS) stays zero: frames are zeroed on allocation.
    pub fn page_copy(&self, n: usize) -> (usize, usize, usize) {
        let page = self.page_va(n);
        let data_start = self.vaddr;
        let data_end = self.vaddr + self.file_size as u64;
        let (from, to) = (core::cmp::max(page, data_start), core::cmp::min(page + PAGE, data_end));
        if from >= to {
            return (0, 0, 0);
        }
        ((from - page) as usize, self.file_offset + (from - data_start) as usize, (to - from) as usize)
    }
}

impl Image {
    /// Start of the `brk` heap (first page after the image) and its end (heap limit, never reaching the stack guard).
    pub fn heap_region(&self) -> (u64, u64) {
        let start = self.segments().iter().map(|s| page_up(s.vaddr + s.mem_size).unwrap_or(IMAGE_LIMIT)).max().unwrap_or(IMAGE_LIMIT);
        let start = core::cmp::min(start, IMAGE_LIMIT);
        (start, core::cmp::min(start + HEAP_MAX_PAGES * PAGE, IMAGE_LIMIT))
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments[..self.count]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Load {
        vaddr: u64,
        flags: u32,
        data: Vec<u8>,
        memsz: u64,
    }

    /// Build a minimal ELF: header, program headers, then each segment's bytes at a page-congruent file offset.
    fn build(entry: u64, loads: &[Load], extra: &[(u32, u32)]) -> Vec<u8> {
        let phnum = loads.len() + extra.len();
        let mut file = vec![0u8; 64 + phnum * 56];
        file[..4].copy_from_slice(&[0x7f, b'E', b'L', b'F']);
        file[4] = 2;
        file[5] = 1;
        file[6] = 1;
        file[16..18].copy_from_slice(&2u16.to_le_bytes());
        file[18..20].copy_from_slice(&183u16.to_le_bytes());
        file[20..24].copy_from_slice(&1u32.to_le_bytes());
        file[24..32].copy_from_slice(&entry.to_le_bytes());
        file[32..40].copy_from_slice(&64u64.to_le_bytes());
        file[52..54].copy_from_slice(&64u16.to_le_bytes());
        file[54..56].copy_from_slice(&56u16.to_le_bytes());
        file[56..58].copy_from_slice(&(phnum as u16).to_le_bytes());
        let mut headers = vec![];
        for load in loads {
            // keep the file offset congruent to the virtual address modulo the page size
            while file.len() as u64 % PAGE != load.vaddr % PAGE {
                file.push(0);
            }
            headers.push((PT_LOAD, load.flags, file.len() as u64, load.vaddr, load.data.len() as u64, load.memsz));
            file.extend(&load.data);
        }
        for &(kind, flags) in extra {
            headers.push((kind, flags, 0, 0, 0, 0));
        }
        for (i, (kind, flags, offset, vaddr, filesz, memsz)) in headers.into_iter().enumerate() {
            let at = 64 + i * 56;
            file[at..at + 4].copy_from_slice(&kind.to_le_bytes());
            file[at + 4..at + 8].copy_from_slice(&flags.to_le_bytes());
            file[at + 8..at + 16].copy_from_slice(&offset.to_le_bytes());
            file[at + 16..at + 24].copy_from_slice(&vaddr.to_le_bytes());
            file[at + 24..at + 32].copy_from_slice(&vaddr.to_le_bytes());
            file[at + 32..at + 40].copy_from_slice(&filesz.to_le_bytes());
            file[at + 40..at + 48].copy_from_slice(&memsz.to_le_bytes());
            file[at + 48..at + 56].copy_from_slice(&0x1000u64.to_le_bytes());
        }
        file
    }

    fn code() -> Load {
        Load { vaddr: 0x40_0000, flags: PF_R | PF_X, data: vec![0x1f, 0x20, 0x03, 0xd5].repeat(64), memsz: 256 }
    }
    fn data() -> Load {
        Load { vaddr: 0x41_0000, flags: PF_R | PF_W, data: vec![7; 100], memsz: 0x3000 }
    }
    fn good() -> Vec<u8> {
        build(0x40_0000, &[code(), data()], &[(PT_GNU_STACK, PF_R | PF_W)])
    }

    #[test]
    fn a_valid_image_is_described_exactly() {
        let image = parse(&good()).unwrap();
        assert_eq!(image.entry, 0x40_0000);
        assert_eq!(image.segments().len(), 2);
        assert_eq!(image.segments()[0].perm, SegmentPerm::Rx);
        assert_eq!(image.segments()[1], Segment { vaddr: 0x41_0000, file_offset: image.segments()[1].file_offset, file_size: 100, mem_size: 0x3000, perm: SegmentPerm::Rw });
        // bss: memsz > filesz is fine; the loader zero-fills the rest
        assert!(image.segments()[1].mem_size > image.segments()[1].file_size as u64);
    }

    #[test]
    fn header_errors_are_distinct() {
        let patch = |offset: usize, bytes: &[u8]| {
            let mut file = good();
            file[offset..offset + bytes.len()].copy_from_slice(bytes);
            file
        };
        assert_eq!(parse(&[0u8; 10]), Err(ElfError::TooShort));
        assert_eq!(parse(&patch(0, b"\x7fELG")), Err(ElfError::BadMagic));
        assert_eq!(parse(&patch(4, &[1])), Err(ElfError::NotElf64LittleEndian));
        assert_eq!(parse(&patch(5, &[2])), Err(ElfError::NotElf64LittleEndian));
        assert_eq!(parse(&patch(16, &3u16.to_le_bytes())), Err(ElfError::NotExecutable), "PIE/shared objects refused");
        assert_eq!(parse(&patch(16, &1u16.to_le_bytes())), Err(ElfError::NotExecutable));
        assert_eq!(parse(&patch(18, &62u16.to_le_bytes())), Err(ElfError::WrongMachine));
        assert_eq!(parse(&patch(20, &2u32.to_le_bytes())), Err(ElfError::BadVersion));
        assert_eq!(parse(&patch(52, &65u16.to_le_bytes())), Err(ElfError::BadHeaderSizes));
        assert_eq!(parse(&patch(54, &32u16.to_le_bytes())), Err(ElfError::BadHeaderSizes));
        assert_eq!(parse(&patch(56, &0u16.to_le_bytes())), Err(ElfError::BadProgramHeaders));
        assert_eq!(parse(&patch(56, &17u16.to_le_bytes())), Err(ElfError::BadProgramHeaders));
        assert_eq!(parse(&patch(56, &200u16.to_le_bytes())), Err(ElfError::BadProgramHeaders), "table outside the file");
        assert_eq!(parse(&patch(32, &u64::MAX.to_le_bytes())), Err(ElfError::BadProgramHeaders), "offset overflow");
        assert_eq!(parse(&patch(32, &8u64.to_le_bytes())), Err(ElfError::BadProgramHeaders), "table inside the header");
    }

    #[test]
    fn segment_rules() {
        let seg = |l: Load| build(l.vaddr, &[Load { ..l }], &[]);
        let x = |flags: u32| Load { flags, ..code() };
        assert_eq!(parse(&seg(x(PF_R | PF_W | PF_X))), Err(ElfError::WritableAndExecutable));
        assert_eq!(parse(&seg(x(PF_X))), Err(ElfError::NotReadable));
        assert_eq!(parse(&seg(x(PF_W | PF_X))), Err(ElfError::WritableAndExecutable));
        assert_eq!(parse(&seg(Load { vaddr: 0, ..code() })), Err(ElfError::OutsideUserRange), "page zero is never mapped");
        assert_eq!(parse(&seg(Load { vaddr: 0xfff, ..code() })), Err(ElfError::OutsideUserRange));
        assert_eq!(parse(&seg(Load { vaddr: USER_MAX - 0x1000, memsz: 0x2000, ..code() })), Err(ElfError::OutsideUserRange));
        assert_eq!(parse(&seg(Load { vaddr: 0xffff_ffff_ffff_f000, ..code() })), Err(ElfError::OutsideUserRange), "a kernel address");
        assert_eq!(parse(&seg(Load { memsz: 4, ..code() })), Err(ElfError::FileLargerThanMemory));
        assert!(matches!(parse(&seg(Load { memsz: u64::MAX, ..code() })), Err(ElfError::OutsideUserRange | ElfError::ImageTooLarge)));
        // entry rules
        let e = |entry: u64| build(entry, &[code(), data()], &[]);
        assert_eq!(parse(&e(0x41_0000)), Err(ElfError::BadEntry), "entry in a data segment");
        assert_eq!(parse(&e(0x40_0002)), Err(ElfError::BadEntry), "entry not 4-byte aligned");
        assert_eq!(parse(&e(0x40_0000 + 256)), Err(ElfError::BadEntry), "entry past the file-backed bytes");
        assert_eq!(parse(&e(0)), Err(ElfError::BadEntry));
        assert_eq!(parse(&e(0x50_0000)), Err(ElfError::BadEntry));
    }

    #[test]
    fn page_plan_places_every_file_byte_exactly_once() {
        // vaddr in the middle of a page, file part crossing a page boundary, BSS after it.
        let seg = Segment { vaddr: 0x40_0f00, file_offset: 0xf00, file_size: 0x1300, mem_size: 0x3000, perm: SegmentPerm::Rw };
        assert_eq!(seg.page_count(), 4); // 0x400000..0x404000 (0x400f00 + 0x3000 = 0x403f00)
        assert_eq!(seg.page_va(0), 0x40_0000);
        assert_eq!(seg.page_copy(0), (0xf00, 0xf00, 0x100));
        assert_eq!(seg.page_copy(1), (0, 0x1000, 0x1000));
        assert_eq!(seg.page_copy(2), (0, 0x2000, 0x200));
        assert_eq!(seg.page_copy(3), (0, 0, 0));
        let total: usize = (0..seg.page_count()).map(|n| seg.page_copy(n).2).sum();
        assert_eq!(total, seg.file_size);
        let bss_only = Segment { vaddr: 0x50_0000, file_offset: 0, file_size: 0, mem_size: 1, perm: SegmentPerm::Rw };
        assert_eq!((bss_only.page_count(), bss_only.page_copy(0)), (1, (0, 0, 0)));
    }

    #[test]
    fn the_heap_starts_after_the_image_and_stops_before_the_guard() {
        let image = parse(&build(0x40_0000, &[code()], &[])).unwrap();
        let (start, end) = image.heap_region();
        assert_eq!(start % PAGE, 0);
        assert!(image.segments().iter().all(|s| s.vaddr + s.mem_size <= start));
        assert_eq!(end - start, HEAP_MAX_PAGES * PAGE);
        // an image ending near the guard leaves a short (here: empty) heap, never one that reaches the guard
        let high = Load { vaddr: IMAGE_LIMIT - 0x1000, flags: PF_R | PF_W, data: vec![], memsz: 0x1000 };
        let image = parse(&build(0x40_0000, &[code(), high], &[])).unwrap();
        assert_eq!(image.heap_region(), (IMAGE_LIMIT, IMAGE_LIMIT));
    }

    #[test]
    fn the_stack_and_its_guard_are_off_limits() {
        let at = |vaddr| Load { vaddr, flags: PF_R | PF_W, data: vec![], memsz: 0x1000 };
        assert!(parse(&build(0x40_0000, &[code(), at(IMAGE_LIMIT - 0x1000)], &[])).is_ok());
        assert_eq!(parse(&build(0x40_0000, &[code(), at(IMAGE_LIMIT)], &[])), Err(ElfError::OverlapsStack));
        assert_eq!(parse(&build(0x40_0000, &[code(), at(STACK_LOW - 0x1000)], &[])), Err(ElfError::OverlapsStack));
        assert_eq!(parse(&build(0x40_0000, &[code(), at(STACK_LOW)], &[])), Err(ElfError::OverlapsStack));
    }

    #[test]
    fn image_budget_counts_pages_at_both_ends_of_an_unaligned_segment() {
        let at_limit = Load { vaddr: 0x40_0004, memsz: MAX_IMAGE_BYTES - 4, ..code() };
        let image = parse(&build(at_limit.vaddr, &[at_limit], &[])).unwrap();
        assert_eq!(image.segments()[0].page_count(), MAX_IMAGE_PAGES as usize);
        let over = Load { vaddr: 0x40_0004, memsz: MAX_IMAGE_BYTES - 3, ..code() };
        assert_eq!(parse(&build(over.vaddr, &[over], &[])), Err(ElfError::ImageTooLarge));
    }

    #[test]
    fn overlap_count_and_size_limits() {
        // two segments sharing a page (different permissions on one page) are refused
        let a = Load { memsz: 0x1800, ..code() };
        let b = Load { vaddr: 0x40_1800, flags: PF_R | PF_W, data: vec![1; 8], memsz: 16 };
        assert_eq!(parse(&build(0x40_0000, &[a, b], &[])), Err(ElfError::Overlap));
        let same = Load { vaddr: 0x40_0000, flags: PF_R, data: vec![0; 8], memsz: 8 };
        assert_eq!(parse(&build(0x40_0000, &[code(), same], &[])), Err(ElfError::Overlap));
        // adjacent pages are fine
        let next = Load { vaddr: 0x40_1000, flags: PF_R, data: vec![0; 8], memsz: 8 };
        assert!(parse(&build(0x40_0000, &[code(), next], &[])).is_ok());
        // more than eight loadable segments
        let many: Vec<Load> = (0..9).map(|i| Load { vaddr: 0x40_0000 + i * 0x1000, flags: PF_R | PF_X, data: vec![0x1f, 0x20, 0x03, 0xd5], memsz: 4 }).collect();
        assert_eq!(parse(&build(0x40_0000, &many, &[])), Err(ElfError::TooManySegments));
        // total size bound
        let huge = Load { vaddr: 0x41_0000, flags: PF_R | PF_W, data: vec![], memsz: MAX_IMAGE_BYTES + 1 };
        assert_eq!(parse(&build(0x40_0000, &[code(), huge], &[])), Err(ElfError::ImageTooLarge));
        // only non-load headers
        assert_eq!(parse(&build(0x40_0000, &[], &[(PT_NOTE, 0)])), Err(ElfError::NoLoadSegments));
    }

    #[test]
    fn dynamic_and_stack_headers() {
        for kind in [2u32, 3, 7, 0x6474_e550, 0x7000_0001, 99] {
            assert_eq!(parse(&build(0x40_0000, &[code()], &[(kind, 0)])), Err(ElfError::Unsupported), "kind {kind:#x}");
        }
        assert_eq!(parse(&build(0x40_0000, &[code()], &[(PT_GNU_STACK, PF_R | PF_W | PF_X)])), Err(ElfError::ExecutableStack));
        assert!(parse(&build(0x40_0000, &[code()], &[(PT_GNU_STACK, PF_R | PF_W), (PT_NOTE, 0), (PT_ARM_ATTRIBUTES, 0)])).is_ok());
    }

    #[test]
    fn file_ranges_must_lie_inside_the_file() {
        let mut file = good();
        let at = 64 + 56 + 32; // second program header's p_filesz
        file[at..at + 8].copy_from_slice(&(1u64 << 40).to_le_bytes());
        assert!(matches!(parse(&file), Err(ElfError::SegmentOutsideFile | ElfError::FileLargerThanMemory)));
        let mut truncated = good();
        truncated.truncate(truncated.len() - 50);
        assert_eq!(parse(&truncated), Err(ElfError::SegmentOutsideFile));
        let mut wrap = good();
        let off = 64 + 8;
        wrap[off..off + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(matches!(parse(&wrap), Err(ElfError::BadAlignment | ElfError::SegmentOutsideFile)));
    }

    /// Whatever the bytes, parsing never panics, and every accepted image satisfies the invariants the kernel relies on.
    #[test]
    fn mutation_fuzz_keeps_the_invariants() {
        let mut state = 0x0bad_c0de_dead_beefu64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let base = good();
        let mut accepted = 0;
        for _ in 0..60_000 {
            let mut file = base.clone();
            for _ in 0..1 + next() % 4 {
                let at = (next() as usize) % file.len().min(64 + 3 * 56);
                file[at] = next() as u8;
            }
            if next() % 10 == 0 {
                let cut = (next() as usize) % file.len();
                file.truncate(cut);
            }
            if let Ok(image) = parse(&file) {
                accepted += 1;
                let segments = image.segments();
                assert!(!segments.is_empty() && segments.len() <= MAX_SEGMENTS);
                let mut ranges = vec![];
                for s in segments {
                    assert!(s.vaddr >= USER_MIN && s.vaddr + s.mem_size <= USER_MAX, "user range");
                    assert!(s.file_size as u64 <= s.mem_size && s.file_offset + s.file_size <= file.len(), "file bounds");
                    assert_eq!(s.vaddr % PAGE, s.file_offset as u64 % PAGE, "page congruence");
                    ranges.push((page_down(s.vaddr), page_up(s.vaddr + s.mem_size).unwrap()));
                }
                ranges.sort();
                assert!(ranges.windows(2).all(|w| w[0].1 <= w[1].0), "no page shared");
                assert!(segments.iter().any(|s| s.perm == SegmentPerm::Rx && image.entry >= s.vaddr && image.entry < s.vaddr + s.file_size as u64));
            }
        }
        assert!(accepted > 100, "the fuzz must exercise the accept path too ({accepted})");
    }
}
