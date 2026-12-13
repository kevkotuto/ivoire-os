//! GICv2 driver for the QEMU `virt` preset (single security state, one CPU, no FIQEn).
use core::ptr::{read_volatile, write_volatile};
use crate::platform::{GICC_BASE, GICD_BASE};

const GICD_CTLR: usize = 0x000;
const GICD_TYPER: usize = 0x004;
const GICD_ISENABLER0: usize = 0x100;
const GICD_ICENABLER0: usize = 0x180;
const GICD_ICPENDR0: usize = 0x280;
const GICD_ICACTIVER0: usize = 0x380;
const GICD_IPRIORITYR: usize = 0x400;
const GICD_ICFGR: usize = 0xc00;
const GICD_ITARGETSR0: usize = 0x800;
const GICD_SGIR: usize = 0xf00;
const GICC_CTLR: usize = 0x000;
const GICC_PMR: usize = 0x004;
const GICC_IAR: usize = 0x00c;
const GICC_EOIR: usize = 0x010;
pub const SPURIOUS: u32 = 1023;

fn distributor_read(offset: usize) -> u32 {
    // Safety: aligned 32-bit register of the distributor page mapped Device by the MMU module.
    unsafe { read_volatile((GICD_BASE + offset) as *const u32) }
}
// HVF's userspace GIC needs a valid syndrome for every MMIO access.
// Keep these stores scalar: LLVM may otherwise use a post-indexed STR in init_core.
#[cfg_attr(feature = "desktop-hvf", inline(never))]
fn distributor_write(offset: usize, value: u32) {
    // Safety: see `distributor_read`; single CPU, interrupts masked while configuring.
    unsafe { write_volatile((GICD_BASE + offset) as *mut u32, value) };
}
fn cpu_read(offset: usize) -> u32 {
    // Safety: aligned 32-bit register of the CPU interface page mapped Device by the MMU module.
    unsafe { read_volatile((GICC_BASE + offset) as *const u32) }
}
fn cpu_write(offset: usize, value: u32) {
    // Safety: see `cpu_read`.
    unsafe { write_volatile((GICC_BASE + offset) as *mut u32, value) };
}

/// Disable the distributor and mask the interrupts; they stay off until `enable`.
pub fn reset() {
    cpu_write(GICC_CTLR, 0);
    distributor_write(GICD_CTLR, 0);
    let words = ((distributor_read(GICD_TYPER) & 0x1f) + 1) as usize;
    for word in 0..words {
        distributor_write(GICD_ICENABLER0 + word * 4, u32::MAX);
        distributor_write(GICD_ICPENDR0 + word * 4, u32::MAX);
        distributor_write(GICD_ICACTIVER0 + word * 4, u32::MAX);
    }
    // Drain anything still pending at the CPU interface (a restart would leave state behind).
    for _ in 0..16 {
        let raw = cpu_read(GICC_IAR);
        if raw & 0x3ff == SPURIOUS { break; }
        cpu_write(GICC_EOIR, raw);
    }
}

fn set_interrupt_byte(base: usize, intid: u32, value: u32) {
    let shift = (intid % 4) * 8;
    let register = base + (intid as usize / 4) * 4;
    let previous = distributor_read(register) & !(0xff << shift);
    distributor_write(register, previous | (value << shift));
}

/// Enable one private peripheral interrupt (INTID 16..31) at a fixed mid priority and turn the GIC on.
/// Group 0 is signalled as IRQ because FIQEn (GICC_CTLR bit 3) stays clear.
pub fn enable(intid: u32) {
    assert!((16..32).contains(&intid), "the timer interrupt must be a PPI");
    set_interrupt_byte(GICD_IPRIORITYR, intid, 0x80);
    distributor_write(GICD_ISENABLER0, 1 << intid);
    cpu_write(GICC_PMR, 0xff);
    distributor_write(GICD_CTLR, 1);
    cpu_write(GICC_CTLR, 1);
}

