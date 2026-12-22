import unittest

from tests.v2_fixture_support.installed_repository_qualification.run import check_witness


class InstalledRepositoryWitnessTest(unittest.TestCase):
    def test_same_bytes_require_a_new_execution_after_reuse_and_reversion(self):
        seen = set()
        first = b"confinement-ok A " + b"0" * 32 + b"\n"
        check_witness("initial", first, b"A", seen)
        with self.assertRaisesRegex(RuntimeError, "repeated"):
            check_witness("unchanged", first, b"A", seen)
        check_witness("unchanged", first.replace(b"0", b"1"), b"A", seen)
        edited = first.replace(b"A", b"B").replace(b"0", b"2")
        check_witness("edited", edited, b"B", seen)
        with self.assertRaisesRegex(RuntimeError, "repeated"):
            check_witness("restored", first, b"A", seen)
        check_witness("restored", first.replace(b"0", b"3"), b"A", seen)
        self.assertEqual(len(seen), 4)

    def test_exactly_one_complete_event_must_report_the_current_bytes(self):
        witness = b"confinement-ok B " + b"a" * 32 + b"\n"
        for event in (b"", witness * 2, witness[:-1], witness.replace(b"B", b"A"),
                      witness.replace(b"a", b"g"), witness[:-2] + b"\n"):
            with self.subTest(event=event), self.assertRaises(RuntimeError):
                check_witness("edited", event, b"B", set())
