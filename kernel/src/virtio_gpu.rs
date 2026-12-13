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
    scaler: Option<(u64,u64)>,
    damage: [[u32; 4]; 2],
    count: usize,
    last_pointer: u64,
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

// Separate distant pointer footprints so a diagonal jump does not upload
// the entire rectangle between them. The UI task is the only producer.
static SECOND_DAMAGE: AtomicU64 = AtomicU64::new(0);

pub fn cursor_pair(new: (u16,u16,u16), old: (u16,u16,u16)) {
    cursor_damage(new.0,new.1,new.2,new.2);
    SECOND_DAMAGE.store(u64::from(old.0) | u64::from(old.1)<<16 |
        u64::from(old.2)<<32, Ordering::Relaxed);
}

static POINTER: AtomicU64 = AtomicU64::new(0);

pub fn pointer_footprint(x: u16, y: u16, side: u16) {
    if active() {
        POINTER.store(u64::from(x) | u64::from(y) << 16 | u64::from(side) << 32, Ordering::Relaxed);
    } else {
        crate::ramfb::pointer_footprint(x,y,side);
    }
}

pub fn begin_frame() {
    POINTER.store(0, Ordering::Relaxed);
    SECOND_DAMAGE.store(0,Ordering::Relaxed);
    crate::ramfb::begin_frame();
    CURSOR_DAMAGE.store(0, Ordering::Relaxed);
}

pub fn cursor_damage(x: u16, y: u16, w: u16, h: u16) {
    SECOND_DAMAGE.store(0,Ordering::Relaxed);
    let packed = u64::from(x) | u64::from(y) << 16 | u64::from(w) << 32 | u64::from(h) << 48;
    CURSOR_DAMAGE.store(packed, Ordering::Relaxed);
}

pub fn unchanged() { CURSOR_DAMAGE.store(u64::MAX,Ordering::Relaxed); }

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

impl Driver {
    // Each paired descriptor chain owns separate scratch until the whole
    // batch has completed. The largest request is a 56-byte TRANSFER.
    fn enqueue(&mut self, op: u32, words: &[u32]) -> Result<u16, ()> {
        let slot = u64::from(self.control.in_flight());
        if slot >= 3 || words.len() > 8 { return Err(()); }
        let req = self.ring + REQUEST + slot * 64;
        let reply = self.ring + RESPONSE + slot * 32;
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
        self.control.push(&mut dma, &bufs).map_err(|_| ())
    }

    // Setup commands run alone. QEMU's 2D control queue executes the
    // frame's transfers then its flush in submission order. Check every
    // reply by descriptor even if completions arrive out of order.
    fn command(&mut self, op: u32, words: &[u32]) -> Result<(), ()> {
        let head = self.enqueue(op, words)?;
        self.wait(&[head])
    }

    fn wait(&mut self, heads: &[u16]) -> Result<(), ()> {
        let mut dma = Dma;
        virtio::reg_write(self.mmio, mmio::QUEUE_NOTIFY, 0);
        let start = arch::timer::counter();
        let timeout = arch::timer::frequency() / 2;
        while self.control.in_flight() != 0 {
            let pending = self.control.in_flight();
            if let Some((done, len)) = self.control.pop_used(&mut dma) {
                let slot = heads.iter().position(|&h| h == done).ok_or(())?;
                let reply = self.ring + RESPONSE + slot as u64 * 32;
                let fence = self.fence.wrapping_sub((heads.len() - 1 - slot) as u64);
                if len != 24 || dma.read_u32(reply) != OK_NODATA
                    || dma.read_u32(reply + 4) & FENCE == 0
                    || dma.read_u64(reply + 8) != fence
                {
                    return Err(());
                }
                continue;
            }
            if self.control.in_flight() != pending { return Err(()); }
            if arch::timer::counter().wrapping_sub(start) > timeout {
                return Err(());
            }
            core::hint::spin_loop();
        }
        let irq = virtio::reg_read(self.mmio, mmio::INTERRUPT_STATUS);
        if irq != 0 {
            virtio::reg_write(self.mmio, mmio::INTERRUPT_ACK, irq);
        }
        Ok(())
    }

