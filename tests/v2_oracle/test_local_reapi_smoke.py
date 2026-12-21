import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from tools.v2_oracle import local_reapi_smoke as smoke
from tools.v2_oracle_lib.evidence import validate_evidence


ACTION = "a" * 64 + "/158"


def receipt(warm=False):
    return {
        "success": True, "command": "build", "completed_boundary": "reapi_native_execution",
        "reapi_actions": 1, "direct_local_actions": 0, "action_digests": [ACTION],
        "ac_hits": int(warm), "ac_misses": int(not warm),
        "uploaded_digests": [] if warm else [ACTION, "b" * 64 + "/0"],
        "materialized_outputs": ["ac0cb855e0243634730f146e7b14a0dbc8ed0c3271e7b6ca4974c116a87f2a28/5"],
        "platform_properties": {"requires-bash": ""},
    }


class LocalReapiSmokeTest(unittest.TestCase):
    def test_failed_run_cannot_leave_passing_empty_evidence(self):
        with tempfile.TemporaryDirectory() as parent:
            path = Path(parent) / "evidence.jsonl"
            path.write_text(" \n")
            self.assertTrue(validate_evidence(path))

    def test_actiond_selection_and_cleared_output_replay(self):
        calls = []

        def build(argv, *, cwd, **kwargs):
            self.assertIn("--remote_executor=grpc://127.0.0.1:8980", argv)
            self.assertIn("--remote_default_exec_properties=requires-bash=", argv)
            self.assertFalse((cwd / "bazel-out").exists())
            output = cwd / "bazel-out/cfg/bin/pkg/probe.txt"
            output.parent.mkdir(parents=True)
            output.write_bytes(b"reapi")
            output.chmod(0o555)
            data = json.dumps(receipt(bool(calls))).encode()
            calls.append((argv, (cwd / "pkg/defs.bzl").read_bytes()))
            return subprocess.CompletedProcess(argv, 0, b"", data)

        with tempfile.TemporaryDirectory() as parent, patch.object(smoke, "capture", build), \
                patch.object(smoke.nativelink, "start_nativelink") as launch:
            rows = smoke.run(Path(sys.executable), Path(parent), 8980)
            launch.assert_not_called()
            self.assertEqual(len(calls), 2)
            self.assertEqual(calls[0], calls[1])
            self.assertEqual([r["lane"] for r in rows], ["cold", "replay"])
            self.assertTrue(all(r["remote_service"] == "local_actiond" for r in rows))
            path = Path(parent) / "evidence.jsonl"
            path.write_text("".join(json.dumps(row) + "\n" for row in rows))
            self.assertEqual(validate_evidence(path), [])
            for changes in ({"ac_hits": True}, {"ac_misses": 1}, {"reapi_actions": 2},
                            {"uploaded_digests": None}, {"direct_local_actions": False}):
                path.write_text(json.dumps({**rows[1], **changes}))
                self.assertTrue(validate_evidence(path), changes)

    def test_rejects_conflicting_or_incomplete_receipts(self):
        for changes in (
            {"executor_boundary": "local"}, {"backend": "nativelink"},
            {"remote_service": "local_nativelink"}, {"direct_local_actions": 1},
            {"what_ran": ["LocalWorker"]}, {"materialized_outputs": ["different"]},
            {"platform_properties": {}}, {"platform_properties": {"requires-bash": "1"}},
            {"uploaded_digests": [None]}, {"uploaded_digests": ["b" * 64 + "/1"]},
            {"uploaded_digests": []}, {"action_digests": []}, {"ac_hits": 1},
        ):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                smoke.check_result({**receipt(), **changes}, backend="actiond", previous=None)
        for changes in ({"ac_hits": 0}, {"uploaded_digests": [ACTION]},
                        {"action_digests": ["b" * 64 + "/158"]}):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                smoke.check_result({**receipt(True), **changes}, backend="actiond", previous=ACTION)

    def test_selected_endpoint_failure_does_not_start_another_worker(self):
        with tempfile.TemporaryDirectory() as parent, patch.object(smoke.nativelink, "start_nativelink") as launch:
            with patch.object(smoke, "capture", return_value=subprocess.CompletedProcess([], 2, b"", b"offline")):
                with self.assertRaisesRegex(RuntimeError, "offline"):
                    smoke.run(Path(sys.executable), Path(parent), 8980)
            launch.assert_not_called()
            self.assertEqual(list(Path(parent).iterdir()), [])
