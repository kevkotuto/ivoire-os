//! Optional QEMU ramfb display. The local UI owns the sole CPU writer after boot.
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::memory::{self, DirectMap};
use crate::platform::phys_to_virt;
use crate::pmm::{FRAME, FrameMem};
use crate::server::fw_cfg::{DmaResult, Firmware, RAMFB_CONFIG_BYTES};

const SCALE: usize = if cfg!(feature = "desktop-hidpi") { 2 } else { 1 };
const WIDTH: usize = 800 * SCALE;
const HEIGHT: usize = 480 * SCALE;
const STRIDE: usize = WIDTH;
const BYTES: usize = STRIDE * HEIGHT * size_of::<u32>();
const PAGES: u64 = (BYTES as u64).div_ceil(FRAME);
const FOURCC: u32 = u32::from_le_bytes(*b"XR24");
const BACKGROUND: u32 = 0x00182034;

static INIT: AtomicBool = AtomicBool::new(false);
// The host benchmark reads this symbol to time a verified pixel before copying a full frame.
#[unsafe(no_mangle)]
static RAMFB_PHYSICAL_BASE: AtomicU64 = AtomicU64::new(0);

fn configuration(base: u64) -> [u8; RAMFB_CONFIG_BYTES] {
    let mut bytes = [0; RAMFB_CONFIG_BYTES];
    bytes[..8].copy_from_slice(&base.to_be_bytes());
    bytes[8..12].copy_from_slice(&FOURCC.to_be_bytes());
    bytes[16..20].copy_from_slice(&(WIDTH as u32).to_be_bytes());
    bytes[20..24].copy_from_slice(&(HEIGHT as u32).to_be_bytes());
    bytes[24..28].copy_from_slice(&((STRIDE * size_of::<u32>()) as u32).to_be_bytes());
    bytes
}

fn release(base: u64, pages: u64) {
    memory::with_allocator(|allocator| {
        for page in 0..pages {
            let _ = allocator.free(base + page * FRAME, &mut DirectMap);
        }
    });
}

/// Called by the boot thread before local input and the other server tasks start.
pub fn init() -> bool {
    if INIT.swap(true, Ordering::AcqRel) {
        return RAMFB_PHYSICAL_BASE.load(Ordering::Acquire) != 0;
    }
    let Ok(firmware) = Firmware::open() else { return false; };
    let Ok(selector) = firmware.ramfb_selector() else { return false; };
    let Some(Ok(base)) = memory::with_allocator(|allocator| {
        allocator.alloc_contiguous(PAGES + 1, &DirectMap)
    }) else { return false; };
    let dma = base + PAGES * FRAME;
    let pattern = u64::from(BACKGROUND) | (u64::from(BACKGROUND) << 32);
    for page in 0..PAGES {
        DirectMap.fill(base + page * FRAME, pattern);
    }
    let config = configuration(base);
    // Safety: the contiguous run reserves the framebuffer and its following DMA scratch page.
    // The DMA owns those physical addresses, which must stay reserved for an incomplete transfer.
    match unsafe { firmware.write_ramfb(selector, dma, &config) } {
        DmaResult::Complete => {
            release(dma, 1);
            RAMFB_PHYSICAL_BASE.store(base, Ordering::Release);
            true
        }
        DmaResult::Rejected => {
            release(base, PAGES + 1);
            false
        }
        DmaResult::InFlight => false,
    }
}

/// The local UI thread is the only writer. Stride is measured in u32 pixels.
pub fn surface() -> Option<(*mut u32, usize, usize, usize)> {
    let base = RAMFB_PHYSICAL_BASE.load(Ordering::Acquire);
    (base != 0).then(|| (phys_to_virt(base) as *mut u32, WIDTH, HEIGHT, STRIDE))
}
