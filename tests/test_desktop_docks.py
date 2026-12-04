"""Exercise independent edge activation and pointer routing on the installed desktop."""
import tempfile
import time
import unittest
from pathlib import Path

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position, reveal_dock
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, region
from tools.bench_raspi4 import command


class NativeDocks(unittest.TestCase):
    def test_edge_hover_overlay_and_hidden_click(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, desktop.kernel())

            def tablet(config):
                args = config["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"

            with run_guest(launcher, tablet) as (q, serial, guest):
                def move(x, y, down=None):
                    absolute_position(q, round(x*32767/799), round(y*32767/479), down)

                def click(x, y):
                    move(x, y, True)
                    move(x, y, False)

                def shortcut(*codes):
                    command(q, "input-send-event", events=[
                        {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}
                        for down, group in [(True, codes), (False, reversed(codes))] for code in group
                    ])

                apps = (370, 434, 43, 20)
                status = (645, 432, 46, 20)
                panel = (547, 228, 112, 80)
                def image():
                    # Wait until both dock regions and the panel stop changing.
                    previous = None
                    for _ in range(45):
                        time.sleep(.09)
                        screen = capture(q, folder / "screen.ppm")
                        result = tuple(region(screen, *box) for box in (apps, status, panel))
                        if result == previous:
                            return result
                        previous = result
                    self.fail("unstable dock frame")

                enroll(q)
                wait_for(serial, OPEN, guest)
                shortcut("ctrl", "t")
                wait_for(serial, b"DESKTOP_VIEW=terminal", guest)
                shortcut("ctrl", "ret")
                move(41, 170)
                hidden = image()
                click(350, 448)
                move(41, 170)
                self.assertEqual(hidden, image())
                self.assertNotIn(b"DESKTOP_VIEW=search", serial.read_bytes())

                reveal_dock(q, 300)
                visible_apps = image()
                self.assertNotEqual(hidden[0], visible_apps[0])
                self.assertEqual(hidden[1], visible_apps[1])
                move(200, 450)
                self.assertEqual(visible_apps[:2], image()[:2])
                move(41, 170)
                self.assertEqual(hidden, image())

                reveal_dock(q, 740)
                visible_status = image()
                self.assertEqual(hidden[0], visible_status[0])
                self.assertNotEqual(hidden[1], visible_status[1])
                click(738, 448)
                move(41, 170)
                open_panel = image()
                self.assertNotEqual(open_panel[2], hidden[2])
                self.assertNotEqual(open_panel[1], hidden[1])
                click(41, 170)
                self.assertEqual(hidden, image())

                reveal_dock(q, 350)
                click(350, 448)
                wait_for(serial, b"DESKTOP_VIEW=search", guest)
