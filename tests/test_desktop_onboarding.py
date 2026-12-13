"""Exercise the first-run assistant, then sign in from the same guest disk."""
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import time
import unittest
import zlib

from tests.test_desktop_auth import (ACCOUNT, OPEN, SECTOR, USERNAME, data_disk, image_start,
                                     run_guest, wait_for)
from tests.test_desktop_auth_density import type_setup_secret, wait_step
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import key


# Physical QMP letters deliberately differ between US and AZERTY.
PASSWORD = "ivoireaqwzbionni"
PIN = "02587963"
REJECTED = b"DESKTOP_LOGIN_FAILED"


def enter(q, value=""):
    for char in value:
        key(q, char)
        time.sleep(.065)
    key(q, "ret")
    time.sleep(.14)


class DesktopOnboarding(unittest.TestCase):
    def test_pin_lockout_and_password_recovery(self):
        image = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            folder = Path(directory)
            launcher = desktop.install(folder, image, graphics="virtio-gpu")
            config = json.loads((folder / "machine.json").read_text())
            disk = folder / data_disk(config).split(",", 1)[0].removeprefix("file=")
            with run_guest(launcher, lambda _: None) as (q, serial, guest):
                wait_for(serial, b"IVOS_BOOT=normal", guest)
                for step in (1, 2):  # English, then US keyboard
                    key(q, "right")
                    enter(q)
                    wait_step(q, folder, step)
                enter(q, USERNAME)
                wait_step(q, folder, 3)
                for value, step in ((PASSWORD, 4), (PIN, 5)):
                    for _ in range(2):
                        type_setup_secret(q, folder, value)
                        enter(q)
                    wait_step(q, folder, step)
                key(q, "right")  # second avatar
                enter(q)
                wait_step(q, folder, 6)
                enter(q)  # finish
                wait_for(serial, OPEN, guest)
                self.assert_no_secrets(serial.read_bytes())

            record = self.read_record(disk)
            # English, US, avatar 1 and PIN. The two credentials have distinct
            # salts and independent PBKDF2 inputs with one empty secret each.
            header = b"IVACCT3" + bytes([0x27, len(USERNAME)]) + USERNAME.encode().ljust(24, b"\0")
            self.assertEqual(record[:33], header)
            self.assertNotEqual(record[33:49], record[81:97])
            for offset, password, pin in ((33, PASSWORD, ""), (81, "", PIN)):
                framed = (b"\0" + header + bytes([len(password), len(pin)])
                          + password.encode() + pin.encode())
                salt = record[offset:offset + 16]
                expected = hashlib.pbkdf2_hmac("sha256", framed, salt, 600_000)
                self.assertEqual(record[offset + 16:offset + 48], expected)
            self.assertEqual(record[129], 0)

            def boot():
                return run_guest(desktop.install(folder, image, graphics="virtio-gpu"),
                                 lambda _: None)

            # Split the five attempts across boots. The disk must reflect each
            # total, even when the latest checkpoint is in the lower slot.
            for previous, total in ((0, 2), (2, 5)):
                with boot() as (q, serial, guest):
                    wait_for(serial, b"IVOS_BOOT=normal", guest)
                    for _ in range(previous, total):
                        self.reject(q, serial, guest, PIN[::-1])
                    self.assert_no_secrets(serial.read_bytes())
                self.assertEqual(self.read_record(disk)[129], total)

            with boot() as (q, serial, guest):
                wait_for(serial, b"IVOS_BOOT=normal", guest)
                # A locked PIN must not work even when the user presses Tab.
                key(q, "tab")
                self.reject(q, serial, guest, PIN)
                enter(q, PASSWORD)
                wait_for(serial, OPEN, guest)
                self.assert_no_secrets(serial.read_bytes())
            self.assertEqual(self.read_record(disk)[129], 0)

            for switch, value in ((False, PIN), (True, PASSWORD)):
                with boot() as (q, serial, guest):
                    wait_for(serial, b"IVOS_BOOT=normal", guest)
                    if switch:
                        key(q, "tab")
                    enter(q, value)
                    wait_for(serial, OPEN, guest)
                    self.assertNotIn(REJECTED, serial.read_bytes())
                    self.assert_no_secrets(serial.read_bytes())

    def reject(self, q, serial, guest, value):
        previous = serial.read_bytes().count(REJECTED)
        enter(q, value)
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline and guest.poll() is None:
            log = serial.read_bytes()
            self.assertNotIn(OPEN, log)
            if log.count(REJECTED) == previous + 1:
                return
            time.sleep(.05)
        self.fail("Missing new login rejection")

    def read_record(self, disk):
        data = disk.read_bytes()
        self.assert_no_secrets(data)
        slot = max((0, 1), key=lambda s: struct.unpack_from("<Q", data, s * SECTOR + 8)[0])
        length, crc = struct.unpack_from("<QI", data, slot * SECTOR + 16)
        start = image_start(data, slot)
        image = data[start:start + length]
        self.assertEqual(zlib.crc32(image), crc)
        marker = ACCOUNT + struct.pack("<I", 130)
        offset = image.index(marker) + len(marker)
        return image[offset:offset + 130]

    def assert_no_secrets(self, data):
        for value in (PASSWORD, PIN, PIN[::-1]):
            self.assertFalse(value.encode() in data, "Guest exposed a plaintext credential")