    // Both surfaces use 5:3. Round both destination edges upwards so
    // adjacent damage rectangles map to adjacent spans, also at 120%.
    fn update(&mut self, x:u32,y:u32,w:u32,h:u32) -> Result<u64,()> {
        let Some((src,dst)) = self.scaler else {
            self.send_pixels(x,y,w,h)?;
            return Ok(u64::from(w)*u64::from(h)*4);
        };
        let sw=crate::desktop_view::ui_width()*2;
        let dw=self.width as usize;
        let map=|n:u32| (n as usize*dw).div_ceil(sw);
        // Include the neighbouring filter taps when presenting a partial frame.
        let margin=u32::from(sw!=dw);
        let (left,top,right,bottom)=(map(x.saturating_sub(margin)),map(y.saturating_sub(margin)),
            map(x+w+margin).min(dw),map(y+h+margin).min(self.height as usize));
        if left>=right || top>=bottom {return Ok(0);}
        // The staging destination is the last published frame. Exclude
        // unchanged rows and pixels without an extra framebuffer or hashes.
        let (mut x0,mut y0,mut x1,mut y1) = (right,bottom,0,0);
        // Safety: distinct permanent allocations, zeroed at boot. The UI
        // owns the source and only maps in-bounds destination pixels.
        unsafe {
            let source=crate::platform::phys_to_virt(src) as *const u32;
            let target=crate::platform::phys_to_virt(dst) as *mut u32;
            for j in top..bottom {
                let row=source.add(j*sw/dw*sw);
                let out=target.add(j*dw);
                if sw==dw {
                    if core::slice::from_raw_parts(row.add(left),right-left)
                        == core::slice::from_raw_parts(out.add(left),right-left) { continue; }
                    x0=left;
                    x1=right;
                    core::ptr::copy_nonoverlapping(row.add(left),out.add(left),right-left);
                } else {
                    use crate::desktop_view::{mix_pixels,sample_axis};
                    let sh=sw*3/5;
                    let sy=sample_axis(j,sh,self.height as usize);
                    let a=source.add((sy>>8)*sw);
                    let b=source.add(((sy>>8)+1).min(sh-1)*sw);
                    let mut changed=false;
                    for i in left..right {
                        let sx=sample_axis(i,sw,dw);
                        let (l,r)=(sx>>8,((sx>>8)+1).min(sw-1));
                        let (p,q,u,v)=(*a.add(l),*a.add(r),*b.add(l),*b.add(r));
                        let pixel=if p==q && p==u && p==v {p}else{
                            let t=(sx&255) as u32;
                            mix_pixels(mix_pixels(p,q,t),mix_pixels(u,v,t),(sy&255) as u32)
                        };
                        if *out.add(i)!=pixel {
                            *out.add(i)=pixel;
                            x0=x0.min(i);
                            x1=x1.max(i+1);
                            changed=true;
                        }
                    }
                    if !changed { continue; }
                }
                y0=y0.min(j);
                y1=j+1;
            }
        }
        if y1==0 { return Ok(0); }
        self.send_pixels(x0 as u32,y0 as u32,(x1-x0) as u32,(y1-y0) as u32)?;
        Ok(((x1-x0)*(y1-y0)*4) as u64)
    }

    fn send_pixels(&mut self, x: u32, y: u32, w: u32, h: u32) -> Result<(), ()> {
        if w == 0 || h == 0 || x + w > self.width || y + h > self.height {
            return Err(());
        }
        *self.damage.get_mut(self.count).ok_or(())? = [x, y, w, h];
        self.count += 1;
        Ok(())
    }

