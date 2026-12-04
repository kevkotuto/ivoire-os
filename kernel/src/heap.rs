//! Kernel heap: size-class slabs over whole pages, large blocks as contiguous pages.
//!
//! Generic over a [`Pages`] source so the host can test it on ordinary memory. Hardening, by design:
//! * every slab page starts with a header (magic, class, a per-slot **allocation bitmap**): a double free, a free of an
//!   interior or misaligned pointer, or a free with the wrong class is reported, never executed;
//! * freed slots are filled with a poison byte and checked when handed out again: a write after free **quarantines**
//!   the slot (it is never reused) and the allocation silently moves on;
//! * empty slab pages go back to the page source immediately, so a balanced workload leaves no page behind.
//!
//! Unsafe code is confined to reading and writing the memory the heap itself manages.
#![allow(dead_code)]

use core::ptr;

pub const PAGE: usize = 4096;
pub const CLASSES: [usize; 8] = [16, 32, 64, 128, 256, 512, 1024, 2048];
pub const MAX_SMALL: usize = 2048;
const HEADER: usize = 96;
const NONE: u16 = 0xffff;
const MAGIC: u32 = 0x5ab0_5ab0;
const LARGE_MAGIC: u32 = 0x1a26_e000;
pub const POISON: u8 = 0xdd;
/// Largest block: 1 Gi pages would be absurd; this bounds the arithmetic and any single request.
const MAX_LARGE_PAGES: usize = 1 << 18;

