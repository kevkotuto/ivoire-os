"""Inspect the guest's active PC page tables independently of its own fault handler."""
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile
import time

PAGE = 4096
ENTRY_COUNT = 512
PRESENT = 1
WRITABLE = 1 << 1
ACCESSED = 1 << 5
DIRTY = 1 << 6
NX = 1 << 63
FRAME = 0x000f_ffff_ffff_f000
IMAGE_BASE = 1 << 20
IMAGE_LIMIT = PAGE * ENTRY_COUNT
GUARD_AND_STACK = 5 * PAGE
ELF_HEADER = struct.Struct("<16sHHIIIIIHHHHHH")
PROGRAM_HEADER = struct.Struct("<8I")


def image_pages(image):
    """Reconstitue les pages du profil Multiboot à partir de ses trois PT_LOAD."""
    data = image.read_bytes()
    if len(data) < ELF_HEADER.size:
        raise ValueError("en-tête ELF tronqué")
    ident, kind, machine, version, entry, phoff, _, _, ehsize, entsize, count, *_ = (
        ELF_HEADER.unpack_from(data)
    )
    if (ident[:7] != b"\x7fELF\x01\x01\x01" or (kind, machine, version) != (2, 3, 1)
            or ehsize != ELF_HEADER.size):
        raise ValueError("exécutable ELF32 i386 attendu")
    if (entsize != PROGRAM_HEADER.size or count != 3 or phoff < ehsize
            or phoff + count * entsize > len(data)):
        raise ValueError("table des segments ELF invalide")

    pages = {}
    next_page = IMAGE_BASE
    for index, required_flags in enumerate((5, 4, 6)):
        kind, offset, va, pa, file_size, mem_size, flags, align = (
            PROGRAM_HEADER.unpack_from(data, phoff + index * entsize)
        )
        end = va + mem_size
        if kind != 1 or flags != required_flags:
            raise ValueError("segments PT_LOAD RX, R et RW attendus dans cet ordre")
        if va != next_page or pa != va or not mem_size or end > IMAGE_LIMIT:
            raise ValueError(f"plage mémoire invalide du segment ELF {index}")
        if (file_size > mem_size or offset + file_size > len(data)
                or offset % PAGE != va % PAGE
                or (align > 1 and (align & (align - 1) or (va - offset) % align))):
            raise ValueError(f"plage fichier invalide du segment ELF {index}")
        if index == 0 and not va <= entry < va + file_size:
            raise ValueError("point d’entrée hors du code ELF")
        if index == 2 and (end % PAGE or mem_size < file_size + GUARD_AND_STACK):
            raise ValueError("garde et pile hors de la zone RW sans données fichier")

        for page in range(va, end, PAGE):
            pages[page] = flags
        next_page = (end + PAGE - 1) & -PAGE
    del pages[next_page - GUARD_AND_STACK]
    return pages


def read_entries(memory, table, count):
    offset = table - IMAGE_BASE
    if table % PAGE or offset < 0 or offset + count * 8 > len(memory):
        raise ValueError("table active hors image")
    return struct.unpack_from(f"<{count}Q", memory, offset)


def verify_tables(memory, cr3, bits, expected):
    levels = {32: (4, ENTRY_COUNT, ENTRY_COUNT), 64: (ENTRY_COUNT,) * 4}.get(bits)
    if levels is None:
        raise ValueError(f"profil PC inconnu {bits}")

    # Une seule branche depuis CR3, avec une table RW distincte à chaque niveau.
    tables = set()
    address = cr3
    for count in levels[:-1]:
        parent, *unused = read_entries(memory, address, count)
        if address in tables or expected.get(address) != 6:
            raise ValueError(f"table en double ou hors des pages RW {address:#x}")
        tables.add(address)
        if any(word & PRESENT for word in unused):
            raise ValueError("alias présent hors de la première branche")
        # En PAE 32 bits, R/W est réservé dans le PDPTE. QEMU TCG peut y
        # positionner le bit 5 comme dans les autres niveaux.
        required = PRESENT if count == 4 else PRESENT | WRITABLE
        allowed = FRAME | required | ACCESSED
        if parent & required != required or parent & ~allowed:
            raise ValueError("droits incorrects ou page géante dans la hiérarchie")
        address = parent & FRAME

    entries = read_entries(memory, address, levels[-1])
    if address in tables or expected.get(address) != 6:
        raise ValueError(f"table en double ou hors des pages RW {address:#x}")
    mapped = 0
    for index, word in enumerate(entries):
        va = index * PAGE
        flags = expected.get(va)
        if flags is None:
            if word & PRESENT:
                raise ValueError(f"page inattendue présente {va:#x}")
            continue
        if not word & PRESENT:
            raise ValueError(f"page requise absente {va:#x}")
        required = va | PRESENT
        if flags & 2:
            required |= WRITABLE
        if not flags & 1:
            required |= NX
        if word & ~(ACCESSED | DIRTY) != required:
            raise ValueError(f"droits ou adresse de page incorrects {va:#x}")
        mapped += 1
    if mapped != len(expected):
        raise ValueError("nombre de pages incorrect")
    return mapped


def paging_root(regs, bits):
    values = {name: int(value, 16) for name, value in
              re.findall(r"\b(CR0|CR3|CR4|EFER)=([0-9a-fA-F]+)\b", regs)}
    if values.keys() != {"CR0", "CR3", "CR4", "EFER"}:
        raise ValueError("registres de pagination QEMU incomplets")

    cr0_required = (1 << 31) | (1 << 16) | 1  # PG, WP, PE
    if values["CR0"] & cr0_required != cr0_required:
        raise ValueError("pagination ou protection en écriture superviseur inactive")
    pae, la57 = 1 << 5, 1 << 12
    if values["CR4"] & (pae | la57) != pae:
        raise ValueError("mode de pagination CR4 incorrect")
    nxe, long_mode = 1 << 11, (1 << 10) | (1 << 8)
    efer_required = nxe | (long_mode if bits == 64 else 0)
    if values["EFER"] & (nxe | long_mode) != efer_required:
        raise ValueError("NX ou mode long EFER incorrect")
    return values["CR3"]


def inspect(qemu_args, image, bits):
    expected = image_pages(image)
    with tempfile.TemporaryDirectory(dir=image.parent) as directory:
        console = Path(directory) / "console"
        dump = Path(directory) / "pages"
        args = [*qemu_args, "-debugcon", f"file:{console}", "-qmp", "stdio"]
        with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, text=True) as guest:
            try:
                deadline = time.monotonic() + 15
                while not (console.exists() and b"PASS demarrage PC\n" in console.read_bytes()):
                    if guest.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError("arrêt du PC avant la capture des tables")
                    time.sleep(0.02)
                requests = [
                    {"execute": "qmp_capabilities"},
                    {"execute": "stop"},
                    {"execute": "human-monitor-command", "arguments": {"command-line": "info registers"}, "id": "regs"},
                    {"execute": "pmemsave", "arguments": {"val": IMAGE_BASE, "size": IMAGE_LIMIT - IMAGE_BASE, "filename": str(dump)}},
                    {"execute": "quit"},
                ]
                output, errors = guest.communicate("\n".join(map(json.dumps, requests)) + "\n", timeout=10)
            finally:
                if guest.poll() is None:
                    guest.kill()
        replies = [json.loads(line) for line in output.splitlines()]
        if guest.returncode or any("error" in r for r in replies):
            raise RuntimeError(f"échec QMP : {errors} {replies}")
        regs = next(r["return"] for r in replies if r.get("id") == "regs")
        return verify_tables(dump.read_bytes(), paging_root(regs, bits), bits, expected)
