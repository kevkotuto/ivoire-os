//! User address spaces: one L1/L2/L3 tree per process in TTBR0, built from the same descriptor encoder as the kernel
//! tables. The kernel runs with TTBR0 on the empty page ("pseudo-PAN": a stray kernel access to a user address faults
//! at level 1); `activate` installs the process root tagged with its ASID, `deactivate` goes back to the empty page.
//!
//! Every leaf frame mapped here is owned by the address space and freed by `destroy`, together with all table pages.
//! Roots, intermediate tables and user leaves all use the same zeroed-frame allocator. It clears each entire frame before
//! the page-table descriptor can expose it, including a frame reused for a different purpose. IRQs are masked around edits.
//!
//! Known debts (documented, not hidden): the EL0 entry stub must switch TTBR0 back to the empty page (lot 7.2: until then
//! the pseudo-PAN holds only while no EL0 code runs); ASIDs are not recycled at `destroy` (a TLB flush every 255 spaces);
//! SMP needs a lock on `ASIDS`, per-CPU active-ASID tracking and a broadcast flush on rollover.
use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};

use crate::arch::mmu;
use crate::arch::pagetable::{page_descriptor, table_descriptor, Perm, ENTRIES, PAGE_SIZE};
use crate::asid::{Asid, AsidAllocator};
use crate::elf::{USER_MAX, USER_MIN};
use crate::memory::{self, DirectMap};
use crate::platform::phys_to_virt;

const ADDRESS_MASK: u64 = 0x0000_ffff_ffff_f000;

// A user address must index the three table levels without aliasing (39-bit space).
const _: () = assert!(USER_MAX <= crate::arch::pagetable::VA_LIMIT && USER_MIN >= PAGE_SIZE);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AspaceError {
    OutOfRange,
    NotUserPermission,
    AlreadyMapped,
    NoMemory,
}

pub struct AddressSpace {
    root: u64,
    asid: Option<Asid>,
    leaf_frames: usize,
    table_frames: usize,
}

static mut ASIDS: AsidAllocator = AsidAllocator::new();

fn zeroed_frame() -> Option<u64> {
    // This is the allocation boundary for any page visible through an EL0 translation. Free-page poisoning is independent.
    memory::with_allocator(|frames| frames.alloc_zeroed(&mut DirectMap))?.ok()
}

fn free_frame(pa: u64) {
    // A failure here means the bookkeeping is corrupt: refuse to continue rather than leak or double-free silently.
    memory::with_allocator(|frames| frames.free(pa, &mut DirectMap)).and_then(Result::ok).expect("aspace: frame free failed");
}

fn table(pa: u64) -> *mut u64 {
    phys_to_virt(pa) as *mut u64
}

fn is_user(perm: Perm) -> bool {
    matches!(perm, Perm::UserRo | Perm::UserRx | Perm::UserRw)
}

fn with_irqs_masked<R>(body: impl FnOnce() -> R) -> R {
    let saved = crate::arch::irq_save();
    let result = body();
    crate::arch::irq_restore(saved);
    result
}

/// Read entry `index` of the table at `pa`, creating a zeroed next-level table when it is empty and `create` is set.
/// Returns the next table's physical address and whether it was just created.
fn descend(pa: u64, index: usize, create: bool) -> Result<Option<(u64, bool)>, AspaceError> {
    // Safety: `pa` is a table page owned by an address space (direct-mapped); `index < 512`.
    let entry = unsafe { read_volatile(table(pa).add(index)) };
    if entry != 0 {
        return Ok(Some((entry & ADDRESS_MASK, false)));
    }
    if !create {
        return Ok(None);
    }
    let next = zeroed_frame().ok_or(AspaceError::NoMemory)?;
    // Safety: as above; the descriptor is published with a barrier before any walk can need it.
    unsafe { write_volatile(table(pa).add(index), table_descriptor(next)) };
    Ok(Some((next, true)))
}

impl AddressSpace {
    pub fn create() -> Option<AddressSpace> {
        let root = zeroed_frame()?;
        Some(AddressSpace { root, asid: None, leaf_frames: 0, table_frames: 1 })
    }

