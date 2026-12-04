"""Boot the same native desktop image with two firmware-declared memory sizes."""
from pathlib import Path
import re
import tempfile
import unittest

from tests.test_desktop_auth import run_guest
from tools import desktop
from tools.arm64 import ROOT


class DesktopMemory(unittest.TestCase):
    def test_allocator_and_hardware_map_follow_the_installed_ram(self):
        image = desktop.kernel()
        for mib in (512, 128):
            with self.subTest(mib=mib), tempfile.TemporaryDirectory(dir=ROOT / "build") as temp:
                folder = Path(temp)
                launcher = desktop.install(folder, image)
                def provision(config):
                    args = config["options"]
                    if mib == 128:
                        args[args.index("-m") + 1] = "128M"
                        args[args.index("-dtb") + 1] = str(ROOT / "tests/fixtures/virt-11.1.dtb")
                with run_guest(launcher, provision) as (_, serial, _):
                    boot = serial.read_text()
                    entries = {k: int(v, 16) for k, v in re.findall(r"DIAG (pmm_\w+)=(0x[\da-f]+)", boot)}
                    end = 0x40000000 + (mib << 20)
                    self.assertIn("BOOT_OK", boot)
                    self.assertEqual(entries["pmm_ram_end"], end)
                    self.assertEqual(entries["pmm_total_frames"], mib * 256)
                    self.assertEqual(entries["pmm_truncated_frames"], 0)
                    self.assertEqual(entries["pmm_verified_frame"], end - 4096)
                    self.assertEqual(entries["pmm_free_frames"] + entries["pmm_reserved_frames"], mib * 256)
