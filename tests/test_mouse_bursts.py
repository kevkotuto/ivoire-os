"""Exercise complete relative and absolute pointer reports in the real desktop VM."""

from contextlib import contextmanager
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest

from tools import desktop, vm_guard
from tools.arm64 import build, rust_tools
from tools.arm64_elf import ELF, KERNEL_BASE
from tools.bench_desktop import key, physical_word
from tools.bench_raspi4 import command, connect


def axes(kind, x, y):
    return [{"type": kind, "data": {"axis": axis, "value": value}}
            for axis, value in (("x", x), ("y", y))]


def left_click():
    return [{"type": "btn", "data": {"button": "left", "down": pressed}}
            for pressed in (True, False)]


def burst(qmp, reports):
    # Dispatch separate host sync reports through one stream write. Sending
    # every axis in one QMP request would exercise only one guest report.
    requests = [{"execute": "input-send-event", "arguments": {"events": events}}
                for events in reports]
    qmp.write("".join(json.dumps(request) + "\n" for request in requests).encode())
    qmp.flush()
    for _ in requests:
        while True:
            reply = json.loads(qmp.readline())
            if "error" in reply:
                raise RuntimeError(reply["error"])
            if "return" in reply:
                break


class MouseBursts(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.qemu = shutil.which("qemu-system-aarch64")
        if cls.qemu is None:
            raise RuntimeError("qemu-system-aarch64 est requis")
        cls.image = build("release", "server", rust_tools(), extra=("desktop",))[0]
        cls.symbols = ELF(cls.image).symbols

    @contextmanager
    def guest(self, device):
        with tempfile.TemporaryDirectory(dir="/tmp", prefix="ivmouse-") as directory:
            root = Path(directory)
            control, serial = root / "qmp", root / "serial"
            args = desktop.options()
            # Force the requested input device even when the Cocoa launcher uses a tablet.
            args = [device if item in {"virtio-mouse-device", "virtio-tablet-device"} else item
                    for item in args]
            args[args.index("-chardev") + 1] = f"file,id=uart0,path={serial}"
            args += ["-qmp", f"unix:{control},server=on,wait=off", "-kernel", str(self.image)]
            with subprocess.Popen(vm_guard.command(self.qemu, args), stdout=subprocess.DEVNULL) as vm:
                try:
                    with connect(control, vm) as sock, sock.makefile("rwb") as qmp:
                        self.assertIn("QMP", json.loads(qmp.readline()))
                        command(qmp, "qmp_capabilities")
                        self.wait_for(lambda: b"CONSOLE_ENTREE_PRETE" in serial.read_bytes())
                        yield qmp, serial
                        command(qmp, "quit")
                        vm.wait(5)
                finally:
                    if vm.poll() is None:
                        vm.kill()
                        vm.wait()

    def wait_for(self, condition):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if condition():
                return
            time.sleep(0.005)
        self.fail("condition non observée dans la VM")

    def count(self, qmp, symbol):
        return physical_word(qmp, self.symbols[symbol] - KERNEL_BASE, "w")

    def report_count(self, qmp):
        return self.count(qmp, "LOCAL_INPUT_REPORTS")

    def pointer(self, qmp, serial, x, y):
        offset = serial.stat().st_size
        key(qmp, "f3")
        markers = [f"Souris ({x}, {y})".encode(), f"Pointer ({x}, {y})".encode()]
        self.wait_for(lambda: any(marker in serial.read_bytes()[offset:] for marker in markers))

    def test_relative_burst_retains_click_position_and_edge_precision(self):
        with self.guest("virtio-mouse-device") as (qmp, serial):
            before = self.report_count(qmp)
            presentations = self.count(qmp, "LOCAL_INPUT_RENDER_BATCHES")
            # Put the first click on Layout, overshoot the right edge, then
            # reverse before clicking outside the settings window.
            reports = [
                *[axes("rel", 20, -7) for _ in range(4)],
                axes("rel", 30, 0), left_click(),
                axes("rel", 500, 0), axes("rel", -100, 0), left_click(),
            ]
            burst(qmp, reports)
            self.wait_for(lambda: self.report_count(qmp) == before + len(reports))
            painted = self.count(qmp, "LOCAL_INPUT_RENDER_BATCHES") - presentations
            self.assertGreater(painted, 0)
            self.assertLessEqual(painted, len(reports))
            self.assertEqual(serial.read_bytes().count(b"Clic gauche"), 2)
            self.assertEqual(serial.read_bytes().count(b"Clavier : US QWERTY"), 1)
            self.pointer(qmp, serial, 699, 212)

    def test_tablet_maps_both_edges_and_clicks_at_the_reported_coordinates(self):
        with self.guest("virtio-tablet-device") as (qmp, serial):
            for raw, target in ((0, (0, 0)), (32767, (799, 479))):
                before = self.report_count(qmp)
                burst(qmp, [axes("abs", raw, raw)])
                self.wait_for(lambda: self.report_count(qmp) == before + 1)
                self.pointer(qmp, serial, *target)

            before = self.report_count(qmp)
            x = round(570 * 32767 / 799)
            y = round(154 * 32767 / 479)
            burst(qmp, [left_click() + axes("abs", x, y), axes("abs", 0, 32767)])
            self.wait_for(lambda: self.report_count(qmp) == before + 2)
            self.assertEqual(serial.read_bytes().count(b"Clic gauche"), 1)
            self.assertIn(b"Language: English", serial.read_bytes())
            self.pointer(qmp, serial, 0, 479)
