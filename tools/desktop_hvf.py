"""Experimental Apple silicon desktop. Run python3 -m tools.desktop_hvf.

HVF executes the guest CPU directly. QEMU handles the GICv2 in userspace, so
the desktop keeps the original timer, DTB, input interrupts and one CPU.
Use a separate VM directory. The normal TCG installation remains independent.
"""
import argparse
import json
from pathlib import Path
import platform
import subprocess
import sys

from tools.arm64 import ROOT, build, rust_tools
from tools.desktop import install as install_desktop
from tools.ssh_admin import store


def kernel(scale=3):
    feature = {1: "desktop", 2: "desktop-hidpi", 3: "desktop-3x"}[scale]
    return build("release", "server", rust_tools(),
                 extra=(feature, "desktop-session", "desktop-hvf"))[0]


def install(directory, image, *, graphics="virtio-gpu"):
    machine = directory.expanduser().resolve() / "machine.json"
    if machine.exists() and json.loads(machine.read_text()).get("profile") != "desktop-hvf":
        raise ValueError("Choisissez un dossier distinct du bureau TCG pour cet essai.")
    launcher = install_desktop(directory, image, graphics=graphics)
    config = json.loads(machine.read_text())
    args = config["options"]
    args[args.index("-machine") + 1] += ",kernel-irqchip=off"
    args[args.index("-accel") + 1] = "hvf"
    args[args.index("-cpu") + 1] = "host"
    config["profile"] = "desktop-hvf"
    store(machine, json.dumps(config, indent=2).encode())
    return launcher


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--install", type=Path, help="préparer une VM HVF séparée sans la lancer")
    parser.add_argument("--scale", type=int, choices=(1, 2, 3), default=3)
    args = parser.parse_args()
    if sys.platform != "darwin" or platform.machine() != "arm64":
        parser.error("Ce profil expérimental exige macOS sur Apple silicon.")
    launcher = install(args.install or ROOT / "build/desktop/hvf", kernel(args.scale))
    if args.install:
        print(launcher)
    else:
        subprocess.run([sys.executable, launcher], check=True)


if __name__ == "__main__":
    main()
