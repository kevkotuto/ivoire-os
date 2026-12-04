"""Independent decoder for the guest's stage-1 descriptors (4 KiB granule, 39-bit TTBR0 space).

Written from the ARMv8-A descriptor format and deliberately sharing nothing with the Rust
builder or walker: tests compare the Rust-built tables against intent expressed here.
"""
import struct

PAGE = 4096
RAM_BASE = 0x40000000
RAM_END = 0x48000000
UART = 0x09000000
GICD = 0x08000000
GICC = 0x08010000
TABLES = 7


def read_tables(blob):
    """Seven 4 KiB tables -> list of 7 lists of 512 little-endian descriptors."""
    if len(blob) != TABLES * PAGE:
        raise ValueError("expected exactly seven table pages")
    return [list(struct.unpack_from("<512Q", blob, i * PAGE)) for i in range(TABLES)]


def decode_descriptor(descriptor, level):
    """('invalid',) | ('table', address) | ('leaf', output address, flags dict)."""
    kind = descriptor & 3
    if kind in (0, 2):
        return ("invalid",)
    if kind == 1 and level == 3:
        return ("invalid",)
    if kind == 3 and level < 3:
        if descriptor >> 59:
            raise ValueError("table attributes restrict lower levels")
        return ("table", descriptor & 0x0000FFFFFFFFF000)
    size_bits = 12 if level == 3 else 21
    flags = {
        "attr": (descriptor >> 2) & 7, "ap": (descriptor >> 6) & 3, "sh": (descriptor >> 8) & 3,
        "af": (descriptor >> 10) & 1, "pxn": (descriptor >> 53) & 1, "uxn": (descriptor >> 54) & 1,
    }
    return ("leaf", descriptor & 0x0000FFFFFFFFF000 & ~((1 << size_bits) - 1), flags)


KERNEL_BASE = 0xFFFFFF8000000000


def translate(tables, base, va, ttbr0=False):
    """Translate a full 64-bit virtual address through the dumped tables placed at physical `base`.

    Bits 63:39 all ones select TTBR1 (the dumped tables), all zeros select TTBR0 (the same tables when `ttbr0` is true, the
    transitional identity view; otherwise TTBR0 points at the empty page: translation fault at level 1), anything else
    is non-canonical: level 0.
    Returns ('fault', level) or ('map', pa, flags, level)."""
    top = va >> 39
    if top == (1 << 25) - 1:
        va &= (1 << 39) - 1
    elif top == 0 and not ttbr0:
        return ("fault", 1)
    elif top != 0:
        return ("fault", 0)
    address = base
    for level in (1, 2, 3):
        index = (va >> (39 - 9 * level)) & 511
        table = (address - base) // PAGE
        if not 0 <= table < TABLES or address % PAGE:
            raise ValueError("table pointer outside the table pages")
        decoded = decode_descriptor(tables[table][index], level)
        if decoded[0] == "invalid":
            return ("fault", level)
        if decoded[0] == "table":
            address = decoded[1]
            continue
        size_bits = 12 if level == 3 else 21
        return ("map", decoded[1] | (va & ((1 << size_bits) - 1)), decoded[2], level)
    raise ValueError("unreachable")


def permission(flags):
    """Human-level permission of a leaf: 'rx', 'ro', 'rw', 'rw-probe' or 'device'."""
    writable = flags["ap"] == 0
    if flags["af"] != 1:
        raise ValueError("access flag clear")
    if flags["attr"] == 0:
        if not (writable and flags["pxn"] and flags["uxn"] and flags["sh"] == 0):
            raise ValueError("unexpected device attributes")
        return "device"
    if flags["attr"] != 1 or flags["sh"] != 3 or flags["ap"] not in (0, 2):
        raise ValueError("unexpected normal-memory attributes")
    if not writable and not flags["pxn"]:
        return "rx"
    if not writable:
        return "ro"
    return "rw" if flags["pxn"] else "rw-probe"


def expected_permission(address, text, rodata_end, probe=None, rodata_writable=False, guards=(), dtb_end=RAM_BASE):
    """Intent for the memory map, stated independently of the Rust code."""
    page = address & ~(PAGE - 1)
    if page in (UART, GICD, GICC):
        return "device"
    if RAM_BASE <= page < dtb_end:
        return "ro"  # the DTB pages: read-only, never executable
    if not RAM_BASE <= page < RAM_END or page < 0x40080000 or page in guards:
        return None
    if text[0] <= page < text[1]:
        return "rx"
    if text[1] <= page < rodata_end:
        return "rw" if rodata_writable else "ro"
    if probe is not None and page == probe:
        return "rw-probe"
    return "rw"
