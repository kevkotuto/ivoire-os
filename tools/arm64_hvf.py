"""Real-silicon profile: run the kernel under QEMU's HVF accelerator on the host CPU (`-cpu host`).

HVF emulates only GICv3, so the GICv2 interrupt phase is compiled out (`no-irq`) and the scenarios that need
interrupts are not run. Everything about memory protection, the higher-half transition, WXN, guards and the
frame allocator is exercised on real TLBs and caches. Expected values that depend on the CPU (PARange) are read
from the transcript rather than pinned. Results go to results/arm64-hvf/manifest.json.
"""
import json
import shutil
import sys
from pathlib import Path

from tools import vm_guard
from .arm64 import QEMU_OPTIONS, ROOT, build, git_state, rust_tools
from .arm64_console import CaptureError, IRQ_FAILURES, SCENARIOS, capture, validate_transcript

HVF_OPTIONS = [option for option in QEMU_OPTIONS]
# machine: GICv3 (the only one HVF provides), host CPU, hvf accelerator
HVF_OPTIONS[HVF_OPTIONS.index("-machine") + 1] = "virt-11.1,secure=off,virtualization=off,gic-version=3,dtb-randomness=off"
HVF_OPTIONS[HVF_OPTIONS.index("-accel") + 1] = "hvf"
HVF_OPTIONS[HVF_OPTIONS.index("-cpu") + 1] = "host"
SKIPPED = set(IRQ_FAILURES) | {"test-fiq"}


def main():
    qemu = shutil.which("qemu-system-aarch64")
    tools = rust_tools()
    results = []
    for profile in ("debug", "release"):
        for scenario in SCENARIOS:
            if scenario in SKIPPED:
                continue
            record = {"profile": profile, "scenario": scenario}
            try:
                image, symbols, _ = build(profile, scenario, tools, extra=("no-irq",))
                result = capture(vm_guard.command(qemu, [*HVF_OPTIONS, "-kernel", str(image)]))
                record["observations"] = validate_transcript(result["stdout"], scenario, symbols, profile="hvf")
                record["status"] = "passed"
            except (ValueError, CaptureError) as error:
                record.update(status="FAILED", error=str(error))
            print(f"{record['status']:>7}  {profile}-{scenario}" + (f": {record['error']}" if "error" in record else ""), flush=True)
            results.append({k: v for k, v in record.items() if k != "observations"})
    out = ROOT / "results/arm64-hvf"
    out.mkdir(parents=True, exist_ok=True)
    (out / "manifest.json").write_text(json.dumps({"git": git_state(), "runs": results}, indent=2) + "\n")
    return 0 if all(r["status"] == "passed" for r in results) else 1


if __name__ == "__main__":
    sys.exit(main())
