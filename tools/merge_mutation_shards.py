"""Merge the logs of a sharded mutation run into `results/arm64-mutations.json`.

Usage: python3 -m tools.merge_mutation_shards build/mut0.out build/mut1.out ...
Every mutation of the current list must appear exactly once, in no other state than what the logs say; a missing or duplicated
name is an error (a shard that died silently must not pass for a complete run). Exit status 0 only if all were rejected.
"""
import json
import re
import sys

from .arm64 import ROOT, git_state
from .arm64_mutations import MUTATIONS

LINE = re.compile(r"^\s*(rejected|SURVIVED|ERROR|REJECTED-FOR-ANOTHER-REASON)\s+(\S+?): (.*)$")


def main(paths):
    found = {}
    for path in paths:
        for text in open(path).read().splitlines():
            match = LINE.match(text)
            if match:
                outcome, name, detail = match.groups()
                if name in found:
                    print(f"duplicated: {name}", file=sys.stderr)
                    return 2
                found[name] = {"name": name, "outcome": outcome, "detail": detail}
    expected = [m[0] for m in MUTATIONS]
    missing = [n for n in expected if n not in found]
    unknown = [n for n in found if n not in expected]
    if missing or unknown:
        print(f"missing: {missing}\nunknown: {unknown}", file=sys.stderr)
        return 2
    report = [found[name] for name in expected]
    (ROOT / "results/arm64-mutations.json").write_text(json.dumps({"git": git_state(), "mutations": report}, indent=2) + "\n")
    bad = [e for e in report if e["outcome"] != "rejected"]
    print(f"{len(report) - len(bad)} rejected of {len(report)}")
    for entry in bad:
        print(f"{entry['outcome']:>28}  {entry['name']}: {entry['detail']}")
    return 0 if not bad else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
