//! Flattened device tree (DTB) parser: pure, bounds-checked, allocation-free, no `unsafe`.
//!
//! Every offset and length comes from untrusted memory: arithmetic is checked, strings must be
//! NUL-terminated inside their block, and structure errors are distinct so tests can pin each one.

#![allow(dead_code)]

pub const MAGIC: u32 = 0xd00d_feed;
/// The first 512 KiB of RAM are reserved for the DTB in the QEMU direct-boot layout.
pub const MAX_TOTAL_SIZE: u32 = 0x8_0000;
pub const MAX_DEPTH: usize = 16;
pub const MAX_MEMORY: usize = 4;
pub const MAX_RESERVED: usize = 16;
/// Most processors the kernel will list (`/cpus`); more is an error, never a silent truncation.
pub const MAX_CPUS: usize = 8;

const BEGIN_NODE: u32 = 1;
const END_NODE: u32 = 2;
const PROP: u32 = 3;
const NOP: u32 = 4;
const END: u32 = 9;
const HEADER_SIZE: usize = 40;
/// Version 16 headers stop before `size_dt_struct`.
const HEADER_SIZE_V16: usize = 36;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FdtError {
    Truncated,
    BadMagic,
    BadVersion,
    BadHeader,
    BadToken,
    BadString,
    TooDeep,
    Unbalanced,
    Unterminated,
    TrailingData,
    BadCells,
    Overflow,
    TooMany,
    /// Two processors with the same `reg`.
    Duplicate,
}

/// Validate the two header words read before the MMU is on: returns the byte length to map.
pub fn checked_total_size(magic: u32, total_size: u32) -> Result<u32, FdtError> {
    if magic != MAGIC {
        return Err(FdtError::BadMagic);
    }
    if total_size < HEADER_SIZE as u32 || total_size > MAX_TOTAL_SIZE {
        return Err(FdtError::BadHeader);
    }
    Ok(total_size)
}

fn be32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let word = bytes.get(offset..end)?;
    Some(u32::from_be_bytes([word[0], word[1], word[2], word[3]]))
}

fn be64(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(((be32(bytes, offset)? as u64) << 32) | be32(bytes, offset.checked_add(4)?)? as u64)
}

fn align4(value: usize) -> Option<usize> {
    value.checked_add(3).map(|v| v & !3)
}

/// NUL-terminated string at `offset` inside `block`; returns it and the offset after the NUL.
fn c_string(block: &[u8], offset: usize) -> Result<(&str, usize), FdtError> {
    let tail = block.get(offset..).ok_or(FdtError::BadString)?;
    let length = tail.iter().position(|&b| b == 0).ok_or(FdtError::BadString)?;
    let text = core::str::from_utf8(&tail[..length]).map_err(|_| FdtError::BadString)?;
    Ok((text, offset + length + 1))
}

#[derive(Clone, Copy, Debug)]
pub enum Event<'a> {
    /// `depth` 0 is the root node.
    Begin { name: &'a str, depth: usize },
    Prop { name: &'a str, value: &'a [u8], depth: usize },
    End { depth: usize },
}

pub struct Fdt<'a> {
    blob: &'a [u8],
    structure: (usize, usize),
    strings: (usize, usize),
    reserve_map: usize,
}

/// Memory discovered in the tree. Ranges are `(base, size)`.
/// How to call the firmware's PSCI: `hvc` or `smc` (never assumed: the device tree says).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PsciConduit {
    Hvc,
    Smc,
}

/// The processors of `/cpus` (their `reg` = the affinity part of `MPIDR_EL1`, in tree order) and the PSCI conduit, if the tree
/// describes a PSCI 0.2 or later firmware (the function numbers are then the standard ones).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cpus {
    pub mpidr: [u64; MAX_CPUS],
    pub count: usize,
    pub psci: Option<PsciConduit>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub regions: [(u64, u64); MAX_MEMORY],
    pub count: usize,
    pub reserved: [(u64, u64); MAX_RESERVED],
    pub reserved_count: usize,
}

