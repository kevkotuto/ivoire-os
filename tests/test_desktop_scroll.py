"""Exercise vertical VirtIO wheel events on a 2400×1440 guest scanout."""
from pathlib import Path
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_display import tablet
from tests.test_desktop_install import absolute_position
from tests.test_desktop_performance import press_shortcut
from tools import desktop, media_preview
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command


class DesktopScroll(unittest.TestCase):
    def test_wheel_moves_grid_and_terminal_without_editing(self):
        image = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as temp:
            folder = Path(temp)
            files = [folder / f"note-{i:02}.txt" for i in range(12)]
            for path in files:
                path.write_text(path.stem)
            media_preview.create_disk(folder / "data.img", files)
            launcher = desktop.install(folder, image, graphics="virtio-gpu")
            with run_guest(launcher, tablet) as (q, serial, guest):
                def move(x, y, down=None):
                    absolute_position(q, round(x * 32767 / 1199), round(y * 32767 / 719), down)

                def wheel(direction):
                    command(q, "input-send-event", events=[
                        {"type": "btn", "data": {"button": "wheel-" + direction, "down": down}}
                        for down in (True, False)
                    ])

                def frame():
                    shot = capture(q, folder / "scroll.ppm")
                    self.assertEqual(shot[1], 2400)
                    return shot

                def until(check, description):
                    deadline = time.monotonic() + 15
                    while time.monotonic() < deadline:
                        shot = frame()
                        if check(shot):
                            return shot
                        time.sleep(.08)
                    self.fail(description)

                wait_for(serial, b"IVOS_BOOT=normal", guest)
                enroll(q)
                wait_for(serial, OPEN, guest)
                time.sleep(.8)
                move(444, 690, True)
                move(444, 690, False)
                wait_for(serial, b"DESKTOP_VIEW=files", guest)
                move(530, 324)
                # Compare text only, away from the animated icon and pointer.
                first = (750, 340, 116, 28)
                second = (750, 425, 116, 28)
                base = until(lambda f: bytes.fromhex("faf7ef") in region(f, *second)
                             and region(f, *first) != region(f, *second), "Missing file labels")
                original = region(base, *first)
                lower = region(base, *second)
                wheel("down")
                until(lambda f: region(f, *first) == lower, "One wheel step must move a grid row")
                wheel("up")
                until(lambda f: region(f, *first) == original, "Reverse scroll did not restore Navi")
                move(80, 300)
                wheel("down")
                time.sleep(.3)
                self.assertTrue(region(frame(), *first) == original, "Scroll escaped the active window")

                press_shortcut(q, "ctrl", "t")
                wait_for(serial, b"DESKTOP_VIEW=terminal", guest)
                move(800, 342)
                for char in "cdefgh":
                    for code in ("e", "c", "h", "o", "spc", char, "ret"):
                        key(q, code)
                        time.sleep(.06)
                    time.sleep(.16)
                for ch in "test":
                    key(q, ch)
                    time.sleep(.06)
                # Terminal origin (377,186), first baseline 251, pitch 26.
                output = (393, 231, 260, 208)
                shifted = (393, 257, 260, 208)
                prompt = (393, 491, 350, 26)
                tail = until(lambda f: bytes.fromhex("ffffff") in region(f, *prompt)
                             and bytes.fromhex("ffba42") in region(f, *output), "Missing terminal output")
                previous = region(tail, *output)
                draft = region(tail, *prompt)
                wheel("up")
                older = until(lambda f: region(f, *shifted) == previous, "Expected one older line")
                self.assertTrue(region(older, *prompt) == draft, "Wheel modified the draft")
                wheel("down")
                until(lambda f: region(f, *output) == previous, "Terminal did not return to its tail")
                self.assertNotIn(b"EXCEPTION", serial.read_bytes())
