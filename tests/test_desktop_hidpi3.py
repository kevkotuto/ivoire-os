"""Boot both native 3x scanout devices, exercise the heap with five resident applications and the search palette."""
import os
from pathlib import Path
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tests.test_desktop_performance import press_shortcut
from tools import desktop
from tools.arm64 import ROOT, build, rust_tools
from tools.bench_desktop import capture, region
from tools.bench_raspi4 import command


class Native3x(unittest.TestCase):
    def test_native_high_density_scanout_and_cursor(self):
        image = build("release", "server", rust_tools(), extra=("desktop-3x", "desktop-session"))[0]
        for graphics in ("ramfb", "virtio-gpu"):
            with self.subTest(graphics=graphics), tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
                folder = Path(tmp)
                launcher = desktop.install(folder, image, graphics=graphics)
                def tablet(config):
                    options = config["options"]
                    options[options.index("-m")+1] = "128M"
                    if "virtio-mouse-device" in options:
                        options[options.index("virtio-mouse-device")] = "virtio-tablet-device"
                with run_guest(launcher, tablet) as (q, serial, guest):
                    def move(x,y,state=None):
                        absolute_position(q,round(x*32767/1199),round(y*32767/719),state)
                    def shot():
                        return capture(q,folder/"display.ppm")
                    def app(x, marker):
                        event = b"DESKTOP_VIEW=" + marker
                        before = serial.read_bytes().count(event)
                        move(x,719)
                        move(x,688,True)
                        move(x,688,False)
                        deadline = time.monotonic() + 12
                        while time.monotonic() < deadline:
                            if serial.read_bytes().count(event) > before:
                                return
                            time.sleep(.04)
                        self.fail(f"Dock did not activate {marker!r}: {serial.read_bytes()[-360:]!r}")
                    enroll(q)
                    wait_for(serial,OPEN,guest)
                    move(205,170)
                    # Session creation precedes the first completed presentation.
                    # Wait for the white clock at native UI density on scanout.
                    deadline = time.monotonic() + 8
                    while True:
                        base = shot()
                        self.assertEqual(base[1], 2400)
                        self.assertEqual(len(base[0]), 2400 * 1440 * 3)
                        clock = region(base, 465, 73, 270, 70)
                        launcher = region(base, 16, 676, 72, 28)
                        if (clock.count(b"\xff" * 3) > 1700
                                and launcher.count(bytes.fromhex("1d1b19")) > 1000):
                            break
                        self.assertLess(time.monotonic(), deadline, "Desktop clock never appeared")
                        time.sleep(.08)
                    # Exclude the antialiased edge of the system tray, which
                    # may be painted after the launcher in the first frame.
                    corner = (1184, 704, 16, 16)
                    right = region(base, *corner)
                    ink = bytes.fromhex("666970")
                    self.assertNotIn(ink, right)
                    move(1199, 719)
                    deadline = time.monotonic() + 5
                    while region(shot(), *corner).count(ink) < 100:
                        self.assertLess(time.monotonic(), deadline, "Pointer did not reach the corner")
                        time.sleep(.04)
                    move(205,170)
                    deadline = time.monotonic() + 5
                    while region(shot(), *corner) != right:
                        self.assertLess(time.monotonic(), deadline, "Cursor left a trace at the corner")
                        time.sleep(.04)
                    if cap:=os.environ.get("IVOIRE_DESKTOP_CAPTURES"):
                        command(q,"screendump",filename=str(Path(cap).resolve()/f"bureau-3x-{graphics}.png"),format="png")
                    for x, page in ((455,b"files"),(551,b"search"),(650,b"settings"),(740,b"bin")):
                        app(x,page)
                    press_shortcut(q,"ctrl","t")
                    wait_for(serial,b"DESKTOP_VIEW=terminal",guest)
                    press_shortcut(q,"ctrl","shift","esc")
                    wait_for(serial,b"DESKTOP_VIEW=tasks",guest)
                    # While floating, Tasks starts below the old clock position.
                    # Opening the workspace hides the clock even in exposed desk space.
                    deadline = time.monotonic() + 8
                    while region(shot(), 465, 73, 270, 70).count(b"\xff" * 3) > 100:
                        self.assertLess(time.monotonic(), deadline, "Desktop clock remained above open windows")
                        time.sleep(.08)
                    press_shortcut(q, "ctrl", "ret")
                    while region(shot(), 465, 73, 270, 70).count(bytes.fromhex("e8ebf5")) < 500:
                        self.assertLess(time.monotonic(), deadline, "Maximized Tasks did not reach the top")
                        time.sleep(.08)
                    # Visiting Files again uses its retained surface after opening every app and the search palette.
                    app(455,b"files")
                    # Place Files at the bottom-right beyond both limits of the old 800×480 workspace.
                    move(832,201,True)
                    move(1132,550,False)
                    def title_at(box):
                        deadline=time.monotonic()+5
                        while time.monotonic()<deadline:
                            frame=shot()
                            if region(frame,*box).count(bytes.fromhex("232522"))>10:
                                return frame
                            time.sleep(.04)
                        self.fail(f"Window title did not reach {box}")
                    dragged=title_at((1032,385,145,32))
                    if cap:
                        command(q,"screendump",filename=str(Path(cap).resolve()/f"fenetres-1200x720-{graphics}.png"),format="png")
                    # Use its exterior maximize, then the maximized Arrange menu to tile bottom-right.
                    move(588,562,True); move(588,562,False)
                    time.sleep(.3)
                    move(20,319,True); move(20,319,False)
                    time.sleep(.25)
                    move(72,438,True); move(72,438,False)
                    tiled=title_at((1000,365,180,26))
                    self.assertTrue(region(tiled,840,520,160,82)!=region(base,840,520,160,82))
                    # The right quarter reserves 40 px for controls. Tabs wrap
                    # to their own row. Both layouts still draw native text.
                    heading = region(dragged, 799, 426, 130, 28)
                    self.assertGreater(heading.count(bytes.fromhex("faf7ef")), 50)
                    self.assertTrue(heading == region(tiled, 828, 445, 130, 28),
                                    "File browser heading was resampled after tiling")


    def test_original_logical_geometry_at_1x_and_2x(self):
        for scale in (1, 2):
            with self.subTest(scale=scale), tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
                folder=Path(tmp)
                launcher=desktop.install(folder,desktop.kernel(scale=scale))
                def tablet(config):
                    args=config["options"]
                    if "virtio-mouse-device" in args:
                        args[args.index("virtio-mouse-device")]="virtio-tablet-device"
                with run_guest(launcher,tablet) as (q,serial,guest):
                    enroll(q)
                    wait_for(serial,OPEN,guest)
                    time.sleep(.3)
                    frame=capture(q,folder/"legacy.ppm")
                    self.assertEqual(frame[1],800*scale)
                    self.assertEqual(len(frame[0]),800*480*3*scale**2)
                    for down in (True,False):
                        absolute_position(q,round(255*32767/799),round(448*32767/479),down)
                    wait_for(serial,b"DESKTOP_VIEW=files",guest)
