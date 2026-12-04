// Valid only for the pinned virt-11.1 / QEMU 11.1.2 preset, not a generic ARM map.
/// Higher-half kernel: every physical address `pa` is reachable at virtual address `KERNEL_BASE + pa`
/// (the direct map). Its low 39 bits are zero, which is what lets one set of tables serve every view.
pub const KERNEL_BASE: u64 = 0xFFFF_FF80_0000_0000;

pub const fn phys_to_virt(pa: u64) -> u64 {
    KERNEL_BASE + pa
}

/// Physical → virtual for a hardware address, as a `usize` pointer value.
pub const fn mmio(pa: u64) -> usize {
    phys_to_virt(pa) as usize
}

/// PL011 UART.
pub const UART_BASE: usize = mmio(0x0900_0000);
/// GICv2 distributor and CPU interface (`gic-version=2`), one 4 KiB page each in the MMU map.
pub const GICD_BASE: usize = mmio(0x0800_0000);
pub const GICC_BASE: usize = mmio(0x0801_0000);
/// Non-secure EL1 physical timer: PPI 14, INTID 16 + 14.
pub const TIMER_INTID: u32 = 30;
