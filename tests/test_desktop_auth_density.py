"""Exercise the compact form and its pointer targets on the 1200×720 logical desktop."""

import os
import tempfile
import time
import unittest
from pathlib import Path

from tests.test_desktop_auth import OPEN, PASSWORD, USERNAME, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key
from tools.bench_raspi4 import command


class WideAuthentication(unittest.TestCase):
    def test_centered_setup_and_sign_in(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            folder = Path(directory)
            launcher = desktop.install(folder, desktop.kernel(scale=3))

            config_path = folder / "machine.json"
            original_config = config_path.read_bytes()

            def tablet(config):
                args = config["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"

            def click(qmp, x, y):
                for down in (True, False):
                    absolute_position(
                        qmp, round(x * 32767 / 1199), round(y * 32767 / 719), down
                    )

            def type_text(qmp, text):
                for ch in text:
                    key(qmp, ch)
                    time.sleep(0.015)

            def snap(qmp, name):
                absolute_position(qmp, 2500, 29000)
                time.sleep(0.08)
                if destination := os.environ.get("IVOIRE_DESKTOP_CAPTURES"):
                    target = Path(destination)
                    target.mkdir(parents=True, exist_ok=True)
                    command(
                        qmp,
                        "screendump",
                        filename=str(target / f"{name}.png"),
                        format="png",
                    )
                return capture(qmp, folder / "view.ppm")

            with run_guest(launcher, tablet) as (qmp, serial, guest):
                pixels, width = snap(qmp, "creation-2400")
                self.assertEqual(width, 2400)
                self.assertEqual(len(pixels), width * 1440 * 3)

                def color(x, y):
                    i = (2 * y * width + 2 * x) * 3
                    return pixels[i : i + 3]

                # Symmetric edges of the 340px-wide card around the actual desktop centre.
                for inside, outside in ((432, 428), (768, 772)):
                    self.assertEqual(color(inside, 365), bytes.fromhex("f4f9ff"))
                    self.assertNotEqual(color(outside, 365), bytes.fromhex("f4f9ff"))
                # Populate in reverse order to verify independent field hitboxes.
                for y, text in ((410, PASSWORD), (350, PASSWORD), (290, USERNAME)):
                    click(qmp, 556, y)
                    type_text(qmp, text)
                click(qmp, 599, 465)
                wait_for(serial, OPEN, guest)
            config_path.write_bytes(original_config)
            with run_guest(launcher, tablet) as (qmp, serial, guest):
                snap(qmp, "connexion-2400")
                click(qmp, 548, 457)
                type_text(qmp, PASSWORD)
                click(qmp, 691, 460)
                wait_for(serial, OPEN, guest)

                key(qmp, "f4")
                wait_for(serial, b"DESKTOP_VIEW=search", guest)
                type_text(qmp, "lock")
                key(qmp, "ret")
                time.sleep(0.3)
                snap(qmp, "verrouillage-2400")
                type_text(qmp, "incorrect")
                key(qmp, "ret")
                deadline = time.monotonic() + 12
                while time.monotonic() < deadline:
                    after = capture(qmp, folder / "view.ppm")
                    # Distinguish the red rejection notice from the muted verification message.
                    if any(
                        bytes.fromhex("a02a33")
                        in after[0][(y * width + 990) * 3 : (y * width + 1410) * 3]
                        for y in range(987, 1022)
                    ):
                        break
                    time.sleep(0.1)
                else:
                    self.fail("The locked form did not report the rejected password.")
                type_text(qmp, PASSWORD)
                click(qmp, 692, 460)
                deadline = time.monotonic() + 15
                while (
                    time.monotonic() < deadline and serial.read_bytes().count(OPEN) < 2
                ):
                    time.sleep(0.08)
                self.assertEqual(serial.read_bytes().count(OPEN), 2)
