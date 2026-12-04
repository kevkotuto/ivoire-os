"""Reference benchmark harness: boots the server-mode guest under QEMU, runs the `bench_*` programs through the remote shell
(port 2222), repeats every measurement R times and writes `results/bench/<date>-<git>-<profile>.json`.

Protocol and caveats: docs/research/2026-10-07-banc-de-reference.md. In short: single processor, QEMU `virt`, TCG (software
emulation, so NOT hardware performance), 100 Hz guest clock, no comparison with any other system.

    python3 -m tools.bench [--profile release|debug] [--repeat 5] [--ticks 300] [--only name,...] [--out DIR]
"""
import argparse
import datetime
import json
import platform
import re
import shutil
import socket
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

from tools import vm_guard
from tools.arm64 import QEMU_OPTIONS, ROOT, build, git_state, output, rust_tools
from tests.server_harness import SERVER_READY, SERVICES, free_port
from tests.test_server_shell import Shell

TICK_HZ = 100
SPAWN_BATCH = 150  # `true;` x 150 + the mark = 770 bytes, under the shell's 1024-byte line limit

# name -> (what the iterations are, command line(s)); "spawn" is special (see run_spawn)
BENCHES = {
    "syscall_getpid": ("calls", "bench_syscall {t}"),
    "yield_alone": ("yields", "bench_yield alone {t}"),
    "yield_pair": ("yields", "bench_yield peer | bench_yield pair {t}"),
    "pipe_one_process": ("bytes", "bench_pipe self {t}"),
    "pipe_two_processes": ("bytes", "bench_pipe writer | bench_pipe reader {t}"),
    "file_write_256": ("bytes", None),
    "file_read_256": ("bytes", None),
    "mem_write": ("bytes", "bench_mem write {t}"),
    "mem_read": ("bytes", "bench_mem read {t}"),
    "spawn_wait_via_shell": ("spawns", None),
}


class BenchGuest:
    """The server guest, built in the requested kernel profile (tests.server_harness.Guest always builds `debug`)."""

    def __init__(self, profile, timeout=180):
        self.profile = profile
        self.timeout = timeout
        self.ports = {name: free_port() for name in SERVICES}
        self.log = []
        self.process = None
        self.qemu = shutil.which("qemu-system-aarch64")
        self.options = None

    def start(self):
        image, _, _ = build(self.profile, "server", rust_tools(), extra=("lab-shell-insecure",))
        forwards = "".join(f",hostfwd=tcp:127.0.0.1:{self.ports[name]}-:{guest}" for name, guest in SERVICES.items())
        self.options = [o.replace("user,id=net0", "user,id=net0" + forwards) for o in QEMU_OPTIONS]
        self.process = subprocess.Popen(vm_guard.command(self.qemu, [*self.options, "-kernel", str(image)]), stdout=subprocess.PIPE,
                                        stderr=subprocess.STDOUT, text=True)
        events = {m: threading.Event() for m in SERVER_READY}

        def pump():
            for line in self.process.stdout:
                self.log.append(line)
                for marker, event in events.items():
                    if marker in line:
                        event.set()

        threading.Thread(target=pump, daemon=True).start()
        for marker, event in events.items():
            if not event.wait(self.timeout):
                self.close()
                raise RuntimeError(f"the guest never said {marker!r}:\n" + "".join(self.log[-25:]))

    def close(self):
        if self.process and self.process.poll() is None:
            self.process.kill()
        if self.process:
            self.process.wait(timeout=10)

    def alive(self):
        return self.process.poll() is None and "PANIC" not in "".join(self.log)


def open_shell(guest, window):
    shell = Shell(guest.ports["shell"])
    shell.connection.settimeout(window / TICK_HZ + 120)
    shell.read_until(b"Type help.\n")
    shell.read_until(b"$ ")
    return shell


def json_lines(text):
    found = []
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("{"):
            try:
                found.append(json.loads(line))
            except ValueError:
                pass
    return found


def result_of(text, name):
    for item in json_lines(text):
        if item.get("bench") == name:
            return item
    raise RuntimeError(f"no result for {name} in the output: {text!r}")


def run_batches(shell, line, expect, window):
    """Runs `line` (which prints one result JSON per program in `expect`) until the passes add up to `window` ticks."""
    ticks = iterations = 0
    while ticks < window:
        found = [r for r in json_lines(shell.command(line)) if r.get("bench") == expect]
        if not found:
            raise RuntimeError(f"no {expect} result for: {line}")
        ticks += sum(r["ticks"] for r in found)
        iterations += sum(r["iterations"] for r in found)
    return {"bench": expect, "iterations": iterations, "ticks": ticks, "unit": found[0]["unit"]}


def run_spawn(shell, window):
    """Two stopwatch programs around SPAWN_BATCH `true`: the difference of their ticks, summed over batches."""
    line = ";".join(["bench_spawn"] + ["true"] * SPAWN_BATCH + ["bench_spawn"])
    ticks = batches = 0
    while ticks < window:
        stamps = [r["tick"] for r in json_lines(shell.command(line)) if "tick" in r]
        if len(stamps) != 2 or stamps[1] < stamps[0]:
            raise RuntimeError(f"spawn batch failed: {stamps}")
        ticks += stamps[1] - stamps[0]
        batches += 1
    return {"bench": "spawn_wait_via_shell", "iterations": batches * (SPAWN_BATCH + 1), "ticks": ticks, "unit": "spawns"}