/// A source of whole pages at virtual addresses (page aligned). `count > 1` must be contiguous.
pub trait Pages {
    fn alloc(&mut self, count: usize) -> Option<usize>;
    /// `false` when the range is not exactly an outstanding allocation of this source (double free, bad address).
    fn free(&mut self, address: usize, count: usize) -> bool;
    /// May the heap read the page at `address`? Checked before any header is read from a caller-supplied pointer.
    fn owns(&self, address: usize) -> bool {
        let _ = address;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeapError {
    /// The block is already free (or quarantined).
    DoubleFree,
    /// Not a live block this heap handed out with this size/alignment (bad address, interior pointer, wrong class).
    Invalid,
}

#[repr(C)]
struct Slab {
    magic: u32,
    class: u8,
    _pad: u8,
    /// Slots that are not on the free list: allocated or quarantined.
    used: u16,
    free_head: u16,
    quarantined: u16,
    next: usize,
    prev: usize,
    /// Bit `slot` set = allocated, quarantined or reserved (never on the free list).
    bitmap: [u64; 4],
    /// Bit `slot` set = quarantined for good (a write-after-free or a damaged link was seen).
    quar: [u64; 4],
}

const _: () = assert!(core::mem::size_of::<Slab>() <= HEADER);

/// First page of a large block: the block's data starts on the next page.
#[repr(C)]
struct LargeHeader {
    magic: u32,
    data_pages: u32,
}

pub struct Heap<P: Pages> {
    pages: P,
    partial: [usize; 8],
    poison: bool,
    check_double_free: bool,
    pub allocated_blocks: usize,
    pub slab_pages: usize,
    /// Pages held by large blocks, headers included.
    pub large_pages: usize,
    pub quarantined_slots: usize,
}

fn class_index(need: usize) -> usize {
    CLASSES.iter().position(|&class| class >= need).unwrap_or(CLASSES.len() - 1)
}

fn reserved_slots(class: usize) -> usize {
    HEADER.div_ceil(class)
}

fn slots(class: usize) -> usize {
    PAGE / class
}

/// Offset of the 2-byte free-list link inside a free slot: the END of the slot, so the poison that guards the rest
/// of the slot is checked before the link is trusted, and a stray write at the start cannot redirect the list.
fn link_offset(class: usize) -> usize {
    class - 2
}

fn bit(map: &[u64; 4], slot: usize) -> bool {
    map[slot / 64] >> (slot % 64) & 1 == 1
}

fn set(map: &mut [u64; 4], slot: usize, value: bool) {
    if value {
        map[slot / 64] |= 1 << (slot % 64);
    } else {
        map[slot / 64] &= !(1 << (slot % 64));
    }
}

impl<P: Pages> Heap<P> {
    pub const fn new(pages: P) -> Heap<P> {
        Heap {
            pages, partial: [0; 8], poison: true, check_double_free: true,
            allocated_blocks: 0, slab_pages: 0, large_pages: 0, quarantined_slots: 0,
        }
    }

    /// Negative-control knobs (both `true` by default). Set them before the first allocation.
    pub fn set_checks(&mut self, poison: bool, check_double_free: bool) {
        self.poison = poison;
        self.check_double_free = check_double_free;
    }

    pub fn pages_mut(&mut self) -> &mut P {
        &mut self.pages
    }

    /// True when `realloc` can keep the same block: both sizes live in the same slab class.
    pub fn fits(&self, old_size: usize, new_size: usize, align: usize) -> bool {
        if old_size == 0 || new_size == 0 || !align.is_power_of_two() || align > PAGE {
            return false;
        }
        let (old, new) = (old_size.max(align).max(16), new_size.max(align).max(16));
        old <= MAX_SMALL && new <= MAX_SMALL && class_index(old) == class_index(new)
    }

    /// Returns null when `size == 0`, `align` is not a power of two or exceeds a page, or memory is exhausted.
    pub fn alloc(&mut self, size: usize, align: usize) -> *mut u8 {
        if size == 0 || !align.is_power_of_two() || align > PAGE {
            return ptr::null_mut();
        }
        let need = size.max(align).max(16);
        let block = if need <= MAX_SMALL { self.slab_alloc(class_index(need)) } else { self.large_alloc(size) };
        if block != 0 {
            self.allocated_blocks += 1;
        }
        block as *mut u8
    }

    pub fn free(&mut self, block: *mut u8, size: usize, align: usize) -> Result<(), HeapError> {
        if size == 0 || !align.is_power_of_two() || align > PAGE || block.is_null() {
            return Err(HeapError::Invalid);
        }
        let need = size.max(align).max(16);
        let address = block as usize;
        let result = if need <= MAX_SMALL { self.slab_free(address, class_index(need)) } else { self.large_free(address, size) };
        if result.is_ok() {
            self.allocated_blocks -= 1;
        }
        result
    }

    fn large_alloc(&mut self, size: usize) -> usize {
        let data_pages = size.div_ceil(PAGE);
        if data_pages > MAX_LARGE_PAGES {
            return 0;
        }
        let Some(base) = self.pages.alloc(data_pages + 1) else { return 0 };
        // Safety: a fresh run of pages owned by this heap; the first page holds the header.
        unsafe { ptr::write(base as *mut LargeHeader, LargeHeader { magic: LARGE_MAGIC, data_pages: data_pages as u32 }) };
        self.large_pages += data_pages + 1;
        base + PAGE
    }

    fn large_free(&mut self, address: usize, size: usize) -> Result<(), HeapError> {
        let data_pages = size.div_ceil(PAGE);
        if address % PAGE != 0 || data_pages > MAX_LARGE_PAGES || !self.pages.owns(address - PAGE) {
            return Err(HeapError::Invalid);
        }
        let base = address - PAGE;
        let header = base as *mut LargeHeader;
        // Safety: the page before a page-aligned pointer of the page source; the magic and the exact page count decide
        // whether it really is the header of a live block of this size (a slab page or a freed block never matches).
        unsafe {
            if (*header).magic != LARGE_MAGIC || (*header).data_pages as usize != data_pages {
                return Err(HeapError::Invalid);
            }
            (*header).magic = 0;
            if self.poison {
                ptr::write_bytes(address as *mut u8, POISON, data_pages * PAGE);
            }
        }
        if !self.pages.free(base, data_pages + 1) {
            return Err(HeapError::Invalid);
        }
        self.large_pages -= data_pages + 1;
        Ok(())
    }

    fn slab_alloc(&mut self, ci: usize) -> usize {
        let class = CLASSES[ci];
        let (first, total) = (reserved_slots(class), slots(class));
        loop {
            let mut page = self.partial[ci];
            if page == 0 {
                page = self.new_slab(ci);
                if page == 0 {
                    return 0;
                }
            }
            let slab = page as *mut Slab;
            // Safety: `page` is a slab page of this heap (header initialised by `new_slab`), exclusive access. Every
            // value read from a free slot (the link) is validated before it is trusted.
            unsafe {
                let slot = (*slab).free_head as usize;
                let object = page + slot * class;
                let link = ptr::read((object + link_offset(class)) as *const u16);
                if slot < first || slot >= total || bit(&(*slab).bitmap, slot) {
                    // The head itself is impossible: the page is damaged. Retire its free list for good.
                    (*slab).free_head = NONE;
                    (*slab).quarantined += 1;
                    self.quarantined_slots += 1;
                    self.unlink(ci, page);
                    continue;
                }
                let link_ok = link == NONE || ((link as usize) >= first && (link as usize) < total && !bit(&(*slab).bitmap, link as usize));
                if link_ok {
                    (*slab).free_head = link;
                } else {
                    // A damaged link (write after free): the rest of the free list is lost, the page is never returned.
                    (*slab).free_head = NONE;
                    (*slab).quarantined += 1;
                    self.quarantined_slots += 1;
                }
                (*slab).used += 1;
                set(&mut (*slab).bitmap, slot, true);
                if (*slab).free_head == NONE {
                    self.unlink(ci, page);
                }
                if self.poison && !intact(object, class) {
                    // Written to after free: keep the slot out of circulation for good and try the next one.
                    set(&mut (*slab).quar, slot, true);
                    (*slab).quarantined += 1;
                    self.quarantined_slots += 1;
                    continue;
                }
                return object;
            }
        }
    }

    fn new_slab(&mut self, ci: usize) -> usize {
        let class = CLASSES[ci];
        let Some(page) = self.pages.alloc(1) else { return 0 };
        let total = slots(class);
        let first = reserved_slots(class);
        // Safety: a fresh page owned by this heap.
        unsafe {
            ptr::write(page as *mut Slab, Slab {
                magic: MAGIC, class: ci as u8, _pad: 0, used: 0, free_head: first as u16, quarantined: 0,
                next: 0, prev: 0, bitmap: [0; 4], quar: [0; 4],
            });
            let slab = page as *mut Slab;
            // The reserved slots (the header and its padding) are permanently "allocated".
            for slot in 0..first {
                set(&mut (*slab).bitmap, slot, true);
            }
            for slot in first..total {
                let object = page + slot * class;
                if self.poison {
                    ptr::write_bytes(object as *mut u8, POISON, class - 2);
                }
                ptr::write((object + link_offset(class)) as *mut u16, if slot + 1 < total { (slot + 1) as u16 } else { NONE });
            }
        }
        self.slab_pages += 1;
        self.push(ci, page);
        page
    }

    fn slab_free(&mut self, address: usize, ci: usize) -> Result<(), HeapError> {
        let class = CLASSES[ci];
        let page = address & !(PAGE - 1);
        if !self.pages.owns(page) {
            return Err(HeapError::Invalid);
        }
        let slab = page as *mut Slab;
        // Safety: reads the header of a page the page source vouches for; a bad pointer is rejected by the
        // magic/class/offset checks below.
        unsafe {
            if (*slab).magic != MAGIC || (*slab).class as usize != ci {
                return Err(HeapError::Invalid);
            }
            let offset = address - page;
            let slot = offset / class;
            if offset % class != 0 || slot < reserved_slots(class) || slot >= slots(class) {
                return Err(HeapError::Invalid);
            }
            let allocated = bit(&(*slab).bitmap, slot);
            // A quarantined slot is never freeable again, whatever the knob says: it still looks "allocated".
            if bit(&(*slab).quar, slot) || (self.check_double_free && !allocated) {
                return Err(HeapError::DoubleFree);
            }
            if !allocated {
                // Defence disabled (negative control): behave as an unchecked allocator would, counters stay honest.
                (*slab).used += 1;
            }
            let was_full = (*slab).free_head == NONE;
            set(&mut (*slab).bitmap, slot, false);
            if self.poison {
                ptr::write_bytes(address as *mut u8, POISON, class - 2);
            }
            ptr::write((address + link_offset(class)) as *mut u16, (*slab).free_head);
            (*slab).free_head = slot as u16;
            (*slab).used -= 1;
            if was_full {
                self.push(ci, page);
            }
            if (*slab).used == 0 {
                // Only the header is left (quarantined slots count as used): give the page back at once.
                self.unlink(ci, page);
                self.slab_pages -= 1;
                // Invalidate the header so a later free into this page is `Invalid`, not a use of stale state.
                (*slab).magic = 0;
                if !self.pages.free(page, 1) {
                    return Err(HeapError::Invalid);
                }
            }
        }
        Ok(())
    }

    fn push(&mut self, ci: usize, page: usize) {
        // Safety: both pages are slab pages of this heap.
        unsafe {
            let slab = page as *mut Slab;
            (*slab).prev = 0;
            (*slab).next = self.partial[ci];
            if self.partial[ci] != 0 {
                (*(self.partial[ci] as *mut Slab)).prev = page;
            }
        }
        self.partial[ci] = page;
    }

    fn unlink(&mut self, ci: usize, page: usize) {
        // Safety: `page` and its neighbours are slab pages of this heap.
        unsafe {
            let slab = page as *mut Slab;
            let (next, prev) = ((*slab).next, (*slab).prev);
            if prev != 0 {
                (*(prev as *mut Slab)).next = next;
            } else if self.partial[ci] == page {
                self.partial[ci] = next;
            }
            if next != 0 {
                (*(next as *mut Slab)).prev = prev;
            }
            (*slab).next = 0;
            (*slab).prev = 0;
        }
    }
}

/// Every byte before the 2-byte free-list link still holds the poison.
fn intact(object: usize, class: usize) -> bool {
    // Safety: a slot of a slab page owned by the heap.
    unsafe { (0..class - 2).all(|i| ptr::read((object + i) as *const u8) == POISON) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::{alloc, dealloc, Layout};
    use std::collections::BTreeMap;

    /// Page source over real, page-aligned host memory.
    struct HostPages {
        base: usize,
        used: Vec<bool>,
        layout: Layout,
    }

    impl HostPages {
        fn new(pages: usize) -> HostPages {
            let layout = Layout::from_size_align(pages * PAGE, PAGE).unwrap();
            // Safety: non-zero size, valid layout; freed in Drop.
            let base = unsafe { alloc(layout) } as usize;
            assert_ne!(base, 0);
            unsafe { std::ptr::write_bytes(base as *mut u8, 0x77, pages * PAGE) }; // noise: pages arrive dirty
            HostPages { base, used: vec![false; pages], layout }
        }
        fn in_range(&self, address: usize) -> bool {
            address >= self.base && address < self.base + self.used.len() * PAGE
        }
        fn in_use(&self) -> usize {
            self.used.iter().filter(|&&u| u).count()
        }
    }

    impl Drop for HostPages {
        fn drop(&mut self) {
            // Safety: allocated with this layout in `new`.
            unsafe { dealloc(self.base as *mut u8, self.layout) };
        }
    }

    impl Pages for HostPages {
        fn alloc(&mut self, count: usize) -> Option<usize> {
            let start = (0..=self.used.len().checked_sub(count)?).find(|&s| self.used[s..s + count].iter().all(|&u| !u))?;
            self.used[start..start + count].iter_mut().for_each(|u| *u = true);
            Some(self.base + start * PAGE)
        }
        fn owns(&self, address: usize) -> bool {
            self.in_range(address)
        }
        fn free(&mut self, address: usize, count: usize) -> bool {
            let Some(start) = address.checked_sub(self.base).filter(|o| o % PAGE == 0).map(|o| o / PAGE) else { return false };
            if start + count > self.used.len() || !self.used[start..start + count].iter().all(|&u| u) {
                return false;
            }
            self.used[start..start + count].iter_mut().for_each(|u| *u = false);
            true
        }
    }

    fn heap(pages: usize) -> Heap<HostPages> {
        Heap::new(HostPages::new(pages))
    }

    fn fill(block: *mut u8, size: usize, byte: u8) {
        // Safety: a block just returned by the heap, `size` bytes.
        unsafe { std::ptr::write_bytes(block, byte, size) };
    }

    fn holds(block: *mut u8, size: usize, byte: u8) -> bool {
        // Safety: as in `fill`.
        (0..size).all(|i| unsafe { *block.add(i) } == byte)
    }

    #[test]
    fn every_class_is_aligned_distinct_and_usable() {
        let mut heap = heap(64);
        let mut blocks = vec![];
        for (index, &class) in CLASSES.iter().enumerate() {
            for size in [class / 2 + 1, class] {
                for align in [1usize, 8, 16, class.min(PAGE)] {
                    let block = heap.alloc(size.max(1), align);
                    assert!(!block.is_null(), "size {size} align {align}");
                    assert_eq!(block as usize % align.max(1), 0);
                    assert_eq!(block as usize % class.max(align.min(class)), 0, "natural alignment of class {class}");
                    fill(block, size, index as u8 + 1);
                    blocks.push((block, size, align, index as u8 + 1));
                }
            }
        }
        for &(block, size, _, byte) in &blocks {
            assert!(holds(block, size, byte), "blocks must not overlap");
        }
        for &(block, size, align, _) in &blocks {
            assert_eq!(heap.free(block, size, align), Ok(()));
        }
        assert_eq!(heap.pages.in_use(), 0, "every page is returned");
        assert_eq!((heap.allocated_blocks, heap.slab_pages, heap.large_pages), (0, 0, 0));
    }

    #[test]
    fn large_blocks_use_contiguous_pages_and_return_them() {
        let mut heap = heap(40);
        let a = heap.alloc(3 * PAGE + 1, 8);
        let b = heap.alloc(2049, 4096);
        assert!(!a.is_null() && !b.is_null());
        assert_eq!(a as usize % PAGE, 0);
        assert_eq!(heap.large_pages, (4 + 1) + (1 + 1), "each large block carries one header page");
        fill(a, 3 * PAGE + 1, 0xab);
        assert!(heap.alloc(1, 8192).is_null(), "alignment above a page is refused");
        // A free with the wrong size cannot release part of a block, and a slab page is never a large block.
        assert_eq!(heap.free(a, 2 * PAGE, 8), Err(HeapError::Invalid), "wrong size");
        assert_eq!(heap.free(a.wrapping_add(PAGE), 2 * PAGE, 8), Err(HeapError::Invalid), "tail of a block");
        let slab = heap.alloc(64, 8);
        assert_eq!(heap.free(((slab as usize) & !(PAGE - 1)) as *mut u8, 3000, 8), Err(HeapError::Invalid), "slab page as a large block");
        assert_eq!(heap.free(slab, 64, 8), Ok(()));
        assert_eq!(heap.free(a, 3 * PAGE + 1, 8), Ok(()));
        assert!(holds(a, 0, 0) && (0..3 * PAGE + 1).all(|i| unsafe { *a.add(i) } == POISON), "large blocks are poisoned when freed");
        assert_eq!(heap.free(a, 3 * PAGE + 1, 8), Err(HeapError::Invalid), "the header is gone: no longer a live block");
        assert_eq!(heap.free(b, 2049, 4096), Ok(()));
        assert_eq!(heap.free(b.wrapping_add(8), 2049, 4096), Err(HeapError::Invalid));
        assert_eq!(heap.pages.in_use(), 0);
        assert!(heap.alloc(usize::MAX - 8, 8).is_null() && heap.alloc(usize::MAX, 1).is_null(), "no overflow on huge requests");
        assert_eq!(heap.free(0x10 as *mut u8, 3000, 8), Err(HeapError::Invalid), "outside the page source: rejected before any read");
        assert_eq!(heap.free(0x1000 as *mut u8, 64, 8), Err(HeapError::Invalid));
    }

    #[test]
    fn invalid_frees_are_rejected_without_touching_the_heap() {
        let mut heap = heap(8);
        let a = heap.alloc(100, 8); // class 128
        assert!(!a.is_null());
        let live = heap.allocated_blocks;
        assert_eq!(heap.free(a.wrapping_add(1), 100, 8), Err(HeapError::Invalid), "misaligned");
        assert_eq!(heap.free(a.wrapping_add(64), 100, 8), Err(HeapError::Invalid), "interior pointer");
        assert_eq!(heap.free(a, 300, 8), Err(HeapError::Invalid), "wrong class");
        assert_eq!(heap.free(((a as usize) & !(PAGE - 1)) as *mut u8, 100, 8), Err(HeapError::Invalid), "the slab header");
        assert_eq!(heap.free(std::ptr::null_mut(), 100, 8), Err(HeapError::Invalid));
        assert_eq!(heap.free(a, 0, 8), Err(HeapError::Invalid));
        assert_eq!(heap.free(a, 100, 3), Err(HeapError::Invalid));
        assert_eq!(heap.allocated_blocks, live);
        assert_eq!(heap.free(a, 100, 8), Ok(()));
        assert_eq!(heap.free(a, 100, 8), Err(HeapError::Invalid), "the empty page was returned and its header wiped");
    }

    #[test]
    fn double_free_is_detected_while_the_page_lives() {
        let mut heap = heap(8);
        let a = heap.alloc(64, 8);
        let keep = heap.alloc(64, 8); // keeps the page alive
        assert_eq!(heap.free(a, 64, 8), Ok(()));
        assert_eq!(heap.free(a, 64, 8), Err(HeapError::DoubleFree));
        heap.set_checks(true, false);
        assert_eq!(heap.free(a, 64, 8), Ok(()), "the control: without the bitmap check nothing is reported");
        let _ = keep;
    }

    #[test]
    fn use_after_free_quarantines_the_slot_and_the_allocation_succeeds() {
        let mut heap = heap(8);
        let a = heap.alloc(64, 8);
        let keep = heap.alloc(64, 8);
        assert_eq!(heap.free(a, 64, 8), Ok(()));
        // Control: freeing and allocating again without a write gives the same slot back.
        let again = heap.alloc(64, 8);
        assert_eq!(again, a, "LIFO reuse of the freed slot");
        assert_eq!(heap.quarantined_slots, 0);
        assert_eq!(heap.free(again, 64, 8), Ok(()));
        // A write to the last byte after free: caught, never handed out again.
        unsafe { *a.add(10) = 0x41 };
        let next = heap.alloc(64, 8);
        assert!(!next.is_null() && next != a);
        assert_eq!(heap.quarantined_slots, 1);
        // The quarantined slot still looks allocated: a (double) free of it must not put it back in circulation.
        assert_eq!(heap.free(a, 64, 8), Err(HeapError::DoubleFree));
        // The quarantined slot keeps its page alive for good.
        assert_eq!(heap.free(next, 64, 8), Ok(()));
        assert_eq!(heap.free(keep, 64, 8), Ok(()));
        assert_eq!(heap.pages.in_use(), 1, "the page with a quarantined slot is not returned");
        // Poison off: the same write goes unnoticed.
        let mut heap = heap_without_poison();
        let a = heap.alloc(64, 8);
        let _keep = heap.alloc(64, 8);
        heap.free(a, 64, 8).unwrap();
        unsafe { *a.add(10) = 0x41 };
        assert_eq!(heap.alloc(64, 8), a);
        assert_eq!(heap.quarantined_slots, 0);
    }

    #[test]
    fn a_damaged_free_list_link_never_causes_a_wild_access() {
        for (index, &class) in CLASSES.iter().enumerate() {
            for bad in [0x0000u16, 0x7fff, 0xfffe, 1, (PAGE / class) as u16, 0x00ff] {
                let mut heap = heap(8);
                let first = heap.alloc(class, 8);
                let keep = heap.alloc(class, 8);
                assert!(!first.is_null() && !keep.is_null());
                heap.free(first, class, 8).unwrap();
                // Corrupt the link of the freed slot (its last two bytes).
                unsafe { (first.add(class - 2) as *mut u16).write_unaligned(bad) };
                // Allocate everything the heap will give: every pointer stays inside heap pages, none is handed out twice.
                let mut seen = vec![keep];
                for _ in 0..(2 * PAGE / class + 4) {
                    let block = heap.alloc(class, 8);
                    if block.is_null() {
                        break;
                    }
                    assert!(heap.pages.in_range(block as usize), "wild pointer for class {index}, link {bad:#x}");
                    assert!(!seen.contains(&block), "block handed out twice for class {index}, link {bad:#x}");
                    seen.push(block);
                }
                // Accepted links (a valid free slot) are not damage: only an impossible or in-use link counts.
                let damaged = bad == 0 || bad as usize >= PAGE / class || bad as usize == 1 && reserved_slots(class) > 1
                    || (bad as usize) < reserved_slots(class);
                // Classes with a single usable slot per page free the whole page at once: no list left to damage.
                if damaged && PAGE / class - reserved_slots(class) >= 2 {
                    assert!(heap.quarantined_slots >= 1, "class {index}, link {bad:#x} went unnoticed");
                }
            }
        }
    }

    #[test]
    fn realloc_fits_exactly_the_same_class() {
        let heap = heap(1);
        assert!(heap.fits(40, 60, 8) && heap.fits(33, 64, 8) && heap.fits(2049 - 1, 1025, 8));
        assert!(!heap.fits(64, 65, 8) && !heap.fits(100, 3000, 8) && !heap.fits(3000, 3001, 8));
        assert!(!heap.fits(0, 8, 8) && !heap.fits(8, 0, 8) && !heap.fits(8, 8, 3));
        assert!(heap.fits(10, 16, 16), "16 bytes is the smallest class");
        assert!(!heap.fits(10, 17, 8), "17 bytes needs the next class");
    }

    fn heap_without_poison() -> Heap<HostPages> {
        let mut h = heap(8);
        h.set_checks(false, true);
        h
    }

    #[test]
    fn out_of_memory_returns_null_and_recovers() {
        let mut heap = heap(3);
        let mut blocks = vec![];
        loop {
            let block = heap.alloc(1024, 8);
            if block.is_null() {
                break;
            }
            blocks.push(block);
        }
        assert_eq!(blocks.len(), 3 * 3, "three pages of 1024-byte slabs: 3 usable slots each (the header takes one)");
        assert!(heap.alloc(4 * PAGE, 8).is_null());
        for block in blocks.drain(..) {
            heap.free(block, 1024, 8).unwrap();
        }
        assert_eq!(heap.pages.in_use(), 0);
        assert!(!heap.alloc(2 * PAGE, 8).is_null());
        assert!(heap.alloc(0, 8).is_null());
        assert!(heap.alloc(8, 0).is_null() && heap.alloc(8, 24).is_null());
    }

    /// Deterministic fuzz against a model: no overlap, contents intact, alignment, no leak, counters.
    #[test]
    fn fuzz_against_a_model() {
        let mut state = 0xdead_beef_cafe_f00du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..6 {
            let mut heap = heap(300);
            heap.set_checks(round % 2 == 0, true);
            let mut live: BTreeMap<usize, (usize, usize, u8)> = BTreeMap::new(); // address -> (size, align, byte)
            for step in 0..4000 {
                if live.is_empty() || next() % 5 < 3 {
                    let size = match next() % 10 {
                        0..=6 => 1 + (next() % 2048) as usize,
                        7 | 8 => 2049 + (next() % 12_000) as usize,
                        _ => 1 + (next() % 64) as usize,
                    };
                    let align = [1usize, 2, 4, 8, 16, 64, 256, 4096][(next() % 8) as usize];
                    let block = heap.alloc(size, align);
                    if block.is_null() {
                        continue;
                    }
                    let address = block as usize;
                    assert_eq!(address % align, 0, "alignment, step {step}");
                    // no overlap with the neighbours in address order
                    if let Some((&lo, &(lo_size, _, _))) = live.range(..address).next_back() {
                        assert!(lo + lo_size <= address, "overlap below");
                    }
                    if let Some((&hi, _)) = live.range(address..).next() {
                        assert!(address + size <= hi, "overlap above");
                    }
                    let byte = (next() % 251) as u8 + 1;
                    fill(block, size, byte);
                    live.insert(address, (size, align, byte));
                } else {
                    let pick = (next() as usize) % live.len();
                    let (&address, &(size, align, byte)) = live.iter().nth(pick).unwrap();
                    assert!(holds(address as *mut u8, size, byte), "content corrupted, step {step}");
                    assert_eq!(heap.free(address as *mut u8, size, align), Ok(()));
                    live.remove(&address);
                }
                assert_eq!(heap.allocated_blocks, live.len());
            }
            for (&address, &(size, align, byte)) in &live {
                assert!(holds(address as *mut u8, size, byte));
                assert_eq!(heap.free(address as *mut u8, size, align), Ok(()));
            }
            assert_eq!(heap.pages.in_use(), 0, "no page leaked (round {round})");
            assert_eq!((heap.allocated_blocks, heap.slab_pages, heap.large_pages), (0, 0, 0));
        }
    }
}
