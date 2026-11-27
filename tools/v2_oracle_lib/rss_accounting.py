"""Account for shared address spaces in a sampled process cohort."""

from __future__ import annotations

from collections.abc import Callable, Sequence
from dataclasses import dataclass
from itertools import combinations


@dataclass(frozen=True)
class RssSample:
    raw_kib: int
    accounted_kib: int
    verified: bool
    address_spaces: int | None


def _compare_vm(
    compare_vm: Callable[[int, int], bool | None], left: int, right: int,
) -> bool | None:
    try:
        return compare_vm(left, right)
    except OSError:
        return None


def sample_rss(
    pids: Sequence[int],
    read_rss: Callable[[int], int],
    compare_vm: Callable[[int, int], bool | None],
) -> RssSample:
    """Read KiB for a caller-bounded, authenticated cohort with stable PIDs.

    The RSS reader validates process identity and propagates a failed read.
    Each pair's VM comparison brackets the RSS reads. An unavailable, changed,
    or inconsistent result leaves the entire sample at its raw sum.
    """
    cohort = tuple(pids)
    if len(set(cohort)) != len(cohort):
        raise ValueError("duplicate PID in RSS cohort")
    relations = [
        (left, right, _compare_vm(compare_vm, left, right))
        for left, right in combinations(cohort, 2)
    ]
    rss = {pid: read_rss(pid) for pid in cohort}
    if any(kib < 0 for kib in rss.values()):
        raise ValueError("negative RSS in process cohort")
    raw_kib = sum(rss.values())

    representative = {pid: pid for pid in cohort}
    verified = True
    for left, right, before in relations:
        after = _compare_vm(compare_vm, left, right)
        if before is None or before is not after:
            verified = False
        if before is True:
            representative[left] = min(representative[left], right)
            representative[right] = min(representative[right], left)

    # The proposed groups must agree with every directly compared pair.
    if not verified or any(
        (representative[left] == representative[right]) != same
        for left, right, same in relations
    ):
        return RssSample(raw_kib, raw_kib, False, None)

    group_peaks: dict[int, int] = {}
    for pid, kib in rss.items():
        owner = representative[pid]
        group_peaks[owner] = max(group_peaks.get(owner, 0), kib)
    return RssSample(raw_kib, sum(group_peaks.values()), True, len(group_peaks))
