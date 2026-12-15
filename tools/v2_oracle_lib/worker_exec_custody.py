"""Qualification-only Linux x86-64 NativeLink executable observation."""
from __future__ import annotations

from array import array
from contextlib import suppress
from dataclasses import dataclass, field
import ctypes
import errno
from enum import IntEnum
import hashlib
import os
import platform
import re
import select
import signal
import socket
import struct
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
DETACH, GETREGS, SETREGS = 17, 12, 13
SECCOMP_EVENT, TRACE_SECCOMP = 7, 0x80
SYS_PTRACE, SYS_FORK, SYS_CLONE3 = 101, 57, 435
SELECTED_PTRACE_TRACE, SELECTED_CLONE3_TRACE = 0x5350, 0x534C
SELECTED_PTRACE = {2, 24, 0x4200, 0x4201, 0x4202, 0x420E, 0x420F}
# MAX_PAYLOAD_TASKS in the inner selected supervisor.
MAX_SELECTED_TASKS = 64
PROBE_EXIT_LOG = b"SLUG_NATIVELINK_PROBE_EXIT="
MAX_PROC_RECORD = 16 << 10
CUSTODY_MAGIC = b"SLUGCUST"
ARM, ARM_ACK, CLOSE, CLOSE_ACK = 4, 5, 6, 7
CUSTODY_HEADER = struct.Struct(">8sB16sQB")
CUSTODY_IMAGE = struct.Struct(">QQQI")
CREDENTIALS = struct.Struct("iII")
FD_BYTES = array("i").itemsize
SELECTED_MODES = {11, 13, 14}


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
    def __init__(self, status, detail=None):
        self.status = status
        self.detail = detail


def parse_digest(value):
    match = re.fullmatch(r"([0-9a-f]{64})/([1-9][0-9]{0,8})", value)
    if match is None or not 64 <= int(match[2]) <= MAX_IMAGE:
        raise ValueError("invalid worker executable pin")
    return match[1], int(match[2])


def check_installed_launch(launch):
    if (type(launch) is not tuple or len(launch) != 3
            or any(type(value) is not int for value in launch)
            or not 0 <= launch[0] < 1 << 64 or not 0 < launch[1] < 1 << 64
            or not 0 <= launch[2] <= 0o7777 or not launch[2] & 0o111):
        raise ValueError("invalid installed stage launch identity")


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


def _install_lineage_policy(libc, *, installed_stage=False):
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
    ]
    if installed_stage:
        trace = 0x7FF00000
        # The unique detached child must establish its own parent as tracer.
        # Already traced tasks cannot use TRACEME to change their tracer.
        ptrace_rows = []
        for offset in range(16, 48, 4):
            ptrace_rows.extend(((load, 0, 0, offset), (equal, 1, 0, 0),
                                (ret, 0, 0, trace | SELECTED_PTRACE_TRACE)))
        ptrace_rows.append((ret, 0, 0, allow))
        rows.extend(((equal, 0, len(ptrace_rows), SYS_PTRACE), *ptrace_rows,
                     (equal, 0, 1, SYS_CLONE3), (ret, 0, 0, trace | SELECTED_CLONE3_TRACE)))
    else:
        rows.extend(((equal, 0, 1, SYS_PTRACE), (ret, 0, 0, kill),
                     (equal, 0, 1, SYS_CLONE3), (ret, 0, 0, return_errno | errno.ENOSYS)))
    rows.extend((
        (equal, 0, 3, 56),                   # clone
        (load, 0, 0, 16),                    # low word of clone flags
        (any_set, 0, 1, 0x00800000),         # CLONE_UNTRACED bypasses fork events
        (ret, 0, 0, kill),
        (ret, 0, 0, allow),
    ))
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
        identity = before.st_dev, before.st_ino, before.st_size, before.st_mode
        if before.st_size not in sizes:
            return None, remaining, identity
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
        return (digest.hexdigest(), before.st_size), remaining, identity


def _root_retired(status, requested_shutdown):
    # Pinned NativeLink v1.7.1 exits with 143 after its SIGTERM handler
    # drains the scheduler and shutdown guards.
    return requested_shutdown and (
        os.WIFEXITED(status) and os.WEXITSTATUS(status) in (0, 128 + signal.SIGTERM)
        or os.WIFSIGNALED(status) and os.WTERMSIG(status) == signal.SIGTERM
    )


