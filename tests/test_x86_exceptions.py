"""Vérifie l'arrêt fatal et le vecteur des exceptions PC sous QEMU."""
import json
import re
import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from tools import x86


class PcExceptions(unittest.TestCase):
    def test_invalid_opcode_and_general_protection(self):
        lld = x86.linker()
        x86.OUTPUT.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=x86.OUTPUT, prefix="exceptions-") as directory:
            for bits, emulator, cpu in (
                (32, "i386", "qemu32,+pae,+nx"),
                (64, "x86_64", "qemu64,+pae,+nx"),
            ):
                qemu = shutil.which("qemu-system-" + emulator)
                self.assertIsNotNone(qemu, f"QEMU absent pour {emulator}")
                for vector in (6, 13):
                    with self.subTest(bits=bits, vector=vector):
                        image = x86.build(bits, lld, diagnostic=vector,
                                          output=Path(directory) / str(vector))
                        transcript = [f"MODE {bits}", f"EXCEPTION PC vecteur=0x{vector:02x}"]
                        x86.boot(qemu, image, cpu, transcript, 39)
                        self.check_halt(qemu, image, cpu, transcript)

    def check_halt(self, qemu, image, cpu, transcript):
        console = image.parent / "console"
        args = [*x86.machine(qemu, image, cpu), "-debugcon", f"file:{console}", "-qmp", "stdio"]
        with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, text=True) as guest:
            try:
                deadline = time.monotonic() + 15
                while not (console.exists() and console.read_text().splitlines() == transcript):
                    self.assertIsNone(guest.poll(), "QEMU a quitté avant le diagnostic fatal")
                    self.assertLess(time.monotonic(), deadline, "diagnostic fatal absent")
                    time.sleep(0.02)
                requests = [
                    {"execute": "qmp_capabilities"},
                    {"execute": "human-monitor-command",
                     "arguments": {"command-line": "info registers"}, "id": "regs"},
                    {"execute": "quit"},
                ]
                output, stderr = guest.communicate("\n".join(map(json.dumps, requests)) + "\n",
                                                  timeout=10)
            finally:
                if guest.poll() is None:
                    guest.kill()
        self.assertEqual(guest.returncode, 0, stderr)
        replies = [json.loads(line) for line in output.splitlines()]
        regs = next(reply["return"] for reply in replies if reply.get("id") == "regs")
        self.assertRegex(regs, r"\bHLT=1\b")
        flags = re.search(r"\b(?:EFL|RFL)=([0-9a-f]+)", regs, re.I)
        self.assertIsNotNone(flags, regs)
        self.assertEqual(int(flags[1], 16) & (1 << 9), 0, regs)
