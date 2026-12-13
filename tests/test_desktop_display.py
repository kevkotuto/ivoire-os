"""Confirm persistent display preferences on the actual VirtIO GPU scanout."""
from pathlib import Path
import tempfile
import time
import unittest
import zlib

from tests.test_desktop_auth import OPEN, PASSWORD, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import key
from tools.bench_raspi4 import command
from tools.raspi4 import read_pixels


def tablet(config):
    args = config["options"]
    if "virtio-mouse-device" in args:
        args[args.index("virtio-mouse-device")] = "virtio-tablet-device"


class DesktopDisplay(unittest.TestCase):
    def test_display_survives_reboot(self):
        image = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            # Deliberately vary the scanout resolution independently of the UI scale.
            for zoom, logical, output, live in (
                (100, 1200, 2400, False),
                (120, 1000, 1600, True),
                (150, 800, 2000, False),
            ):
                launcher = desktop.install(folder, image, graphics="virtio-gpu")
                with run_guest(launcher, tablet) as (q, serial, guest):
                    wait_for(serial, b"DISPLAY=virtio-gpu-2d", guest)
                    if zoom == 100:
                        enroll(q)
                    else:
                        for char in PASSWORD:
                            key(q, char)
                            time.sleep(.03)
                        key(q, "ret")
                    wait_for(serial, OPEN, guest)
                    self.check_display(folder, q, serial, guest, zoom, logical, output, live)
                    self.assertNotIn(b"EXCEPTION", serial.read_bytes())

    def check_display(self, folder, q, serial, guest, zoom, logical, output, live):
        height = logical * 3 // 5
        dx, dy = (logical - 800) // 2, (height - 480) // 2

        def click(x, y):
            for down in (True, False):
                absolute_position(q, round(x * 32767 / (logical - 1)),
                                  round(y * 32767 / (height - 1)), down)

        def shot():
            path = folder / "display.ppm"
            command(q, "screendump", filename=str(path), format="ppm")
            pixels, w, h = read_pixels(path, dimensions=None)
            self.assertEqual((w, h), (output, output * 3 // 5))
            return pixels

        def pixel(pixels, x, y):
            offset = ((y * output // logical) * output + x * output // logical) * 3
            return pixels[offset:offset + 3].hex()

        def wait_pixels(expected):
            deadline = time.monotonic() + 25
            while True:
                frame = shot()
                actual = {point: pixel(frame, *point) for point in expected}
                if expected == actual:
                    return frame
                if time.monotonic() >= deadline:
                    self.assertEqual(actual, expected, f"UI at {zoom}%")
                time.sleep(.08)

        # Check the actual wallpaper and its moving wave before covering it with Settings.
        # The login screen shares its wallpaper with the desktop. The white clock
        # appears only when the compositor has actually presented the new scene.
        deadline = time.monotonic() + 25
        while True:
            home = shot()
            clock = home[73 * output // logical * output * 3:143 * output // logical * output * 3]
            if clock.count(b"\xff\xff\xff") > 1000:
                break
            if time.monotonic() >= deadline:
                self.fail(f"Desktop clock missing at {zoom}%")
            time.sleep(.08)
        self.assertEqual(pixel(home, 25, 25), "3049ac" if zoom == 100 else "06617b")
        first = (height * 5 // 8 * output // logical) * output * 3
        last = ((height * 5 // 8 + 38) * output // logical) * output * 3

        def wave(frame):
            return zlib.crc32(frame[first:last])

        time.sleep(.45)
        self.assertEqual(wave(home) != wave(shot()), live, f"Wallpaper motion at {zoom}%")

        click(logical // 2 + 52, height - 30)
        wait_for(serial, b"DESKTOP_VIEW=settings", guest)
        click(dx + 153, dy + 269)
        # The rounded controls are centered in an 800x480 logical window.
        # Reading their selected fill also verifies the effective UI scale.
        wait_pixels({
            (dx + (348 if zoom == 100 else 548), dy + 233): "1588ce",
            (dx + (661 if live else 683), dy + 252): "077cb3" if live else "879bad",
            (dx + {100: 435, 120: 528, 150: 621}[zoom], dy + 278): "126396",
            (dx + {2400: 435, 2000: 528, 1600: 621}[output], dy + 313): "126396",
        })
        if zoom == 150:
            return
        # Select Forêt and turn motion on, then off again on the second boot.
        controls = ([(552, 203), (661, 250), (552, 285), (655, 323)] if zoom == 100
                    else [(661, 250), (655, 285), (552, 323)])
        for count, (x, y) in enumerate(controls, 1):
            click(dx + x, dy + y)
            deadline = time.monotonic() + 25
            while serial.read_bytes().count(b"DESKTOP_DISPLAY_SAVED") < count:
                if time.monotonic() >= deadline:
                    self.fail(f"Setting {(x, y)} did not persist at {zoom}%")
                time.sleep(.04)
