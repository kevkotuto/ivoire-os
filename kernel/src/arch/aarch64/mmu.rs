//! Final translation regime: kernel in the higher half (TTBR1), W^X permissions, WXN, TTBR0 disabled.
//!
//! `boot.S` has already enabled the MMU with transitional 1 GiB RWX blocks. This module builds the real tables
//! (4 KiB pages for the image window, 2 MiB blocks for the rest of RAM, device pages), verifies them with the
//! independent walker, installs them from the physical boot page, then turns TTBR0 off.
use core::arch::asm;
use core::hint::black_box;
use core::ptr::{addr_of, addr_of_mut, read_volatile};

use super::pagetable::{self, Layout, Table, KERNEL_BASE, TABLE_COUNT};

#[repr(C, align(4096))]
struct Tables([Table; TABLE_COUNT]);

// Zero by construction (BSS, cleared at entry); `.bss.pgtbl` is placed page aligned by the linker.
#[used] #[unsafe(no_mangle)] #[unsafe(link_section=".bss.pgtbl")]
static mut PGTBL: Tables = Tables([[0; pagetable::ENTRIES]; TABLE_COUNT]);

unsafe extern "C" {
    static __image_start: u8;
    static __text_end: u8;
    static __rodata_end: u8;
    static __pgtbl_start: u8;
    static __stack_guard: u8;
    static __exc_guard: u8;
    static empty_ttbr0: u8;
    static __vectors: u8;
    /// Lives in the physical boot page (identity-mapped through TTBR0 until it is disabled).
    fn ttbr1_switch(root: u64);
    #[cfg(feature="test-fault-wxn-exec")] static wxn_probe: u8;
}

/// The boot page is linked at its physical address, out of ±128 MiB reach of a direct `bl` from the higher half:
/// call it through a pointer stored in the image (ABS64 relocation resolved at link time).
static TTBR1_SWITCH: unsafe extern "C" fn(u64) = ttbr1_switch;

/// SCTLR_EL1 bits M, C, I and WXN.
pub const SCTLR_ENABLE: u64 = (1 << 0) | (1 << 2) | (1 << 12) | (1 << 19);