impl<'a> Fdt<'a> {
    /// The enabled processors under `/cpus` and the PSCI conduit. A `cpu` node with `status` other than `okay` is skipped.
    pub fn cpus(&self) -> Result<Cpus, FdtError> {
        let mut result = Cpus::default();
        let (mut in_cpus, mut in_psci) = (false, false);
        let mut cells = 2u32; // #address-cells of /cpus (the device-tree default when absent)
        let mut psci_modern = false;
        let mut psci_method: Option<PsciConduit> = None;
        let (mut is_cpu, mut disabled) = (false, false);
        let mut reg: &[u8] = &[];
        self.walk(|event| {
            match event {
                Event::Begin { name, depth } => {
                    if depth == 1 {
                        in_cpus = name == "cpus";
                        in_psci = name == "psci" || name.starts_with("psci@");
                    } else if depth == 2 && in_cpus {
                        (is_cpu, disabled, reg) = (false, false, &[]);
                    }
                }
                Event::Prop { name, value, depth } => match (depth, name) {
                    (1, "#address-cells") if in_cpus => cells = if value.len() == 4 { be32(value, 0).ok_or(FdtError::BadCells)? } else { return Err(FdtError::BadCells) },
                    (1, "compatible") if in_psci => {
                        // a NUL separated list: PSCI 0.2 and later have the standard function numbers
                        psci_modern = value.split(|&b| b == 0).any(|s| matches!(s, b"arm,psci-0.2" | b"arm,psci-1.0" | b"arm,psci-1.1"));
                    }
                    (1, "method") if in_psci => {
                        psci_method = match value {
                            b"hvc\0" => Some(PsciConduit::Hvc),
                            b"smc\0" => Some(PsciConduit::Smc),
                            _ => None,
                        }
                    }
                    (2, "device_type") if in_cpus => is_cpu = value == b"cpu\0",
                    (2, "status") if in_cpus => disabled = !(value == b"okay\0" || value == b"ok\0"),
                    (2, "reg") if in_cpus => reg = value,
                    _ => {}
                },
                Event::End { depth } => {
                    if depth == 2 && in_cpus && is_cpu && !disabled {
                        if !(1..=2).contains(&cells) || reg.len() != cells as usize * 4 {
                            return Err(FdtError::BadCells);
                        }
                        let mut mpidr = 0u64;
                        for index in 0..cells as usize {
                            mpidr = (mpidr << 32) | be32(reg, index * 4).ok_or(FdtError::BadCells)? as u64;
                        }
                        if result.mpidr[..result.count].contains(&mpidr) {
                            return Err(FdtError::Duplicate);
                        }
                        *result.mpidr.get_mut(result.count).ok_or(FdtError::TooMany)? = mpidr;
                        result.count += 1;
                    }
                    if depth == 1 {
                        in_cpus = false;
                        in_psci = false;
                    }
                }
            }
            Ok(())
        })?;
        result.psci = if psci_modern { psci_method } else { None };
        Ok(result)
    }

