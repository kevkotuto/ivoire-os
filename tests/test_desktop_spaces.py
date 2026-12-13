"""The QEMU tablet provides buttons and keys, not contact identities."""
from pathlib import Path
import tempfile
import time
import unittest

from tools import desktop
from tools.arm64 import ROOT
from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for, key
from tests.test_desktop_display import tablet
from tests.test_desktop_install import absolute_position
from tests.test_desktop_performance import press_shortcut
from tools.bench_desktop import capture, region


class Spaces(unittest.TestCase):
    def test_navi_returns_and_sona_stays_in_guest(self):
        image = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT/'build') as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, image, graphics="virtio-gpu")
            with run_guest(launcher, tablet) as (q, serial, guest):
                def click(x,y):
                    for down in (True,False):
                        absolute_position(q,round(x*32767/1199),round(y*32767/719),down)
                    time.sleep(.45)

                def grid():
                    return region(capture(q,folder/'frame.ppm'),480,262,400,205)

                enroll(q)
                wait_for(serial, OPEN, guest)
                time.sleep(.5)
                click(444,689)
                wait_for(serial,b"DESKTOP_VIEW=files",guest)
                original=grid()
                press_shortcut(q,"ctrl","alt","right")
                wait_for(serial,b"IVOS_SPACE_2",guest)
                time.sleep(.6)
                self.assertNotEqual(original,grid())
                click(148,689)
                wait_for(serial,b"IVOS_SPACE_3",guest)
                click(108,689)
                wait_for(serial,b"IVOS_SPACE_1",guest)
                self.assertEqual(original,grid())

                click(52,719)
                click(52,689)
                click(804,465)
                wait_for(serial,b"IVOS_SONA_NATIVE",guest)
                self.assertNotIn(b"IVOS_MAC_",serial.read_bytes())
