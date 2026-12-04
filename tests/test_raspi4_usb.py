import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from tools.raspi4 import build, machine


class Pi4UsbTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.qemu = shutil.which("qemu-system-aarch64")
        if cls.qemu is None:
            raise RuntimeError("qemu-system-aarch64 est requis")
        cls.image = build("usb")

    def boot(self, stage, *devices):
        serial = stage / "serial.log"
        command = [*machine(self.qemu, self.image), "-display", "none", "-serial", f"file:{serial}", *devices]
        transcript = []
        with subprocess.Popen(command, stdin=subprocess.DEVNULL, stderr=subprocess.PIPE) as guest:
            try:
                deadline = time.monotonic() + 8
                while time.monotonic() < deadline and guest.poll() is None:
                    if serial.exists():
                        transcript = serial.read_text().splitlines()
                        if "IVOIRE PI4 PRET" in transcript:
                            break
                    time.sleep(0.02)
                if guest.poll() is not None:
                    self.fail(guest.stderr.read().decode())
                self.assertEqual(transcript[:2], ["IVOIRE PI4 EL1", "IVOIRE PI4 USB DWC2 HOTE"])
                self.assertEqual(transcript[-1:], ["IVOIRE PI4 PRET"])
                return transcript[2:-1]
            finally:
                if guest.poll() is None:
                    guest.terminate()
                    try:
                        guest.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        guest.kill()
                        guest.wait()

    def test_empty_root_port(self):
        with tempfile.TemporaryDirectory(dir=self.image.parent) as staging:
            self.assertEqual(self.boot(Path(staging)), ["IVOIRE PI4 USB PORT ABSENT"])

    def test_direct_root_device_descriptors(self):
        for device, device_id, interface in (
            ("usb-kbd", "0627:0001", "CLAVIER"),
            ("usb-mouse", "0627:0001", "SOURIS"),
            ("usb-storage", "46f4:0001", "STOCKAGE"),
        ):
            with self.subTest(device=device), tempfile.TemporaryDirectory(dir=self.image.parent) as staging:
                stage = Path(staging)
                # Without an explicit root port, QEMU inserts a USB hub on this single-port bus.
                options = f"{device},bus=usb-bus.0,port=1"
                drives = []
                if device == "usb-storage":
                    disk = stage / "usb.img"
                    with disk.open("wb") as f:
                        f.truncate(1024 * 1024)
                    drives = ["-drive", f"file={disk},if=none,id=test-usb,format=raw,readonly=on"]
                    options += ",drive=test-usb"
                transcript = self.boot(stage, *drives, "-device", options)
                self.assertEqual(transcript, [
                    "IVOIRE PI4 USB PORT PRESENT",
                    f"IVOIRE PI4 USB ID {device_id}",
                    f"IVOIRE PI4 USB CLASSE {interface}",
                    "IVOIRE PI4 USB ENUMERATION OK",
                ])


if __name__ == "__main__":
    unittest.main()
