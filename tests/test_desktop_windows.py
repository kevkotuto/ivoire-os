"""Native app stacking, dragging, focus, tile layout, maximization and minimization."""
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
from tools.bench_desktop import capture, region
from tools.bench_raspi4 import command


class DesktopWindows(unittest.TestCase):
    def test_stack_and_placement(self):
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
                    if 432 <= y < 470:
                        reveal_dock(q, x)
                    mouse(x, y, True)
                    mouse(x, y, False)

                def frame():
                    # Poll beyond the scanout interval and compare the entire rendered frame.
                    previous = None
                    for _ in range(40):
                        time.sleep(.12)
                        current = capture(q, folder / "frame.ppm")
                        if current == previous:
                            return current
                        previous = current
                    self.fail("unstable scanout")

                enroll(q)
                wait_for(log, OPEN, guest)
                deadline = time.monotonic() + 8
                blank = frame()
                while region(blank, 16, 436, 72, 28).count(bytes.fromhex("1d1b19")) < 1000:
                    self.assertLess(time.monotonic(), deadline, "Apps launcher never appeared")
                    blank = frame()
                click(250, 449)
                wait_for(log, b"DESKTOP_VIEW=files", guest)
                source = frame()
                # Navi only occupies the trailing part of the title bar.
                def colors(rect):
                    data = region(source, *rect)
                    return set(zip(data[::3], data[1::3], data[2::3]))
                self.assertGreater(len(colors((170, 74, 110, 23))), 3)
                self.assertGreater(len(colors((568, 72, 105, 24))), 3)
                mouse(97, 277)
                hovered = frame()
                # The left part of the close button is clear of the cursor sprite.
                self.assertNotEqual(region(source, 81, 270, 6, 14), region(hovered, 81, 270, 6, 14))
                mouse(340, 170)
                cleared = frame()
                self.assertEqual(region(source, 81, 270, 6, 14), region(cleared, 81, 270, 6, 14))
                # Sample both directions. Under load a QMP screendump can
                # take longer than the animation's first few frames.
                arrow = (80, 244, 12, 14)
                rest = region(cleared, *arrow)
                motion = {rest}
                def animate_to(x, y):
                    mouse(x, y)
                    until = time.monotonic() + .5
                    while time.monotonic() < until:
                        motion.add(region(capture(q, folder / "motion.ppm"), *arrow))
                    end = region(frame(), *arrow)
                    motion.add(end)
                    return end
                self.assertNotEqual(animate_to(97, 250), rest)
                self.assertEqual(animate_to(340, 170), rest)
                self.assertGreaterEqual(len(motion), 3, "scanout should contain an intermediate arrow position")
                # The left stop moves the complete frame, including its rail.
                # A clamped drag must preserve every title pixel and its width.
                mouse(430, 84, True)
                mouse(150, 54, False)
                at_edge = frame()
                self.assertTrue(region(source, 540, 72, 132, 24) == region(at_edge, 472, 42, 132, 24),
                                "Dragging to the left edge rescaled or clipped Navi")
                self.assertTrue(region(source, 77, 188, 22, 96) == region(at_edge, 9, 158, 22, 96),
                                "Detached or cropped left command rail")
                mouse(362, 54, True)
                mouse(370, 54, False)
                moved = frame()
                box = (56, 305, 10, 25)
                self.assertNotEqual(region(moved, *box), region(blank, *box))
                self.assertEqual(region(moved, *box), region(source, 116, 335, 10, 25))
                click(450, 449)
                wait_for(log, b"DESKTOP_VIEW=settings", guest)
                stacked = frame()
                self.assertEqual(region(moved, *box), region(stacked, *box))
                overlap = (152, 164, 300, 112)
                self.assertNotEqual(region(moved, *overlap), region(stacked, *overlap))
                target = Path(os.environ.get("IVOIRE_DESKTOP_CAPTURES", folder))
                target.mkdir(exist_ok=True, parents=True)
                command(q, "screendump", filename=str(target / "fenetres.png"), format="png")
                # Click exposed Files content to raise it above Settings.
                click(60, 315)
                focused = frame()
                self.assertEqual(region(moved, *overlap), region(focused, *overlap))
                # Files covers part of the Settings rail. Clicking there belongs to Files.
                click(55, 229)
                self.assertEqual(region(frame(), *overlap), region(focused, *overlap))
                # Maximize Files and restore its exact dragged bounds.
                click(28, 220)
                maximized = frame()
                self.assertNotEqual(region(maximized, 740, 55, 38, 45), region(focused, 740, 55, 38, 45))
                self.assertGreater(region(maximized, 8, 194, 24, 86).count(bytes.fromhex("1d1b19")), 500)
                command(q, "screendump", filename=str(target / "fenetre-agrandie.png"), format="png")
                click(20, 269)
                restored = frame()
                self.assertEqual(region(moved, *overlap), region(restored, *overlap))
                # Arrange in the bottom-right quarter; Settings remains visible underneath.
                click(28, 166)
                frame()
                click(105, 283)
                tiled = frame()
                self.assertEqual(region(tiled, 155, 112, 180, 78), region(stacked, 155, 112, 180, 78))
                command(q, "screendump", filename=str(target / "fenetres-quart.png"), format="png")
                # Maximizing a tiled app must return it to the same quarter.
                click(418, 380)
                expanded = frame()
                self.assertTrue(region(expanded, *overlap) != region(tiled, *overlap))
                click(20, 269)
                self.assertTrue(region(frame(), 455, 257, 200, 81) == region(tiled, 455, 257, 200, 81))
                # Minimize then reactivate from the dock, preserving the tiled bounds.
                click(418, 353)
                reveal_dock(q, 250)
                minimized = frame()
                # A click outside the rail merely raises Settings. Require the
                # minimized Navi chip, not just a change in the overlap.
                chip = (356, 401, 84, 14)
                fill = bytes.fromhex("ecece6")
                self.assertGreater(region(minimized, *chip).count(fill), 500)
                self.assertNotEqual(region(tiled, 455, 257, 200, 81), region(minimized, 455, 257, 200, 81))
                click(250, 449)
                resumed = frame()
                self.assertLess(region(resumed, *chip).count(fill), 100)
                self.assertEqual(region(tiled, 455, 257, 200, 81), region(resumed, 455, 257, 200, 81))
                # Left tiling reserves an on-screen gutter. Its Close button remains reachable.
                press_shortcut(q, "ctrl", "left")
                left_tiled = frame()
                self.assertNotEqual(region(left_tiled, 9, 206, 20, 77), region(resumed, 9, 206, 20, 77))
                command(q, "screendump", filename=str(target / "fenetre-rail-gauche.png"), format="png")
                click(20, 296)
                self.assertEqual(region(frame(), *overlap), region(stacked, *overlap))