    pub fn parse(blob: &'a [u8]) -> Result<Fdt<'a>, FdtError> {
        if blob.len() < HEADER_SIZE_V16 {
            return Err(FdtError::Truncated);
        }
        let word = |index: usize| be32(blob, index * 4).ok_or(FdtError::Truncated);
        if word(0)? != MAGIC {
            return Err(FdtError::BadMagic);
        }
        let total = word(1)? as usize;
        let version_word = word(5)?;
        let minimum = if version_word >= 17 { HEADER_SIZE } else { HEADER_SIZE_V16 };
        if total < minimum || total > blob.len() {
            return Err(FdtError::BadHeader);
        }
        let (off_struct, off_strings, off_rsv) = (word(2)? as usize, word(3)? as usize, word(4)? as usize);
        let (version, last_comp) = (word(5)?, word(6)?);
        let size_strings = word(8)? as usize;
        if version < 16 || last_comp > 17 || last_comp > version {
            return Err(FdtError::BadVersion);
        }
        // Version 16 has no size_dt_struct field (it was added in 17): derive it from the layout.
        let size_struct = if version >= 17 {
            word(9)? as usize
        } else if off_strings > off_struct {
            off_strings - off_struct
        } else {
            total.checked_sub(off_struct).ok_or(FdtError::BadHeader)?
        };
        if off_struct % 4 != 0 || off_rsv % 8 != 0 || size_struct % 4 != 0 {
            return Err(FdtError::BadHeader);
        }
        let within = |offset: usize, size: usize| offset.checked_add(size).is_some_and(|end| end <= total);
        if !within(off_struct, size_struct) || !within(off_strings, size_strings) || !within(off_rsv, 16) {
            return Err(FdtError::BadHeader);
        }
        Ok(Fdt { blob: &blob[..total], structure: (off_struct, size_struct), strings: (off_strings, size_strings), reserve_map: off_rsv })
    }

    /// Walk the structure block. Strict: the root must be a single balanced tree and `END` the last token.
    pub fn walk(&self, mut visit: impl FnMut(Event<'a>) -> Result<(), FdtError>) -> Result<(), FdtError> {
        let blob: &'a [u8] = self.blob;
        let structure = &blob[self.structure.0..self.structure.0 + self.structure.1];
        let strings = &blob[self.strings.0..self.strings.0 + self.strings.1];
        let (mut position, mut depth, mut roots) = (0usize, 0usize, 0usize);
        loop {
            let token = be32(structure, position).ok_or(FdtError::Unterminated)?;
            position += 4;
            match token {
                BEGIN_NODE => {
                    if depth == MAX_DEPTH {
                        return Err(FdtError::TooDeep);
                    }
                    let (name, next) = c_string(structure, position)?;
                    position = align4(next).filter(|&p| p <= structure.len()).ok_or(FdtError::Truncated)?;
                    if depth == 0 {
                        roots += 1;
                        if roots > 1 {
                            return Err(FdtError::TrailingData);
                        }
                    }
                    visit(Event::Begin { name, depth })?;
                    depth += 1;
                }
                END_NODE => {
                    if depth == 0 {
                        return Err(FdtError::Unbalanced);
                    }
                    depth -= 1;
                    visit(Event::End { depth })?;
                }
                PROP => {
                    if depth == 0 {
                        return Err(FdtError::BadToken);
                    }
                    let length = be32(structure, position).ok_or(FdtError::Truncated)? as usize;
                    let name_offset = be32(structure, position + 4).ok_or(FdtError::Truncated)? as usize;
                    position += 8;
                    let end = position.checked_add(length).ok_or(FdtError::Truncated)?;
                    let value = structure.get(position..end).ok_or(FdtError::Truncated)?;
                    position = align4(end).filter(|&p| p <= structure.len()).ok_or(FdtError::Truncated)?;
                    let (name, _) = c_string(strings, name_offset)?;
                    visit(Event::Prop { name, value, depth: depth - 1 })?;
                }
                NOP => {}
                END => {
                    if depth != 0 {
                        return Err(FdtError::Unbalanced);
                    }
                    return if position == structure.len() { Ok(()) } else { Err(FdtError::TrailingData) };
                }
                _ => return Err(FdtError::BadToken),
            }
        }
    }

    /// Entries of the memory reservation block (`(address, size)`), up to `out.len()`.
    pub fn memreserve(&self, out: &mut [(u64, u64)]) -> Result<usize, FdtError> {
        let mut count = 0;
        let mut offset = self.reserve_map;
        loop {
            let address = be64(self.blob, offset).ok_or(FdtError::Unterminated)?;
            let size = be64(self.blob, offset.checked_add(8).ok_or(FdtError::Overflow)?).ok_or(FdtError::Unterminated)?;
            if address == 0 && size == 0 {
                return Ok(count);
            }
            *out.get_mut(count).ok_or(FdtError::TooMany)? = (address, size);
            count += 1;
            offset = offset.checked_add(16).ok_or(FdtError::Overflow)?;
        }
    }

    /// RAM from `device_type = "memory"` nodes at depth 1, plus reserved ranges (memreserve block and
    /// `/reserved-memory` children). Cells default to 2/1 when the root does not say otherwise.
    pub fn memory(&self) -> Result<Memory, FdtError> {
        let mut result = Memory::default();
        let (mut root_address, mut root_size) = (2u32, 1u32);
        let mut node = NodeState::default();
        let mut reserved_cells = (2u32, 1u32);
        let mut in_reserved = false;
        self.walk(|event| {
            match event {
                Event::Begin { name, depth } => {
                    if depth == 1 {
                        node = NodeState::default();
                        in_reserved = name == "reserved-memory";
                        // A node that does not declare its cells uses the defaults 2/1, not its parent's values.
                        reserved_cells = (2, 1);
                    } else if depth == 2 && in_reserved {
                        node = NodeState::default();
                    }
                }
                Event::Prop { name, value, depth } => {
                    let cell = |v: &[u8]| if v.len() == 4 { be32(v, 0).ok_or(FdtError::BadCells) } else { Err(FdtError::BadCells) };
                    match (depth, name) {
                        (0, "#address-cells") => root_address = cell(value)?,
                        (0, "#size-cells") => root_size = cell(value)?,
                        (1, "#address-cells") if in_reserved => reserved_cells.0 = cell(value)?,
                        (1, "#size-cells") if in_reserved => reserved_cells.1 = cell(value)?,
                        (1, "device_type") | (1, "reg") | (1, "status") if !in_reserved => node.record(name, value),
                        (2, "reg") | (2, "status") if in_reserved => node.record(name, value),
                        _ => {}
                    }
                }
                Event::End { depth } => {
                    if depth == 1 && !in_reserved && node.is_memory() {
                        for_each_reg(node.reg, root_address, root_size, |base, size| {
                            push(&mut result.regions, &mut result.count, (base, size))
                        })?;
                    } else if depth == 2 && in_reserved && node.is_enabled() {
                        for_each_reg(node.reg, reserved_cells.0, reserved_cells.1, |base, size| {
                            push(&mut result.reserved, &mut result.reserved_count, (base, size))
                        })?;
                    }
                    // Only the node that just ended gives up its state: a memory node keeps its
                    // properties across the end of one of its own sub-nodes.
                    if depth == 1 {
                        in_reserved = false;
                        node = NodeState::default();
                    } else if depth == 2 && in_reserved {
                        node = NodeState::default();
                    }
                }
            }
            Ok(())
        })?;
        let mut rsv = [(0u64, 0u64); MAX_RESERVED];
        let reserved_entries = self.memreserve(&mut rsv)?;
        for &entry in &rsv[..reserved_entries] {
            push(&mut result.reserved, &mut result.reserved_count, entry)?;
        }
        Ok(result)
    }
}

fn push(list: &mut [(u64, u64)], count: &mut usize, entry: (u64, u64)) -> Result<(), FdtError> {
    *list.get_mut(*count).ok_or(FdtError::TooMany)? = entry;
    *count += 1;
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct NodeState<'a> {
    device_type_memory: bool,
    status_disabled: bool,
    reg: &'a [u8],
}

impl<'a> NodeState<'a> {
    fn record(&mut self, name: &str, value: &'a [u8]) {
        match name {
            "device_type" => self.device_type_memory = value == b"memory\0",
            "status" => self.status_disabled = !(value == b"okay\0" || value == b"ok\0"),
            _ => self.reg = value,
        }
    }
    fn is_enabled(&self) -> bool {
        !self.status_disabled && !self.reg.is_empty()
    }
    fn is_memory(&self) -> bool {
        self.device_type_memory && self.is_enabled()
    }
}

/// Call `entry(base, size)` for each `reg` entry: `address_cells + size_cells` big-endian 32-bit cells (1 or 2 each).
/// Zero-sized ranges carry no memory and are skipped; a range whose end overflows is an error.
fn for_each_reg(
    reg: &[u8],
    address_cells: u32,
    size_cells: u32,
    mut entry: impl FnMut(u64, u64) -> Result<(), FdtError>,
) -> Result<(), FdtError> {
    if !(1..=2).contains(&address_cells) || !(1..=2).contains(&size_cells) {
        return Err(FdtError::BadCells);
    }
    let (address_cells, size_cells) = (address_cells as usize, size_cells as usize);
    let width = (address_cells + size_cells) * 4;
    if reg.len() % width != 0 {
        return Err(FdtError::BadCells);
    }
    let cells = |start: usize, count: usize| -> Result<u64, FdtError> {
        let mut value = 0u64;
        for index in 0..count {
            value = (value << 32) | be32(reg, start + index * 4).ok_or(FdtError::BadCells)? as u64;
        }
        Ok(value)
    };
    for start in (0..reg.len()).step_by(width) {
        let (base, size) = (cells(start, address_cells)?, cells(start + address_cells * 4, size_cells)?);
        if size == 0 {
            continue;
        }
        base.checked_add(size).ok_or(FdtError::Overflow)?;
        entry(base, size)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal DTB writer for tests (version selectable).
    struct Builder {
        structure: Vec<u8>,
        strings: Vec<u8>,
        reserve: Vec<(u64, u64)>,
        version: u32,
    }

    impl Builder {
        fn new() -> Builder {
            Builder { structure: vec![], strings: vec![], reserve: vec![], version: 17 }
        }
        fn word(&mut self, value: u32) {
            self.structure.extend(value.to_be_bytes());
        }
        fn pad(&mut self) {
            while self.structure.len() % 4 != 0 {
                self.structure.push(0);
            }
        }
        fn begin(&mut self, name: &str) -> &mut Self {
            self.word(BEGIN_NODE);
            self.structure.extend(name.as_bytes());
            self.structure.push(0);
            self.pad();
            self
        }
        fn end(&mut self) -> &mut Self {
            self.word(END_NODE);
            self
        }
        fn prop(&mut self, name: &str, value: &[u8]) -> &mut Self {
            let offset = self.strings.len() as u32;
            self.strings.extend(name.as_bytes());
            self.strings.push(0);
            self.word(PROP);
            self.word(value.len() as u32);
            self.word(offset);
            self.structure.extend(value);
            self.pad();
            self
        }
        fn cells(&mut self, name: &str, values: &[u32]) -> &mut Self {
            let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_be_bytes()).collect();
            self.prop(name, &bytes)
        }
        fn build(&mut self) -> Vec<u8> {
            self.word(END);
            let reserve_bytes = (self.reserve.len() + 1) * 16;
            let off_rsv = 40;
            let off_struct = off_rsv + reserve_bytes;
            let off_strings = off_struct + self.structure.len();
            let total = off_strings + self.strings.len();
            let mut blob = vec![];
            for word in [MAGIC, total as u32, off_struct as u32, off_strings as u32, off_rsv as u32, self.version, 16,
                         0, self.strings.len() as u32, self.structure.len() as u32] {
                blob.extend(word.to_be_bytes());
            }
            for &(address, size) in &self.reserve {
                blob.extend(address.to_be_bytes());
                blob.extend(size.to_be_bytes());
            }
            blob.extend([0u8; 16]);
            blob.extend(&self.structure);
            blob.extend(&self.strings);
            blob
        }
    }

    fn memory_tree(address_cells: Option<u32>, size_cells: Option<u32>, reg: &[u32]) -> Vec<u8> {
        let mut b = Builder::new();
        b.begin("");
        if let Some(cells) = address_cells {
            b.cells("#address-cells", &[cells]);
        }
        if let Some(cells) = size_cells {
            b.cells("#size-cells", &[cells]);
        }
        b.begin("memory@40000000").prop("device_type", b"memory\0").cells("reg", reg).end().end();
        b.build()
    }

    fn fixture() -> Vec<u8> {
        let path = std::env::var("FDT_FIXTURE").unwrap_or_else(|_| "tests/fixtures/virt-11.1.dtb".into());
        std::fs::read(path).expect("DTB fixture (run from the repository root or set FDT_FIXTURE)")
    }

    #[test]
    fn real_qemu_dtb_gives_the_pinned_ram() {
        let blob = fixture();
        let memory = Fdt::parse(&blob).unwrap().memory().unwrap();
        assert_eq!(memory.count, 1);
        assert_eq!(memory.regions[0], (0x4000_0000, 0x800_0000));
        assert_eq!(memory.reserved_count, 0);
    }

    fn cpu_tree(cells: u32, cpus: &[(&str, u32, &[u8])], psci: Option<(&[u8], &[u8])>) -> Vec<u8> {
        let mut b = Builder::new();
        b.begin("");
        b.begin("cpus").cells("#address-cells", &[cells]).cells("#size-cells", &[0]);
        for (name, reg, status) in cpus {
            b.begin(name).prop("device_type", b"cpu\0");
            if cells == 2 {
                b.cells("reg", &[0, *reg]);
            } else {
                b.cells("reg", &[*reg]);
            }
            if !status.is_empty() {
                b.prop("status", status);
            }
            b.end();
        }
        b.end();
        if let Some((compatible, method)) = psci {
            b.begin("psci").prop("compatible", compatible).prop("method", method).end();
        }
        b.end();
        b.build()
    }

    #[test]
    fn real_qemu_dtb_lists_one_cpu_and_the_hvc_conduit() {
        let blob = fixture();
        let cpus = Fdt::parse(&blob).unwrap().cpus().unwrap();
        assert_eq!((cpus.count, cpus.mpidr[0]), (1, 0));
        assert_eq!(cpus.psci, Some(PsciConduit::Hvc));
    }

    #[test]
    fn cpus_in_tree_order_with_one_or_two_address_cells() {
        for cells in [1, 2] {
            let blob = cpu_tree(cells, &[("cpu@0", 0, b""), ("cpu@1", 1, b"okay\0"), ("cpu@100", 0x100, b"")], Some((b"arm,psci-1.0\0arm,psci-0.2\0", b"smc\0")));
            let cpus = Fdt::parse(&blob).unwrap().cpus().unwrap();
            assert_eq!(&cpus.mpidr[..cpus.count], &[0, 1, 0x100]);
            assert_eq!(cpus.psci, Some(PsciConduit::Smc));
        }
    }

    #[test]
    fn disabled_cpus_are_skipped_and_non_cpu_nodes_ignored() {
        let blob = cpu_tree(1, &[("cpu@0", 0, b""), ("cpu@1", 1, b"disabled\0"), ("cpu@2", 2, b"fail\0")], None);
        let cpus = Fdt::parse(&blob).unwrap().cpus().unwrap();
        assert_eq!(&cpus.mpidr[..cpus.count], &[0]);
        assert_eq!(cpus.psci, None);
    }

    #[test]
    fn psci_needs_a_modern_compatible_and_a_known_method() {
        for (compatible, method, expected) in [
            (&b"arm,psci\0"[..], &b"hvc\0"[..], None), // PSCI 0.1: the function numbers are in the tree, not the standard ones
            (b"arm,psci-0.2\0", b"hvc\0", Some(PsciConduit::Hvc)),
            (b"arm,psci-1.0\0", b"spin\0", None),
            (b"vendor,psci\0", b"smc\0", None),
        ] {
            let blob = cpu_tree(1, &[("cpu@0", 0, b"")], Some((compatible, method)));
            assert_eq!(Fdt::parse(&blob).unwrap().cpus().unwrap().psci, expected);
        }
    }

    #[test]
    fn duplicate_too_many_and_bad_cells_are_errors() {
        let blob = cpu_tree(1, &[("cpu@0", 0, b""), ("cpu@1", 0, b"")], None);
        assert_eq!(Fdt::parse(&blob).unwrap().cpus(), Err(FdtError::Duplicate));
        let many: Vec<(String, u32)> = (0..=MAX_CPUS as u32).map(|i| (format!("cpu@{i}"), i)).collect();
        let list: Vec<(&str, u32, &[u8])> = many.iter().map(|(n, r)| (n.as_str(), *r, &b""[..])).collect();
        assert_eq!(Fdt::parse(&cpu_tree(1, &list, None)).unwrap().cpus(), Err(FdtError::TooMany));
        assert_eq!(Fdt::parse(&cpu_tree(1, &list[..MAX_CPUS], None)).unwrap().cpus().unwrap().count, MAX_CPUS);
        assert_eq!(Fdt::parse(&cpu_tree(3, &[("cpu@0", 0, b"")], None)).unwrap().cpus(), Err(FdtError::BadCells));
    }

    #[test]
    fn no_cpus_node_gives_no_cpu() {
        let blob = memory_tree(Some(2), Some(1), &[0, 0x4000_0000, 0x800_0000]);
        assert_eq!(Fdt::parse(&blob).unwrap().cpus().unwrap(), Cpus::default());
    }

    #[test]
    fn real_qemu_dtb_exposes_virtio_mmio_nodes() {
        let blob = fixture();
        let mut devices = vec![];
        let mut current = String::new();
        Fdt::parse(&blob).unwrap().walk(|event| {
            match event {
                Event::Begin { name, depth: 1 } => current = name.to_string(),
                Event::Prop { name: "compatible", value, depth: 1 } if value == b"virtio,mmio\0" => devices.push(current.clone()),
                _ => {}
            }
            Ok(())
        }).unwrap();
        assert_eq!(devices.len(), 32);
        assert!(devices.contains(&"virtio_mmio@a000000".to_string()));
    }

    #[test]
    fn cells_variants_and_defaults() {
        // 2/2 explicit, 1/1, 2/1 by default (no properties), and 1/2.
        for (blob, expected) in [
            (memory_tree(Some(2), Some(2), &[0, 0x4000_0000, 0, 0x800_0000]), (0x4000_0000, 0x800_0000)),
            (memory_tree(Some(1), Some(1), &[0x4000_0000, 0x1000_0000]), (0x4000_0000, 0x1000_0000)),
            (memory_tree(None, None, &[0, 0x8000_0000, 0x2000_0000]), (0x8000_0000, 0x2000_0000)),
            (memory_tree(Some(1), Some(2), &[0x4000_0000, 1, 0]), (0x4000_0000, 1 << 32)),
            (memory_tree(Some(2), Some(1), &[1, 0, 0x1000]), (1 << 32, 0x1000)),
        ] {
            let memory = Fdt::parse(&blob).unwrap().memory().unwrap();
            assert_eq!((memory.count, memory.regions[0]), (1, expected));
        }
    }

    #[test]
    fn version_16_derives_the_structure_size() {
        let mut builder = Builder::new();
        builder.version = 16;
        builder.begin("").cells("#address-cells", &[2]).cells("#size-cells", &[2]);
        builder.begin("memory@0").prop("device_type", b"memory\0").cells("reg", &[0, 0x4000_0000, 0, 0x1000]).end().end();
        let mut blob = builder.build();
        blob[36..40].copy_from_slice(&0u32.to_be_bytes()); // v16 has no size_dt_struct
        assert_eq!(Fdt::parse(&blob).unwrap().memory().unwrap().regions[0], (0x4000_0000, 0x1000));
    }

    #[test]
    fn property_order_status_zero_size_and_extra_nodes() {
        // reg before device_type, a disabled node, a zero-sized range and a node that is not memory.
        let mut b = Builder::new();
        b.begin("").cells("#address-cells", &[2]).cells("#size-cells", &[2]);
        b.begin("memory@1").cells("reg", &[0, 0x4000_0000, 0, 0x1000]).prop("device_type", b"memory\0").end();
        b.begin("memory@2").prop("device_type", b"memory\0").cells("reg", &[0, 0x9000_0000, 0, 0x1000]).prop("status", b"disabled\0").end();
        b.begin("memory@3").prop("device_type", b"memory\0").cells("reg", &[0, 0xa000_0000, 0, 0]).end();
        b.begin("cpu@0").cells("reg", &[0, 0xb000_0000, 0, 0x1000]).end();
        b.begin("soc").begin("memory@4").prop("device_type", b"memory\0").cells("reg", &[0, 0xc000_0000, 0, 0x1000]).end().end();
        b.end();
        let memory = Fdt::parse(&b.build()).unwrap().memory().unwrap();
        assert_eq!((memory.count, memory.regions[0]), (1, (0x4000_0000, 0x1000)));
    }

    #[test]
    fn a_memory_node_with_sub_nodes_is_still_found() {
        // The sub-node ends at depth 2: it must not wipe the memory node's properties.
        let mut b = Builder::new();
        b.begin("").cells("#address-cells", &[2]).cells("#size-cells", &[2]);
        b.begin("memory@40000000").prop("device_type", b"memory\0").cells("reg", &[0, 0x4000_0000, 0, 0x1000]);
        b.begin("bank@0").cells("reg", &[1]).end();
        b.end().end();
        let memory = Fdt::parse(&b.build()).unwrap().memory().unwrap();
        assert_eq!((memory.count, memory.regions[0]), (1, (0x4000_0000, 0x1000)));
    }

    #[test]
    fn reserved_memory_cells_default_to_two_and_one_not_the_roots() {
        // Root says 1/1; the reserved-memory node declares nothing, so its children are read as 2/1.
        let mut b = Builder::new();
        b.begin("").cells("#address-cells", &[1]).cells("#size-cells", &[1]);
        b.begin("memory@40000000").prop("device_type", b"memory\0").cells("reg", &[0x4000_0000, 0x1000]).end();
        b.begin("reserved-memory").begin("fw@0").cells("reg", &[0, 0x4700_0000, 0x2000]).end().end().end();
        let memory = Fdt::parse(&b.build()).unwrap().memory().unwrap();
        assert_eq!(memory.regions[0], (0x4000_0000, 0x1000));
        assert_eq!(&memory.reserved[..memory.reserved_count], &[(0x4700_0000, 0x2000)]);
    }

    #[test]
    fn version_16_headers_may_be_36_bytes() {
        let mut builder = Builder::new();
        builder.version = 16;
        builder.begin("").end();
        let blob = builder.build();
        let mut short = blob.clone();
        // A v16 blob whose declared total size is 36 bytes cannot hold anything, but must fail as BadHeader/Truncated
        // on structure checks rather than be refused for lacking a field that v16 does not have.
        short[4..8].copy_from_slice(&36u32.to_be_bytes());
        assert!(matches!(Fdt::parse(&short).err(), Some(FdtError::BadHeader)));
        assert!(Fdt::parse(&blob).is_ok());
        assert_eq!(Fdt::parse(&blob[..35]).err(), Some(FdtError::Truncated));
    }

    #[test]
    fn several_regions_and_overflow_and_bad_cells() {
        let two = memory_tree(Some(2), Some(2), &[0, 0x4000_0000, 0, 0x1000, 0, 0x8000_0000, 0, 0x1000]);
        let memory = Fdt::parse(&two).unwrap().memory().unwrap();
        assert_eq!((memory.count, memory.regions[1]), (2, (0x8000_0000, 0x1000)));
        let overflow = memory_tree(Some(2), Some(2), &[0xffff_ffff, 0xffff_ffff, 0, 0x10]);
        assert_eq!(Fdt::parse(&overflow).unwrap().memory(), Err(FdtError::Overflow));
        assert_eq!(Fdt::parse(&memory_tree(Some(3), Some(2), &[0; 5])).unwrap().memory(), Err(FdtError::BadCells));
        assert_eq!(Fdt::parse(&memory_tree(Some(2), Some(2), &[0, 1, 0])).unwrap().memory(), Err(FdtError::BadCells));
        let many: Vec<u32> = (0..5).flat_map(|i| [0, 0x1000_0000 * (i + 1), 0, 0x1000]).collect();
        assert_eq!(Fdt::parse(&memory_tree(Some(2), Some(2), &many)).unwrap().memory(), Err(FdtError::TooMany));
    }

    #[test]
    fn memreserve_and_reserved_memory_are_collected() {
        let mut b = Builder::new();
        b.reserve = vec![(0x4000_0000, 0x1000), (0x4001_0000, 0x2000)];
        b.begin("").cells("#address-cells", &[2]).cells("#size-cells", &[2]);
        b.begin("memory@40000000").prop("device_type", b"memory\0").cells("reg", &[0, 0x4000_0000, 0, 0x800_0000]).end();
        b.begin("reserved-memory").cells("#address-cells", &[1]).cells("#size-cells", &[1]);
        b.begin("fw@47000000").cells("reg", &[0x4700_0000, 0x1_0000]).end();
        b.begin("off@48000000").cells("reg", &[0x4800_0000, 0x1000]).prop("status", b"disabled\0").end();
        b.end().end();
        let memory = Fdt::parse(&b.build()).unwrap().memory().unwrap();
        assert_eq!(memory.count, 1);
        assert_eq!(&memory.reserved[..memory.reserved_count], &[(0x4700_0000, 0x1_0000), (0x4000_0000, 0x1000), (0x4001_0000, 0x2000)]);
    }

    #[test]
    fn header_and_structure_errors_are_distinct() {
        let good = memory_tree(Some(2), Some(2), &[0, 0x4000_0000, 0, 0x1000]);
        let patch = |offset: usize, value: u32| {
            let mut blob = good.clone();
            blob[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
            blob
        };
        let total = good.len() as u32;
        let cases: Vec<(Vec<u8>, FdtError)> = vec![
            (patch(0, 0xd00d_feee), FdtError::BadMagic),
            (patch(4, total + 4), FdtError::BadHeader),
            (patch(4, 39), FdtError::BadHeader),
            (patch(8, 42), FdtError::BadHeader),              // off_dt_struct not a multiple of 4
            (patch(16, 44), FdtError::BadHeader),             // off_mem_rsvmap not a multiple of 8
            (patch(8, total), FdtError::BadHeader),           // structure outside totalsize
            (patch(12, total), FdtError::BadHeader),          // strings outside totalsize
            (patch(20, 15), FdtError::BadVersion),
            (patch(24, 18), FdtError::BadVersion),            // last_comp_version > 17
            (patch(36, 0xffff_fff0), FdtError::BadHeader),    // size_dt_struct overflows the blob
        ];
        for (blob, error) in cases {
            assert_eq!(Fdt::parse(&blob).err(), Some(error));
        }
        assert_eq!(Fdt::parse(&good[..30]).err(), Some(FdtError::Truncated));
        assert_eq!(Fdt::parse(&[]).err(), Some(FdtError::Truncated));
    }

    #[test]
    fn walk_rejects_malformed_structures() {
        let build = |f: &dyn Fn(&mut Builder)| {
            let mut b = Builder::new();
            f(&mut b);
            b.build()
        };
        let walk = |blob: &[u8]| Fdt::parse(blob).unwrap().walk(|_| Ok(()));
        // unknown token, missing END (END token replaced), unbalanced, property outside a node, trailing data
        let mut unknown = build(&|b| { b.begin("").end(); });
        let struct_end = u32::from_be_bytes(unknown[8..12].try_into().unwrap()) as usize + u32::from_be_bytes(unknown[36..40].try_into().unwrap()) as usize;
        unknown[struct_end - 4..struct_end].copy_from_slice(&7u32.to_be_bytes());
        assert_eq!(walk(&unknown), Err(FdtError::BadToken));
        assert_eq!(walk(&build(&|b| { b.begin("").begin("a"); })), Err(FdtError::Unbalanced));
        assert_eq!(walk(&build(&|b| { b.end(); })), Err(FdtError::Unbalanced));
        assert_eq!(walk(&build(&|b| { b.prop("x", b""); })), Err(FdtError::BadToken));
        assert_eq!(walk(&build(&|b| { b.begin("").end().begin("").end(); })), Err(FdtError::TrailingData));
        // depth limit
        assert_eq!(walk(&build(&|b| { for _ in 0..=MAX_DEPTH { b.begin("n"); } })), Err(FdtError::TooDeep));
        let ok_depth = build(&|b| { for _ in 0..MAX_DEPTH { b.begin("n"); } for _ in 0..MAX_DEPTH { b.end(); } });
        assert_eq!(walk(&ok_depth), Ok(()));
        // a structure block with no END token at all
        let mut no_end = build(&|b| { b.begin("").end(); });
        let size = u32::from_be_bytes(no_end[36..40].try_into().unwrap()) - 4;
        no_end[36..40].copy_from_slice(&size.to_be_bytes());
        assert_eq!(walk(&no_end), Err(FdtError::Unterminated));
    }

    #[test]
    fn strings_must_be_terminated_inside_their_block() {
        let mut b = Builder::new();
        b.begin("").cells("#address-cells", &[2]).end();
        let mut blob = b.build();
        // name offset beyond the strings block
        let off_struct = u32::from_be_bytes(blob[8..12].try_into().unwrap()) as usize;
        let prop_nameoff = off_struct + 8 + 4 + 4; // BEGIN("", padded) = 8 bytes, then PROP token and length, then nameoff
        blob[prop_nameoff..prop_nameoff + 4].copy_from_slice(&1000u32.to_be_bytes());
        assert_eq!(Fdt::parse(&blob).unwrap().walk(|_| Ok(())), Err(FdtError::BadString));
        // unterminated node name: the last strings byte is cut so the property name loses its NUL
        let mut c = Builder::new();
        c.begin("").cells("#address-cells", &[2]).end();
        let mut blob = c.build();
        let total = blob.len();
        blob[total - 1] = b'x'; // strings block now ends without NUL
        assert_eq!(Fdt::parse(&blob).unwrap().walk(|_| Ok(())), Err(FdtError::BadString));
        // a property whose declared length runs past the structure block
        let mut d = Builder::new();
        d.begin("").prop("p", &[1, 2, 3, 4]).end();
        let mut blob = d.build();
        let off_struct = u32::from_be_bytes(blob[8..12].try_into().unwrap()) as usize;
        let length_at = off_struct + 8 + 4;
        blob[length_at..length_at + 4].copy_from_slice(&0x1000u32.to_be_bytes());
        assert_eq!(Fdt::parse(&blob).unwrap().walk(|_| Ok(())), Err(FdtError::Truncated));
    }

    #[test]
    fn checked_total_size_matches_the_premmu_contract() {
        assert_eq!(checked_total_size(MAGIC, 7785), Ok(7785));
        assert_eq!(checked_total_size(MAGIC, MAX_TOTAL_SIZE), Ok(MAX_TOTAL_SIZE));
        assert_eq!(checked_total_size(MAGIC, MAX_TOTAL_SIZE + 1), Err(FdtError::BadHeader));
        assert_eq!(checked_total_size(MAGIC, 39), Err(FdtError::BadHeader));
        assert_eq!(checked_total_size(MAGIC ^ 1, 7785), Err(FdtError::BadMagic));
    }

    #[test]
    fn random_garbage_never_panics() {
        // Deterministic xorshift fuzz: mutate bytes of valid blobs; parsing must return, never panic or loop.
        let base = [fixture(), memory_tree(Some(2), Some(2), &[0, 0x4000_0000, 0, 0x1000])];
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for blob in &base {
            for _ in 0..3000 {
                let mut mutated = blob.clone();
                for _ in 0..1 + next() % 4 {
                    let at = (next() as usize) % mutated.len();
                    mutated[at] = next() as u8;
                }
                if let Ok(fdt) = Fdt::parse(&mutated) {
                    let _ = fdt.memory();
                }
            }
        }
    }
}
