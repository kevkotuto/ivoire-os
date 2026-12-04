"""Build the Pi 4 boot image and verify its serial output and display in QEMU."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import time

from tools import vm_guard
from tools.arm64 import TARGET, rust_tools

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build" / "raspi4"
FEATURES = {"serie": "raspi4", "ecran": "pi4-desktop", "mesure": "pi4-bench",
            "usb": "pi4-usb", "bureau": "pi4-bureau"}


def build(profile):
    tools = rust_tools()
    out = BUILD / profile
    out.mkdir(parents=True, exist_ok=True)
    target = out / "cargo"
    feature = FEATURES[profile]
    flags = ["-Crelocation-model=static", f"-Clinker={tools['linker']}",
             f"-Clink-arg=-T{ROOT / 'kernel/raspi4.ld'}", "-Clink-arg=--no-undefined",
             "-Clink-arg=-zmax-page-size=4096", f"--remap-path-prefix={ROOT}=/ivoire"]
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL="0",
               CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags))
    subprocess.run(["cargo", "+" + tools["toolchain"], "build", "--offline", "--locked",
                    "--release", "--manifest-path", "kernel/Cargo.toml", "--target", TARGET,
                    "--bin", "ivoire-pi4", "--features", feature], env=env, cwd=ROOT, check=True)
    objcopy = Path(tools["linker"]).with_name("rust-objcopy")
    with tempfile.TemporaryDirectory(dir=out) as stage:
        image = Path(stage) / "kernel8.img"
        subprocess.run([objcopy, "-O", "binary", target / TARGET / "release/ivoire-pi4", image], check=True)
        header = image.read_bytes()[:64]
        if len(header) != 64 or header[56:60] != b"ARMd" or struct.unpack_from("<Q", header, 8)[0] != 0x80000:
            raise ValueError("en-tête ARM64 inattendu dans kernel8.img")
        image.replace(out / image.name)
    return out / "kernel8.img"


def machine(qemu, image):
    # The board fixes its CPU, memory map and peripherals. No host drives are attached.
    return vm_guard.command(qemu, ["-machine", "raspi4b", "-accel", "tcg", "-kernel", str(image),
                                   "-no-reboot", "-monitor", "none"])


def read_pixels(ppm, dimensions=(640, 480)):
    with ppm.open("rb") as f:
        if f.readline().strip() != b"P6":
            raise ValueError("format de capture inattendu")
        dims = f.readline()
        while dims.startswith(b"#"):
            dims = f.readline()
        width, height = (int(v) for v in dims.split())
        if (dimensions is not None and (width, height) != dimensions) or f.readline().strip() != b"255":
            raise ValueError(f"dimensions ou profondeur inattendues : {width}x{height}")
        pixels = f.read()
    if len(pixels) != width * height * 3:
        raise ValueError("capture tronquée")
    return pixels, width, height


def verify_pixels(ppm, bureau=False):
    pixels, width, height = read_pixels(ppm, (800, 480) if bureau else (640, 480))
    samples = ([(72, 30, "ff9a44"), (80, 30, "39ba86"), (100, 220, "e6f1fd"),
                (300, 310, "ffffff")] if bureau else
               [(10, 48, "f77f00"), (320, 48, "ffffff"), (630, 48, "009e60"),
                (10, 100, "142331"), (215, 227, "ffffff"), (90, 170, "1b3142")])
    for x, y, color in samples:
        start = 3 * (y * width + x)
        if pixels[start:start + 3].hex() != color:
            raise ValueError(f"couleur inattendue au pixel ({x}, {y}) : {pixels[start:start+3].hex()}")
    return [width, height]


def verify(profile, image, qemu):
    out = image.parent
    with tempfile.TemporaryDirectory(dir=out) as stage:
        stage = Path(stage)
        serial = stage / "serie.log"
        with subprocess.Popen([*machine(qemu, image), "-display", "none", "-serial", f"file:{serial}",
                               "-qmp", "stdio"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, text=True) as guest:
            try:
                deadline = time.monotonic() + 18
                while time.monotonic() < deadline and guest.poll() is None:
                    if serial.exists() and "IVOIRE PI4 PRET" in serial.read_text(errors="replace").splitlines():
                        break
                    time.sleep(0.05)
                transcript = serial.read_text(errors="replace").splitlines() if serial.exists() else []
                if not all(m in transcript for m in ("IVOIRE PI4 EL1", "IVOIRE PI4 PRET")):
                    raise RuntimeError(f"{profile} : amorçage incomplet — {transcript}")
                if profile == "usb" and "IVOIRE PI4 USB PORT ABSENT" not in transcript:
                    raise RuntimeError(f"le diagnostic du port USB vide a échoué — {transcript}")
                cmds = [{"execute": "qmp_capabilities"}]
                if profile in ("ecran", "bureau"):
                    if "IVOIRE PI4 AFFICHAGE OK" not in transcript:
                        raise RuntimeError(f"affichage non initialisé — {transcript}")
                    for fmt in ("ppm", "png"):
                        cmds.append({"execute": "screendump", "arguments":
                                     {"filename": str(stage / ("ecran." + fmt)), "format": fmt}})
                cmds.append({"execute": "quit"})
                data, errors = guest.communicate("".join(json.dumps(c) + "\n" for c in cmds), timeout=10)
                if guest.returncode or any("error" in json.loads(line) for line in data.splitlines()):
                    raise RuntimeError(f"capture QMP : {errors} {data}")
            finally:
                if guest.poll() is None:
                    guest.kill()
                    guest.wait()
        result = {"modele": "raspi4b", "profil": profile, "serie": transcript,
                  "qemu": subprocess.check_output([qemu, "--version"], text=True).splitlines()[0],
                  "sha256": hashlib.sha256(image.read_bytes()).hexdigest()}
        if profile in ("ecran", "bureau"):
            result["dimensions"] = verify_pixels(stage / "ecran.ppm", profile == "bureau")
            (stage / "ecran.png").replace(out / "ecran.png")
        (stage / "verification.json").write_text(json.dumps(result, indent=2) + "\n")
        (stage / "verification.json").replace(out / "verification.json")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["build", "test", "run"])
    parser.add_argument("profil", choices=("serie", "ecran", "usb", "bureau"))
    args = parser.parse_args()
    image = build(args.profil)
    print(image, flush=True)
    if args.action != "build":
        qemu = shutil.which("qemu-system-aarch64")
        if not qemu:
            parser.error("qemu-system-aarch64 est requis")
        if args.action == "test":
            print(json.dumps(verify(args.profil, image, qemu), indent=2))
        else:
            display = [] if args.profil in ("ecran", "bureau") else ["-display", "none"]
            inputs = ["-device", "usb-kbd,bus=usb-bus.0,port=1"] if args.profil == "bureau" else []
            subprocess.run([*machine(qemu, image), *display, *inputs, "-serial", "stdio"], check=True)


if __name__ == "__main__":
    main()
