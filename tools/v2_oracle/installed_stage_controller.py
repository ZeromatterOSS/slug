"""Private foreground controller transport for one installed stage observer."""

from contextlib import contextmanager
from dataclasses import dataclass
import io
import json
import os
from pathlib import Path
import select
import socket
import struct
import subprocess
import sys
import time

from tools.v2_oracle_lib import worker_exec_custody
from tools.v2_oracle_lib.bounded_process import CaptureOutputLimit, capture


_REQUEST = struct.Struct(">I")
_REPLY = struct.Struct(">BiII")
_COMPLETED, _TIMEOUT, _STDOUT_LIMIT, _STDERR_LIMIT = range(4)
_MAX_REQUEST = 512 << 10
_MAX_CAPTURE = 64 << 20
_MAX_COMMAND_SECONDS = 8 * 60 * 60
_RELAY_SECONDS = 30
_RECEIPT = b"INSTALLED_STAGE_CUSTODY_PEER="
_CLIENTS = b"INSTALLED_STAGE_CUSTODY_CLIENTS="
_VERBS = ("build", "query", "cquery", "aquery")


class InstalledStageObserverError(RuntimeError):
    def __init__(self, status, phase):
        self.status = status
        mask = status - worker_exec_custody.MATCH_EXIT
        self.matched_roles = tuple(
            role for role, bit in worker_exec_custody.ROLES.items() if 1 <= mask <= 3 and mask & bit
        )
        self.reason = ", ".join(self.matched_roles) or worker_exec_custody.refusal_reason(status)
        super().__init__(f"installed stage observer refused {phase} ({self.reason})")


class _RelayClosed(RuntimeError):
    pass


