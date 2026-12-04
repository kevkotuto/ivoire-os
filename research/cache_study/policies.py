"""Reference policies for equal-sized pages and demand reads.

ARC follows FAST 2003, Figure 4, using exact rational adaptation.
MIN is an offline oracle. These Python implementations are not kernel code.
"""

from collections import OrderedDict
from dataclasses import dataclass
from fractions import Fraction
import heapq
from typing import Sequence


METADATA_KEYS = (
    "index_entries", "order_entries", "ghost_entries", "reference_bits",
    "lookahead_entries", "priority_entries",
)
POLICIES = ("lru", "clock", "arc", "min")


def validate_capacity(capacity: int) -> None:
    if type(capacity) is not int or capacity <= 0:
        raise ValueError("capacity must be a strictly positive integer")


def validate_trace(trace: Sequence[int]) -> None:
    if any(type(page) is not int or page < 0 for page in trace):
        raise ValueError("page identifiers must be non-negative integers")


class LRU:
    def __init__(self, capacity: int):
        validate_capacity(capacity)
        self.capacity = capacity
        self.pages: OrderedDict[int, None] = OrderedDict()

    def access(self, page: int, index: int) -> bool:
        if page in self.pages:
            self.pages.move_to_end(page)
            return True
        if len(self.pages) == self.capacity:
            self.pages.popitem(last=False)
        self.pages[page] = None
        return False

    @property
    def resident_count(self) -> int:
        return len(self.pages)

    def metadata(self) -> dict[str, int]:
        return {"index_entries": len(self.pages), "order_entries": len(self.pages)}


class Clock:
    def __init__(self, capacity: int):
        validate_capacity(capacity)
        self.capacity = capacity
        self.slots: list[int | None] = [None] * capacity
        self.referenced = [False] * capacity
        self.index: dict[int, int] = {}
        self.hand = 0

    def access(self, page: int, index: int) -> bool:
        if page in self.index:
            self.referenced[self.index[page]] = True
            return True
        while self.slots[self.hand] is not None and self.referenced[self.hand]:
            self.referenced[self.hand] = False
            self.hand = (self.hand + 1) % self.capacity
        victim = self.slots[self.hand]
        if victim is not None:
            del self.index[victim]
        self.slots[self.hand] = page
        self.index[page] = self.hand
        self.referenced[self.hand] = True
        self.hand = (self.hand + 1) % self.capacity
        return False

    @property
    def resident_count(self) -> int:
        return len(self.index)

    def metadata(self) -> dict[str, int]:
        return {"index_entries": len(self.index), "order_entries": self.capacity,
                "reference_bits": self.capacity}


class ARC:
    def __init__(self, capacity: int):
        validate_capacity(capacity)
        self.capacity = capacity
        self.p = Fraction(0)
        # Each list is ordered from least to most recently used.
        self.t1: OrderedDict[int, None] = OrderedDict()
        self.t2: OrderedDict[int, None] = OrderedDict()
        self.b1: OrderedDict[int, None] = OrderedDict()
        self.b2: OrderedDict[int, None] = OrderedDict()

    def _replace(self, incoming: int) -> None:
        if self.t1 and (
            len(self.t1) > self.p
            or (incoming in self.b2 and len(self.t1) == self.p)
        ):
            victim, _ = self.t1.popitem(last=False)
            self.b1[victim] = None
        else:
            victim, _ = self.t2.popitem(last=False)
            self.b2[victim] = None

    def access(self, page: int, index: int) -> bool:
        if page in self.t1 or page in self.t2:
            if page in self.t1:
                del self.t1[page]
            else:
                del self.t2[page]
            self.t2[page] = None
            return True
        if page in self.b1:
            self.p = min(
                Fraction(self.capacity),
                self.p + max(Fraction(1), Fraction(len(self.b2), len(self.b1))),
            )
            self._replace(page)
            del self.b1[page]
            self.t2[page] = None
            return False
        if page in self.b2:
            self.p = max(
                Fraction(0),
                self.p - max(Fraction(1), Fraction(len(self.b1), len(self.b2))),
            )
            self._replace(page)
            del self.b2[page]
            self.t2[page] = None
            return False
        recent_size = len(self.t1) + len(self.b1)
        if recent_size == self.capacity:
            if len(self.t1) < self.capacity:
                self.b1.popitem(last=False)
                self._replace(page)
            else:
                self.t1.popitem(last=False)
        elif recent_size < self.capacity:
            total = recent_size + len(self.t2) + len(self.b2)
            if total >= self.capacity:
                if total == 2 * self.capacity:
                    self.b2.popitem(last=False)
                self._replace(page)
        self.t1[page] = None
        return False

    @property
    def resident_count(self) -> int:
        return len(self.t1) + len(self.t2)

    def metadata(self) -> dict[str, int]:
        ghosts = len(self.b1) + len(self.b2)
        total = self.resident_count + ghosts
        return {"index_entries": total, "order_entries": total, "ghost_entries": ghosts}

    def check_invariants(self) -> None:
        groups = [set(group) for group in (self.t1, self.t2, self.b1, self.b2)]
        conditions = (
            len(set.union(*groups)) == sum(map(len, groups)),
            self.resident_count <= self.capacity,
            len(self.t1) + len(self.b1) <= self.capacity,
            sum(map(len, groups)) <= 2 * self.capacity,
            len(self.b1) + len(self.b2) <= self.capacity,
            0 <= self.p <= self.capacity,
        )
        if not all(conditions):
            raise AssertionError("ARC state violates disjointness or capacity bounds")


