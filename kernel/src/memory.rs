//! The kernel's physical memory: zone discovery from the DTB and the global frame allocator.
use core::ptr::{addr_of_mut, read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, Ordering::SeqCst};

use crate::pmm::{FrameAllocator, FrameMem, FRAME};
use crate::platform::{phys_to_virt, KERNEL_BASE};
use crate::{dtb, fdt};

/// Largest zone tracked: 512 MiB. Anything above is reported as truncated, never silently dropped.
pub const MAX_FRAMES: u64 = 131_072;
const WORDS: usize = (MAX_FRAMES / 64) as usize;
/// RAM that the MMU module identity-maps read/write (see `pagetable::RAM_*`).
pub const MAPPED_RAM: (u64, u64) = (0x4000_0000, 0x4800_0000);

static mut USED: [u64; WORDS] = [0; WORDS];
static mut RESERVED: [u64; WORDS] = [0; WORDS];
static mut POISONED: [u64; WORDS] = [0; WORDS];
static mut ALLOCATOR: Option<FrameAllocator<'static>> = None;
static INITIALISED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    static __image_end: u8;
}

/// Frame content through the direct map (`KERNEL_BASE + pa`). Volatile 64-bit loops: no `memset`/`memcpy` calls.
pub struct DirectMap;

impl FrameMem for DirectMap {
    fn fill(&mut self, pa: u64, pattern: u64) {
        let frame = phys_to_virt(pa) as *mut u64;
        for word in 0..(FRAME / 8) as usize {
            // Safety: `pa` is a frame of the managed zone, mapped read/write by the direct map.
            unsafe { write_volatile(frame.add(word), pattern) };
        }
    }
    fn verify(&self, pa: u64, pattern: u64) -> bool {
        let frame = phys_to_virt(pa) as *const u64;
        // Safety: as in `fill`.
        (0..(FRAME / 8) as usize).all(|word| unsafe { read_volatile(frame.add(word)) } == pattern)
    }
}

pub struct Summary {
    pub base: u64,
    pub end: u64,
    pub total: u64,
    pub reserved: u64,
    pub free: u64,
    pub truncated: u64,
}

#[derive(Debug)]
#[allow(dead_code)]
pub enum InitError {
    NoBlob,
    Fdt(fdt::FdtError),
    /// Zero or several memory nodes: refused rather than guessed.
    MemoryNodes(usize),
    OutsideMappedRam,
    Allocator,
    AlreadyInitialised,
}

/// Build the global allocator from the DTB: one zone, clipped to the mapped RAM, with the image and every
/// DTB-declared reserved range removed from the free set.
pub fn init() -> Result<Summary, InitError> {
    if INITIALISED.swap(true, SeqCst) {
        return Err(InitError::AlreadyInitialised);
    }
    let blob = dtb::blob().ok_or(InitError::NoBlob)?;
    let memory = fdt::Fdt::parse(blob).and_then(|tree| tree.memory()).map_err(InitError::Fdt)?;
    if memory.count != 1 {
        return Err(InitError::MemoryNodes(memory.count));
    }
    let (declared_base, declared_size) = memory.regions[0];
    let declared_end = declared_base.checked_add(declared_size).ok_or(InitError::OutsideMappedRam)?;
    let (base, end) = (declared_base.max(MAPPED_RAM.0), declared_end.min(MAPPED_RAM.1));
    if base >= end || base % FRAME != 0 {
        return Err(InitError::OutsideMappedRam);
    }
    let frames = (end - base) / FRAME;
    let tracked = frames.min(MAX_FRAMES);
    // Whatever the DTB declares beyond what is mapped and tracked is reported, never dropped silently.
    let truncated = (declared_size / FRAME).saturating_sub(tracked);
    // Safety: single CPU, called once at boot before any allocation; the statics are used by nothing else.
    let allocator = unsafe {
        FrameAllocator::new(base, tracked, &mut *addr_of_mut!(USED), &mut *addr_of_mut!(RESERVED), &mut *addr_of_mut!(POISONED))
    }
    .map_err(|_| InitError::Allocator)?;
    // Safety: see above; the reference lives in the `ALLOCATOR` static for the rest of the boot.
    let allocator = unsafe { &mut *addr_of_mut!(ALLOCATOR) }.insert(allocator);
    allocator.set_checks(!cfg!(feature = "missing-pmm-poison"), !cfg!(feature = "missing-double-free-check"));
    // The linker symbol is a virtual address; the allocator reserves physical frames.
    let image_end = core::ptr::addr_of!(__image_end) as usize as u64 - KERNEL_BASE;
    allocator.reserve(base, image_end);
    for &(start, size) in &memory.reserved[..memory.reserved_count] {
        allocator.reserve(start, start.saturating_add(size));
    }
    Ok(Summary {
        base, end: base + tracked * FRAME, total: tracked, reserved: allocator.reserved_frames(),
        free: allocator.free_frames(), truncated,
    })
}

/// Address range `[low, high)` of the bitmap storage (must lie inside the reserved image).
pub fn storage_bounds() -> (u64, u64) {
    let planes = [addr_of_mut!(USED) as usize as u64, addr_of_mut!(RESERVED) as usize as u64, addr_of_mut!(POISONED) as usize as u64];
    let size = (WORDS * 8) as u64;
    (planes.iter().copied().min().unwrap_or(0), planes.iter().copied().max().unwrap_or(0) + size)
}

/// Run `body` with exclusive access to the global allocator (after `init`). IRQs are masked for the duration and the
/// reference cannot escape, so no two `&mut` ever coexist on this CPU. A future SMP kernel adds a lock here.
pub fn with_allocator<R>(body: impl FnOnce(&mut FrameAllocator<'static>) -> R) -> Option<R> {
    let saved = crate::arch::irq_save();
    // Safety: single CPU with IRQs masked; the borrow lives only inside `body`.
    let result = unsafe { (*addr_of_mut!(ALLOCATOR)).as_mut() }.map(body);
    crate::arch::irq_restore(saved);
    result
}
