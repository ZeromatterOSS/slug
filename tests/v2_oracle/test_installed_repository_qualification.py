import json
from subprocess import CompletedProcess
import unittest

from tests.v2_fixture_support.installed_repository_qualification.run import check_checkpoint
from tests.v2_fixture_support.installed_repository_qualification.run import check_witness


class InstalledRepositoryWitnessTest(unittest.TestCase):
    def test_only_the_ordinal_zero_admission_refusal_may_reach_the_client(self):
        error = dict(error="cquery_runtime_error", command="cquery",
                     message="typed cquery command failed: selected extension process checkpoint was refused "
                             "(ordinal=0 stage=admission reason=selected extension execution is disabled)",
                     runtime_mode="one-shot")
        one = json.dumps(error, separators=(",", ":")).encode() + b"\n"
        error.update(runtime_mode="daemon", invalidated_files=12)
        retained = json.dumps(error, separators=(",", ":")).encode() + b"\n"
        check_checkpoint(CompletedProcess([], 2, b"", one), daemon=False)
        check_checkpoint(CompletedProcess([], 2, b"", retained), daemon=True)
        for status, stdout, stderr in (
            (0, b"", retained), (2, b"target\n", retained), (2, b"", one),
            (2, b"", retained.replace(b"ordinal=0", b"ordinal=1")),
            (2, b"", retained.replace(b"stage=admission", b"stage=claim")),
            (2, b"", retained.replace(b"disabled", b"unavailable")),
            (2, b"", retained.replace(b"12}", b"true}")),
            (2, b"", b"speculative extension print\n" + retained),
            (2, b"", retained + b"confinement-ok A " + b"0" * 32 + b"\n"),
        ):
            with self.subTest(stderr=stderr), self.assertRaises(RuntimeError):
                check_checkpoint(CompletedProcess([], status, stdout, stderr), daemon=True)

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