class MIN:
    """Belady with a stale-entry heap bounded after each reference."""

    def __init__(self, capacity: int, trace: Sequence[int]):
        validate_capacity(capacity)
        self.capacity = capacity
        self.next_use = [len(trace)] * len(trace)
        following: dict[int, int] = {}
        for index in range(len(trace) - 1, -1, -1):
            page = trace[index]
            self.next_use[index] = following.get(page, len(trace))
            following[page] = index
        self.pages: dict[int, int] = {}
        self.heap: list[tuple[int, int]] = []

    def access(self, page: int, index: int) -> bool:
        hit = page in self.pages
        if not hit and len(self.pages) == self.capacity:
            while self.heap:
                negative_next, victim = heapq.heappop(self.heap)
                if self.pages.get(victim) == -negative_next:
                    del self.pages[victim]
                    break
            else:
                raise AssertionError("MIN heap contains no resident victim")
        future = self.next_use[index]
        self.pages[page] = future
        heapq.heappush(self.heap, (-future, page))
        if len(self.heap) > 4 * self.capacity:
            self.heap = [(-next_index, resident) for resident, next_index in self.pages.items()]
            heapq.heapify(self.heap)
        return hit

    @property
    def resident_count(self) -> int:
        return len(self.pages)

    def metadata(self) -> dict[str, int]:
        return {
            "index_entries": len(self.pages),
            "lookahead_entries": len(self.next_use),
            "priority_entries": len(self.heap),
        }


@dataclass(frozen=True)
class SimulationResult:
    references: int
    hits: int
    misses: int
    max_resident_pages: int
    metadata_peaks: dict[str, int]

    @property
    def miss_rate(self) -> float:
        return self.misses / self.references if self.references else 0.0


def simulate(trace: Sequence[int], capacity: int, policy: str) -> SimulationResult:
    validate_trace(trace)
    validate_capacity(capacity)
    if policy == "min":
        cache = MIN(capacity, trace)
    elif policy == "lru":
        cache = LRU(capacity)
    elif policy == "clock":
        cache = Clock(capacity)
    elif policy == "arc":
        cache = ARC(capacity)
    else:
        raise ValueError(f"unknown policy: {policy}")
    peaks = {key: cache.metadata().get(key, 0) for key in METADATA_KEYS}
    hits = 0
    max_resident = 0
    for index, page in enumerate(trace):
        hits += cache.access(page, index)
        max_resident = max(max_resident, cache.resident_count)
        for key, value in cache.metadata().items():
            peaks[key] = max(peaks[key], value)
    return SimulationResult(len(trace), hits, len(trace) - hits, max_resident, peaks)
