import csv
from functools import lru_cache
import itertools
import json
from pathlib import Path
import random
import subprocess
import sys
import tempfile
import unittest

from research.cache_study.policies import ARC, MIN, POLICIES, simulate
from research.cache_study.report import decision, render
from research.cache_study.run import export, measure, study, verify_records
from research.cache_study.workloads import generate, reference_traces


def exhaustive_optimum(trace, capacity):
    """Independent search over every legal victim; no next-use calculation."""
    @lru_cache(None)
    def solve(index, resident):
        if index == len(trace):
            return 0
        page = trace[index]
        if page in resident:
            return solve(index + 1, resident)
        if len(resident) < capacity:
            return 1 + solve(index + 1, resident | {page})
        return 1 + min(solve(index + 1, (resident - {victim}) | {page}) for victim in resident)
    return solve(0, frozenset())


class CacheTests(unittest.TestCase):
    def test_exhaustive_oracle_and_capacity_properties(self):
        # 3,280 distinct traces, each at three capacities: 9,840 oracle searches.
        for length in range(8):
            for trace in itertools.product(range(3), repeat=length):
                previous = {"lru": len(trace), "min": len(trace)}
                for capacity in (1, 2, 3):
                    optimal = exhaustive_optimum(trace, capacity)
                    for policy in POLICIES:
                        result = simulate(trace, capacity, policy)
                        self.assertGreaterEqual(result.misses, optimal, (trace, capacity, policy))
                        self.assertLessEqual(result.max_resident_pages, capacity)
                        self.assertEqual(result.hits + result.misses, len(trace))
                        if policy == "min":
                            self.assertEqual(result.misses, optimal, (trace, capacity))
                        if policy in previous:
                            self.assertLessEqual(result.misses, previous[policy])
                            previous[policy] = result.misses

    def test_arc_invariants_and_adaptation(self):
        rng = random.Random(42)
        trace = [rng.randrange(20 if index % 100 < 50 else 5) for index in range(5000)]
        increased = decreased = fractional = False
        for capacity in (1, 2, 3, 7, 16):
            cache = ARC(capacity)
            for index, page in enumerate(trace):
                old = cache.p
                cache.access(page, index)
                cache.check_invariants()
                increased |= cache.p > old
                decreased |= cache.p < old
                fractional |= cache.p.denominator > 1
        self.assertTrue(increased and decreased and fractional)

    def test_arc_hand_calculated_states(self):
        # Oldest to newest: T1, T2, B1, B2, p. Includes delta=2 and
        # B2 replacement at len(T1)==p, plus both new-page case branches.
        trace = [6, 6, 0, 4, 8, 7, 6, 4, 7, 5, 3, 8, 6, 4, 7, 9]
        expected = [
            ([6], [], [], [], 0), ([], [6], [], [], 0),
            ([0], [6], [], [], 0), ([0, 4], [6], [], [], 0),
            ([4, 8], [6], [0], [], 0), ([8, 7], [6], [4], [], 0),
            ([8, 7], [6], [4], [], 0), ([7], [6, 4], [8], [], 1),
            ([], [6, 4, 7], [8], [], 1), ([5], [4, 7], [8], [6], 1),
            ([5, 3], [7], [8], [6, 4], 1), ([5, 3], [8], [], [6, 4, 7], 3),
            ([3], [8, 6], [5], [4, 7], 2), ([], [8, 6, 4], [5, 3], [7], 1),
            ([], [6, 4, 7], [5, 3], [8], 0), ([9], [4, 7], [5, 3], [6], 0),
        ]
        cache = ARC(3)
        for index, (page, state) in enumerate(zip(trace, expected)):
            cache.access(page, index)
            self.assertEqual((list(cache.t1), list(cache.t2), list(cache.b1), list(cache.b2), cache.p), state)
        cache = ARC(2)
        for index, page in enumerate([1, 2, 3]):
            cache.access(page, index)
        self.assertEqual((list(cache.t1), list(cache.b1)), ([2, 3], []))

    def test_min_compaction_with_victim_choice(self):
        trace = [0, 1] * 20 + [2, 0, 3, 1, 2, 3, 0]
        cache = MIN(2, trace)
        misses = compactions = 0
        for index, page in enumerate(trace):
            before = len(cache.heap)
            misses += not cache.access(page, index)
            if before == 8 and len(cache.heap) == 2:
                compactions += 1
        self.assertGreater(compactions, 0)
        self.assertEqual(misses, exhaustive_optimum(tuple(trace), 2))
        self.assertEqual(simulate(trace, 2, "min").misses, misses)

    def test_controls_and_manual_counts(self):
        for policy in POLICIES:
            self.assertEqual(simulate([], 2, policy).miss_rate, 0)
            self.assertEqual(simulate([7] * 100, 1, policy).misses, 1)
            self.assertEqual(simulate(range(100), 4, policy).misses, 100)
            self.assertEqual(simulate([0, 1, 2] * 10, 3, policy).misses, 3)
            self.assertEqual(simulate(generate("hotset", 1000).pages, 64, policy).misses, 64)
        self.assertEqual(simulate([1, 2, 1, 3, 1, 2], 2, "lru").misses, 4)
        self.assertEqual(simulate([1, 2, 1, 3, 1, 2], 2, "clock").misses, 5)
        self.assertEqual(simulate([7, 0, 1, 2, 0, 3, 0, 4, 2, 3, 0, 3, 2], 3, "min").misses, 7)

    def test_invalid_inputs(self):
        for capacity in (0, -1, True, 1.5, "2"):
            with self.assertRaises(ValueError):
                simulate([0], capacity, "lru")
        for trace in ([True], [-1], [1.0], ["0"]):
            with self.assertRaises(ValueError):
                simulate(trace, 1, "min")
        with self.assertRaises(ValueError):
            simulate([0], 1, "unknown")
        for arguments in (("uniform", 100, None), ("hotset", 100, 0), ("phases", 100, True), ("hotset", -1, None)):
            with self.assertRaises(ValueError):
                generate(*arguments)

    def test_workload_semantics_and_fingerprints(self):
        mixed = generate("mixed", 640).pages
        self.assertEqual(mixed[:64], tuple(range(64)))
        self.assertEqual(mixed[320:384], tuple(range(64)))
        self.assertEqual(len(set(mixed[64:320]) | set(mixed[384:])), 512)
        phases = generate("phases", seed=3).pages
        for index, page in enumerate(phases):
            self.assertEqual(page // 128, (index // 2000) % 4)
        manifest = json.loads((Path(__file__).resolve().parents[1] / "research/cache_study/reference_manifest.json").read_text())
        actual = [{"name": t.name, "workload": t.workload, "seed": t.seed,
                   "references": len(t.pages), "distinct_pages": len(set(t.pages)), "sha256": t.fingerprint}
                  for t in reference_traces()]
        self.assertEqual(actual, manifest["traces"])
        self.assertEqual(generate("uniform", seed=2), generate("uniform", seed=2))

    def test_export_report_and_corruption_detection(self):
        data = study(length=100, capacities=(2, 4), counts_only=True)
        self.assertEqual(data, study(length=100, capacities=(2, 4), counts_only=True))
        self.assertEqual(len(data["records"]), 104)
        with tempfile.TemporaryDirectory() as directory:
            export(data, directory)
            self.assertEqual(json.loads((Path(directory) / "results.json").read_text()), data)
            with (Path(directory) / "results.csv").open() as stream:
                rows = list(csv.DictReader(stream))
            self.assertEqual(len(rows), len(data["records"]))
            for row, record in zip(rows, data["records"]):
                self.assertEqual(int(row["misses"]), record["misses"])
                self.assertEqual(json.loads(row["metadata_peaks"]), record["metadata_peaks"])
            self.assertIn("non mesuré", render(data))
        data["records"][0]["misses"] += 1
        with self.assertRaises(AssertionError):
            verify_records(data["records"])

    def test_manifest_coverage(self):
        data = study(length=100, capacities=(2, 4), counts_only=True)
        with self.assertRaises(AssertionError):
            verify_records(data["records"][4:], data["manifest"])
        data["records"][0]["sha256"] = "corrupted"
        with self.assertRaises(AssertionError):
            verify_records(data["records"], data["manifest"])

    def test_decision_thresholds_and_controls(self):
        def rows(workload, gaps, references=10000):
            return [{"trace": workload, "workload": workload, "capacity": capacity,
                     "policy": policy, "references": references,
                     "misses": references - gap if policy == "min" else references}
                    for capacity, gap in enumerate(gaps, start=1) for policy in POLICIES]
        self.assertEqual(decision(rows("hotset", [500, 500])), ("targeted", {"hotset": [1, 2]}))
        self.assertEqual(decision(rows("hotset", [499, 500]))[0], "limited")
        self.assertEqual(decision(rows("hotset", [1000]))[0], "limited")
        self.assertEqual(decision(rows("uniform", [500, 500]))[0], "inconclusive")
        self.assertEqual(decision(rows("phases", [500, 500]))[0], "inconclusive")
        self.assertEqual(decision(rows("hotset", [0, 0], references=0))[0], "limited")

    def test_validation_survives_optimized_python(self):
        script = '''
from research.cache_study.policies import ARC
from research.cache_study.run import study, verify_records
data = study(length=10, capacities=(2,), counts_only=True)
data['records'][0]['misses'] += 1
try:
    verify_records(data['records'])
except AssertionError:
    pass
else:
    raise RuntimeError('record validation disappeared')
cache = ARC(1)
cache.t1[0] = None
cache.t2[0] = None
try:
    cache.check_invariants()
except AssertionError:
    pass
else:
    raise RuntimeError('ARC validation disappeared')
'''
        subprocess.run([sys.executable, "-O", "-c", script],
                       cwd=Path(__file__).resolve().parents[1], check=True, capture_output=True)

    def test_measurement_passes(self):
        result = measure([0, 1, 0, 2] * 100, 2, "min")
        self.assertEqual(len(result["cpu_samples_ns"]), 3)
        self.assertTrue(all(sample > 0 for sample in result["cpu_samples_ns"]))
        self.assertGreater(result["python_peak_bytes"], 0)


if __name__ == "__main__":
    unittest.main()
