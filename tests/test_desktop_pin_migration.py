"""Migrate a synthetic V2 desktop account only after both credentials match."""
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import time
import unittest
import zlib

from tests.test_desktop_auth import (
    ACCOUNT, OPEN, SECTOR, USERNAME, data_disk, image_start, run_guest, wait_for, write_snapshot,
)
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import key


# Deliberately exercise keys that differ between AZERTY and US.
PASSWORD = "ivoireaqwzbionni"
PIN = "02587963"
REJECTED = b"DESKTOP_LOGIN_FAILED"


def v2_record():
    # English, US keyboard, avatar 1 and a supplemental PIN.
    header = b"IVACCT2" + bytes([0x27, len(USERNAME)]) + USERNAME.encode().ljust(24, b"\0")
    salt = bytes(range(16))
    framed = (b"\0" + header + bytes([len(PASSWORD), len(PIN)])
              + PASSWORD.encode() + PIN.encode())
    return header + salt + hashlib.pbkdf2_hmac("sha256", framed, salt, 600_000)


def enter(q, value):
    for char in value:
        key(q, char)
        time.sleep(.055)
    key(q, "ret")
    time.sleep(.35)


class DesktopPinMigration(unittest.TestCase):
    def active_record(self, disk):
        # Ignore stale records in the previous slot and unused sectors.
        generation, slot = max(
            (struct.unpack_from("<Q", disk, i * SECTOR + 8)[0], i) for i in range(2)
        )
        self.assertGreater(generation, 1)
        block = disk[slot * SECTOR:(slot + 1) * SECTOR]
        self.assertEqual(block[:4], b"IVSB")
        self.assertEqual(zlib.crc32(block[:-4]), struct.unpack_from("<I", block, SECTOR - 4)[0])
        size, checksum = struct.unpack_from("<QI", block, 16)
        start = image_start(disk, slot)
        snapshot = disk[start:start + size]
        self.assertEqual(zlib.crc32(snapshot), checksum)
        self.assertEqual(snapshot[:4], b"IVIM")
        marker = ACCOUNT + struct.pack("<I", 130)
        self.assertEqual(snapshot.count(marker), 1)
        offset = snapshot.index(marker) + len(marker)
        return snapshot[offset:offset + 130]

    def test_combined_login_migrates_then_pin_and_password_work_independently(self):
        image = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            folder = Path(directory)

            def install():
                return desktop.install(folder, image, graphics="virtio-gpu")

            launcher = install()
            config = json.loads((folder / "machine.json").read_text())
            path = folder / data_disk(config).split(",", 1)[0].removeprefix("file=")
            disk = bytearray(path.stat().st_size)
            legacy = v2_record()
            self.assertEqual(len(legacy), 81)
            write_snapshot(disk, 1, legacy)
            path.write_bytes(disk)

            with run_guest(launcher, lambda _: None) as (q, serial, guest):
                wait_for(serial, b"IVOS_BOOT=normal", guest)
                enter(q, PASSWORD)
                enter(q, PIN[::-1])
                wait_for(serial, REJECTED, guest)
                self.assertNotIn(OPEN, serial.read_bytes())
            self.assertTrue(path.read_bytes() == disk, "Rejected login rewrote the V2 disk")

            with run_guest(install(), lambda _: None) as (q, serial, guest):
                wait_for(serial, b"IVOS_BOOT=normal", guest)
                enter(q, PASSWORD)
                enter(q, PIN)
                wait_for(serial, OPEN, guest)
                self.assertNotIn(REJECTED, serial.read_bytes())
            migrated = path.read_bytes()
            record = self.active_record(migrated)
            self.assertEqual(len(record), 130)
            self.assertEqual(record[:7], b"IVACCT3")
            self.assertEqual(record[7:33], legacy[7:33])
            for secret in (PASSWORD, PIN):
                self.assertFalse(secret.encode() in migrated, "Plaintext credential on guest disk")

            for method, value in (("default PIN", PIN), ("Tab to password", PASSWORD)):
                with self.subTest(method=method), run_guest(install(), lambda _: None) as (q, serial, guest):
                    wait_for(serial, b"IVOS_BOOT=normal", guest)
                    if value == PASSWORD:
                        key(q, "tab")
                        time.sleep(.35)
                    enter(q, value)
                    wait_for(serial, OPEN, guest)
                    self.assertNotIn(REJECTED, serial.read_bytes())
                    self.assertEqual(serial.read_bytes().count(OPEN), 1)
                self.assertEqual(self.active_record(path.read_bytes()), record)
