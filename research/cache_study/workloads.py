"""Fixed workloads and canonical trace fingerprints."""

from dataclasses import dataclass
import hashlib
import random


WORKLOADS = ("sequential", "hotset", "mixed", "phases", "uniform")
STOCHASTIC = frozenset(("phases", "uniform"))
CAPACITIES = (16, 32, 64, 128, 256)
SEEDS = (0, 1, 2, 3, 4)
REFERENCE_LENGTH = 20_000


@dataclass(frozen=True)
class Trace:
    workload: str
    seed: int | None
    pages: tuple[int, ...]

    @property
    def name(self) -> str:
        return self.workload if self.seed is None else f"{self.workload}-seed-{self.seed}"

    @property
    def fingerprint(self) -> str:
        digest = hashlib.sha256()
        for page in self.pages:
            digest.update(f"{page}\n".encode("utf-8"))
        return digest.hexdigest()


def generate(workload: str, length: int = REFERENCE_LENGTH, seed: int | None = None) -> Trace:
    if type(length) is not int or length < 0:
        raise ValueError("length must be a non-negative integer")
    if workload not in WORKLOADS:
        raise ValueError(f"unknown workload: {workload}")
    if workload in STOCHASTIC:
        if type(seed) is not int or seed < 0:
            raise ValueError("stochastic workloads require a non-negative integer seed")
    elif seed is not None:
        raise ValueError("deterministic workloads do not take a seed")
    if workload == "sequential":
        pages = tuple(range(length))
    elif workload == "hotset":
        pages = tuple(index % 64 for index in range(length))
    elif workload == "mixed":
        pages = tuple(
            index % 320 if index % 320 < 64
            else 64 + (index // 320) * 256 + index % 320 - 64
            for index in range(length)
        )
    else:
        rng = random.Random(seed)
        if workload == "phases":
            pages = tuple(128 * ((index // 2_000) % 4) + rng.randrange(128) for index in range(length))
        else:
            pages = tuple(rng.randrange(512) for _ in range(length))
    return Trace(workload, seed, pages)


def reference_traces(length: int = REFERENCE_LENGTH) -> list[Trace]:
    return [
        generate(workload, length, seed)
        for workload in WORKLOADS
        for seed in (SEEDS if workload in STOCHASTIC else (None,))
    ]