    pub fn root(&self) -> u64 {
        self.root
    }

    pub fn leaf_frames(&self) -> usize {
        self.leaf_frames
    }

    pub fn table_frames(&self) -> usize {
        self.table_frames
    }

    /// Map a freshly zeroed frame owned by this address space at `va` and return its physical address.
    pub fn map_zeroed(&mut self, va: u64, perm: Perm) -> Result<u64, AspaceError> {
        if !is_user(perm) {
            return Err(AspaceError::NotUserPermission);
        }
        if va % PAGE_SIZE != 0 || va < USER_MIN || va >= USER_MAX {
            return Err(AspaceError::OutOfRange);
        }
        with_irqs_masked(|| {
            let (i1, i2, i3) = (((va >> 30) & 511) as usize, ((va >> 21) & 511) as usize, ((va >> 12) & 511) as usize);
            let mut created = 0;
            let (l2, c2) = descend(self.root, i1, true)?.ok_or(AspaceError::NoMemory)?;
            created += usize::from(c2);
            let l3 = match descend(l2, i2, true) {
                Ok(next) => next.ok_or(AspaceError::NoMemory),
                Err(error) => Err(error),
            };
            let (l3, c3) = match l3 {
                Ok(pair) => pair,
                Err(error) => {
                    self.table_frames += created;
                    return Err(error);
                }
            };
            created += usize::from(c3);
            self.table_frames += created;
            // Safety: `l3` is a table page of this address space; `i3 < 512`.
            if unsafe { read_volatile(table(l3).add(i3)) } != 0 {
                return Err(AspaceError::AlreadyMapped);
            }
            let frame = zeroed_frame().ok_or(AspaceError::NoMemory)?;
            // Safety: as above. invalid -> valid needs no TLB maintenance, only ordering.
            unsafe { write_volatile(table(l3).add(i3), page_descriptor(frame, perm)) };
            // Safety: barriers only.
            unsafe { asm!("dsb ishst", "isb", options(nostack)) };
            self.leaf_frames += 1;
            Ok(frame)
        })
    }

    /// Install this address space in TTBR0, tagged with its ASID (flushing the TLB first on a generation rollover).
    pub fn activate(&mut self) {
        with_irqs_masked(|| {
            // Leave the previous space first: a rollover flush must not run while a dying generation's root is still
            // in TTBR0 (its entries could be refilled between the flush and the switch).
            Self::deactivate();
            // Safety: single CPU, IRQs masked: the allocator reference does not escape.
            let (asid, flush) = unsafe { (*core::ptr::addr_of_mut!(ASIDS)).assign(self.asid) };
            debug_assert!(asid.value != 0, "ASID 0 belongs to the empty TTBR0 page (pseudo-PAN)");
            self.asid = Some(asid);
            // Safety: TTBR0 write with a valid root and ASID; the kernel never touches user addresses meanwhile.
            unsafe {
                if flush {
                    asm!("dsb ishst", "tlbi vmalle1is", "dsb ish", "isb", options(nostack));
                }
                asm!("msr TTBR0_EL1, {v}", "isb", v = in(reg) self.root | (u64::from(asid.value) << 48), options(nostack));
            }
        });
    }

    /// Switch TTBR0 back to the empty page (ASID 0): the kernel's normal state.
    pub fn deactivate() {
        let (_, empty, _) = mmu::expected_registers();
        // Safety: installing the all-zero table; nothing is mapped through it.
        unsafe { asm!("msr TTBR0_EL1, {v}", "isb", v = in(reg) empty, options(nostack)) };
    }

