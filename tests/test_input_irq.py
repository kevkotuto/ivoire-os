"""Prove that QEMU input reaches the guest through device IRQs and through polling fallback."""

import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest

from tools import vm_guard
from tools.arm64 import QEMU_OPTIONS, ROOT, build, rust_tools
from tools.arm64_elf import ELF, KERNEL_BASE
from tools.bench_raspi4 import connect


class InputIrq(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.qemu = shutil.which("qemu-system-aarch64")
        if cls.qemu is None:
            raise RuntimeError("qemu-system-aarch64 est requis")
        cls.image, _, _ = build("release", "server", rust_tools(), extra=("local-input",))
        cls.epoch_pa = ELF(cls.image).symbols["LOCAL_INPUT_IRQ_EPOCH"] - KERNEL_BASE

    def exercise(self, missing_keyboard_irq):
        with tempfile.TemporaryDirectory(prefix="ivinput-", dir="/tmp") as directory:
            directory = Path(directory)
            serial, control = directory / "serial", directory / "qmp"
            options = list(QEMU_OPTIONS)
            if missing_keyboard_irq:
                dtb = directory / "without-keyboard-irq.dtb"
                shutil.copyfile(ROOT / "tests/fixtures/virt-11.1.dtb", dtb)
                # After the network and two block devices, QEMU places the keyboard in slot 28.
                subprocess.run(["fdtput", "-d", dtb, "/virtio_mmio@a003800", "interrupts"], check=True)
                options[options.index("-dtb") + 1] = str(dtb)
            options[options.index("-chardev") + 1] = f"file,id=uart0,path={serial}"
            options += ["-device", "virtio-keyboard-device", "-device", "virtio-mouse-device",
                        "-qmp", f"unix:{control},server=on,wait=off", "-kernel", str(self.image)]
            with subprocess.Popen(vm_guard.command(self.qemu, options), stdout=subprocess.DEVNULL) as guest:
                try:
                    with connect(control, guest) as conn, conn.makefile("rwb") as stream:
                        self.assertIn("QMP", json.loads(stream.readline()))

                        def command(name, **kwargs):
                            stream.write((json.dumps({"execute": name, "arguments": kwargs}) + "\n").encode())
                            stream.flush()
                            while True:
                                reply = json.loads(stream.readline())
                                self.assertNotIn("error", reply)
                                if "return" in reply:
                                    return reply["return"]

                        def wait_for(marker, offset=0):
                            deadline = time.monotonic() + 10
                            text = ""
                            while time.monotonic() < deadline and guest.poll() is None:
                                if serial.exists():
                                    text = serial.read_bytes()[offset:].decode(errors="replace")
                                    if marker in text:
                                        return
                                time.sleep(0.01)
                            self.fail(f"sortie attendue {marker!r} : {text[-1600:]}")

                        def epoch():
                            value = command("human-monitor-command", **{"command-line": f"xp /1wx {self.epoch_pa:#x}"})
                            return int(value.rsplit(":", 1)[1].strip(), 16)

                        command("qmp_capabilities")
                        wait_for("CONSOLE_ENTREE_PRETE")
                        before = epoch()
                        # Separate entries confirm the ring keeps receiving events after the first wakeup.
                        for key, character in (("q", "a"), ("w", "z")):
                            offset = serial.stat().st_size
                            command("input-send-event", events=[
                                {"type": "key", "data": {"key": {"type": "qcode", "data": code}, "down": down}}
                                for code in (key, "ret") for down in (True, False)
                            ])
                            wait_for(f"Texte saisi : {character}", offset)
                            after = epoch()
                            if missing_keyboard_irq:
                                self.assertEqual(after, before)
                            else:
                                self.assertGreater(after, before)
                            before = after
                        command("input-send-event", events=[
                            {"type": "btn", "data": {"button": "left", "down": down}}
                            for down in (True, False)
                        ])
                        wait_for("Clic gauche")
                        self.assertGreater(epoch(), before)
                finally:
                    guest.kill()
                    guest.wait()

    def test_keyboard_and_mouse_device_interrupts(self):
        self.exercise(missing_keyboard_irq=False)

    def test_keyboard_fallback_while_mouse_keeps_interrupts(self):
        self.exercise(missing_keyboard_irq=True)


if __name__ == "__main__":
    unittest.main()
