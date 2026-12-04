"""Local host checks (syntax and pure page-table tests). Explicitly NOT a guest build or boot test."""
import json
from pathlib import Path
import platform
import subprocess

from .arm64 import ROOT, git_state, output
from .arm64_console import SCENARIOS


def main():
    directory = ROOT / "build/arm64/local-checks"
    directory.mkdir(parents=True, exist_ok=True)
    result = {"kind": "host-syntax-and-pagetable-unit-tests-only", "guest_boot_tested": False,
              "git": git_state(), "python": platform.python_version(), "checks": []}
    try:
        version = output(["rustup", "run", "stable", "rustc", "--version"])
        if not version.startswith("rustc 1.95.0 ") or platform.machine() != "arm64":
            raise ValueError("local checks require this Mac ARM64 and Rust 1.95.0 stable alias")
        result["rust"] = version
        result["clang"] = output(["clang", "--version"])
        sysroot = Path(output(["rustup", "run", "stable", "rustc", "--print", "sysroot"]))
        linker = sysroot / "lib/rustlib/aarch64-apple-darwin/bin/rust-lld"
        source = ROOT / "kernel/src/arch/aarch64"
        def run(name, command):
            process = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
            (directory / f"{name}.log").write_text(process.stdout + process.stderr)
            if process.returncode:
                raise ValueError(f"local check failed: {name}")
            result["checks"].append(name)
        for profile in ("debug", "release"):
            for scenario in SCENARIOS:
                command = ["cargo", "+stable", "check", "--offline", "--locked", "--manifest-path",
                           str(ROOT / "kernel/Cargo.toml"), "--target", "aarch64-apple-darwin"]
                if profile == "release":
                    command += ["--release"]
                if scenario != "normal":
                    command += ["--features", scenario]
                run(f"host-rust-{profile}-{scenario}", command)
        for name, poison, skip_clear in (("normal", 0, 0), ("poison-bss", 1, 0), ("missing-bss-clear", 1, 1)):
            assembly = (source / "boot.S").read_text().replace("{poison}", str(poison)).replace("{skip_clear}", str(skip_clear))
            path = directory / f"{name}.S"
            path.write_text(assembly)
            run(f"assembly-{name}", ["clang", "--target=aarch64-none-elf", "-c", str(path), "-o", str(directory / f"{name}.o")])
        for name, path in (("vectors", source / "vectors.S"), ("trap", source / "trap.S"), ("faults", source / "faults.S")):
            run(f"assembly-{name}", ["clang", "--target=aarch64-none-elf", "-c", str(path), "-o", str(directory / f"{name}.o")])
        # The page-table module is pure core code: build and run its unit tests on the host.
        run("pagetable-host-tests-build", ["rustup", "run", "stable", "rustc", "--edition", "2024", "--test",
                                            str(source / "pagetable.rs"), "-o", str(directory / "pagetable-tests")])
        run("pagetable-host-tests", [str(directory / "pagetable-tests")])
        for module in ("fdt", "pmm", "heap", "slots", "sched_core", "asid", "elf", "caps", "usercopy", "sysabi", "procs", "pipes", "tmpfs", "virtq"):
            run(f"{module}-host-tests-build", ["rustup", "run", "stable", "rustc", "--edition", "2024", "--test",
                                                str(ROOT / f"kernel/src/{module}.rs"), "-o", str(directory / f"{module}-tests")])
            run(f"{module}-host-tests", [str(directory / f"{module}-tests")])
        result["status"] = "passed"
        print(f"{len(result['checks'])} local host checks passed (the guest link and boot are covered by tools.arm64).")
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        result.update(status="failed", error=str(error))
        raise
    finally:
        (directory / "manifest.json").write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
