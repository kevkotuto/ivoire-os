//! virtio-blk driver (virtio-mmio, modern, polling): the first real driver of the kernel, in the kernel by decision (see the
//! roadmap): no user-space isolation of drivers in this lot. The protocol logic is `virtq.rs` (tested on the host against a device
//! model); this file moves bytes: it maps the MMIO window, programs the registers, owns the DMA frames and polls for completion.
//!
//! One request at a time (IRQs masked for its duration, bounded by a poll limit), data bounced through a private 4 KiB frame so
//! that no caller buffer is ever given to the device. Requests are validated before anything is sent: a sector range beyond the
//! device, a length that is not a whole number of sectors, more than 8 sectors.
use core::ptr::{read_volatile, write_volatile};

use crate::arch;
use crate::platform::phys_to_virt;
use crate::virtio::{self, Dma};
use crate::virtq::{self, mmio, Buffer, GuestMem, VirtQueue};

#[cfg(feature = "desktop-session")]
mod traffic {
    use core::sync::atomic::{AtomicBool, AtomicU64};
    pub(super) static READY: AtomicBool = AtomicBool::new(false);
    pub(super) static READ: AtomicU64 = AtomicU64::new(0);
    pub(super) static WRITTEN: AtomicU64 = AtomicU64::new(0);
}

#[cfg(feature = "desktop-session")]
pub(crate) fn traffic_bytes() -> Option<(u64, u64)> {
    use core::sync::atomic::Ordering::Relaxed;
    traffic::READY.load(Relaxed).then(|| (traffic::READ.load(Relaxed), traffic::WRITTEN.load(Relaxed)))
}

pub const SECTOR: usize = 512;
/// Sectors per request (one bounce frame).
pub const MAX_SECTORS: usize = 8;
const QUEUE_SIZE: u16 = 16;
/// Polls before a request is declared lost (a TCG disk answers within a few hundred; real silicon is faster).
const POLL_LIMIT: u32 = 50_000_000;

const T_IN: u32 = 0;
const T_OUT: u32 = 1;
const T_FLUSH: u32 = 4;
const F_READ_ONLY: u32 = 1 << 5;
const F_FLUSH: u32 = 1 << 9;
pub const LAB_VOLUME: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlkError {
    /// No virtio-blk device was found (or it refused the handshake).
    NoDevice,
    /// Sector range outside the device, or a length that is not 1..=8 whole sectors.
    Range,
    /// The device did not answer in time.
    Timeout,
    /// The device completed the request with this non-zero status.
    Device(u8),
    NoMemory,
    ReadOnly,
    NoFlush,
}

struct Blk {
    mmio: u64,
    queue: VirtQueue<{ QUEUE_SIZE as usize }>,
    /// Frame holding the request header (offset 0) and the status byte (offset 16).
    control: u64,
    /// Frame the data is bounced through.
    bounce: u64,
    sectors: u64,
    features: u32,
}

/// Positions des disques : 0 pour les tests, 1 pour la persistance, 2 pour le volume en lecture seule.
pub const MAX_DEVICES: usize = 3;
static mut BLK: [Option<Result<Blk, BlkError>>; MAX_DEVICES] = [const { None }; MAX_DEVICES];

