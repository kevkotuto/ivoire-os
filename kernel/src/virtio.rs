//! Shared virtio-mmio plumbing for the drivers (`blk.rs`, `net.rs`): the MMIO window, device discovery, the status handshake,
//! queue programming, and the guest-memory accessor over the direct map. The queue protocol itself is `virtq.rs`.
use core::ptr::{read_volatile, write_volatile};

use crate::arch::pagetable::Perm;
use crate::fdt::{Event, Fdt};
use crate::memory::{self, DirectMap};
use crate::platform::phys_to_virt;
use crate::virtq::{mmio, GuestMem, Layout};
use crate::vmm;

pub const DEVICE_NET: u32 = 1;
pub const DEVICE_BLOCK: u32 = 2;
pub const DEVICE_ENTROPY: u32 = 4;
#[cfg(feature="server")]
pub const DEVICE_GPU: u32 = 16;
#[cfg(feature = "server")]
pub const DEVICE_INPUT: u32 = 18;
#[cfg(feature = "server")]
pub const DEVICE_SOUND: u32 = 25;
/// Split-ring available flag, with VIRTIO_F_EVENT_IDX unnegotiated.
pub const AVAIL_NO_INTERRUPT: u16 = 1;

/// The pinned `virt` machine: 32 virtio-mmio slots of 0x200 bytes from this address.
const MMIO_PA: u64 = 0x0a00_0000;
const MMIO_SLOTS: usize = 32;
const MMIO_STRIDE: u64 = 0x200;
/// Where the MMIO page window is mapped in the kernel (outside the stack slots of the VMM window).
const MMIO_VA: u64 = vmm::WINDOW_BASE + 0x1000_0000;

/// Guest memory = the direct map of physical RAM.
pub struct Dma;

impl GuestMem for Dma {
    fn read_u16(&self, a: u64) -> u16 {
        // Safety: `a` is inside a frame owned by a driver, reached through the direct map; aligned by the queue layout.
        unsafe { read_volatile(phys_to_virt(a) as *const u16) }
    }
    fn read_u32(&self, a: u64) -> u32 {
        // Safety: as above.
        unsafe { read_volatile(phys_to_virt(a) as *const u32) }
    }
    fn read_u64(&self, a: u64) -> u64 {
        // Safety: as above.
        unsafe { read_volatile(phys_to_virt(a) as *const u64) }
    }
    fn write_u16(&mut self, a: u64, v: u16) {
        // Safety: as above.
        unsafe { write_volatile(phys_to_virt(a) as *mut u16, v) }
    }
    fn write_u32(&mut self, a: u64, v: u32) {
        // Safety: as above.
        unsafe { write_volatile(phys_to_virt(a) as *mut u32, v) }
    }
    fn write_u64(&mut self, a: u64, v: u64) {
        // Safety: as above.
        unsafe { write_volatile(phys_to_virt(a) as *mut u64, v) }
    }
    fn fence(&mut self) {
        // Safety: a barrier; the device reads the rings through its own mapping of the same RAM.
        unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
    }
}

#[cfg_attr(feature = "desktop-hvf", inline(never))]
pub fn reg_read(base: u64, offset: usize) -> u32 {
    // Safety: `base` is a mapped virtio-mmio slot (Device memory); the registers are 32-bit and aligned.
    unsafe { read_volatile((base + offset as u64) as *const u32) }
}

#[cfg_attr(feature = "desktop-hvf", inline(never))]
pub fn reg_write(base: u64, offset: usize, value: u32) {
    // Safety: as in `reg_read`.
    unsafe { write_volatile((base + offset as u64) as *mut u32, value) };
}

pub fn alloc_zeroed_frame() -> Option<u64> {
    memory::with_allocator(|frames| frames.alloc_zeroed(&mut DirectMap))?.ok()
}

fn map_window() -> bool {
    let pages = MMIO_SLOTS as u64 * MMIO_STRIDE / 4096;
    (0..pages).all(|page| matches!(vmm::map(MMIO_VA + page * 4096, MMIO_PA + page * 4096, Perm::Device), Ok(()) | Err(vmm::VmmError::AlreadyMapped)))
}

#[derive(Clone, Copy)]
struct Transport {
    irq: Option<(u32, bool)>,
}

#[derive(Default)]
struct Node {
    compatible: bool,
    disabled: bool,
    slot: Option<usize>,
    irq: Option<(u32, bool)>,
    interrupts_overridden: bool,
}

