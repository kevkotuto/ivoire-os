"""Coupe QEMU à cinq étapes précises d’une mise à jour du stockage natif."""
import hashlib
from pathlib import Path
import shutil
import signal
import struct
import tempfile
import time
import unittest
import zlib

from tests.server_harness import Guest
from tests.test_server_persist import SHELL_READY, session
from tools.arm64 import DISK1, build, rust_tools


SECTOR = 512
OLD = ("ancien alpha", "ancien bravo")
NEW = ("nouveau alpha plus long", "nouveau bravo plus long")
PATHS = ("tmp/alpha", "tmp/bravo")
CHECKPOINTS = {
    1: ("premier bloc de l'image", (1,)),
    2: ("image écrite", (1,)),
    3: ("image synchronisée", (1,)),
    4: ("superbloc écrit", (1, 2)),
    5: ("superbloc synchronisé", (2,)),
}


def verified_copy(image, slot):
    """Contrôle indépendant du CRC du superbloc et de l'image qu'il référence."""
    sectors = image.stat().st_size // SECTOR
    area = (sectors - 2) // 2
    with image.open("rb") as file:
        file.seek(slot * SECTOR)
        header = file.read(SECTOR)
        magic, version, generation, length, checksum = struct.unpack_from("<4sIQQI", header)
        if (magic, version) != (b"IVSB", 1) or generation % 2 != slot or not 16 <= length <= area * SECTOR:
            return None
        if zlib.crc32(header[:508]) != struct.unpack_from("<I", header, 508)[0]:
            return None
        file.seek((2 + slot * area) * SECTOR)
        data = file.read(length)
        if len(data) == length and zlib.crc32(data) == checksum:
            return generation, data
    return None


class PersistenceCuts(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tools = rust_tools()
        staging = tempfile.TemporaryDirectory(dir=DISK1.parent, prefix="persist-kernels-")
        cls.addClassCleanup(staging.cleanup)
        cls.normal = Path(staging.name) / "server.elf"
        cls.instrumented = Path(staging.name) / "instrumented.elf"
        for extra, target in [((), cls.normal), (("test-persist-cut",), cls.instrumented)]:
            image, _, _ = build("debug", "server", tools, extra=(*extra, "lab-shell-insecure"))
            shutil.copyfile(image, target)

    def guest(self, disk, *, instrumented=False, readonly=False):
        return Guest(wait_for=SHELL_READY, timeout=40, fs_disk=disk, fs_read_only=readonly,
                     kernel_image=self.instrumented if instrumented else self.normal)

    @staticmethod
    def command(shell, text):
        return shell.command(text, prompt=b"/$ ")

    def write_version(self, shell, content):
        for path, value in zip(PATHS, content):
            self.assertEqual(self.command(shell, f"write {path} {value}"), "")

    def read_version(self, shell):
        return tuple(self.command(shell, f"cat {path}") for path in PATHS)

    def seed(self, image):
        with image.open("wb") as file:
            file.truncate(DISK1.stat().st_size + SECTOR)
        with self.guest(image) as guest:
            shell = session(guest)
            try:
                self.write_version(shell, OLD)
                self.assertEqual(self.command(shell, "sync"), "synced generation 1\n")
            finally:
                shell.close()

    def cut(self, image, stage):
        with image.open("r+b") as file:
            file.seek(-SECTOR, 2)
            file.write(b"IVCUT1\0\0" + bytes((stage,)))
        with self.guest(image, instrumented=True) as guest:
            shell = session(guest)
            try:
                self.write_version(shell, NEW)
                marker = f"DIAG persistance_point_coupure=0x{stage:016x}"
                self.assertNotIn(marker, guest.text())
                shell.send(b"sync")
                deadline = time.monotonic() + 20
                while marker not in guest.text() and guest.process.poll() is None and time.monotonic() < deadline:
                    time.sleep(0.02)
                self.assertIn(marker, guest.text())
                self.assertIsNone(guest.process.poll())
            finally:
                shell.close()
        self.assertEqual(guest.process.returncode, -signal.SIGKILL)

    def test_power_cut_at_each_native_commit_boundary(self):
        with tempfile.TemporaryDirectory(dir=DISK1.parent, prefix="persist-cut-") as directory:
            original = Path(directory) / "initial.img"
            self.seed(original)
            old_copy = verified_copy(original, 1)
            self.assertIsNotNone(old_copy)
            self.assertEqual(old_copy[0], 1)
            for stage, (description, allowed) in CHECKPOINTS.items():
                with self.subTest(stage=description):
                    image = Path(directory) / f"etape-{stage}.img"
                    shutil.copyfile(original, image)
                    self.cut(image, stage)
                    self.assertEqual(verified_copy(image, 1), old_copy)
                    latest = verified_copy(image, 0)
                    expected = latest[0] if latest is not None else 1
                    self.assertIn(expected, allowed)
                    with self.guest(image) as reboot:
                        shell = session(reboot)
                        try:
                            target = NEW if expected == 2 else OLD
                            self.assertEqual(self.read_version(shell), tuple(f"{value}\n" for value in target))
                            print(f"Coupure après {description} — génération {expected}", flush=True)
                        finally:
                            shell.close()

    def test_read_only_device_preserves_the_last_committed_copy(self):
        with tempfile.TemporaryDirectory(dir=DISK1.parent, prefix="persist-readonly-") as directory:
            image = Path(directory) / "initial.img"
            self.seed(image)
            before = hashlib.sha256(image.read_bytes()).digest()
            with self.guest(image, readonly=True) as guest:
                shell = session(guest)
                try:
                    self.assertEqual(self.read_version(shell), tuple(f"{value}\n" for value in OLD))
                    self.write_version(shell, NEW)
                    self.assertEqual(self.command(shell, "sync"), "error -5\n")
                finally:
                    shell.close()
            self.assertEqual(hashlib.sha256(image.read_bytes()).digest(), before)
