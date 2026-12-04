//! Inspection structurelle des fichiers d'application.

#[path = "../../../kernel/src/elf.rs"]
mod ivoire_elf;

#[derive(Clone, Copy)]
enum Order {
    Little,
    Big,
}

fn field<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn le16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(field(data, at)?))
}

impl Order {
    fn u32(self, data: &[u8], at: usize) -> Option<u32> {
        let bytes = field(data, at)?;
        Some(match self {
            Self::Little => u32::from_le_bytes(bytes),
            Self::Big => u32::from_be_bytes(bytes),
        })
    }

    fn u64(self, data: &[u8], at: usize) -> Option<u64> {
        let bytes = field(data, at)?;
        Some(match self {
            Self::Little => u64::from_le_bytes(bytes),
            Self::Big => u64::from_be_bytes(bytes),
        })
    }
}

fn file_region(data: &[u8], offset: u64, length: u64) -> Option<&[u8]> {
    let start: usize = offset.try_into().ok()?;
    let end: usize = offset.checked_add(length)?.try_into().ok()?;
    data.get(start..end)
}

pub fn inspect(data: &[u8]) -> Result<&'static str, &'static str> {
    if data.starts_with(b"MZ") {
        return pe(data).ok_or("PE Windows invalide ou incompatible");
    }
    if data.starts_with(b"\x7fELF") {
        use ivoire_elf::ElfError::*;
        return ivoire_elf::parse(data)
            .map(|_| "ELF Ivoire AArch64")
            .map_err(|error| match error {
                NotElf64LittleEndian | NotExecutable | WrongMachine | Unsupported => {
                    "ELF incompatible avec Ivoire"
                }
                _ => "ELF Ivoire invalide",
            });
    }
    let magic = Order::Big.u32(data, 0);
    if let Some((order, wide)) = magic.and_then(mach_layout) {
        return macho(data, order, wide)
            .map(|(_, label)| label)
            .ok_or("Mach-O invalide ou incompatible");
    }
    if matches!(magic, Some(0xcafe_babe | 0xcafe_babf)) {
        return fat_macho(data, magic == Some(0xcafe_babf))
            .ok_or("Mach-O universel invalide ou incompatible");
    }
    let (body, trailer) = data.split_at(data.len().saturating_sub(512));
    if trailer.starts_with(b"koly") {
        return dmg(body, trailer).ok_or("DMG UDIF invalide");
    }
    // La signature, la version et la taille identifient aussi une fin tronquée.
    if trailer
        .windows(12)
        .any(|prefix| prefix == b"koly\0\0\0\x04\0\0\x02\0")
    {
        return Err("DMG UDIF invalide");
    }
    Err("format inconnu")
}

fn pe(data: &[u8]) -> Option<&'static str> {
    let order = Order::Little;
    let at = order.u32(data, 0x3c)? as usize;
    if at < 64 || field::<4>(data, at)? != *b"PE\0\0" {
        return None;
    }
    let headers = data.get(at.checked_add(4)?..)?;
    let count = le16(headers, 2)? as usize;
    let optional_size = le16(headers, 16)? as usize;
    let flags = le16(headers, 18)?;
    if !(1..=96).contains(&count) || flags & 2 == 0 {
        return None;
    }
    let (optional, sections) = headers.get(20..)?.split_at_checked(optional_size)?;
    let (label, directory_at) = match (le16(headers, 0)?, le16(optional, 0)?) {
        (0x014c, 0x010b) => ("PE32 Windows x86", 96),
        (0x8664, 0x020b) => ("PE32+ Windows x64", 112),
        _ => return None,
    };
    let directories = order.u32(optional, directory_at - 4)? as usize;
    optional.get(directory_at..directory_at.checked_add(directories.checked_mul(8)?)?)?;

    let section_bytes = count * 40;
    let size_of_headers = order.u32(optional, 60)? as usize;
    let section_end = at.checked_add(24 + optional_size + section_bytes)?;
    if section_end > size_of_headers || size_of_headers > data.len() {
        return None;
    }
    let size_of_image = order.u32(optional, 56)?;
    let entry = order.u32(optional, 16)?;
    // Une DLL peut ne pas avoir de fonction d'initialisation.
    let mut entry_in_code = entry == 0 && flags & 0x2000 != 0;
    for section in sections.get(..section_bytes)?.chunks_exact(40) {
        let virtual_size = order.u32(section, 8)?;
        let start = order.u32(section, 12)?;
        let raw_size = order.u32(section, 16)?;
        let offset = order.u32(section, 20)? as usize;
        let attributes = order.u32(section, 36)?;
        if start.checked_add(virtual_size.max(raw_size))? > size_of_image {
            return None;
        }
        if raw_size != 0 {
            if offset < size_of_headers {
                return None;
            }
            file_region(data, offset as u64, u64::from(raw_size))?;
            entry_in_code |= entry != 0
                && attributes & 0x2000_0000 != 0
                && (start..start.checked_add(raw_size)?).contains(&entry);
        }
    }
    entry_in_code.then_some(label)
}