fn slot_for_offset(offset: u64) -> Option<usize> {
    (offset % MMIO_STRIDE == 0 && offset < MMIO_SLOTS as u64 * MMIO_STRIDE)
        .then_some((offset / MMIO_STRIDE) as usize)
}

fn slot_register(value: &[u8]) -> Option<usize> {
    let [address, size] = value.as_chunks::<8>().0 else { return None; };
    if value.len() != 16 || u64::from_be_bytes(*size) != MMIO_STRIDE {
        return None;
    }
    slot_for_offset(u64::from_be_bytes(*address).checked_sub(MMIO_PA)?)
}

fn gic_spi(value: &[u8]) -> Option<(u32, bool)> {
    let [kind, spi, flags] = value.as_chunks::<4>().0 else { return None; };
    if value.len() != 12 || *kind != [0; 4] {
        return None;
    }
    let edge = match u32::from_be_bytes(*flags) {
        1 => true,
        4 => false,
        _ => return None,
    };
    Some((u32::from_be_bytes(*spi), edge))
}

/// The pinned board advertises the transports, including slots without a device. A transport must
/// name one exact slot in the known device window. Ambiguous declarations are ignored.
fn declared_transports() -> Option<[Option<Transport>; MMIO_SLOTS]> {
    let tree = Fdt::parse(crate::dtb::blob()?).ok()?;
    let mut transports = [None; MMIO_SLOTS];
    let mut seen = 0u32;
    let mut node = Node::default();
    tree.walk(|event| {
        match event {
            Event::Begin { depth: 1, .. } => node = Node::default(),
            Event::Prop { name, value, depth: 1 } => match name {
                "compatible" => node.compatible = value.ends_with(&[0])
                    && value.split(|&byte| byte == 0).any(|part| part == b"virtio,mmio"),
                "status" => node.disabled = !matches!(value, b"okay\0" | b"ok\0"),
                "reg" => node.slot = slot_register(value),
                "interrupts" => node.irq = gic_spi(value),
                "interrupt-parent" | "interrupts-extended" => node.interrupts_overridden = true,
                _ => {}
            },
            Event::End { depth: 1 } if node.compatible && !node.disabled => {
                if let Some(slot) = node.slot {
                    let bit = 1u32 << slot;
                    let irq = node.irq.filter(|&(spi, _)| !node.interrupts_overridden && spi == 16 + slot as u32)
                        .map(|(spi, edge)| (32 + spi, edge));
                    transports[slot] = if seen & bit == 0 { Some(Transport { irq }) } else { None };
                    seen |= bit;
                }
            }
            _ => {}
        }
        Ok(())
    }).ok()?;
    Some(transports)
}

pub struct Device {
    base: u64,
    pub id: u32,
}

#[cfg(feature = "server")]
#[derive(Clone, Copy)]
pub struct InputAxisRange {
    pub min: i32,
    pub max: i32,
}

#[cfg(feature = "server")]
#[derive(Clone, Copy)]
pub struct InputAbsAxes {
    pub x: InputAxisRange,
    pub y: InputAxisRange,
}

#[cfg(feature = "server")]
impl Device {
    pub fn slot(&self) -> usize {
        ((self.base - MMIO_VA) / MMIO_STRIDE) as usize
    }

    #[cfg(feature = "local-input")]
    pub fn input_base(&self) -> Option<u64> {
        (self.id == DEVICE_INPUT && reg_read(self.base, mmio::STATUS) == 0).then_some(self.base)
    }

    pub fn input_has_event_bits(&self, kind: u8, bits: [usize; 2]) -> bool {
        const INPUT_EVENT_BITS: u8 = 0x11;
        let mut bitmap = [0; 128];
        let size = self.input_config(INPUT_EVENT_BITS, kind, &mut bitmap);
        bits.into_iter().all(|bit| {
            bitmap[..size].get(bit / 8).is_some_and(|byte| byte & (1 << (bit % 8)) != 0)
        })
    }

    fn input_axis(&self, axis: u8) -> Option<InputAxisRange> {
        const INPUT_ABS_INFO: u8 = 0x12;
        const ABS_INFO_BYTES: usize = 20;
        let mut data = [0; 128];
        if self.input_config(INPUT_ABS_INFO, axis, &mut data) != ABS_INFO_BYTES {
            return None;
        }
        let min = i32::from_le_bytes(data[..4].try_into().ok()?);
        let max = i32::from_le_bytes(data[4..8].try_into().ok()?);
        (min < max).then_some(InputAxisRange { min, max })
    }

