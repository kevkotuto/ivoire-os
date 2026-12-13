"""Type shell commands on a US VirtIO keyboard and inspect the committed IVIM tree."""
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import time
import unittest
import zlib

from tests.test_desktop_auth import (
    OPEN, SECTOR, USERNAME, data_disk, image_start, run_guest, wait_for, write_snapshot,
)
from tests.test_desktop_display import tablet
from tests.test_desktop_performance import press_shortcut
from tests.test_desktop_pin_migration import PASSWORD, enter
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import key


OK = b"DESKTOP_SHELL_OK"
ERROR = b"DESKTOP_SHELL_ERROR"


def us_login(path):
    # A password-only profile with the English and US bits set. No host account.
    header = b"IVACCT2" + bytes([3, len(USERNAME)]) + USERNAME.encode().ljust(24, b"\0")
    framed = b"\0" + header + bytes([len(PASSWORD), 0]) + PASSWORD.encode()
    salt = bytes(range(16))
    verifier = hashlib.pbkdf2_hmac("sha256", framed, salt, 600_000)
    disk = bytearray(path.stat().st_size)
    write_snapshot(disk, 1, header + salt + verifier)
    path.write_bytes(disk)


def type_line(q, line):
    shifted = {"|": "backslash", ">": "dot", "<": "comma", "$": "4", "&": "7", "+": "equal", "(": "9", ")": "0"}
    plain = {" ": "spc", "=": "equal", ".": "dot", "/": "slash", ";": "semicolon"}
    for char in line:
        if char in shifted:
            press_shortcut(q, "shift", shifted[char])
        else:
            key(q, plain.get(char, char))
        time.sleep(.035)
    key(q, "ret")


class DesktopShell(unittest.TestCase):
    def committed_files(self, path):
        # Check only the newest snapshot. A substring search through the raw
        # disk would also find obsolete data and possibly the command history.
        disk = path.read_bytes()
        generation, slot = max((struct.unpack_from("<Q", disk, s * SECTOR + 8)[0], s)
                               for s in (0, 1))
        self.assertGreater(generation, 1)
        block = disk[slot * SECTOR:(slot + 1) * SECTOR]
        self.assertEqual(block[:4], b"IVSB")
        self.assertEqual(zlib.crc32(block[:-4]), int.from_bytes(block[-4:], "little"))
        length, checksum = struct.unpack_from("<QI", block, 16)
        start = image_start(disk, slot)
        snapshot = disk[start:start + length]
        self.assertEqual(zlib.crc32(snapshot), checksum)
        magic, version, count, reserved = struct.unpack_from("<4sIII", snapshot)
        self.assertEqual((magic, version, reserved), (b"IVIM", 1, 0))
        offset = 16
        directories = [""]
        files = {}
        for _ in range(count):
            depth, kind, size = struct.unpack_from("<HBB", snapshot, offset)
            offset += 4
            self.assertTrue(1 <= depth <= len(directories))
            directories = directories[:depth]
            name = snapshot[offset:offset + size].decode()
            offset += size
            full = directories[-1] + "/" + name
            if kind == 2:
                directories.append(full)
            else:
                self.assertEqual(kind, 1)
                length, = struct.unpack_from("<I", snapshot, offset)
                offset += 4
                files[full] = snapshot[offset:offset + length]
                offset += length
        self.assertEqual(offset, len(snapshot))
        return files

    def test_pipeline_variables_redirections_and_interrupt(self):
        image = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, image, graphics="virtio-gpu")
            config = json.loads((folder / "machine.json").read_text())
            path = folder / data_disk(config).split(",", 1)[0].removeprefix("file=")
            us_login(path)
            with run_guest(launcher, tablet) as (q, serial, guest):
                wait_for(serial, b"IVOS_BOOT=normal", guest)
                enter(q, PASSWORD)
                wait_for(serial, OPEN, guest)
                press_shortcut(q, "ctrl", "t")
                wait_for(serial, b"DESKTOP_VIEW=terminal", guest)
                time.sleep(.6)

                def run(line, expected=OK, interrupt=False):
                    offset = serial.stat().st_size
                    type_line(q, line)
                    if interrupt:
                        time.sleep(.6)
                        current = serial.read_bytes()[offset:]
                        self.assertNotIn(OK, current)
                        self.assertNotIn(ERROR, current)
                        press_shortcut(q, "ctrl", "c")
                    deadline = time.monotonic() + (5 if interrupt else 12)
                    while guest.poll() is None and time.monotonic() < deadline:
                        output = serial.read_bytes()[offset:]
                        self.assertNotIn(b"EXCEPTION", output, line)
                        self.assertNotIn(ERROR if expected == OK else OK, output, line)
                        if expected in output:
                            return
                        time.sleep(.04)
                    self.fail(f"{line!r}: expected {expected!r}, got {serial.read_bytes()[offset:]!r}")

                run("/clear")
                run("echo 2+3 | js > result.txt")
                run("echo 6+1 > code.js")
                run("js < code.js > answer.txt")
                run("v=hello")
                run("echo $v | wc > count.txt")
                run("cat < count.txt > copy.txt")
                run("cp /home/count.txt /home/absolute.txt")
                run("echo first > log && echo second >> log")
                run("cat missing || echo fallback > miss")
                run("echo ok || echo bad > wrong")
                run("cat missing && echo bad > wrong", ERROR)
                run("sleep 30", ERROR, interrupt=True)
                run("echo resumed > after")
                run("sync")

            files = self.committed_files(path)
            self.assertEqual(files["/home/result.txt"], b"5\n")
            self.assertEqual(files["/home/answer.txt"], b"7\n")
            self.assertEqual(files["/home/count.txt"], b"1 1 6\n")
            self.assertEqual(files["/home/copy.txt"], b"1 1 6\n")
            self.assertEqual(files["/home/absolute.txt"], b"1 1 6\n")
            self.assertEqual(files["/home/log"], b"first\nsecond\n")
            self.assertEqual(files["/home/miss"], b"fallback\n")
            self.assertNotIn("/home/wrong", files)
            self.assertEqual(files["/home/after"], b"resumed\n")
