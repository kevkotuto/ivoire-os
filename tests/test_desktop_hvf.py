"""Exercise Apple silicon desktop interrupts, tablet and VirtIO scanout."""
import json
from pathlib import Path
import platform
import sys
import tempfile
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tools import desktop_hvf
from tools.arm64 import ROOT
from tools.bench_desktop import capture


@unittest.skipUnless(sys.platform == "darwin" and platform.machine() == "arm64", "Apple silicon")
class DesktopHVF(unittest.TestCase):
    def test_desktop_with_userspace_gic(self):
        image = desktop_hvf.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            launcher = desktop_hvf.install(folder, image)
            args = json.loads((folder / "machine.json").read_text())["options"]
            self.assertEqual(args[args.index("-accel") + 1], "hvf")
            self.assertIn("kernel-irqchip=off", args[args.index("-machine") + 1])
            self.assertIn("user,id=net0,restrict=on", args)
            with run_guest(launcher, lambda _: None) as (q, serial, guest):
                self.assertIn(b"BOOT_CHECKS_OK", serial.read_bytes())
                enroll(q)
                wait_for(serial, OPEN, guest)
                for down in (True, False):
                    absolute_position(q, round(450 * 32767 / 1199), round(688 * 32767 / 719), down)
                wait_for(serial, b"DESKTOP_VIEW=files", guest)
                self.assertEqual(capture(q, folder / "navi.ppm")[1], 2400)