def _proc_numbers(path, *keys):
    with open(path, "rb", buffering=0) as stream:
        data = stream.read(MAX_PROC_RECORD + 1)
    if len(data) > MAX_PROC_RECORD:
        raise _Refused(Refusal.BUDGET)
    fields = {}
    for line in data.splitlines():
        name, _, values = line.partition(b":")
        if name not in keys:
            continue
        words = values.split()
        if name in fields or not words or any(not word.isdigit() for word in words):
            raise _Refused(Refusal.LINEAGE)
        fields[name] = tuple(map(int, words))
    if fields.keys() != set(keys):
        raise _Refused(Refusal.LINEAGE)
    return [fields[key] for key in keys]


def _pidfd_ready(fd):
    poller = select.poll()
    poller.register(fd, select.POLLIN)
    return any(event & select.POLLIN for _, event in poller.poll(0))


@dataclass(slots=True)
class _SelectedHandoff:
    key: bytes
    init: int
    pidfd: int
    namespace_depth: int
    child: int | None = None
    child_fd: int | None = None
    detached: bool = False
    init_exited: bool = False
    closing: bool = False
    targets: dict[int, int] = field(default_factory=dict)

    def target(self, local_tid):
        def owns(host_tid):
            try:
                namespace, tracer = _proc_numbers(f"/proc/{host_tid}/status", b"NSpid", b"TracerPid")
            except FileNotFoundError:
                return False
            # Only the exact nested tracer can have this relationship. ATTACH
            # and SEIZE are never admitted by the outer observer.
            return (tracer == (self.init,) and len(namespace) == self.namespace_depth
                    and namespace[0] == host_tid and namespace[-1] == local_tid)

        if local_tid in self.targets and owns(self.targets[local_tid]):
            return
        # Discover a new local TID from the detached child's kernel ancestry.
        pending = [self.child]
        seen = set()
        while pending:
            host = pending.pop()
            try:
                with os.scandir(f"/proc/{host}/task") as tasks:
                    for task in tasks:
                        tid = int(task.name)
                        if tid in seen:
                            raise _Refused(Refusal.LINEAGE)
                        if len(seen) == MAX_SELECTED_TASKS:
                            raise _Refused(Refusal.BUDGET)
                        seen.add(tid)
                        if owns(tid):
                            if len(self.targets) == MAX_SELECTED_TASKS:
                                self.targets.clear()
                            self.targets[local_tid] = tid
                            return
                        # A PID is at most ten decimal digits and a separator.
                        with open(f"{task.path}/children", "rb", buffering=0) as children:
                            data = children.read(11 * MAX_SELECTED_TASKS + 1)
                        if len(data) > 11 * MAX_SELECTED_TASKS:
                            raise _Refused(Refusal.BUDGET)
                        pending.extend(map(int, data.split()))
                        if len(pending) + len(seen) > MAX_SELECTED_TASKS:
                            raise _Refused(Refusal.BUDGET)
            except FileNotFoundError:
                continue
        raise _Refused(Refusal.LINEAGE)

    def close(self):
        if self.child_fd is not None:
            os.close(self.child_fd)
        os.close(self.pidfd)


