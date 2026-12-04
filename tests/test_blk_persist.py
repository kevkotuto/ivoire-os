"""Durability of the virtio-blk driver: what the guest wrote and flushed is in the disk image after QEMU is killed with SIGKILL.

The kernel's self-tests write known bytes (`blk_write_readback`); here the disk is opened *without* snapshot mode, the guest runs
until the self-test `blk_no_leak` passes (the last disk test), QEMU is killed with `kill -9`, and the image file is read back on
the host. Nothing is shared with the guest except the file.
"""
import os
import selectors
import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from tools import vm_guard
from tools.arm64 import DISK, DISK_SECTORS, QEMU_OPTIONS, build, rust_tools

SECTOR = 512


def pattern(sector, byte):
    return (sector * 131 + byte * 7) & 0xFF


class DiskDurability(unittest.TestCase):
    def test_flushed_writes_survive_kill_9(self):
        qemu = shutil.which("qemu-system-aarch64")
        image, _, _ = build("debug", "normal", rust_tools())
        with tempfile.TemporaryDirectory() as directory:
            disk = Path(directory) / "disk.img"
            shutil.copyfile(DISK, disk)
            # Persist only the private test image. The filesystem disk is shared by
            # other test boots and must retain its snapshot overlay.
            options = [o.replace(f"file={DISK},", f"file={disk},").removesuffix(",snapshot=on")
                       if o.startswith(f"file={DISK},") else o for o in QEMU_OPTIONS]
            self.assertIn(f"file={disk},if=none,id=hd0,format=raw", options)
            seen = bytearray()
            deadline = time.monotonic() + 120
            with subprocess.Popen(vm_guard.command(qemu, [*options, "-kernel", str(image)]), stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT) as process:
                try:
                    with selectors.DefaultSelector() as selector:
                        selector.register(process.stdout, selectors.EVENT_READ)
                        while b"SELFTEST blk_no_leak PASS" not in seen:
                            remaining = deadline - time.monotonic()
                            if remaining <= 0 or not selector.select(remaining):
                                break
                            chunk = os.read(process.stdout.fileno(), 8192)
                            if not chunk:
                                break
                            seen.extend(chunk)
                finally:
                    process.kill()
                    process.wait(timeout=10)
            self.assertIn(b"SELFTEST blk_write_readback PASS", seen)
            self.assertIn(b"SELFTEST blk_no_leak PASS", seen)
            data = disk.read_bytes()
            self.assertEqual(len(data), DISK_SECTORS * SECTOR)

            def sector(n):
                return data[n * SECTOR:(n + 1) * SECTOR]

            written = bytes(((i * 13 + 5) & 0xFF) ^ 0xA5 for i in range(3 * SECTOR))
            self.assertEqual(sector(300), written[:SECTOR], "sector 300 holds what the guest wrote")
            self.assertEqual(sector(301), bytes([0x5A]) * SECTOR, "sector 301 was overwritten by the second write")
            self.assertEqual(sector(302), written[2 * SECTOR:], "sector 302 holds what the guest wrote")
            self.assertEqual(sector(DISK_SECTORS - 1), bytes([0x5A]) * SECTOR, "the last sector was written")
            for untouched in (0, 1, 299, 303, 1000, 2046):
                self.assertEqual(sector(untouched), bytes(pattern(untouched, j) for j in range(SECTOR)), f"sector {untouched} must be untouched")


if __name__ == "__main__":
    unittest.main()
