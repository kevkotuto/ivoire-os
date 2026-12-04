//! virtio-net driver (modern virtio-mmio) with optional RX interrupts. The IP stack is built on top of this
//! (`netstack.rs`); this file only moves frames. Receive buffers are posted once and re-posted after each frame; every
//! transmitted frame is copied into a private buffer, so no caller memory is ever given to the device.
//!
//! No offloads are negotiated (no checksum offload, no TSO): every frame the stack emits is complete, every frame it receives is
//! checked by software. The only feature taken besides `VIRTIO_F_VERSION_1` is `MAC`.
use core::ptr::{copy_nonoverlapping, write_bytes};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::arch;
use crate::drivers::gicv2 as gic;
use crate::platform::phys_to_virt;
use crate::virtio::{self, Dma};
use crate::virtq::{mmio, Buffer, GuestMem, VirtQueue};

/// virtio-net header in front of every frame (version 1: 12 bytes, all zero without offloads).
const HEADER: usize = 12;
/// Largest Ethernet frame the driver handles (no VLAN, no jumbo).
pub const MAX_FRAME: usize = 1514;
const BUFFER: usize = 2048;
const BUFFERS_PER_FRAME: usize = 4096 / BUFFER;
pub(crate) const QUEUE_SIZE: u16 = 16;
const RX: u32 = 0;
const TX: u32 = 1;
const F_MAC: u32 = 1 << 5;
const IRQ_USED: u32 = 1;
const IRQ_CONFIG: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetError {
    NoDevice,
    NoMemory,
    /// Frame longer than `MAX_FRAME` or shorter than an Ethernet header.
    BadFrame,
    /// Every transmit buffer is in flight (the device is slow): try again later.
    Busy,
}

struct Net {
    mmio: u64,
    mac: [u8; 6],
    rx: VirtQueue<{ QUEUE_SIZE as usize }>,
    rx_avail_flags: u64,
    tx: VirtQueue<{ QUEUE_SIZE as usize }>,
    /// Physical address of the buffer behind each queue descriptor (one single-descriptor chain per buffer).
    rx_buffer: [u64; QUEUE_SIZE as usize],
    tx_buffer: [u64; QUEUE_SIZE as usize],
    /// Transmit buffers not in use (indices into `tx_buffer`).
    tx_free: [u8; QUEUE_SIZE as usize],
    tx_free_count: usize,
    /// Which transmit buffer each in-flight chain head uses.
    tx_used_by: [u8; QUEUE_SIZE as usize],
    frames_received: u64,
    frames_sent: u64,
    dropped: u64,
}

static mut NET: Option<Result<Net, NetError>> = None;
static NET_IRQ: AtomicU32 = AtomicU32::new(gic::SPURIOUS);

fn buffer_pool(count: usize) -> Option<[u64; QUEUE_SIZE as usize]> {
    let mut out = [0u64; QUEUE_SIZE as usize];
    let mut made = 0;
    while made < count {
        let frame = virtio::alloc_zeroed_frame()?;
        for part in 0..BUFFERS_PER_FRAME {
            if made < count {
                out[made] = frame + (part * BUFFER) as u64;
                made += 1;
            }
        }
    }
    Some(out)
}

