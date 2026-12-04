"""Démonstration PE32+ x86-64 en CPL3 sous QEMU."""
import shutil
import struct
import subprocess
import tempfile
import unittest
from pathlib import Path

from tools import x86


CPU = "qemu64,+pae,+nx"
KERNEL_TRANSCRIPT = ["MODE 64", *x86.PROTECTIONS[:-1]]
STATE_PROBE = x86.ROOT / "tests/fixtures/x86-user-initial.S"


class PcPeUser(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        x86.OUTPUT.mkdir(parents=True, exist_ok=True)
        directory = cls.enterClassContext(
            tempfile.TemporaryDirectory(dir=x86.OUTPUT, prefix="pe-user-"))
        cls.directory = Path(directory)
        cls.qemu = shutil.which("qemu-system-x86_64")
        if not cls.qemu:
            raise RuntimeError("QEMU x86-64 absent")
        cls.lld = x86.linker()
        cls.kernel = x86.build(64, cls.lld, output=cls.directory, pe_user=True)
        cls.arithmetic = cls.compile_pe("arith", "c", """
unsigned entry(void) {
    volatile unsigned seed = 19;
    return seed * 7 + 11;
}
""")

    @classmethod
    def compile_pe(cls, name, suffix, code):
        source = cls.directory / f"{name}.{suffix}"
        source.write_text(code)
        obj = source.with_suffix(".obj")
        exe = source.with_suffix(".exe")
        subprocess.run(["clang", "--target=x86_64-pc-windows-msvc",
                        "-ffreestanding", "-fno-stack-protector",
                        "-fno-asynchronous-unwind-tables", "-Oz", "-c", source, "-o", obj],
                       check=True)
        subprocess.run([cls.lld, "-flavor", "link", "/entry:entry", "/subsystem:console",
                        "/nodefaultlib", "/fixed", "/base:0x400000", "/filealign:512",
                        "/timestamp:0", f"/out:{exe}", obj], check=True)
        return exe

    def check_guest(self, module, lines, status):
        x86.boot(self.qemu, self.kernel, CPU, lines, status, module=module)

    def test_arithmetic_and_actual_privilege_level(self):
        self.check_guest(self.arithmetic, [*KERNEL_TRANSCRIPT, "PE CPL3 retour=0x00000090"], 33)
        privilege = self.compile_pe("privilege", "S", """
.text
.global entry
entry:
    xor %eax, %eax
    mov %cs, %ax
    and $3, %eax
    ret
""")
        self.check_guest(privilege, [*KERNEL_TRANSCRIPT, "PE CPL3 retour=0x00000003"], 33)

    def test_initial_user_memory_and_registers(self):
        kernel = x86.build(64, self.lld, output=self.directory, pe_user=True, sanitize_test=True)
        module = self.compile_pe("initial-state", "S", STATE_PROBE.read_text())
        x86.boot(self.qemu, kernel, CPU, [*KERNEL_TRANSCRIPT, "PE CPL3 retour=0x0000005a"],
                 33, module=module)

    def test_user_memory_and_interfaces_are_restricted(self):
        for name, instructions, diagnostic in [
            ("kernel_read", "movl 0x100000, %eax", "PE CPL3 faute page code=0x00000005"),
            ("code_write", "movb $0x90, 0x401000", "PE CPL3 faute page code=0x00000007"),
            ("guard_read", "movl 0x402000, %eax", "PE CPL3 faute page code=0x00000004"),
            ("stack_exec", "lea -8(%rsp), %rax\n    movb $0xc3, (%rax)\n    jmp *%rax",
             "PE CPL3 faute page code=0x00000015"),
            ("io", "mov $0x41, %al\n    outb %al, $0xe9", "EXCEPTION PC vecteur=0x0d"),
            ("privileged_gate", "int $14", "EXCEPTION PC vecteur=0x0d"),
            ("syscall", "syscall", "EXCEPTION PC vecteur=0x06"),
            # qemu64 annonce AMD : SYSENTER est invalide en mode long.
            ("sysenter", "sysenter", "EXCEPTION PC vecteur=0x06"),
        ]:
            with self.subTest(name=name):
                module = self.compile_pe(name, "S", f".text\n.global entry\nentry:\n    {instructions}\n    ret\n")
                self.check_guest(module, [*KERNEL_TRANSCRIPT, diagnostic], 39)
        direct_exit = self.compile_pe("direct_exit", "S", ".text\n.global entry\nentry:\n    int $0x80\n")
        self.check_guest(direct_exit, [*KERNEL_TRANSCRIPT, "ECHEC PORTE PE"], 37)

    def test_refuse_missing_and_unsupported_modules(self):
        self.check_guest(None, ["REFUS MODULE PE"], 35)
        data = self.arithmetic.read_bytes()
        pe, = struct.unpack_from("<I", data, 60)
        optional = pe + 24
        section = optional + 240
        samples = [("truncated", data[:-1])]
        for name, offset, fmt, value in [
            ("other_cpu", pe + 4, "H", 0x14c),
            ("entry_outside_code", optional + 16, "I", 0x1fff),
            ("has_imports", optional + 112 + 8, "I", 0x1000),
            ("has_relocations", optional + 112 + 5 * 8, "I", 0x1000),
            ("writable_code", section + 36, "I", 0xe0000020),
            ("overflowing_file_range", section + 20, "I", 0xfffffff0),
        ]:
            modified = bytearray(data)
            struct.pack_into("<" + fmt, modified, offset, value)
            samples.append((name, modified))
        for name, modified in samples:
            with self.subTest(name=name):
                module = self.directory / f"{name}.exe"
                module.write_bytes(modified)
                self.check_guest(module, ["REFUS MODULE PE"], 35)