fn init(index: usize) -> Result<Blk, BlkError> {
    let base = virtio::find_nth(virtio::DEVICE_BLOCK, index).ok_or(BlkError::NoDevice)?;
    let (required, optional) = match index {
        LAB_VOLUME if cfg!(feature = "lab-volume-write") => (F_FLUSH, F_READ_ONLY),
        LAB_VOLUME => (F_READ_ONLY, 0),
        _ => (0, F_READ_ONLY | F_FLUSH),
    };
    let features = virtio::begin_with_optional(base, required, optional).map_err(|_| BlkError::NoDevice)?;
    let ring = virtio::alloc_zeroed_frame().ok_or(BlkError::NoMemory)?;
    let control = virtio::alloc_zeroed_frame().ok_or(BlkError::NoMemory)?;
    let bounce = virtio::alloc_zeroed_frame().ok_or(BlkError::NoMemory)?;
    let queue = VirtQueue::new(&mut Dma, ring, QUEUE_SIZE).ok_or(BlkError::NoDevice)?;
    virtio::setup_queue(base, 0, QUEUE_SIZE, ring, &queue.layout()).map_err(|_| BlkError::NoDevice)?;
    virtio::finish(base);
    let sectors = u64::from(virtio::reg_read(base, mmio::CONFIG)) | (u64::from(virtio::reg_read(base, mmio::CONFIG + 4)) << 32);
    #[cfg(feature = "desktop-session")]
    traffic::READY.store(true, core::sync::atomic::Ordering::Relaxed);
    Ok(Blk { mmio: base, queue, control, bounce, sectors, features })
}

fn with_device<R>(index: usize, body: impl FnOnce(&mut Blk) -> Result<R, BlkError>) -> Result<R, BlkError> {
    if index >= MAX_DEVICES {
        return Err(BlkError::NoDevice);
    }
    let saved = arch::irq_save();
    // Safety: single CPU, IRQs masked: the reference does not escape and nothing re-enters.
    let slot = unsafe { &mut (*core::ptr::addr_of_mut!(BLK))[index] };
    if slot.is_none() {
        *slot = Some(init(index));
    }
    let result = match slot.as_mut() {
        Some(Ok(device)) => body(device),
        Some(Err(error)) => Err(*error),
        None => Err(BlkError::NoDevice),
    };
    if matches!(result, Err(BlkError::Timeout)) {
        // Le matériel peut encore écrire dans les trames DMA. Elles restent
        // réservées et aucune requête suivante ne réutilise leur contenu.
        *slot = Some(Err(BlkError::Timeout));
    }
    arch::irq_restore(saved);
    result
}

impl Blk {
    fn durable_writes(&self) -> Result<(), BlkError> {
        if self.features & F_READ_ONLY != 0 {
            Err(BlkError::ReadOnly)
        } else if self.features & F_FLUSH == 0 {
            Err(BlkError::NoFlush)
        } else {
            Ok(())
        }
    }
    /// One request through the queue; `data` is bounced in or out. Returns when the device has answered.
    fn request(&mut self, kind: u32, sector: u64, data: Option<&mut [u8]>, out: Option<&[u8]>) -> Result<(), BlkError> {
        let length = data.as_ref().map(|d| d.len()).or(out.map(<[u8]>::len)).unwrap_or(0);
        // Header: type, reserved, sector. Status starts at a value the device never writes.
        let mut dma = Dma;
        dma.write_u32(self.control, kind);
        dma.write_u32(self.control + 4, 0);
        dma.write_u64(self.control + 8, sector);
        // Safety: the control frame is ours; one byte at offset 16.
        unsafe { write_volatile(phys_to_virt(self.control + 16) as *mut u8, 0xff) };
        if let Some(bytes) = out {
            // Safety: the bounce frame is ours and `length <= 4096`.
            unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), phys_to_virt(self.bounce) as *mut u8, bytes.len()) };
        }
        let header = Buffer { address: self.control, length: 16, device_writes: false };
        let status = Buffer { address: self.control + 16, length: 1, device_writes: true };
        let chain = [header, Buffer { address: self.bounce, length: length as u32, device_writes: kind == T_IN }, status];
        let chain: &[Buffer] = if length == 0 { &[header, status] } else { &chain };
        self.queue.push(&mut dma, chain).map_err(|_| BlkError::NoMemory)?;
        virtio::reg_write(self.mmio, mmio::QUEUE_NOTIFY, 0);
        let mut polls = 0u32;
        let done = loop {
            if self.queue.pop_used(&mut dma).is_some() {
                break true;
            }
            polls += 1;
            if polls > POLL_LIMIT {
                break false;
            }
            core::hint::spin_loop();
        };
        let pending = virtio::reg_read(self.mmio, mmio::INTERRUPT_STATUS);
        if pending != 0 {
            virtio::reg_write(self.mmio, mmio::INTERRUPT_ACK, pending);
        }
        if !done {
            return Err(BlkError::Timeout);
        }
        // Safety: as for the write above.
        let code = unsafe { read_volatile(phys_to_virt(self.control + 16) as *const u8) };
        if code != 0 {
            return Err(BlkError::Device(code));
        }
        if let Some(buffer) = data {
            // Safety: the bounce frame is ours and `buffer.len() <= 4096`.
            unsafe { core::ptr::copy_nonoverlapping(phys_to_virt(self.bounce) as *const u8, buffer.as_mut_ptr(), buffer.len()) };
        }
        Ok(())
    }

    fn check(&self, sector: u64, length: usize) -> Result<(), BlkError> {
        let count = (length / SECTOR) as u64;
        if length == 0 || length % SECTOR != 0 || length > MAX_SECTORS * SECTOR || sector.checked_add(count).is_none_or(|end| end > self.sectors) {
            return Err(BlkError::Range);
        }
        Ok(())
    }
}

