//! VirtIO 1.2 §5.7, one B8G8R8X8 resource on scanout 0. CPU rendering, 2D presentation.
use crate::{
    arch,
    memory::{self, DirectMap},
    pmm::FRAME,
    virtio::{self, Dma},
    virtq::{Buffer, GuestMem, VirtQueue, mmio},
};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const SIZE: u16 = 8;
const REQUEST: u64 = 512;
const RESPONSE: u64 = 1024;
const RESOURCE: u32 = 1;
const CREATE_2D: u32 = 0x0101;
const SET_SCANOUT: u32 = 0x0103;
const FLUSH: u32 = 0x0104;
const TRANSFER: u32 = 0x0105;
const ATTACH: u32 = 0x0106;
const OK_NODATA: u32 = 0x1100;
const BGRX8888: u32 = 2; // VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM
const FENCE: u32 = 1;

struct Driver {
    mmio: u64,
    ring: u64,
    control: VirtQueue<8>,
    fence: u64,
    width: u32,
    height: u32,
}
static mut DRIVER: Option<Driver> = None;
static ACTIVE: AtomicBool = AtomicBool::new(false);
// Read by the QMP bench after it has independently verified the cursor on scanout.
#[unsafe(no_mangle)]
static VIRTIO_GPU_LAST_CURSOR_MICROS: AtomicU64 = AtomicU64::new(0);
#[unsafe(no_mangle)]
static VIRTIO_GPU_LAST_CURSOR_BYTES: AtomicU64 = AtomicU64::new(0);
// Zero denotes a full-frame refresh. The single desktop task updates this hint per render pass.
static CURSOR_DAMAGE: AtomicU64 = AtomicU64::new(0);

pub fn begin_frame() {
    crate::ramfb::begin_frame();
    CURSOR_DAMAGE.store(0, Ordering::Relaxed);
}

pub fn cursor_damage(x: u16, y: u16, w: u16, h: u16) {
    let packed = u64::from(x) | u64::from(y) << 16 | u64::from(w) << 32 | u64::from(h) << 48;
    CURSOR_DAMAGE.store(packed, Ordering::Relaxed);
}

pub fn unchanged() { CURSOR_DAMAGE.store(u64::MAX,Ordering::Relaxed); }

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

impl Driver {
    /// Only one command is outstanding. Scratch and rings stay reserved after any timeout.
    fn command(&mut self, op: u32, words: &[u32]) -> Result<(), ()> {
        let req = self.ring + REQUEST;
        let reply = self.ring + RESPONSE;
        let mut dma = Dma;
        self.fence = self.fence.wrapping_add(1);
        dma.write_u32(req, op);
        dma.write_u32(req + 4, FENCE);
        dma.write_u64(req + 8, self.fence);
        dma.write_u64(req + 16, 0);
        for (i, word) in words.iter().enumerate() {
            dma.write_u32(req + 24 + i as u64 * 4, *word);
        }
        dma.write_u64(reply, 0);
        let bufs = [
            Buffer {
                address: req,
                length: 24 + words.len() as u32 * 4,
                device_writes: false,
            },
            Buffer {
                address: reply,
                length: 24,
                device_writes: true,
            },
        ];
        let head = self.control.push(&mut dma, &bufs).map_err(|_| ())?;
        virtio::reg_write(self.mmio, mmio::QUEUE_NOTIFY, 0);
        let start = arch::timer::counter();
        let timeout = arch::timer::frequency() / 2;
        loop {
            if let Some((done, len)) = self.control.pop_used(&mut dma) {
                let irq = virtio::reg_read(self.mmio, mmio::INTERRUPT_STATUS);
                if irq != 0 {
                    virtio::reg_write(self.mmio, mmio::INTERRUPT_ACK, irq);
                }
                return if done == head
                    && len == 24
                    && dma.read_u32(reply) == OK_NODATA
                    && dma.read_u32(reply + 4) & FENCE != 0
                    && dma.read_u64(reply + 8) == self.fence
                {
                    Ok(())
                } else {
                    Err(())
                };
            }
            if arch::timer::counter().wrapping_sub(start) > timeout {
                return Err(());
            }
            core::hint::spin_loop();
        }
    }

