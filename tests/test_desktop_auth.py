"""Exercise desktop enrollment on QEMU and read the persisted verifier independently."""
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile
import time
import unittest
import zlib

from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command, connect


SECTOR = 512
USERNAME = "ivoire"
PASSWORD = "ivoirebionni"
ACCOUNT = b"desktop.account"
PAPER = bytes.fromhex("fbfaf7")
OPEN = b"DESKTOP_SESSION_OPEN"


def image_start(disk, slot):
    return (2 + slot * ((len(disk) // SECTOR - 2) // 2)) * SECTOR


def write_snapshot(disk, generation, record=None):
    """Minimal IVIM tree in a correctly sealed IVSB slot."""
    image = struct.pack("<4sIII", b"IVIM", 1, int(record is not None), 0)
    if record is not None:
        image += struct.pack("<HBB", 1, 1, len(ACCOUNT)) + ACCOUNT
        image += struct.pack("<I", len(record)) + record
    slot = generation % 2
    start = image_start(disk, slot)
    disk[start:start + len(image)] = image
    block = bytearray(SECTOR)
    struct.pack_into("<4sIQQI", block, 0, b"IVSB", 1, generation, len(image), zlib.crc32(image))
    struct.pack_into("<I", block, SECTOR - 4, zlib.crc32(block[:-4]))
    disk[slot * SECTOR:(slot + 1) * SECTOR] = block


@contextmanager
def run_guest(launcher, options):
    folder = launcher.parent
    config_path = folder / "machine.json"
    config = json.loads(config_path.read_text())
    args = config["options"]
    args[args.index("-display") + 1] = "none"
    serial = folder / "serial.txt"
    with tempfile.TemporaryDirectory() as short_path:
        control = Path(short_path) / "qmp"
        args[args.index("-chardev") + 1] = f"file,id=uart0,path={serial}"
        args += ["-qmp", f"unix:{control},server=on,wait=off"]
        options(config)
        config_path.write_text(json.dumps(config))
        with subprocess.Popen([sys.executable, "-B", str(launcher)]) as guest:
            try:
                with connect(control, guest) as link, link.makefile("rwb") as stream:
                    assert "QMP" in json.loads(stream.readline())
                    command(stream, "qmp_capabilities")
                    wait_for(serial, b"CONSOLE_ENTREE_PRETE", guest)
                    yield stream, serial, guest
                    command(stream, "quit")
                    assert guest.wait(5) == 0
            finally:
                if guest.poll() is None:
                    guest.kill()


def wait_for(serial, expected, guest):
    deadline = time.monotonic() + 25
    while time.monotonic() < deadline and guest.poll() is None:
        if serial.exists() and expected in serial.read_bytes():
            return
        time.sleep(0.02)
    output = serial.read_bytes()[-2000:] if serial.exists() else b""
    raise AssertionError(f"Missing {expected!r} in guest UART ({output!r})")


def enroll(stream, username=USERNAME, password=PASSWORD):
    # The first key dismisses the handwriting and advances the language page.
    key(stream, "ret")
    time.sleep(1.25)
    for field in ("", username, password, password, "", "", ""):
        for char in field:
            key(stream, char)
            time.sleep(0.055)
        key(stream, "ret")
        time.sleep(0.55)


def data_disk(config):
    args = config["options"]
    return next(arg for arg in args if arg.startswith("file=") and ",id=hd1," in arg)


def remove_option(args, value):
    index = args.index(value)
    del args[index - 1:index + 1]


class DesktopAuth(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.image = desktop.kernel()

    def test_enrollment_persists_only_a_salted_pbkdf2_verifier(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            folder = Path(directory)
            launcher = desktop.install(folder, self.image)
            config = json.loads((folder / "machine.json").read_text())
            path = folder / data_disk(config).split(",", 1)[0].removeprefix("file=")
            with run_guest(launcher, lambda _: None) as (stream, serial, guest):
                enroll(stream)
                wait_for(serial, OPEN, guest)
                self.assertNotIn(PASSWORD.encode(), serial.read_bytes())
            disk = path.read_bytes()
            self.assertNotIn(PASSWORD.encode(), disk)
            marker = ACCOUNT + struct.pack("<I", 81) + b"IVACCT1\0"
            records = [disk[match.end():match.end() + 73] for match in re.finditer(re.escape(marker), disk)]
            self.assertTrue(records)
            for record in records:
                self.assertEqual(record[0], len(USERNAME))
                self.assertEqual(record[1:1 + len(USERNAME)], USERNAME.encode())
                salt, verifier = record[25:41], record[41:]
                self.assertEqual(verifier, hashlib.pbkdf2_hmac("sha256", PASSWORD.encode(), salt, 600_000))

    def test_missing_entropy_cannot_enroll(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            folder = Path(directory)
            launcher = desktop.install(folder, self.image)
            config = json.loads((folder / "machine.json").read_text())
            disk_path = folder / data_disk(config).split(",", 1)[0].removeprefix("file=")
            contents = disk_path.read_bytes()

            def options(config):
                args = config["options"]
                for prefix in ("rng-random,id=entropy,", "virtio-rng-device,rng=entropy,"):
                    remove_option(args, next(arg for arg in args if arg.startswith(prefix)))

            with run_guest(launcher, options) as (stream, serial, _):
                frame_path = folder / "auth.ppm"
                notice = (242, 405, 310, 20)
                before = region(capture(stream, frame_path), *notice)
                enroll(stream)
                self.assertNotEqual(region(capture(stream, frame_path), *notice), before)
                self.assertNotIn(OPEN, serial.read_bytes())
            self.assertEqual(disk_path.read_bytes(), contents)

    def test_unavailable_or_damaged_storage_cannot_enroll(self):
        for case in ("missing", "damaged", "recovered_without_account", "malformed_account"):
            with self.subTest(case=case), tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
                folder = Path(directory)
                launcher = desktop.install(folder, self.image)
                config = json.loads((folder / "machine.json").read_text())
                drive = data_disk(config)
                disk_path = folder / drive.split(",", 1)[0].removeprefix("file=")
                contents = bytearray(disk_path.read_bytes())
                if case == "damaged":
                    contents[0] = 1
                elif case == "recovered_without_account":
                    write_snapshot(contents, 1)
                    contents[0] = 1
                elif case == "malformed_account":
                    write_snapshot(contents, 1, b"corrupted record")
                disk_path.write_bytes(contents)

                def options(config):
                    if case == "missing":
                        args = config["options"]
                        for value in (drive, "virtio-blk-device,drive=hd1"):
                            remove_option(args, value)

                with run_guest(launcher, options) as (stream, serial, _):
                    frame_path = folder / "auth.ppm"
                    frame = capture(stream, frame_path)
                    # A state message has a short centred card. The enrollment
                    # sheet instead covers the known wallpaper point near the top.
                    self.assertNotEqual(region(frame, 400, 70, 1, 1), PAPER * (frame[1] // 800) ** 2)
                    enrolment_region = (242, 190, 300, 100)
                    before = region(frame, *enrolment_region)
                    enroll(stream)
                    after = region(capture(stream, frame_path), *enrolment_region)
                    self.assertEqual(before, after)
                    self.assertNotIn(OPEN, serial.read_bytes())
                    # A user pressing the language shortcut must not turn a
                    # recovered older copy into a fresh writable generation.
                    if case == "recovered_without_account":
                        key(stream, "f1")
                        time.sleep(0.1)
                self.assertEqual(disk_path.read_bytes(), contents)
