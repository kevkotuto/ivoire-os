//! virtio-net driver (modern virtio-mmio) with optional RX interrupts. The IP stack is built on top of this
//! (`netstack.rs`); this file only moves frames. Receive buffers are posted once and re-posted after each frame; every
//! transmitted frame is copied into a private buffer, so no caller memory is ever given to the device.
//!
//! No offloads are negotiated (no checksum offload, no TSO): every frame the stack emits is complete, every frame it receives is
//! checked by software. The driver requires MAC and reads the carrier only when STATUS is negotiated.
use alloc::boxed::Box;
use core::ptr::{copy_nonoverlapping, write_bytes};
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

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
const F_STATUS: u32 = 1 << 16;
const TRANSPORTS: usize = 32;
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
    has_link_status: bool,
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

// A transport retains ownership of its live DMA queues even while another is preferred.
static mut NET: [Option<Result<Box<Net>, NetError>>; TRANSPORTS] = [const { None }; TRANSPORTS];
static COUNT: AtomicUsize = AtomicUsize::new(usize::MAX);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "server")]
static PREFERRED: AtomicUsize = AtomicUsize::new(0);
static PORT_IRQ: [AtomicU32; TRANSPORTS] = [const { AtomicU32::new(gic::SPURIOUS) }; TRANSPORTS];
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

fn init(index: usize) -> Result<Net, NetError> {
    let base = virtio::find_nth(virtio::DEVICE_NET, index).ok_or(NetError::NoDevice)?;
    let features = virtio::begin_with_optional(base, F_MAC, F_STATUS).map_err(|_| NetError::NoDevice)?;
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
        mmio: base, mac, has_link_status: features & F_STATUS != 0, rx, rx_avail_flags, tx, rx_buffer, tx_buffer, tx_free, tx_free_count: QUEUE_SIZE as usize,
        tx_used_by: [0; QUEUE_SIZE as usize], frames_received: 0, frames_sent: 0, dropped: 0,
    })
}

fn with_device<R>(body: impl FnOnce(&mut Net) -> Result<R, NetError>) -> Result<R, NetError> {
    access_device(true, body)
}

fn access_device<R>(probe: bool, body: impl FnOnce(&mut Net) -> Result<R, NetError>) -> Result<R, NetError> {
    access_index(ACTIVE.load(Relaxed), probe, body)
}

fn access_index<R>(index: usize, probe: bool, body: impl FnOnce(&mut Net) -> Result<R, NetError>) -> Result<R, NetError> {
    if index >= TRANSPORTS { return Err(NetError::NoDevice); }
    let saved = arch::irq_save();
    // Each closure exclusively borrows a single transport until interrupts are restored.
    let slot = unsafe { &mut *core::ptr::addr_of_mut!(NET[index]) };
    if probe && slot.is_none() {
        *slot = Some(init(index).map(Box::new));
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
        PORT_IRQ[ACTIVE.load(Relaxed)].store(id, Relaxed);
        NET_IRQ.store(id, Relaxed);
        Dma.write_u16(device.rx_avail_flags, 0);
        Dma.fence();
        Ok(true)
    }).unwrap_or(false)
}

