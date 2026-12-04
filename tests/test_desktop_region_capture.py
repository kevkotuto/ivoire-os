"""Select a region in the guest and compare the persisted PNG with clean QMP pixels."""
import os
from pathlib import Path
import struct
import tempfile
import time
import unittest
import zlib

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tests.test_desktop_performance import press_shortcut
from tests.test_persist_cut import verified_copy
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command


class RegionCapture(unittest.TestCase):
    def test_native_selection_and_escape(self):
        with tempfile.TemporaryDirectory(dir=ROOT/"build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, desktop.kernel(scale=3), graphics="virtio-gpu")
            def tablet(cfg):
                args = cfg["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"
            with run_guest(launcher, tablet) as (q, serial, guest):
                def point(x,y,down=None):
                    absolute_position(q, round(x*32767/1199), round(y*32767/719),down)
                press_shortcut(q, "meta_l","shift","4")
                enroll(q)
                wait_for(serial, OPEN, guest)
                self.assertNotIn(b"IVOS_CAPTURE_SELECT",serial.read_bytes())
                point(200,90)
                time.sleep(.35)
                clean = capture(q,folder/"frame.ppm")
                expected = region(clean,555,75,91,68)
                press_shortcut(q,"meta_l","shift","4")
                wait_for(serial,b"IVOS_CAPTURE_SELECT",guest)
                point(645,142,True)
                point(555,75)
                time.sleep(.2)
                overlay = capture(q,folder/"frame.ppm")
                self.assertNotEqual(region(overlay,555,75,91,68),expected)
                if target:=os.environ.get("IVOIRE_CURSOR_PREVIEWS"):
                    command(q,"screendump",filename=str(Path(target).resolve()/"reticule-selection.png"),format="png")
                point(555,75,False)
                wait_for(serial,b"IVOS_CAPTURE_SAVED",guest)
                press_shortcut(q,"ctrl","shift","4")
                point(660,150,True)
                point(700,180)
                key(q,"esc")
                point(700,180,False)
                time.sleep(.15)
                self.assertEqual(serial.read_bytes().count(b"IVOS_CAPTURE_SELECT"),2)
                self.assertEqual(serial.read_bytes().count(b"IVOS_CAPTURE_SAVED"),1)
            _, image=max(item for i in (0,1) if (item:=verified_copy(folder/"data.img",i)))
            self.assertIn(b"Capture-001.png",image)
            self.assertNotIn(b"Capture-002.png",image)
            start=image.index(b"\x89PNG\r\n\x1a\n",image.index(b"Capture-001.png"))
            w,h=struct.unpack_from(">II",image,start+16)
            self.assertEqual((w,h),(182,136))
            n,tag=struct.unpack_from(">I4s",image,start+33)
            self.assertEqual(tag,b'IDAT')
            filtered=zlib.decompress(image[start+41:start+41+n])
            row_bytes=w*3
            for y in range(h):
                row=expected[y*row_bytes:(y+1)*row_bytes]
                at=y*(row_bytes+1)
                mode=filtered[at]
                self.assertIn(mode,(1,2))
                prior=(b'\0\0\0'+row[:-3]) if mode==1 else (expected[(y-1)*row_bytes:y*row_bytes] if y else bytes(row_bytes))
                self.assertEqual(filtered[at+1:at+1+row_bytes],bytes((v-p)&255 for v,p in zip(row,prior)))
