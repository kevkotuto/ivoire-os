"""Capture the native ZIP tile at rest and fully open, then verify it closes."""
import io
import os
from pathlib import Path
import tempfile
import time
import unittest
import zipfile

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position, reveal_dock
from tests.test_lecture import fixture_disk
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, region
from tools.bench_raspi4 import command


class ZipHover(unittest.TestCase):
    def test_unzip_and_rezip_from_native_pointer(self):
        with tempfile.TemporaryDirectory(dir=ROOT/"build") as directory:
            folder=Path(directory)
            launcher=desktop.install(folder,desktop.kernel(scale=1))
            zipped=io.BytesIO()
            with zipfile.ZipFile(zipped,"w") as archive:
                archive.writestr("test.txt","ivOS")
            fixture_disk(folder/"data.img",{"home":{"Test.ZIP":zipped.getvalue()}})
            def tablet(config):
                args=config["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")]="virtio-tablet-device"
            with run_guest(launcher,tablet) as (q,serial,guest):
                def move(x,y,down=None):
                    absolute_position(q,round(x*32767/799),round(y*32767/479),down)
                def icon():
                    return region(capture(q,folder/"zip.ppm"),335,177,45,43)
                target=Path(os.environ.get("IVOS_ZIP_CAPTURES",folder))
                target.mkdir(parents=True,exist_ok=True)
                enroll(q)
                wait_for(serial,OPEN,guest)
                reveal_dock(q,248)
                move(248,449,True);move(248,449,False)
                wait_for(serial,b"DESKTOP_VIEW=files",guest)
                move(270,300)
                time.sleep(.4)
                closed=icon()
                self.assertGreater(len(set(closed)),24)
                command(q,"screendump",filename=str(target/"zip-ferme.png"),format="png")
                # Hover the label; the pointer is outside our measured icon pixels.
                move(344,235)
                poses=set()
                started=time.monotonic()
                while time.monotonic()-started<.65:
                    poses.add(icon())
                opened=icon()
                command(q,"screendump",filename=str(target/"zip-ouvert.png"),format="png")
                self.assertNotEqual(opened,closed)
                self.assertGreaterEqual(len(poses),3)
                deadline=time.monotonic()+3
                while icon()!=closed:
                    self.assertLess(time.monotonic(),deadline)
                # Staying on the same tile leaves it closed until a fresh entry.
                time.sleep(.5)
                self.assertEqual(icon(),closed)
                move(270,300)
                move(344,235)
                time.sleep(.38)
                self.assertNotEqual(icon(),closed)
                move(270,300)
                time.sleep(.18)
                self.assertEqual(icon(),closed)
