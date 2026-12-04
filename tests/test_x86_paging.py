"""Contrats du lecteur ELF et de la vérification des tables PC, sans QEMU."""
from pathlib import Path
import struct
import tempfile
import unittest

from tools.x86_paging import IMAGE_BASE, IMAGE_LIMIT, NX, PAGE, image_pages, paging_root, verify_tables


def elf_image():
    data = bytearray(4 * PAGE)
    ident = b"\x7fELF\x01\x01\x01" + bytes(9)
    struct.pack_into("<16sHHIIIIIHHHHHH", data, 0, ident, 2, 3, 1,
                     IMAGE_BASE + 8, 52, 0, 0, 52, 32, 3, 0, 0, 0)
    segments = [(PAGE, IMAGE_BASE, 128, 128, 5),
                (2 * PAGE, IMAGE_BASE + PAGE, 256, 256, 4),
                (3 * PAGE, IMAGE_BASE + 2 * PAGE, 8, 9 * PAGE, 6)]
    for index, (offset, address, file_size, mem_size, flags) in enumerate(segments):
        struct.pack_into("<8I", data, 52 + 32 * index, 1, offset, address, address,
                         file_size, mem_size, flags, PAGE)
    return data


def memory_and_pages(bits):
    expected = {IMAGE_BASE: 5, IMAGE_BASE + PAGE: 4}
    expected.update({IMAGE_BASE + i * PAGE: 6 for i in (2, 3, 4, 5, 7, 8, 9, 10)})
    memory = bytearray(IMAGE_LIMIT - IMAGE_BASE)
    frames = [IMAGE_BASE + i * PAGE for i in range(2, 5 if bits == 32 else 6)]
    for index, address in enumerate(frames[:-1]):
        flags = 0x21 if bits == 32 and index == 0 else 0x23
        struct.pack_into("<Q", memory, address - IMAGE_BASE, frames[index + 1] | flags)
    for address, flags in expected.items():
        state = {5: 0x21, 4: NX | 0x21, 6: NX | 0x63}[flags]
        struct.pack_into("<Q", memory, frames[-1] - IMAGE_BASE + address // PAGE * 8,
                         address | state)
    return memory, frames, expected


class PcElf(unittest.TestCase):
    def read_pages(self, data):
        with tempfile.TemporaryDirectory() as directory:
            image = Path(directory) / "image.elf"
            image.write_bytes(data)
            return image_pages(image)

    def test_rounding_and_stack_guard(self):
        _, _, expected = memory_and_pages(32)
        self.assertEqual(self.read_pages(elf_image()), expected)

    def test_truncated_headers(self):
        data = elf_image()
        for size in (7, 51, 147):
            with self.subTest(size=size), self.assertRaises(ValueError):
                self.read_pages(data[:size])

    def test_bad_headers_segments_and_guard(self):
        for offset, fmt, value in [
            (18, "H", 62),          # machine x86-64 dans l’en-tête ELF32
            (24, "I", IMAGE_BASE + 128),  # entrée hors du code chargé
            (28, "I", 48),          # table chevauchant l’en-tête
            (42, "H", 16),          # entrée de segment tronquée
            (44, "H", 4),           # segment supplémentaire
            (52 + 24, "I", 7),      # segment code accessible en écriture
            (84 + 8, "I", IMAGE_BASE),  # segments qui se chevauchent
            (84 + 4, "I", 2 * PAGE + 1),  # décalage de fichier non congruent
            (84 + 16, "I", 257),    # plus de données sur disque qu’en mémoire
            (84 + 28, "I", 3),      # alignement qui n’est pas une puissance de deux
            (116 + 12, "I", IMAGE_BASE),  # adresse physique différente
            (116 + 4, "I", 4 * PAGE),  # données au-delà du fichier
            (116 + 20, "I", IMAGE_LIMIT),  # segment au-delà de la table PC
            (116 + 20, "I", 4 * PAGE),  # garde ou pile hors de la zone RW
            (116 + 20, "I", 5 * PAGE),  # données fichier dans la garde
            (116 + 20, "I", 9 * PAGE - 1),  # sommet de pile non aligné
        ]:
            with self.subTest(offset=offset, value=value), self.assertRaises(ValueError):
                data = elf_image()
                struct.pack_into("<" + fmt, data, offset, value)
                self.read_pages(data)


