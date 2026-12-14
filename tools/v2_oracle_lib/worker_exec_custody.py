"""Qualification-only Linux x86-64 NativeLink executable observation."""
from __future__ import annotations

from contextlib import suppress
import ctypes
import errno
from enum import IntEnum
import hashlib
import os
import platform
import re
import signal
import stat
import sys
import time


ROLES = {"cargo": 1, "bazel": 2}
MATCH_EXIT = 80
MAX_IMAGE = 256 << 20
MAX_HASH_BYTES = 1 << 30
MAX_EVENTS = 1 << 20
MAX_TASKS = 4096
WAIT_WALL = 0x40000000
TRACE_ME, CONT, SET_OPTIONS, GET_EVENT = 0, 7, 0x4200, 0x4201
BIRTH_EVENTS = (1, 2, 3)  # fork, vfork, clone
EXEC_EVENT = 4
TRACE_OPTIONS = 0x10001E  # EXITKILL and TRACEFORK/VFORK/CLONE/EXEC


class Refusal(IntEnum):
    CONFIGURATION = 84
    KERNEL = 85
    PERMISSION = 86
    LINEAGE = 87
    BUDGET = 88
    IMAGE = 89
    STARTUP = 90
    RETIREMENT = 91
    STREAM = 92


def refusal_reason(status):
    try:
        return Refusal(status).name.lower()
    except ValueError:
        return "supervisor exited without an observation result"


class _Refused(RuntimeError):
    def __init__(self, status):
        self.status = status


def parse_digest(value):
    match = re.fullmatch(r"([0-9a-f]{64})/([1-9][0-9]{0,8})", value)
    if match is None or not 64 <= int(match[2]) <= MAX_IMAGE:
        raise ValueError("invalid worker executable pin")
    return match[1], int(match[2])


def parse_pins(pins, worker_image_digest):
    if bool(pins) != (worker_image_digest is not None) or len(pins) > len(ROLES):
        raise ValueError("invalid worker executable pin inventory")
    worker = parse_digest(worker_image_digest) if pins else None
    result = {}
    for pin in pins:
        role, _, digest = pin.partition(":")
        if role not in ROLES or role in result:
            raise ValueError("invalid worker executable pin inventory")
        result[role] = parse_digest(digest)
    return worker, result


def _check(result):
    if result == -1:
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code))
    return result


def _install_lineage_policy(libc):
    class Instruction(ctypes.Structure):
        _fields_ = [("code", ctypes.c_ushort), ("jt", ctypes.c_ubyte),
                    ("jf", ctypes.c_ubyte), ("k", ctypes.c_uint)]

    class Program(ctypes.Structure):
        _fields_ = [("length", ctypes.c_ushort), ("code", ctypes.POINTER(Instruction))]

    load, equal, any_set, ret = 0x20, 0x15, 0x45, 0x06
    kill, allow, return_errno = 0x80000000, 0x7FFF0000, 0x00050000
    rows = [
        (load, 0, 0, 4),                     # seccomp_data.arch
        (equal, 1, 0, 0xC000003E),           # AUDIT_ARCH_X86_64
        (ret, 0, 0, kill),
        (load, 0, 0, 0),                     # seccomp_data.nr
        (any_set, 0, 1, 0x40000000),         # reject the x32 syscall ABI
        (ret, 0, 0, kill),
        (equal, 0, 1, 101),                  # ptrace: no nested tracer in this scope
        (ret, 0, 0, kill),
        (equal, 0, 1, 435),                  # clone3: force the libc clone fallback
        (ret, 0, 0, return_errno | errno.ENOSYS),
        (equal, 0, 3, 56),                   # clone
        (load, 0, 0, 16),                    # low word of clone flags
        (any_set, 0, 1, 0x00800000),         # CLONE_UNTRACED bypasses fork events
        (ret, 0, 0, kill),
        (ret, 0, 0, allow),
    ]
    filters = (Instruction * len(rows))(*(Instruction(*row) for row in rows))
    program = Program(len(rows), filters)
    _check(libc.prctl(38, 1, 0, 0, 0))  # PR_SET_NO_NEW_PRIVS
    _check(libc.prctl(22, 2, ctypes.byref(program), 0, 0))  # PR_SET_SECCOMP/FILTER


