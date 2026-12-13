//! Optional QEMU ramfb display. The local UI owns the sole CPU writer after boot.
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::memory::{self, DirectMap};
use crate::platform::phys_to_virt;
use crate::pmm::{FRAME, FrameMem};
use crate::server::fw_cfg::{DmaResult, Firmware, RAMFB_CONFIG_BYTES};

const SCALE: usize = if cfg!(feature = "desktop-3x") {
    3
} else if cfg!(feature = "desktop-hidpi") {
    2
} else {
    1
};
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
// RAMFB exposes its memory throughout composition. Keep the preceding complete
// frame on scanout until the next scene and its software pointer are ready.
static DRAW_BASE: AtomicU64 = AtomicU64::new(0);
static POINTER: AtomicU64 = AtomicU64::new(0);
static OLD_POINTER: AtomicU64 = AtomicU64::new(0);

pub fn pointer_footprint(x: u16, y: u16, side: u16) {
    if DRAW_BASE.load(Ordering::Relaxed) != 0 {
        POINTER.store(
            u64::from(x) | (u64::from(y) << 16) | (u64::from(side) << 32),
            Ordering::Relaxed,
        );
    }
}

pub fn pointer_only(x: u16, y: u16, side: u16) {
    if DRAW_BASE.load(Ordering::Relaxed) != 0 {
        OLD_POINTER.store(
            u64::from(x) | (u64::from(y) << 16) | (u64::from(side) << 32),
            Ordering::Relaxed,
        );
    }
}

pub fn begin_frame() {
    OLD_POINTER.store(0, Ordering::Relaxed);
    POINTER.store(0, Ordering::Relaxed);
}

pub fn present(damage: u64) {
    let draw = DRAW_BASE.load(Ordering::Acquire);
    if draw == 0 {
        return;
    }
    let src = phys_to_virt(draw) as *const u32;
    let dst = phys_to_virt(RAMFB_PHYSICAL_BASE.load(Ordering::Acquire)) as *mut u32;
    let coord = |packed: u64, shift: usize| ((packed >> shift) & 65535) as usize;
    let copy = |x: usize, y: usize, w: usize, h: usize| {
        let w = w.min(WIDTH.saturating_sub(x));
        let h = h.min(HEIGHT.saturating_sub(y));
        if w == 0 || h == 0 {
            return;
        }
        // The two permanent allocations are distinct. All extents are clipped.
        unsafe {
            if w == STRIDE {
                core::ptr::copy_nonoverlapping(
                    src.add(y * STRIDE),
                    dst.add(y * STRIDE),
                    h * STRIDE,
                );
            } else {
                for row in y..y + h {
                    let offset = row * STRIDE + x;
                    core::ptr::copy_nonoverlapping(src.add(offset), dst.add(offset), w);
                }
            }
        }
    };
    let sprite = |packed| {
        copy(
            coord(packed, 0),
            coord(packed, 16),
            coord(packed, 32),
            coord(packed, 32),
        )
    };
    let cursor = POINTER.swap(0, Ordering::Relaxed);
    if cursor != 0 {
        sprite(cursor);
        // Make the new pointer visible before any store can remove its old image.
        core::sync::atomic::fence(Ordering::Release);
    }
    let old = OLD_POINTER.swap(0, Ordering::Relaxed);
    if old != 0 && cursor != 0 {
        sprite(old);
    } else if damage == 0 {
        copy(0, 0, WIDTH, HEIGHT);
    } else {
        copy(
            coord(damage, 0),
            coord(damage, 16),
            coord(damage, 32),
            coord(damage, 48),
        );
    }
    core::sync::atomic::fence(Ordering::Release);
}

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
    if let Some(base) = crate::virtio_gpu::init(WIDTH as u32, HEIGHT as u32) {
        RAMFB_PHYSICAL_BASE.store(base, Ordering::Release);
        #[cfg(feature = "desktop-session")]
        crate::desktop_clock::init();
        return true;
    }
    let Ok(firmware) = Firmware::open() else {
        return false;
    };
    let Ok(selector) = firmware.ramfb_selector() else {
        return false;
    };
    let Some(Ok(base)) =
        memory::with_allocator(|allocator| allocator.alloc_contiguous(PAGES + 1, &DirectMap))
    else {
        return false;
    };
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
            if let Some(Ok(staging)) =
                memory::with_allocator(|allocator| allocator.alloc_contiguous(PAGES, &DirectMap))
            {
                for page in 0..PAGES {
                    DirectMap.fill(staging + page * FRAME, pattern);
                }
                DRAW_BASE.store(staging, Ordering::Release);
            }
            #[cfg(feature = "desktop-session")]
            crate::desktop_clock::init();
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
    let staging = DRAW_BASE.load(Ordering::Acquire);
    let base = if staging == 0 {
        RAMFB_PHYSICAL_BASE.load(Ordering::Acquire)
    } else {
        staging
    };
    #[cfg(all(feature="desktop-session",feature="desktop-3x"))]
    if base != 0 && crate::virtio_gpu::active() {
        let w = 2*crate::desktop_view::ui_width();
        return Some((phys_to_virt(base) as *mut u32,w,w*3/5,w));
    }
    (base != 0).then(|| (phys_to_virt(base) as *mut u32, WIDTH, HEIGHT, STRIDE))
}