class _InstalledStageChannel:
    # One stage observer and one continuously observed installed daemon.

    def __init__(self, image, *, launch=None):
        self.image = image
        self.launch = launch
        self.client_pids = set()
        self.client_execs = 0
        self.receiver, self.sender = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.receiver.setsockopt(socket.SOL_SOCKET, socket.SO_PASSCRED, 1)
        self.receiver.setblocking(False)
        self.installed = set()
        self.parents = {}
        self.images = {}
        self.daemon_tasks = set()
        self.selected = None
        self.used_handoffs = set()
        self.daemon = None
        self.daemon_fd = None
        self.retired = False
        self.exited = False
        self.eof = False

    def controller(self):
        self.receiver.close()
        self.sender.set_inheritable(True)
        os.environ["SLUG_QUALIFICATION_CUSTODY_FD"] = str(self.sender.fileno())

    def receive(self, live):
        if self.eof:
            return
        for _ in range(3):
            try:
                packet, control, flags, _ = self.receiver.recvmsg(
                    CUSTODY_HEADER.size + CUSTODY_IMAGE.size,
                    socket.CMSG_SPACE(CREDENTIALS.size) + socket.CMSG_SPACE(FD_BYTES),
                    socket.MSG_CMSG_CLOEXEC,
                )
            except BlockingIOError:
                return
            rights = array("i")
            creds = None
            valid = not flags & (socket.MSG_TRUNC | socket.MSG_CTRUNC)
            try:
                for level, kind, data in control:
                    if (level, kind) == (socket.SOL_SOCKET, socket.SCM_RIGHTS):
                        complete = len(data) - len(data) % FD_BYTES
                        rights.frombytes(data[:complete])
                        valid &= len(data) == complete
                    elif ((level, kind) == (socket.SOL_SOCKET, socket.SCM_CREDENTIALS)
                          and creds is None and len(data) == CREDENTIALS.size):
                        creds = CREDENTIALS.unpack(data)
                    else:
                        valid = False
                if not packet and not control and valid:
                    if self.selected is not None:
                        raise _Refused(Refusal.RETIREMENT)
                    self.eof = True
                    return
                if not valid or creds is None or len(packet) < 9:
                    raise _Refused(Refusal.STREAM)
                pid, uid, _ = creds
                if uid != os.geteuid():
                    raise _Refused(Refusal.PERMISSION)
                if (packet == b"SLUGCUST\x01" and not rights and self.daemon is None
                        and pid in live and pid in self.installed
                        and self.parents.get(pid) in self.installed):
                    self.daemon_fd = os.pidfd_open(pid)
                    self.daemon = pid
                    self.reply(b"SLUGCUST\x02")
                elif (packet == b"SLUGCUST\x03" and not rights and pid == self.daemon
                      and not self.retired and self.selected is None
                      and (pid in self.installed or self.exited)):
                    # The authenticated daemon may exit after queueing this.
                    self.retired = True
                elif (packet.startswith(CUSTODY_MAGIC) and pid == self.daemon
                      and pid in live and pid in self.installed and not self.retired):
                    self.selected_packet(packet, rights)
                else:
                    raise _Refused(Refusal.LINEAGE)
            finally:
                for fd in rights:
                    os.close(fd)

    def reply(self, packet):
        if self.receiver.send(packet) != len(packet):
            raise _Refused(Refusal.STREAM)

    def selected_packet(self, packet, rights):
        if len(packet) < CUSTODY_HEADER.size:
            raise _Refused(Refusal.STREAM)
        _, kind, _, _, mode = CUSTODY_HEADER.unpack_from(packet)
        if mode not in SELECTED_MODES:
            raise _Refused(Refusal.LINEAGE)
        key = packet[9:CUSTODY_HEADER.size]
        if kind == ARM:
            if len(packet) != CUSTODY_HEADER.size + CUSTODY_IMAGE.size or len(rights) != 1:
                raise _Refused(Refusal.STREAM)
            if self.selected is not None or key in self.used_handoffs:
                raise _Refused(Refusal.LINEAGE)
            if len(self.used_handoffs) == MAX_TASKS:
                raise _Refused(Refusal.BUDGET)
            fd = rights[0]
            signal.pidfd_send_signal(fd, 0)
            pids, = _proc_numbers(f"/proc/self/fdinfo/{fd}", b"Pid")
            if len(pids) != 1:
                raise _Refused(Refusal.LINEAGE)
            init = pids[0]
            if (init not in self.daemon_tasks or _pidfd_ready(fd)
                    or self.images.get(init) != CUSTODY_IMAGE.unpack_from(packet, CUSTODY_HEADER.size)):
                raise _Refused(Refusal.IMAGE)
            namespace, tracer, group = _proc_numbers(
                f"/proc/{init}/status", b"NSpid", b"TracerPid", b"Tgid",
            )
            if (len(namespace) < 2 or namespace[0] != init or namespace[-1] != 1
                    or tracer != (os.getpid(),) or group != (init,)):
                raise _Refused(Refusal.LINEAGE)
            self.selected = _SelectedHandoff(key, init, rights.pop(), len(namespace))
            self.used_handoffs.add(key)
            self.reply(CUSTODY_MAGIC + bytes([ARM_ACK]) + key)
        elif kind == CLOSE:
            if len(packet) != CUSTODY_HEADER.size or rights:
                raise _Refused(Refusal.STREAM)
            grant = self.selected
            if (grant is None or grant.key != key or not grant.detached or grant.closing
                    or not _pidfd_ready(grant.pidfd) or not _pidfd_ready(grant.child_fd)):
                raise _Refused(Refusal.RETIREMENT)
            grant.closing = True
            self.close_selected_if_ready()
        else:
            raise _Refused(Refusal.STREAM)

    def close_selected_if_ready(self):
        grant = self.selected
        if grant.closing and grant.init_exited:
            self.reply(CUSTODY_MAGIC + bytes([CLOSE_ACK]) + grant.key)
            grant.close()
            self.selected = None

    def born(self, child, parent):
        self.parents[child] = parent
        if parent == self.daemon or parent in self.daemon_tasks:
            self.daemon_tasks.add(child)

    def record_exec(self, tid, root, digest, identity):
        actual_launch = (*identity[:2], stat.S_IMODE(identity[3]))
        admitted = digest == self.image and (self.launch is None or actual_launch == self.launch)
        if self.launch is not None and self.parents.get(tid) == root:
            # The controller only launches the stage's public Slug commands.
            # Refuse before resuming a foreign or re-executed client image.
            if not admitted or tid in self.client_pids:
                raise _Refused(Refusal.IMAGE)
            if self.client_execs == 5:  # Two Builds and three graph commands.
                raise _Refused(Refusal.BUDGET)
            self.client_pids.add(tid)
            self.client_execs += 1
        self.images[tid] = identity
        self.installed.discard(tid)
        if admitted:
            self.installed.add(tid)

    def forget(self, tid):
        self.client_pids.discard(tid)
        self.parents.pop(tid, None)
        self.images.pop(tid, None)
        self.daemon_tasks.discard(tid)
        self.installed.discard(tid)

    def close_proof(self, live):
        self.receive(live)
        if (self.daemon is None or self.selected is not None
                or not self.retired or not self.exited or not self.eof
                or not _pidfd_ready(self.daemon_fd)):
            raise _Refused(Refusal.RETIREMENT)
        if self.launch is not None and not self.client_execs:
            raise _Refused(Refusal.RETIREMENT)
        print(f"INSTALLED_STAGE_CUSTODY_PEER={self.daemon}")
        if self.launch is not None:
            print(f"INSTALLED_STAGE_CUSTODY_CLIENTS={self.client_execs}")

    def close(self):
        if self.selected is not None:
            try:
                with suppress(ProcessLookupError):
                    signal.pidfd_send_signal(self.selected.pidfd, signal.SIGKILL)
            finally:
                self.selected.close()
                self.selected = None
        if self.daemon_fd is not None:
            os.close(self.daemon_fd)
            self.daemon_fd = None
        self.receiver.close()
        self.sender.close()


