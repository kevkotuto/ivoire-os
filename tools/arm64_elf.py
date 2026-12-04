"""Inspect the pinned guest ELF using only the Python standard library."""
from pathlib import Path
import struct


KERNEL_BASE = 0xFFFFFF8000000000  # virtual address = KERNEL_BASE + physical address, for everything but the boot page
IMAGE_PA = 0x40080000


def require(condition, message):
    if not condition:
        raise ValueError(message)


class ELF:
    def __init__(self, path):
        self.data = Path(path).read_bytes()
        header = self.unpack("16sHHIQQQIHHHHHH", 0)
        ident, kind, machine, version, self.entry, phoff, shoff, _, ehsize, phsize, phnum, shsize, shnum, names = header
        require(ident[:7] == b"\x7fELF\x02\x01\x01", "expected little-endian ELF64")
        require((kind, machine, version, ehsize) == (2, 183, 1, 64), "expected AArch64 ET_EXEC")
        require(phsize == 56 and shsize == 64 and 0 < phnum < 128 and 0 < shnum < 4096, "invalid ELF tables")
        require(names < shnum, "invalid section names index")
        self.segments = [self.unpack("IIQQQQQQ", phoff + i * phsize) for i in range(phnum)]
        sections = [self.unpack("IIQQQQIIQQ", shoff + i * shsize) for i in range(shnum)]
        strings = self.slice(sections[names][4], sections[names][5])
        self.sections = {self.string(strings, item[0]): item for item in sections}
        self.symbols = {}
        self.symbol_records = {}
        for section in sections:
            if section[1] != 2:
                continue
            require(section[9] == 24 and section[5] % 24 == 0 and section[6] < shnum, "invalid symbol table")
            names_section = sections[section[6]]
            names_data = self.slice(names_section[4], names_section[5])
            for offset in range(section[4], section[4] + section[5], 24):
                name, info, _, index, value, size = self.unpack("IBBHQQ", offset)
                label = self.string(names_data, name)
                if not label:
                    continue
                require(index != 0, f"undefined symbol: {label}")
                if index < shnum or index == 0xfff1:  # Absolute linker boundary symbols are legal.
                    self.symbols[label] = value
                    self.symbol_records[label] = (value, size, index, info)
        self.section_list = sections

    def slice(self, offset, size):
        require(0 <= offset <= len(self.data) and 0 <= size <= len(self.data) - offset, "ELF range outside file")
        return self.data[offset:offset + size]

    def unpack(self, format, offset):
        size = struct.calcsize("<" + format)
        return struct.unpack("<" + format, self.slice(offset, size))

    @staticmethod
    def string(data, offset):
        require(offset < len(data), "string offset outside table")
        end = data.find(b"\0", offset)
        require(end >= 0, "unterminated ELF string")
        return data[offset:end].decode("ascii")

    def callers(self, target):
        """Names of the functions containing a direct `bl`/`b` to symbol `target` (static call graph, one level)."""
        text = self.sections[".text"]
        address, code = self.symbols.get(target), self.slice(text[4], text[5])
        if address is None:
            return set()
        functions = sorted((value, size, name) for name, (value, size, _, info) in self.symbol_records.items() if info & 15 == 2)
        found = set()
        for offset in range(0, len(code) - 3, 4):
            word = struct.unpack_from("<I", code, offset)[0]
            if word >> 26 not in (0b100101, 0b000101):  # BL, B
                continue
            immediate = word & 0x3ffffff
            if immediate >> 25:
                immediate -= 1 << 26
            if text[3] + offset + immediate * 4 == address:
                site = text[3] + offset
                found.update(name for value, size, name in functions if value <= site < value + max(size, 1))
        return found

    def value(self, address, size=8):
        for kind, _, offset, virtual, _, filesz, _, _ in self.segments:
            if kind == 1 and virtual <= address and address + size <= virtual + filesz:
                return int.from_bytes(self.slice(offset + address - virtual, size), "little")
        raise ValueError("initialized object is not backed by ELF file bytes")

    def inspect(self, scenario):
        loaded = [s for s in self.segments if s[0] == 1]
        require(len(loaded) == 4, "expected four load segments (boot, text, rodata, data)")
        require([s[1] for s in sorted(loaded, key=lambda s: s[4])] == [5, 5, 4, 6], "invalid load permissions or order")
        intervals = []
        for index, (kind, flags, offset, virtual, physical, filesz, memsz, alignment) in enumerate(sorted(loaded, key=lambda s: s[4])):
            require(IMAGE_PA <= physical < physical + memsz <= 0x40400000, "load outside the image window")
            # The boot page keeps its physical address as its virtual address; everything else is in the higher half.
            require(virtual - physical == (0 if index == 0 else KERNEL_BASE), "segment virtual/physical relation is wrong")
            require(filesz <= memsz and alignment > 0 and alignment & (alignment - 1) == 0, "invalid segment size/alignment")
            require(offset % alignment == virtual % alignment, "segment alignment mismatch")
            self.slice(offset, filesz)
            intervals.append((physical, physical + memsz))
        require(intervals[0][0] == IMAGE_PA and intervals[0][1] - intervals[0][0] <= 4096, "the boot page must start the image and fit in one page")
        require(all(a[1] <= b[0] for a, b in zip(intervals, intervals[1:])), "overlapping segments")
        require(all(s[0] not in (2, 3) for s in self.segments), "dynamic/interpreter segment forbidden")
        # Every allocated section lies in exactly one load segment, by virtual address.
        loaded_virtual = [(s[3], s[3] + s[6]) for s in loaded]
        for name, section in self.sections.items():
            if section[2] & 2:
                require(name in (".text.boot", ".text", ".rodata", ".data", ".bss", ".stack", ".exc_stack"), f"orphan allocated section: {name}")
                require(section[1] in (1, 8), "unexpected allocated section type")
                require(any(lo <= section[3] <= section[3] + section[5] <= hi for lo, hi in loaded_virtual), "section outside loaded segments")
            require(section[1] not in (4, 6, 9, 11), "relocations or dynamic tables forbidden")
        required = ("_start", "__image_start", "__image_end", "__data_start", "__data_end",
                    "__bss_start", "__bss_end", "__stack_bottom", "__stack_top", "__vectors", "__vectors_end",
                    "bss_probe_a", "bss_probe_b", "data_probe_a", "data_probe_b", "fatal_state", "console_state",
                    "__text_end", "__rodata_end", "__pgtbl_start", "__pgtbl_end", "__stack_guard", "__exc_guard", "__exc_bottom",
                    "__exc_top", "__emerg_bottom", "__emerg_top", "double_state", "__kernel_base", "__boot_start", "__boot_end",
                    "__boot_pgtbl_start", "__boot_pgtbl_end", "boot_l1_low", "boot_l1_high", "empty_ttbr0", "boot_sctlr", "ttbr1_switch")
        require(all(name in self.symbols for name in required), "required ELF symbols missing")
        # Only boot.S runs with the MMU off, and it lives alone in the boot page: no other function may sit at a low
        # address, and the boot page holds nothing but its own symbols. (Rust code always runs with the MMU on.)
        low_functions = {n for n, (v, _, _, i) in self.symbol_records.items() if i & 15 == 2 and v < KERNEL_BASE}
        require(low_functions <= {"_start", "boot_halt", "ttbr1_switch", "secondary_entry"}, f"unexpected code at a low address: {sorted(low_functions)}")
        for name, kind, flags in ((".text.boot", 1, 6), (".text", 1, 6), (".rodata", 1, 2), (".data", 1, 3),
                                 (".bss", 8, 3), (".stack", 8, 3), (".exc_stack", 8, 3)):
            require(name in self.sections, f"missing section {name}")
            section = self.sections[name]
            # rustc adds MERGE|STRINGS (.rodata) and GNU_RETAIN (KEEP): tolerate exactly those bits.
            require(section[1] == kind and section[2] & ~(0x10 | 0x20 | 0x200000) == flags, f"incorrect type/flags for {name}")
            holder = [s for s in loaded if s[3] <= section[3] and section[3] + section[5] <= s[3] + s[6]]
            require(len(holder) == 1, f"section not in exactly one segment: {name}")
            require(bool(holder[0][1] & 2) == bool(flags & 1) and bool(holder[0][1] & 1) == bool(flags & 4),
                    f"segment permissions contradict section: {name}")
        sym = self.symbols
        require(sym["__kernel_base"] == KERNEL_BASE, "KERNEL_BASE symbol mismatch")
        require(self.entry == sym["_start"] == sym["__boot_start"] == IMAGE_PA, "the entry must be the physical boot page")
        require(sym["__image_start"] == KERNEL_BASE + IMAGE_PA, "__image_start must be the virtual alias of the image base")
        boot, text = self.sections[".text.boot"], self.sections[".text"]
        require(boot[3] <= self.entry < boot[3] + boot[5] <= IMAGE_PA + 4096, "entry outside the boot page")
        require(sym["ttbr1_switch"] < IMAGE_PA + 4096 and sym["boot_halt"] < IMAGE_PA + 4096 and sym.get("secondary_entry", 0) < IMAGE_PA + 4096, "boot routines outside the boot page")
        require(text[3] >= KERNEL_BASE + IMAGE_PA + 4096, ".text must start after the boot page")
        require(sym["__vectors"] % 2048 == 0 and sym["__vectors_end"] - sym["__vectors"] == 2048, "invalid vector table")
        require(text[3] <= sym["__vectors"] < sym["__vectors_end"] <= text[3] + text[5], "vectors outside text")
        require(sym["__data_end"] <= sym["__bss_start"] < sym["__bss_end"] <= sym["__stack_guard"], "invalid data/BSS/stack bounds")
        require(all(sym[name] >= KERNEL_BASE for name in ("__text_end", "__rodata_end", "__data_start", "__bss_start", "__pgtbl_start",
                                                       "__stack_top", "__exc_top", "__emerg_top", "__image_end", "__vectors")),
                "kernel symbols must be higher-half addresses")
        # Kernel stack (SP_EL0) and exception stack (SP_EL1), each with an unmapped page below it, then the
        # emergency stack for nested faults. Guards are inside the image window but backed by no mapping.
        require(sym["__stack_guard"] + 4096 == sym["__stack_bottom"] and sym["__stack_top"] - sym["__stack_bottom"] == 65536, "invalid kernel stack")
        require(sym["__stack_top"] <= sym["__exc_guard"] and sym["__exc_guard"] + 4096 == sym["__exc_bottom"], "invalid exception stack guard")
        require(sym["__exc_top"] - sym["__exc_bottom"] == 16384, "invalid exception stack size")
        require(sym["__emerg_bottom"] == sym["__exc_top"] and sym["__emerg_top"] - sym["__emerg_bottom"] == 4096, "invalid emergency stack")
        require(sym["__emerg_top"] == sym["__image_end"] and sym["__image_end"] - KERNEL_BASE <= 0x40400000, "image end must follow the emergency stack inside the image window")
        require(all(sym[name] % 16 == 0 for name in ("__bss_start", "__bss_end", "__stack_bottom", "__stack_top", "__exc_top", "__emerg_top")), "unaligned memory bounds")
        # Permission regions never share a page; the five page tables are page aligned and inside the cleared BSS.
        require(all(sym[name] % 4096 == 0 for name in ("__text_end", "__rodata_end", "__data_start", "__stack_guard", "__stack_bottom", "__exc_guard",
                                                      "__exc_bottom", "__image_end", "__pgtbl_start", "__boot_pgtbl_start")), "permission regions, guards or tables not page aligned")
        require(sym["__boot_pgtbl_end"] - sym["__boot_pgtbl_start"] == 3 * 4096, "boot tables must be exactly three pages")
        require(sym["boot_l1_low"] == sym["__boot_pgtbl_start"] and sym["boot_l1_high"] == sym["boot_l1_low"] + 4096
                and sym["empty_ttbr0"] == sym["boot_l1_high"] + 4096, "boot table layout mismatch")
        require(sym["__bss_start"] <= sym["__boot_pgtbl_start"] and sym["__boot_pgtbl_end"] <= sym["__pgtbl_start"], "boot tables outside the cleared BSS")
        require(self.sections[".rodata"][3] == sym["__text_end"] and sym["__rodata_end"] == sym["__data_start"], "rodata bounds mismatch")
        require(self.sections[".rodata"][3] + self.sections[".rodata"][5] <= sym["__rodata_end"], "rodata overflows its pages")
        require(self.sections[".data"][3] == sym["__data_start"], ".data does not start its page")
        require(sym.get("PGTBL") == sym["__pgtbl_start"], "PGTBL is not placed at __pgtbl_start")
        require(sym["__pgtbl_end"] - sym["__pgtbl_start"] == 7 * 4096, "page tables must be exactly seven pages")
        require(sym["__bss_start"] <= sym["__pgtbl_start"] and sym["__pgtbl_end"] <= sym["__bss_end"], "page tables outside the cleared BSS")
        require(self.sections[".bss"][3] <= sym["__pgtbl_start"] < self.sections[".bss"][3] + self.sections[".bss"][5], "page tables outside .bss")
        for name in ("bss_probe_a", "bss_probe_b", "data_probe_a", "data_probe_b", "fatal_state", "console_state"):
            address, size, section_index, info = self.symbol_records[name]
            bss = name.startswith("bss_")
            require(section_index < len(self.section_list), f"object lacks a section: {name}")
            section = self.section_list[section_index]
            require(size == 8 and address % 8 == 0 and info & 15 == 1, f"invalid object {name}")
            require(section == self.sections[".bss" if bss else ".data"], f"object in wrong section: {name}")
            lo, hi = (sym["__bss_start"], sym["__bss_end"]) if bss else (sym["__data_start"], sym["__data_end"])
            require(lo <= address and address + 8 <= hi, f"object outside bounds: {name}")
            if not bss:
                expected = {"data_probe_a": 0x1122334455667788, "data_probe_b": 0x8877665544332211,
                            "fatal_state": 0x51afe001, "console_state": 0xc0110001}[name]
                require(self.value(address) == expected, f"invalid initializer: {name}")
        # trap.S (the BRK site) is linked for these scenarios only.
        brk_scenarios = ("test-trap", "test-double-fault", "test-exception-stack-overflow")
        if scenario in brk_scenarios:
            require("test_brk_site" in sym, "BRK site missing")
            require(text[3] <= sym["test_brk_site"] < text[3] + text[5], "BRK outside text")
            require(self.value(sym["test_brk_site"], 4) == 0xd4200840, "BRK site does not contain brk #0x42")
        else:
            require("test_brk_site" not in sym, "unexpected BRK injection")
        extra = {"test-trap": ("test_brk_site",),
                 "test-double-fault": ("test_brk_site", "fault_load_site"),
                 "test-exception-stack-overflow": ("test_brk_site", "overflow_site"),
                 "test-stack-overflow": ("overflow_site",),
                 "test-thread-stack-overflow": ("overflow_site",),
                 "test-fault-write-text": ("fault_store_site", "test_text_target"),
                 "test-fault-write-rodata": ("fault_store_site", "test_rodata_target"),
                 "witness-rodata-rw": ("fault_store_site", "test_rodata_target"),
                 "test-fault-exec-data": ("fault_call",),
                 "test-fault-wxn-exec": ("fault_call", "wxn_probe"),
                 "test-fault-unmapped": ("fault_load_site",),
                 "test-fault-write-dtb": ("fault_store_site",),
                 "test-fault-past-dtb": ("fault_load_site",),
                 "test-fault-stack-guard": ("fault_store_site",),
                 "test-fault-stack-top-guard": ("fault_store_site",),
                 "test-fault-null": ("fault_load_site",),
                 "test-fault-low-identity": ("fault_load_site",)}.get(scenario, ())
        # faults.S is linked as one unit for every fault scenario, so its symbols come as a family.
        assembly = {"fault_store_site", "fault_load_site", "fault_call", "test_text_target", "overflow_site"}
        uses_faults = scenario in ("test-fault-write-text", "test-fault-write-rodata", "witness-rodata-rw",
                                   "test-fault-exec-data", "test-fault-wxn-exec", "test-fault-unmapped", "test-fault-null",
                                   "test-fault-write-dtb", "test-fault-past-dtb", "test-fault-low-identity", "test-fault-stack-guard",
                                   "test-fault-stack-top-guard", "test-stack-overflow", "test-thread-stack-overflow", "test-double-fault", "test-exception-stack-overflow")
        require(all(name in sym for name in extra), "scenario symbols missing")
        require(all((name in sym) == uses_faults for name in assembly), "fault-injection assembly present or missing unexpectedly")
        specific = {"test_rodata_target", "wxn_probe"}
        require(not (specific - set(extra)) & set(sym), "unexpected fault-injection symbols in this scenario")
        if "test_text_target" in extra:
            require(text[3] <= sym["test_text_target"] < sym["__text_end"], "write-to-text target outside text")
        if "test_rodata_target" in extra:
            require(sym["__text_end"] <= sym["test_rodata_target"] < sym["__rodata_end"], "rodata target outside rodata")
        if "wxn_probe" in extra:
            probe = sym["wxn_probe"]
            require(probe % 4096 == 0 and sym["__data_start"] <= probe and probe + 4096 <= sym["__data_end"], "WXN probe page misplaced")
            require(self.value(probe, 4) == 0xd65f03c0, "WXN probe does not contain ret")
        return {name: sym[name] for name in (*required, *extra)}
