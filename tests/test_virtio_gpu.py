"""Exercise the ivOS 2D control queue and a second scanout update without ramfb."""

import json
import os
import statistics
import time
from pathlib import Path
import tempfile
import unittest

from tests.test_desktop_auth import run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tools import desktop
from tools.arm64 import ROOT
from tools.arm64_elf import ELF, KERNEL_BASE
from tools.bench_desktop import capture, changed, key, region, physical_word
from tools.bench_raspi4 import command


class VirtioGPU(unittest.TestCase):
    def test_native_scanout_and_keyboard_damage(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, desktop.kernel(), graphics="virtio-gpu")

            def tablet(config):
                args = config["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"

            with run_guest(launcher, tablet) as (q, serial, guest):
                wait_for(serial, b"VIRTIO_GPU_2D=scanout_ready", guest)
                options = (folder / "machine.json").read_text()
                self.assertNotIn('"ramfb"', options)
                frame = capture(q, folder / "scanout.ppm")
                box = (248, 150, 255, 30)
                old = region(frame, *box)
                key(q, "t")
                self.assertNotEqual(changed(q, folder / "scanout.ppm", box, old), old)
                # Preserve the original wallpaper at the old position and update a subrectangle.
                area = (344, 432, 102, 30)

                def move(x):
                    absolute_position(
                        q, round(x * 32767 / 799), round(440 * 32767 / 479)
                    )

                def footprint(x):
                    until = time.monotonic() + 5
                    while time.monotonic() < until:
                        frame = capture(q, folder / "scanout.ppm")
                        sprite = region(frame, x - 2, 438, 19, 22)
                        if any(
                            color == (102, 105, 112)
                            for color in zip(sprite[::3], sprite[1::3], sprite[2::3])
                        ):
                            return region(frame, *area)
                    self.fail(f"Curseur absent sur la sortie VirtIO à x={x}")

                move(354)
                reference = footprint(354)
                move(419)
                moved = footprint(419)
                self.assertNotEqual(reference, moved)
                symbols = ELF(folder / "kernel.elf").symbols
                micros = symbols["VIRTIO_GPU_LAST_CURSOR_MICROS"] - KERNEL_BASE
                transferred = symbols["VIRTIO_GPU_LAST_CURSOR_BYTES"] - KERNEL_BASE
                timings = []
                fences = []
                sizes = []
                for i in range(8):
                    x = 354 if i % 2 == 0 else 419
                    start = time.perf_counter_ns()
                    move(x)
                    self.assertEqual(footprint(x), reference if i % 2 == 0 else moved)
                    timings.append((time.perf_counter_ns() - start) / 1e6)
                    fences.append(physical_word(q, micros, "g"))
                    sizes.append(physical_word(q, transferred, "g"))
                self.assertTrue(
                    all(
                        0 < size < frame[1] * (frame[1] * 480 // 800) * 4
                        for size in sizes
                    )
                )
                self.assertNotIn(b"present_failed", serial.read_bytes())
                if target := os.environ.get("IVOIRE_DESKTOP_CAPTURES"):
                    path = Path(target) / "virtio-gpu-2d.png"
                    path.parent.mkdir(parents=True, exist_ok=True)
                    command(q, "screendump", filename=str(path), format="png")
                    (path.parent / "virtio-gpu-latence.json").write_text(
                        json.dumps(
                            {
                                "source": "QMP input to verified screendump, includes host capture and decoding",
                                "milliseconds": timings,
                                "guest_2d_transfer_and_flush_microseconds": fences,
                                "transferred_bytes": sizes,
                                "median_ms": statistics.median(timings),
                                "max_ms": max(timings),
                                "dimensions": [frame[1], frame[1] * 480 // 800],
                            },
                            indent=2,
                        )
                    )