    fn publish(&mut self) -> Result<(), ()> {
        // Finish all writes to the backing memory before exposing even
        // the first descriptor. Preserve destination-first pointer priming.
        if self.count == 0 { return Ok(()); }
        let mut heads = [0; 3];
        let (mut left, mut top, mut right, mut bottom) = (self.width, self.height, 0, 0);
        for i in 0..self.count {
            let [x,y,w,h] = self.damage[i];
            let offset = (u64::from(y) * u64::from(self.width) + u64::from(x)) * 4;
            heads[i] = self.enqueue(TRANSFER, &[
                x, y, w, h, offset as u32, (offset >> 32) as u32, RESOURCE, 0,
            ])?;
            left = left.min(x);
            top = top.min(y);
            right = right.max(x+w);
            bottom = bottom.max(y+h);
        }
        heads[self.count] = self.enqueue(FLUSH, &[left,top,right-left,bottom-top,RESOURCE,0])?;
        let n = self.count + 1;
        self.count = 0;
        self.wait(&heads[..n])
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
    #[cfg(all(feature="desktop-session",feature="desktop-3x"))]
    let (width,height,staging) = {
        let w=crate::desktop_view::display::output() as u32;
        let source=if crate::desktop_view::display::needs_scaler() {
            let pages=(u64::from(width)*u64::from(height)*4).div_ceil(FRAME);
            let addr=memory::with_allocator(|f|f.alloc_contiguous(pages,&DirectMap))?.ok()?;
            for i in 0..pages {
                use crate::pmm::FrameMem;
                DirectMap.fill(addr+i*FRAME,0);
            }
            Some(addr)
        } else {None};
        (w,w*3/5,source)
    };
    #[cfg(not(all(feature="desktop-session",feature="desktop-3x")))]
    let staging:Option<u64>=None;
    let mut driver = Driver {
        scaler:None, damage:[[0;4];2], count:0, last_pointer:0,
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
        driver.send_pixels(0, 0, width, height)?;
        driver.publish()
    })();
    if setup.is_err() {
        virtio::reg_write(base, mmio::STATUS, mmio::STATUS_FAILED);
        crate::uart::text("VIRTIO_GPU_2D=setup_failed\n");
        return None;
    }
    driver.scaler=staging.map(|src|(src,buffer));
    // Safety: init runs once before input starts. The single presentation task owns it thereafter.
    unsafe {
        *core::ptr::addr_of_mut!(DRIVER) = Some(driver);
    }
    ACTIVE.store(true, Ordering::Release);
    crate::uart::text("VIRTIO_GPU_2D=scanout_ready\n");
    Some(staging.unwrap_or(buffer))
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
        if driver.scaler.is_some() {
            let w=crate::desktop_view::ui_width() as u32*2;
            (0,0,w,w*3/5)
        } else {(0, 0, driver.width, driver.height)}
    } else {
        (coord(0), coord(16), coord(32), coord(48))
    };
    let start = arch::timer::counter();
    let other = SECOND_DAMAGE.swap(0, Ordering::Relaxed);
    let side = (other >> 32) as u32;
    // A drag or hover can span the whole screen. Prime the destination
    // before a row-ordered transfer erases the old pointer, then flush once.
    let point = POINTER.swap(0, Ordering::Relaxed);
    let size = (point >> 32) as u32;
    let prime = side == 0 && size != 0 && point != driver.last_pointer && w.max(h) > 2 * size;
    if point != 0 { driver.last_pointer = point; }
    let first = if prime {
        driver.update(point as u16 as u32, (point >> 16) as u16 as u32, size, size)
    } else { Ok(0) };
    let result = first.and_then(|n| driver.update(x,y,w,h).map(|bytes| n + bytes)).and_then(|bytes| {
        if side == 0 { return Ok(bytes); }
        driver.update(other as u16 as u32, (other >> 16) as u16 as u32, side, side).map(|n|n+bytes)
    }).and_then(|bytes|driver.publish().map(|_|bytes));
    if result.is_err() {
        virtio::reg_write(driver.mmio, mmio::STATUS, mmio::STATUS_FAILED);
        ACTIVE.store(false, Ordering::Release);
        crate::uart::text("VIRTIO_GPU_2D=present_failed\n");
    } else if packed != 0 {
        let ticks = arch::timer::counter().wrapping_sub(start);
        VIRTIO_GPU_LAST_CURSOR_BYTES.store(result.unwrap_or(0), Ordering::Relaxed);
        VIRTIO_GPU_LAST_CURSOR_MICROS.store(
            ticks.saturating_mul(1_000_000) / arch::timer::frequency().max(1),
            Ordering::Relaxed,
        );
    }
}