fn mach_layout(magic: u32) -> Option<(Order, bool)> {
    match magic {
        0xfeed_face => Some((Order::Big, false)),
        0xcefa_edfe => Some((Order::Little, false)),
        0xfeed_facf => Some((Order::Big, true)),
        0xcffa_edfe => Some((Order::Little, true)),
        _ => None,
    }
}

fn macho(data: &[u8], order: Order, wide: bool) -> Option<(u32, &'static str)> {
    let cpu = order.u32(data, 4)?;
    let label = match (wide, cpu) {
        (false, 7) => "Mach-O x86",
        (true, 0x0100_0007) => "Mach-O x64",
        (false, 12) => "Mach-O ARM",
        (true, 0x0100_000c) => "Mach-O ARM64",
        (false, 18) => "Mach-O PowerPC",
        (true, 0x0100_0012) => "Mach-O PowerPC 64 bits",
        _ => return None,
    };
    if order.u32(data, 12)? != 2 {
        return None;
    }
    let command_count = order.u32(data, 16)? as usize;
    let command_size = order.u32(data, 20)? as usize;
    let header_size: usize = if wide { 32 } else { 28 };
    let mut commands = data.get(header_size..header_size.checked_add(command_size)?)?;
    let mut has_file_backed_code = false;
    for _ in 0..command_count {
        let kind = order.u32(commands, 0)?;
        let size = order.u32(commands, 4)? as usize;
        let align = if wide { 8 } else { 4 };
        if size < 8 || size % align != 0 {
            return None;
        }
        let (command, remaining) = commands.split_at_checked(size)?;
        commands = remaining;
        match (wide, kind) {
            (false, 1) | (true, 0x19) => {
                let (vmsize, offset, filesize, protection, sections, base, stride) = if wide {
                    (
                        order.u64(command, 32)?,
                        order.u64(command, 40)?,
                        order.u64(command, 48)?,
                        order.u32(command, 60)?,
                        order.u32(command, 64)?,
                        72,
                        80,
                    )
                } else {
                    (
                        u64::from(order.u32(command, 28)?),
                        u64::from(order.u32(command, 32)?),
                        u64::from(order.u32(command, 36)?),
                        order.u32(command, 44)?,
                        order.u32(command, 48)?,
                        56,
                        68,
                    )
                };
                let available = size.checked_sub(base)?;
                if available != (sections as usize).checked_mul(stride)? || filesize > vmsize {
                    return None;
                }
                file_region(data, offset, filesize)?;
                has_file_backed_code |= filesize != 0 && protection & 4 != 0;
            }
            (true, 1) | (false, 0x19) => return None,
            (_, 0x8000_0028) => {
                if size != 24 || order.u64(command, 8)? >= data.len() as u64 {
                    return None;
                }
            }
            _ => {}
        }
    }
    (commands.is_empty() && has_file_backed_code).then_some((cpu, label))
}

fn fat_macho(data: &[u8], wide: bool) -> Option<&'static str> {
    let order = Order::Big;
    let count = order.u32(data, 4)? as usize;
    let stride = if wide { 32 } else { 20 };
    let end = 8usize.checked_add(count.checked_mul(stride)?)?;
    let table = data.get(8..end)?;
    if count == 0 {
        return None;
    }
    for (index, arch) in table.chunks_exact(stride).enumerate() {
        let (offset, size, align) = fat_region(arch, wide)?;
        let alignment = 1u64.checked_shl(align)?;
        if offset < end as u64 || offset % alignment != 0 {
            return None;
        }
        let slice = file_region(data, offset, size)?;
        let (slice_order, slice_wide) = mach_layout(order.u32(slice, 0)?)?;
        let (cpu, _) = macho(slice, slice_order, slice_wide)?;
        if cpu != order.u32(arch, 0)? {
            return None;
        }
        // Les tranches peuvent être déclarées dans un ordre physique quelconque.
        for other in table[..index * stride].chunks_exact(stride) {
            let (other_offset, other_size, _) = fat_region(other, wide)?;
            if offset < other_offset.checked_add(other_size)?
                && other_offset < offset.checked_add(size)?
            {
                return None;
            }
        }
    }
    Some("Mach-O universel")
}

