"""Verify the system status dock from the real ARM64 framebuffer and input queue."""
import os
from pathlib import Path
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


class SystemDrop(unittest.TestCase):
    def test_status_hover_separation_and_activation(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, desktop.kernel())

            def tablet(config):
                options = config["options"]
                if "virtio-mouse-device" in options:
                    options[options.index("virtio-mouse-device")] = "virtio-tablet-device"

            with run_guest(launcher, tablet) as (q, serial, guest):
                def move(x, y, state=None):
                    absolute_position(q, round(x*32767/799), round(y*32767/479), state)

                def click(x, y):
                    move(x, y, True)
                    move(x, y, False)

                def screenshot():
                    return capture(q, folder / "dock.ppm")

                def save(name):
                    where = Path(os.environ.get("IVOIRE_DESKTOP_CAPTURES", folder))
                    where.mkdir(parents=True, exist_ok=True)
                    command(q, "screendump", filename=str(where / (name + ".png")), format="png")

                enroll(q)
                wait_for(serial, OPEN, guest)
                move(290, 180)
                time.sleep(.35)
                idle = screenshot()
                button = (620, 435, 35, 30)
                gap = (654, 447, 7, 6)
                center = (510, 437, 97, 25)
                click(637, 450)  # Hidden button must not receive input.
                move(290, 180)
                time.sleep(.2)
                self.assertNotIn(b"DESKTOP_VIEW=tasks", serial.read_bytes())
                move(731, 451)
                samples = set()
                deadline = time.monotonic() + .5
                saw_neck = False
                while time.monotonic() < deadline:
                    frame = screenshot()
                    samples.add(region(frame, *button))
                    saw_neck |= region(frame, *gap) != region(idle, *gap)
                deployed = screenshot()
                self.assertGreaterEqual(len(samples | {region(idle,*button), region(deployed,*button)}), 3)
                self.assertTrue(saw_neck)
                self.assertNotEqual(region(idle, *button), region(deployed, *button))
                self.assertEqual(region(idle, *gap), region(deployed, *gap))
                self.assertEqual(region(idle, *center), region(deployed, *center))
                save("dock-systeme-detache")
                move(657, 450)
                time.sleep(.35)
                move(637, 450)
                time.sleep(.2)
                click(637, 450)
                wait_for(serial, b"DESKTOP_VIEW=tasks", guest)
                press_shortcut(q, "ctrl", "ret")
                move(290,180)
                time.sleep(.35)
                covered = region(screenshot(), *button)
                reveal_dock(q,735)
                move(735,450)
                time.sleep(.45)
                self.assertNotEqual(covered,region(screenshot(), *button))
                move(290,180)
                time.sleep(.35)
                self.assertEqual(covered,region(screenshot(), *button))
                press_shortcut(q, "ctrl", "w")
                wait_for(serial, b"DESKTOP_VIEW=desktop", guest)
                # Keyboard access to the quick panel, then the labelled T shortcut.
                press_shortcut(q, "ctrl", "shift", "q")  # A on the default French AZERTY keyboard.
                time.sleep(.3)
                quick = screenshot()
                self.assertNotEqual(region(quick,548,116,220,73),region(idle,548,116,220,73))
                save("dock-etats-wifi-batterie")
                key(q, "t")
                deadline=time.monotonic()+8
                while serial.read_bytes().count(b"DESKTOP_VIEW=tasks")<2 and time.monotonic()<deadline:
                    time.sleep(.1)
                self.assertGreaterEqual(serial.read_bytes().count(b"DESKTOP_VIEW=tasks"),2)
                # A tap on the explicitly labelled panel command also works without hover.
                reveal_dock(q,735)
                click(735,450)
                click(610,223)
                time.sleep(.3)
                self.assertGreaterEqual(serial.read_bytes().count(b"DESKTOP_VIEW=tasks"),3)