    /// Only Type B devices with at least three independently tracked contacts.
    #[cfg(feature = "desktop-session")]
    pub fn input_touch_axes(&self) -> Option<(usize, [(i32, i32); 2])> {
        const EV_ABS: u8 = 3;
        if !self.input_has_event_bits(EV_ABS, [0x2f, 0x39])
            || !self.input_has_event_bits(EV_ABS, [0x35, 0x36]) {
            return None;
        }
        let slots = self.input_axis(0x2f)?;
        if slots.min != 0 || !(2..32).contains(&slots.max) {
            return None;
        }
        let x = self.input_axis(0x35)?;
        let y = self.input_axis(0x36)?;
        Some((slots.max as usize, [(x.min, x.max), (y.min, y.max)]))
    }

    /// Read both absolute pointer axes before the driver starts the queues.
    pub fn input_abs_axes(&self) -> Option<InputAbsAxes> {
        const EV_ABS: u8 = 3;
        const ABS_X: u8 = 0;
        const ABS_Y: u8 = 1;
        if !self.input_has_event_bits(EV_ABS, [usize::from(ABS_X), usize::from(ABS_Y)]) {
            return None;
        }
        Some(InputAbsAxes { x: self.input_axis(ABS_X)?, y: self.input_axis(ABS_Y)? })
    }

    /// Query virtio-input metadata on an idle device, without negotiating or touching its queues.
    /// Virtio 1.2 §5.8.4 permits only the two byte-wide selector writes in this configuration.
    pub fn input_config(&self, select: u8, subsel: u8, out: &mut [u8; 128]) -> usize {
        if self.id != DEVICE_INPUT || reg_read(self.base, mmio::STATUS) != 0 {
            return 0;
        }
        // Keep indexed MMIO loads free of address writeback for HVF's fault decoder.
        #[cfg(feature = "desktop-hvf")]
        #[inline(never)]
        unsafe fn config_byte(address: *const u8) -> u8 {
            // Safety: the caller validates the byte offset in the config window.
            unsafe { read_volatile(address) }
        }
        #[cfg(not(feature = "desktop-hvf"))]
        use core::ptr::read_volatile as config_byte;

        const CONFIG_GENERATION: usize = 0x0fc;
        let config = (self.base + mmio::CONFIG as u64) as *mut u8;
        // Safety: the validated, modern input slot has its 136-byte configuration inside the
        // window. The boot thread is the only owner before the device gets a driver.
        unsafe {
            let previous_select = read_volatile(config);
            let previous_subsel = read_volatile(config.add(1));
            write_volatile(config, select);
            write_volatile(config.add(1), subsel);
            let generation = reg_read(self.base, CONFIG_GENERATION);
            let size = usize::from(read_volatile(config.add(2)));
            let mut copied = 0;
            if let Some(bytes) = out.get_mut(..size) {
                for (index, byte) in bytes.iter_mut().enumerate() {
                    *byte = config_byte(config.add(8 + index));
                }
                if generation == reg_read(self.base, CONFIG_GENERATION) {
                    copied = size;
                }
            }
            write_volatile(config, previous_select);
            write_volatile(config.add(1), previous_subsel);
            copied
        }
    }
}

/// Inspect modern, occupied slots only. Discovery reads transport registers before any driver
/// handshake and never probes an address supplied by the FDT outside the pinned MMIO window.
pub fn devices() -> Option<impl DoubleEndedIterator<Item = Device>> {
    let transports = declared_transports()?;
    if transports.iter().all(Option::is_none) || !map_window() {
        return None;
    }
    Some(transports.into_iter().enumerate().filter_map(|(slot, transport)| {
        transport?;
        let base = MMIO_VA + slot as u64 * MMIO_STRIDE;
        if reg_read(base, mmio::MAGIC) != mmio::MAGIC_VALUE || reg_read(base, mmio::VERSION) != 2 {
            return None;
        }
        let id = reg_read(base, mmio::DEVICE_ID);
        (id != 0).then_some(Device { base, id })
    }))
}

/// The base address (kernel virtual) of the first virtio-mmio slot (version 2) holding a device of type `device_id`.
pub fn find(device_id: u32) -> Option<u64> {
    devices()?.find(|device| device.id == device_id).map(|device| device.base)
}

/// Interrupt declared for this transport on the pinned QEMU virt/GICv2 board.
/// A missing or unrecognised route leaves the driver in polling mode.
pub fn spi_for_mmio(base: u64) -> Option<(u32, bool)> {
    let slot = slot_for_offset(base.checked_sub(MMIO_VA)?)?;
    declared_transports()?[slot]?.irq
}