def _trace(argv, worker, pins, *, foreground=False, installed_stage=None,
           installed_launch=None, probe=None):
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

    def registers(tid):
        # Linux x86-64 struct user_regs_struct.
        regs = (ctypes.c_ulonglong * 27)()
        trace(GETREGS, tid, ctypes.byref(regs))
        return regs

    # The worker process tree cannot access the monitor through /proc.
    _check(libc.prctl(4, 0, 0, 0, 0))  # PR_SET_DUMPABLE
    watched_signals = {signal.SIGCHLD, signal.SIGTERM, signal.SIGINT}
    previous_mask = signal.pthread_sigmask(signal.SIG_BLOCK, watched_signals)
    monitor_pid = os.getpid()
    stage = _InstalledStageChannel(installed_stage, launch=installed_launch) if installed_stage else None
    root = os.fork()
    if not root:
        try:
            _check(libc.prctl(1, signal.SIGKILL, 0, 0, 0))  # PR_SET_PDEATHSIG
            if os.getppid() != monitor_pid:
                os._exit(127)
            if probe is not None:
                os.close(probe[0])
            _check(libc.prctl(4, 1, 0, 0, 0))
            trace(TRACE_ME)
            _install_lineage_policy(libc, installed_stage=stage is not None)
            if stage is not None:
                stage.controller()
            os.kill(os.getpid(), signal.SIGSTOP)
            signal.pthread_sigmask(signal.SIG_SETMASK, previous_mask)
            signal.signal(signal.SIGPIPE, signal.SIG_DFL)
            signal.signal(signal.SIGXFSZ, signal.SIG_DFL)
            os.execv(argv[0], argv)
        finally:
            os._exit(127)
    if stage is not None:
        stage.sender.close()
    try:
        root_fd = os.pidfd_open(root)
    except OSError:
        os.kill(root, signal.SIGKILL)
        if stage is not None:
            stage.close()
        raise
    try:
        _, status = os.waitpid(root, 0)
        if not os.WIFSTOPPED(status) or os.WSTOPSIG(status) != signal.SIGSTOP:
            raise _Refused(Refusal.STARTUP)
        trace(SET_OPTIONS, root, TRACE_OPTIONS | (TRACE_SECCOMP if stage is not None else 0))
        trace(CONT, root)

        live = {root}

        def start_child(tid):
            grant = stage.selected if stage is not None else None
            if grant is None or grant.child != tid:
                trace(CONT, tid)
                return
            namespace, parent, tracer = _proc_numbers(
                f"/proc/{tid}/status", b"NSpid", b"PPid", b"TracerPid",
            )
            if (len(namespace) != grant.namespace_depth or namespace[0] != tid or namespace[-1] <= 1
                    or parent != (grant.init,) or tracer != (monitor_pid,) or grant.detached):
                raise _Refused(Refusal.LINEAGE)
            grant.child_fd = os.pidfd_open(tid)
            if _pidfd_ready(grant.child_fd):
                raise _Refused(Refusal.LINEAGE)
            grant.targets[namespace[-1]] = tid
            trace(DETACH, tid)
            live.remove(tid)
            stage.forget(tid)
            grant.detached = True
            trace(CONT, grant.init)

        newborn = set()
        early_stops = set()
        matches, remaining, events = 0, MAX_HASH_BYTES, 0
        forbidden_sizes = {size for _, size in pins.values()}
        observed_sizes = forbidden_sizes | ({stage.image[1]} if stage is not None else set())
        probe_children = set()
        probe_exits = 0
        if probe is not None:
            observed_sizes.add(probe[1][1])
        started = False
        retiring = False
        root_retired = False
        deadline = time.monotonic() + 8 * 60 * 60
        while True:
            if stage is not None:
                stage.receive(live)
            left = deadline - time.monotonic()
            if left <= 0:
                raise _Refused(Refusal.BUDGET)
            try:
                tid, status = os.waitpid(-1, WAIT_WALL | os.WNOHANG)
            except ChildProcessError:
                if live or newborn or early_stops or not started or not root_retired:
                    raise _Refused(Refusal.RETIREMENT)
                if stage is not None:
                    stage.close_proof(live)
                if probe is not None and not matches:
                    if probe_children or os.write(probe[0], bytes([0x80 | probe_exits])) != 1:
                        raise _Refused(Refusal.STREAM)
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
                            start_child(tid)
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
                        grant = stage.selected if stage is not None else None
                        selected = grant is not None and tid == grant.init
                        if selected:
                            if grant.child is not None or event != 1 or registers(tid)[15] != SYS_FORK:
                                raise _Refused(Refusal.LINEAGE)
                            grant.child = child
                        live.add(child)
                        if stage is not None:
                            stage.born(child, tid)
                        if child in early_stops:
                            early_stops.remove(child)
                            start_child(child)
                        else:
                            newborn.add(child)
                        if not selected:
                            trace(CONT, tid)
                    elif event == SECCOMP_EVENT and stage is not None:
                        regs = registers(tid)
                        number, request, target = regs[15], regs[14], regs[13]
                        tag = event_tid(tid)
                        if number == SYS_CLONE3 and tag == SELECTED_CLONE3_TRACE:
                            # Preserve the ENOSYS fallback for outer-traced
                            # tasks. The detached group checks this same tag
                            # in its own selected syscall state machine.
                            regs[15] = ctypes.c_ulonglong(-1).value
                            trace(SETREGS, tid, ctypes.byref(regs))
                        else:
                            grant = stage.selected
                            if (number != SYS_PTRACE or tag != SELECTED_PTRACE_TRACE
                                    or grant is None or tid != grant.init or not grant.detached
                                    or request not in SELECTED_PTRACE or not 1 < target <= 0x7FFFFFFF):
                                raise _Refused(Refusal.LINEAGE)
                            if request == SET_OPTIONS and regs[7] != (TRACE_OPTIONS | TRACE_SECCOMP | 1):
                                raise _Refused(Refusal.LINEAGE)
                            grant.target(target)
                        trace(CONT, tid)
                    elif event == EXEC_EVENT:
                        if event_tid(tid) != tid:
                            raise _Refused(Refusal.LINEAGE)
                        if stage is not None and (tid == stage.daemon
                                or stage.selected is not None and tid == stage.selected.init):
                            raise _Refused(Refusal.IMAGE)
                        if tid == root:
                            actual, remaining, _ = _image_digest(tid, {worker[1]}, remaining)
                            if started or actual != worker:
                                raise _Refused(Refusal.IMAGE)
                            started = True
                        else:
                            actual, remaining, identity = _image_digest(tid, observed_sizes, remaining)
                            if probe is not None:
                                _, expected, launch = probe
                                if (actual != expected
                                        or (*identity[:2], stat.S_IMODE(identity[3])) != launch
                                        or tid in probe_children
                                        or probe_exits + len(probe_children) == 2):
                                    raise _Refused(Refusal.IMAGE)
                                probe_children.add(tid)
                            if stage is not None:
                                stage.record_exec(tid, root, actual, identity)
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
                    if tid in probe_children:
                        if not os.WIFEXITED(status) or os.WEXITSTATUS(status) != 1:
                            raise _Refused(Refusal.RETIREMENT)
                        probe_children.remove(tid)
                        probe_exits += 1
                        # Order the worker's Start row and the traced exit on
                        # their shared log pipe. Only the private FD authenticates
                        # the ordinal received by the parent.
                        fence = PROBE_EXIT_LOG + bytes([ord("0") + probe_exits]) + b"\n"
                        if (os.write(1, fence) != len(fence)
                                or os.write(probe[0], bytes([probe_exits])) != 1):
                            raise _Refused(Refusal.STREAM)
                    if stage is not None:
                        if tid == stage.daemon:
                            if tid not in stage.installed:
                                raise _Refused(Refusal.IMAGE)
                            if not os.WIFEXITED(status) or os.WEXITSTATUS(status) != 0:
                                raise _Refused(
                                    Refusal.RETIREMENT,
                                    f"installed daemon exit status {os.waitstatus_to_exitcode(status)}",
                                )
                            stage.exited = True
                        if stage.selected is not None and tid == stage.selected.init:
                            grant = stage.selected
                            if (not grant.detached or not os.WIFEXITED(status)
                                    or os.WEXITSTATUS(status) != 0):
                                raise _Refused(Refusal.RETIREMENT)
                            grant.init_exited = True
                            stage.close_selected_if_ready()
                        stage.forget(tid)

            if not tid or events % 64 == 0:
                # The daemon can wait for a custody reply without a ptrace
                # event or SIGCHLD.
                wait = min(left, 0.01) if stage is not None and not stage.retired else left
                pending = signal.sigtimedwait(watched_signals, 0.0 if tid else wait)
                if pending is not None and pending.si_signo in (signal.SIGTERM, signal.SIGINT):
                    if not retiring:
                        signal.pidfd_send_signal(root_fd, signal.SIGTERM)
                        retiring = True
                        deadline = min(deadline, time.monotonic() + 4)
    finally:
        with suppress(ProcessLookupError):
            signal.pidfd_send_signal(root_fd, signal.SIGKILL)
        os.close(root_fd)
        if stage is not None:
            stage.close()


