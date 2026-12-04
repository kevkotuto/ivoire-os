//! Page-table construction and an independent software walker.
//!
//! Pure code: no registers, no `unsafe`, `core` only, so it can be exercised on the
//! host (`rustc --test`). The builder turns a list of intended regions into
//! descriptor bits; the walker decodes the bits back with its own field extraction,
//! so a bit-position mistake in one is not silently mirrored in the other.

pub const PAGE_SIZE: u64 = 4096;
pub const ENTRIES: usize = 512;
pub const TABLE_COUNT: usize = 7;
pub type Table = [u64; ENTRIES];

const L1: usize = 0;
const L2_DEV: usize = 1;
const L2_RAM: usize = 2;
const L3_UART: usize = 3;
const L3_GIC: usize = 4;
const L3_IMG: usize = 5;
/// Second level-3 table of the image window (the window is two 2 MiB regions).
const L3_IMG2: usize = 6;

pub const RAM_BASE: u64 = 0x4000_0000;
pub const RAM_END: u64 = if cfg!(feature = "desktop") { 0x6000_0000 } else { 0x4800_0000 };

/// Bound the direct map to complete 2 MiB blocks of firmware-declared RAM.
pub fn mapped_ram_end(base: u64, size: u64) -> Option<u64> {
    if base != RAM_BASE { return None; }
    let end = base.checked_add(size)?.min(RAM_END) & !((1 << 21) - 1);
    (end >= IMAGE_WINDOW_END).then_some(end)
}
/// The first 512 KiB of RAM hold the QEMU DTB and stay unmapped.
pub const RESERVED_END: u64 = 0x4008_0000;
/// The image, BSS, tables and stack must fit below this 4 MiB boundary (two level-3 tables).
pub const IMAGE_WINDOW_END: u64 = 0x4040_0000;
pub const UART_PAGE: u64 = 0x0900_0000;
/// GICv2 distributor and CPU interface of the pinned QEMU `virt` preset, one page each.
pub const GICD_PAGE: u64 = 0x0800_0000;
pub const GICC_PAGE: u64 = 0x0801_0000;
/// Addresses are 39 bits wide (T0SZ = T1SZ = 25): translation starts at level 1.
pub const VA_LIMIT: u64 = 1 << 39;
/// Higher-half kernel: virtual address = `KERNEL_BASE` + physical address. Its low 39 bits are zero, so the
/// table indices of a high address equal those of the physical address and one set of tables serves both views.
pub const KERNEL_BASE: u64 = 0xFFFF_FF80_0000_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Perm {
    Unmapped,
    /// Read + execute at EL1, never writable.
    Rx,
    /// Read only, never executable.
    Ro,
    /// Read + write, never executable.
    Rw,
    /// Read + write with PXN cleared: only SCTLR_EL1.WXN can stop execution here.
    RwProbe,
    /// Device-nGnRnE read + write, never executable.
    Device,
    /// User (EL0) pages: `nG` (ASID-tagged), never executable by the kernel (`PXN`). `UserRw` is writable at EL0 and
    /// EL1 but never executable; `UserRo` and `UserRx` are read-only, `UserRx` is the only one executable at EL0.
    UserRo,
    UserRx,
    UserRw,
}

#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub start: u64,
    pub end: u64,
    pub perm: Perm,
}

pub const MAX_REGIONS: usize = 5;
/// Pages deliberately left unmapped inside the image window (stack guards).
pub const MAX_GUARDS: usize = 4;

#[derive(Clone, Copy, Debug)]
pub struct Layout {
    regions: [Region; MAX_REGIONS],
    count: usize,
    guards: [u64; MAX_GUARDS],
    guard_count: usize,
    /// End of the read-only DTB pages at the start of RAM (`RAM_BASE` = no DTB mapped).
    dtb_end: u64,
    pub ram_end: u64,
}

