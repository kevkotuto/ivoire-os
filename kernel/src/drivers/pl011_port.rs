use core::ptr::{read_volatile, write_volatile};

const DATA: usize = 0x00;
const FLAGS: usize = 0x18;
const CONTROL: usize = 0x30;
const BUSY: u32 = 1 << 3;
const TX_FULL: u32 = 1 << 5;
const POLL_LIMIT: usize = 1_000_000;

pub(crate) struct Port {
    base: usize,
}

impl Port {
    /// `base` must be an aligned, accessible PL011 MMIO block. The caller serializes access.
    pub(crate) const unsafe fn new(base: usize) -> Self {
        Self { base }
    }

    /// `offset` must identify a readable, aligned PL011 register within the MMIO block.
    pub(crate) unsafe fn read(&self, offset: usize) -> u32 {
        // Safety: all offsets used by the driver identify aligned PL011 registers.
        unsafe { read_volatile((self.base + offset) as *const u32) }
    }

    fn write(&self, offset: usize, value: u32) {
        // Safety: all offsets used by the driver identify aligned PL011 registers.
        unsafe { write_volatile((self.base + offset) as *mut u32, value) };
    }

    fn wait_clear(&self, mask: u32) -> bool {
        for _ in 0..POLL_LIMIT {
            // Safety: FLAGS is the aligned UARTFR register.
            if unsafe { self.read(FLAGS) } & mask == 0 {
                return true;
            }
        }
        false
    }

    /// Program an 8N1 polled transmitter using the platform's clock divisors.
    pub(crate) fn initialize(&self, integer_divisor: u32, fractional_divisor: u32) -> bool {
        self.write(CONTROL, 0);
        if !self.wait_clear(BUSY) {
            return false;
        }
        self.write(0x38, 0);
        self.write(0x48, 0);
        self.write(0x44, 0x7ff);
        self.write(0x24, integer_divisor);
        self.write(0x28, fractional_divisor);
        self.write(0x2c, 0x60);
        self.write(CONTROL, 0x101);
        true
    }

    pub(crate) fn write_byte(&self, byte: u8) -> bool {
        if !self.wait_clear(TX_FULL) {
            return false;
        }
        self.write(DATA, u32::from(byte));
        true
    }

    #[cfg(any(feature = "pi4-bench", feature = "desktop-session"))]
    pub(crate) fn enable_receive(&self) {
        const RX_ENABLE: u32 = 1 << 9;
        // Safety: CONTROL is the aligned UARTCR register.
        self.write(CONTROL, unsafe { self.read(CONTROL) } | RX_ENABLE);
    }

    #[cfg(any(feature = "pi4-bench", feature = "desktop-session"))]
    pub(crate) fn try_read_byte(&self) -> Option<u8> {
        const RX_EMPTY: u32 = 1 << 4;
        const RX_ERRORS: u32 = 0xf << 8;
        const ERROR_CLEAR: usize = 0x04;

        // Safety: FLAGS and DATA are aligned, readable PL011 registers.
        if unsafe { self.read(FLAGS) } & RX_EMPTY != 0 {
            return None;
        }
        let data = unsafe { self.read(DATA) };
        if data & RX_ERRORS != 0 {
            self.write(ERROR_CLEAR, 0);
            return None;
        }
        Some(data as u8)
    }
}
