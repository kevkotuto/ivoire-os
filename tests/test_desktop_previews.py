"""Verify Espace, adjacent-file navigation and filmstrip motion in QEMU."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_display import tablet
from tests.test_desktop_install import absolute_position
from tools import desktop, media_preview
from tools.arm64 import ROOT
from tools.bench_desktop import key
from tools.bench_raspi4 import command
from tools.raspi4 import read_pixels


@unittest.skipUnless(shutil.which("ffmpeg") and shutil.which("ffprobe"), "FFmpeg needed for import")
class PreviewNavigation(unittest.TestCase):
    def test_filmstrip_waveform_and_source(self):
        kernel = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            movie, sound, script = [folder / name for name in ("a.mp4", "b.wav", "c.js")]
            for source, path in (("testsrc2=s=128x96:r=8", movie), ("sine=frequency=440", sound)):
                subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", source, "-t", "2",
                                str(path)], check=True, timeout=20)
            script.write_text("throw new Error('preview only')")
            media_preview.create_disk(folder / "data.img", [movie, sound, script])
            launcher = desktop.install(folder, kernel, graphics="virtio-gpu")
            with run_guest(launcher, tablet) as (q, serial, guest):
                def until(token, count):
                    deadline = time.monotonic() + 12
                    while serial.read_bytes().count(token) < count:
                        self.assertLess(time.monotonic(), deadline, (token, count))
                        time.sleep(.04)

                def frame():
                    path = folder / "preview.ppm"
                    command(q, "screendump", filename=str(path), format="ppm")
                    pixels, w, h = read_pixels(path, dimensions=None)
                    self.assertEqual((w, h), (2400, 1440))
                    return pixels

                def patch(pixels, x, y, w, h):
                    return b"".join(pixels[(row*2400+x*2)*3:(row*2400+x*2+w*2)*3]
                                    for row in range(2*y, 2*(y+h)))

                def center():
                    return patch(frame(), 710, 341, 220, 94)

                enroll(q)
                wait_for(serial, OPEN, guest)
                time.sleep(.8)
                for down in (True, False):
                    absolute_position(q, round(444*32767/1199), round(690*32767/719), down)
                until(b"DESKTOP_VIEW=files", 1)
                time.sleep(.9)
                parent = (323, 191, 179, 32)
                tabs = patch(frame(), *parent)
                self.assertIn(bytes.fromhex("faf7ef"), tabs)
                for code in ("right", "right", "spc"):
                    key(q, code)
                    time.sleep(.22)
                until(b"DESKTOP_MEDIA_PREVIEW", 1)
                time.sleep(.7)
                first = center()
                for _ in range(10):
                    time.sleep(.26)
                    if first != center():
                        break
                else:
                    self.fail("No animated preview frames")
                key(q, "right")
                until(b"DESKTOP_MEDIA_PREVIEW", 2)
                time.sleep(.7)
                wave = center()
                # The preview has its own title bar and a separate drag target.
                still = frame()
                self.assertEqual(patch(still, *parent), tabs)
                title = patch(still, 940, 237, 164, 27)
                self.assertIn(bytes.fromhex("faf7ef"), title)
                for x, y, down in ((778, 250, True), (722, 320, True), (722, 320, False)):
                    absolute_position(q, round(x*32767/1199), round(y*32767/719), down)
                    time.sleep(.2)
                deadline = time.monotonic() + 8
                while True:
                    moved = frame()
                    if patch(moved, 884, 307, 164, 27) == title:
                        break
                    self.assertLess(time.monotonic(), deadline, "Preview failed to move independently")
                self.assertEqual(patch(moved, *parent), tabs)
                self.assertNotEqual(first, wave)
                previews = serial.read_bytes().count(b"DESKTOP_VIEW=preview")
                key(q, "right")
                until(b"DESKTOP_VIEW=preview", previews+1)
                time.sleep(.7)
                self.assertNotEqual(wave, center())
                self.assertEqual(serial.read_bytes().count(b"DESKTOP_MEDIA_PREVIEW"), 2)
                previews = serial.read_bytes().count(b"DESKTOP_VIEW=preview")
                key(q, "spc")
                time.sleep(.7)
                self.assertEqual(patch(frame(), *parent), tabs)
                key(q, "spc")
                until(b"DESKTOP_VIEW=preview", previews+1)
                self.assertEqual(serial.read_bytes().count(b"DESKTOP_MEDIA_PREVIEW"), 2)
                self.assertNotIn(b"EXCEPTION", serial.read_bytes())