impl Layout {
    /// `probe` is the page-aligned WXN probe page, `rodata_writable` is the negative-witness variant,
    /// `guards` are page-aligned pages inside the image window that must stay unmapped.
    pub fn new(
        text_start: u64,
        text_end: u64,
        rodata_end: u64,
        probe: Option<u64>,
        rodata_writable: bool,
        guards: &[u64],
        dtb_end: u64,
    ) -> Result<Layout, &'static str> {
        let aligned = |value: u64| value % PAGE_SIZE == 0;
        if !aligned(dtb_end) || dtb_end < RAM_BASE || dtb_end > RESERVED_END {
            return Err("DTB region misplaced");
        }
        if !(aligned(text_start) && aligned(text_end) && aligned(rodata_end)) {
            return Err("layout bounds not page aligned");
        }
        if text_start != RESERVED_END || !(text_start < text_end && text_end <= rodata_end && rodata_end <= IMAGE_WINDOW_END) {
            return Err("layout bounds out of order or outside the image window");
        }
        let empty = Region { start: 0, end: 0, perm: Perm::Unmapped };
        let mut layout = Layout { regions: [empty; MAX_REGIONS], count: 0, guards: [0; MAX_GUARDS], guard_count: 0, dtb_end, ram_end: RAM_END };
        if guards.len() > MAX_GUARDS {
            return Err("too many guard pages");
        }
        for &guard in guards {
            if !aligned(guard) || guard < rodata_end || guard + PAGE_SIZE > IMAGE_WINDOW_END || Some(guard) == probe {
                return Err("guard page misplaced");
            }
            layout.guards[layout.guard_count] = guard;
            layout.guard_count += 1;
        }
        layout.push(text_start, text_end, Perm::Rx);
        layout.push(text_end, rodata_end, if rodata_writable { Perm::Rw } else { Perm::Ro });
        match probe {
            Some(page) => {
                if !aligned(page) || page < rodata_end || page + PAGE_SIZE > IMAGE_WINDOW_END {
                    return Err("probe page misplaced");
                }
                layout.push(rodata_end, page, Perm::Rw);
                layout.push(page, page + PAGE_SIZE, Perm::RwProbe);
                layout.push(page + PAGE_SIZE, IMAGE_WINDOW_END, Perm::Rw);
            }
            None => layout.push(rodata_end, IMAGE_WINDOW_END, Perm::Rw),
        }
        Ok(layout)
    }

    fn push(&mut self, start: u64, end: u64, perm: Perm) {
        if start < end {
            self.regions[self.count] = Region { start, end, perm };
            self.count += 1;
        }
    }

    pub fn regions(&self) -> &[Region] {
        &self.regions[..self.count]
    }

    /// The intended permission of the page containing `address`.
    pub fn expected(&self, address: u64) -> Perm {
        let page = address & !(PAGE_SIZE - 1);
        if page == UART_PAGE || page == GICD_PAGE || page == GICC_PAGE {
            return Perm::Device;
        }
        if self.guards[..self.guard_count].contains(&page) {
            return Perm::Unmapped;
        }
        if (RAM_BASE..self.dtb_end).contains(&page) {
            return Perm::Ro;
        }
        if (RESERVED_END..IMAGE_WINDOW_END).contains(&page) {
            return self.regions().iter().find(|r| r.start <= page && page < r.end).map_or(Perm::Unmapped, |r| r.perm);
        }
        if (IMAGE_WINDOW_END..self.ram_end).contains(&page) {
            return Perm::Rw;
        }
        Perm::Unmapped
    }
}

// Descriptor fields (ARM DDI 0487, stage 1, 4 KiB granule, lower attributes).
const TYPE_BLOCK: u64 = 0b01;
const TYPE_TABLE_OR_PAGE: u64 = 0b11;
const ATTR_INDEX_SHIFT: u32 = 2;
const AP_SHIFT: u32 = 6;
const SH_SHIFT: u32 = 8;
const AF: u64 = 1 << 10;
const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;
const AP_RW_EL1: u64 = 0b00;
const AP_RO_EL1: u64 = 0b10;
/// EL1 and EL0 read/write, and EL1 and EL0 read-only.
const AP_RW_ALL: u64 = 0b01;
const AP_RO_ALL: u64 = 0b11;
/// Non-global: the entry is tagged with the process ASID.
const NG: u64 = 1 << 11;
const SH_NONE: u64 = 0b00;
const SH_INNER: u64 = 0b11;
const ATTR_DEVICE: u64 = 0;
const ATTR_NORMAL: u64 = 1;
const ADDRESS_MASK: u64 = 0x0000_ffff_ffff_f000;

/// Attribute bits (no output address, no type) for a permission. `Unmapped` has none.
fn attributes(perm: Perm) -> u64 {
    let user = matches!(perm, Perm::UserRo | Perm::UserRx | Perm::UserRw);
    let (attr, ap, sh, xn) = match perm {
        Perm::UserRo => (ATTR_NORMAL, AP_RO_ALL, SH_INNER, PXN | UXN),
        Perm::UserRx => (ATTR_NORMAL, AP_RO_ALL, SH_INNER, PXN),
        Perm::UserRw => (ATTR_NORMAL, AP_RW_ALL, SH_INNER, PXN | UXN),
        Perm::Rx => (ATTR_NORMAL, AP_RO_EL1, SH_INNER, UXN),
        Perm::Ro => (ATTR_NORMAL, AP_RO_EL1, SH_INNER, PXN | UXN),
        Perm::Rw => (ATTR_NORMAL, AP_RW_EL1, SH_INNER, PXN | UXN),
        Perm::RwProbe => (ATTR_NORMAL, AP_RW_EL1, SH_INNER, UXN),
        Perm::Device => (ATTR_DEVICE, AP_RW_EL1, SH_NONE, PXN | UXN),
        Perm::Unmapped => return 0,
    };
    (attr << ATTR_INDEX_SHIFT) | (ap << AP_SHIFT) | (sh << SH_SHIFT) | AF | xn | if user { NG } else { 0 }
}

pub fn page_descriptor(pa: u64, perm: Perm) -> u64 {
    if perm == Perm::Unmapped { 0 } else { pa | attributes(perm) | TYPE_TABLE_OR_PAGE }
}

fn block_descriptor(pa: u64, perm: Perm) -> u64 {
    if perm == Perm::Unmapped { 0 } else { pa | attributes(perm) | TYPE_BLOCK }
}

/// Table descriptors keep APTable/UXNTable/PXNTable at zero: they must not restrict lower levels.
pub fn table_descriptor(address: u64) -> u64 {
    address | TYPE_TABLE_OR_PAGE
}