    /// Free every leaf frame and table page; the TLB entries of its ASID are invalidated first.
    pub fn destroy(mut self) {
        with_irqs_masked(|| {
            Self::deactivate();
            // Safety: TLB maintenance by ASID; operand is `ASID << 48`.
            if let Some(asid) = self.asid.filter(|a| unsafe { (*core::ptr::addr_of!(ASIDS)).is_current(*a) }) {
                unsafe { asm!("dsb ishst", "tlbi aside1is, {v}", "dsb ish", "isb", v = in(reg) u64::from(asid.value) << 48, options(nostack)) };
            }
            for i1 in 0..ENTRIES {
                if let Ok(Some((l2, _))) = descend(self.root, i1, false) {
                    for i2 in 0..ENTRIES {
                        if let Ok(Some((l3, _))) = descend(l2, i2, false) {
                            for i3 in 0..ENTRIES {
                                // Safety: table page owned by this address space.
                                let entry = unsafe { read_volatile(table(l3).add(i3)) };
                                if entry != 0 {
                                    free_frame(entry & ADDRESS_MASK);
                                    self.leaf_frames -= 1;
                                }
                            }
                            free_frame(l3);
                            self.table_frames -= 1;
                        }
                    }
                    free_frame(l2);
                    self.table_frames -= 1;
                }
            }
            free_frame(self.root);
            self.table_frames -= 1;
            assert!(self.leaf_frames == 0 && self.table_frames == 0, "aspace: bookkeeping mismatch on destroy");
        });
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        // `destroy` empties the counters; dropping any other way would leak the whole tree.
        debug_assert!(self.leaf_frames == 0 && self.table_frames == 0, "aspace: dropped without destroy");
    }
}

/// Make instruction fetches see the bytes just written through the direct map into the frame at `pa` (a loader calls
/// this for every `UserRx` frame before the first EL0 run; also needed for a recycled frame that held code before).
pub fn sync_icache(pa: u64) {
    let start = phys_to_virt(pa);
    let ctr: u64;
    // Safety: CTR_EL0 read (line sizes in words, log2).
    unsafe { asm!("mrs {0}, CTR_EL0", out(reg) ctr, options(nomem, nostack, preserves_flags)) };
    let (dline, iline) = (4u64 << ((ctr >> 16) & 0xf), 4u64 << (ctr & 0xf));
    // Safety: cache maintenance by VA on a direct-mapped frame. Clean the data lines to the point of unification, then
    // invalidate the instruction lines (by VA: invalidating the whole I-cache would also flush QEMU's translation cache).
    unsafe {
        let mut line = start & !(dline - 1);
        while line < start + PAGE_SIZE {
            asm!("dc cvau, {l}", l = in(reg) line, options(nostack));
            line += dline;
        }
        asm!("dsb ish", options(nostack));
        let mut line = start & !(iline - 1);
        while line < start + PAGE_SIZE {
            asm!("ic ivau, {l}", l = in(reg) line, options(nostack));
            line += iline;
        }
        asm!("dsb ish", "isb", options(nostack));
    }
}

/// Current ASID generation (the self-tests assert that a rollover really happened).
pub fn asid_generation() -> u64 {
    // Safety: single CPU; a plain read of a word.
    unsafe { (*core::ptr::addr_of!(ASIDS)).generation() }
}

/// Hardware translation of `va` as EL0 would see it (`AT S1E0R` / `S1E0W`): `Ok(pa)` or `Err(fault status)`.
///
/// Only meaningful with the space active; IRQs are masked so no handler can overwrite `PAR_EL1` before the read.
pub fn at_el0(va: u64, write: bool) -> Result<u64, u64> {
    let saved = crate::arch::irq_save();
    let result = at_el0_masked(va, write);
    crate::arch::irq_restore(saved);
    result
}

fn at_el0_masked(va: u64, write: bool) -> Result<u64, u64> {
    let par: u64;
    // Safety: address translation instruction; only reads tables and writes PAR_EL1.
    unsafe {
        if write {
            asm!("at s1e0w, {va}", "isb", "mrs {par}, PAR_EL1", va = in(reg) va, par = out(reg) par, options(nostack));
        } else {
            asm!("at s1e0r, {va}", "isb", "mrs {par}, PAR_EL1", va = in(reg) va, par = out(reg) par, options(nostack));
        }
    }
    if par & 1 == 0 { Ok(par & ADDRESS_MASK | (va & 0xfff)) } else { Err((par >> 1) & 0x3f) }
}
