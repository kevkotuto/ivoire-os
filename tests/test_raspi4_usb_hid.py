"""Drive the Pi 4 desktop through QEMU's direct-root USB HID devices."""
from contextlib import contextmanager
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest

from tools.raspi4 import build, machine


class Pi4UsbHid(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.qemu = shutil.which("qemu-system-aarch64")
        if cls.qemu is None:
            raise RuntimeError("qemu-system-aarch64 est requis")
        cls.image = build("bureau")

    @contextmanager
    def device(self, name, kind):
        with tempfile.TemporaryDirectory(dir=self.image.parent) as staging:
            root = Path(staging)
            serial = root / "serial.log"
            trace = root / "dwc2.log"
            args = [*machine(self.qemu, self.image), "-display", "none", "-serial", f"file:{serial}",
                    "-qmp", "stdio",
                    "-trace", "enable=usb_dwc2_packet_status", "-D", str(trace)]
            if name is not None:
                args += ["-device", f"{name},bus=usb-bus.0,port=1"]
            with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE, text=True) as guest:
                def command(execute, **arguments):
                    guest.stdin.write(json.dumps({"execute": execute, "arguments": arguments}) + "\n")
                    guest.stdin.flush()
                    while True:
                        line = guest.stdout.readline()
                        if not line:
                            self.fail(guest.stderr.read())
                        reply = json.loads(line)
                        self.assertNotIn("error", reply)
                        if "return" in reply:
                            return reply["return"]

                def wait_for(path, marker, count=1):
                    deadline = time.monotonic() + 10
                    output = ""
                    while time.monotonic() < deadline and guest.poll() is None:
                        if path.exists():
                            output = path.read_text(errors="replace")
                            if output.count(marker) >= count:
                                return output
                        time.sleep(0.02)
                    self.fail(f"{marker!r} absent de {path.name}: {output[-2500:]}")

                try:
                    self.assertIn("QMP", json.loads(guest.stdout.readline()))
                    command("qmp_capabilities")
                    wait_for(serial, f"IVOIRE PI4 USB HID {kind}")
                    if name is not None:
                        wait_for(trace, "USB_RET_NAK")  # An idle poll has already completed.

                    def send(events):
                        completed = trace.read_text().count("USB_RET_SUCCESS")
                        command("input-send-event", events=events)
                        wait_for(trace, "USB_RET_SUCCESS", completed + 1)

                    yield send, lambda marker, count=1: wait_for(serial, marker, count), command
                finally:
                    if guest.poll() is None:
                        guest.kill()
                    guest.wait(timeout=5)

    @staticmethod
    def key(name, down):
        return {"type": "key", "data": {"key": {"type": "qcode", "data": name}, "down": down}}

    def test_boot_keyboard_reports_keys_and_modifier_release(self):
        with self.device("usb-kbd", "CLAVIER PRET") as (send, wait_for, _):
            events = [self.key(key, down) for key in ("q", "ret") for down in (True, False)]
            send(events)
            wait_for("Texte saisi : a")
            events = [self.key("shift", True), self.key("q", True), self.key("q", False), self.key("shift", False)]
            events += [self.key(key, down) for key in ("q", "ret") for down in (True, False)]
            send(events)
            wait_for("Texte saisi : Aa")

    def test_boot_mouse_moves_and_clicks_the_language_button_once(self):
        with self.device("usb-mouse", "SOURIS PRETE") as (send, wait_for, _):
            # Pointer starts at (400, 240). (520, 150) is inside the language button.
            send([
                {"type": "rel", "data": {"axis": "x", "value": 120}},
                {"type": "rel", "data": {"axis": "y", "value": -90}},
                {"type": "btn", "data": {"button": "left", "down": True}},
            ])
            wait_for("Language: English | Keyboard: FR AZERTY")
            send([
                {"type": "rel", "data": {"axis": "x", "value": 2}},
            ])
            send([
                {"type": "btn", "data": {"button": "left", "down": False}},
            ])
            send([{"type": "btn", "data": {"button": "left", "down": True}}])
            # The initial French setup line must be followed by the real second click.
            output = wait_for("Clavier : FR AZERTY", 2)
            self.assertEqual(output.count("Clavier : FR AZERTY"), 2, output)
            self.assertEqual(output.count("Language: English | Keyboard: FR AZERTY"), 1, output)

    def test_attach_after_empty_boot_and_reconnect_releases_held_shift(self):
        with self.device(None, "ABSENT") as (send, wait_for, command):
            command("device_add", driver="usb-tablet", id="unsupported", bus="usb-bus.0", port="1")
            wait_for("IVOIRE PI4 USB HID NON PRIS EN CHARGE")
            time.sleep(0.35)  # More than three idle port polls with the unsupported device attached.
            output = wait_for("IVOIRE PI4 USB HID NON PRIS EN CHARGE")
            self.assertEqual(output.count("IVOIRE PI4 USB ENUMERATION OK"), 1, output)
            command("device_del", id="unsupported")

            command("device_add", driver="usb-kbd", id="keyboard1", bus="usb-bus.0", port="1")
            wait_for("IVOIRE PI4 USB HID CLAVIER PRET")
            send([self.key("shift", True), *[self.key(key, down)
                 for key in ("q", "ret") for down in (True, False)]])
            wait_for("Texte saisi : A")
            command("device_del", id="keyboard1")
            wait_for("IVOIRE PI4 USB HID DECONNECTE")

            command("device_add", driver="usb-kbd", id="keyboard2", bus="usb-bus.0", port="1")
            wait_for("IVOIRE PI4 USB HID CLAVIER PRET", 2)
            send([self.key(key, down) for key in ("q", "ret") for down in (True, False)])
            output = wait_for("Texte saisi : a")
            self.assertEqual(output.count("IVOIRE PI4 BUREAU PRET"), 1, output)


if __name__ == "__main__":
    unittest.main()