/// Every descriptor store goes through here. `black_box` stops LLVM from recognising runs of
/// identical stores as `memset`/`memcpy` calls: the builder runs with the MMU off (Device memory),
/// where a library routine using `dc zva` or unaligned accesses could fault on real hardware.
#[inline(always)]
fn put(slot: &mut u64, value: u64) {
    *slot = core::hint::black_box(value);
}

/// Fill `tables` (physically located at `base`, which must be page aligned).
pub fn build(tables: &mut [Table; TABLE_COUNT], base: u64, layout: &Layout) -> Result<(), &'static str> {
    if base % PAGE_SIZE != 0 {
        return Err("table base not page aligned");
    }
    for table in tables.iter_mut() {
        for entry in table.iter_mut() {
            put(entry, 0);
        }
    }
    let table_at = |index: usize| base + index as u64 * PAGE_SIZE;
    put(&mut tables[L1][0], table_descriptor(table_at(L2_DEV)));
    put(&mut tables[L1][(RAM_BASE >> 30) as usize & 511], table_descriptor(table_at(L2_RAM)));
    put(&mut tables[L2_DEV][(UART_PAGE >> 21) as usize & 511], table_descriptor(table_at(L3_UART)));
    put(&mut tables[L3_UART][(UART_PAGE >> 12) as usize & 511], page_descriptor(UART_PAGE, Perm::Device));
    put(&mut tables[L2_DEV][(GICD_PAGE >> 21) as usize & 511], table_descriptor(table_at(L3_GIC)));
    put(&mut tables[L3_GIC][(GICD_PAGE >> 12) as usize & 511], page_descriptor(GICD_PAGE, Perm::Device));
    put(&mut tables[L3_GIC][(GICC_PAGE >> 12) as usize & 511], page_descriptor(GICC_PAGE, Perm::Device));
    put(&mut tables[L2_RAM][0], table_descriptor(table_at(L3_IMG)));
    put(&mut tables[L2_RAM][1], table_descriptor(table_at(L3_IMG2)));
    let blocks = (layout.ram_end - RAM_BASE) >> 21;
    for index in 2..blocks {
        put(&mut tables[L2_RAM][index as usize], block_descriptor(RAM_BASE + (index << 21), Perm::Rw));
    }
    for page in 0..2 * ENTRIES as u64 {
        let pa = RAM_BASE + page * PAGE_SIZE;
        let (table, slot) = if page < ENTRIES as u64 { (L3_IMG, page) } else { (L3_IMG2, page - ENTRIES as u64) };
        put(&mut tables[table][slot as usize], page_descriptor(pa, layout.expected(pa)));
    }
    Ok(())
}

/// Result of a software translation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Walk {
    Mapped { pa: u64, perm: Perm, level: u8 },
    /// Translation fault at this level (the DFSC/IFSC value is `0x04 | level`).
    Fault { level: u8 },
    /// A valid descriptor that this kernel never produces: reject it.
    Malformed(&'static str),
}

fn decode(descriptor: u64, level: u8, va: u64) -> Walk {
    let attr = (descriptor >> 2) & 0b111;
    let ap = (descriptor >> 6) & 0b11;
    let sh = (descriptor >> 8) & 0b11;
    let access = (descriptor >> 10) & 1;
    let pxn = (descriptor >> 53) & 1;
    let uxn = (descriptor >> 54) & 1;
    let ng = (descriptor >> 11) & 1;
    // NS (5), bits 48..52 (RES0 / DBM / contiguous / GP), software bits 55..58. nG is decoded: kernel pages are
    // global (nG = 0), user pages must be non-global (nG = 1).
    let ns_or_reserved = descriptor & ((1 << 5) | (0x1f << 48) | (0b1111 << 55));
    let width = if level == 3 { 12 } else { 21 };
    let pa = (descriptor & ADDRESS_MASK & !((1u64 << width) - 1)) | (va & ((1u64 << width) - 1));
    if access == 0 {
        return Walk::Malformed("access flag clear");
    }
    if ns_or_reserved != 0 {
        return Walk::Malformed("unexpected NS/nG/contiguous/software/upper bits");
    }
    if level == 2 && descriptor & 0x1f_f000 != 0 {
        return Walk::Malformed("block descriptor has nonzero address bits below its alignment");
    }
    let perm = match (attr, ap, sh, pxn, uxn, ng) {
        (1, 0b10, 0b11, 0, 1, 0) => Perm::Rx,
        (1, 0b10, 0b11, 1, 1, 0) => Perm::Ro,
        (1, 0b00, 0b11, 1, 1, 0) => Perm::Rw,
        (1, 0b00, 0b11, 0, 1, 0) => Perm::RwProbe,
        (0, 0b00, 0b00, 1, 1, 0) => Perm::Device,
        (1, 0b11, 0b11, 1, 1, 1) => Perm::UserRo,
        (1, 0b11, 0b11, 1, 0, 1) => Perm::UserRx,
        (1, 0b01, 0b11, 1, 1, 1) => Perm::UserRw,
        _ => return Walk::Malformed("attribute combination never produced by this kernel"),
    };
    Walk::Mapped { pa, perm, level }
}

