"""Build JerryScript as a static, capability-limited ivOS AArch64 user program."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

from tools.arm64 import ROOT, TARGET, rust_tools
from tools.build_user import check_elf

HERE = Path(__file__).resolve().parent
SOURCE = ROOT / "third_party/jerryscript/jerryscript-3.0.0.tar.gz"
SHA256 = "4d586d922ba575d95482693a45169ebe6cb539c4b5a0d256a6651a39e47bf0fc"
OUTPUT = ROOT / "build/js-port"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def build(out=OUTPUT):
    """Verify the original release, compile freestanding C and link with libivoire."""
    out = Path(out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    if digest(SOURCE) != SHA256:
        raise ValueError("JerryScript source hash mismatch")
    rust = rust_tools()
    clang = subprocess.check_output(["clang", "--version"], text=True).splitlines()[0]
    inputs = [*HERE.glob("*.*"), *(HERE / "include").glob("*.h"),
              *(ROOT / "user/src").glob("*.rs"), ROOT / "user/link.ld",
              ROOT / "user/Cargo.toml", ROOT / "user/Cargo.lock"]
    manifest = {"sha256_source": SHA256, "rustc": rust["version"], "clang": clang,
                "inputs": {str(f.relative_to(ROOT)): digest(f) for f in sorted(inputs)}}
    binary, stamp = out / "js", out / "manifest.json"
    if binary.is_file() and stamp.is_file():
        if json.loads(stamp.read_text()) == {**manifest, "elf": digest(binary)}:
            check_elf(binary.read_bytes())
            return binary
    with tempfile.TemporaryDirectory(dir=out) as temp:
        tmp = Path(temp)
        with tarfile.open(SOURCE) as archive:
            archive.extractall(tmp, filter="data")
        source = tmp / "jerryscript-3.0.0"
        subprocess.run([sys.executable, "tools/amalgam.py", "--jerry-core", "--jerry-math"],
                       cwd=source, check=True)
        amalgam = source / "amalgam"
        # Same ABI as libivoire. FP and SIMD trap at EL0 on this kernel.
        cc = ["clang", "--target=aarch64-none-elf", "-ffreestanding", "-mgeneral-regs-only",
              "-mabi=aapcs-soft", "-Oz", "-fno-stack-protector", "-ffunction-sections",
              "-fdata-sections", "-fno-unwind-tables", "-DJERRY_STACK_LIMIT=32",
              "-DJERRY_VM_HALT=1", "-DJERRY_MODULE_SYSTEM=0", "-DJERRY_DEBUGGER=0",
              "-DNDEBUG", "-I", HERE / "include", "-I", amalgam, "-c"]
        objects = []
        for unit in (HERE / "engine.c", HERE / "jump.S", amalgam / "jerryscript.c",
                     amalgam / "jerryscript-math.c"):
            obj = tmp / (unit.stem + ".o")
            subprocess.run([*cc, unit, "-o", obj], check=True)
            objects.append(f"-Clink-arg={obj}")
        subprocess.run(["cargo", "+" + rust["toolchain"], "build", "--offline", "--locked",
                        "--target-dir", out / "cargo", "--target", TARGET,
                        "--manifest-path", "user/Cargo.toml", "--lib", "--release"],
                       check=True, cwd=ROOT)
        lib = out / "cargo" / TARGET / "release"
        guest = tmp / "js"
        subprocess.run([rust["compiler"], "--edition", "2024", "--target", TARGET,
                        "--extern", f"libivoire={lib / 'liblibivoire.rlib'}",
                        f"-Ldependency={lib / 'deps'}", "-Cpanic=abort", "-Copt-level=z",
                        "-Cstrip=symbols", f"-Clinker={rust['linker']}",
                        "-Clink-arg=-Tuser/link.ld", "-Clink-arg=-zmax-page-size=4096",
                        "-Clink-arg=-znoseparate-code", *objects, "tools/ivjs/entry.rs",
                        "-o", guest], check=True, cwd=ROOT)
        check_elf(guest.read_bytes())
        manifest["elf"] = digest(guest)
        (tmp / stamp.name).write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
        guest.replace(binary)
        (tmp / stamp.name).replace(stamp)
    return binary


if __name__ == "__main__":
    print(build())