/// Acknowledge our device before GIC EOI. Only a used-buffer notification wakes the worker.
pub(crate) fn acknowledge_rx_irq(id: u32) -> Option<bool> {
    if id == NET_IRQ.load(Relaxed) {
        return Some(with_device(|device| Ok(device.ack_pending() & IRQ_USED != 0)).unwrap_or(false));
    }
    // An inactive port can still signal a carrier change after its RX ring was silenced.
    let count = COUNT.load(Relaxed);
    if !(2..=TRANSPORTS).contains(&count) { return None; }
    let index = PORT_IRQ[..count].iter().position(|irq| irq.load(Relaxed) == id)?;
    let _ = access_index(index, false, |dev| Ok(dev.ack_pending()));
    Some(false)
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

/// Observe existing traffic without starting a network driver in offline recovery.
#[cfg(feature = "desktop-session")]
pub(crate) fn observed_traffic() -> Option<(u64, u64)> {
    access_device(false, |device| Ok((device.frames_received, device.frames_sent))).ok()
}

/// Free transmit buffers and free receive descriptors (leak checks).
pub fn free_buffers() -> Result<(usize, u16), NetError> {
    with_device(|device| {
        device.reap_tx();
        Ok((device.tx_free_count, device.rx.free_descriptors()))
    })
}


/// Transport indices follow QEMU device declaration order (eth0 first).
pub(crate) fn interface_count() -> usize {
    let known = COUNT.load(Relaxed);
    if known != usize::MAX { return known; }
    let n = virtio::devices().map_or(0, |d| d.filter(|v| v.id == virtio::DEVICE_NET).count());
    COUNT.store(n, Relaxed);
    n
}

#[cfg(feature = "server")]
pub(crate) fn active_index() -> Option<usize> {
    access_device(false, |_| Ok(ACTIVE.load(Relaxed))).ok()
}

#[cfg(feature = "server")]
pub(crate) fn preferred_index() -> Option<usize> {
    let i = PREFERRED.load(Relaxed);
    (i < interface_count()).then_some(i)
}

#[cfg(feature = "server")]
pub(crate) fn interface_link(index: usize) -> Option<bool> {
    access_index(index, true, |dev| Ok(dev.has_link_status.then(||
        virtio::reg_read(dev.mmio, mmio::CONFIG + 4) & (1 << 16) != 0))).ok().flatten()
}

#[cfg(feature = "server")]
fn switch(index: usize) -> bool {
    let Ok(mac) = access_index(index, true, |dev| Ok(dev.mac)) else { return false; };
    if index == ACTIVE.load(Relaxed) { return true; }
    let saved = arch::irq_save();
    let irq_enabled = NET_IRQ.swap(gic::SPURIOUS, Relaxed) != gic::SPURIOUS;
    let _ = access_device(false, |dev| {
        Dma.write_u16(dev.rx_avail_flags, virtio::AVAIL_NO_INTERRUPT);
        Dma.fence();
        dev.ack_pending();
        Ok(())
    });
    ACTIVE.store(index, Relaxed);
    if irq_enabled { enable_rx_irq(); }
    crate::netstack::refresh_link(mac);
    arch::irq_restore(saved);
    true
}

/// Prefer observed carrier over unknown. Keep current transport if every link is down.
#[cfg(feature = "server")]
pub(crate) fn apply_link_policy() {
    let count = interface_count();
    if count < 2 { return; }
    let preferred = PREFERRED.load(Relaxed);
    let mut unknown = None;
    let mut selected = None;
    for i in core::iter::once(preferred).chain((0..count).filter(|i| *i != preferred)) {
        if access_index(i, true, |_| Ok(())).is_err() { continue; }
        match interface_link(i) {
            Some(true) => { selected = Some(i); break; }
            None if unknown.is_none() => unknown = Some(i),
            _ => (),
        }
    }
    if let Some(i) = selected.or(unknown) { switch(i); }
}

#[cfg(feature = "server")]
pub(crate) fn select_interface(index: usize) -> bool {
    if index >= interface_count() { return false; }
    let Ok(mac) = access_index(index, true, |dev| Ok(dev.mac)) else { return false; };
    if crate::vfs::set_network_preference(b"network-uplink", &mac).is_err() { return false; }
    PREFERRED.store(index, Relaxed);
    apply_link_policy();
    true
}

#[cfg(feature = "server")]
pub(crate) fn restore_interface() {
    let Ok(key) = crate::vfs::network_preference(b"network-uplink") else { return; };
    if key.len() != 6 { return; }
    for index in 0..interface_count() {
        if access_index(index, true, |dev| Ok(dev.mac.as_slice() == key.as_slice())) == Ok(true) {
            PREFERRED.store(index, Relaxed);
            apply_link_policy();
            break;
        }
    }
}