fn fat_region(arch: &[u8], wide: bool) -> Option<(u64, u64, u32)> {
    let order = Order::Big;
    if wide {
        Some((
            order.u64(arch, 8)?,
            order.u64(arch, 16)?,
            order.u32(arch, 24)?,
        ))
    } else {
        Some((
            u64::from(order.u32(arch, 8)?),
            u64::from(order.u32(arch, 12)?),
            order.u32(arch, 16)?,
        ))
    }
}

fn dmg(body: &[u8], trailer: &[u8]) -> Option<&'static str> {
    let order = Order::Big;
    if order.u32(trailer, 4)? != 4 || order.u32(trailer, 8)? != 512 {
        return None;
    }
    let resource = order.u64(trailer, 48)?;
    let xml = order.u64(trailer, 224)?;
    let sectors = order.u64(trailer, 492)?;
    if (resource == 0 && xml == 0) || sectors == 0 {
        return None;
    }
    sectors.checked_mul(512)?;
    for (at, size) in [(24, order.u64(trailer, 32)?), (40, resource), (216, xml)] {
        file_region(body, order.u64(trailer, at)?, size)?;
    }
    Some("image disque DMG UDIF")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
        bytes[at..at + value.len()].copy_from_slice(value);
    }

    fn pe_fixture(wide: bool) -> [u8; 1024] {
        let mut bytes = [0; 1024];
        put(&mut bytes, 0, b"MZ");
        put(&mut bytes, 0x3c, &64u32.to_le_bytes());
        put(&mut bytes, 64, b"PE\0\0");
        let (machine, magic, optional): (u16, u16, u16) = if wide {
            (0x8664, 0x020b, 112)
        } else {
            (0x014c, 0x010b, 96)
        };
        put(&mut bytes, 68, &machine.to_le_bytes());
        put(&mut bytes, 70, &1u16.to_le_bytes());
        put(&mut bytes, 84, &optional.to_le_bytes());
        put(&mut bytes, 86, &2u16.to_le_bytes());
        put(&mut bytes, 88, &magic.to_le_bytes());
        put(&mut bytes, 104, &4096u32.to_le_bytes());
        put(&mut bytes, 144, &8192u32.to_le_bytes());
        put(&mut bytes, 148, &512u32.to_le_bytes());
        let section = 88 + optional as usize;
        for (offset, field) in [(12, 4096u32), (16, 512), (20, 512), (36, 0x6000_0020)] {
            put(&mut bytes, section + offset, &field.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn pe_matches_machine_and_optional_header_and_checks_section_data() {
        let cases = [(false, "PE32 Windows x86"), (true, "PE32+ Windows x64")];
        for (wide, label) in cases {
            let mut bytes = pe_fixture(wide);
            assert_eq!(inspect(&bytes), Ok(label));
            for truncated in [2, 63, 90, 447, 1023] {
                assert_eq!(
                    inspect(&bytes[..truncated]),
                    Err("PE Windows invalide ou incompatible")
                );
            }
            put(
                &mut bytes,
                88,
                &(if wide { 0x010bu16 } else { 0x020b }).to_le_bytes(),
            );
            assert!(inspect(&bytes).is_err());
        }
        let mut bytes = pe_fixture(true);
        put(&mut bytes, 196, &u32::MAX.to_le_bytes());
        assert!(inspect(&bytes).is_err());
        put(&mut bytes, 0x3c, &u32::MAX.to_le_bytes());
        assert!(inspect(&bytes).is_err());
    }

    fn thin_fixture() -> [u8; 128] {
        let mut bytes = [0; 128];
        put(&mut bytes, 0, &0xfeed_facfu32.to_le_bytes());
        put(&mut bytes, 4, &0x0100_000cu32.to_le_bytes());
        put(&mut bytes, 12, &2u32.to_le_bytes());
        put(&mut bytes, 16, &1u32.to_le_bytes());
        put(&mut bytes, 20, &72u32.to_le_bytes());
        put(&mut bytes, 32, &0x19u32.to_le_bytes());
        put(&mut bytes, 36, &72u32.to_le_bytes());
        put(&mut bytes, 64, &4096u64.to_le_bytes());
        put(&mut bytes, 80, &128u64.to_le_bytes());
        put(&mut bytes, 92, &5u32.to_le_bytes());
        bytes
    }

    #[test]
    fn macho_checks_load_commands_and_file_backed_code() {
        let bytes = thin_fixture();
        assert_eq!(inspect(&bytes), Ok("Mach-O ARM64"));
        for truncated in [4, 27, 103, 127] {
            assert_eq!(
                inspect(&bytes[..truncated]),
                Err("Mach-O invalide ou incompatible")
            );
        }
        for (offset, invalid) in [(16, 2u32), (36, 0), (92, 3), (96, 1)] {
            let mut modified = bytes;
            put(&mut modified, offset, &invalid.to_le_bytes());
            assert!(inspect(&modified).is_err());
        }
    }

    #[test]
    fn universal_macho_checks_slice_ranges_and_cpu() {
        for wide in [false, true] {
            let mut bytes = [0; 256];
            let magic = if wide { 0xcafe_babfu32 } else { 0xcafe_babe };
            put(&mut bytes, 0, &magic.to_be_bytes());
            put(&mut bytes, 4, &1u32.to_be_bytes());
            put(&mut bytes, 8, &0x0100_000cu32.to_be_bytes());
            if wide {
                put(&mut bytes, 16, &128u64.to_be_bytes());
                put(&mut bytes, 24, &128u64.to_be_bytes());
            } else {
                put(&mut bytes, 16, &128u32.to_be_bytes());
                put(&mut bytes, 20, &128u32.to_be_bytes());
            }
            put(&mut bytes, 128, &thin_fixture());
            assert_eq!(inspect(&bytes), Ok("Mach-O universel"));
            assert!(inspect(&bytes[..255]).is_err());
            put(&mut bytes, 8, &0x0100_0007u32.to_be_bytes());
            assert!(inspect(&bytes).is_err());
        }
    }

    #[test]
    fn dmg_checks_footer_and_fork_ranges() {
        let mut bytes = [0; 528];
        let trailer = &mut bytes[16..];
        put(trailer, 0, b"koly");
        put(trailer, 4, &4u32.to_be_bytes());
        put(trailer, 8, &512u32.to_be_bytes());
        put(trailer, 32, &8u64.to_be_bytes());
        put(trailer, 216, &8u64.to_be_bytes());
        put(trailer, 224, &8u64.to_be_bytes());
        put(trailer, 492, &1u64.to_be_bytes());
        assert_eq!(inspect(&bytes), Ok("image disque DMG UDIF"));
        assert_eq!(inspect(&bytes[..527]), Err("DMG UDIF invalide"));
        assert_eq!(inspect(b"koly"), Err("DMG UDIF invalide"));
        put(&mut bytes, 16 + 216, &u64::MAX.to_be_bytes());
        assert_eq!(inspect(&bytes), Err("DMG UDIF invalide"));
    }

    #[test]
    fn elf_uses_the_native_loader_rules_and_distinguishes_unrecognized_files() {
        let mut bytes = [0; 124];
        put(&mut bytes, 0, b"\x7fELF\x02\x01\x01");
        put(&mut bytes, 16, &2u16.to_le_bytes());
        put(&mut bytes, 18, &183u16.to_le_bytes());
        put(&mut bytes, 20, &1u32.to_le_bytes());
        put(&mut bytes, 24, &0x10078u64.to_le_bytes());
        put(&mut bytes, 32, &64u64.to_le_bytes());
        put(&mut bytes, 52, &64u16.to_le_bytes());
        put(&mut bytes, 54, &56u16.to_le_bytes());
        put(&mut bytes, 56, &1u16.to_le_bytes());
        put(&mut bytes, 64, &1u32.to_le_bytes());
        put(&mut bytes, 68, &5u32.to_le_bytes());
        put(&mut bytes, 72, &120u64.to_le_bytes());
        put(&mut bytes, 80, &0x10078u64.to_le_bytes());
        put(&mut bytes, 96, &4u64.to_le_bytes());
        put(&mut bytes, 104, &4u64.to_le_bytes());
        assert_eq!(inspect(&bytes), Ok("ELF Ivoire AArch64"));
        assert_eq!(inspect(&bytes[..123]), Err("ELF Ivoire invalide"));
        put(&mut bytes, 18, &62u16.to_le_bytes());
        assert_eq!(inspect(&bytes), Err("ELF incompatible avec Ivoire"));
        assert_eq!(inspect(b"document texte"), Err("format inconnu"));
    }
}
