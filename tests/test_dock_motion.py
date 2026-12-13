"""Probe the animated dock and the minimise/restore path on a fresh 3× VM."""
from contextlib import contextmanager
from pathlib import Path
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tools import desktop
from tools.arm64 import ROOT
from tools.arm64_elf import ELF, KERNEL_BASE
from tools.bench_desktop import capture, physical_word, region


class DockMotion(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.image = desktop.kernel(scale=3)

    @contextmanager
    def session(self):
        with tempfile.TemporaryDirectory(dir=ROOT/"build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, self.image, graphics="virtio-gpu")

            def tablet(cfg):
                args = cfg["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"

            with run_guest(launcher, tablet) as (q, serial, guest):
                enroll(q)
                wait_for(serial, OPEN, guest)
                base = physical_word(q, ELF(self.image).symbols["RAMFB_PHYSICAL_BASE"]-KERNEL_BASE, "g")

                def pixel(x, y):
                    return physical_word(q, base+4*(y*2400+x), "w") & 0xffffff

                def move(x, y, down=None):
                    absolute_position(q, round(x*32767/1199), round(y*32767/719), down)

                def snapshot():
                    return capture(q, folder/"shot.ppm")

                def open_files():
                    move(444, 688, True)
                    move(444, 688, False)
                    wait_for(serial, b"DESKTOP_VIEW=files", guest)
                    move(205, 170)
                    time.sleep(.5)

                move(205, 170)
                time.sleep(.35)
                yield move, pixel, snapshot, open_files

    def test_hover_and_return_to_rest(self):
        with self.session() as (move, pixel, snapshot, open_files):
            for windows in (False, True):
                if windows:
                    open_files()
                move(870, 719)
                time.sleep(.35)
                # Include the entire expanding capsule and surrounding wallpaper.
                box = (370, 598, 480, 118)
                before = region(snapshot(), *box)
                # Probe the capsule at six positions as it unfolds.
                probes = [791, 793, 795, 797, 799, 801]
                def width():
                    return sum(pixel(2*x, 2*688) < 0x909090 for x in probes)
                self.assertEqual(width(), 0)
                move(652, 688)
                samples = []
                deadline = time.monotonic()+3
                while time.monotonic() < deadline:
                    value = width()
                    if value == 6:
                        break
                    samples.append(value)
                    time.sleep(.003)
                self.assertEqual(value, 6)
                self.assertTrue(any(0 < n < 6 for n in samples))
                time.sleep(.15)
                self.assertNotEqual(before, region(snapshot(), *box))
                move(870, 719)
                deadline = time.monotonic() + 2
                while time.monotonic() < deadline:
                    if before == region(snapshot(), *box):
                        break
                    time.sleep(.04)
                else:
                    self.fail("Collapsed dock did not restore its pixels")

    def test_minimize_and_restore_through_shelf(self):
        with self.session() as (move, pixel, snapshot, open_files):
            open_files()
            original = snapshot()
            self.assertEqual(original[1], 2400)
            interior = (337, 255, 507, 230)
            chip = (556, 641, 84, 14)
            fill = bytes.fromhex("ecece6")

            def transition(x, y):
                # The vertical gap between the window (bottom 528) and chip
                # (top 638) only contains window pixels during the funnel.
                probe = (2*600, 2*573)
                background = pixel(*probe)
                move(x, y, True)
                # Send release separately, early in the animation. A press
                # and release coalesced in one worker pass cannot catch a
                # regression that interrupts the transition on mouse-up.
                time.sleep(.045)
                move(x, y, False)
                deadline = time.monotonic()+3
                seen = False
                while time.monotonic() < deadline:
                    value = pixel(*probe)
                    if value != background:
                        seen = True
                    elif seen:
                        break
                    time.sleep(.005)
                self.assertTrue(seen, "no intermediate window pixels in the dock corridor")
                self.assertEqual(pixel(*probe), background)
                time.sleep(.35)
                move(205, 170)
                time.sleep(.35)
                return snapshot()

            minimized = transition(288, 343)
            self.assertGreater(region(minimized, *chip).count(fill), 500)
            self.assertNotEqual(region(original, *interior), region(minimized, *interior))
            restored = transition(600, 648)
            self.assertLess(region(restored, *chip).count(fill), 100)
            self.assertEqual(region(original, *interior), region(restored, *interior))

    def test_global_menu_and_smart_dock(self):
        with self.session() as (move, pixel, snapshot, open_files):
            def click(x, y):
                move(x, y, True)
                time.sleep(.08)
                move(x, y, False)
                time.sleep(.55)

            def area(*box):
                return region(snapshot(), *box)

            dock = (403, 665, 365, 46)
            title = (58, 2, 48, 26)
            desktop = area(*title)
            click(210, 15)  # Window
            click(237, 78)  # Terminal
            self.assertNotEqual(desktop, area(*title))
            self.assertIn(bytes.fromhex("201e1c"), area(390, 250, 55, 30))
            click(269, 15)
            click(278, 52)  # Terminal help
            self.assertIn(bytes.fromhex("ffffff"), area(393, 230, 295, 55))
            move(360, 250)
            time.sleep(.3)
            self.assertIn(bytes.fromhex("f6f5f1"), area(*dock))
            click(210, 15)
            click(232, 78)  # Zoom
            move(360, 250)
            time.sleep(.5)
            hidden = area(*dock)
            self.assertNotIn(bytes.fromhex("f6f5f1"), hidden)
            move(610, 719)
            time.sleep(.5)
            self.assertNotEqual(hidden, area(*dock))
            move(360, 250)
            time.sleep(.5)
            self.assertEqual(hidden, area(*dock))

    def test_bar_tracks_labels_and_settings_hover(self):
        with self.session() as (move, pixel, snapshot, open_files):
            def click(x, y):
                move(x, y, True)
                move(x, y, False)
                time.sleep(.65)

            click(210, 15)
            click(237, 78)
            click(81, 15)
            shell = region(snapshot(), 60, 37, 155, 65)
            move(141, 13)
            time.sleep(.4)
            self.assertNotEqual(shell, region(snapshot(), 60, 37, 155, 65))
            click(720, 140)
            click(30, 15)
            click(64, 54)
            before = snapshot()
            move(310, 390)
            time.sleep(.45)
            after = snapshot()
            area = (431, 375, 24, 20)
            self.assertNotEqual(region(before, *area), region(after, *area))
            self.assertEqual(region(before, 500, 252, 260, 140), region(after, 500, 252, 260, 140))
            move(600, 560)
            time.sleep(.5)
            self.assertEqual(region(before, *area), region(snapshot(), *area))
