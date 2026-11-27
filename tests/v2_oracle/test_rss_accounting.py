from itertools import combinations
import unittest

from tools.v2_oracle_lib.rss_accounting import RssSample, sample_rss


class RssAccountingTest(unittest.TestCase):
    def test_brackets_reads_and_counts_each_address_space_once(self) -> None:
        # Three processes share a VM. Samples differ by a page as it grows.
        rss = {37: 104, 8: 100, 20: 108, 11: 20}
        calls = []

        def compare_vm(left: int, right: int) -> bool:
            calls.append(("compare", left, right))
            return 11 not in (left, right)

        def read_rss(pid: int) -> int:
            calls.append(("read", pid))
            return rss[pid]

        sample = sample_rss(tuple(rss), read_rss, compare_vm)
        self.assertEqual(sample, RssSample(raw_kib=332, accounted_kib=128, verified=True, address_spaces=2))
        comparisons = [("compare", *pair) for pair in combinations(rss, 2)]
        reads = [("read", pid) for pid in rss]
        self.assertEqual(calls, [*comparisons, *reads, *comparisons])

    def test_unavailable_or_changed_pair_uses_full_raw_sum(self) -> None:
        for states in [(None, None), (True, False), (False, True), (False, OSError("denied"))]:
            with self.subTest(states=states):
                changing = iter(states)

                def compare_vm(left: int, right: int) -> bool | None:
                    if (left, right) == (1, 3):
                        result = next(changing)
                        if isinstance(result, OSError):
                            raise result
                        return result
                    return (left, right) == (1, 2)

                self.assertEqual(
                    sample_rss((1, 2, 3), {1: 20, 2: 21, 3: 7}.__getitem__, compare_vm),
                    RssSample(raw_kib=48, accounted_kib=48, verified=False, address_spaces=None),
                )

    def test_inconsistent_positive_chain_does_not_merge_distinct_pair(self) -> None:
        def compare_vm(left: int, right: int) -> bool:
            return (left, right) in ((1, 2), (2, 3))

        self.assertEqual(
            sample_rss((1, 2, 3), lambda pid: pid, compare_vm),
            RssSample(raw_kib=6, accounted_kib=6, verified=False, address_spaces=None),
        )

    def test_rss_identity_failure_propagates(self) -> None:
        def read_rss(pid: int) -> int:
            raise ProcessLookupError("identity changed")

        with self.assertRaisesRegex(ProcessLookupError, "identity changed"):
            sample_rss((1, 2), read_rss, lambda left, right: False)
