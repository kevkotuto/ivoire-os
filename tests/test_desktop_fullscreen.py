"""Verify immersive desktop presentation and restoration against the QEMU scanout."""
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


class Fullscreen(unittest.TestCase):
    def test_immersive_files_and_terminal(self):
        with tempfile.TemporaryDirectory(dir=ROOT/"build") as temp:
            folder = Path(temp)
            launcher = desktop.install(folder,desktop.kernel())
            def tablet(config):
                args = config["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"
            with run_guest(launcher,tablet) as (q,log,guest):
                def mouse(x,y,down=None):
                    absolute_position(q,round(x*32767/799),round(y*32767/479),down)
                def click(x,y):
                    mouse(x,y,True)
                    mouse(x,y,False)
                def pixels(box):
                    previous=None
                    for _ in range(40):
                        time.sleep(.10)
                        current=region(capture(q,folder/"frame.ppm"),*box)
                        if current == previous:
                            return current
                        previous=current
                    self.fail("Unstable scanout")
                target=Path(os.environ.get("IVOIRE_DESKTOP_CAPTURES",folder))
                target.mkdir(exist_ok=True,parents=True)
                def snap(name):
                    command(q,"screendump",filename=str(target/name),format="png")
                wait_for(log,b"IVOS_BOOT=normal",guest)
                enroll(q)
                wait_for(log,OPEN,guest)
                reveal_dock(q,250)
                click(250,449)
                wait_for(log,b"DESKTOP_VIEW=files",guest)
                mouse(720,352)
                box=(0,0,125,110)
                normal=pixels(box)
                # Arrange is the top button of the floating left rail.
                click(97,196)
                click(172,340)
                mouse(720,352)
                immersive=pixels(box)
                home_content=pixels((155,43,520,210))
                self.assertNotEqual(normal,immersive)
                snap("classeur-plein-ecran.png")
                mouse(400,1)
                top=pixels(box)
                self.assertNotEqual(top,immersive)
                click(339,18)   # New tab in the revealed fullscreen header.
                click(386,82)   # Documents.
                mouse(720,352)
                empty=pixels(box)
                self.assertNotEqual(home_content,pixels((155,43,520,210)))
                mouse(400,1)
                pixels(box)
                snap("classeur-plein-ecran-barre.png")
                mouse(720,352)
                pixels(box)
                mouse(399,479)
                hidden_dock=pixels((247,430,120,22))
                mouse(720,352)
                self.assertNotEqual(hidden_dock,pixels((247,430,120,22)))
                key(q,"esc")
                self.assertEqual(normal,pixels(box))
                # Restore the exact maximized geometry with the second F11.
                press_shortcut(q,"ctrl","ret")
                maximized=pixels(box)
                self.assertNotEqual(normal,maximized)
                key(q,"f11")
                self.assertEqual(empty,pixels(box))
                key(q,"f11")
                self.assertEqual(maximized,pixels(box))
                press_shortcut(q,"ctrl","t")
                wait_for(log,b"DESKTOP_VIEW=terminal",guest)
                prompt=(17,2,355,27)
                old=pixels(prompt)
                key(q,"f11")
                before=pixels(prompt)
                self.assertNotEqual(before,old)
                for ch in "echo test":
                    key(q,"spc" if ch==" " else ch)
                self.assertNotEqual(before,pixels(prompt))
                key(q,"ret")
                pixels(prompt)
                snap("terminal-plein-ecran.png")
                key(q,"esc")
                self.assertEqual(old,pixels(prompt))
                # Other applications use their existing surface with the title cropped.
                # The hit target follows the crop as well as the raster.
                reveal_dock(q,450)
                click(450,449)
                wait_for(log,b"DESKTOP_VIEW=settings",guest)
                mouse(700,360)
                key(q,"f11")
                detail=(340,14,370,88)
                general=pixels(detail)
                click(110,234)  # Display in the scaled Settings sidebar.
                self.assertNotEqual(general,pixels(detail))
                key(q,"esc")
                mouse(720,352)
                self.assertNotEqual(pixels(box),empty)
