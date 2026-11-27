import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from tools.v2_oracle_lib.bounded_process import capture


class BoundedProcessTest(unittest.TestCase):
    def test_preserves_bytes_and_status_at_the_limit(self) -> None:
        code = "import os, sys; os.write(1, b'abc'); os.write(2, b'\\xff12'); sys.exit(3)"
        with tempfile.TemporaryDirectory() as root:
            result = capture([sys.executable, "-c", code], cwd=Path(root), timeout=5, max_bytes=3)
        self.assertEqual((result.returncode, result.stdout, result.stderr), (3, b"abc", b"\xff12"))

    def test_refuses_one_more_byte_in_either_stream(self) -> None:
        with tempfile.TemporaryDirectory() as root:
            for fd, stream in [(1, "stdout"), (2, "stderr")]:
                prefix = Path(root) / stream
                with self.subTest(stream=stream), self.assertRaisesRegex(RuntimeError, f"{stream} exceeded 3 bytes"):
                    capture(
                        [sys.executable, "-c", f"import os; os.write({fd}, b'abcd')"],
                        cwd=Path(root),
                        timeout=5,
                        max_bytes=3,
                        log_prefix=prefix,
                    )
                self.assertEqual(Path(f"{prefix}.{stream}").read_bytes(), b"abc")

    def test_deadline_covers_a_command_after_both_streams_close(self) -> None:
        with tempfile.TemporaryDirectory() as root:
            prefix = Path(root) / "deadline"
            source = "import os, time; os.write(2, b'warn'); os.close(1); os.close(2); time.sleep(60)"
            with self.assertRaises(subprocess.TimeoutExpired):
                capture(
                    [sys.executable, "-c", source],
                    cwd=Path(root),
                    timeout=0.5,
                    log_prefix=prefix,
                )
            self.assertEqual(Path(f"{prefix}.stderr").read_bytes(), b"warn")


@unittest.skipUnless(sys.platform == "linux" and hasattr(os, "pidfd_open"), "Linux pidfd support")
class ObservedBoundedProcessTest(unittest.TestCase):
    def test_observes_direct_child_after_both_streams_close(self) -> None:
        source = """
import os, time
from pathlib import Path

os.write(1, b'abc')
os.write(2, b'warn')
os.close(1)
os.close(2)
Path('pending').write_text(str(os.getpid()))
Path('pending').rename('pid')
while not Path('continue').exists():
    time.sleep(0.002)
raise SystemExit(3)
"""
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root)
            closed_samples = 0

            def observe(pid: int) -> None:
                nonlocal closed_samples
                pid_file = directory / "pid"
                if pid_file.exists():
                    self.assertEqual(pid, int(pid_file.read_text()))
                    closed_samples += 1
                    if closed_samples == 2:
                        (directory / "continue").touch()

            result = capture(
                [sys.executable, "-c", source], cwd=directory, timeout=5, max_bytes=4,
                observe=observe, observe_interval=0.002,
            )
        self.assertGreaterEqual(closed_samples, 2)
        self.assertEqual((result.returncode, result.stdout, result.stderr), (3, b"abc", b"warn"))

    def test_observation_does_not_extend_output_bound(self) -> None:
        with tempfile.TemporaryDirectory() as root:
            prefix = Path(root) / "bounded"
            with self.assertRaisesRegex(RuntimeError, "stdout exceeded 3 bytes"):
                capture(
                    [sys.executable, "-c", "import os; os.write(1, b'abcd')"],
                    cwd=Path(root), timeout=5, max_bytes=3, log_prefix=prefix,
                    observe=lambda pid: None,
                )
            self.assertEqual(Path(f"{prefix}.stdout").read_bytes(), b"abc")

    def test_observer_failure_keeps_child_group_cleanup(self) -> None:
        pids = []

        def observe(pid: int) -> None:
            pids.append(pid)
            raise RuntimeError("observer failed")

        with tempfile.TemporaryDirectory() as root, patch("os.killpg", wraps=os.killpg) as kill:
            with self.assertRaisesRegex(RuntimeError, "observer failed"):
                capture(
                    [sys.executable, "-c", "import time; time.sleep(60)"],
                    cwd=Path(root), timeout=5, observe=observe,
                )
        kill.assert_called_once_with(pids[0], signal.SIGKILL)
        with self.assertRaises(ChildProcessError):
            os.waitpid(pids[0], os.WNOHANG)
