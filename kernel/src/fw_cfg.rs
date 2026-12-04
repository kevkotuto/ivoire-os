//! Boot-only QEMU virt firmware configuration transport.
use core::ptr::{read_volatile, write_volatile};

use crate::arch::pagetable::Perm;
use crate::fdt::{Event, Fdt};
use crate::{dtb, vmm};

const BASE: u64 = 0x0902_0000;
// The preceding four virtual pages are the virtio-mmio window.
const MMIO: u64 = vmm::WINDOW_BASE + 0x1000_4000;
const FILE_DIRECTORY: u16 = 0x0019;
const MAX_FILES: u32 = 256;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Missing,
    Invalid,
}

pub struct Firmware(());

#[cfg(feature = "desktop")]
static DMA_IN_FLIGHT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "desktop")]
pub struct RamfbSelector(u16);

fn present() -> bool {
    let Some(tree) = dtb::blob().and_then(|blob| Fdt::parse(blob).ok()) else { return false };
    let mut compatible = false;
    let mut register = false;
    let mut disabled = false;
    let mut matches = 0;
    let valid = tree.walk(|event| {
        match event {
            Event::Begin { depth: 1, .. } => {
                compatible = false;
                register = false;
                disabled = false;
            }
            Event::Prop { name: "compatible", value, depth: 1 } => {
                compatible = value.ends_with(&[0]) && value.split(|&byte| byte == 0)
                    .any(|item| item == b"qemu,fw-cfg-mmio");
            }
            Event::Prop { name: "reg", value, depth: 1 } => {
                register = value.len() == 16 && value[..8] == BASE.to_be_bytes()
                    && value[8..] == 0x18u64.to_be_bytes();
            }
            Event::Prop { name: "status", value, depth: 1 } => {
                disabled = !matches!(value, b"okay\0" | b"ok\0");
            }
            Event::End { depth: 1 } if compatible && register && !disabled => matches += 1,
            _ => {}
        }
        Ok(())
    });
    valid.is_ok() && matches == 1
}

impl Firmware {
    /// The boot thread owns the aperture until this handle drops. No callers may yield with it held.
    pub fn open() -> Result<Self, Error> {
        #[cfg(feature = "desktop")]
        if DMA_IN_FLIGHT.load(core::sync::atomic::Ordering::Acquire) {
            return Err(Error::Invalid);
        }
        if !present() {
            return Err(Error::Missing);
        }
        vmm::map(MMIO, BASE, Perm::Device).map_err(|_| Error::Invalid)?;
        let bus = Self(());
        bus.select(0);
        let mut signature = [0; 4];
        bus.read(&mut signature);
        if signature != *b"QEMU" {
            return Err(Error::Missing);
        }
        Ok(bus)
    }

    fn select(&self, selector: u16) {
        // Safety: the handle owns the validated fw_cfg Device mapping.
        unsafe { write_volatile((MMIO + 8) as *mut u16, selector.to_be()) };
    }

    fn read(&self, out: &mut [u8]) {
        for byte in out {
            // Safety: the data port advances one byte on each volatile read.
            *byte = unsafe { read_volatile(MMIO as *const u8) };
        }
    }

    fn file_selector(&self, name: &[u8], size: u32) -> Result<u16, Error> {
        self.select(FILE_DIRECTORY);
        let mut count = [0; 4];
        self.read(&mut count);
        let count = u32::from_be_bytes(count);
        if count > MAX_FILES {
            return Err(Error::Invalid);
        }
        let mut found = None;
        let mut entry = [0; 64];
        for _ in 0..count {
            self.read(&mut entry);
            if !entry[8..].starts_with(name) {
                continue;
            }
            let selector = u16::from_be_bytes([entry[4], entry[5]]);
            if found.is_some() || entry[..4] != size.to_be_bytes()
                || entry[6..8] != [0, 0] || !(0x20..0x4000).contains(&selector)
            {
                return Err(Error::Invalid);
            }
            found = Some(selector);
        }
        found.ok_or(Error::Missing)
    }

    #[cfg(feature = "ssh-admin")]
    pub fn read_ssh_config(&self, out: &mut [u8; crate::ssh_admin_config::SIZE]) -> Result<(), Error> {
        self.select(self.file_selector(b"opt/ivoire/ssh-admin\0", out.len() as u32)?);
        self.read(out);
        Ok(())
    }

    #[cfg(feature = "desktop")]
    pub fn ramfb_selector(&self) -> Result<RamfbSelector, Error> {
        self.select(1);
        let mut revision = [0; 4];
        self.read(&mut revision);
        if u32::from_le_bytes(revision) & (1 << 1) == 0 {
            return Err(Error::Missing);
        }
        self.file_selector(b"etc/ramfb\0", RAMFB_CONFIG_BYTES as u32).map(RamfbSelector)
    }

    /// Transfer only the ramfb configuration item.
    ///
    /// # Safety
    /// `dma` must be exclusively owned, aligned physical RAM valid through the direct map. The
    /// caller must keep the DMA page and the framebuffer reserved if the transfer remains in flight.
    #[cfg(feature = "desktop")]
    pub unsafe fn write_ramfb(&self, selector: RamfbSelector, dma: u64, config: &[u8; RAMFB_CONFIG_BYTES]) -> DmaResult {
        use crate::platform::phys_to_virt;

        const DMA_ERROR: u32 = 1;
        const DMA_SELECT: u32 = 1 << 3;
        const DMA_WRITE: u32 = 1 << 4;
        const PAYLOAD: u64 = 16;
        const POLLS: u32 = 4096;

        let cmd = phys_to_virt(dma);
        // Safety: the caller's page contains an aligned 16-byte big-endian DMA descriptor
        // followed by the complete payload; QEMU reads these physical addresses directly.
        unsafe {
            let payload = (cmd + PAYLOAD) as *mut u8;
            for (index, &byte) in config.iter().enumerate() {
                write_volatile(payload.add(index), byte);
            }
            let control = cmd as *mut u32;
            write_volatile(control, ((u32::from(selector.0) << 16) | DMA_SELECT | DMA_WRITE).to_be());
            write_volatile((cmd + 4) as *mut u32, (config.len() as u32).to_be());
            write_volatile((cmd + 8) as *mut u64, (dma + PAYLOAD).to_be());
            core::arch::asm!("dsb sy", options(nostack, preserves_flags));
            write_volatile((MMIO + 16) as *mut u64, dma.to_be());
            core::arch::asm!("dsb sy", options(nostack, preserves_flags));
            for _ in 0..POLLS {
                match u32::from_be(read_volatile(control)) {
                    0 => return DmaResult::Complete,
                    reported if reported & DMA_ERROR != 0 => return DmaResult::Rejected,
                    _ => core::hint::spin_loop(),
                }
            }
        }
        DMA_IN_FLIGHT.store(true, core::sync::atomic::Ordering::Release);
        DmaResult::InFlight
    }
}

#[cfg(feature = "desktop")]
pub const RAMFB_CONFIG_BYTES: usize = 28;

#[cfg(feature = "desktop")]
pub enum DmaResult {
    Complete,
    Rejected,
    InFlight,
}

impl Drop for Firmware {
    fn drop(&mut self) {
        #[cfg(feature = "desktop")]
        if !DMA_IN_FLIGHT.load(core::sync::atomic::Ordering::Acquire) {
            self.select(0);
        }
        #[cfg(not(feature = "desktop"))]
        self.select(0);
        let _ = vmm::unmap(MMIO);
    }
}
