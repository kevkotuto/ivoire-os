"""Inject real evdev input via QEMU and check the guest's localized local console."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest

from tools import vm_guard
from tools.arm64 import QEMU_OPTIONS, ROOT, build, rust_tools


class LocalInput(unittest.TestCase):
    def test_layouts_language_and_pointer(self):
        image, _, _ = build("release", "server", rust_tools(), extra=("local-input",))
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            log = Path(tmp) / "serial"
            opts = [f"file,id=uart0,path={log}" if o.startswith("stdio,id=uart0") else o for o in QEMU_OPTIONS]
            opts += ["-device", "virtio-keyboard-device", "-device", "virtio-mouse-device",
                     "-qmp", "stdio", "-kernel", str(image)]
            with subprocess.Popen(vm_guard.command(shutil.which("qemu-system-aarch64"),opts), stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as guest:
                def command(name, **kwargs):
                    guest.stdin.write(json.dumps({"execute":name,"arguments":kwargs})+"\n")
                    guest.stdin.flush()
                    while True:
                        reply = json.loads(guest.stdout.readline())
                        self.assertNotIn("error", reply)
                        if "return" in reply: return
                def wait_for(marker, offset=0):
                    deadline = time.monotonic()+15
                    while time.monotonic()<deadline and guest.poll() is None:
                        text = log.read_bytes()[offset:].decode(errors="replace") if log.exists() else ""
                        if marker in text: return
                        time.sleep(0.02)
                    self.fail(f"sortie attendue {marker!r} : {log.read_text(errors='replace')[-2500:]}")
                def send(*keys):
                    events = [{"type":"key","data":{"key":{"type":"qcode","data":key},"down":down}}
                              for key in keys for down in (True, False)]
                    command("input-send-event",events=events)
                try:
                    self.assertIn("QMP",json.loads(guest.stdout.readline()))
                    command("qmp_capabilities")
                    wait_for("CONSOLE_ENTREE_PRETE")
                    send("q","ret")
                    wait_for("Texte saisi : a")  # physical US Q becomes A on French AZERTY
                    send("f1")
                    wait_for("Language: English | Keyboard: FR AZERTY")
                    send("f2")
                    wait_for("Language: English | Keyboard: US QWERTY")
                    offset = log.stat().st_size
                    send("q","ret")
                    wait_for("Text entered: q",offset)
                    send("f2")
                    wait_for("Language: English | Keyboard: US International")
                    send("apostrophe", "e", "ret")
                    wait_for("Text entered: é")
                    command("input-send-event", events=[
                        {"type":"rel","data":{"axis":"x","value":12}},
                        {"type":"rel","data":{"axis":"y","value":7}},
                        {"type":"btn","data":{"button":"left","down":True}},
                        {"type":"btn","data":{"button":"left","down":False}}])
                    wait_for("Left click")
                    send("f3")
                    wait_for("Pointer (12, 7)")
                finally:
                    guest.kill()
                    guest.wait()
