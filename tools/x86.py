"""Build and boot both PC protection profiles under QEMU TCG."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from tools import vm_guard
from . import x86_paging

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "kernel/src/arch/x86"
OUTPUT = Path(os.environ.get("IVOIRE_PC_BUILD_DIR", ROOT / "build/x86")).expanduser().resolve()
PROTECTIONS = [
    "PASS code lecture seule", "PASS table interruptions lecture seule", "PASS donnees NX", "PASS page nulle",
    "PASS garde de pile", "PASS demarrage PC",
]


def command_output(*args):
    return subprocess.check_output(args, text=True).strip()


def linker():
    rustc = ["rustup", "run", "1.95.0", "rustc"]
    sysroot = Path(command_output(*rustc, "--print", "sysroot"))
    host = next(line.split()[1] for line in command_output(*rustc, "-vV").splitlines()
                if line.startswith("host: "))
    return sysroot / "lib/rustlib" / host / "bin/rust-lld"


def build(bits, lld, *, diagnostic=None, output=None, pe_user=False, macho_user=False,
          sanitize_test=False):
    if (pe_user and macho_user) or ((pe_user or macho_user) and (bits != 64 or diagnostic is not None)):
        raise ValueError("Le profil utilisateur exige x86-64 et sa propre image de démonstration")
    directory = (OUTPUT if output is None else output) / str(bits)
    if pe_user:
        directory /= "pe-user"
    if macho_user:
        directory /= "macho-user"
    if sanitize_test:
        if not (pe_user or macho_user):
            raise ValueError("Le test de nettoyage exige un profil utilisateur")
        directory /= "sanitize-test"
    directory.mkdir(parents=True, exist_ok=True)
    defines = [f"-DPC64={int(bits == 64)}"]
    scan_network = diagnostic is None and not (pe_user or macho_user)
    if scan_network:
        defines.append("-DPC_NETWORK=1")
    if diagnostic is not None:
        defines.append(f"-DPC_DIAGNOSTIC={diagnostic}")
    if pe_user or macho_user:
        defines.append("-DPC_USER_MODULE=1")
    if macho_user:
        defines.append("-DPC_MACHO_USER=1")
    if sanitize_test:
        defines.append("-DPC_USER_SANITIZE_TEST=1")
    objects = []
    assembly = ["boot", "protections"]
    if pe_user or macho_user:
        assembly.append("user_entry")
    for name in assembly:
        obj = directory / (name + ".o")
        subprocess.run(["clang", "--target=i386-none-elf", "-march=i686",
                        *defines, "-c", SOURCE / (name + ".S"),
                        "-o", obj], check=True)
        objects.append(obj)
    sources = ["memory_map"]
    if scan_network:
        sources.append("pci_net")
    if pe_user or macho_user:
        sources += ["user_module", "pe_user" if pe_user else "macho_user"]
    for name in sources:
        obj = directory / (name + ".o")
        subprocess.run(["clang", "--target=i386-none-elf", "-march=i686", "-std=c11", "-O2",
                        "-ffreestanding", "-fno-pic", "-fno-stack-protector", "-mno-sse",
                        "-mno-mmx", "-fno-asynchronous-unwind-tables", "-Wall", "-Wextra",
                        "-Werror", *defines, "-c", SOURCE / (name + ".c"), "-o", obj], check=True)
        objects.append(obj)
    image = directory / "ivoire-pc.elf"
    subprocess.run([lld, "-flavor", "gnu", "-m", "elf_i386", "--fatal-warnings",
                    "--no-undefined", "-T", SOURCE / "linker.ld", *objects,
                    "-o", image], check=True)
    return image


def machine(qemu, image, cpu):
    return vm_guard.command(qemu, ["-machine", "pc-i440fx-11.1", "-accel", "tcg", "-cpu", cpu,
            "-smp", "1", "-m", "32M", "-nodefaults", "-no-reboot",
            "-display", "none", "-monitor", "none", "-serial", "none", "-nic", "none",
            "-kernel", str(image)])


def run_guest(qemu, image, cpu, *, module=None, network=False):
    args = [*machine(qemu, image, cpu), "-debugcon", "stdio",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=4"]
    if module is not None:
        args += ["-initrd", str(module)]
    if network:
        args += ["-netdev", "hubport,id=isolated,hubid=0",
                 "-device", "virtio-net-pci,disable-legacy=on,netdev=isolated"]
    return subprocess.run(args, capture_output=True, text=True, timeout=15)


def boot(qemu, image, cpu, expected_lines, expected_exit, *, module=None, network=False):
    run = run_guest(qemu, image, cpu, module=module, network=network)
    if run.returncode != expected_exit or run.stdout.splitlines() != expected_lines:
        raise RuntimeError(f"{cpu}: sortie QEMU {run.returncode}\n{run.stdout}{run.stderr}")
    return {"cpu": cpu, "qemu_exit": run.returncode, "transcript": run.stdout.splitlines()}


def user_demo(module, *, macho=False):
    module = module.resolve(strict=True)
    if not module.is_file() or "," in str(module):
        raise RuntimeError("Un seul fichier module est requis (sans virgule dans le chemin)")
    qemu = shutil.which("qemu-system-x86_64")
    if not qemu:
        raise RuntimeError("QEMU x86-64 absent")
    OUTPUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUTPUT, prefix="user-demo-") as directory:
        image = build(64, linker(), pe_user=not macho, macho_user=macho, output=Path(directory))
        run = run_guest(qemu, image, "qemu64,+pae,+nx", module=module)
    lines = run.stdout.splitlines()
    expected = ["MODE 64", *PROTECTIONS[:-1]]
    label = "Mach-O" if macho else "PE"
    result = re.fullmatch(rf"{label} CPL3 retour=0x([0-9a-f]{{8}})", lines[-1]) if lines else None
    if run.returncode != 33 or lines[:-1] != expected or result is None:
        raise RuntimeError(f"Sortie QEMU {run.returncode}\n{run.stdout}{run.stderr}".rstrip())
    print(run.stdout, end="")
    print(f"Valeur de retour (uint32) : {int(result[1], 16)}")


def main():
    OUTPUT.mkdir(parents=True, exist_ok=True)
    report = OUTPUT / "verification.json"
    report.unlink(missing_ok=True)
    records = []
    lld = linker()
    for bits, emulator, cpu in [(32, "i386", "qemu32,+pae,+nx"),
                                 (64, "x86_64", "qemu64,+pae,+nx")]:
        qemu = shutil.which("qemu-system-" + emulator)
        if not qemu:
            raise RuntimeError("QEMU absent pour " + emulator)
        version = command_output(qemu, "--version").splitlines()[0]
        if version.split(" (")[0] != "QEMU emulator version 11.1.2":
            raise RuntimeError("QEMU 11.1.2 requis : " + version)
        image = build(bits, lld)
        success = [f"MODE {bits}", *PROTECTIONS]
        trials = [(cpu, [*success, "PCI virtio-net absent"], 33),
                  (cpu + ",-nx", ["REFUS CPU"], 35),
                  (cpu + ",-pae", ["REFUS CPU"], 35),
                  (cpu + ",-msr", ["REFUS CPU"], 35)]
        if bits == 64:
            trials.append((cpu + ",-lm", ["REFUS CPU"], 35))
        runs = []
        for model, lines, exit_code in trials:
            runs.append(boot(qemu, image, model, lines, exit_code))
            print(f"OK x86-{bits} {model}: {lines[-1]}", flush=True)
        runs.append(boot(qemu, image, cpu, [*success, "PCI virtio-net present"], 33, network=True))
        print(f"OK x86-{bits} PCI virtio-net present", flush=True)
        pages = x86_paging.inspect(machine(qemu, image, cpu), image, bits)
        print(f"OK x86-{bits} inspection depuis CR3 : {pages} pages superviseur", flush=True)
        records.append({"bits": bits, "mapped_pages": pages, "qemu": version, "image": str(image),
                        "sha256": hashlib.sha256(image.read_bytes()).hexdigest(), "runs": runs})
    report.write_text(json.dumps(records, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Vérifie les profils Ivoire OS sous QEMU.")
    module = parser.add_mutually_exclusive_group()
    module.add_argument("--pe", type=Path, metavar="EXE",
                        help="exécuter en CPL3 un module PE32+ AMD64 fixe et autonome "
                             "(.text RX seule, sans imports ni relocations)")
    module.add_argument("--macho", type=Path, metavar="FICHIER",
                        help="exécuter en CPL3 un Mach-O x86-64 statique à adresse fixe "
                             "(__TEXT.__text seul, sans dyld)")
    args = parser.parse_args()
    try:
        if args.pe is not None:
            user_demo(args.pe)
        elif args.macho is not None:
            user_demo(args.macho, macho=True)
        else:
            main()
    except (OSError, RuntimeError, subprocess.SubprocessError) as failure:
        parser.exit(1, f"{failure}\n")
