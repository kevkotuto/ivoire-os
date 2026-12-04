//! The kernel's global allocator: the pure slab heap over frames from the physical memory manager, reached through
//! the direct map. Every operation runs with IRQs masked (single CPU); a SMP kernel adds a lock here.
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering::SeqCst};

use crate::heap::{Heap, Pages, PAGE};
use crate::memory::{self, DirectMap};
use crate::platform::{phys_to_virt, KERNEL_BASE};
use crate::{arch, pmm::FRAME};

/// Whole pages from the frame allocator, as direct-map virtual addresses.
pub struct KernelPages;

impl Pages for KernelPages {
    fn alloc(&mut self, count: usize) -> Option<usize> {
        let pa = memory::with_allocator(|frames| {
            if count == 1 { frames.alloc(&DirectMap) } else { frames.alloc_contiguous(count as u64, &DirectMap) }
        })?
        .ok()?;
        Some(phys_to_virt(pa) as usize)
    }

    fn owns(&self, address: usize) -> bool {
        let Some(pa) = (address as u64).checked_sub(KERNEL_BASE) else { return false };
        memory::with_allocator(|frames| pa >= frames.base() && pa < frames.end()) == Some(true)
    }

    fn free(&mut self, address: usize, count: usize) -> bool {
        let Some(pa) = (address as u64).checked_sub(KERNEL_BASE) else { return false };
        memory::with_allocator(|frames| (0..count as u64).all(|i| frames.free(pa + i * FRAME, &mut DirectMap).is_ok())) == Some(true)
    }
}

const _: () = assert!(PAGE as u64 == FRAME);

pub struct KernelHeap {
    heap: UnsafeCell<Heap<KernelPages>>,
    /// Set while the heap is being operated on: an allocation requested from inside (a panic or exception handler
    /// that allocates) would alias the `&mut Heap` and is refused instead.
    busy: AtomicBool,
}

// Safety: every access runs with IRQs masked on the only CPU and behind the `busy` flag (see `with`).
unsafe impl Sync for KernelHeap {}

impl KernelHeap {
    const fn new() -> KernelHeap {
        KernelHeap { heap: UnsafeCell::new(Heap::new(KernelPages)), busy: AtomicBool::new(false) }
    }

    /// `None` when the heap is already in use (reentrant call).
    fn with<R>(&self, body: impl FnOnce(&mut Heap<KernelPages>) -> R) -> Option<R> {
        let saved = arch::irq_save();
        if self.busy.swap(true, SeqCst) {
            arch::irq_restore(saved);
            return None;
        }
        // Safety: IRQs are masked, there is one CPU and `busy` excludes any nested use: no other reference exists.
        let result = body(unsafe { &mut *self.heap.get() });
        self.busy.store(false, SeqCst);
        arch::irq_restore(saved);
        Some(result)
    }

    /// Apply the negative-control knobs (both defences are on unless a scenario switches one off).
    pub fn configure(&self) {
        self.with(|heap| heap.set_checks(!cfg!(feature = "missing-heap-poison"), !cfg!(feature = "missing-heap-double-free-check")));
    }

    pub fn stats(&self) -> (usize, usize, usize, usize) {
        self.with(|heap| (heap.allocated_blocks, heap.slab_pages, heap.large_pages, heap.quarantined_slots)).unwrap_or_default()
    }

    /// Self-test hook: an allocation attempted while the heap is busy must be refused (null), never served.
    pub fn refuses_reentrant_allocation(&self) -> bool {
        let layout = Layout::from_size_align(16, 8).unwrap_or(Layout::new::<u64>());
        // Safety: the inner call is exactly the reentrancy being tested; it must return null without touching the heap.
        self.with(|_| unsafe { self.alloc(layout) }.is_null()) == Some(true)
    }
}

unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.with(|heap| heap.alloc(layout.size(), layout.align())).unwrap_or(core::ptr::null_mut())
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        match self.with(|heap| heap.free(block, layout.size(), layout.align())) {
            Some(Ok(())) => {}
            // A rejected free is heap corruption (double free, wrong size, wild pointer): never continue.
            Some(Err(_)) => crate::fatal_panic("heap_corruption"),
            None => crate::fatal_panic("heap_reentrancy"),
        }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // Same slab class: the block already has room, keep it.
        if self.with(|heap| heap.fits(layout.size(), new_size, layout.align())) == Some(true) {
            return block;
        }
        // Safety: `new_size` is non-zero and does not overflow when rounded, by the `GlobalAlloc::realloc` contract.
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        let new_block = unsafe { self.alloc(new_layout) };
        if !new_block.is_null() {
            // Safety: both blocks are live and at least `min(old, new)` bytes long; they do not overlap.
            unsafe {
                core::ptr::copy_nonoverlapping(block, new_block, layout.size().min(new_size));
                self.dealloc(block, layout);
            }
        }
        new_block
    }
}

#[global_allocator]
pub static HEAP: KernelHeap = KernelHeap::new();