def run_file(shell, name, window):
    """One MiB per program run (no rewind is possible), 24 runs per line (line limit 1024 bytes)."""
    if name == "file_write_256":
        line = ";".join(["bench_file write > /tmp/bench_file"] * 24)
        result = run_batches(shell, line, "file_write_256_pass", window)
    else:
        shell.command("bench_file write > /tmp/bench_file")  # the file to read (not measured)
        line = ";".join(["bench_file read < /tmp/bench_file"] * 24)
        result = run_batches(shell, line, "file_read_256_pass", window)
    shell.command("rm /tmp/bench_file")
    return result


def rate(run):
    """Iterations per second of guest time (the guest clock ticks at 100 Hz)."""
    return run["iterations"] * TICK_HZ / run["ticks"]


def summarize(runs):
    rates = [rate(r) for r in runs]
    median = statistics.median(rates)
    spread = statistics.median([abs(x - median) for x in rates])
    return {"rate_per_second": {"median": median, "min": min(rates), "max": max(rates), "mad": spread,
                                "stdev": statistics.pstdev(rates), "relative_mad": spread / median if median else None,
                                "runs": len(rates)},
            "seconds_per_iteration_median": 1 / median if median else None}


def host_info():
    cpu = None
    if platform.system() == "Darwin":
        try:
            cpu = output(["sysctl", "-n", "machdep.cpu.brand_string"])
        except (subprocess.CalledProcessError, FileNotFoundError):
            pass
    else:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
    return {"cpu": cpu, "system": platform.system(), "release": platform.release(), "machine": platform.machine(),
            "python": platform.python_version()}


def qemu_info(guest):
    version = output([guest.qemu, "--version"]).splitlines()[0]
    options = vm_guard.machine_options(guest.options)
    pick = lambda flag: options[options.index(flag) + 1]
    return {"version": version, "accel": pick("-accel"), "cpu": pick("-cpu"), "smp": pick("-smp"), "memory": pick("-m"),
            "machine": pick("-machine"), "options": [str(o) for o in options]}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--profile", choices=("release", "debug"), default="release", help="kernel profile")
    parser.add_argument("--repeat", type=int, default=5, help="repetitions per measurement (at least 5)")
    parser.add_argument("--ticks", type=int, default=300, help="measurement window in guest ticks (100 Hz)")
    parser.add_argument("--only", default="", help="comma-separated benchmark names")
    parser.add_argument("--out", default=str(ROOT / "results/bench"))
    parser.add_argument("--allow-few-runs", action="store_true", help="permit --repeat below 5 (smoke tests only)")
    args = parser.parse_args(argv)
    if args.repeat < 5 and not args.allow_few_runs:
        parser.error("--repeat must be at least 5 for a result that is meant to be kept")
    names = [n for n in args.only.split(",") if n] or list(BENCHES)
    unknown = [n for n in names if n not in BENCHES]
    if unknown:
        parser.error(f"unknown benchmarks: {unknown}")
    state = git_state()
    guest = BenchGuest(args.profile)
    started = time.time()
    guest.start()
    report = {"format_version": 1, "date": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
              "git": {"revision": state["revision"], "dirty": state["dirty"]}, "host": host_info(), "qemu": qemu_info(guest),
              "profiles": {"kernel": args.profile, "user_programs": "release (tools/build_user.py always builds --release, opt-level s)"},
              "protocol": {"repeat": args.repeat, "window_ticks": args.ticks, "tick_hz": TICK_HZ, "statistic": "median of per-run rates; mad = median absolute deviation",
                           "document": "docs/research/2026-10-07-banc-de-reference.md"},
              "benchmarks": {}}
    try:
        for name in names:
            unit, template = BENCHES[name]
            runs = []
            for index in range(args.repeat):
                shell = open_shell(guest, args.ticks)
                wall = time.time()
                try:
                    if name == "spawn_wait_via_shell":
                        run = run_spawn(shell, args.ticks)
                    elif name.startswith("file_"):
                        run = run_file(shell, name, args.ticks)
                    else:
                        run = result_of(shell.command(template.format(t=args.ticks)), name)
                    run["host_wall_seconds"] = round(time.time() - wall, 3)  # sanity check of the guest clock (includes the host/TCP overhead)
                finally:
                    shell.close()
                if not guest.alive():
                    raise RuntimeError("the guest died:\n" + "".join(guest.log[-20:]))
                runs.append(run)
                print(f"{name:22} run {index + 1}/{args.repeat}: {rate(run):14,.0f} {unit}/s", flush=True)
            report["benchmarks"][name] = {"unit": unit, "runs": runs, **summarize(runs)}
        report["wall_seconds"] = round(time.time() - started, 1)
    finally:
        guest.close()
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    stamp = datetime.date.today().isoformat()
    short = state["revision"][:7] + ("-dirty" if state["dirty"] else "")
    destination = out / f"{stamp}-{short}-{args.profile}.json"
    destination.write_text(json.dumps(report, indent=2) + "\n")
    print(f"written {destination}")
    for name, entry in report["benchmarks"].items():
        s = entry["rate_per_second"]
        print(f"{name:22} median {s['median']:14,.0f} {entry['unit']}/s  (min {s['min']:,.0f}, max {s['max']:,.0f}, relative MAD {s['relative_mad']:.1%})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
