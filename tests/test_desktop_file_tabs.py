"""Verify native file tabs, folder shortcuts, independent selections and close behaviour."""
from pathlib import Path
import os
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position, reveal_dock
from tests.test_desktop_performance import press_shortcut
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command


class FileTabs(unittest.TestCase):
    def test_native_file_tabs(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as temp:
            folder = Path(temp)
            launcher = desktop.install(folder, desktop.kernel())

            def tablet(config):
                args = config["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"

            with run_guest(launcher, tablet) as (q, log, guest):
                def mouse(x, y, down=None):
                    absolute_position(q, round(x * 32767 / 799), round(y * 32767 / 479), down)

                def click(x, y):
                    mouse(x, y, True)
                    mouse(x, y, False)

                def pixels(box):
                    mouse(730, 360)
                    previous = None
                    for _ in range(30):
                        time.sleep(.1)
                        current = region(capture(q, folder / "frame.ppm"), *box)
                        if current == previous:
                            return current
                        previous = current
                    self.fail("Unstable scanout")

                wait_for(log, b"IVOS_BOOT=normal", guest)
                enroll(q)
                wait_for(log, OPEN, guest)
                reveal_dock(q, 250)
                click(250, 449)
                wait_for(log, b"DESKTOP_VIEW=files", guest)
                title = (521, 73, 154, 23)
                home_title = pixels(title)
                click(600, 212)
                # More than six rows force real scrolling in the first tab.
                press_shortcut(q, "ctrl", "c")
                wait_for(log, b"DESKTOP_COPY_READY", guest)
                for i in range(6):
                    press_shortcut(q, "ctrl", "v")
                    deadline = time.monotonic() + 5
                    while log.read_bytes().count(b"DESKTOP_PASTED") <= i:
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(.03)
                for _ in range(8):
                    key(q, "right")
                    time.sleep(.03)
                rows = (136, 163, 365, 189)
                home_rows = pixels(rows)
                click(344, 86)
                menu = pixels((347, 107, 155, 80))
                key(q, "esc")
                self.assertNotEqual(menu, pixels((347, 107, 155, 80)))
                click(344, 86)
                click(392, 147)  # Documents
                docs_title = pixels(title)
                self.assertNotEqual(docs_title, home_title)
                self.assertNotEqual(home_rows, pixels(rows))
                click(200, 86)
                self.assertEqual(home_rows, pixels(rows))
                self.assertEqual(home_title, pixels(title))
                click(494, 86)
                click(392, 174)  # Téléchargements
                downloads_title = pixels(title)
                self.assertNotIn(downloads_title, (home_title, docs_title))
                dest = Path(os.environ.get("IVOIRE_DESKTOP_CAPTURES", folder))
                dest.mkdir(parents=True, exist_ok=True)
                command(q, "screendump", filename=str(dest / "onglets-classeur.png"), format="png")
                click(283, 86)
                self.assertEqual(pixels(title), docs_title)
                click(358, 86)  # Close Documents, selects Téléchargements.
                self.assertEqual(pixels(title), downloads_title)
                click(456, 86)  # Close Téléchargements, returns to the original selection.
                self.assertEqual(pixels(rows), home_rows)
                self.assertEqual(pixels(title), home_title)
