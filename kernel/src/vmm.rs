//! Kernel virtual memory manager: dynamic 4 KiB mappings in the `KSTACKS` window of TTBR1, and guarded thread stacks.
//!
//! The window (1 GiB at `KERNEL_BASE + 0x1_0000_0000`) is outside the direct map. Page-table pages for it are taken
//! from the frame allocator on demand and **never freed** (links are created once; this keeps SMP simple and safe).
//! Each stack has two 16 KiB unmapped guards. The desktop uses a larger stack for session teardown. Descriptors are encoded by
//! the same code as the boot tables (`pagetable.rs`).
use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};

use crate::arch::mmu;
use crate::arch::pagetable::{page_descriptor, table_descriptor, Perm, ENTRIES, KERNEL_BASE, PAGE_SIZE};
use crate::memory::{self, DirectMap};
use crate::platform::phys_to_virt;
use crate::slots::SlotMap;

pub const WINDOW_BASE: u64 = KERNEL_BASE + 0x1_0000_0000;
const WINDOW_L1_INDEX: usize = 4;
pub const SLOT_SIZE: u64 = 2 * GUARD_SIZE + STACK_SIZE;
pub const GUARD_SIZE: u64 = 16 * 1024;
// The input worker can replace a session while disposing the previous DNS
// state and clipboard. Keep the extra headroom specific to that profile.
pub const STACK_PAGES: usize = if cfg!(feature = "desktop-session") { 12 } else { 8 };
pub const STACK_SIZE: u64 = STACK_PAGES as u64 * PAGE_SIZE;
/// 4096 slots: at most 320 MiB of virtual space, far more than the frames that could back them.
const SLOTS: usize = 4096;
const ADDRESS_MASK: u64 = 0x0000_ffff_ffff_f000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VmmError {
    NotReady,
    OutOfRange,
    AlreadyMapped,
    NoMemory,
}

/// A mapped thread stack: `low .. top` is usable (`top` is the initial `SP`, 16-byte aligned).
#[derive(Clone, Copy, Debug)]
pub struct KStack {
    pub slot: usize,
    pub low: u64,
    pub top: u64,
    frames: [u64; STACK_PAGES],
}

struct Vmm {
    l2_pa: u64,
    slots: SlotMap,
    tables: usize,
    ready: bool,
    /// Shared frame mapped over the guards by the negative-control scenario only.
    guard_frame: u64,
}

static mut VMM: Vmm = Vmm { l2_pa: 0, slots: SlotMap::new(SLOTS), tables: 0, ready: false, guard_frame: 0 };

fn with<R>(body: impl FnOnce(&mut Vmm) -> R) -> R {
    let saved = crate::arch::irq_save();
    // Safety: IRQs masked on the only CPU; the reference does not escape `body`.
    let result = body(unsafe { &mut *core::ptr::addr_of_mut!(VMM) });
    crate::arch::irq_restore(saved);
    result
}

fn zeroed_frame() -> Option<u64> {
    memory::with_allocator(|frames| frames.alloc_zeroed(&mut DirectMap))?.ok()
}

fn table(pa: u64) -> *mut u64 {
    phys_to_virt(pa) as *mut u64
}

/// Publish a new valid descriptor (invalid → valid needs no TLB maintenance, only ordering).
fn publish() {
    // Safety: barriers only.
    unsafe { asm!("dsb ishst", "isb", options(nostack)) };
}

/// Make the descriptor invalid, then invalidate the TLB entry for `va` on all CPUs (the operand is `VA >> 12`).
fn unpublish(va: u64) {
    // Safety: TLB maintenance for a kernel address; the descriptor was already cleared.
    unsafe { asm!("dsb ishst", "tlbi vaae1is, {0}", "dsb ish", "isb", in(reg) va >> 12, options(nostack)) };
}

impl Vmm {
    fn map(&mut self, va: u64, pa: u64, perm: Perm) -> Result<(), VmmError> {
        if !self.ready {
            return Err(VmmError::NotReady);
        }
        if va < WINDOW_BASE || va >= WINDOW_BASE + (1 << 30) || va % PAGE_SIZE != 0 {
            return Err(VmmError::OutOfRange);
        }
        let l2 = table(self.l2_pa);
        let i2 = ((va >> 21) & 511) as usize;
        // Safety: the L2 table page is ours; indices are masked to 0..512.
        let mut entry = unsafe { read_volatile(l2.add(i2)) };
        if entry == 0 {
            let l3_pa = zeroed_frame().ok_or(VmmError::NoMemory)?;
            entry = table_descriptor(l3_pa);
            unsafe { write_volatile(l2.add(i2), entry) };
            self.tables += 1;
        }
        let l3 = table(entry & ADDRESS_MASK);
        let i3 = ((va >> 12) & 511) as usize;
        // Safety: as above for the L3 table.
        unsafe {
            if read_volatile(l3.add(i3)) != 0 {
                return Err(VmmError::AlreadyMapped);
            }
            write_volatile(l3.add(i3), page_descriptor(pa, perm));
        }
        publish();
        Ok(())
    }