def _image_digest(tid, sizes, remaining):
    fd = os.open(f"/proc/{tid}/exe", os.O_RDONLY | os.O_CLOEXEC | os.O_NONBLOCK)
    with os.fdopen(fd, "rb", buffering=0) as stream:
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode):
            raise _Refused(Refusal.IMAGE)
        if before.st_size not in sizes:
            return None, remaining
        if before.st_size > remaining:
            raise _Refused(Refusal.BUDGET)
        remaining -= before.st_size
        digest = hashlib.sha256()
        left = before.st_size
        while left:
            block = stream.read(min(left, 1 << 20))
            if not block:
                raise _Refused(Refusal.IMAGE)
            digest.update(block)
            left -= len(block)
        after = os.fstat(fd)
        if stream.read(1) or (before.st_size, before.st_ctime_ns, before.st_mtime_ns) != (
            after.st_size, after.st_ctime_ns, after.st_mtime_ns
        ):
            raise _Refused(Refusal.IMAGE)
        return (digest.hexdigest(), before.st_size), remaining


def _root_retired(status, requested_shutdown):
    # Pinned NativeLink v1.7.1 exits with 143 after its SIGTERM handler
    # drains the scheduler and shutdown guards.
    return requested_shutdown and (
        os.WIFEXITED(status) and os.WEXITSTATUS(status) in (0, 128 + signal.SIGTERM)
        or os.WIFSIGNALED(status) and os.WTERMSIG(status) == signal.SIGTERM
    )


