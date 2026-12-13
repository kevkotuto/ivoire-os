"""Check the isolated local document viewer and terminal activity on ARM64."""
from pathlib import Path
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_display import tablet
from tests.test_desktop_install import absolute_position
from tests.test_desktop_performance import press_shortcut
from tools import desktop, media_preview
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region


class NativeWeb(unittest.TestCase):
    def test_document_colors_and_live_top(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            page = folder / "a.html"
            page.write_text('<style>h1{color:#ffd172;background:#193040;text-align:center}</style>'
                            f'<h1>Bienvenue</h1><p>{"é" * 150}</p><script>document.querySelector("h1").style.background="#115537"</script>')
            media_preview.create_disk(folder / "data.img", [page])
            launcher = desktop.install(folder, desktop.kernel(scale=3), graphics="virtio-gpu")
            with run_guest(launcher, tablet) as (q, serial, guest):
                enroll(q)
                wait_for(serial, OPEN, guest)
                time.sleep(.8)
                for down in (True, False):
                    absolute_position(q, round(444*32767/1199), round(690*32767/719), down)
                wait_for(serial, b"DESKTOP_VIEW=files", guest)
                time.sleep(.65)
                for code in ("right", "right", "spc"):
                    key(q, code)
                    time.sleep(.23)
                wait_for(serial, b"DESKTOP_HTML_READY", guest)
                time.sleep(.7)
                screen = capture(q, folder / "page.ppm")[0]
                self.assertGreater(screen.count(bytes.fromhex("193040")), 10000)
                self.assertIn(bytes.fromhex("ffd172"), screen)
                press_shortcut(q, "ctrl", "t")
                wait_for(serial, b"DESKTOP_VIEW=terminal", guest)
                time.sleep(.6)
                for code in ("t", "o", "p", "ret"):
                    key(q, code)
                    time.sleep(.12)

                def body():
                    return region(capture(q, folder / "top.ppm"), 393, 231, 510, 122)
                time.sleep(.6)
                initial = body()
                self.assertNotIn(bytes.fromhex("ffba42"), initial)
                time.sleep(1.4)
                self.assertNotEqual(initial, body())
                key(q, "a")  # q on AZERTY
                time.sleep(.5)
                self.assertIn(bytes.fromhex("ffba42"), body())
                # The same page explicitly run from the terminal can update the DOM.
                for code in ("z", "e", "b", "spc", "q", "tab", "ret"):
                    key(q, code)
                    time.sleep(.13)
                deadline = time.monotonic() + 9
                while serial.read_bytes().count(b"DESKTOP_HTML_READY") < 2:
                    self.assertLess(time.monotonic(), deadline, serial.read_bytes()[-240:])
                    time.sleep(.1)
                time.sleep(.75)
                active = capture(q, folder / "active.ppm")[0]
                self.assertGreater(active.count(bytes.fromhex("115537")), 10000)
                self.assertNotIn(b"EXCEPTION", serial.read_bytes())