/// Translate `va` by reading descriptors through `read(physical address)`.
/// Which translation tables are live: `ttbr0` is `None` once TTBR0 walks are disabled (`TCR_EL1.EPD0 = 1`).
#[derive(Clone, Copy, Debug)]
pub struct Regime {
    pub ttbr0: Option<u64>,
    pub ttbr1: u64,
}

/// Full translation of a 64-bit virtual address: bits 63:39 all ones select TTBR1, all zeros select TTBR0
/// (when enabled), anything else is a level-0 translation fault.
pub fn translate<F: Fn(u64) -> u64>(read: F, regime: &Regime, va: u64) -> Walk {
    const TOP: u64 = (1 << 25) - 1;
    match va >> 39 {
        TOP => walk(read, regime.ttbr1, va & (VA_LIMIT - 1)),
        0 => match regime.ttbr0 {
            Some(root) => walk(read, root, va),
            None => Walk::Fault { level: 0 },
        },
        _ => Walk::Fault { level: 0 },
    }
}

/// Table pointers must stay inside the `TABLE_COUNT` pages that start at `root`.
pub fn walk<F: Fn(u64) -> u64>(read: F, root: u64, va: u64) -> Walk {
    walk_impl(read, root, va, true)
}

/// Same decoding for tables that live anywhere (page tables created at run time by the VMM).
pub fn walk_dynamic<F: Fn(u64) -> u64>(read: F, root: u64, va: u64) -> Walk {
    walk_impl(read, root, va, false)
}

fn walk_impl<F: Fn(u64) -> u64>(read: F, root: u64, va: u64, bounded: bool) -> Walk {
    if va >= VA_LIMIT {
        return Walk::Fault { level: 0 };
    }
    let mut table = root;
    for level in 1..=3u8 {
        let shift = 39 - 9 * level as u32;
        let index = (va >> shift) & 511;
        let descriptor = read(table + index * 8);
        match (descriptor & 0b11, level) {
            (0b00, _) | (0b10, _) => return Walk::Fault { level },
            (0b01, 3) => return Walk::Fault { level },
            (0b01, 1) => return Walk::Malformed("level 1 block never produced by this kernel"),
            (0b01, _) => return decode(descriptor, level, va),
            (_, 3) => return decode(descriptor, 3, va),
            _ => {
                if descriptor >> 59 != 0 {
                    return Walk::Malformed("table descriptor restricts lower levels");
                }
                table = descriptor & ADDRESS_MASK;
                if bounded && (table < root || table >= root + TABLE_COUNT as u64 * PAGE_SIZE) {
                    return Walk::Malformed("table pointer outside the page-table area");
                }
            }
        }
    }
    Walk::Malformed("unreachable walk state")
}

/// Check every RAM page, the device pages and a fixed set of unmapped probes, all through their **high** virtual
/// address with only TTBR1 live (the final regime), and that the same addresses in the low half fault.
pub fn verify<F: Fn(u64) -> u64>(read: F, root: u64, layout: &Layout, empty_root: u64) -> Result<(), &'static str> {
    // TTBR0 stays live for user space and points at an all-zero table while kernel threads run: its reads never reach
    // the caller's closure (the page is not part of the final tables).
    let read = |pa: u64| if (empty_root..empty_root + PAGE_SIZE).contains(&pa) { 0 } else { read(pa) };
    let regime = Regime { ttbr0: Some(empty_root), ttbr1: root };
    let high = |pa: u64| translate(&read, &regime, KERNEL_BASE + pa);
    let mut page = RAM_BASE;
    while page < layout.ram_end {
        match (high(page), layout.expected(page)) {
            (Walk::Fault { .. }, Perm::Unmapped) => {}
            (Walk::Mapped { pa, perm, .. }, expected) if pa == page && perm == expected && expected != Perm::Unmapped => {}
            _ => return Err("RAM page does not translate as intended"),
        }
        // The identity (low) alias must be gone: TTBR0 is the empty table, so a level-1 translation fault.
        if translate(&read, &regime, page) != (Walk::Fault { level: 1 }) {
            return Err("low-half alias of a RAM page still translates");
        }
        page += PAGE_SIZE;
    }
    for device in [UART_PAGE, GICD_PAGE, GICC_PAGE] {
        match high(device) {
            Walk::Mapped { pa, perm: Perm::Device, level: 3 } if pa == device => {}
            _ => return Err("device page not mapped as Device"),
        }
    }
    for unmapped in [UART_PAGE - PAGE_SIZE, UART_PAGE + PAGE_SIZE, GICD_PAGE + PAGE_SIZE, GICC_PAGE - PAGE_SIZE,
                     GICC_PAGE + PAGE_SIZE, layout.ram_end, 0x4000_0000 + 0x7f000] {
        if !matches!(high(unmapped), Walk::Fault { .. }) {
            return Err("address expected unmapped is mapped");
        }
    }
    // Non-canonical addresses and the end of the 39-bit window never translate.
    for address in [KERNEL_BASE - PAGE_SIZE, 0xFFFF_0000_0000_0000, 1 << 63, u64::MAX >> 1, 1 << 39] {
        if translate(&read, &regime, address) != (Walk::Fault { level: 0 }) {
            return Err("non-canonical address does not fault at level 0");
        }
    }
    // The fault levels the test scenarios depend on (holes inside the TTBR1 tables).
    if high(0) != (Walk::Fault { level: 2 }) {
        return Err("KERNEL_BASE + 0 must fault at level 2");
    }
    if high(0x8000_0000) != (Walk::Fault { level: 1 }) {
        return Err("KERNEL_BASE + 0x80000000 must fault at level 1");
    }
    if translate(&read, &regime, 0) != (Walk::Fault { level: 1 }) {
        return Err("the null page must fault at level 1 (TTBR0 holds the empty table)");
    }
    Ok(())
}

