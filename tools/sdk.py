"""Build an ivOS application or shared-library development artifact from C sources."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from .arm64 import ROOT, rust_tools
from .build_user import check_elf

SDK = ROOT / "sdk/c"


def build(kind, sources, output):
    linker = rust_tools()["linker"]
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        stage = Path(temp)
        objects = []
        inputs = [*sources, SDK / "runtime.S"] if kind == "app" else sources
        for index, source in enumerate(inputs):
            obj = stage / f"{index}.o"
            subprocess.run([os.environ.get("CC", "clang"), "--target=aarch64-none-elf",
                            "-ffreestanding", "-fno-stack-protector", "-fno-unwind-tables",
                            "-mgeneral-regs-only", "-Os", "-Wall", "-Wextra", "-I", SDK,
                            "-fPIC" if kind == "lib" else "-fno-pic", "-fvisibility=hidden",
                            "-c", source, "-o", obj], check=True)
            objects.append(obj)
        flags = (["-static", "-T", ROOT / "user/link.ld"] if kind == "app" else
                 ["-shared", "-Bsymbolic", "-T", SDK / "ivlib.ld", "-soname", output.name, "--version-script", SDK / "ivlib.map", "--no-undefined-version"])
        artifact = stage / "artifact"
        subprocess.run([linker, "-flavor", "gnu", *flags, "--no-undefined",
                        "-z", "max-page-size=4096", "--build-id=none", *objects,
                        "-o", artifact], check=True)
        if kind == "app":
            check_elf(artifact.read_bytes())
        elif artifact.stat().st_size > 64 * 1024:
            raise ValueError("ivlib v1 file exceeds 64 KiB")
        artifact.replace(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=["app", "lib"])
    parser.add_argument("sources", type=Path, nargs="+")
    parser.add_argument("-o", "--output", type=Path, help="default: first source name with .ivo or .ivlib")
    args = parser.parse_args()
    output = args.output or args.sources[0].with_suffix(".ivo" if args.kind == "app" else ".ivlib")
    build(args.kind, args.sources, output)


if __name__ == "__main__":
    main()
