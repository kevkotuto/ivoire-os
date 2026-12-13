"""Build and verify the original guest. Missing tools are failures, never skips."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile

from tools import vm_guard
from .arm64_console import CaptureError, SCENARIOS, capture, validate_transcript
from .arm64_elf import ELF

ROOT = Path(__file__).resolve().parents[1]
TARGET = "aarch64-unknown-none-softfloat"
# The guest always gets one virtio-blk disk: 1 MiB (2048 sectors) of a known pattern, opened in snapshot mode so that what the
# guest writes never reaches the file (every run starts from the same bytes). Sector `s`, byte `j` holds `(s * 131 + j * 7) & 0xff`.
DISK = ROOT / "build/disk0.img"
DISK_SECTORS = 2048


def ensure_disk():
    if DISK.exists() and DISK.stat().st_size == DISK_SECTORS * 512:
        return
    DISK.parent.mkdir(parents=True, exist_ok=True)
    DISK.write_bytes(b"".join(bytes((s * 131 + j * 7) & 0xff for j in range(512)) for s in range(DISK_SECTORS)))


# The second disk holds the file system image (`tmpfs::persist`): 8 MiB, all zero (no valid superblock: a fresh disk), snapshot mode too.
DISK1 = ROOT / "build/disk1.img"
DISK1_BYTES = 8 << 20


def ensure_disk1():
    if not DISK1.exists() or DISK1.stat().st_size != DISK1_BYTES:
        DISK1.parent.mkdir(parents=True, exist_ok=True)
        DISK1.write_bytes(bytes(DISK1_BYTES))


ensure_disk()
ensure_disk1()
QEMU_OPTIONS = ["-machine", "virt-11.1,secure=off,virtualization=off,gic-version=2,dtb-randomness=off",
                "-accel", "tcg,thread=single", "-cpu", "cortex-a53", "-smp", "1", "-m", "128M",
                "-nodefaults", "-display", "none", "-monitor", "none", "-chardev", "stdio,id=uart0,signal=off",
                "-serial", "chardev:uart0", "-netdev", "user,id=net0", "-device", "virtio-net-device,netdev=net0", "-no-reboot",
                # QEMU's direct ELF boot supplies no DTB by itself: with -dtb it loads (and completes) the blob at the
                # start of RAM. The fixture was produced by `-machine virt-11.1 ... dumpdtb` and packed with dtc.
                "-dtb", str(ROOT / "tests/fixtures/virt-11.1.dtb"),
                "-global", "virtio-mmio.force-legacy=false",
                "-drive", f"file={DISK},if=none,id=hd0,format=raw,snapshot=on", "-device", "virtio-blk-device,drive=hd0",
                "-drive", f"file={DISK1},if=none,id=hd1,format=raw,snapshot=on", "-device", "virtio-blk-device,drive=hd1"]


RNG_MAX_BYTES_PER_SECOND = 16 * 1024


def qemu_rng_options(max_bytes=RNG_MAX_BYTES_PER_SECOND):
    """Opt in to the trusted host CSPRNG, with a per-VM quota."""
    return ["-object", "rng-random,id=entropy,filename=/dev/urandom",
            "-device", f"virtio-rng-device,rng=entropy,max-bytes={max_bytes},period=1000"]


def output(command):
    return subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip()


def rust_tools():
    # A local stable alias is usable only if it resolves to the exact pinned release.
    installed = output(["rustup", "toolchain", "list"])
    toolchain = "1.95.0" if "1.95.0-" in installed else "stable"
    version = output(["rustup", "run", toolchain, "rustc", "--version"])
    if not version.startswith("rustc 1.95.0 "):
        raise ValueError("Rust 1.95.0 required; install the pinned kernel/rust-toolchain.toml toolchain")
    sysroot = Path(output(["rustup", "run", toolchain, "rustc", "--print", "sysroot"]))
    host = output(["rustup", "run", toolchain, "rustc", "-vV"]).split("host: ")[1].splitlines()[0]
    linker = sysroot / "lib/rustlib" / host / "bin/rust-lld"
    if not linker.is_file():
        raise ValueError("rust-lld missing from pinned toolchain")
    libdir = sysroot / "lib/rustlib" / TARGET / "lib"
    if not list(libdir.glob("libcore-*.rlib")):
        raise ValueError(f"Rust guest target missing; run: rustup target add {TARGET} --toolchain {toolchain}")
    return {"toolchain": toolchain, "version": version, "host": host,
            "linker": str(linker), "compiler": output(["rustup", "which", "--toolchain", toolchain, "rustc"])}


def publish_image(source, destination, scenario=None):
    # Stage on the destination filesystem, so readers always see a complete ELF.
    with tempfile.TemporaryDirectory(prefix=".elf-", dir=destination.parent) as temp:
        staged = Path(temp) / destination.name
        shutil.copyfile(source, staged)
        symbols = ELF(staged).inspect(scenario) if scenario is not None else None
        staged.replace(destination)
    return symbols


def build(profile, scenario, tools, extra=()):
    flags = ["-Crelocation-model=static", f"-Clinker={tools['linker']}",
             f"-Clink-arg=-T{ROOT / 'kernel/linker.ld'}", "-Clink-arg=--no-undefined",
             "-Clink-arg=-zmax-page-size=4096"]
    command = ["cargo", f"+{tools['toolchain']}", "build", "--offline", "--locked",
               "--manifest-path", str(ROOT / "kernel/Cargo.toml"), "--target", TARGET]
    if profile == "release":
        command += ["--release"]
    features = ([] if scenario == "normal" else [scenario]) + list(extra)
    if features:
        command += ["--no-default-features", "--features", ",".join(features)]
    from .build_user import USER_BUILD_FEATURES, build as build_user, profile_suffix
    user_features = USER_BUILD_FEATURES.intersection(features)
    if "desktop-session" in features:
        user_features.add("desktop-web")
    suffix = profile_suffix(user_features)
    cargo_dir = ROOT / "build" / f"cargo{suffix}"
    environment = os.environ.copy()
    # Keep the desktop image, embedded applications and DHCP/DNS stack inside
    # the page-protected boot window. Other profiles retain their tuning.
    if profile == "release" and "desktop-session" in features:
        environment["CARGO_PROFILE_RELEASE_OPT_LEVEL"] = "s"
        environment["CARGO_PROFILE_RELEASE_LTO"] = "fat"
    environment["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    environment["CARGO_TARGET_DIR"] = str(cargo_dir)
    environment["CARGO_INCREMENTAL"] = "0"  # the incremental cache grew to 2 GB and a full disk breaks every build
    user_dir = ROOT / "build" / f"user{suffix}"
    environment["IVOIRE_USER_DIR"] = str(user_dir)
    directory = ROOT / "build/arm64" / profile / (scenario + "".join("+" + e for e in extra))
    directory.mkdir(parents=True, exist_ok=True)
    source = cargo_dir / TARGET / ("debug" if profile == "debug" else "release") / "ivoire-kernel"
    image = directory / "kernel.elf"
    cargo_dir.mkdir(parents=True, exist_ok=True)
    # Profiles sharing this suffix embed the same user program directory and
    # reuse Cargo's unqualified ivoire-kernel filename after Cargo unlocks it.
    with (cargo_dir / ".ivoire-build.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        build_user(user_dir, tools, features=user_features)
        if "desktop-web" in user_features:
            from .ivjs.build import build as build_js
            environment["IVOIRE_JS_ELF"] = str(build_js())
        result = subprocess.run(command, cwd=ROOT, env=environment, text=True, capture_output=True)
        (directory / "build.log").write_text(result.stdout + result.stderr)
        if result.returncode:
            raise ValueError(f"guest link/build failed: {directory / 'build.log'}")
        symbols = publish_image(source, image, scenario)
        if scenario == "normal" and not extra:
            publish_image(image, ROOT / "build/arm64/kernel.elf")
    return image, symbols, flags


def qemu_version_ok(version):
    return version.splitlines()[0].split(" (")[0].strip() == "QEMU emulator version 11.1.2"


def git_state():
    return {"revision": output(["git", "rev-parse", "HEAD"]),
            "dirty": bool(output(["git", "status", "--porcelain"]))}


def matrix(destination, qemu, shard=None):
    destination.mkdir(parents=True, exist_ok=True)
    manifest = {"format_version": 1, "status": "incomplete", "python": platform.python_version(),
                "system": platform.system(), "architecture": platform.machine(), "git": git_state(),
                "qemu_options": vm_guard.machine_options(QEMU_OPTIONS), "runs": []}
    try:
        manifest["rust"] = rust_tools()  # Early link preflight: build normal before other variants.
        for profile in ("debug", "release"):
            image, symbols, flags = build(profile, "normal", manifest["rust"])
            manifest.setdefault("preflight", []).append({"profile": profile, "flags": flags,
                                                         "sha256": hashlib.sha256(image.read_bytes()).hexdigest()})
        if not qemu:
            raise ValueError("qemu-system-aarch64 missing; QEMU 11.1.2 is required")
        version = output([qemu, "--version"])
        if not qemu_version_ok(version):
            raise ValueError("QEMU version must be exactly 11.1.2")
        manifest["qemu"] = {"path": qemu, "version": version}
        machine_help = output([qemu, "-machine", "help"])
        (destination / "qemu-machines.txt").write_text(machine_help + "\n")
        if not any(line.split()[:1] == ["virt-11.1"] for line in machine_help.splitlines()):
            raise ValueError("QEMU virt-11.1 machine missing")
        index = -1
        for profile in ("debug", "release"):
            for scenario in SCENARIOS:
                index += 1
                if shard and index % shard[1] != shard[0]:
                    continue  # another shard (separate container) runs this one
                image, symbols, flags = build(profile, scenario, manifest["rust"])
                for repetition in range(3 if scenario == "normal" else 1):
                    name = f"{profile}-{scenario}-{repetition}"
                    command = vm_guard.command(qemu, [*QEMU_OPTIONS, "-kernel", str(image)])
                    record = {"name": name, "profile": profile, "scenario": scenario, "command": command,
                              "flags": flags, "symbols": symbols,
                              "sha256": hashlib.sha256(image.read_bytes()).hexdigest(), "status": "failed"}
                    manifest["runs"].append(record)
                    try:
                        result = capture(command)
                    except CaptureError as error:
                        result = error.result
                        record["error"] = str(error)
                    for stream in ("stdout", "stderr"):
                        (destination / f"{name}.{stream}").write_bytes(result[stream])
                    record.update({key: result[key] for key in ("returncode", "host_stopped")})
                    if "error" in record:
                        raise ValueError(record["error"])
                    record["observations"] = validate_transcript(result["stdout"], scenario, symbols)
                    record["status"] = "passed"
                    print(f"PASS {name}", flush=True)
        if not shard and len(manifest["runs"]) != 2 * (len(SCENARIOS) + 2):
            raise ValueError("incomplete scenario matrix")
        for profile in ("debug", "release"):
            repeats = [run["observations"] for run in manifest["runs"] if run["profile"] == profile and run["scenario"] == "normal"]
            if any(value != repeats[0] for value in repeats[1:]):
                raise ValueError("normal observations did not reproduce")
        manifest["status"] = "passed"
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        manifest["error"] = str(error)
        raise
    finally:
        (destination / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "results/arm64-reference")
    parser.add_argument("--qemu", default=shutil.which("qemu-system-aarch64"))
    parser.add_argument("--shard", help="i/n: run only every n-th (profile, scenario) pair, starting at i")
    args = parser.parse_args()
    try:
        matrix(args.output, args.qemu, tuple(map(int, args.shard.split("/"))) if args.shard else None)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(f"ARM64 verification failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
