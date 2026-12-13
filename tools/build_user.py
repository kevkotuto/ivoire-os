"""Build the user-space test programs reproducibly and verify the ELF files (W^X, static, no dynamic/TLS headers).

Output: `<out>/<name>.elf`, `manifest.json` (sha256) and `app-versions.tsv` for the guest.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import sys

from .arm64 import ROOT, TARGET, rust_tools

# Inventaire historique utilisé par les outils hôte. Le build interroge Cargo
# pour inclure également ses cibles explicites et les binaires en sous-dossiers.
LAB_SHELL_FEATURE = "lab-shell-insecure"
RNG_TEST_FEATURE = "test-rng"
SSH_ADMIN_FEATURE = "ssh-admin"
USER_BUILD_FEATURES = {LAB_SHELL_FEATURE, RNG_TEST_FEATURE, SSH_ADMIN_FEATURE, "desktop-web"}
LAB_SHELL_PROGRAMS = {"sh", "shd"}
SSH_PROGRAMS = {"sshd", "ssh_session"}
PROGRAMS = sorted(path.stem for path in (ROOT / "user/src/bin").glob("*.rs")
                  if path.stem not in (LAB_SHELL_PROGRAMS | SSH_PROGRAMS | {"rng_probe", "ivweb"}))
PT_LOAD, PT_NOTE, PT_GNU_STACK = 1, 4, 0x6474e551
PF_X, PF_W, PF_R = 1, 2, 4
VERSION_CATALOG = "app-versions.tsv"
VERSION_HEADER = "nom\tid\tversion\tabi\tarchitecture\tsha256"


def check_elf(data):
    """Return the list of (vaddr, memsz, flags) PT_LOAD segments, or raise ValueError."""
    if data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        raise ValueError("not a 64-bit little-endian ELF")
    etype, machine = struct.unpack_from("<HH", data, 16)
    if etype != 2 or machine != 183:
        raise ValueError("expected ET_EXEC for AArch64")
    entry, phoff = struct.unpack_from("<QQ", data, 24)
    phentsize, phnum = struct.unpack_from("<HH", data, 54)
    loads = []
    for index in range(phnum):
        p_type, flags, offset, vaddr, _, filesz, memsz, _ = struct.unpack_from("<IIQQQQQQ", data, phoff + index * phentsize)
        if p_type == PT_LOAD:
            if flags & PF_W and flags & PF_X:
                raise ValueError("writable and executable segment")
            loads.append((vaddr, memsz, flags))
        elif p_type == PT_GNU_STACK:
            if flags & PF_X:
                raise ValueError("executable stack")
        elif p_type != PT_NOTE:
            raise ValueError(f"unsupported program header type {p_type:#x}")
    if not loads or not any(v <= entry < v + m and f & PF_X for v, m, f in loads):
        raise ValueError("entry point outside an executable segment")
    return loads


def app_versions(manifest, version, programs, sysabi, *, lab_shell=False, ssh_admin=False):
    """Rattache les empreintes de tous les binaires à leur version, ABI et ID."""
    table = re.search(r"(?ms)^static TABLE\s*:\s*\[&\[u8\];\s*(\d+)\s*\]\s*=\s*\[(.*?)^\];", programs)
    abi = re.search(r"(?m)^pub const ABI_VERSION\s*:\s*u64\s*=\s*(\d+)\s*;", sysabi)
    if table is None or abi is None:
        raise ValueError("registre des programmes ou version de l’ABI introuvable")
    entries = re.findall(r'\b(program|lab_program|ssh_program)!\s*\(\s*"([^"]+)"\s*\)', table[2])
    names = [name for _, name in entries]
    if len(names) != int(table[1]) or len(set(names)) != len(names):
        raise ValueError("le registre des programmes contient des entrées invalides")
    expected = {name for kind, name in entries if kind == "program" or (kind == "lab_program" and lab_shell) or (kind == "ssh_program" and ssh_admin)}
    missing = expected - manifest.keys()
    if missing:
        raise ValueError(f"binaires du registre absents du build : {', '.join(sorted(missing))}")
    ids = {name: str(index) for index, name in enumerate(names)}
    architecture = TARGET.split("-", 1)[0]
    rows = [
        "\t".join((name, ids.get(name, "-"), version, abi[1], architecture, manifest[name]))
        for name in sorted(manifest)
    ]
    return "\n".join((VERSION_HEADER, *rows)) + "\n"


def profile_suffix(features):
    return "".join(f"+{feature}" for feature in sorted(features))


def build(out, tools=None, *, features=()):
    features = set(features) & USER_BUILD_FEATURES
    ssh_admin = SSH_ADMIN_FEATURE in features
    if ssh_admin and LAB_SHELL_FEATURE in features:
        raise ValueError("ssh-admin et lab-shell-insecure sont incompatibles")
    tools = tools or rust_tools()
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    flags = ["-Crelocation-model=static", f"-Clinker={tools['linker']}", f"-Clink-arg=-T{ROOT / 'user/link.ld'}",
             "-Clink-arg=--no-undefined", "-Clink-arg=-zmax-page-size=4096", "-Clink-arg=--build-id=none",
             "-Clink-arg=-znoseparate-code", "-Cpanic=abort", f"--remap-path-prefix={ROOT}=/ivoire",
             f"--remap-path-prefix={Path.home()}=/home", "-Cforce-frame-pointers=no", "-Cstrip=symbols"]
    if ssh_admin:
        flags += ["--cfg", 'getrandom_backend="custom"']
    environment = os.environ.copy()
    environment["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    suffix = profile_suffix(features)
    target_dir = ROOT / "build" / f"cargo-user{suffix}"
    cargo_target = ROOT / environment.setdefault("CARGO_TARGET_DIR", str(target_dir))
    cargo = ["cargo", f"+{tools['toolchain']}"]
    options = ["--offline", "--locked", "--manifest-path", str(ROOT / "user/Cargo.toml")]
    metadata = subprocess.check_output(
        [*cargo, "metadata", *options, "--no-deps", "--format-version", "1"], cwd=ROOT, text=True,
    )
    package, = json.loads(metadata)["packages"]
    binaries = [target for target in package["targets"] if "bin" in target["kind"]]
    programs = sorted(target["name"] for target in binaries
                      if features.issuperset(target.get("required-features", ())))
    command = [*cargo, "build", *options, "--release", "--target", TARGET, "--bins"]
    if features:
        command += ["--features", ",".join(sorted(features))]
    result = subprocess.run(command, cwd=ROOT, env=environment, text=True, capture_output=True)
    (out / "build.log").write_text(result.stdout + result.stderr)
    if result.returncode:
        raise ValueError(f"user build failed: {out / 'build.log'}")
    for name in {target["name"] for target in binaries}.difference(programs):
        (out / f"{name}.elf").unlink(missing_ok=True)
    manifest = {}
    for name in programs:
        source = cargo_target / TARGET / "release" / name
        data = source.read_bytes()
        check_elf(data)
        (out / f"{name}.elf").write_bytes(data)
        manifest[name] = hashlib.sha256(data).hexdigest()
    (out / "manifest.json").write_text(json.dumps(manifest, indent=1, sort_keys=True) + "\n")
    catalog = app_versions(
        manifest, package["version"], (ROOT / "kernel/src/programs.rs").read_text(),
        (ROOT / "kernel/src/sysabi.rs").read_text(),
        lab_shell=LAB_SHELL_FEATURE in features, ssh_admin=ssh_admin,
    )
    (out / VERSION_CATALOG).write_text(catalog)
    return manifest


if __name__ == "__main__":
    print(json.dumps(build(sys.argv[1] if len(sys.argv) > 1 else ROOT / "build/user"), indent=1))
