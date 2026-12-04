"""Exercise the native boot keyboard before desktop services start."""
from pathlib import Path
import tempfile
import unittest

from tests.test_desktop_auth import key, run_guest, wait_for
from tools import desktop
from tools.arm64 import ROOT


class BootModes(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.image = desktop.kernel()

    def test_local_selection(self):
        for hotkey, marker in [("f4", b"safe-offline"), ("f5", b"safe-network"), ("f6", b"terminal")]:
            with self.subTest(mode=marker), tempfile.TemporaryDirectory(dir=ROOT / "build") as temp:
                launcher = desktop.install(Path(temp), self.image)
                with run_guest(launcher, lambda _: None) as (stream, serial, guest):
                    key(stream, "shift")
                    wait_for(serial, b"IVOS_BOOT_MENU", guest)
                    key(stream, hotkey)
                    wait_for(serial, b"IVOS_BOOT=" + marker, guest)
                    if hotkey == "f6":
                        for char in "disaue":  # QMP physical A is Q on the guest AZERTY keyboard.
                            key(stream, char)
                        key(stream, "ret")
                        wait_for(serial, "secteurs de 512 octets".encode(), guest)
                    self.assertNotIn(b"SERVER_STARTED", serial.read_bytes())

    def test_serial_without_graphics_or_virtual_keyboard(self):
        import selectors
        import subprocess
        import sys
        import time
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as temp:
            launcher = desktop.install(Path(temp), self.image)
            with subprocess.Popen([sys.executable, str(launcher), "--terminal"],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT, bufsize=0) as proc:
                try:
                    log = bytearray()
                    def until(marker):
                        deadline = time.monotonic() + 35
                        with selectors.DefaultSelector() as sel:
                            sel.register(proc.stdout, selectors.EVENT_READ)
                            while marker not in log:
                                self.assertGreater(deadline - time.monotonic(), 0, log[-600:])
                                if sel.select(max(0, deadline - time.monotonic())):
                                    block = proc.stdout.read(2048)
                                    self.assertTrue(block, log[-600:])
                                    log.extend(block)
                    until(b"ivOS > aide")
                    proc.stdin.write(b"disque\r")
                    until(b"secteurs de 512 octets")
                    self.assertNotIn(b"SERVER_STARTED", log)
                finally:
                    proc.terminate()
                    proc.wait(timeout=10)