    /// Returns the physical frame that was mapped, or `None` when nothing was.
    fn unmap(&mut self, va: u64) -> Option<u64> {
        if !self.ready || va < WINDOW_BASE || va >= WINDOW_BASE + (1 << 30) || va % PAGE_SIZE != 0 {
            return None;
        }
        // Safety: reads/writes only table pages created by `map`.
        let pa = unsafe {
            let entry = read_volatile(table(self.l2_pa).add(((va >> 21) & 511) as usize));
            if entry == 0 {
                return None;
            }
            let slot = table(entry & ADDRESS_MASK).add(((va >> 12) & 511) as usize);
            let descriptor = read_volatile(slot);
            if descriptor == 0 {
                return None;
            }
            write_volatile(slot, 0);
            descriptor & ADDRESS_MASK
        };
        unpublish(va);
        Some(pa)
    }
}

/// Create the window: one L2 table linked from the live final L1 table. Idempotent.
pub fn init() -> Result<(), VmmError> {
    with(|vmm| {
        if vmm.ready {
            return Ok(());
        }
        let l2_pa = zeroed_frame().ok_or(VmmError::NoMemory)?;
        let root = mmu::root_table();
        // Safety: the live final L1 table (private to the MMU module); entry 4 is unused (invalid) until now.
        unsafe {
            if read_volatile(root.add(WINDOW_L1_INDEX)) != 0 || WINDOW_L1_INDEX >= ENTRIES {
                return Err(VmmError::AlreadyMapped);
            }
            write_volatile(root.add(WINDOW_L1_INDEX), table_descriptor(l2_pa));
        }
        publish();
        vmm.l2_pa = l2_pa;
        vmm.ready = true;
        Ok(())
    })
}

pub fn map(va: u64, pa: u64, perm: Perm) -> Result<(), VmmError> {
    with(|vmm| vmm.map(va, pa, perm))
}

pub fn unmap(va: u64) -> Option<u64> {
    with(|vmm| vmm.unmap(va))
}

/// Page-table pages created for the window so far (they are kept for good).
pub fn table_pages() -> usize {
    with(|vmm| vmm.tables) + usize::from(with(|vmm| vmm.ready))
}

pub fn used_slots() -> usize {
    with(|vmm| vmm.slots.used())
}

/// A zeroed, mapped, guarded stack. `None` when no slot or no frame is left (everything is rolled back).
pub fn alloc_stack() -> Option<KStack> {
    let slot = with(|vmm| if vmm.ready { vmm.slots.alloc() } else { None })?;
    let low = WINDOW_BASE + slot as u64 * SLOT_SIZE + GUARD_SIZE;
    let mut stack = KStack { slot, low, top: low + STACK_SIZE, frames: [0; STACK_PAGES] };
    for index in 0..STACK_PAGES {
        let mapped = zeroed_frame().and_then(|frame| {
            stack.frames[index] = frame;
            with(|vmm| vmm.map(low + index as u64 * PAGE_SIZE, frame, Perm::Rw)).ok()
        });
        if mapped.is_none() {
            release(&stack, index + usize::from(stack.frames[index] != 0));
            return None;
        }
    }
    if cfg!(feature = "missing-vmm-guard") {
        // Negative control: map both guards (to one shared frame), as an allocator with no guards would.
        let guard_frame = with(|vmm| {
            if vmm.guard_frame == 0 {
                vmm.guard_frame = zeroed_frame().unwrap_or(0);
            }
            vmm.guard_frame
        });
        for page in 0..(GUARD_SIZE / PAGE_SIZE) {
            let _ = map(low - GUARD_SIZE + page * PAGE_SIZE, guard_frame, Perm::Rw);
            let _ = map(stack.top + page * PAGE_SIZE, guard_frame, Perm::Rw);
        }
    }
    Some(stack)
}

/// Unmap the first `pages` stack pages and return their frames (used on failure and on release).
fn release(stack: &KStack, pages: usize) {
    for index in (0..pages).rev() {
        let va = stack.low + index as u64 * PAGE_SIZE;
        let frame = unmap(va).or((stack.frames[index] != 0).then_some(stack.frames[index]));
        if let Some(frame) = frame {
            memory::with_allocator(|frames| frames.free(frame, &mut DirectMap));
        }
    }
    with(|vmm| vmm.slots.free(stack.slot));
}

pub fn free_stack(stack: &KStack) {
    if cfg!(feature = "missing-vmm-guard") {
        for page in 0..(GUARD_SIZE / PAGE_SIZE) {
            unmap(stack.low - GUARD_SIZE + page * PAGE_SIZE);
            unmap(stack.top + page * PAGE_SIZE);
        }
    }
    release(stack, STACK_PAGES);
}
