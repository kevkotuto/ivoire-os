"""Assemble files for the existing FAT boot partition of a Raspberry Pi 4 B."""

import argparse
import fcntl
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import tempfile
from urllib.error import URLError
from urllib.request import urlopen


ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build" / "raspi4"
PROFILES = ("serie", "ecran", "bureau")
FIRMWARE_TAG = "1.20260915"
FIRMWARE_REVISION = "6f0881cba8bea8ec24956a5718714730e9936ec5"
FIRMWARE_REPO = "https://github.com/raspberrypi/firmware"
FIRMWARE_RAW = f"https://raw.githubusercontent.com/raspberrypi/firmware/{FIRMWARE_REVISION}/boot"

# Sizes and SHA-256 digests of the files at the exact upstream commit above.
FIRMWARE_FILES = {
    "start4.elf": (2298912, "560ead37044d849325755d3684ac1f74654b3ce6450604a42df6dd832cda9ede"),
    "fixup4.dat": (5510, "d181d5055daebac22513d6904fa9ce21d1e99b852cc391af095ade6f0b45c400"),
    "bcm2711-rpi-4-b.dtb": (56407, "75761b73c284e26623e4d1624bff13e67bce2ae620880efd81d6571a3739fcfb"),
    "overlays/disable-bt.dtbo": (1073, "ea69d22dedc607fee75eec57d8a4cc0f0eab93cd75393e61a64c49fbac912d02"),
    "overlays/overlay_map.dtb": (6331, "2d4617de880e377a6a63ee1a642ec69b22700ed1b74d0e89bc5e7653b333121a"),
    "LICENCE.broadcom": (1594, "c7283ff51f863d93a275c66e3b4cb08021a5dd4d8c1e7acc47d872fbe52d3d6b"),
    "COPYING.linux": (18693, "af8067302947c01fd9eee72befa54c7e3ef8a48fecde7fd71277f2290b2bf0f7"),
}

BOOT_CONFIG = """# Ivoire OS sur Raspberry Pi 4 B
arm_64bit=1
kernel=kernel8.img
kernel_address=0x80000
start_file=start4.elf
fixup_file=fixup4.dat
device_tree=bcm2711-rpi-4-b.dtb
arm_peri_high=0
enable_uart=1
init_uart_clock=48000000
dtoverlay=disable-bt
"""
DISPLAY_CONFIG = """
# Framebuffer du firmware VideoCore, accessible par mailbox.
gpu_mem=64
disable_overscan=1
framebuffer_width={width}
framebuffer_height=480
framebuffer_depth=32
framebuffer_ignore_alpha=1
"""


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def verify_firmware(name, data):
    size, digest = FIRMWARE_FILES[name]
    if len(data) != size or sha256(data) != digest:
        raise ValueError(f"{name} ne correspond pas au SHA-256 du firmware {FIRMWARE_REVISION}")


def load_firmware(firmware_dir):
    if firmware_dir is not None and (firmware_dir / "boot").is_dir():
        firmware_dir /= "boot"
    cache = BUILD / "firmware" / FIRMWARE_REVISION
    files = {}
    for name, (size, _) in FIRMWARE_FILES.items():
        if firmware_dir is not None:
            data = (firmware_dir / name).read_bytes()
            verify_firmware(name, data)
        else:
            target = cache / name
            if target.is_file():
                data = target.read_bytes()
                verify_firmware(name, data)
            else:
                try:
                    with urlopen(f"{FIRMWARE_RAW}/{name}", timeout=20) as response:
                        data = response.read(size + 1)
                except (URLError, TimeoutError) as error:
                    raise ValueError(f"firmware indisponible ({name}) : {error}. Utilisez --firmware-dir.") from error
                verify_firmware(name, data)
                target.parent.mkdir(parents=True, exist_ok=True)
                with tempfile.TemporaryDirectory(dir=target.parent) as staging:
                    pending = Path(staging) / target.name
                    pending.write_bytes(data)
                    pending.replace(target)
        files[name] = data
    return files


def read_kernel(image):
    if not image.is_file():
        raise ValueError(f"image noyau introuvable : {image}")
    data = image.read_bytes()
    if len(data) < 64 or data[56:60] != b"ARMd":
        raise ValueError(f"en-tête ARM64 Image absent : {image}")
    offset, size, flags = struct.unpack_from("<QQQ", data, 8)
    if offset != 0x80000 or size < len(data) or flags & 1:
        raise ValueError(f"en-tête du noyau Pi 4 incompatible : {image}")
    return data


def publish_files(output, files):
    if output.parent.is_symlink():
        raise ValueError(f"le dossier de démarrage doit rester dans {output.parent}")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as staging:
        staged = Path(staging) / output.name
        for name, data in files.items():
            target = staged / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
        directory_fd = os.open(output.parent, os.O_RDONLY)
        try:
            fcntl.flock(directory_fd, fcntl.LOCK_EX)
            if any(path.is_symlink() for path in (output, output / "overlays")):
                raise ValueError(f"le dossier de démarrage doit rester dans {output.parent}")
            if not output.exists():
                staged.rename(output)
            else:
                # Refresh only the generated files and publish SHA256SUMS last.
                for name in files:
                    target = output / name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    (staged / name).replace(target)
        finally:
            os.close(directory_fd)


def assemble(profile, image, firmware_dir):
    if profile not in PROFILES:
        raise ValueError(f"profil Raspberry Pi 4 inconnu : {profile}")
    if image is None:
        from tools.raspi4 import build

        image = build(profile)
    kernel = read_kernel(image)
    files = load_firmware(firmware_dir)
    files["FIRMWARE-REVISION.txt"] = (
        f"Raspberry Pi firmware {FIRMWARE_TAG}\n"
        f"{FIRMWARE_REPO}/tree/{FIRMWARE_REVISION}/boot\n\n"
        "start4.elf et fixup4.dat — licence binaire Broadcom / Raspberry Pi (LICENCE.broadcom)\n"
        "bcm2711-rpi-4-b.dtb et overlays — GNU GPL version 2 (COPYING.linux)\n"
    ).encode()
    display = DISPLAY_CONFIG.format(width=800 if profile == "bureau" else 640) if profile != "serie" else ""
    files["config.txt"] = (BOOT_CONFIG + display).encode()
    if profile == "bureau":
        files["Inter-OFL.txt"] = (ROOT / "kernel/assets/desktop-font/OFL.txt").read_bytes()
        files["Ubuntu-LICENCE.txt"] = (ROOT / "kernel/assets/desktop-font/LICENCE.txt").read_bytes()
    files["kernel8.img"] = kernel
    files["SHA256SUMS"] = "".join(f"{sha256(data)}  {name}\n" for name, data in sorted(files.items())).encode()
    output = BUILD / profile / "boot-pi4"
    publish_files(output, files)
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=PROFILES)
    parser.add_argument("--image", type=Path, help="kernel8.img existant au lieu de reconstruire le profil")
    parser.add_argument("--firmware-dir", type=Path, help="dépôt firmware épinglé ou son dossier boot, utilisable hors ligne")
    args = parser.parse_args()
    try:
        print(assemble(args.profile, args.image, args.firmware_dir))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
