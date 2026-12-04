"""Check the launcher, quick controls and searchable settings on the installed desktop."""

import os
from pathlib import Path
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command


class Settings(unittest.TestCase):
    def test_launcher_quick_controls_and_preferences(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, desktop.kernel())

            def tablet(config):
                args = config["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"

            def click(q, x, y):
                for state in (True, False):
                    absolute_position(
                        q, round(x * 32767 / 799), round(y * 32767 / 479), state
                    )

            def snap(q, name):
                time.sleep(0.25)
                destination = Path(os.environ.get("IVOIRE_DESKTOP_CAPTURES", folder))
                destination.mkdir(exist_ok=True, parents=True)
                command(
                    q,
                    "screendump",
                    filename=str(destination / (name + ".png")),
                    format="png",
                )
                return capture(q, folder / "view.ppm")

            with run_guest(launcher, tablet) as (q, serial, guest):
                enroll(q)
                wait_for(serial, OPEN, guest)
                home = snap(q, "bureau")
                click(q, 85, 449)
                apps = snap(q, "applications")
                self.assertNotEqual(
                    region(home, 140, 216, 490, 146), region(apps, 140, 216, 490, 146)
                )
                key(q, "esc")
                click(q, 709, 449)
                quick = snap(q, "controles")
                self.assertNotEqual(
                    region(home, 542, 235, 200, 156), region(quick, 542, 235, 200, 156)
                )
                click(q, 663, 341)
                wait_for(serial, b"DESKTOP_VIEW=settings", guest)
                general = snap(q, "reglages")
                click(q, 130, 137)
                for c in "cl":
                    key(q, c)
                filtered = snap(q, "reglages-filtre")
                self.assertNotEqual(
                    region(general, 85, 167, 180, 159),
                    region(filtered, 85, 167, 180, 159),
                )
                key(q, "esc")
                click(q, 145, 219)
                keyboard = snap(q, "reglages-langue")
                click(q, 565, 258)
                after = snap(q, "reglages-clavier")
                self.assertNotEqual(
                    region(keyboard, 496, 243, 188, 33),
                    region(after, 496, 243, 188, 33),
                )
                click(q, 145, 307)
                clock = snap(q, "reglages-heure")
                self.assertNotEqual(
                    region(clock, 496, 190, 188, 32), region(after, 496, 190, 188, 32)
                )