/// Device size in sectors (probes the device on first use).
pub fn sectors() -> Result<u64, BlkError> {
    sectors_of(0)
}

pub fn sectors_of(index: usize) -> Result<u64, BlkError> {
    with_device(index, |device| Ok(device.sectors))
}

pub fn durable_writes(index: usize) -> bool {
    with_device(index, |device| device.durable_writes()).is_ok()
}

pub fn read(sector: u64, out: &mut [u8]) -> Result<(), BlkError> {
    read_from(0, sector, out)
}

pub fn read_from(index: usize, sector: u64, out: &mut [u8]) -> Result<(), BlkError> {
    with_device(index, |device| {
        device.check(sector, out.len())?;
        device.request(T_IN, sector, Some(out), None)?;
        #[cfg(feature = "desktop-session")]
        traffic::READ.fetch_add(out.len() as u64, core::sync::atomic::Ordering::Relaxed);
        Ok(())
    })
}

/// Self-test hook: a read that skips the driver's own range check, to see what the *device* answers (it must refuse by itself,
/// and the driver must report the device's status instead of pretending success).
pub(crate) fn read_unchecked(sector: u64, out: &mut [u8]) -> Result<(), BlkError> {
    with_device(0, |device| device.request(T_IN, sector, Some(out), None))
}

pub fn write(sector: u64, data: &[u8]) -> Result<(), BlkError> {
    write_to(0, sector, data)
}

pub fn write_to(index: usize, sector: u64, data: &[u8]) -> Result<(), BlkError> {
    if index == LAB_VOLUME && !cfg!(feature = "lab-volume-write") {
        return Err(BlkError::ReadOnly);
    }
    with_device(index, |device| {
        device.durable_writes()?;
        device.check(sector, data.len())?;
        device.request(T_OUT, sector, None, Some(data))?;
        #[cfg(feature = "desktop-session")]
        traffic::WRITTEN.fetch_add(data.len() as u64, core::sync::atomic::Ordering::Relaxed);
        Ok(())
    })
}

/// Make written data durable on the backing store.
pub fn flush() -> Result<(), BlkError> {
    flush_of(0)
}

pub fn flush_of(index: usize) -> Result<(), BlkError> {
    if index == LAB_VOLUME && !cfg!(feature = "lab-volume-write") {
        return Err(BlkError::ReadOnly);
    }
    with_device(index, |device| {
        device.durable_writes()?;
        device.request(T_FLUSH, 0, None, None)
    })
}

/// The virtqueue's free descriptors (a leak check for the self-tests).
pub fn free_descriptors() -> Result<u16, BlkError> {
    with_device(0, |device| Ok(device.queue.free_descriptors()))
}

// A compile-time check that the queue fits its frame.
const _: () = {
    match virtq::layout(QUEUE_SIZE) {
        Some(layout) => assert!(layout.total <= 4096),
        None => panic!("bad queue size"),
    }
};