def _main(*, foreground=False, installed_stage=False, installed_launch=None):
    try:
        delimiter = sys.argv.index("--")
        pin_args = sys.argv[2:delimiter]
        probe = None
        if pin_args and pin_args[-1].startswith("--probe-exit="):
            if foreground or installed_stage:
                raise ValueError("probe exit custody is restricted to the NativeLink worker")
            fields = pin_args.pop().removeprefix("--probe-exit=").split(":")
            if len(fields) != 5:
                raise ValueError("invalid probe exit custody")
            fd, dev, ino, mode = map(int, fields[:4])
            launch = (dev, ino, mode)
            check_installed_launch(launch)
            if fd < 3 or not stat.S_ISFIFO(os.fstat(fd).st_mode):
                raise ValueError("invalid probe receipt pipe")
            probe = (fd, parse_digest(fields[4]), launch)
        worker, pins = parse_pins(pin_args, sys.argv[1])
        argv = sys.argv[delimiter + 1:]
        valid_argv = 2 <= len(argv) <= 8 if foreground else len(argv) == 2
        if not pins or not valid_argv or not os.path.isabs(argv[0]):
            raise ValueError("invalid executable custody arguments")
        if installed_stage and not foreground:
            raise ValueError("installed custody needs a foreground controller")
        stage_image = parse_digest(argv[-1]) if installed_stage else None
        if installed_launch is not None:
            if stage_image is None:
                raise ValueError("installed launch identity requires installed custody")
            check_installed_launch(installed_launch)
        match = _trace(argv, worker, pins, foreground=foreground, installed_stage=stage_image,
                       installed_launch=installed_launch, probe=probe)
        return MATCH_EXIT + match if match else 0
    except _Refused as error:
        if error.detail is not None:
            print(error.detail, file=sys.stderr)
        return error.status
    except OSError as error:
        return Refusal.PERMISSION if error.errno in (errno.EPERM, errno.EACCES) else Refusal.KERNEL
    except (IndexError, ValueError):
        return Refusal.CONFIGURATION


if __name__ == "__main__":
    raise SystemExit(_main())