fn init() -> Result<Net, NetError> {
    let base = virtio::find(virtio::DEVICE_NET).ok_or(NetError::NoDevice)?;
    virtio::begin(base, F_MAC).map_err(|_| NetError::NoDevice)?;
    let mut mac = [0u8; 6];
    for (i, byte) in mac.iter_mut().enumerate() {
        // The configuration space is byte-addressed; each read is one aligned 32-bit register (config generation not needed: static).
        *byte = (virtio::reg_read(base, mmio::CONFIG + (i & !3)) >> (8 * (i & 3))) as u8;
    }
    let rx_ring = virtio::alloc_zeroed_frame().ok_or(NetError::NoMemory)?;
    let tx_ring = virtio::alloc_zeroed_frame().ok_or(NetError::NoMemory)?;
    let rx_buffer = buffer_pool(QUEUE_SIZE as usize).ok_or(NetError::NoMemory)?;
    let tx_buffer = buffer_pool(QUEUE_SIZE as usize).ok_or(NetError::NoMemory)?;
    let mut rx = VirtQueue::new(&mut Dma, rx_ring, QUEUE_SIZE).ok_or(NetError::NoDevice)?;
    let tx = VirtQueue::new(&mut Dma, tx_ring, QUEUE_SIZE).ok_or(NetError::NoDevice)?;
    let rx_avail_flags = rx_ring + rx.layout().avail as u64;
    Dma.write_u16(rx_avail_flags, virtio::AVAIL_NO_INTERRUPT);
    Dma.write_u16(tx_ring + tx.layout().avail as u64, virtio::AVAIL_NO_INTERRUPT);
    virtio::setup_queue(base, RX, QUEUE_SIZE, rx_ring, &rx.layout()).map_err(|_| NetError::NoDevice)?;
    virtio::setup_queue(base, TX, QUEUE_SIZE, tx_ring, &tx.layout()).map_err(|_| NetError::NoDevice)?;
    // Post every receive buffer: descriptor `i` of the (fresh, in-order) free list is buffer `i`.
    for buffer in rx_buffer {
        rx.push(&mut Dma, &[Buffer { address: buffer, length: BUFFER as u32, device_writes: true }]).map_err(|_| NetError::NoMemory)?;
    }
    Dma.fence();
    virtio::finish(base);
    virtio::reg_write(base, mmio::QUEUE_NOTIFY, RX);
    let mut tx_free = [0u8; QUEUE_SIZE as usize];
    for (i, slot) in tx_free.iter_mut().enumerate() {
        *slot = i as u8;
    }
    Ok(Net {
        mmio: base, mac, rx, rx_avail_flags, tx, rx_buffer, tx_buffer, tx_free, tx_free_count: QUEUE_SIZE as usize,
        tx_used_by: [0; QUEUE_SIZE as usize], frames_received: 0, frames_sent: 0, dropped: 0,
    })
}

fn with_device<R>(body: impl FnOnce(&mut Net) -> Result<R, NetError>) -> Result<R, NetError> {
    let saved = arch::irq_save();
    // Safety: single CPU, IRQs masked: the reference does not escape and nothing re-enters.
    let slot = unsafe { &mut *core::ptr::addr_of_mut!(NET) };
    if slot.is_none() {
        *slot = Some(init());
    }
    let result = match slot.as_mut() {
        Some(Ok(device)) => body(device),
        Some(Err(error)) => Err(*error),
        None => Err(NetError::NoDevice),
    };
    arch::irq_restore(saved);
    result
}

impl Net {
    fn ack_pending(&self) -> u32 {
        let pending = virtio::reg_read(self.mmio, mmio::INTERRUPT_STATUS) & (IRQ_USED | IRQ_CONFIG);
        if pending != 0 {
            virtio::reg_write(self.mmio, mmio::INTERRUPT_ACK, pending);
            Dma.fence();
        }
        pending
    }

    /// Give completed transmit buffers back.
    fn reap_tx(&mut self) {
        while let Some((head, _)) = self.tx.pop_used(&mut Dma) {
            let buffer = self.tx_used_by[usize::from(head)];
            self.tx_free[self.tx_free_count] = buffer;
            self.tx_free_count += 1;
        }
    }

    fn tx_ready(&mut self) -> bool {
        // A TX frame uses one buffer and one descriptor. Existing credit is
        // enough; only read the DMA completion ring when the queue fills up.
        if self.tx_free_count == 0 {
            self.reap_tx();
        }
        self.tx_free_count != 0
    }

    fn transmit(&mut self, frame: &[u8]) -> Result<(), NetError> {
        if frame.len() < 14 || frame.len() > MAX_FRAME {
            return Err(NetError::BadFrame);
        }
        if !self.tx_ready() {
            return Err(NetError::Busy);
        }
        self.tx_free_count -= 1;
        let index = self.tx_free[self.tx_free_count];
        let address = self.tx_buffer[usize::from(index)];
        // Safety: the transmit buffer is ours (2048 bytes, direct map); header zeroed, frame copied after it.
        unsafe {
            write_bytes(phys_to_virt(address) as *mut u8, 0, HEADER);
            copy_nonoverlapping(frame.as_ptr(), (phys_to_virt(address) as *mut u8).add(HEADER), frame.len());
        }
        let chain = [Buffer { address, length: (HEADER + frame.len()) as u32, device_writes: false }];
        match self.tx.push(&mut Dma, &chain) {
            Ok(head) => {
                self.tx_used_by[usize::from(head)] = index;
                virtio::reg_write(self.mmio, mmio::QUEUE_NOTIFY, TX);
                self.frames_sent += 1;
                Ok(())
            }
            Err(_) => {
                self.tx_free[self.tx_free_count] = index;
                self.tx_free_count += 1;
                Err(NetError::Busy)
            }
        }
    }

