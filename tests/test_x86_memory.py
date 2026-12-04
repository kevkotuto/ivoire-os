"""Exerce le parseur de la carte mémoire sur l'hôte et au démarrage QEMU."""
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from tools.x86 import OUTPUT, ROOT, SOURCE, boot, build, linker


MUTATIONS = {
    "magie": ("xor %eax, %eax", "REFUS MULTIBOOT"),
    "carte absente": ("andl $~(1 << 6), (%ebx)", "REFUS MEMOIRE"),
    "adresse débordante": ("movl $0xfffffff0, 48(%ebx)", "REFUS MEMOIRE"),
    "carte tronquée": ("subl $1, 44(%ebx)", "REFUS MEMOIRE"),
    # Remplace l'entrée basse de QEMU par une zone réservée d'un octet au sommet
    # de la pile. L'entrée disponible d'origine au-dessus de 1 Mio reste intacte.
    "pile recouverte": ("""
    mov 48(%ebx), %ecx
    movl $(stack_top - 1), 4(%ecx)
    movl $0, 8(%ecx)
    movl $1, 12(%ecx)
    movl $0, 16(%ecx)
    movl $2, 20(%ecx)
""", "REFUS MEMOIRE"),
}


class PcMemoryMap(unittest.TestCase):
    def test_multiboot_memory_map_parser(self):
        OUTPUT.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=OUTPUT) as directory:
            test = Path(directory) / "memory_map_test"
            subprocess.run(["clang", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror",
                            "-I", SOURCE, SOURCE / "memory_map.c",
                            ROOT / "tests/x86_memory_map.c", "-o", test], check=True)
            subprocess.run([test], check=True)

    def test_multiboot_rejections_under_qemu(self):
        lld = linker()
        OUTPUT.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=OUTPUT, prefix="memory-") as directory:
            work = Path(directory)
            source = work / "probe.S"
            probe = work / "probe.o"
            image = work / "probe.elf"
            for bits, emulator, cpu in (
                (32, "i386", "qemu32,+pae,+nx"),
                (64, "x86_64", "qemu64,+pae,+nx"),
            ):
                qemu = shutil.which("qemu-system-" + emulator)
                self.assertIsNotNone(qemu, f"QEMU absent pour {emulator}")
                normal = build(bits, lld, output=work)
                objects = [normal.with_name(name + ".o")
                           for name in ("boot", "protections", "memory_map", "pci_net")]
                for scenario, (mutation, message) in MUTATIONS.items():
                    with self.subTest(bits=bits, scenario=scenario):
                        source.write_text(f".text\n.code32\n.global probe\nprobe:\n"
                                          f"    {mutation}\n    jmp _start\n")
                        subprocess.run(["clang", "--target=i386-none-elf",
                                        "-c", source, "-o", probe], check=True)
                        subprocess.run([lld, "-flavor", "gnu", "-m", "elf_i386",
                                        "--fatal-warnings", "--no-undefined", "-T",
                                        SOURCE / "linker.ld", "-e", "probe", *objects,
                                        probe, "-o", image], check=True)
                        boot(qemu, image, cpu, [message], 35)