def _remaining(deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("installed stage controller deadline expired")
    return remaining


def _read(stream, size, *, deadline=None, check=None, allow_eof=False):
    data = io.BytesIO()
    while size:
        timeout = None if deadline is None else _remaining(deadline)
        if check is not None:
            check()
            timeout = min(timeout, 0.25)
        stream.settimeout(timeout)
        try:
            block = stream.recv(min(size, 64 << 10))
        except TimeoutError:
            if check is None:
                raise
            continue
        if not block:
            if allow_eof and data.tell() == 0:
                return None
            raise _RelayClosed("installed stage controller reply ended early")
        data.write(block)
        size -= len(block)
    return data.getvalue()


def _request(args, timeout, max_bytes):
    if (not isinstance(args, list) or not args or args[0] not in _VERBS
            or any(not isinstance(word, str) or "\0" in word for word in args)
            or type(timeout) is not int or not 1 <= timeout <= _MAX_COMMAND_SECONDS
            or type(max_bytes) is not int or not 0 <= max_bytes <= _MAX_CAPTURE):
        raise ValueError("invalid installed stage command bounds")
    return args, timeout, max_bytes


def _serve(stream, binary, base, env, custody_fd):
    first = True
    try:
        while header := _read(stream, _REQUEST.size, allow_eof=True):
            size, = _REQUEST.unpack(header)
            if not 0 < size <= _MAX_REQUEST:
                raise ValueError("installed stage request exceeds its bound")
            args, timeout, max_bytes = _request(*json.loads(_read(stream, size)))
            if first and args[0] != "build":
                raise ValueError("installed stage must start with Build")
            child_env = dict(env, SLUG_QUALIFICATION_DAEMON_CUSTODY="1") if first else env
            try:
                result = capture(
                    [str(binary), f"--output_base={base}", *args],
                    cwd=Path.cwd(), env=child_env, stdin_fd=custody_fd,
                    timeout=timeout, max_bytes=max_bytes,
                )
                status, returncode = _COMPLETED, result.returncode
                out, err = result.stdout, result.stderr
            except subprocess.TimeoutExpired:
                status, returncode, out, err = _TIMEOUT, 0, b"", b""
            except CaptureOutputLimit as error:
                status = _STDOUT_LIMIT if error.stream == "stdout" else _STDERR_LIMIT
                returncode, out, err = 0, b"", b""
            finally:
                if custody_fd is not None:
                    os.close(custody_fd)
                    custody_fd = None
            first = False
            stream.settimeout(_RELAY_SECONDS)
            stream.sendall(_REPLY.pack(status, returncode, len(out), len(err)))
            stream.sendall(out)
            stream.sendall(err)
            del out, err
            if status == _COMPLETED:
                del result
    finally:
        if custody_fd is not None:
            os.close(custody_fd)


def _controller():
    # stdout belongs to the observer's retirement record. The private relay
    # arrives on stdin and each Slug client gets its own capture streams.
    os.dup2(2, 1, inheritable=False)
    base = Path(os.environ.pop("SLUG_STAGE_CONTROLLER_BASE"))
    custody_fd = int(os.environ.pop("SLUG_QUALIFICATION_CUSTODY_FD"))
    os.set_inheritable(custody_fd, False)
    with socket.socket(fileno=0) as stream:
        os.set_inheritable(stream.fileno(), False)
        _serve(stream, Path(sys.argv[1]), base, os.environ, custody_fd)


@dataclass(frozen=True, slots=True)
class InstalledStageRetirement:
    observer_pid: int
    daemon_pid: int
    clients: int


class InstalledStageController:
    def __init__(self, stream, process, binary, base, disk_growth):
        self._stream = stream
        self._process = process
        self._base = base
        self._prefix = [str(binary), f"--output_base={base}"]
        self._disk_growth = disk_growth
        self._usable = True
        self._peer = None
        self._clients = 0

    def sample(self, daemon):
        """Bind a live managed daemon checkpoint to this exact observer."""
        if not self._usable or daemon.base != self._base:
            raise RuntimeError("installed stage daemon belongs to a different controller scope")
        peer = daemon.sample_traced(self._process.pid)
        if self._peer is not None and self._peer != peer:
            raise RuntimeError("installed stage daemon changed observer peer")
        self._peer = peer
        return peer

    def run(self, args, *, timeout, max_bytes):
        request = json.dumps(_request(args, timeout, max_bytes), ensure_ascii=True).encode("ascii")
        if len(request) > _MAX_REQUEST or not self._usable:
            raise ValueError("installed stage controller cannot take this request")
        deadline = time.monotonic() + timeout + _RELAY_SECONDS
        check = None if self._disk_growth is None else self._disk_growth.check
        if check is not None:
            check()
        self._usable = False
        self._stream.settimeout(min(_RELAY_SECONDS, _remaining(deadline)))
        try:
            self._stream.sendall(_REQUEST.pack(len(request)) + request)
            header = _read(self._stream, _REPLY.size, deadline=deadline, check=check)
            status, returncode, out, err = _REPLY.unpack(header)
            completed = status == _COMPLETED and -128 <= returncode <= 255 and max(out, err) <= max_bytes
            if completed:
                stdout = _read(self._stream, out, deadline=deadline, check=check)
                stderr = _read(self._stream, err, deadline=deadline, check=check)
        except (BrokenPipeError, ConnectionResetError, _RelayClosed) as error:
            try:
                observer_status = self._process.wait(timeout=1)
            except subprocess.TimeoutExpired:
                raise error
            if observer_status:
                raise InstalledStageObserverError(observer_status, "client capture") from error
            raise
        command = [*self._prefix, *args]
        if completed:
            if check is not None:
                check()
            self._clients += 1
            self._usable = True
            return subprocess.CompletedProcess(command, returncode, stdout, stderr)
        if returncode or out or err:
            raise RuntimeError("invalid installed stage controller response")
        if status == _TIMEOUT:
            raise subprocess.TimeoutExpired(command, timeout)
        if status in (_STDOUT_LIMIT, _STDERR_LIMIT):
            raise CaptureOutputLimit("stdout" if status == _STDOUT_LIMIT else "stderr", max_bytes)
        raise RuntimeError("unknown installed stage controller response")

    def retire(self):
        """Close after the sampled daemon's managed shutdown and prove retirement."""
        if not self._usable or self._peer is None or not self._clients:
            raise RuntimeError("installed stage controller lacks a completed daemon witness")
        self._usable = False
        self._stream.shutdown(socket.SHUT_WR)
        deadline = time.monotonic() + _RELAY_SECONDS
        _retired_peer(self._process, self._peer, self._clients, deadline)
        if _read(self._stream, 1, deadline=deadline, allow_eof=True) is not None:
            raise RuntimeError("installed stage controller sent trailing data")
        return InstalledStageRetirement(self._process.pid, self._peer, self._clients)


def _retired_peer(process, peer, clients, deadline):
    expected = (_RECEIPT + str(peer).encode("ascii") + b"\n"
                + _CLIENTS + str(clients).encode("ascii") + b"\n")
    observed = bytearray()
    fd = process.stdout.fileno()
    poller = select.poll()
    poller.register(fd, select.POLLIN)
    while len(observed) <= len(expected):
        if not poller.poll(max(1, int(1000 * _remaining(deadline)))):
            raise TimeoutError("installed stage observer did not close its receipt")
        row = os.read(fd, len(expected) + 1 - len(observed))
        if not row:
            break
        observed.extend(row)
    status = process.wait(timeout=_remaining(deadline))
    if status != 0:
        raise InstalledStageObserverError(status, "retirement")
    if observed != expected:
        raise RuntimeError("installed stage observer refused retirement (wrong peer or client receipt)")


@contextmanager
def observe_installed_stage(python, python_digest, pins, workspace, binary, digest, base, env,
                            *, launch, disk_growth=None):
    """Run one private controller within the caller's child supervision scope.

    Keep the InstalledDaemon context inside this context. Sample it after each
    terminal and retire the controller only after the daemon context exits.
    """
    worker_exec_custody.parse_pins(pins, python_digest)
    worker_exec_custody.parse_digest(digest)
    worker_exec_custody.check_installed_launch(launch)
    if any(not path.is_absolute() for path in (python, workspace, binary, base)):
        raise ValueError("installed stage observer paths must be absolute")
    repo = str(Path(__file__).resolve().parents[2])
    prefix = "import sys; sys.path.insert(0, sys.argv.pop(1)); "
    observe = prefix + (
        "from tools.v2_oracle_lib.worker_exec_custody import _main; "
        f"raise SystemExit(_main(foreground=True, installed_stage=True, installed_launch={launch!r}))"
    )
    control = prefix + "from tools.v2_oracle.installed_stage_controller import _controller; _controller()"
    # Both forks name the kernel-held image that the runner verified. The
    # traced controller's initial exec also checks its digest before resuming.
    interpreter = "/proc/self/exe"
    command = [str(python), "-I", "-B", "-c", observe, repo, python_digest, *pins, "--",
               interpreter, "-I", "-B", "-c", control, repo, str(binary), digest]
    child_env = dict(env, SLUG_STAGE_CONTROLLER_BASE=str(base))
    child_env.pop("SLUG_QUALIFICATION_DAEMON_CUSTODY", None)
    child_env.pop("SLUG_QUALIFICATION_CUSTODY_FD", None)
    parent, child = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
    with parent, child:
        process = subprocess.Popen(
            command, executable=interpreter, cwd=workspace, env=child_env, stdin=child, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, start_new_session=True,
        )
        child.close()
        try:
            yield InstalledStageController(parent, process, binary, base, disk_growth)
        finally:
            try:
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait(timeout=5)
            finally:
                process.stdout.close()
