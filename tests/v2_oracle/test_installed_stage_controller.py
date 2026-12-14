import os
from pathlib import Path
import socket
import subprocess
import threading
import time
import unittest
from unittest import mock

from tools.v2_oracle import installed_stage_controller as controller
from tools.v2_oracle_lib.bounded_process import CaptureOutputLimit


class InstalledStageControllerTest(unittest.TestCase):
    def test_only_first_build_gets_custody_and_capture_preserves_bytes_and_limits(self):
        fd = os.open("/dev/null", os.O_RDONLY)
        calls = []

        def execute(argv, **args):
            calls.append((argv, args))
            if len(calls) == 1:
                os.fstat(args["stdin_fd"])
                return subprocess.CompletedProcess(argv, 0, b"a\0b", b"one")
            if len(calls) == 2:
                return subprocess.CompletedProcess(argv, 2, b"", b"\xff")
            raise CaptureOutputLimit("stderr", args["max_bytes"])

        binary, base = Path("/installed/slug"), Path("/private/base")
        parent, child = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        with parent, child, mock.patch.object(controller, "capture", side_effect=execute):
            worker = threading.Thread(target=controller._serve, args=(child, binary, base, {}, fd))
            worker.start()
            try:
                stage = controller.InstalledStageController(parent, None, binary, base, None)
                first = stage.run(["build", "//:root"], timeout=1, max_bytes=9)
                self.assertEqual((first.returncode, first.stdout, first.stderr), (0, b"a\0b", b"one"))
                second = stage.run(["aquery", "//:root"], timeout=1, max_bytes=8)
                self.assertEqual((second.returncode, second.stdout, second.stderr), (2, b"", b"\xff"))
                with self.assertRaises(CaptureOutputLimit) as refused:
                    stage.run(["cquery", "//:root"], timeout=1, max_bytes=7)
                self.assertEqual((refused.exception.stream, refused.exception.limit), ("stderr", 7))
            finally:
                parent.shutdown(socket.SHUT_WR)
                worker.join(timeout=1)
            self.assertFalse(worker.is_alive())
        self.assertEqual([kwargs["stdin_fd"] for _, kwargs in calls], [fd, None, None])
        self.assertEqual([kwargs["env"] for _, kwargs in calls],
                         [{"SLUG_QUALIFICATION_DAEMON_CUSTODY": "1"}, {}, {}])
        self.assertEqual([kwargs["max_bytes"] for _, kwargs in calls], [9, 8, 7])
        self.assertEqual(calls[0][0], [str(binary), f"--output_base={base}", "build", "//:root"])
        with self.assertRaises(OSError):
            os.fstat(fd)

    def test_retirement_is_bound_to_the_sampled_base_and_tracer(self):
        base = Path("/private/base")
        stream = mock.Mock()
        stream.recv.return_value = b""
        process = mock.Mock(pid=123)
        stage = controller.InstalledStageController(stream, process, Path("/installed/slug"), base, None)
        with self.assertRaisesRegex(RuntimeError, "lacks a completed daemon witness"):
            stage.retire()
        foreign = mock.Mock(base=Path("/private/foreign"))
        with self.assertRaisesRegex(RuntimeError, "different controller scope"):
            stage.sample(foreign)
        foreign.sample_traced.assert_not_called()
        daemon = mock.Mock(base=base)
        daemon.sample_traced.return_value = 41
        self.assertEqual(stage.sample(daemon), 41)
        daemon.sample_traced.assert_called_once_with(123)
        stage._clients = 1
        with mock.patch.object(controller, "_retired_peer") as receipt:
            self.assertEqual(stage.retire(), controller.InstalledStageRetirement(123, 41, 1))
            self.assertEqual(receipt.call_args.args[:3], (process, 41, 1))
        stream.shutdown.assert_called_once_with(socket.SHUT_WR)

    def test_retirement_requires_exact_peer_complete_line_and_successful_exit(self):
        exact = b"INSTALLED_STAGE_CUSTODY_PEER=41\nINSTALLED_STAGE_CUSTODY_CLIENTS=4\n"
        for receipt, status, accepted in (
            (exact, 0, True), (exact, 91, False), (exact.replace(b"41", b"42"), 0, False),
            (exact[:-1], 0, False), (exact + b"tail", 0, False),
            (exact.replace(b"CLIENTS=4", b"CLIENTS=5"), 0, False),
        ):
            with self.subTest(receipt=receipt, status=status):
                reader, writer = os.pipe()
                with os.fdopen(writer, "wb") as stream:
                    stream.write(receipt)
                with os.fdopen(reader, "rb") as stdout:
                    process = mock.Mock(stdout=stdout)
                    process.wait.return_value = status
                    deadline = time.monotonic() + 1
                    if accepted:
                        controller._retired_peer(process, 41, 4, deadline)
                    else:
                        with self.assertRaisesRegex(RuntimeError, "refused retirement"):
                            controller._retired_peer(process, 41, 4, deadline)

    def test_observer_accepts_only_distinct_clients_of_the_protected_stage_image(self):
        from tools.v2_oracle_lib import worker_exec_custody as observer

        digest = ("ab" * 32, 68)
        launch = (8, 9, 0o555)
        actual = (8, 9, 68, 0o100555)
        with mock.patch.object(observer.socket, "socketpair", return_value=(mock.Mock(), mock.Mock())):
            monitor = observer._InstalledStageChannel(digest, launch=launch)
        try:
            monitor.parents.update({11: 10, 12: 10})
            monitor.record_exec(11, 10, digest, actual)
            self.assertEqual(monitor.client_execs, 1)
            for pid, image, identity in (
                (11, digest, actual), (12, digest, (8, 10, *actual[2:])),
                (12, digest, (8, 9, 68, 0o100755)), (12, None, actual),
            ):
                with self.subTest(pid=pid, image=image, identity=identity):
                    with self.assertRaises(observer._Refused) as refusal:
                        monitor.record_exec(pid, 10, image, identity)
                    self.assertEqual(refusal.exception.status, observer.Refusal.IMAGE)
            self.assertEqual(monitor.client_execs, 1)
            monitor.record_exec(13, 10, digest, (8, 10, *actual[2:]))
            self.assertNotIn(13, monitor.installed)
            monitor.record_exec(12, 10, digest, actual)
            self.assertEqual(monitor.client_execs, 2)
            for pid in (14, 15, 16):
                monitor.parents[pid] = 10
                monitor.record_exec(pid, 10, digest, actual)
            monitor.parents[17] = 10
            with self.assertRaises(observer._Refused) as refusal:
                monitor.record_exec(17, 10, digest, actual)
            self.assertEqual(refusal.exception.status, observer.Refusal.BUDGET)
            self.assertEqual(monitor.client_execs, 5)
        finally:
            monitor.close()

    def test_early_relay_eof_preserves_the_observers_forbidden_executor_role(self):
        stream = mock.Mock()
        stream.recv.return_value = b""
        process = mock.Mock()
        process.wait.return_value = 81
        stage = controller.InstalledStageController(
            stream, process, Path("/installed/slug"), Path("/private/base"), None,
        )
        with self.assertRaises(controller.InstalledStageObserverError) as refused:
            stage.run(["build", "//:root"], timeout=1, max_bytes=8)
        self.assertEqual(refused.exception.status, 81)
        self.assertEqual(refused.exception.matched_roles, ("cargo",))