    /// The next received frame copied into `out`; its length. Oversized or truncated frames are dropped and counted.
    fn receive(&mut self, out: &mut [u8]) -> Option<usize> {
        loop {
            let (head, written) = self.rx.pop_used(&mut Dma)?;
            let address = self.rx_buffer[usize::from(head)];
            let written = written as usize;
            let length = written.saturating_sub(HEADER);
            let usable = written > HEADER && length >= 14 && length <= MAX_FRAME && length <= out.len();
            if usable {
                // Safety: the receive buffer is ours; `HEADER + length <= written <= BUFFER` (the device wrote at most the buffer).
                unsafe { copy_nonoverlapping((phys_to_virt(address) as *const u8).add(HEADER), out.as_mut_ptr(), length) };
                self.frames_received += 1;
            } else {
                self.dropped += 1;
            }
            // Post the same buffer again either way.
            let again = [Buffer { address, length: BUFFER as u32, device_writes: true }];
            if self.rx.push(&mut Dma, &again).is_ok() {
                virtio::reg_write(self.mmio, mmio::QUEUE_NOTIFY, RX);
            }
            if NET_IRQ.load(Relaxed) == gic::SPURIOUS {
                self.ack_pending();
            }
            if usable {
                return Some(length);
            }
        }
    }
}

/// Switch RX to interrupt notification on the boot CPU once the network worker is ready.
/// The worker polls once before it sleeps, covering frames queued before this switch.
pub fn enable_rx_irq() -> bool {
    if cfg!(feature = "no-irq") {
        return false;
    }
    with_device(|device| {
        if NET_IRQ.load(Relaxed) != gic::SPURIOUS {
            return Ok(true);
        }
        let Some((id, edge)) = virtio::spi_for_mmio(device.mmio) else {
            return Ok(false);
        };
        device.ack_pending();
        if !gic::enable_spi(id, edge) {
            return Ok(false);
        }
        NET_IRQ.store(id, Relaxed);
        Dma.write_u16(device.rx_avail_flags, 0);
        Dma.fence();
        Ok(true)
    }).unwrap_or(false)
}

/// Acknowledge our device before GIC EOI. Only a used-buffer notification wakes the worker.
pub(crate) fn acknowledge_rx_irq(id: u32) -> Option<bool> {
    if id != NET_IRQ.load(Relaxed) {
        return None;
    }
    Some(with_device(|device| Ok(device.ack_pending() & IRQ_USED != 0)).unwrap_or(false))
}

pub fn mac() -> Result<[u8; 6], NetError> {
    with_device(|device| Ok(device.mac))
}

pub fn send(frame: &[u8]) -> Result<(), NetError> {
    with_device(|device| device.transmit(frame))
}

pub(crate) fn tx_ready() -> bool {
    with_device(|device| Ok(device.tx_ready())).unwrap_or(false)
}

/// The stack must be able to reply immediately. Leave RX queued when TX is full.
pub(crate) fn recv_with_tx(out: &mut [u8]) -> Option<usize> {
    with_device(|device| {
        if device.tx_ready() { Ok(device.receive(out)) } else { Ok(None) }
    }).ok().flatten()
}

/// The next received frame, if one has arrived (non-blocking).
pub fn recv(out: &mut [u8]) -> Result<Option<usize>, NetError> {
    with_device(|device| Ok(device.receive(out)))
}

/// `(frames received, frames sent, frames dropped)`.
pub fn counters() -> Result<(u64, u64, u64), NetError> {
    with_device(|device| Ok((device.frames_received, device.frames_sent, device.dropped)))
}

/// Free transmit buffers and free receive descriptors (leak checks).
pub fn free_buffers() -> Result<(usize, u16), NetError> {
    with_device(|device| {
        device.reap_tx();
        Ok((device.tx_free_count, device.rx.free_descriptors()))
    })
}