class PcTables(unittest.TestCase):
    def test_both_paging_modes_accept_hardware_accessed_dirty_bits(self):
        for bits in (32, 64):
            with self.subTest(bits=bits):
                memory, frames, expected = memory_and_pages(bits)
                self.assertEqual(verify_tables(memory, frames[0], bits, expected), len(expected))

    def test_rejects_unexpected_or_inconsistent_leaf_pages(self):
        for bits in (32, 64):
            for address, entry in [
                (0, 1),
                (IMAGE_BASE + 6 * PAGE, IMAGE_BASE + 6 * PAGE | 1),
                (IMAGE_BASE, 0),
                (IMAGE_BASE, IMAGE_BASE | 3),
                (IMAGE_BASE, IMAGE_BASE | 5),
                (IMAGE_BASE, IMAGE_BASE | 1 | NX),
                (IMAGE_BASE, IMAGE_BASE | 1 | (1 << 52)),
                (IMAGE_BASE, IMAGE_BASE + PAGE | 1),
                (IMAGE_BASE + PAGE, IMAGE_BASE + PAGE | 1),
            ]:
                with self.subTest(bits=bits, address=address, entry=entry), self.assertRaises(ValueError):
                    memory, frames, expected = memory_and_pages(bits)
                    struct.pack_into("<Q", memory, frames[-1] - IMAGE_BASE + address // PAGE * 8,
                                     entry)
                    verify_tables(memory, frames[0], bits, expected)

    def test_rejects_unexpected_branches_and_bad_table_entries(self):
        for bits in (32, 64):
            memory, frames, expected = memory_and_pages(bits)
            root_offset = frames[0] - IMAGE_BASE
            second_offset = frames[1] - IMAGE_BASE
            for offset, entry in [
                (root_offset + (3 if bits == 32 else 511) * 8, frames[1] | 1),
                (second_offset + 511 * 8, frames[-1] | 1),
                (root_offset, frames[0] | (1 if bits == 32 else 3)),
                (root_offset, IMAGE_LIMIT | (1 if bits == 32 else 3)),
                (root_offset, frames[1] | (3 if bits == 32 else 1)),
                (second_offset, frames[2] | 0x83),
                (second_offset, frames[2] | 7),
                (second_offset, frames[2] | 3 | NX),
            ]:
                with self.subTest(bits=bits, offset=offset, entry=entry), self.assertRaises(ValueError):
                    broken = memory.copy()
                    struct.pack_into("<Q", broken, offset, entry)
                    verify_tables(broken, frames[0], bits, expected)
            with self.assertRaises(ValueError):
                verify_tables(memory[:frames[-1] - IMAGE_BASE + 8], frames[0], bits, expected)
            with self.assertRaises(ValueError):
                verify_tables(memory, frames[0] + 8, bits, expected)


class PcRegisters(unittest.TestCase):
    def test_accepts_both_modes(self):
        for bits, efer in ((32, "0800"), (64, "0d00")):
            with self.subTest(bits=bits):
                regs = f"CR0=80010011 CR3=00105000 CR4=00000020\nEFER={efer}"
                self.assertEqual(paging_root(regs, bits), 0x105000)

    def test_rejects_registers_inconsistent_with_page_permissions(self):
        correct = "CR0=80010011 CR3=00105000 CR4=00000020\nEFER=0800"
        for value, replacement in [("80010011", "80000011"),
                                   ("80010011", "00010011"),
                                   ("00000020", "00000000"),
                                   ("00000020", "00001020"),
                                   ("EFER=0800", "EFER=0000"),
                                   ("EFER=0800", "EFER=0d00"),
                                   ("EFER=0800", "")]:
            with self.subTest(replacement=replacement), self.assertRaises(ValueError):
                paging_root(correct.replace(value, replacement), 32)
        with self.assertRaises(ValueError):
            paging_root(correct, 64)
