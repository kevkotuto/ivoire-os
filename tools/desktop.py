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


def kernel(*, diagnostic=False):
    feature = "desktop-hidpi" if sys.platform == "darwin" else "desktop"
    return build("release", "server", rust_tools(), extra=(feature,) if diagnostic else (feature, "desktop-session"))[0]


def options(*, absolute_pointer=False):
    # Repeated measurements start with identical guest disk contents.
    pointer = "virtio-tablet-device" if absolute_pointer else "virtio-mouse-device"
    return [o.replace("user,id=net0", "user,id=net0,restrict=on") for o in QEMU_OPTIONS] + [
        "-device", "ramfb", "-device", "virtio-keyboard-device", "-device", pointer]


def install(directory, image):
    directory = directory.expanduser().resolve()
    directory.mkdir(parents=True, mode=0o700, exist_ok=True)
    data = ensure_data_disk(directory)
    mac = sys.platform == "darwin"
    # With a tablet Cocoa takes the pointer on entry and returns it to macOS on exit.
    args = options(absolute_pointer=mac) + qemu_rng_options()
    fixture = Path(args[args.index("-dtb") + 1])
    for source, name in ((fixture, "machine.dtb"), (DISK, "disk0.img"), (image, "kernel.elf"),
                         (ROOT / "kernel/assets/desktop-font/OFL.txt", "Inter-OFL.txt"),
                         (Path(vm_guard.__file__), "vm_guard.py"),
                         (ROOT / "tools/desktop_launcher.py", "desktop_launcher.py")):
        store(directory / name, source.read_bytes())
    # Paths are relative to the installed launcher so the instance may be moved.
    args[args.index("-dtb") + 1] = "machine.dtb"
    args[args.index("-display") + 1] = "cocoa,show-cursor=off,zoom-to-fit=off,zoom-interpolation=off" if mac else "gtk"
    args[args.index("-chardev") + 1] = "null,id=uart0"
    for idx, opt in enumerate(args):
        if opt.startswith(f"file={DISK1},"):
            args[idx] = f"file={data.name},if=none,id=hd1,format=raw,cache=writeback"
        elif opt.startswith(f"file={DISK},"):
            args[idx] = "file=disk0.img,if=none,id=hd0,format=raw,snapshot=on"
    args.extend(["-name", "Ivoire OS - Bureau ARM64", "-kernel", "kernel.elf"])
    qemu = shutil.which("qemu-system-aarch64")
    if not qemu:
        raise SystemExit("QEMU ARM64 introuvable")
    store(directory / "machine.json", json.dumps({"qemu": qemu, "options": args}, indent=2).encode())
    return directory / "desktop_launcher.py"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--install", type=Path, help="préparer une VM persistante dans ce dossier")
    args = parser.parse_args()
    launcher = install(args.install or ROOT / "build/desktop/instance", kernel())
    if args.install:
        print(launcher)
    else:
        subprocess.run([sys.executable, os.fspath(launcher)], check=True)


if __name__ == "__main__":
    main()
