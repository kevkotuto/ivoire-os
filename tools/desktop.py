"""Run the ARM64 desktop or install a standalone VM in a local directory."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

from tools import vm_guard
from tools.arm64 import DISK, DISK1, QEMU_OPTIONS, ROOT, build, qemu_rng_options, rust_tools
from tools.ssh_admin import ensure_data_disk, store


def kernel(*, diagnostic=False, scale=None):
    if scale is None:
        scale = 2 if sys.platform == "darwin" else 1
    feature = {1: "desktop", 2: "desktop-hidpi", 3: "desktop-3x"}[scale]
    return build("release", "server", rust_tools(), extra=(feature,) if diagnostic else (feature, "desktop-session"))[0]


def options(*, absolute_pointer=False, graphics="ramfb"):
    if graphics not in ("ramfb", "virtio-gpu"):
        raise ValueError(f"unknown graphics device: {graphics}")
    # Repeated measurements start with identical guest disk contents.
    pointer = "virtio-tablet-device" if absolute_pointer else "virtio-mouse-device"
    args = [o.replace("user,id=net0", "user,id=net0,restrict=on") for o in QEMU_OPTIONS]
    args[args.index("-m") + 1] = "512M"
    args[args.index("-dtb") + 1] = str(ROOT / "tests/fixtures/virt-11.1-desktop-512m.dtb")
    return args + [
        "-device", "virtio-gpu-device" if graphics == "virtio-gpu" else "ramfb", "-device", "virtio-keyboard-device", "-device", pointer]


def install(directory, image, *, graphics="ramfb"):
    directory = directory.expanduser().resolve()
    directory.mkdir(parents=True, mode=0o700, exist_ok=True)
    data = ensure_data_disk(directory)
    mac = sys.platform == "darwin"
    # With a tablet Cocoa takes the pointer on entry and returns it to macOS on exit.
    args = options(absolute_pointer=mac, graphics=graphics) + qemu_rng_options()
    fixture = Path(args[args.index("-dtb") + 1])
    for source, name in ((fixture, "machine.dtb"), (DISK, "disk0.img"), (image, "kernel.elf"),
                         (ROOT / "third_party/jerryscript/LICENSE.txt", "JerryScript-LICENSE.txt"),
                         (ROOT / "kernel/assets/desktop-font/OFL.txt", "Inter-OFL.txt"),
                         (ROOT / "kernel/assets/desktop-font/LICENCE.txt", "Ubuntu-LICENCE.txt"),
                         (Path(vm_guard.__file__), "vm_guard.py"),
                         (ROOT / "tools/desktop_launcher.py", "desktop_launcher.py")):
        store(directory / name, source.read_bytes())
    # Paths are relative to the installed launcher so the instance may be moved.
    args[args.index("-dtb") + 1] = "machine.dtb"
    args[args.index("-display") + 1] = "cocoa,show-cursor=off,full-screen=on,zoom-to-fit=on,zoom-interpolation=on" if mac else "gtk"
    args[args.index("-chardev") + 1] = "null,id=uart0"
    for idx, opt in enumerate(args):
        if opt.startswith(f"file={DISK1},"):
            args[idx] = f"file={data.name},if=none,id=hd1,format=raw,cache=writeback"
        elif opt.startswith(f"file={DISK},"):
            args[idx] = "file=disk0.img,if=none,id=hd0,format=raw,snapshot=on"
    args.extend(["-name", "ivOS - Bureau ARM64", "-kernel", "kernel.elf"])
    qemu = shutil.which("qemu-system-aarch64")
    if not qemu:
        raise SystemExit("QEMU ARM64 introuvable")
    store(directory / "machine.json", json.dumps({"qemu": qemu, "options": args, "audio": mac}, indent=2).encode())
    return directory / "desktop_launcher.py"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--install", type=Path, help="préparer une VM persistante dans ce dossier")
    parser.add_argument("--graphics", choices=("ramfb","virtio-gpu"), default="virtio-gpu", help="sortie vidéo de la VM")
    parser.add_argument("--scale", type=int, choices=(1, 2, 3), default=3 if sys.platform == "darwin" else 1,
                        help="résolution du rendu natif : 800×480, 1600×960 ou 2400×1440")
    args = parser.parse_args()
    launcher = install(args.install or ROOT / "build/desktop/instance", kernel(scale=args.scale), graphics=args.graphics)
    if args.install:
        print(launcher)
    else:
        subprocess.run([sys.executable, os.fspath(launcher)], check=True)


if __name__ == "__main__":
    main()
