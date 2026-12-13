"""Exercise rapid pointer reversals and Navi's dock menu on real VirtIO scanout."""
import os
from pathlib import Path
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, region
from tools.bench_raspi4 import command


class DesktopShake(unittest.TestCase):
    def test_navi_survives_pointer_reversals_and_pairs_with_terminal(self):
        image = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, image, graphics="virtio-gpu")

            def tablet(config):
                args = config["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"

            with run_guest(launcher, tablet) as (q, serial, guest):
                def move(x, y, down=None):
                    absolute_position(q, round(x * 32767 / 1199), round(y * 32767 / 719), down)

                def click(x, y):
                    move(x, y, True)
                    move(x, y, False)

                def save(name):
                    if captures := os.environ.get("IVOIRE_DESKTOP_CAPTURES"):
                        target = Path(captures).resolve()
                        target.mkdir(parents=True, exist_ok=True)
                        command(q, "screendump", filename=str(target / f"shake-{name}.png"),
                                format="png")

                def presented(name, ready):
                    deadline = time.monotonic() + 8
                    while True:
                        frame = capture(q, folder / "screen.ppm")
                        self.assertEqual(frame[1], 2400)
                        if ready(frame):
                            return frame
                        if time.monotonic() >= deadline:
                            save(f"failed-{name}")
                            self.fail(f"Timed out waiting for {name} on VirtIO scanout")
                        time.sleep(.04)

                def pointer_at(frame, x, y):
                    return bytes.fromhex("666970") in region(frame, x, y, 22, 22)

                enroll(q)
                wait_for(serial, OPEN, guest)
                presented("desktop", lambda f: region(f, 16, 676, 72, 28).count(
                    bytes.fromhex("1d1b19")) > 1000)
                click(450, 688)
                wait_for(serial, b"DESKTOP_VIEW=files", guest)
                park = (1040, 550)
                move(*park)
                heading = (497, 234, 130, 28)
                base = presented("Navi", lambda f: pointer_at(f, *park) and
                                 region(f, *heading).count(bytes.fromhex("faf7ef")) > 50)
                save("before")
                # Keep the clock and dock out of the comparison. Include the window
                # rail, the complete window and both endpoints on bare wallpaper.
                workspace = (180, 165, 810, 375)
                expected = region(base, *workspace)
                anchors = (heading, (330, 444, 130, 55))
                # Each burst is bounded by the 64-descriptor VirtIO input ring.
                # Cross the rail, sidebar, animated file icons and the far edge.
                start = 240
                for i, x in enumerate((912, 355, 830, 240, 740, 410, 912, 240)):
                    y = 320 + i * 12
                    for j in range(15):
                        move(start + (x - start) * j // 15, 310 + ((i * 23 + j * 11) % 106))

                    def crossed(frame):
                        for box in anchors:
                            if region(frame, *box) != region(base, *box):
                                save(f"lost-{i}")
                                self.fail(f"Navi changed outside pointer path during burst {i}")
                        return pointer_at(frame, x, y)

                    move(x, y)
                    presented(f"burst-{i}", crossed)
                    start = x
                move(*park)
                presented("restored", lambda f: pointer_at(f, *park) and
                          region(f, *workspace) == expected)
                save("restored")

                move(450, 719)
                move(450, 688)
                presented("dock", lambda f: pointer_at(f, 445, 688))
                command(q, "input-send-event", events=[
                    {"type": "btn", "data": {"button": "right", "down": down}}
                    for down in (True, False)
                ])
                # Open Navi has four commands. The second is "Avec le Terminal".
                presented("menu", lambda f: region(f, 350, 567, 190, 22).count(
                    bytes.fromhex("232522")) > 35)
                save("menu")
                click(450, 579)
                wait_for(serial, b"DESKTOP_VIEW=terminal", guest)
                presented("paired", lambda f:
                          region(f, 60, 110, 135, 340).count(bytes.fromhex("181715")) > 50000
                          and region(f, 680, 180, 425, 270).count(bytes.fromhex("201e1c")) > 300000)
                save("paired")
