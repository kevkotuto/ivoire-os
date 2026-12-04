"""Vérifie la politique QEMU, la réservation d'hôte et les écritures de deux VM."""
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from tests.server_harness import Guest
from tests.test_server_persist import session, SHELL_READY
from tools import vm_guard
from tools.arm64 import DISK1, ROOT, build, rust_tools


class VmIsolation(unittest.TestCase):
    def test_actual_ram_backends_are_private_and_unmerged(self):
        for arch, machine in (("aarch64", "virt-11.1"), ("i386", "pc-i440fx-11.1"), ("x86_64", "pc-i440fx-11.1")):
            with self.subTest(arch=arch):
                cmd = vm_guard.command(f"qemu-system-{arch}", ["-machine", machine, "-accel", "tcg",
                                       "-S", "-nodefaults", "-display", "none", "-qmp", "stdio"])
                requests = [{"execute": "qmp_capabilities"}, {"execute": "query-memdev"}, {"execute": "quit"}]
                proc = subprocess.run(cmd, input="".join(json.dumps(r) + "\n" for r in requests),
                                      capture_output=True, text=True, timeout=10, check=True)
                replies = [json.loads(s) for s in proc.stdout.splitlines()]
                memory = next(msg["return"] for msg in replies if isinstance(msg.get("return"), list))
                self.assertTrue(memory)
                for backend in memory:
                    self.assertFalse(backend["share"])
                    self.assertFalse(backend["merge"])
                    if sys.platform.startswith("linux"):
                        self.assertFalse(backend["dump"])

    def test_sensitive_vm_rejects_a_persistent_writable_disk(self):
        for spec, allowed in (("file=seed,if=none,snapshot=on", True), ("file=input,readonly=on", True),
                              ("file=normal,cache=writeback", False), ("file=name,,snapshot=on,cache=writeback", False)):
            with self.subTest(spec=spec):
                self.assertEqual(vm_guard.private_disk_writes(["-drive", spec]), allowed)
        env = dict(os.environ, IVOIRE_VM_ISOLATION="exclusive")
        command = vm_guard.command("qemu-system-i386", ["-machine", "pc-i440fx-11.1", "-drive", "file=work,format=raw"])
        result = subprocess.run(command, env=env, capture_output=True, text=True, timeout=5)
        self.assertEqual(result.returncode, 1)
        self.assertIn("disque temporaire ou en lecture seule", result.stderr)

    def test_exclusive_reservation_lives_until_emulator_exit(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            path = Path(tmp) / "host.lock"
            for holder in ("normal", "exclusive"):
                qemu = shutil.which("qemu-system-x86_64")
                child = subprocess.Popen([sys.executable, "-c",
                    "import sys,os; from pathlib import Path; from tools.vm_guard import reserve; "
                    "reserve(Path(sys.argv[1]),sys.argv[2]); os.execv(sys.argv[3],sys.argv[3:])",
                    str(path), holder, qemu, "-machine", "none", "-S", "-nodefaults", "-display", "none", "-qmp", "stdio"],
                    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                try:
                    self.assertIn("QMP", json.loads(child.stdout.readline()))
                    with self.assertRaises(BlockingIOError):
                        vm_guard.reserve(path, "exclusive")
                    if holder == "exclusive":
                        with self.assertRaises(BlockingIOError):
                            vm_guard.reserve(path, "normal")
                    else:
                        os.close(vm_guard.reserve(path, "normal"))
                finally:
                    child.kill()
                    child.communicate(timeout=5)
                os.close(vm_guard.reserve(path, "exclusive"))

    def test_default_disk_writes_are_private_while_two_guests_multitask(self):
        image, _, _ = build("debug", "server", rust_tools(), extra=("lab-shell-insecure",))
        base = hashlib.sha256(DISK1.read_bytes()).digest()
        with ExitStack() as resources:
            shells = []
            for _ in range(2):
                guest = resources.enter_context(Guest(kernel_image=image, wait_for=SHELL_READY))
                shell = session(guest)
                resources.callback(shell.close)
                shells.append(shell)
            def command(shell, line):
                return shell.command(line, prompt=b"/$ ")
            # Même chemin et même fond de disque de départ, pour deux VM simultanées.
            for shell, value in zip(shells, ("premier", "second")):
                self.assertEqual(command(shell, f"echo {value} > /tmp/document"), "")
                self.assertTrue(command(shell, "sync").startswith("synced generation "))
            for shell, value in zip(shells, ("premier", "second")):
                self.assertEqual(command(shell, "cat /tmp/document | cat"), value + "\n")
        self.assertEqual(hashlib.sha256(DISK1.read_bytes()).digest(), base)
