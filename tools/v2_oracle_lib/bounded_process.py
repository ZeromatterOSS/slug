"""Run a POSIX fixture command with a deadline and bounded output streams."""

from __future__ import annotations

from collections.abc import Mapping
import os
from pathlib import Path
import selectors
import shutil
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
    max_bytes: int = 16 * 1024,
    log_prefix: Path | None = None,
    env: Mapping[str, str] | None = None,
    disk_growth: tuple[Path, int] | None = None,
) -> subprocess.CompletedProcess[bytes]:
    """Bound output per stream and optionally watch free space on a filesystem."""
    if timeout <= 0 or max_bytes < 0 or (disk_growth is not None and disk_growth[1] <= 0):
        raise ValueError("invalid fixture command bounds")
    deadline = time.monotonic() + timeout
    if disk_growth is not None:
        disk_path, allowance = disk_growth
        free_start = shutil.disk_usage(disk_path).free
    next_check = 0.0

    def check_disk() -> None:
        consumed = free_start - shutil.disk_usage(disk_path).free
        if consumed > allowance:
            raise RuntimeError(
                f"fixture filesystem at {disk_path} used {consumed} more bytes, "
                f"exceeding its {allowance}-byte growth budget"
            )

    def remaining_time() -> float:
        nonlocal next_check
        now = time.monotonic()
        if disk_growth is not None and now >= next_check:
            check_disk()
            next_check = now + 0.25
        remaining = deadline - now
        if remaining <= 0:
            raise subprocess.TimeoutExpired(argv, timeout)
        return min(remaining, next_check - now) if disk_growth is not None else remaining

    with subprocess.Popen(
        argv,
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
    ) as process:
        output = {"stdout": bytearray(), "stderr": bytearray()}
        try:
            with selectors.DefaultSelector() as reads:
                reads.register(process.stdout, selectors.EVENT_READ, "stdout")
                reads.register(process.stderr, selectors.EVENT_READ, "stderr")
                while reads.get_map():
                    for key, _ in reads.select(remaining_time()):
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
            stdout = bytes(output["stdout"])
            stderr = bytes(output["stderr"])
            while True:
                try:
                    code = process.wait(timeout=remaining_time())
                    break
                except subprocess.TimeoutExpired:
                    if disk_growth is None:
                        raise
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
        if disk_growth is not None:
            check_disk()
    return subprocess.CompletedProcess(argv, code, stdout, stderr)
