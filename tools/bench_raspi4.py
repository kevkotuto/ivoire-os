"""Time native framebuffer work and UART-to-verified-QEMU-pixel round trips."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import platform
import re
import shutil
import socket
import statistics
import subprocess
import tempfile
import time

from tools.raspi4 import BUILD, build, machine, read_pixels


def stats(values):
    ordered = sorted(values)
    return {"n": len(ordered), "median_ns": statistics.median(ordered),
            "p95_ns": ordered[math.ceil(0.95 * len(ordered)) - 1],
            "p99_ns": ordered[math.ceil(0.99 * len(ordered)) - 1], "max_ns": ordered[-1]}


def connect(path, guest):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and guest.poll() is None:
        conn = socket.socket(socket.AF_UNIX)
        try:
            conn.connect(str(path))
            conn.settimeout(10)
            return conn
        except (ConnectionRefusedError, FileNotFoundError):
            conn.close()
            time.sleep(0.02)
    raise RuntimeError(f"QEMU indisponible sur {path.name}")


def command(stream, name, **kwargs):
    stream.write((json.dumps({"execute": name, "arguments": kwargs}) + "\n").encode())
    stream.flush()
    while True:
        reply = json.loads(stream.readline())
        if "error" in reply:
            raise RuntimeError(reply)
        if "return" in reply:
            return reply["return"]


def draw_samples(uart):
    lines = []
    for _ in range(256):
        raw = uart.readline()
        if not raw:
            raise EOFError("port série fermé")
        line = raw.decode("ascii").strip()
        lines.append(line)
        if line == "IVOIRE PI4 PRET":
            break
    header = [re.fullmatch(r"IVOIRE PI4 BENCH FREQ (\d+) FRAMES (\d+) TOTAL (\d+)", l) for l in lines]
    header = [h for h in header if h]
    if len(header) != 1 or "IVOIRE PI4 BENCH END" not in lines or "IVOIRE PI4 AFFICHAGE OK" not in lines:
        raise RuntimeError("mesure de rendu incomplète : " + str(lines[-6:]))
    hz, count, elapsed = map(int, header[0].groups())
    frames = [m for l in lines if (m := re.fullmatch(r"IVOIRE PI4 BENCH FRAME (\d+) (\d+)", l))]
    if [int(m[1]) for m in frames] != list(range(1, 121)) or count != len(frames) or min(hz, elapsed) <= 0:
        raise ValueError("compteur de trames ou fréquence invalide")
    ticks = [int(m[2]) for m in frames]
    if min(ticks) <= 0 or sum(ticks) > elapsed:
        raise ValueError("durées de rendu incohérentes")
    return {"frequence_hz": hz, "ticks_par_image": ticks, "ticks_sequence": elapsed}


def observe(qmp, path, color):
    start = (376 * 640 + 416) * 3
    for _ in range(20):
        command(qmp, "screendump", filename=str(path), format="ppm")
        pixels, _, _ = read_pixels(path)
        if pixels[start:start + 3].hex() == color:
            return
    raise RuntimeError("la tuile visible n'a pas changé de couleur")


def trial(qemu, image, samples, paced_frames):
    # macOS Unix socket addresses have a short length limit.
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="ivpi-") as tmp:
        root = Path(tmp)
        serial, control = root / "uart", root / "qmp"
        args = [*machine(qemu, image), "-S", "-display", "none",
                "-serial", f"unix:{serial},server=on,wait=off",
                "-qmp", f"unix:{control},server=on,wait=off"]
        with subprocess.Popen(args, stdout=subprocess.DEVNULL) as guest:
            try:
                with connect(control, guest) as q, connect(serial, guest) as s, \
                     q.makefile("rwb") as qmp, s.makefile("rb") as uart:
                    if "QMP" not in json.loads(qmp.readline()):
                        raise RuntimeError("bannière QMP manquante")
                    command(qmp, "qmp_capabilities")
                    command(qmp, "cont")
                    result = draw_samples(uart)
                    ppm = root / "capture.ppm"
                    observe(qmp, ppm, "64dcff")
                    ack, visible = [], []
                    for i in range(2 + samples):
                        start = time.perf_counter_ns()
                        s.sendall(b"n")
                        if uart.readline().strip() != b"IVOIRE PI4 FRAME":
                            raise RuntimeError("la commande de rendu a échoué")
                        done = time.perf_counter_ns()
                        observe(qmp, ppm, "f77f00" if i % 2 == 0 else "64dcff")
                        checked = time.perf_counter_ns()
                        if i >= 2:
                            ack.append(done - start)
                            visible.append(checked - start)
                    result.update(commande_accuse_ns=ack, commande_pixel_qmp_ns=visible)
                    # Schedule a known sequence at 60 Hz on the host. Each completion
                    # requires seeing the correct pixels, not just a guest acknowledgment.
                    period = 10**9 / 60
                    first = time.perf_counter_ns()
                    completed, missed = [], 0
                    for i in range(paced_frames):
                        target = first + round(i * period)
                        delay = target - time.perf_counter_ns()
                        if delay > 0:
                            time.sleep(delay / 10**9)
                        s.sendall(b"n")
                        if uart.readline().strip() != b"IVOIRE PI4 FRAME":
                            raise RuntimeError("trame cadencée sans confirmation")
                        observe(qmp, ppm, "f77f00" if (samples + i) % 2 == 0 else "64dcff")
                        completed.append(time.perf_counter_ns() - first)
                        missed += completed[-1] > round((i + 1) * period)
                    result.update(cadence_60hz_captures_ns=completed, echeances_depassees=missed)
                    command(qmp, "quit")
                    guest.wait(5)
                    return result
            finally:
                if guest.poll() is None:
                    guest.kill()
                    guest.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--boots", type=int, default=3)
    parser.add_argument("--samples", type=int, default=20)
    parser.add_argument("--paced-frames", type=int, default=120)
    args = parser.parse_args()
    if min(args.boots, args.samples) < 1 or args.paced_frames < 2:
        parser.error("les tailles doivent être positives")
    image = build("mesure")
    qemu = shutil.which("qemu-system-aarch64")
    if not qemu:
        parser.error("QEMU absent")
    runs = [trial(qemu, image, args.samples, args.paced_frames) for _ in range(args.boots)]
    elapsed = sum(r["ticks_sequence"] / r["frequence_hz"] for r in runs)
    frames = [round(v * 10**9 / r["frequence_hz"]) for r in runs for v in r["ticks_par_image"]]
    intervals = [b - a for r in runs for a, b in zip(r["cadence_60hz_captures_ns"], r["cadence_60hz_captures_ns"][1:])]
    summary = {"rendu_partiel": stats(frames), "images_produites_par_s": len(frames) / elapsed,
               "cadence_60hz": {"intervalle": stats(intervals), "fps_observes": len(intervals)*1e9/sum(intervals),
                                "captures": len(runs) * args.paced_frames,
                                "echeances_depassees": sum(r["echeances_depassees"] for r in runs)},
               "commande_accuse": stats([n for r in runs for n in r["commande_accuse_ns"]]),
               "commande_pixel_capture": stats([n for r in runs for n in r["commande_pixel_qmp_ns"]])}
    report = {"machine": "raspi4b", "accelerateur": "TCG", "hote": platform.platform(),
              "qemu": subprocess.check_output([qemu, "--version"], text=True).splitlines()[0],
              "sha256": hashlib.sha256(image.read_bytes()).hexdigest(),
              "horloge_hote_resolution_ns": time.get_clock_info("perf_counter").resolution * 1e9,
              "boots": runs, "resume": summary}
    out = BUILD / "mesure" / "mesures.json"
    out.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(summary, indent=2), out)


if __name__ == "__main__":
    main()
