"""Run a focused validation command and discard its scratch and bounded logs."""

from __future__ import annotations

import argparse
from collections.abc import Callable, Iterator
from contextlib import contextmanager
import ctypes
import fcntl
import hashlib
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

from tools.v2_oracle_lib.bounded_process import capture


REPO_ROOT = Path(__file__).resolve().parents[2]
PR_SET_CHILD_SUBREAPER = 36
PR_GET_CHILD_SUBREAPER = 37
CHILDREN = Path("/proc/thread-self/children")


@contextmanager
def terminating_signals() -> Iterator[None]:
    signals = (signal.SIGINT, signal.SIGTERM)
    previous = {signum: signal.getsignal(signum) for signum in signals}

    def interrupt(signum: int, _frame: object) -> None:
        for handled in signals:
            signal.signal(handled, signal.SIG_IGN)
        raise SystemExit(128 + signum)

    try:
        for signum in signals:
            signal.signal(signum, interrupt)
        yield
    finally:
        for signum, handler in previous.items():
            signal.signal(signum, handler)


@contextmanager
def scratch_directory(
    parent: Path, min_free_bytes: int = 0, *, checkout: Path = REPO_ROOT,
    retain: Callable[[], bool] | None = None,
) -> Iterator[Path]:
    """Reserve the checkout's only validation scratch slot."""
    checkout = checkout.resolve(strict=True)
    parent = parent.resolve(strict=True)
    if not parent.is_dir() or parent.is_relative_to(checkout):
        raise ValueError("scratch parent must be a directory outside the checkout")

    lock = os.open(checkout, os.O_RDONLY | os.O_DIRECTORY)
    try:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as exc:
            raise RuntimeError("another V2 validation is already using this checkout") from exc

        free = shutil.disk_usage(parent).free
        if free < min_free_bytes:
            raise ValueError(f"scratch parent has {free} bytes free, needs {min_free_bytes}")

        checkout_tag = hashlib.blake2s(os.fsencode(checkout), digest_size=4).hexdigest()
        prefix = f"sv2-{checkout_tag}-"
        reservation = parent / f".sv2-{checkout_tag}.active"
        try:
            marker = os.open(reservation, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        except FileExistsError as exc:
            raise RuntimeError(f"validation scratch is still reserved by {reservation}") from exc

        scratch = None
        try:
            with os.fdopen(marker, "w", encoding="utf-8") as record:
                # A hard interruption can leave a root before its path is recorded.
                abandoned = next(parent.glob(f"{prefix}*"), None)
                if abandoned is not None:
                    raise RuntimeError(f"validation scratch still exists at {abandoned}")
                # A custody caller may still hold the checkout's original
                # output entry here. Never run automatic deletion in that case.
                options = {} if retain is None else {"delete": False}
                temporary = tempfile.TemporaryDirectory(prefix=prefix, dir=parent, **options)
                with temporary as directory:
                    scratch = Path(directory)
                    try:
                        record.write(f"{scratch}\n")
                        record.flush()
                        yield scratch
                    finally:
                        if retain is not None and not retain():
                            temporary.cleanup()
        finally:
            if scratch is None or not scratch.exists():
                reservation.unlink()
    finally:
        os.close(lock)


def scratch_env(root: Path) -> dict[str, str]:
    return {**os.environ, "TMPDIR": str(root), "TEST_TMPDIR": str(root)}


def _reap_children() -> None:
    deadline = time.monotonic() + 3
    while True:
        try:
            while os.waitpid(-1, os.WNOHANG)[0]:
                pass
        except ChildProcessError:
            return
        for pid in CHILDREN.read_text().split():
            # An unreaped child keeps its PID reserved for this sole waiter.
            try:
                os.kill(int(pid), signal.SIGKILL)
            except ProcessLookupError:
                pass
        if time.monotonic() >= deadline:
            raise RuntimeError("validation children did not exit during cleanup")
        time.sleep(0.01)


@contextmanager
def supervised_children(*, on_reaped: Callable[[], None] | None = None) -> Iterator[None]:
    """Reap this command's descendants before its caller retires their scratch."""
    if sys.platform != "linux":
        yield
        return

    if CHILDREN.read_text().split():
        raise RuntimeError("validation supervisor already has child processes")
    libc = ctypes.CDLL(None, use_errno=True)

    def prctl(option: int, value: int) -> None:
        word = ctypes.c_ulong
        if libc.prctl(option, word(value), word(0), word(0), word(0)) == -1:
            error = ctypes.get_errno()
            raise OSError(error, os.strerror(error))

    previous = ctypes.c_int()
    prctl(PR_GET_CHILD_SUBREAPER, ctypes.addressof(previous))
    previous_sigchld = signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    try:
        prctl(PR_SET_CHILD_SUBREAPER, 1)
        try:
            yield
        finally:
            try:
                _reap_children()
                if on_reaped is not None:
                    on_reaped()
            finally:
                prctl(PR_SET_CHILD_SUBREAPER, previous.value)
    finally:
        signal.signal(signal.SIGCHLD, previous_sigchld)


@contextmanager
def supervised_scratch_directory(parent: Path, min_free_bytes: int = 0) -> Iterator[Path]:
    """Own scratch and descendants of a standalone validation runner."""
    with terminating_signals(), scratch_directory(parent, min_free_bytes) as root, supervised_children():
        yield root


def _write_logs(prefix: Path) -> None:
    for suffix, stream in (("stdout", sys.stdout), ("stderr", sys.stderr)):
        path = prefix.with_suffix(f".{suffix}")
        if path.exists():
            stream.buffer.write(path.read_bytes())
            stream.buffer.flush()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, epilog=(
        "Use TMPDIR for temporary data and leave Cargo's target directory outside it. "
        "On Linux, detached descendants are reaped before temporary files are removed. "
        "Elsewhere the command must clean up its children."
    ))
    parser.add_argument("--scratch-dir", type=Path, default=Path(tempfile.gettempdir()))
    parser.add_argument("--min-free-bytes", type=int, default=0)
    parser.add_argument("--max-disk-growth-bytes", type=int, metavar="BYTES",
                        help="stop if observed usage on the scratch filesystem grows past this budget")
    parser.add_argument("--timeout", type=int, required=True, metavar="SECONDS")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command
    if command[:1] == ["--"]:
        command = command[1:]
    if not command or args.min_free_bytes < 0 or args.timeout <= 0:
        parser.error("expected a command, a positive timeout, and nonnegative free bytes")
    if args.max_disk_growth_bytes is not None and args.max_disk_growth_bytes <= 0:
        parser.error("disk growth budget must be positive")

    try:
        with supervised_scratch_directory(args.scratch_dir, args.min_free_bytes) as root:
            logs = root / "command"
            growth = None if args.max_disk_growth_bytes is None else (root, args.max_disk_growth_bytes)
            try:
                result = capture(command, cwd=Path.cwd(), timeout=args.timeout,
                                 log_prefix=logs, env=scratch_env(root), disk_growth=growth)
            finally:
                _write_logs(logs)
    except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as exc:
        print(f"scoped validation: {exc}", file=sys.stderr)
        return 1
    return result.returncode if result.returncode >= 0 else 128 - result.returncode


if __name__ == "__main__":
    raise SystemExit(main())
