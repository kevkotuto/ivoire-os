//! Modern virtio-mmio entropy, with one bounded device-writable request in flight.
use core::ptr::write_volatile;

use crate::platform::phys_to_virt;
use crate::virtio::{self, Dma};
use crate::virtq::{Buffer, GuestMem, VirtQueue, mmio};

pub const MAX_READ: usize = 256;
const QUEUE_SIZE: u16 = 1;
const REQUESTQ: u32 = 0;
const BUFFER_OFFSET: u64 = 256;
const _: () = {
    let Some(layout) = crate::virtq::layout(QUEUE_SIZE) else { panic!("RNG ring size") };
    assert!(layout.total <= BUFFER_OFFSET && BUFFER_OFFSET + MAX_READ as u64 <= crate::sysabi::PAGE);
};
const DEVICE_NEEDS_RESET: u32 = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Missing,
    Pending,
    Fault,
    Io,
    NoMemory,
}

struct Rng {
    mmio: u64,
    queue: VirtQueue<{ QUEUE_SIZE as usize }>,
    bounce: u64,
    pending: Option<(u16, u32)>,
}

// Only accessed while holding the kernel lock. Secondary test workers never access this driver.
static mut RNG: Option<Result<Rng, Error>> = None;

impl Rng {
    fn init() -> Result<Self, Error> {
        let base = virtio::find(virtio::DEVICE_ENTROPY).ok_or(Error::Missing)?;
        let ring = virtio::alloc_zeroed_frame().ok_or(Error::NoMemory)?;
        let bounce = ring + BUFFER_OFFSET;
        virtio::begin(base, 0).map_err(|_| Error::Io)?;
        let queue = VirtQueue::new(&mut Dma, ring, QUEUE_SIZE).ok_or(Error::Io)?;
        Dma.write_u16(ring + queue.layout().avail, virtio::AVAIL_NO_INTERRUPT);
        virtio::setup_queue(base, REQUESTQ, QUEUE_SIZE, ring, &queue.layout()).map_err(|_| Error::Io)?;
        virtio::finish(base);
        Ok(Self { mmio: base, queue, bounce, pending: None })
    }

    fn read(&mut self, len: usize, deliver: impl FnOnce(&[u8]) -> bool) -> Result<usize, Error> {
        let status = virtio::reg_read(self.mmio, mmio::STATUS);
        if status & (DEVICE_NEEDS_RESET | mmio::STATUS_FAILED) != 0 || status & mmio::STATUS_DRIVER_OK == 0 {
            return Err(Error::Io);
        }
        let mut dma = Dma;
        let (head, requested) = match self.pending {
            Some(request) => request,
            None => {
                let length = len as u32;
                let buffer = Buffer { address: self.bounce, length, device_writes: true };
                let head = self.queue.push(&mut dma, &[buffer]).map_err(|_| Error::Io)?;
                self.pending = Some((head, length));
                virtio::reg_write(self.mmio, mmio::QUEUE_NOTIFY, REQUESTQ);
                (head, length)
            }
        };

        let completion = self.queue.pop_used(&mut dma);
        let irq = virtio::reg_read(self.mmio, mmio::INTERRUPT_STATUS);
        if irq != 0 {
            virtio::reg_write(self.mmio, mmio::INTERRUPT_ACK, irq);
        }
        let Some((used_head, written)) = completion else { return Err(Error::Pending) };
        if used_head != head {
            return Err(Error::Io);
        }
        self.pending = None;
        let count = len.min(written as usize);
        let bounce = phys_to_virt(self.bounce) as *mut u8;
        let result = if written == 0 || written > requested {
            Err(Error::Io)
        } else {
            // The request has completed and no new descriptor can be posted while we hold the lock.
            let bytes = unsafe { core::slice::from_raw_parts(bounce, count) };
            if deliver(bytes) { Ok(count) } else { Err(Error::Fault) }
        };
        // Discard unused entropy as well. No random bytes are kept in a kernel stack copy or printed.
        for offset in 0..requested as usize {
            unsafe { write_volatile(bounce.add(offset), 0) };
        }
        result
    }
}

/// Copy up to `len` bytes while the DMA frame is exclusively owned by the driver. Never waits for the device.
pub fn read(len: usize, deliver: impl FnOnce(&[u8]) -> bool) -> Result<usize, Error> {
    crate::klock::assert_held();
    debug_assert!((1..=MAX_READ).contains(&len));
    // Safety: the kernel lock serializes DMA queue access; `deliver` performs one user copy and cannot re-enter the driver.
    let slot = unsafe { &mut *core::ptr::addr_of_mut!(RNG) };
    if slot.is_none() {
        let init = Rng::init();
        if matches!(init, Err(Error::NoMemory)) {
            return Err(Error::NoMemory);
        }
        *slot = Some(init);
    }
    let device = slot.as_mut().ok_or(Error::Missing)?.as_mut().map_err(|error| *error)?;
    let result = device.read(len, deliver);
    if result == Err(Error::Io) {
        let status = virtio::reg_read(device.mmio, mmio::STATUS);
        virtio::reg_write(device.mmio, mmio::STATUS, status | mmio::STATUS_FAILED);
        // DMA memory remains reserved even if the device fails with a buffer in flight.
        *slot = Some(Err(Error::Io));
    }
    result
}

#[cfg(feature = "test-rng")]
pub fn test_probe() {
    let bytes = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/rng_probe.elf"));
    let tid = crate::loader::spawn_with_budget(bytes, &[], 0).expect("load EL0 RNG probe");
    let status = match crate::process::wait(tid) {
        Some(crate::process::Exit::Code(code)) => code as u64,
        _ => u64::MAX,
    };
    crate::uart::number("RNG_PROBE", status);
}