/// The `index`-th (0-based, in command-line order) virtio-mmio slot holding a device of type `device_id`.
pub fn find_nth(device_id: u32, index: usize) -> Option<u64> {
    // QEMU's `virt` machine hands the slots out from the top: the first `-device` sits at the highest address. Scanning downwards
    // numbers the devices in command-line order.
    devices()?.rev().filter(|device| device.id == device_id).nth(index).map(|device| device.base)
}

/// Reset the device and run the handshake up to FEATURES_OK. Only `VIRTIO_F_VERSION_1` plus the feature bits in `wanted_word0` are
/// accepted (all of `wanted_word0` must be offered): nothing the driver does not use is ever negotiated.
pub fn begin(base: u64, wanted_word0: u32) -> Result<(), ()> {
    begin_with_optional(base, wanted_word0, 0).map(|_| ())
}

/// Négocie les fonctions requises et les fonctions optionnelles offertes.
pub fn begin_with_optional(base: u64, required_word0: u32, optional_word0: u32) -> Result<u32, ()> {
    reg_write(base, mmio::STATUS, 0); // reset
    reg_write(base, mmio::STATUS, mmio::STATUS_ACKNOWLEDGE);
    reg_write(base, mmio::STATUS, mmio::STATUS_ACKNOWLEDGE | mmio::STATUS_DRIVER);
    reg_write(base, mmio::DEVICE_FEATURES_SEL, 0);
    let word0 = reg_read(base, mmio::DEVICE_FEATURES);
    reg_write(base, mmio::DEVICE_FEATURES_SEL, 1);
    let word1 = reg_read(base, mmio::DEVICE_FEATURES);
    if word1 & mmio::F_VERSION_1_WORD1 == 0 || word0 & required_word0 != required_word0 {
        reg_write(base, mmio::STATUS, mmio::STATUS_FAILED);
        return Err(());
    }
    reg_write(base, mmio::DRIVER_FEATURES_SEL, 0);
    let accepted_word0 = required_word0 | (word0 & optional_word0);
    reg_write(base, mmio::DRIVER_FEATURES, accepted_word0);
    reg_write(base, mmio::DRIVER_FEATURES_SEL, 1);
    reg_write(base, mmio::DRIVER_FEATURES, mmio::F_VERSION_1_WORD1);
    let before_ok = mmio::STATUS_ACKNOWLEDGE | mmio::STATUS_DRIVER | mmio::STATUS_FEATURES_OK;
    reg_write(base, mmio::STATUS, before_ok);
    if reg_read(base, mmio::STATUS) & mmio::STATUS_FEATURES_OK == 0 {
        reg_write(base, mmio::STATUS, mmio::STATUS_FAILED);
        return Err(());
    }
    Ok(accepted_word0)
}

/// Program queue `index` (`size` entries) whose rings start at physical address `ring`.
pub fn setup_queue(base: u64, index: u32, size: u16, ring: u64, layout: &Layout) -> Result<(), ()> {
    reg_write(base, mmio::QUEUE_SEL, index);
    if reg_read(base, mmio::QUEUE_READY) != 0 || reg_read(base, mmio::QUEUE_NUM_MAX) < u32::from(size) {
        reg_write(base, mmio::STATUS, mmio::STATUS_FAILED);
        return Err(());
    }
    reg_write(base, mmio::QUEUE_NUM, u32::from(size));
    reg_write(base, mmio::QUEUE_DESC_LOW, ring as u32);
    reg_write(base, mmio::QUEUE_DESC_HIGH, (ring >> 32) as u32);
    reg_write(base, mmio::QUEUE_DRIVER_LOW, (ring + layout.avail) as u32);
    reg_write(base, mmio::QUEUE_DRIVER_HIGH, ((ring + layout.avail) >> 32) as u32);
    reg_write(base, mmio::QUEUE_DEVICE_LOW, (ring + layout.used) as u32);
    reg_write(base, mmio::QUEUE_DEVICE_HIGH, ((ring + layout.used) >> 32) as u32);
    reg_write(base, mmio::QUEUE_READY, 1);
    Ok(())
}

/// The last step of the handshake: the device may now use the queues.
pub fn finish(base: u64) {
    let status = reg_read(base, mmio::STATUS);
    reg_write(base, mmio::STATUS, status | mmio::STATUS_DRIVER_OK);
}
