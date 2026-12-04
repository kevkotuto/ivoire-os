"""Reproducible host-only cache experiment; Python standard library only."""

import argparse
from contextlib import contextmanager
import csv
from dataclasses import asdict
import gc
import json
from pathlib import Path
import platform
import statistics
import subprocess
import time
import tracemalloc

from .policies import POLICIES, simulate, validate_capacity
from .workloads import CAPACITIES, REFERENCE_LENGTH, reference_traces

ROOT = Path(__file__).resolve().parents[2]


@contextmanager
def measurement_scope():
    enabled = gc.isenabled()
    gc.collect()
    gc.disable()
    try:
        yield
    finally:
        if enabled:
            gc.enable()


def measure(trace, capacity, policy, counts_only=False):
    result = simulate(trace, capacity, policy)  # Warm-up; state never reused.
    cpu_samples = []
    peak = None
    if not counts_only:
        for _ in range(3):
            with measurement_scope():
                start = time.process_time_ns()
                repeated = simulate(trace, capacity, policy)
                elapsed = time.process_time_ns() - start
            if repeated != result:
                raise AssertionError("non-deterministic simulation")
            cpu_samples.append(elapsed)
        with measurement_scope():
            tracemalloc.start()
            try:
                repeated = simulate(trace, capacity, policy)
                _, peak = tracemalloc.get_traced_memory()
            finally:
                tracemalloc.stop()
        if repeated != result:
            raise AssertionError("instrumentation changed simulation")
    return {
        **asdict(result), "miss_rate": result.miss_rate,
        "cpu_samples_ns": cpu_samples,
        "cpu_median_ns": statistics.median(cpu_samples) if cpu_samples else None,
        "python_peak_bytes": peak,
    }


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def verify_records(records, manifest=None):
    grouped = {}
    for record in records:
        key = (record["trace"], record["capacity"])
        if record["policy"] in grouped.setdefault(key, {}):
            raise AssertionError("duplicate result")
        grouped[key][record["policy"]] = record
        n = record["references"]
        require(record["hits"] + record["misses"] == n, "inconsistent counts")
        require(0 <= record["misses"] <= n, "invalid misses")
        require(record["miss_rate"] == (record["misses"] / n if n else 0.0), "invalid rate")
        require(record["max_resident_pages"] <= record["capacity"], "capacity exceeded")
        require(record["misses"] >= record["distinct_pages"], "cold-miss floor violated")
    for group in grouped.values():
        require(set(group) == set(POLICIES), "incomplete policies")
        require(all(group["min"]["misses"] <= value["misses"] for value in group.values()), "MIN dominance violated")
    for trace in {record["trace"] for record in records}:
        for policy in ("lru", "min"):
            ordered = sorted(
                (record for record in records if record["trace"] == trace and record["policy"] == policy),
                key=lambda record: record["capacity"],
            )
            require(all(a["misses"] >= b["misses"] for a, b in zip(ordered, ordered[1:])), "stack monotonicity violated")
    if manifest is not None:
        traces = {trace["name"]: trace for trace in manifest["traces"]}
        expected = {(name, capacity) for name in traces for capacity in manifest["capacities"]}
        require(set(grouped) == expected, "incomplete trace/capacity coverage")
        for record in records:
            trace = traces[record["trace"]]
            for key in ("workload", "seed", "references", "distinct_pages", "sha256"):
                require(record[key] == trace[key], f"manifest mismatch: {key}")


def git_state():
    def git(*args):
        return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip()
    try:
        return {"revision": git("rev-parse", "HEAD"), "dirty": bool(git("status", "--porcelain"))}
    except (OSError, subprocess.CalledProcessError):
        return {"revision": None, "dirty": None}


def study(length=REFERENCE_LENGTH, capacities=CAPACITIES, counts_only=False, progress=None):
    if not capacities or len(set(capacities)) != len(capacities):
        raise ValueError("capacities must be non-empty and distinct")
    for capacity in capacities:
        validate_capacity(capacity)
    traces = reference_traces(length)
    trace_manifest = [
        {"name": trace.name, "workload": trace.workload, "seed": trace.seed,
         "references": len(trace.pages), "distinct_pages": len(set(trace.pages)),
         "sha256": trace.fingerprint}
        for trace in traces
    ]
    if length == REFERENCE_LENGTH:
        expected = json.loads((Path(__file__).with_name("reference_manifest.json")).read_text())
        if expected["traces"] != trace_manifest:
            raise ValueError("reference fingerprints differ from the pinned manifest")
    manifest = {
        "format_version": 1, "generator_version": 1,
        "python": platform.python_version(), "system": platform.system(),
        "architecture": platform.machine(), "git": git_state(),
        "length": length, "capacities": list(capacities), "counts_only": counts_only,
        "trace_encoding": "UTF-8 decimal page IDs, one trailing newline per ID",
        "timing": "one warm-up, three process_time_ns passes; separate tracemalloc pass",
        "traces": trace_manifest,
    }
    records = []
    for trace, info in zip(traces, trace_manifest):
        for capacity in capacities:
            for policy in POLICIES:
                records.append({
                    "trace": trace.name, "workload": trace.workload, "seed": trace.seed,
                    "sha256": info["sha256"], "distinct_pages": info["distinct_pages"],
                    "capacity": capacity, "policy": policy,
                    **measure(trace.pages, capacity, policy, counts_only),
                })
        if progress:
            progress(trace.name)
    verify_records(records, manifest)
    return {"manifest": manifest, "records": records}


def export(data, output):
    verify_records(data["records"], data["manifest"])
    output = Path(output)
    output.mkdir(parents=True, exist_ok=True)
    (output / "results.json").write_text(json.dumps(data, indent=2) + "\n")
    (output / "manifest.json").write_text(json.dumps(data["manifest"], indent=2) + "\n")
    fields = list(data["records"][0]) if data["records"] else []
    with (output / "results.csv").open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=fields)
        writer.writeheader()
        for record in data["records"]:
            writer.writerow({key: json.dumps(value) if isinstance(value, (list, dict)) else value
                             for key, value in record.items()})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "results/cache-reference")
    parser.add_argument("--length", type=int, default=REFERENCE_LENGTH)
    parser.add_argument("--capacities", type=int, nargs="+", default=CAPACITIES)
    parser.add_argument("--counts-only", action="store_true", help="skip host CPU/allocation measurements")
    args = parser.parse_args()
    try:
        data = study(args.length, args.capacities, args.counts_only,
                     progress=lambda name: print(f"Completed {name}", flush=True))
    except ValueError as error:
        parser.error(str(error))
    export(data, args.output)
    print(f"Verified and exported {len(data['records'])} results to {args.output}")


if __name__ == "__main__":
    main()
