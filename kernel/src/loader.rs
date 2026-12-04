//! ELF loader glue: `elf::parse` describes the image, this module builds the address space (segments, BSS, stack) and
//! starts the process. Frames are zeroed at allocation, so BSS, page heads/tails and the stack start clean; only file bytes
//! are copied, through the direct map. Every executable page is synchronised for instruction fetch. Any error destroys
//! the half-built space (no leak on failure).
use core::ptr::copy_nonoverlapping;

use crate::arch::pagetable::Perm;
use crate::caps::Object;
use crate::sysabi::Heap;
use crate::aspace::{self, AddressSpace, AspaceError};
use crate::elf::{self, ElfError, SegmentPerm, PAGE, STACK_LOW, STACK_SIZE, STACK_TOP};
use crate::platform::phys_to_virt;
use crate::process;
use crate::sched_core::Tid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadError {
    Elf(ElfError),
    Map(AspaceError),
    NoMemory,
}

pub struct Loaded {
    pub space: AddressSpace,
    pub entry: u64,
    pub sp: u64,
    pub heap: Heap,
}

fn perm(segment: SegmentPerm) -> Perm {
    match segment {
        SegmentPerm::Ro => Perm::UserRo,
        SegmentPerm::Rx => Perm::UserRx,
        SegmentPerm::Rw => Perm::UserRw,
    }
}

fn populate(space: &mut AddressSpace, bytes: &[u8], image: &elf::Image) -> Result<(), LoadError> {
    for segment in image.segments() {
        for page in 0..segment.page_count() {
            let frame = space.map_zeroed(segment.page_va(page), perm(segment.perm)).map_err(LoadError::Map)?;
            let (dst, src, len) = segment.page_copy(page);
            if len > 0 {
                // Safety: a frame this space owns (direct map); `dst + len <= PAGE`, `src + len` lies inside `bytes`
                // (validated by `elf::parse`).
                unsafe { copy_nonoverlapping(bytes.as_ptr().add(src), (phys_to_virt(frame) as *mut u8).add(dst), len) };
            }
            if segment.perm == SegmentPerm::Rx {
                aspace::sync_icache(frame);
            }
        }
    }
    for page in 0..STACK_SIZE / PAGE {
        space.map_zeroed(STACK_LOW + page * PAGE, Perm::UserRw).map_err(LoadError::Map)?;
    }
    Ok(())
}

/// Validate `bytes` and build the address space (not started).
pub fn load(bytes: &[u8]) -> Result<Loaded, LoadError> {
    let image = elf::parse(bytes).map_err(LoadError::Elf)?;
    let mut space = AddressSpace::create().ok_or(LoadError::NoMemory)?;
    match populate(&mut space, bytes, &image) {
        Ok(()) => {
            let (start, limit) = image.heap_region();
            Ok(Loaded { space, entry: image.entry, sp: STACK_TOP, heap: Heap { start, cur: start, mapped: start, limit } })
        }
        Err(error) => {
            space.destroy();
            Err(error)
        }
    }
}

/// Load and start a process from an ELF image, with no capability at all.
pub fn spawn(bytes: &[u8]) -> Result<Tid, LoadError> {
    spawn_with(bytes, &[])
}

/// Load and start a process holding exactly `caps` (handles `(1 << 16) | index`, in order).
pub fn spawn_with(bytes: &[u8], caps: &[(Object, u32)]) -> Result<Tid, LoadError> {
    spawn_with_budget(bytes, caps, 0)
}

/// Like `spawn_with`, and the process may itself create `budget` children (through a Spawner capability).
pub fn spawn_with_budget(bytes: &[u8], caps: &[(Object, u32)], budget: u8) -> Result<Tid, LoadError> {
    let Loaded { space, entry, sp, heap } = load(bytes)?;
    process::create_with(space, entry, sp, heap, caps, budget).map(|(tid, _)| tid).map_err(|space| {
        space.destroy();
        LoadError::NoMemory
    })
}