/// Final `TCR_EL1`: 39-bit TTBR1 (kernel) and TTBR0 (user) with 4 KiB granule and WB/WA inner-shareable walks. `parange` is
/// `ID_AA64MMFR0_EL1.PARange`, capped at 5 (48 bits) exactly like `boot.S` does; 52-bit CPUs are used as 48-bit.
/// `A1 = 0`: the ASID comes from TTBR0.
pub fn tcr(parange: u64) -> Option<u64> {
    let parange = parange.min(5);
    let (t0sz, t1sz) = (25, 25);
    let (irgn, orgn, sh) = (0b01, 0b01, 0b11);
    let (tg0, tg1) = (0b00, 0b10);
    // EPD0 = 0: TTBR0 walks stay enabled for user space; kernel threads run with TTBR0 on an empty table.
    Some(t0sz | irgn << 8 | orgn << 10 | sh << 12 | tg0 << 14 | t1sz << 16
        | irgn << 24 | orgn << 26 | sh << 28 | tg1 << 30 | parange << 32)
}

pub const MAIR: u64 = 0xff00;

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x4010_0000;
    /// The all-zero TTBR0 table: outside the seven final table pages.
    const EMPTY: u64 = 0x4012_0000;
    const GUARDS: [u64; 2] = [0x4008_e000, 0x4009_2000];
    /// 8 KiB of DTB (the QEMU virt blob is 7785 bytes).
    const DTB_END: u64 = 0x4000_2000;

    fn layout() -> Layout {
        Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, None, false, &GUARDS, DTB_END).unwrap()
    }

    fn build_tables(layout: &Layout) -> Vec<Table> {
        let mut tables = [[0u64; ENTRIES]; TABLE_COUNT];
        build(&mut tables, BASE, layout).unwrap();
        tables.to_vec()
    }

    fn reader(tables: &[Table]) -> impl Fn(u64) -> u64 + '_ {
        move |address| {
            let offset = address - BASE;
            tables[(offset / PAGE_SIZE) as usize][((offset % PAGE_SIZE) / 8) as usize]
        }
    }

    #[test]
    fn firmware_ram_boundary_limits_both_translation_views() {
        assert_eq!(mapped_ram_end(RAM_BASE, 128 << 20), Some(0x4800_0000));
        assert_eq!(mapped_ram_end(RAM_BASE, 512 << 20), Some(RAM_END));
        assert_eq!(mapped_ram_end(RAM_BASE, u64::MAX), None);
        assert_eq!(mapped_ram_end(RAM_BASE, 3 << 20), None);
        let mut layout = layout();
        for size in [128, 512] {
            layout.ram_end = mapped_ram_end(RAM_BASE, size << 20).unwrap();
            let tables = build_tables(&layout);
            let regime = Regime { ttbr0: None, ttbr1: BASE };
            let read = reader(&tables);
            let last = layout.ram_end - PAGE_SIZE;
            assert_eq!(translate(&read, &regime, KERNEL_BASE + last), Walk::Mapped { pa: last, perm: Perm::Rw, level: 2 });
            assert!(matches!(translate(&read, &regime, KERNEL_BASE + layout.ram_end), Walk::Fault {..}));
            assert!(matches!(translate(&read, &regime, last), Walk::Fault {..}));
        }
    }

    #[test]
    fn builds_and_verifies_every_layout() {
        for layout in [
            layout(),
            Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, Some(0x4009_0000), false, &GUARDS, DTB_END).unwrap(),
            Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, None, true, &GUARDS, DTB_END).unwrap(),
        ] {
            let tables = build_tables(&layout);
            verify(reader(&tables), BASE, &layout, EMPTY).unwrap();
        }
    }

    #[test]
    fn permissions_follow_the_regions() {
        let layout = layout();
        let tables = build_tables(&layout);
        let read = reader(&tables);
        for (address, perm) in [
            (0x4008_0000, Perm::Rx), (0x4008_4fff, Perm::Rx), (0x4008_5000, Perm::Ro),
            (0x4008_6000, Perm::Rw), (0x401f_f000, Perm::Rw), (0x4020_0000, Perm::Rw), (0x47ff_f000, Perm::Rw),
            (UART_PAGE, Perm::Device),
        ] {
            match walk(&read, BASE, address) {
                Walk::Mapped { pa, perm: found, .. } => assert!(pa == address && found == perm, "{address:#x}"),
                other => panic!("{address:#x}: {other:?}"),
            }
        }
        assert_eq!(walk(&read, BASE, 0x4007_f000), Walk::Fault { level: 3 });
        assert_eq!(walk(&read, BASE, 0), Walk::Fault { level: 2 });
        assert_eq!(walk(&read, BASE, 0x8000_0000), Walk::Fault { level: 1 });
        assert_eq!(walk(&read, BASE, VA_LIMIT), Walk::Fault { level: 0 });
    }

    #[test]
    fn dtb_pages_are_read_only_and_the_rest_of_the_zone_stays_unmapped() {
        let layout = layout();
        let tables = build_tables(&layout);
        let read = reader(&tables);
        for page in [RAM_BASE, RAM_BASE + PAGE_SIZE] {
            assert!(matches!(walk(&read, BASE, page), Walk::Mapped { perm: Perm::Ro, level: 3, .. }), "{page:#x}");
        }
        for page in [DTB_END, DTB_END + PAGE_SIZE, RESERVED_END - PAGE_SIZE] {
            assert_eq!(walk(&read, BASE, page), Walk::Fault { level: 3 }, "{page:#x}");
        }
        // No DTB mapped, and every invalid placement refused.
        let none = Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, None, false, &GUARDS, RAM_BASE).unwrap();
        assert_eq!(none.expected(RAM_BASE), Perm::Unmapped);
        for bad in [RAM_BASE - PAGE_SIZE, RAM_BASE + 8, RESERVED_END + PAGE_SIZE] {
            assert!(Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, None, false, &GUARDS, bad).is_err(), "{bad:#x}");
        }
        let mut broken = build_tables(&layout);
        broken[L3_IMG][0] = (broken[L3_IMG][0] & !(0b11 << 6)) | 1 << 53 | 1 << 54; // RW instead of RO
        assert!(verify(reader(&broken), BASE, &layout, EMPTY).is_err());
    }

    #[test]
    fn guards_and_gic_pages_follow_the_layout() {
        let layout = layout();
        let tables = build_tables(&layout);
        let read = reader(&tables);
        for guard in GUARDS {
            assert_eq!(walk(&read, BASE, guard), Walk::Fault { level: 3 }, "{guard:#x}");
            assert!(matches!(walk(&read, BASE, guard - PAGE_SIZE), Walk::Mapped { perm: Perm::Rw, .. }));
            assert!(matches!(walk(&read, BASE, guard + PAGE_SIZE), Walk::Mapped { perm: Perm::Rw, .. }));
        }
        for device in [GICD_PAGE, GICC_PAGE] {
            assert!(matches!(walk(&read, BASE, device), Walk::Mapped { perm: Perm::Device, level: 3, .. }));
        }
        assert_eq!(walk(&read, BASE, GICC_PAGE + PAGE_SIZE), Walk::Fault { level: 3 });
        assert!(Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, None, false, &[0x4008_5000], RAM_BASE).is_err()); // below rodata_end
        assert!(Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, None, false, &[0x4008_e001], RAM_BASE).is_err());
        assert!(Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, Some(0x4008_e000), false, &[0x4008_e000], RAM_BASE).is_err());
        let mut broken = build_tables(&layout);
        broken[L3_IMG][0x8e] = broken[L3_IMG][0x8f]; // a guard page becomes a mapped page
        assert!(verify(reader(&broken), BASE, &layout, EMPTY).is_err());
    }

    #[test]
    fn probe_and_witness_variants_differ_only_where_intended() {
        let probe = Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, Some(0x4009_0000), false, &GUARDS, DTB_END).unwrap();
        assert_eq!(probe.expected(0x4009_0000), Perm::RwProbe);
        assert_eq!(probe.expected(0x4009_1000), Perm::Rw);
        let witness = Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, None, true, &GUARDS, DTB_END).unwrap();
        assert_eq!(witness.expected(0x4008_5000), Perm::Rw);
        assert_eq!(witness.expected(0x4008_0000), Perm::Rx);
    }

    #[test]
    fn corrupted_tables_are_rejected() {
        let layout = layout();
        let cases: [(usize, usize, u64); 7] = [
            (L3_IMG, 0x85, 1 << 10),          // 0x85 is the .rodata page: access flag cleared
            (L3_IMG, 0x80, 1 << 7),           // text page: AP[2] cleared, so RO+X becomes RW+X
            (L3_IMG, 0x86, 1 << 53),          // first data page loses PXN
            (L1, 1, 1 << 63),                 // NSTable set on a table descriptor
            (L2_RAM, 5, 1 << 7),              // 2 MiB block permission changed
            (L3_UART, 0, 1 << 2),             // UART page attribute index changes
            (L3_GIC, 16, 1 << 6),             // GICC page becomes read-only
        ];
        for (table, index, toggle) in cases {
            let mut tables = build_tables(&layout);
            tables[table][index] ^= toggle;
            assert!(verify(reader(&tables), BASE, &layout, EMPTY).is_err(), "case {table}/{index}");
        }
        let mut tables = build_tables(&layout);
        tables[L3_IMG][0x82] = 0;
        assert!(verify(reader(&tables), BASE, &layout, EMPTY).is_err(), "text page unmapped");
        // RES0 and alignment bits, and a table pointer leaving the table area.
        for (table, index, toggle) in [(L3_IMG, 0x88usize, 1u64 << 51), (L3_IMG, 0x88, 1 << 48), (L2_RAM, 5, 1 << 12),
                                       (L3_IMG, 0x88, 1 << 52), (L3_IMG, 0x88, 1 << 55), (L3_IMG, 0x88, 1 << 11)] {
            let mut tables = build_tables(&layout);
            tables[table][index] ^= toggle;
            assert!(verify(reader(&tables), BASE, &layout, EMPTY).is_err(), "reserved bit {table}/{index}/{toggle:#x}");
        }
        let mut tables = build_tables(&layout);
        tables[L1][1] = BASE + (TABLE_COUNT as u64) * PAGE_SIZE | 3;
        let read = |address: u64| if address >= BASE + TABLE_COUNT as u64 * PAGE_SIZE { 0 } else { reader(&tables)(address) };
        assert_eq!(walk(read, BASE, RAM_BASE), Walk::Malformed("table pointer outside the page-table area"));
    }

    #[test]
    fn rejects_bad_layouts_and_bases() {
        assert!(Layout::new(0x4008_0000, 0x4008_5001, 0x4008_6000, None, false, &[], RAM_BASE).is_err());
        assert!(Layout::new(0x4008_1000, 0x4008_5000, 0x4008_6000, None, false, &[], RAM_BASE).is_err());
        assert!(Layout::new(0x4008_0000, 0x4008_5000, 0x4040_1000, None, false, &[], RAM_BASE).is_err());
        assert!(Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, Some(0x4008_0000), false, &[], RAM_BASE).is_err());
        let mut tables = [[0u64; ENTRIES]; TABLE_COUNT];
        assert!(build(&mut tables, BASE + 8, &layout()).is_err());
    }

    #[test]
    fn tcr_matches_the_documented_fields() {
        let value = tcr(2).unwrap();
        assert_eq!(value & 0x3f, 25);
        assert_eq!((value >> 7) & 1, 0, "EPD0 clear: TTBR0 walks stay enabled for user space");
        assert_eq!((value >> 8) & 0xf, 0b0101, "IRGN0/ORGN0");
        assert_eq!((value >> 12) & 0b11, 0b11, "SH0");
        assert_eq!((value >> 14) & 0b11, 0b00, "TG0 = 4 KiB");
        assert_eq!((value >> 16) & 0x3f, 25, "T1SZ");
        assert_eq!((value >> 22) & 1, 0, "A1");
        assert_eq!((value >> 23) & 1, 0, "EPD1");
        assert_eq!((value >> 24) & 0xf, 0b0101, "IRGN1/ORGN1");
        assert_eq!((value >> 28) & 0b11, 0b11, "SH1");
        assert_eq!((value >> 30) & 0b11, 0b10, "TG1 = 4 KiB (encoding differs from TG0)");
        assert_eq!((value >> 32) & 0b111, 2, "IPS");
        assert_eq!(value, 0x2_b519_3519, "both halves walk: EPD0 and EPD1 are clear");
        assert_eq!(tcr(6), tcr(5), "PARange above 5 is capped, as boot.S does");
        assert_eq!(tcr(15), tcr(5));
    }

    /// A hand-built three-level user table: one page of each user permission.
    fn user_tables() -> (Vec<Table>, [u64; 3]) {
        let mut tables = vec![[0u64; ENTRIES]; 3];
        let at = |i: u64| BASE + i * PAGE_SIZE;
        tables[0][0] = table_descriptor(at(1));
        tables[1][0] = table_descriptor(at(2));
        let frames = [0x4100_0000u64, 0x4100_1000, 0x4100_2000];
        tables[2][1] = page_descriptor(frames[0], Perm::UserRw);
        tables[2][2] = page_descriptor(frames[1], Perm::UserRo);
        tables[2][3] = page_descriptor(frames[2], Perm::UserRx);
        (tables, frames)
    }

    #[test]
    fn user_permissions_encode_and_decode_exactly() {
        // Bit-level expectations, written out independently of the encoder.
        let rw = page_descriptor(0x4100_0000, Perm::UserRw);
        let ro = page_descriptor(0x4100_1000, Perm::UserRo);
        let rx = page_descriptor(0x4100_2000, Perm::UserRx);
        for (descriptor, ap, uxn) in [(rw, 0b01u64, 1u64), (ro, 0b11, 1), (rx, 0b11, 0)] {
            assert_eq!((descriptor >> 6) & 0b11, ap, "AP[2:1]");
            assert_eq!((descriptor >> 53) & 1, 1, "PXN: the kernel never executes a user page");
            assert_eq!((descriptor >> 54) & 1, uxn, "UXN");
            assert_eq!((descriptor >> 11) & 1, 1, "nG: user pages are ASID-tagged");
            assert_eq!((descriptor >> 10) & 1, 1, "AF");
            assert_eq!(descriptor & 0b11, 0b11);
        }
        let (tables, frames) = user_tables();
        let read = |pa: u64| tables[((pa - BASE) / PAGE_SIZE) as usize][((pa % PAGE_SIZE) / 8) as usize];
        for (page, perm, frame) in [(1u64, Perm::UserRw, frames[0]), (2, Perm::UserRo, frames[1]), (3, Perm::UserRx, frames[2])] {
            assert_eq!(walk_dynamic(&read, BASE, page * PAGE_SIZE + 0x123), Walk::Mapped { pa: frame + 0x123, perm, level: 3 });
        }
        assert_eq!(walk_dynamic(&read, BASE, 4 * PAGE_SIZE), Walk::Fault { level: 3 });
        assert_eq!(walk_dynamic(&read, BASE, 1 << 39), Walk::Fault { level: 0 }, "no aliasing above the 39-bit window");
        assert_eq!(walk_dynamic(&read, BASE, (1 << 39) + PAGE_SIZE), Walk::Fault { level: 0 });
    }

    #[test]
    fn corrupted_user_descriptors_are_rejected() {
        let (tables, _) = user_tables();
        for (index, toggle, why) in [
            (1usize, 1u64 << 11, "UserRw without nG"),
            (1, 1 << 53, "UserRw without PXN"),
            (1, 1 << 54, "UserRw executable at EL0 (W^X)"),
            (3, 1 << 53, "UserRx executable by the kernel"),
            (3, 1 << 11, "UserRx global"),
            (2, 1 << 10, "access flag cleared"),
            (2, 1 << 51, "reserved bit"),
            (2, 1 << 6, "UserRo with EL0 access bit cleared"),
        ] {
            let mut copy = tables.clone();
            copy[2][index] ^= toggle;
            let read = |pa: u64| copy[((pa - BASE) / PAGE_SIZE) as usize][((pa % PAGE_SIZE) / 8) as usize];
            let walked = walk_dynamic(&read, BASE, index as u64 * PAGE_SIZE);
            assert!(matches!(walked, Walk::Malformed(_)), "{why}: {walked:?}");
        }
        // A kernel page marked non-global is refused too.
        let kernel = page_descriptor(0x4100_0000, Perm::Rw) | NG;
        let mut copy = tables.clone();
        copy[2][5] = kernel;
        let read = |pa: u64| copy[((pa - BASE) / PAGE_SIZE) as usize][((pa % PAGE_SIZE) / 8) as usize];
        assert!(matches!(walk_dynamic(&read, BASE, 5 * PAGE_SIZE), Walk::Malformed(_)));
    }

    #[test]
    fn translate_selects_the_ttbr_from_the_top_bits_and_honours_epd0() {
        let layout = layout();
        let tables = build_tables(&layout);
        let read = reader(&tables);
        let off = Regime { ttbr0: None, ttbr1: BASE };
        let on = Regime { ttbr0: Some(BASE), ttbr1: BASE };
        let page = 0x4008_6000;
        let mapped = Walk::Mapped { pa: page, perm: Perm::Rw, level: 3 };
        assert_eq!(translate(&read, &off, KERNEL_BASE + page), mapped);
        assert_eq!(translate(&read, &off, page), Walk::Fault { level: 0 });
        assert_eq!(translate(&read, &on, page), mapped, "with TTBR0 live the identity view works");
        for bad in [0xFFFF_0000_0000_0000u64, 0xFFFF_FF00_0000_0000 + page, 0x0000_0080_0000_0000 + page, 1 << 63, 0x8000_0000_0000_0000 | page] {
            assert_eq!(translate(&read, &on, bad), Walk::Fault { level: 0 }, "{bad:#x}");
        }
        assert_eq!(translate(&read, &off, KERNEL_BASE + 0x8000_0000), Walk::Fault { level: 1 });
    }

    #[test]
    fn dump_real_layout_for_the_python_decoder() {
        let (Ok(path), Ok(spec)) = (std::env::var("PAGETABLE_DUMP"), std::env::var("PAGETABLE_LAYOUT")) else { return };
        let field: Vec<&str> = spec.split(',').collect();
        let number = |text: &str| u64::from_str_radix(text.trim_start_matches("0x"), 16).unwrap();
        let probe = Some(number(field[2])).filter(|&value| value != 0);
        let guards: Vec<u64> = field[5..].iter().map(|g| number(g)).collect();
        let layout = Layout::new(RESERVED_END, number(field[0]), number(field[1]), probe, field[3] == "rw", &guards, number(field[4])).unwrap();
        let tables = build_tables(&layout);
        verify(reader(&tables), BASE, &layout, EMPTY).unwrap();
        let bytes: Vec<u8> = tables.iter().flat_map(|t| t.iter().flat_map(|e| e.to_le_bytes())).collect();
        std::fs::write(format!("{path}.real.bin"), bytes).unwrap();
    }

    #[test]
    fn dump_for_the_independent_python_decoder() {
        let Ok(path) = std::env::var("PAGETABLE_DUMP") else { return };
        for (suffix, layout) in [
            ("normal", Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, None, false, &GUARDS, DTB_END).unwrap()),
            ("probe", Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, Some(0x4009_0000), false, &GUARDS, DTB_END).unwrap()),
            ("witness", Layout::new(0x4008_0000, 0x4008_5000, 0x4008_6000, None, true, &GUARDS, DTB_END).unwrap()),
        ] {
            let tables = build_tables(&layout);
            let bytes: Vec<u8> = tables.iter().flat_map(|t| t.iter().flat_map(|e| e.to_le_bytes())).collect();
            std::fs::write(format!("{path}.{suffix}.bin"), bytes).unwrap();
        }
    }
}
