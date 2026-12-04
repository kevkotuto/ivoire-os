"""Measure time from QMP input injection to a verified native desktop pixel change."""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import time

from tools import desktop, vm_guard
from tools.arm64 import ROOT
from tools.arm64_elf import ELF, KERNEL_BASE
from tools.bench_raspi4 import command, connect, stats
from tools.raspi4 import read_pixels


def capture(qmp, path):
    command(qmp, "screendump", filename=str(path), format="ppm")
    pixels, width, height = read_pixels(path, dimensions=None)
    if (width, height) not in ((800, 480), (1600, 960), (2400, 1440)):
        raise ValueError(f"surface de bureau inattendue {width} × {height}")
    return pixels, width


def region(frame, x, y, w, h):
    data, width = frame
    scale = min(2, width // 800)
    left, right = x * scale, (x + w) * scale
    return b"".join(data[(row * width + left) * 3:(row * width + right) * 3]
                    for row in range(y * scale, (y + h) * scale))


def key(qmp, code):
    command(qmp, "input-send-event", events=[{"type":"key","data":{
        "down":down, "key":{"type":"qcode","data":code}}} for down in (True, False)])


def click(qmp):
    command(qmp, "input-send-event", events=[{"type":"btn","data":{"button":"left","down":down}}
                                             for down in (True, False)])


def changed(qmp, ppm, box, old):
    end = time.monotonic() + 3
    while time.monotonic() < end:
        new = region(capture(qmp, ppm), *box)
        if new != old:
            return new
    raise RuntimeError("aucun changement de pixels après l'entrée")


def wait_for_region(qmp, ppm, box, expected):
    end = time.monotonic() + 3
    while time.monotonic() < end:
        if region(capture(qmp, ppm), *box) == expected:
            return
    raise TimeoutError("le champ n'a pas atteint son image de référence")


def physical_word(qmp, address, size):
    reply = command(qmp, "human-monitor-command", **{"command-line": f"xp /1{size}x {address:#x}"})
    return int(reply.split(":", 1)[1].strip(), 16)


def framebuffer_times(qmp, ppm, image, initial, box, pairs):
    # Calibrate the address and colors against two complete guest screen captures.
    _, width = initial
    scale = min(2, width // 800)
    empty = region(initial, *box)
    key(qmp, "q")
    changed(qmp, ppm, box, empty)
    # Only calibration waits for two identical captures. Timed trials wait for this exact result.
    deadline = time.monotonic() + 3
    letter = None
    while time.monotonic() < deadline:
        current = region(capture(qmp, ppm), *box)
        if current != empty and current == letter:
            break
        letter = current
    else:
        raise ValueError("lettre de calibration instable")
    key(qmp, "backspace")
    wait_for_region(qmp, ppm, box, empty)
    # Prefer a pixel carrying ink in both states. Clearing the field during repaint must
    # never be mistaken for completion, so a white background is excluded in either state.
    offset = next(i for i in range(0, len(empty), 3) if empty[i:i+3] != letter[i:i+3]
                  and b"\xff\xff\xff" not in (empty[i:i+3], letter[i:i+3]))
    row, column = divmod(offset // 3, box[2] * scale)
    symbol = ELF(image).symbols["RAMFB_PHYSICAL_BASE"] - KERNEL_BASE
    base = physical_word(qmp, symbol, "g")
    address = base + 4 * ((box[1] * scale + row) * width + box[0] * scale + column)
    colors = [int.from_bytes(item[offset:offset+3], "big") for item in (letter, empty)]
    if physical_word(qmp, address, "w") != colors[1]:
        raise ValueError("couleur de référence absente du framebuffer")
    times = []
    for i in range((pairs + 2) * 2):
        start = time.perf_counter_ns()
        key(qmp, "backspace" if i % 2 else "q")
        while physical_word(qmp, address, "w") != colors[i % 2]:
            if time.perf_counter_ns() - start > 3_000_000_000:
                raise TimeoutError("pixel de saisie inchangé")
        if i >= 4:
            times.append(time.perf_counter_ns() - start)
    wait_for_region(qmp, ppm, box, empty)
    return times, letter


def trial(image, dest, samples, keep):
    qemu = shutil.which("qemu-system-aarch64")
    if not qemu:
        raise RuntimeError("QEMU introuvable")
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="ivdesk-") as work:
        work = Path(work)
        ctl, ppm, serial = work/"qmp", work/"image.ppm", work/"serial"
        args = desktop.options()
        args[args.index("-chardev")+1] = f"file,id=uart0,path={serial}"
        args += ["-qmp",f"unix:{ctl},server=on,wait=off","-kernel",str(image)]
        with subprocess.Popen(vm_guard.command(qemu,args), stdout=subprocess.DEVNULL) as guest:
            try:
                with connect(ctl,guest) as conn, conn.makefile("rwb") as qmp:
                    if "QMP" not in json.loads(qmp.readline()): raise RuntimeError("QMP absent")
                    command(qmp,"qmp_capabilities")
                    deadline = time.monotonic()+40
                    while time.monotonic()<deadline and guest.poll() is None:
                        if serial.exists() and b"CONSOLE_ENTREE_PRETE" in serial.read_bytes(): break
                        time.sleep(0.02)
                    if not serial.exists() or b"CONSOLE_ENTREE_PRETE" not in serial.read_bytes():
                        raise RuntimeError("entrée locale indisponible")
                    initial = capture(qmp,ppm)
                    if keep:
                        command(qmp,"screendump",filename=str(dest/"bureau-fr.png"),format="png")
                    dx, dy = (200, 120) if initial[1] == 2400 else (0, 0)
                    box = (289 + dx, 285 + dy, 388, 48)
                    empty = region(initial,*box)
                    direct, letter = framebuffer_times(qmp, ppm, image, initial, box, samples)
                    times = []
                    # Alternate a single letter and Backspace. The reference must return exactly to an empty field.
                    for i in range((samples + 2) * 2):
                        start = time.perf_counter_ns()
                        key(qmp,"q" if i%2 == 0 else "backspace")
                        wait_for_region(qmp, ppm, box, empty if i % 2 else letter)
                        duration = time.perf_counter_ns() - start
                        if i >= 4: times.append(duration)
                    # Click the actual language control. Verify its interior away from the cursor.
                    language_label = (289 + dx, 138 + dy, 150, 26)
                    command(qmp,"input-send-event",events=[
                        {"type":"rel","data":{"axis":"x","value":180}},
                        {"type":"rel","data":{"axis":"y","value":-85}}])
                    time.sleep(0.1)
                    old = region(capture(qmp, ppm), *language_label)
                    click(qmp)
                    deadline = time.monotonic() + 5
                    while "Language: English" not in serial.read_text(errors="replace"):
                        if time.monotonic() > deadline:
                            raise ValueError("le clic n’a pas basculé la langue")
                        time.sleep(0.005)
                    changed(qmp, ppm, language_label, old)
                    if keep:
                        command(qmp,"screendump",filename=str(dest/"bureau-en.png"),format="png")
                    command(qmp,"quit")
                    guest.wait(5)
                    return times, direct, initial[1]
            finally:
                if guest.poll() is None: guest.kill(); guest.wait()


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--boots",type=int,default=3)
    parser.add_argument("--samples",type=int,default=15)
    parser.add_argument("--kernel", type=Path, help="image de bureau ARM64 existante")
    parser.add_argument("--output", type=Path, default=ROOT / "build/desktop")
    args=parser.parse_args()
    if min(args.samples,args.boots)<1: parser.error("tailles positives requises")
    image = args.kernel.resolve(strict=True) if args.kernel else desktop.kernel(diagnostic=True)
    dest = args.output.resolve()
    dest.mkdir(parents=True, exist_ok=True)
    trials = [trial(image, dest, args.samples, i == 0) for i in range(args.boots)]
    runs = [times for times, _, _ in trials]
    direct = [times for _, times, _ in trials]
    width = trials[0][2]
    report={"qemu":subprocess.check_output(["qemu-system-aarch64","--version"],text=True).splitlines()[0],
        "surface_px":[width, width*3//5], "hote":platform.platform(),"sha256":hashlib.sha256(image.read_bytes()).hexdigest(),
        "horloge_hote_resolution_ns":time.get_clock_info("perf_counter").resolution*1e9,
        "frappe_vers_framebuffer_ns":direct, "resume_framebuffer":stats([t for run in direct for t in run]),
        "frappe_vers_pixels_qmp_ns":runs,"resume":stats([v for run in runs for v in run])}
    (dest/"mesures.json").write_text(json.dumps(report,indent=2)+"\n")
    print(json.dumps({key: report[key] for key in ("resume", "resume_framebuffer")}, indent=2))


if __name__ == "__main__":
    main()
