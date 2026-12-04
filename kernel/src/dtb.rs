//! The device tree blob QEMU places at the start of RAM when given `-dtb` (direct ELF boot): the header is read
//! through the transitional direct map before the final tables exist, the content through the read-only mapping after.
//! The kernel never writes to it.
use core::ptr::read_volatile;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::{fdt, platform};

/// Physical address of the blob.
pub const BASE: u64 = 0x4000_0000;
static SIZE: AtomicU32 = AtomicU32::new(0);

fn virt() -> usize {
    platform::mmio(BASE)
}

/// Read magic and `totalsize` through the direct map (aligned 32-bit volatile loads, no struct casts).
/// Returns the validated byte length.
pub fn read_header() -> Result<u32, fdt::FdtError> {
    // Safety: the first RAM page is mapped (transitional block, then the read-only DTB pages); aligned 4-byte reads.
    let (magic, total) = unsafe {
        (u32::from_be(read_volatile(virt() as *const u32)), u32::from_be(read_volatile((virt() + 4) as *const u32)))
    };
    let size = fdt::checked_total_size(magic, total)?;
    SIZE.store(size, Relaxed);
    Ok(size)
}

/// Validated size recorded by `read_header` (0 when the header was invalid).
pub fn size() -> u32 {
    SIZE.load(Relaxed)
}

/// The blob, valid while the DTB pages are mapped. Faults if they are not.
pub fn blob() -> Option<&'static [u8]> {
    let size = size() as usize;
    if size == 0 {
        return None;
    }
    // Safety: `size` was validated against the 512 KiB zone and the pages are mapped Ro by the MMU module.
    Some(unsafe { core::slice::from_raw_parts(virt() as *const u8, size) })
}
