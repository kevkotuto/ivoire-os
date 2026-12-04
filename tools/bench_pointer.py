"""Measure real virtio pointer reports to a verified cursor pixel in the guest framebuffer."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

from tools import desktop, vm_guard
from tools.arm64_elf import ELF, KERNEL_BASE
from tools.bench_desktop import capture, physical_word
from tools.bench_raspi4 import command, connect, stats


def travel(qmp, kind, x, y):
    command(qmp, "input-send-event", events=[
        {"type": kind, "data": {"axis": axis, "value": value}}
        for axis, value in (("x", x), ("y", y))
    ])


def trial(qemu, image, count, rate, absolute):
    with tempfile.TemporaryDirectory(prefix="ivptr-") as tmp:
        tmp = Path(tmp)
        serial, control = tmp / "uart", tmp / "qmp"
        options = desktop.options()
        if absolute:
            options[options.index("virtio-mouse-device")] = "virtio-tablet-device"
        options[options.index("-chardev") + 1] = f"file,id=uart0,path={serial}"
        options += ["-qmp", f"unix:{control},server=on,wait=off", "-kernel", str(image)]
        with subprocess.Popen(vm_guard.command(qemu, options), stdout=subprocess.DEVNULL) as guest:
            try:
                with connect(control, guest) as conn, conn.makefile("rwb") as qmp:
                    json.loads(qmp.readline())
                    command(qmp, "qmp_capabilities")
                    until = time.monotonic() + 30
                    while not serial.exists() or b"CONSOLE_ENTREE_PRETE" not in serial.read_bytes():
                        if guest.poll() is not None or time.monotonic() > until:
                            raise RuntimeError("Le bureau n’a pas démarré")
                        time.sleep(.02)
                    pixels, width = capture(qmp, tmp / "frame.ppm")
                    scale = width // 800
                    base = physical_word(qmp, ELF(image).symbols["RAMFB_PHYSICAL_BASE"] - KERNEL_BASE, "g")
                    x, y = 400, 240

                    def offset(x, y):
                        return ((y + 5) * width + x + 3) * scale

                    index = offset(x, y) * 3
                    ink = int.from_bytes(pixels[index:index + 3], "big")
                    if ink not in (0xf57e20, 0x111111):
                        raise ValueError(f"Unexpected cursor calibration color {ink:#x}")
                    period = 1_000_000_000 // rate
                    samples = []
                    for i in range(count + 10):
                        dx, dy = (16, -20) if i % 2 == 0 else (-16, 20)
                        start = time.perf_counter_ns()
                        x, y = x + dx, y + dy
                        if absolute:
                            travel(qmp, "abs", round(x * 32767 / 799), round(y * 32767 / 479))
                        else:
                            travel(qmp, "rel", dx, dy)
                        address = base + offset(x, y) * 4
                        while physical_word(qmp, address, "w") != ink:
                            if time.perf_counter_ns() - start > 2_000_000_000:
                                raise TimeoutError(f"Curseur absent en {x},{y}")
                        elapsed = time.perf_counter_ns() - start
                        if i >= 10:
                            samples.append(elapsed)
                        if elapsed < period:
                            time.sleep((period - elapsed) / 1e9)
                    command(qmp, "quit")
                    guest.wait(5)
                    return samples
            finally:
                if guest.poll() is None:
                    guest.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kernel", type=Path, nargs="+")
    parser.add_argument("--boots", type=int, default=3)
    parser.add_argument("--count", type=int, default=60)
    parser.add_argument("--hz", type=int, default=120)
    parser.add_argument("--absolute", action="store_true", help="utiliser la tablette du profil Mac")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if min(args.boots, args.count, args.hz) < 1:
        parser.error("boots, count et hz doivent être positifs")
    qemu = shutil.which("qemu-system-aarch64")
    records = {p: [] for p in args.kernel}
    for index in range(args.boots):
        for image in (args.kernel if index % 2 == 0 else reversed(args.kernel)):
            records[image].extend(trial(qemu, image, args.count, args.hz, args.absolute))
    results = [{"image": p.name, "sha256": hashlib.sha256(p.read_bytes()).hexdigest(),
                "summary_ns": stats(samples), "samples_ns": samples} for p, samples in records.items()]
    args.output.write_text(json.dumps({"qemu": subprocess.check_output([qemu, "--version"], text=True).splitlines()[0],
                                       "absolute": args.absolute, "hz": args.hz, "boots": args.boots, "results": results}, indent=2) + "\n")
    for report in results:
        print(report["image"], report["summary_ns"])


if __name__ == "__main__":
    main()
