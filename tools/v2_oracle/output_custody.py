"""Own the checkout's physical bazel-out during supervised bootstrap stages.

After a hard interruption, keep the scratch directory and its reservation.
The checkout lock serializes this harness. Keep ordinary checkout writers
stopped too, and require positive retirement of the interrupted supervisor's
descendants before recovery. Retain the scratch if retirement is uncertain.

The journal pins the checkout, scratch and both entries by device, inode and
kind, using lstat for a symlink. When the stage is active, the exchange slot
holds the original user entry, or is absent if there was no original. Before
installation and after restoration, the slot holds the stage directory.
Under the checkout lock, recovery may reverse the exact active pair with an
exchange (or a no-replace move if the slot is absent). Verify the restored
pair and sync both parents before retiring the journal. Any other identity
or unknown state requires investigation. Recovery never purges scratch.
"""

from __future__ import annotations

from contextlib import ExitStack, contextmanager
import ctypes
import errno
import json
import os
from pathlib import Path
import stat
import sys

from tools.v2_oracle.scoped_run import scratch_directory, supervised_children, terminating_signals

OUTPUT = "bazel-out"
JOURNAL = "bazel-out.recovery.json"
RENAME_NOREPLACE = 1
RENAME_EXCHANGE = 2
DIRECTORY_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC


def _identity(info: os.stat_result) -> tuple[int, int, int]:
    return info.st_dev, info.st_ino, stat.S_IFMT(info.st_mode)


def _entry(parent: int, name: str) -> tuple[int, int, int] | None:
    try:
        return _identity(os.stat(name, dir_fd=parent, follow_symlinks=False))
    except FileNotFoundError:
        return None


def _rename(src_fd: int, src: str, dst_fd: int, dst: str, flags: int) -> None:
    try:
        rename = ctypes.CDLL(None, use_errno=True).renameat2
    except AttributeError as exc:
        raise OSError(errno.ENOSYS, "renameat2 is unavailable") from exc
    rename.argtypes = (ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint)
    rename.restype = ctypes.c_int
    if rename(src_fd, os.fsencode(src), dst_fd, os.fsencode(dst), flags) != 0:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error))


class CheckoutOutputCustody:
    def __init__(self, checkout: Path, scratch: Path) -> None:
        self.checkout = checkout
        self.scratch = scratch
        self.recovery_required = False

    @contextmanager
    def stage(self, name: str):
        """Install one fresh output directory. Retain it under scratch on exit."""
        if name not in ("stage1", "stage2") or self.recovery_required:
            raise ValueError("invalid or unretired bootstrap output stage")
        slot = f"{name}-outputs"
        reaped = False

        def retired() -> None:
            nonlocal reaped
            reaped = True

        with ExitStack() as handles:
            checkout = os.open(self.checkout, DIRECTORY_FLAGS)
            handles.callback(os.close, checkout)
            scratch = os.open(self.scratch, DIRECTORY_FLAGS)
            handles.callback(os.close, scratch)
            checkout_info, scratch_info = os.fstat(checkout), os.fstat(scratch)
            if checkout_info.st_dev != scratch_info.st_dev:
                raise ValueError("bootstrap output custody requires same-filesystem scratch")
            if scratch_info.st_uid != os.geteuid() or scratch_info.st_mode & 0o077:
                raise ValueError("bootstrap output custody requires private scratch")
            original = _entry(checkout, OUTPUT)
            if original is not None:
                if original[2] not in (stat.S_IFDIR, stat.S_IFLNK):
                    raise ValueError("unsupported existing bazel-out entry type")
                fd = os.open(OUTPUT, os.O_PATH | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=checkout)
                handles.callback(os.close, fd)
                if _identity(os.fstat(fd)) != original:
                    raise RuntimeError("existing bazel-out changed during pinning")
            flags = RENAME_EXCHANGE if original is not None else RENAME_NOREPLACE

            try:
                with supervised_children(on_reaped=retired):
                    if _entry(scratch, JOURNAL) is not None:
                        raise RuntimeError("unretired bootstrap output custody journal")
                    os.mkdir(slot, mode=0o700, dir_fd=scratch)
                    stage_fd = os.open(slot, DIRECTORY_FLAGS, dir_fd=scratch)
                    handles.callback(os.close, stage_fd)
                    staged = _identity(os.fstat(stage_fd))
                    record = {
                        "version": 1,
                        "checkout": _identity(checkout_info),
                        "scratch": _identity(scratch_info),
                        "exchange_slot": slot,
                        "original": original,
                        "staged": staged,
                    }
                    data = (json.dumps(record, separators=(",", ":")) + "\n").encode("ascii")
                    if len(data) > 1024:
                        raise ValueError("bootstrap output custody journal exceeds its bound")
                    # Arm cleanup retention before the first operation that can
                    # displace the original entry. The durable record describes
                    # both pre- and post-exchange states without another write.
                    fd = os.open(
                        JOURNAL,
                        os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC,
                        0o600,
                        dir_fd=scratch,
                    )
                    with os.fdopen(fd, "wb") as journal:
                        journal.write(data)
                        journal.flush()
                        os.fsync(journal.fileno())
                    os.fsync(scratch)
                    self.recovery_required = True
                    if _entry(checkout, OUTPUT) != original or _entry(scratch, slot) != staged:
                        raise RuntimeError("bootstrap output identities changed before installation")
                    _rename(scratch, slot, checkout, OUTPUT, flags)
                    if _entry(checkout, OUTPUT) != staged or _entry(scratch, slot) != original:
                        raise RuntimeError("bootstrap output identities changed during installation")
                    os.fsync(checkout)
                    os.fsync(scratch)
                    yield self.checkout / OUTPUT
            finally:
                if self.recovery_required:
                    try:
                        if not reaped:
                            raise RuntimeError("bootstrap descendants were not retired")
                        live, parked = _entry(checkout, OUTPUT), _entry(scratch, slot)
                        if (live, parked) == (staged, original):
                            _rename(checkout, OUTPUT, scratch, slot, flags)
                        if (_entry(checkout, OUTPUT), _entry(scratch, slot)) != (original, staged):
                            raise RuntimeError("bootstrap output identities prevent exact restoration")
                        os.fsync(checkout)
                        os.fsync(scratch)
                        os.unlink(JOURNAL, dir_fd=scratch)
                        os.fsync(scratch)
                        self.recovery_required = False
                    except BaseException as error:
                        raise RuntimeError(
                            f"bazel-out custody requires recovery; preserve {self.scratch} "
                            f"and inspect {JOURNAL}"
                        ) from error


@contextmanager
def checkout_output_scratch(checkout: Path, parent: Path, min_free_bytes: int = 0):
    """Keep one recoverable scratch slot around sequential supervised stages."""
    if sys.platform != "linux" or sys.version_info < (3, 12):
        raise RuntimeError("bootstrap output custody requires Linux and Python 3.12")
    checkout = checkout.resolve(strict=True)
    custody = None

    def retain() -> bool:
        return custody is not None and custody.recovery_required

    with terminating_signals(), scratch_directory(
        parent, min_free_bytes, checkout=checkout, retain=retain
    ) as scratch:
        custody = CheckoutOutputCustody(checkout, scratch)
        yield custody