    fn send_pixels(&mut self, x: u32, y: u32, w: u32, h: u32) -> Result<(), ()> {
        let offset = (u64::from(y) * u64::from(self.width) + u64::from(x)) * 4;
        self.command(
            TRANSFER,
            &[
                x,
                y,
                w,
                h,
                offset as u32,
                (offset >> 32) as u32,
                RESOURCE,
                0,
            ],
        )?;
        self.command(FLUSH, &[x, y, w, h, RESOURCE, 0])
    }
}

/// Called once by the boot thread. The input task becomes the sole presenter afterwards.
pub fn init(width: u32, height: u32) -> Option<u64> {
    let base = virtio::find(virtio::DEVICE_GPU)?;
    if virtio::reg_read(base, mmio::CONFIG + 8) == 0 {
        return None;
    }
    virtio::begin(base, 0).ok()?;
    let ring = virtio::alloc_zeroed_frame()?;
    let control = VirtQueue::new(&mut Dma, ring, SIZE)?;
    Dma.write_u16(ring + control.layout().avail, virtio::AVAIL_NO_INTERRUPT);
    virtio::setup_queue(base, 0, SIZE, ring, &control.layout()).ok()?;
    virtio::finish(base);
    let mut driver = Driver {
        mmio: base,
        ring,
        control,
        fence: 0,
        width,
        height,
    };
    let bytes = width.checked_mul(height)?.checked_mul(4)?;
    let pages = u64::from(bytes).div_ceil(FRAME);
    let buffer =
        memory::with_allocator(|frames| frames.alloc_contiguous(pages, &DirectMap))?.ok()?;
    for i in 0..pages {
        use crate::pmm::FrameMem;
        DirectMap.fill(buffer + i * FRAME, 0);
    }
    let setup = (|| {
        driver.command(CREATE_2D, &[RESOURCE, BGRX8888, width, height])?;
        driver.command(
            ATTACH,
            &[RESOURCE, 1, buffer as u32, (buffer >> 32) as u32, bytes, 0],
        )?;
        driver.command(SET_SCANOUT, &[0, 0, width, height, 0, RESOURCE])?;
        driver.send_pixels(0, 0, width, height)
    })();
    if setup.is_err() {
        virtio::reg_write(base, mmio::STATUS, mmio::STATUS_FAILED);
        crate::uart::text("VIRTIO_GPU_2D=setup_failed\n");
        return None;
    }
    // Safety: init runs once before input starts. The single presentation task owns it thereafter.
    unsafe {
        *core::ptr::addr_of_mut!(DRIVER) = Some(driver);
    }
    ACTIVE.store(true, Ordering::Release);
    crate::uart::text("VIRTIO_GPU_2D=scanout_ready\n");
    Some(buffer)
}

pub fn present() {
    let packed = CURSOR_DAMAGE.swap(0, Ordering::Relaxed);
    if packed == u64::MAX { return; }
    if !active() {
        crate::ramfb::present(packed);
        return;
    }
    // Safety: only the boot splash and subsequently the sole local UI task submit frames.
    let Some(driver) = (unsafe { &mut *core::ptr::addr_of_mut!(DRIVER) }).as_mut() else {
        return;
    };
    let coord = |shift| ((packed >> shift) & 0xffffu64) as u32;
    let (x, y, w, h) = if packed == 0 {
        (0, 0, driver.width, driver.height)
    } else {
        (coord(0), coord(16), coord(32), coord(48))
    };
    let start = arch::timer::counter();
    if driver.send_pixels(x, y, w, h).is_err() {
        virtio::reg_write(driver.mmio, mmio::STATUS, mmio::STATUS_FAILED);
        ACTIVE.store(false, Ordering::Release);
        crate::uart::text("VIRTIO_GPU_2D=present_failed\n");
    } else if packed != 0 {
        let ticks = arch::timer::counter().wrapping_sub(start);
        VIRTIO_GPU_LAST_CURSOR_BYTES.store(u64::from(w) * u64::from(h) * 4, Ordering::Relaxed);
        VIRTIO_GPU_LAST_CURSOR_MICROS.store(
            ticks.saturating_mul(1_000_000) / arch::timer::frequency().max(1),
            Ordering::Relaxed,
        );
    }
}
