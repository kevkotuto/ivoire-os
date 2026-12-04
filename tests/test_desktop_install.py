"""Boot an installed ARM64 desktop twice and verify the persisted language."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command, connect


def absolute_position(stream, x, y, down=None):
    events = [{"type": "abs", "data": {"axis": axis, "value": value}}
              for axis, value in (("x", x), ("y", y))]
    if down is not None:
        # Cocoa sends the button before the absolute position in the same input report.
        events.insert(0, {"type": "btn", "data": {"button": "left", "down": down}})
    command(stream, "input-send-event", events=events)


def reveal_dock(stream, x):
    """Cross the bottom activation edge before moving back onto a dock item."""
    absolute_position(stream, round(x * 32767 / 799), 32767)


class InstalledDesktop(unittest.TestCase):
    def test_language_survives_shutdown_and_update(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as location, tempfile.TemporaryDirectory() as tmp:
            folder = Path(location)
            image = desktop.kernel(diagnostic=True)
            for first_boot in (True, False):
                launcher = desktop.install(folder, image)
                config_path = folder / "machine.json"
                config = json.loads(config_path.read_text())
                options = config["options"]
                if sys.platform == "darwin":
                    display = options[options.index("-display") + 1]
                    self.assertIn("show-cursor=off", display)
                    self.assertIn("zoom-to-fit=on", display)
                    self.assertEqual(options.count("virtio-tablet-device"), 1)
                    self.assertNotIn("virtio-mouse-device", options)
                    self.assertIn("virtio-mouse-device", desktop.options())
                options[options.index("-display") + 1] = "none"
                serial = folder / f"boot-{int(first_boot)}.txt"
                options[options.index("-chardev") + 1] = f"file,id=uart0,path={serial}"
                control = Path(tmp) / "qmp"
                options.extend(["-qmp", f"unix:{control},server=on,wait=off"])
                config_path.write_text(json.dumps(config))
                with subprocess.Popen([sys.executable, "-B", str(launcher)]) as guest:
                    try:
                        with connect(control, guest) as link, link.makefile("rwb") as stream:
                            self.assertIn("QMP", json.loads(stream.readline()))
                            command(stream, "qmp_capabilities")
                            self.assertEqual(command(stream, "query-memory-size-summary")["base-memory"], 512 << 20)
                            def wait_for(message):
                                deadline = time.monotonic() + 25
                                while time.monotonic() < deadline and guest.poll() is None:
                                    if serial.exists() and message in serial.read_text(errors="replace"):
                                        return
                                    time.sleep(0.02)
                                self.fail(f"Message attendu au démarrage {message!r}")
                            wait_for("CONSOLE_ENTREE_PRETE")
                            if first_boot:
                                wait_for("Langue : français")
                                frame = capture(stream, Path(tmp) / "fr.ppm")
                                expected = 1600 if sys.platform == "darwin" else 800
                                self.assertEqual(frame[1], expected)
                                # Interior of the language button contains glyphs over a flat color.
                                label = region(frame, 508, 138, 126, 31)
                                self.assertGreater(len(set(zip(label[::3], label[1::3], label[2::3]))), 12)
                                if expected == 1600:
                                    # Confirm that adjacent physical pixels actually resolve strokes at 2x.
                                    self.assertTrue(any(label[i:i + 3] != label[i + 3:i + 6]
                                                        for i in range(0, len(label), 6)))
                                    wait_for("kind=tablet driver=compiled")
                                    stream.write(b'{"execute":"query-mice"}\n')
                                    stream.flush()
                                    while True:
                                        reply = json.loads(stream.readline())
                                        self.assertNotIn("error", reply)
                                        if "return" in reply:
                                            mice = reply["return"]
                                            break
                                    self.assertEqual(len(mice), 1)
                                    self.assertTrue(mice[0]["current"] and mice[0]["absolute"])
                                    for x, y, point in ((0, 32767, "0, 479"), (32767, 0, "799, 0")):
                                        absolute_position(stream, x, y)
                                        key(stream, "f3")
                                        wait_for(f"Souris ({point})")
                                    # Aim at the language button from the previous opposite corner.
                                    x = round(580 * 32767 / 799)
                                    y = round(150 * 32767 / 479)
                                    absolute_position(stream, x, y, down=True)
                                    absolute_position(stream, x, y, down=False)
                                else:
                                    key(stream, "f1")
                            wait_for("Language: English")
                            command(stream, "quit")
                            self.assertEqual(guest.wait(5), 0)
                    finally:
                        if guest.poll() is None:
                            guest.kill()