def _trace(argv, worker, pins, *, foreground=False):
    if sys.platform != "linux" or platform.machine() != "x86_64":
        raise _Refused(Refusal.CONFIGURATION)
    libc = ctypes.CDLL(None, use_errno=True)
    libc.ptrace.restype = ctypes.c_long

    def trace(request, tid=0, data=0):
        return _check(libc.ptrace(request, tid, None, data))

    def event_tid(tid):
        reported = ctypes.c_ulong()
        trace(GET_EVENT, tid, ctypes.byref(reported))
        if reported.value <= 0:
            raise _Refused(Refusal.LINEAGE)
        return reported.value

    # The worker process tree cannot access the monitor through /proc.
    _check(libc.prctl(4, 0, 0, 0, 0))  # PR_SET_DUMPABLE
    watched_signals = {signal.SIGCHLD, signal.SIGTERM, signal.SIGINT}
    previous_mask = signal.pthread_sigmask(signal.SIG_BLOCK, watched_signals)
    monitor_pid = os.getpid()
    root = os.fork()
    if not root:
        try:
            _check(libc.prctl(1, signal.SIGKILL, 0, 0, 0))  # PR_SET_PDEATHSIG
            if os.getppid() != monitor_pid:
                os._exit(127)
            _check(libc.prctl(4, 1, 0, 0, 0))
            trace(TRACE_ME)
            _install_lineage_policy(libc)
            os.kill(os.getpid(), signal.SIGSTOP)
            signal.pthread_sigmask(signal.SIG_SETMASK, previous_mask)
            signal.signal(signal.SIGPIPE, signal.SIG_DFL)
            signal.signal(signal.SIGXFSZ, signal.SIG_DFL)
            os.execv(argv[0], argv)
        finally:
            os._exit(127)
    try:
        root_fd = os.pidfd_open(root)
    except OSError:
        os.kill(root, signal.SIGKILL)
        raise
    try:
        _, status = os.waitpid(root, 0)
        if not os.WIFSTOPPED(status) or os.WSTOPSIG(status) != signal.SIGSTOP:
            raise _Refused(Refusal.STARTUP)
        trace(SET_OPTIONS, root, TRACE_OPTIONS)
        trace(CONT, root)

        live = {root}
        newborn = set()
        early_stops = set()
        matches, remaining, events = 0, MAX_HASH_BYTES, 0
        forbidden_sizes = {size for _, size in pins.values()}
        started = False
        retiring = False
        root_retired = False
        deadline = time.monotonic() + 8 * 60 * 60
        while True:
            left = deadline - time.monotonic()
            if left <= 0:
                raise _Refused(Refusal.BUDGET)
            try:
                tid, status = os.waitpid(-1, WAIT_WALL | os.WNOHANG)
            except ChildProcessError:
                if live or newborn or early_stops or not started or not root_retired:
                    raise _Refused(Refusal.RETIREMENT)
                return matches

            if tid:
                events += 1
                if events > MAX_EVENTS:
                    raise _Refused(Refusal.BUDGET)
                event = status >> 16
                if os.WIFSTOPPED(status):
                    sig = os.WSTOPSIG(status)
                    if event and sig != signal.SIGTRAP:
                        raise _Refused(Refusal.LINEAGE)
                    if tid not in live or tid in newborn:
                        if event or sig != signal.SIGSTOP or tid in early_stops:
                            raise _Refused(Refusal.LINEAGE)
                        if tid in newborn:
                            newborn.remove(tid)
                            trace(CONT, tid)
                        else:
                            if len(live) + len(early_stops) == MAX_TASKS:
                                raise _Refused(Refusal.BUDGET)
                            early_stops.add(tid)
                    elif event in BIRTH_EVENTS:
                        child = event_tid(tid)
                        if child in live:
                            raise _Refused(Refusal.LINEAGE)
                        if child not in early_stops and len(live) + len(early_stops) == MAX_TASKS:
                            raise _Refused(Refusal.BUDGET)
                        live.add(child)
                        if child in early_stops:
                            early_stops.remove(child)
                            trace(CONT, child)
                        else:
                            newborn.add(child)
                        trace(CONT, tid)
                    elif event == EXEC_EVENT:
                        if event_tid(tid) != tid:
                            raise _Refused(Refusal.LINEAGE)
                        if tid == root:
                            actual, remaining = _image_digest(tid, {worker[1]}, remaining)
                            if started or actual != worker:
                                raise _Refused(Refusal.IMAGE)
                            started = True
                        else:
                            actual, remaining = _image_digest(tid, forbidden_sizes, remaining)
                            for role, expected in pins.items():
                                if actual == expected:
                                    matches |= ROLES[role]
                        trace(CONT, tid)
                    elif event or sig in (signal.SIGSYS, signal.SIGSTOP, signal.SIGTSTP,
                                           signal.SIGTTIN, signal.SIGTTOU):
                        raise _Refused(Refusal.LINEAGE)
                    else:
                        trace(CONT, tid, sig)
                elif (tid not in live or tid in newborn
                      or not (os.WIFEXITED(status) or os.WIFSIGNALED(status))):
                    raise _Refused(Refusal.LINEAGE)
                else:
                    if os.WIFSIGNALED(status) and os.WTERMSIG(status) == signal.SIGSYS:
                        raise _Refused(Refusal.LINEAGE)
                    if tid == root:
                        if foreground:
                            root_retired = (
                                not retiring and os.WIFEXITED(status) and os.WEXITSTATUS(status) == 0
                            )
                        else:
                            root_retired = _root_retired(status, retiring)
                        if not root_retired:
                            raise _Refused(Refusal.RETIREMENT)
                    live.remove(tid)

            if not tid or events % 64 == 0:
                pending = signal.sigtimedwait(watched_signals, 0.0 if tid else left)
                if pending is not None and pending.si_signo in (signal.SIGTERM, signal.SIGINT):
                    if not retiring:
                        signal.pidfd_send_signal(root_fd, signal.SIGTERM)
                        retiring = True
                        deadline = min(deadline, time.monotonic() + 4)
    finally:
        with suppress(ProcessLookupError):
            signal.pidfd_send_signal(root_fd, signal.SIGKILL)
        os.close(root_fd)


def _main(*, foreground=False):
    try:
        delimiter = sys.argv.index("--")
        worker, pins = parse_pins(sys.argv[2:delimiter], sys.argv[1])
        argv = sys.argv[delimiter + 1:]
        valid_argv = 2 <= len(argv) <= 8 if foreground else len(argv) == 2
        if not pins or not valid_argv or not os.path.isabs(argv[0]):
            raise ValueError("invalid executable custody arguments")
        match = _trace(argv, worker, pins, foreground=foreground)
        return MATCH_EXIT + match if match else 0
    except _Refused as error:
        return error.status
    except OSError as error:
        return Refusal.PERMISSION if error.errno in (errno.EPERM, errno.EACCES) else Refusal.KERNEL
    except (IndexError, ValueError):
        return Refusal.CONFIGURATION


if __name__ == "__main__":
    raise SystemExit(_main())