/// What each core does for itself once the distributor is on: its own CPU interface (banked per core) and its own copy of the
/// SGI/PPI enables and priorities (also banked). The software interrupts 0..15 get a mid priority and are enabled. Returns the
/// calling core's bit in a target list (what `send_sgi` addresses it by), read from the banked `GICD_ITARGETSR0`.
pub fn init_core() -> u32 {
    for register in 0..4 {
        distributor_write(GICD_IPRIORITYR + register * 4, 0x8080_8080); // SGIs 0..15
    }
    distributor_write(GICD_ISENABLER0, 0x0000_ffff);
    cpu_write(GICC_PMR, 0xff);
    cpu_write(GICC_CTLR, 1);
    distributor_read(GICD_ITARGETSR0) & 0xff
}

/// Enables / disables one private interrupt (16..31) on the calling core only (the enables are banked per core).
pub fn enable_local(intid: u32) {
    set_interrupt_byte(GICD_IPRIORITYR, intid, 0x80);
    distributor_write(GICD_ISENABLER0, 1 << intid);
}

/// Configure one shared interrupt on the calling core. Run with IRQs masked.
pub fn enable_spi(intid: u32, edge: bool) -> bool {
    let typer = distributor_read(GICD_TYPER);
    let limit = (((typer & 0x1f) + 1) * 32).min(1020);
    let target = distributor_read(GICD_ITARGETSR0) & 0xff;
    let single_core = (typer >> 5) & 7 == 0;
    if !(32..limit).contains(&intid) || (!single_core && !target.is_power_of_two())
        || distributor_read(GICD_CTLR) & 1 == 0 || cpu_read(GICC_CTLR) & 1 == 0
    {
        return false;
    }
    let bank = (intid / 32) as usize * 4;
    let mask = 1 << (intid % 32);
    distributor_write(GICD_ICENABLER0 + bank, mask);
    distributor_write(GICD_ICPENDR0 + bank, mask);
    let config = GICD_ICFGR + (intid / 16) as usize * 4;
    let trigger = 2 << (2 * (intid % 16));
    let expected = if edge { trigger } else { 0 };
    distributor_write(config, (distributor_read(config) & !trigger) | expected);
    if distributor_read(config) & trigger != expected {
        return false;
    }
    if !single_core {
        set_interrupt_byte(GICD_ITARGETSR0, intid, target);
    }
    set_interrupt_byte(GICD_IPRIORITYR, intid, 0x80);
    distributor_write(GICD_ISENABLER0 + bank, mask);
    distributor_read(GICD_ISENABLER0 + bank) & mask != 0
}

pub fn disable_local(intid: u32) {
    distributor_write(GICD_ICENABLER0, 1 << intid);
}

/// Sends software interrupt `id` (0..15) to the cores whose bits are in `targets`.
pub fn send_sgi(targets: u32, id: u32) {
    assert!(id < 16 && targets != 0 && targets <= 0xff);
    // Safety: ordering of the stores that precede the interrupt (a mailbox written, then the bell rung).
    unsafe { core::arch::asm!("dsb ishst", options(nostack)) };
    distributor_write(GICD_SGIR, (targets << 16) | id);
}

/// Route group 0 to FIQ instead of IRQ (test scenario only).
#[cfg(feature = "test-fiq")]
pub fn route_to_fiq() {
    cpu_write(GICC_CTLR, 1 | (1 << 3));
}

/// Read-backs pinned by the host: `[GICD_CTLR, GICC_CTLR, GICD_ICFGR1]`. ICFGR of PPIs may be read-only.
pub fn observe() -> [u32; 3] {
    [distributor_read(GICD_CTLR), cpu_read(GICC_CTLR), distributor_read(GICD_ICFGR + 4)]
}

/// Acknowledge the highest-priority pending interrupt: returns the raw IAR (INTID in bits 9:0).
pub fn acknowledge() -> u32 {
    cpu_read(GICC_IAR)
}

pub fn end_of_interrupt(raw: u32) {
    cpu_write(GICC_EOIR, raw);
}
