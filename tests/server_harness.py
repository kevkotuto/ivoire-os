"""Boot the guest in server mode under QEMU and give the tests TCP access to its services (QEMU user-mode network port forwarding)."""
import shutil
import signal
import socket
import subprocess
import threading
from pathlib import Path

from tools import vm_guard
from tools.arm64 import (
    DISK1, QEMU_OPTIONS, RNG_MAX_BYTES_PER_SECOND, build, qemu_rng_options, rust_tools,
)
from tools.build_user import LAB_SHELL_FEATURE

SERVICES = {"echo": 7, "shell": 2222}
# The port number is formatted by a separate write and can interleave with init.
SERVER_READY = ("echod: listening on ", "shd: listening on ")


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


class Guest:
    """`with Guest() as guest:` -> `guest.ports["echo"]`, `guest.log`; the guest is killed on exit."""

    def __init__(self, wait_for=None, timeout=180, fs_disk=None, volume_disk=None,
                 lab_volume=False, kernel_image=None, fs_read_only=False, volume_writable=False,
                 lab_shell=True, rng=False, rng_max_bytes=RNG_MAX_BYTES_PER_SECOND):
        self.fs_disk = fs_disk  # a real file for the file-system disk (not snapshot mode): what the guest syncs stays there
        self.volume_disk = Path(volume_disk).resolve(strict=True) if volume_disk is not None else None
        if volume_writable and (not lab_volume or self.volume_disk is None):
            raise ValueError("l'écriture requiert un fichier image et le profil de laboratoire")
        self.volume_writable = volume_writable
        self.lab_volume = lab_volume
        self.kernel_image = kernel_image
        self.fs_read_only = fs_read_only
        if self.volume_disk is not None:
            if not self.volume_disk.is_file():
                raise ValueError("le volume de laboratoire doit être un fichier image ordinaire")
            size = self.volume_disk.stat().st_size
            if size == 0 or size % 512:
                raise ValueError("la taille du volume doit être un multiple non nul de 512 octets")
        self.lab_shell = lab_shell
        self.rng_options = qemu_rng_options(rng_max_bytes) if rng else []
        if wait_for is None:
            wait_for = SERVER_READY if lab_shell else SERVER_READY[:1]
        self.wait_for = wait_for
        self.timeout = timeout
        self.ports = {name: free_port() for name in SERVICES}
        self.log = []
        self.process = None
        self.reader = None

    def __enter__(self):
        qemu = shutil.which("qemu-system-aarch64")
        image = self.kernel_image
        if image is None:
            features = (("lab-volume-write",) if self.volume_writable else ("lab-volume",)) if self.lab_volume else ()
            if self.lab_shell:
                features += (LAB_SHELL_FEATURE,)
            image, _, _ = build("debug", "server", rust_tools(), extra=features)
        self.image = image
        forwards = "".join(f",hostfwd=tcp:127.0.0.1:{self.ports[name]}-:{guest}" for name, guest in SERVICES.items())
        options = [o.replace("user,id=net0", "user,id=net0" + forwards) for o in QEMU_OPTIONS]
        if self.fs_disk:
            path = str(self.fs_disk).replace(",", ",,")
            mode = "readonly=on" if self.fs_read_only else "cache=writeback"
            options = [f"file={path},if=none,id=hd1,format=raw,{mode}"
                       if option.startswith(f"file={DISK1},") else option for option in options]
        if self.volume_disk is not None:
            path = str(self.volume_disk).replace(",", ",,")
            mode = "cache=writeback" if self.volume_writable else "readonly=on"
            options += ["-drive", f"file={path},if=none,id=hd2,format=raw,{mode}",
                        "-device", "virtio-blk-device,drive=hd2"]
        options += self.rng_options
        self.process = subprocess.Popen(vm_guard.command(qemu, [*options, "-kernel", str(image)]), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        events = {marker: threading.Event() for marker in self.wait_for}

        def pump():
            for line in self.process.stdout:
                self.log.append(line)
                for marker, event in events.items():
                    if marker in line:
                        event.set()

        self.reader = threading.Thread(target=pump, daemon=True)
        self.reader.start()
        for marker, event in events.items():
            if not event.wait(self.timeout):
                self.close()
                raise AssertionError(f"the guest never said {marker!r}:\n" + "".join(self.log[-25:]))
        return self

    def close(self):
        if self.process and self.process.poll() is None:
            self.process.send_signal(signal.SIGKILL)
        if self.process:
            self.process.wait(timeout=10)
            self.reader.join()
            self.process.stdout.close()

    def __exit__(self, *exc):
        self.close()

    def text(self):
        return "".join(self.log)
