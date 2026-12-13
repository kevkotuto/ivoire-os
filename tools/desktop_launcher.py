"""Start an installed Ivoire desktop from its own directory."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import sys

import vm_guard


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--terminal", action="store_true", help="ouvrir le terminal série de réparation")
    parser.add_argument("--mcp", action="store_true", help="autoriser le pont MCP local de cette VM")
    args = parser.parse_args()
    directory = Path(__file__).resolve().parent
    os.chdir(directory)
    config = json.loads((directory / "machine.json").read_text())
    options = config["options"]
    if args.mcp:
        if args.terminal:
            parser.error("--mcp exige le bureau graphique")
        if directory.stat().st_uid != os.getuid() or directory.stat().st_mode & 0o077:
            parser.error("le dossier de la VM doit être privé (mode 700)")
        os.umask(0o077)
        # Keep the QMP socket bound to one running instance, including across exec.
        lock = os.open("ivos-mcp.lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            parser.error("le pont MCP de cette VM est déjà actif")
        os.set_inheritable(lock, True)
        if "virtio-mouse-device" in options:
            options[options.index("virtio-mouse-device")] = "virtio-tablet-device"
        options += ["-qmp", "unix:ivos-mcp.sock,server=on,wait=off"]
    if args.terminal:
        options[options.index("-display") + 1] = "none"
        options[options.index("-chardev") + 1] = "stdio,id=uart0,signal=off"
        for device in ("ramfb", "virtio-gpu-device", "virtio-keyboard-device", "virtio-mouse-device", "virtio-tablet-device"):
            if device in options:
                index = options.index(device)
                del options[index - 1:index + 1]
    if os.environ.get(vm_guard.MODE_ENV) == "exclusive":
        # All guest writes are private to this launch in exclusive mode.
        index = options.index("file=data.img,if=none,id=hd1,format=raw,cache=writeback")
        options[index] = options[index].replace("cache=writeback", "snapshot=on")
        print("Mode exclusif : les modifications de cette session sont temporaires.", file=sys.stderr)
    if (sys.platform == "darwin" and not args.terminal and config.get("audio") is True
            and options[options.index("-display")+1].startswith("cocoa") and "-audiodev" not in options):
        options += ["-audiodev","coreaudio,id=snd","-device","virtio-sound-device,audiodev=snd,streams=1"]
    return vm_guard.main([config["qemu"], *vm_guard.machine_options(options)])


if __name__ == "__main__":
    sys.exit(main())
