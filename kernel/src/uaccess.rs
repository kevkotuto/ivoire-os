//! Kernel instance of the pure user-memory walker (`usercopy.rs`): the physical memory is read and written through the
//! direct map, and a frame counts as RAM only when the frame allocator manages it and has handed it out.
//!
//! The copy always walks the tables of the address space it is given (never `TTBR0`, which is the empty page while the
//! kernel runs). IRQs are masked from the walk to the end of the copy: no frame can be freed in between (single CPU).
use core::ptr::{copy_nonoverlapping, read_volatile};

use crate::aspace::AddressSpace;
use crate::memory;
use crate::platform::phys_to_virt;
use crate::usercopy::{self, Fault, PhysMem};

struct DirectMem;

impl PhysMem for DirectMem {
    fn read_u64(&self, pa: u64) -> Option<u64> {
        if pa % 8 != 0 || !self.is_ram_frame(pa & !0xfff) {
            return None;
        }
        // Safety: an 8-aligned address inside an allocated RAM frame, reached through the direct map.
        Some(unsafe { read_volatile(phys_to_virt(pa) as *const u64) })
    }

    fn is_ram_frame(&self, pa: u64) -> bool {
        pa % 4096 == 0
            && memory::with_allocator(|frames| {
                (frames.base()..frames.end()).contains(&pa) && !frames.is_free(pa) && !frames.is_reserved(pa)
            })
            .unwrap_or(false)
    }

    fn read(&self, pa: u64, out: &mut [u8]) {
        // Safety: the walker validated `pa..pa + len` as lying inside one allocated frame.
        unsafe { copy_nonoverlapping(phys_to_virt(pa) as *const u8, out.as_mut_ptr(), out.len()) };
    }

    fn write(&mut self, pa: u64, data: &[u8]) {
        // Safety: as in `read`.
        unsafe { copy_nonoverlapping(data.as_ptr(), phys_to_virt(pa) as *mut u8, data.len()) };
    }
}

pub fn copy_from_user(space: &AddressSpace, va: u64, out: &mut [u8]) -> Result<(), Fault> {
    let saved = crate::arch::irq_save();
    let result = usercopy::copy_from_user(&DirectMem, space.root(), va, out);
    crate::arch::irq_restore(saved);
    result
}

pub fn copy_to_user(space: &AddressSpace, va: u64, data: &[u8]) -> Result<(), Fault> {
    let saved = crate::arch::irq_save();
    let result = usercopy::copy_to_user(&mut DirectMem, space.root(), va, data);
    crate::arch::irq_restore(saved);
    result
}

/// Page-granular translation for tests (compared against the hardware `AT` oracle).
pub fn translate(space: &AddressSpace, va: u64, access: usercopy::Access) -> Result<u64, Fault> {
    let saved = crate::arch::irq_save();
    let result = usercopy::translate_page(&DirectMem, space.root(), va, access);
    crate::arch::irq_restore(saved);
    result
}

/// Test-only privileged write into an executable user page (`UserRx`, which `copy_to_user` refuses): translate for
/// *execute*, write through the direct map, then make instruction fetch see the bytes. Reachable only through the
/// armed `SYS_TEST_PATCH_CODE` system call. The patch must stay inside one page.
pub(crate) fn patch_code(space: &AddressSpace, va: u64, data: &[u8]) -> Result<(), Fault> {
    if data.len() > 4096 - (va & 0xfff) as usize {
        return Err(Fault::OutOfRange);
    }
    let saved = crate::arch::irq_save();
    let result = usercopy::translate_page(&DirectMem, space.root(), va & !0xfff, usercopy::Access::Exec).map(|page| {
        DirectMem.write(page + (va & 0xfff), data);
        crate::aspace::sync_icache(page);
    });
    crate::arch::irq_restore(saved);
    result
}

/// Can the whole range be written by the process? (A pre-check for calls that must not consume anything before they know
/// the result will be delivered: nothing changes between this walk and the copy on a single CPU with IRQs masked.)
pub fn writable(space: &AddressSpace, va: u64, len: usize) -> bool {
    let saved = crate::arch::irq_save();
    let ok = usercopy::translate_range(&DirectMem, space.root(), va, len, usercopy::Access::Write).is_ok();
    crate::arch::irq_restore(saved);
    ok
}