pub fn read_mmfr0() -> u64 {
    let value: u64;
    // Safety: ID register readable at EL1.
    unsafe { asm!("mrs {0}, ID_AA64MMFR0_EL1", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// `[mmfr0, sctlr, tcr, ttbr0, ttbr1, vbar]` as currently programmed.
pub fn observe() -> [u64; 6] {
    let (sctlr, tcr, ttbr0, ttbr1, vbar);
    // Safety: system register reads at EL1.
    unsafe {
        asm!("mrs {0}, SCTLR_EL1", "mrs {1}, TCR_EL1", "mrs {2}, TTBR0_EL1", "mrs {3}, TTBR1_EL1", "mrs {4}, VBAR_EL1",
             out(reg) sctlr, out(reg) tcr, out(reg) ttbr0, out(reg) ttbr1, out(reg) vbar,
             options(nomem, nostack, preserves_flags));
    }
    [read_mmfr0(), sctlr, tcr, ttbr0, ttbr1, vbar]
}

/// Program counter and stack pointer are both in the higher half.
pub fn running_high() -> bool {
    let (pc, sp): (u64, u64);
    // Safety: reads the program counter and stack pointer.
    unsafe { asm!("adr {0}, .", "mov {1}, sp", out(reg) pc, out(reg) sp, options(nomem, nostack, preserves_flags)) };
    pc >= KERNEL_BASE && sp >= KERNEL_BASE
}

/// Virtual address of a linker symbol (a high VMA) → physical address.
fn physical(symbol: *const u8) -> u64 {
    (symbol as usize as u64) - KERNEL_BASE
}

/// Build, verify and install the final tables. Any `Err` leaves the transitional regime untouched.
pub fn bring_up(dtb_size: u32) -> Result<(), &'static str> {
    let mmfr0 = read_mmfr0();
    if (mmfr0 >> 28) & 0xf == 0xf {
        return Err("4 KiB granule unsupported");
    }
    let tcr = pagetable::tcr(mmfr0 & 0xf).ok_or("physical address range unsupported")?;
    let probe = {
        #[cfg(feature="test-fault-wxn-exec")] { Some(physical(addr_of!(wxn_probe))) }
        #[cfg(not(feature="test-fault-wxn-exec"))] { None }
    };
    // The DTB pages (header-validated size, rounded up to a page) are mapped read-only; with no valid
    // DTB, or in the negative-control scenario, nothing of the reserved zone is mapped.
    let dtb_end = if dtb_size == 0 || cfg!(feature = "missing-dtb-map") {
        pagetable::RAM_BASE
    } else {
        pagetable::RAM_BASE + (dtb_size as u64).div_ceil(pagetable::PAGE_SIZE) * pagetable::PAGE_SIZE
    };
    let layout = Layout::new(
        physical(addr_of!(__image_start)), physical(addr_of!(__text_end)), physical(addr_of!(__rodata_end)),
        probe, cfg!(feature="witness-rodata-rw"),
        &[physical(addr_of!(__stack_guard)), physical(addr_of!(__exc_guard))],
        dtb_end,
    )?;
    // The desktop image also boots in smaller VMs. Read the validated DTB through
    // the transitional map so the final direct map ends at the actual RAM boundary.
    #[cfg(feature = "desktop")]
    let layout = {
        let mut layout = layout;
        let blob = crate::dtb::blob().ok_or("desktop memory tree missing")?;
        let memory = crate::fdt::Fdt::parse(blob).and_then(|tree| tree.memory()).map_err(|_| "invalid desktop memory tree")?;
        if memory.count != 1 { return Err("desktop requires one RAM bank"); }
        let (base, size) = memory.regions[0];
        layout.ram_end = pagetable::mapped_ram_end(base, size).ok_or("desktop RAM outside direct map")?;
        layout
    };
    // LLVM assumes two distinct objects never share an address and would fold this equality (release
    // builds did); the linker deliberately places PGTBL at __pgtbl_start, so hide the provenance.
    let base_va = black_box(addr_of!(__pgtbl_start)) as usize as u64;
    if base_va != black_box(addr_of!(PGTBL)) as usize as u64 {
        return Err("table placement mismatch");
    }
    let base = base_va - KERNEL_BASE;
    // Safety: PGTBL is private to this module, page aligned, single CPU; the transitional map is still live.
    pagetable::build(unsafe { &mut (*addr_of_mut!(PGTBL)).0 }, base, &layout)?;
    // Safety: descriptors hold physical addresses; the direct map (KERNEL_BASE + pa) reaches the table pages.
    pagetable::verify(|pa| unsafe { read_volatile((KERNEL_BASE + pa) as *const u64) }, base, &layout, physical(addr_of!(empty_ttbr0)))?;
    // Negative control: the verified tables are never installed, the transitional regime stays.
    if cfg!(feature = "missing-mmu-enable") {
        return Ok(());
    }
    // Safety: tables complete and verified; every kernel VA keeps its translation across the switch.
    unsafe { install(base, tcr) };
    Ok(())
}

/// # Safety
/// `root` must be the verified physical address of the final L1 table, `tcr` consistent with it, and the
/// transitional boot map (TTBR0 identity, TTBR1 blocks) still live.
unsafe fn install(root: u64, tcr: u64) {
    // Assumption (do not break): between `msr ttbr1_el1` and the `tlbi` in `ttbr1_switch`, no instruction accesses a
    // high address, so the 1 GiB blocks being replaced by 4 KiB/2 MiB mappings never coexist in the TLB with the new ones
    // (no break-before-make hazard). A real-hardware profile (HVF, lot 5.3) is the first test of this.
    // 1. TTBR1 is replaced from the physical boot page, running through TTBR0, so the switch never executes
    //    out of the table being replaced (no break-before-make hazard on the table that maps the running code).
    // Safety: see the function contract; the callee only touches TTBR1, the TLB and DAIF.
    unsafe { TTBR1_SWITCH(root) };
    // Safety (everything below): EL1 system registers; the code and stack keep their high translations.
    unsafe {
        // 2. WXN now: the transitional RWX blocks stop being executable; the code runs from the final W^X pages.
        asm!("mrs {t}, SCTLR_EL1", "orr {t}, {t}, {wxn}", "msr SCTLR_EL1, {t}", "isb",
             t = out(reg) _, wxn = in(reg) 1u64 << 19, options(nostack));
        // 3. TTBR0 becomes the empty page (user space installs its own root per process; walks stay enabled, EPD0 = 0,
        //    so a kernel access to a low address walks the zero table and faults at level 1).
        // The negative control keeps the transitional TTBR0 and its identity table.
        let retire = !cfg!(feature = "missing-ttbr0-disable");
        asm!("msr TCR_EL1, {tcr}", "isb", tcr = in(reg) tcr, options(nostack));
        if retire {
            asm!("msr TTBR0_EL1, {empty}", "isb", empty = in(reg) physical(addr_of!(empty_ttbr0)), options(nostack));
        }
        asm!("tlbi vmalle1", "dsb ish", "isb", options(nostack));
    }
}

/// The live final L1 table (the first of the seven table pages); the VMM links its window from entry 4.
pub fn root_table() -> *mut u64 {
    // Taking the address of the private table array creates no reference.
    addr_of_mut!(PGTBL) as *mut u64
}

/// Stage-1 read translation of `va` by the hardware (`AT S1E1R`): `Ok(physical address)` or `Err(fault status)`
/// (`PAR_EL1.FST`, 6 bits). Used by the self-tests to inspect the regime without taking a fault.
pub fn at_read(va: u64) -> Result<u64, u64> {
    let par: u64;
    // Safety: address translation instruction at EL1; it only reads the tables and writes PAR_EL1.
    unsafe { asm!("at s1e1r, {va}", "isb", "mrs {par}, PAR_EL1", va = in(reg) va, par = out(reg) par, options(nostack)) };
    if par & 1 == 0 { Ok(par & 0x0000_ffff_ffff_f000 | (va & 0xfff)) } else { Err((par >> 1) & 0x3f) }
}

/// Physical address of the final L1 table and of the empty TTBR0 page, and the virtual address of the vectors.
pub fn expected_registers() -> (u64, u64, u64) {
    (physical(addr_of!(__pgtbl_start)), physical(addr_of!(empty_ttbr0)), addr_of!(__vectors) as usize as u64)
}
