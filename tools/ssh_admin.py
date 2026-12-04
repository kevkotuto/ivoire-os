"""Provision a private ARM64 server identity and run the key-authenticated SSH service."""
import argparse
import base64
import os
from pathlib import Path
import re
import secrets
import shutil
import stat
import subprocess
import sys
import tempfile

from tools import vm_guard

DEFAULT_DIR = Path.home() / ".local/state/ivoire-os/ssh-admin"
DATA_DISK_NAME = "data.img"
DATA_DISK_BYTES = 8 << 20
KEY_TYPE = b"ssh-ed25519"
WIRE_PREFIX = len(KEY_TYPE).to_bytes(4, "big") + KEY_TYPE + (32).to_bytes(4, "big")


def admin_entries(specs):
    if not 1 <= len(specs) <= 4:
        raise ValueError("Fournir entre une et quatre clés publiques.")
    entries = bytearray(288)
    keys = set()
    names = set()
    for index, spec in enumerate(specs):
        user, sep, filename = spec.partition("=")
        if not sep or not re.fullmatch(r"[A-Za-z0-9._-]{1,31}", user):
            raise ValueError("Clé attendue sous la forme nom=fichier.pub.")
        fields = Path(filename).read_bytes().split()
        if len(fields) < 2 or fields[0] != KEY_TYPE:
            raise ValueError("Le fichier doit contenir une clé publique Ed25519 au format OpenSSH.")
        raw = base64.b64decode(fields[1], validate=True)
        if len(raw) != len(WIRE_PREFIX) + 32 or not raw.startswith(WIRE_PREFIX):
            raise ValueError("Clé Ed25519 mal formée.")
        key = raw[-32:]
        if user in names:
            raise ValueError("Fournir une identité distincte par administrateur.")
        names.add(user)
        if key in keys or not any(key):
            raise ValueError("Clé administrateur vide ou déjà renseignée.")
        keys.add(key)
        start = index * 72
        entries[start:start + len(user)] = user.encode("ascii")
        entries[start + 32:start + 64] = key
    return entries


def public_host_key(seed):
    # RFC 8410 PKCS#8 input and SubjectPublicKeyInfo output. OpenSSL derives the public key.
    pkcs8 = bytes.fromhex("302e020100300506032b657004220420") + seed
    der = subprocess.run(["openssl", "pkey", "-inform", "DER", "-pubout", "-outform", "DER"],
                         input=pkcs8, capture_output=True, check=True).stdout
    prefix = bytes.fromhex("302a300506032b6570032100")
    if not der.startswith(prefix) or len(der) != len(prefix) + 32:
        raise ValueError("OpenSSL a renvoyé un format de clé inattendu.")
    return KEY_TYPE + b" " + base64.b64encode(WIRE_PREFIX + der[-32:])


def sync_directory(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def store(path, contents):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as temp:
        temporary = Path(temp.name)
        try:
            temp.write(contents)
            temp.flush()
            os.fsync(temp.fileno())
            os.replace(temporary, path)
            sync_directory(path.parent)
        finally:
            temporary.unlink(missing_ok=True)


def ensure_data_disk(directory):
    path = directory / DATA_DISK_NAME
    try:
        info = path.lstat()
    except FileNotFoundError:
        # Publish the complete image without ever replacing a file created by another run.
        with tempfile.NamedTemporaryFile(dir=directory, delete=False) as temp:
            temporary = Path(temp.name)
            try:
                temp.truncate(DATA_DISK_BYTES)
                temp.flush()
                os.fsync(temp.fileno())
                try:
                    os.link(temporary, path)
                except FileExistsError:
                    pass
            finally:
                temporary.unlink(missing_ok=True)
        sync_directory(directory)
        info = path.lstat()
    if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
            or info.st_mode & 0o077 or info.st_nlink != 1 or info.st_size != DATA_DISK_BYTES):
        raise ValueError(f"Image de données invalide ou insuffisamment privée : {path}.")
    return path


def private_config(directory):
    for path, check in ((directory, stat.S_ISDIR), (directory / "config.bin", stat.S_ISREG)):
        info = path.lstat()
        if not check(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise ValueError(f"Propriétaire ou droits insuffisamment privés pour {path}.")
    config = directory / "config.bin"
    if config.stat().st_size != 320:
        raise ValueError("Configuration SSH de taille incorrecte.")
    return config


def provision(directory, specs, *, update=False):
    entries = admin_entries(specs)
    if update:
        config = private_config(directory)
        seed = config.read_bytes()[:32]
        store(config, seed + entries)
        return
    seed = secrets.token_bytes(32)
    public = public_host_key(seed)
    directory.mkdir(parents=True, mode=0o700, exist_ok=False)
    # Install the usable private config last so a failed initial setup cannot be used by run.
    ensure_data_disk(directory)
    store(directory / "known_hosts", b"ivoire-admin " + public + b"\n")
    store(directory / "config.bin", seed + entries)


def firmware_options(config):
    return ["-fw_cfg", "name=opt/ivoire/ssh-admin,file=" + str(config.resolve()).replace(",", ",,")]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--directory", type=Path, default=DEFAULT_DIR)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("init").add_argument("keys", nargs="+", metavar="nom=cle.pub")
    commands.add_parser("authorize").add_argument("keys", nargs="+", metavar="nom=cle.pub")
    run = commands.add_parser("run")
    run.add_argument("--port", type=int, default=22222)
    args = parser.parse_args()
    if args.action != "run":
        provision(args.directory, args.keys, update=args.action == "authorize")
        return
    if not 1 <= args.port <= 65535:
        parser.error("Le port doit être compris entre 1 et 65535.")
    from tools.arm64 import DISK1, QEMU_OPTIONS, build, qemu_rng_options, rust_tools
    config = private_config(args.directory)
    qemu = shutil.which("qemu-system-aarch64")
    if not qemu:
        parser.error("QEMU ARM64 introuvable.")
    data_disk = ensure_data_disk(args.directory).resolve()
    elf = build("release", "server", rust_tools(), extra=("ssh-admin",))[0]
    options = [o.replace("user,id=net0", f"user,id=net0,hostfwd=tcp:127.0.0.1:{args.port}-:22") for o in QEMU_OPTIONS]
    disk_option = options.index(f"file={DISK1},if=none,id=hd1,format=raw,snapshot=on")
    disk_path = str(data_disk).replace(",", ",,")
    mode = "cache=writeback"
    if os.environ.get(vm_guard.MODE_ENV) == "exclusive":
        mode = "snapshot=on"
        print("Mode exclusif : les écritures de cette session sont temporaires.", file=sys.stderr)
    options[disk_option] = f"file={disk_path},if=none,id=hd1,format=raw,{mode}"
    cmd = vm_guard.command(qemu, [*options, *qemu_rng_options(), *firmware_options(config), "-kernel", str(elf)])
    os.execv(cmd[0], cmd)


if __name__ == "__main__":
    main()
