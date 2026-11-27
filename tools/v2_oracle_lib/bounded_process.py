"""Run a POSIX fixture command with a deadline and bounded output streams."""

from __future__ import annotations

from collections.abc import Callable
from contextlib import ExitStack
import math
import os
from pathlib import Path
import selectors
import signal
import subprocess
import time


def _save_logs(prefix: Path | None, output: dict[str, bytearray]) -> None:
    if prefix is not None:
        for stream, data in output.items():
            Path(f"{prefix}.{stream}").write_bytes(data)


def capture(
    argv: list[str],
    *,
    cwd: Path,
    timeout: float,
    max_bytes: int = 64 * 1024,
    log_prefix: Path | None = None,
    observe: Callable[[int], None] | None = None,
    observe_interval: float = 0.005,
) -> subprocess.CompletedProcess[bytes]:
    """Retain up to max_bytes per stream, including in optional failure logs.

    On Linux, an optional prompt observer receives the unreaped direct child PID
    at the first available tick and until pidfd exit notification.
    """
    if timeout <= 0 or max_bytes < 0:
        raise ValueError("invalid fixture command bounds")
    if observe is not None:
        if not math.isfinite(observe_interval) or observe_interval <= 0:
            raise ValueError("invalid fixture observation interval")
        if not hasattr(os, "pidfd_open"):
            raise ValueError("fixture process observation requires Linux pidfd support")
    deadline = time.monotonic() + timeout
    with subprocess.Popen(
        argv,
        cwd=cwd,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
    ) as process:
        output = {"stdout": bytearray(), "stderr": bytearray()}
        try:
            with ExitStack() as descriptors, selectors.DefaultSelector() as reads:
                reads.register(process.stdout, selectors.EVENT_READ, "stdout")
                reads.register(process.stderr, selectors.EVENT_READ, "stderr")
                next_observation = time.monotonic()
                if observe is not None:
                    pidfd = os.pidfd_open(process.pid)
                    descriptors.callback(os.close, pidfd)
                    reads.register(pidfd, selectors.EVENT_READ)
                while reads.get_map():
                    now = time.monotonic()
                    remaining = deadline - now
                    if remaining <= 0:
                        raise subprocess.TimeoutExpired(argv, timeout)
                    if observe is not None:
                        remaining = min(remaining, max(0, next_observation - now))
                    for key, _ in reads.select(remaining):
                        if key.data is None:
                            reads.unregister(key.fileobj)
                            observe = None
                            continue
                        stream = output[key.data]
                        available = max_bytes - len(stream)
                        chunk = os.read(key.fd, min(64 * 1024, available + 1))
                        if not chunk:
                            reads.unregister(key.fileobj)
                        elif len(chunk) > available:
                            stream.extend(chunk[:available])
                            raise RuntimeError(f"fixture command {key.data} exceeded {max_bytes} bytes")
                        else:
                            stream.extend(chunk)
                    if observe is not None and next_observation <= (now := time.monotonic()) < deadline:
                        observe(process.pid)
                        next_observation = now + observe_interval
            stdout = bytes(output["stdout"])
            stderr = bytes(output["stderr"])
            code = process.wait(timeout=max(0, deadline - time.monotonic()))
        except BaseException as error:
            # The unreaped child still owns its process group identity.
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                _save_logs(log_prefix, output)
            except OSError as log_error:
                error.add_note(f"saving fixture logs: {log_error}")
            raise
        _save_logs(log_prefix, output)
    return subprocess.CompletedProcess(argv, code, stdout, stderr)
