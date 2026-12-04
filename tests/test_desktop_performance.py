"""Read the performance charts from a running ARM64 desktop with QMP."""
import os
from pathlib import Path
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position, reveal_dock
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command


def press_shortcut(qmp, *codes):
    command(qmp, "input-send-event", events=[
        {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}
        for down, group in [(True, codes), (False, reversed(codes))] for code in group
    ])


def click(qmp, x, y):
    if 432 <= y < 470:
        reveal_dock(qmp, x)
    for pressed in (True, False):
        absolute_position(qmp, round(x * 32767 / 799), round(y * 32767 / 479), pressed)


class TaskMonitor(unittest.TestCase):
    def test_graph_updates_without_input_and_tabs_switch_resources(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as data:
            folder = Path(data)
            launcher = desktop.install(folder, desktop.kernel())

            def tablet(config):
                options = config["options"]
                if "virtio-mouse-device" in options:
                    options[options.index("virtio-mouse-device")] = "virtio-tablet-device"

            with run_guest(launcher, tablet) as (qmp, serial, guest):
                enroll(qmp)
                wait_for(serial, OPEN, guest)
                press_shortcut(qmp, "ctrl", "shift", "esc")
                wait_for(serial, b"DESKTOP_VIEW=tasks", guest)
                click(qmp, 327, 129)
                wait_for(serial, b"DESKTOP_TASK_PERFORMANCE", guest)
                # The graph is inside the floating Tasks window, offset 18 px left.
                path = folder / "screen.ppm"
                chart = (126, 235, 510, 90)
                def ink_count(color):
                    return region(capture(qmp, path), *chart).count(bytes.fromhex(color))

                def wait_ink(color, minimum):
                    until = time.monotonic() + 12
                    while time.monotonic() < until:
                        if ink_count(color) >= minimum:
                            return
                        time.sleep(.15)
                    self.fail(f"Chart failed to accumulate samples of {color}")

                wait_ink("4845a0", 12)
                wait_ink("4845a0", ink_count("4845a0") + 20)
                captures = os.environ.get("IVOS_MONITOR_CAPTURES")
                if captures:
                    directory = Path(captures)
                    directory.mkdir(parents=True, exist_ok=True)
                    command(qmp, "screendump", filename=str(directory / "performances-cpu.png"), format="png")
                click(qmp, 280, 176)
                wait_ink("0e7164", 12)
                if captures:
                    command(qmp, "screendump", filename=str(directory / "performances-memoire.png"), format="png")
                # Minimize. The full chart disappears while its sample clock keeps running.
                before = ink_count("0e7164")
                click(qmp, 70, 223)
                wait_for(serial, b"DESKTOP_VIEW=desktop", guest)
                time.sleep(.4)
                self.assertEqual(ink_count("0e7164"), 0)
                time.sleep(4)
                click(qmp, 400, 407)
                wait_ink("0e7164", before + 35)
                frame = capture(qmp, path)
                for x in (613, 621, 629):
                    self.assertIn(bytes.fromhex("0e7164"), region(frame, x, 235, 1, 90),
                                  "The history must include the seconds spent minimized")

                # Tile the monitor on the right. With Files focused, the uncovered part
                # of the chart continues advancing on screen.
                press_shortcut(qmp, "ctrl", "right")
                click(qmp, 245, 448)
                wait_for(serial, b"DESKTOP_VIEW=files", guest)
                exposed = (692, 222, 82, 145)
                def exposed_ink():
                    return region(capture(qmp,path), *exposed).count(bytes.fromhex("0e7164"))
                initial = exposed_ink()
                deadline = time.monotonic() + 10
                while exposed_ink() <= initial + 8 and time.monotonic() < deadline:
                    time.sleep(.2)
                self.assertGreater(exposed_ink(), initial + 8, "The exposed monitor must repaint behind Files")
                # A maximized foreground window now covers Tasks completely.
                press_shortcut(qmp, "ctrl", "ret")
                until = time.monotonic() + 4
                while exposed_ink() and time.monotonic() < until:
                    time.sleep(.1)
                self.assertEqual(exposed_ink(), 0)
                covered = region(capture(qmp, path), *exposed)
                time.sleep(3)
                self.assertEqual(covered, region(capture(qmp, path), *exposed))
                # Restore the floating geometry before checking the rest of the resource tabs.
                press_shortcut(qmp, "ctrl", "shift", "esc")
                press_shortcut(qmp, "ctrl", "right")
                wait_ink("0e7164", 25)
                frame = capture(qmp, path)
                for x in (614, 622, 630):
                    self.assertIn(bytes.fromhex("0e7164"), region(frame, x, 235, 1, 90),
                                  "The history must include samples while another app covers Tasks")
                key(qmp, "right")
                wait_ink("9c521e", 12)
                click(qmp, 571, 176)
                wait_ink("136e9c", 12)
                click(qmp, 169, 128)
                deadline = time.monotonic() + 5
                while ink_count("136e9c") > 0 and time.monotonic() < deadline:
                    time.sleep(.1)
                self.assertEqual(ink_count("136e9c"), 0)
