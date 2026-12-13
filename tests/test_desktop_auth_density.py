"""Exercise the centered setup assistant and its pointer targets on the 1200×720 logical desktop."""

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


def wait_color(qmp, folder, x, y, target):
    until = time.monotonic() + 18
    while time.monotonic() < until:
        pixels, width = capture(qmp, folder / "view.ppm")
        offset = (2 * y * width + 2 * x) * 3
        if pixels[offset:offset + 3] == bytes.fromhex(target):
            return
        time.sleep(.08)
    raise AssertionError(f"Missing {target} at logical position {(x, y)}")


def wait_step(qmp, folder, step):
    # Only the active step has a wider dot. Wait for it before sending a
    # burst of input, especially during the first full wallpaper redraw.
    wait_color(qmp, folder, 546 + step * 20, 557, "355f49")


def type_setup_secret(qmp, folder, value):
    # Password/PIN confirmation shares the previous progress dot. Wait for
    # the empty field and then its caret, keeping VirtIO input bursts small.
    wait_color(qmp, folder, 444, 380, "355f49")
    for index, char in enumerate(value, 1):
        key(qmp, char)
        time.sleep(.03)
        if index % 8 == 0 or index == len(value):
            wait_color(qmp, folder, 444 + index * 10, 380, "355f49")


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
                    time.sleep(0.03)

            def type_login(qmp, text):
                wait_color(qmp, folder, 690, 451, "355f49")
                for first in range(0, len(text), 6):
                    chunk = text[first:first + 6]
                    type_text(qmp, chunk)
                    wait_color(qmp, folder, 602 + (first + len(chunk)) * 4, 458, "355f49")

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
                wait_for(serial, b"IVOS_BOOT=normal", guest)
                click(qmp, 100, 100)  # dismiss the greeting without changing a choice
                wait_color(qmp, folder, 660, 365, "355f49")
                pixels, width = snap(qmp, "creation-2400")
                self.assertEqual(width, 2400)
                self.assertEqual(len(pixels), width * 1440 * 3)

                def color(x, y):
                    i = (2 * y * width + 2 * x) * 3
                    return pixels[i : i + 3]

                # The 664-point setup card stays centered in the full logical desktop.
                for inside, outside in ((270, 266), (930, 934)):
                    self.assertEqual(color(inside, 365), bytes.fromhex("fbfaf7"))
                    self.assertNotEqual(color(outside, 365), bytes.fromhex("fbfaf7"))

                def advance(step=None):
                    click(qmp, 883, 557)
                    if step is not None:
                        wait_step(qmp, folder, step)
                    else:
                        time.sleep(.17)

                # Exercise the language hitboxes, continue to keyboard and return.
                click(qmp, 610, 414)
                wait_color(qmp, folder, 660, 414, "355f49")
                advance()
                wait_color(qmp, folder, 660, 365, "355f49")
                click(qmp, 317, 557)
                wait_color(qmp, folder, 660, 414, "355f49")
                click(qmp, 610, 365)
                wait_color(qmp, folder, 660, 365, "355f49")
                advance(1)
                advance(2)
                for text, step in ((USERNAME, 3), (PASSWORD, None), (PASSWORD, 4)):
                    click(qmp, 556, 387)
                    if text == USERNAME:
                        type_text(qmp, text)
                    else:
                        type_setup_secret(qmp, folder, text)
                    advance(step)
                advance(5)  # opt out of the PIN
                click(qmp, 795, 397)  # select the sixth avatar
                wait_color(qmp, folder, 795, 361, "355f49")
                snap(qmp, "avatar-2400")
                advance(6)
                advance()
                wait_for(serial, OPEN, guest)
            config_path.write_bytes(original_config)
            with run_guest(launcher, tablet) as (qmp, serial, guest):
                pixels, width = snap(qmp, "connexion-2400")
                # Both ends of the input surface must be equidistant from the avatar axis.
                def pixel(x, y):
                    start = 3*(y*width+x)
                    return pixels[start:start+3].hex()
                xs = [x for x in range(940,1460) if pixel(x,922) == "fffffe"]
                self.assertTrue(xs)
                self.assertLessEqual(abs(min(xs)+max(xs)+1-width), 2)
                self.assertEqual(pixel(1410,922), "355f49")
                click(qmp, 548, 457)
                type_login(qmp, PASSWORD)
                click(qmp, 691, 460)
                wait_for(serial, OPEN, guest)

                key(qmp, "f4")
                wait_for(serial, b"DESKTOP_VIEW=search", guest)
                type_text(qmp, "lock")
                key(qmp, "ret")
                wait_color(qmp, folder, 690, 451, "355f49")
                snap(qmp, "verrouillage-2400")
                type_login(qmp, "incorrect")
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
                type_login(qmp, PASSWORD)
                click(qmp, 692, 460)
                deadline = time.monotonic() + 15
                while (
                    time.monotonic() < deadline and serial.read_bytes().count(OPEN) < 2
                ):
                    time.sleep(0.08)
                self.assertEqual(serial.read_bytes().count(OPEN), 2)
