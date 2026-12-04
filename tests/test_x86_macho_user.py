"""Exécute un Mach-O statique Apple dans le profil CPL3 x86-64."""
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from tests.test_x86_pe_user import CPU, KERNEL_TRANSCRIPT, STATE_PROBE
from tools import x86


@unittest.skipUnless(sys.platform == "darwin", "Les fixtures statiques exigent l'éditeur de liens Apple.")
class PcMachUser(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        x86.OUTPUT.mkdir(parents=True, exist_ok=True)
        folder = cls.enterClassContext(tempfile.TemporaryDirectory(dir=x86.OUTPUT, prefix="macho-user-"))
        cls.directory = Path(folder)
        cls.qemu = shutil.which("qemu-system-x86_64")
        if not cls.qemu:
            raise RuntimeError("QEMU x86-64 absent")
        cls.lld = x86.linker()
        cls.kernel = x86.build(64, cls.lld, output=cls.directory, macho_user=True)
        cls.arith_object = cls.compile("arith", "x86_64", """
unsigned entry(void) {
    volatile unsigned seed = 23;
    return seed * 3 + 4;
}
""")
        cls.executable = cls.link("arith", cls.arith_object)

    @classmethod
    def compile(cls, name, arch, code, suffix="c"):
        source = cls.directory / f"{name}.{suffix}"
        source.write_text(code)
        obj = source.with_suffix(".o")
        subprocess.run(["clang", f"--target={arch}-apple-macos11",
                        "-ffreestanding", "-fno-stack-protector",
                        "-fno-asynchronous-unwind-tables", "-Oz", "-c", source, "-o", obj],
                       check=True)
        return obj

    @classmethod
    def link(cls, name, obj, *, arch="x86_64", kind="static"):
        exe = cls.directory / name
        link = ["/usr/bin/ld"] if kind == "static" else [cls.lld, "-flavor", "darwin"]
        common = ["-arch", arch, "-platform_version", "macos", "11", "11"]
        if kind == "dylib":
            mode = ["-dylib"]
        elif kind == "dynamic":
            mode = ["-e", "_entry"]
        else:
            mode = ["-static", "-e", "_entry"]
            if arch == "x86_64":
                mode += ["-no_pie", "-pagezero_size", "0x401000"]
        subprocess.run([*link, *common, *mode, "-o", exe, obj], check=True)
        return exe

    def boot(self, file, lines, expected_status):
        x86.boot(self.qemu, self.kernel, CPU, lines, expected_status, module=file)

    def test_static_executable_and_privilege_oracle(self):
        self.boot(self.executable, [*KERNEL_TRANSCRIPT, "Mach-O CPL3 retour=0x00000049"], 33)
        oracle = self.compile("privilege", "x86_64", """
unsigned entry(void) {
    unsigned short selector;
    __asm__ volatile ("mov %%cs, %0" : "=r"(selector));
    return selector & 3;
}
""")
        self.boot(self.link("privilege", oracle),
                  [*KERNEL_TRANSCRIPT, "Mach-O CPL3 retour=0x00000003"], 33)

    def test_initial_user_memory_and_registers(self):
        kernel = x86.build(64, self.lld, output=self.directory, macho_user=True, sanitize_test=True)
        obj = self.compile("initial-state", "x86_64", STATE_PROBE.read_text(), suffix="S")
        module = self.link("initial-state", obj)
        x86.boot(self.qemu, kernel, CPU, [*KERNEL_TRANSCRIPT, "Mach-O CPL3 retour=0x0000005a"],
                 33, module=module)

    def test_other_macho_variants_are_refused(self):
        arm = self.compile("arm", "arm64", "unsigned entry(void) { return 73; }")
        unsupported = [
            self.link("executable-arm", arm, arch="arm64"),
            self.link("library.dylib", self.arith_object, kind="dylib"),
            self.link("dynamic-executable", self.arith_object, kind="dynamic"),
        ]
        for file in unsupported:
            with self.subTest(file=file.name):
                self.boot(file, ["REFUS MODULE Mach-O"], 35)

    def test_inconsistent_load_commands_are_refused(self):
        original = self.executable.read_bytes()
        commands = {}
        cursor = 32
        count, = struct.unpack_from("<I", original, 16)
        for _ in range(count):
            command, length = struct.unpack_from("<II", original, cursor)
            commands[command] = cursor
            cursor += length

        for name, offset, encoding, value in [
            ("command_size", 36, "I", 0xfffffff8),
            ("undefined_symbol", 4096 + 4, "B", 0x01),
            ("entry_in_metadata", commands[5] + 144, "Q", 0x402000),
            ("thread_flags", commands[5] + 152, "Q", 0x3000),
        ]:
            with self.subTest(name=name):
                data = bytearray(original)
                struct.pack_into("<" + encoding, data, offset, value)
                module = self.directory / name
                module.write_bytes(data)
                self.boot(module, ["REFUS MODULE Mach-O"], 35)
