"""NativeLink lifecycle management for the V2 oracle harness.

Starts a local NativeLink REAPI service (CAS/AC/Execution/worker) for fixtures
that require remote execution, and tears it down after the fixture run. The
config shape is ported from the archived V1 Plan 34 smoke harness at
``slug-v1-archive:tests/plan34/test_reapi_local_executor_smoke.py`` but rewritten
for the V2 oracle boundary: no Buck executor settings, no ``buck-out`` paths.
"""

from __future__ import annotations

import json
import os
import re
import select
import socket
import subprocess
import sys
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import BinaryIO

from . import worker_exec_custody

REPO_ROOT = Path(__file__).resolve().parents[2]
READY_TIMEOUT_SECONDS = 20
READY_SIGNAL = b"Worker registered with scheduler"
LOG_TAIL_BYTES = 16 * 1024
LOG_READ_BYTES = 4 * 1024
LOG_DRAIN_TIMEOUT_SECONDS = 1
DEFAULT_CAS_RETENTION_BYTES = 1_000_000_000
DEFAULT_WORKER_CACHE_BYTES = 1_000_000_000

_PROBE_START = b"Worker received action"
_ANSI_SGR = re.compile(rb"\x1b\[[0-9;]{0,20}m")
_DIGEST = rb"[0-9a-f]{64}-(?:0|[1-9][0-9]{0,18})"
_PROBE_ACTION_PREFIX = re.compile(
    rb"(?:(?:  )?[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}"
    rb"(?:\.[0-9]{1,9})?Z {1,2})?"
    rb"DEBUG nativelink_worker::running_actions_manager: Worker received action, "
    rb'action_info: ActionInfo \{ command_digest: DigestInfo\("(?P<command>' + _DIGEST
    + rb')"\), input_root_digest: DigestInfo\("(?P<input>' + _DIGEST + rb')"\)',
)
_PROBE_ACTION_SUFFIX = re.compile(
    rb', unique_qualifier: Cacheable\(ActionUniqueKey \{ instance_name: "", '
    rb'digest_function: Sha256, digest: DigestInfo\("(?P<action>' + _DIGEST + rb')"\) \}\) \}\Z',
)
_PROBE_DEBUG_FIELDS = (
    b", timeout: ", b", platform_properties: ", b", priority: ",
    b", load_timestamp: ", b", insert_timestamp: ",
)
_DEBUG_CLOSER = {ord("{"): ord("}"), ord("["): ord("]"), ord("("): ord(")")}


def _probe_action_fields(body: bytes) -> bool:
    if not body.startswith(_PROBE_DEBUG_FIELDS[0]):
        return False
    ends = bytearray()
    quoted = escaped = False
    field = value_start = 0
    for at, char in enumerate(body):
        if char < 32:
            return False
        if quoted:
            if escaped:
                escaped = False
            elif char == ord("\\"):
                escaped = True
            elif char == ord('"'):
                quoted = False
        elif char == ord('"'):
            quoted = True
        elif char in _DEBUG_CLOSER:
            if len(ends) == 8:
                return False
            ends.append(_DEBUG_CLOSER[char])
        elif char in b"}])":
            if not ends or ends.pop() != char:
                return False
        elif char == ord(",") and not ends:
            if (field == len(_PROBE_DEBUG_FIELDS) or at < value_start
                    or (field and at == value_start) or not body.startswith(_PROBE_DEBUG_FIELDS[field], at)):
                return False
            value_start = at + len(_PROBE_DEBUG_FIELDS[field])
            field += 1
    return field == len(_PROBE_DEBUG_FIELDS) and value_start < len(body) and not (ends or quoted)


def _probe_action_digest(line: bytes) -> str | None:
    prefix = _PROBE_ACTION_PREFIX.match(line)
    if prefix is None:
        return None
    suffix = _PROBE_ACTION_SUFFIX.search(line, prefix.end())
    if suffix is None or not _probe_action_fields(line[prefix.end():suffix.start()]):
        return None
    for value in (prefix["command"], prefix["input"], suffix["action"]):
        if int(value[65:]) >= 1 << 63:
            return None
    action = suffix["action"]
    return action.replace(b"-", b"/").decode("ascii") if action[65:] != b"0" else None


class NativeLinkExecutableCustodyError(RuntimeError):
    def __init__(self, status: int) -> None:
        mask = status - worker_exec_custody.MATCH_EXIT
        self.matched_roles = tuple(
            role for role, bit in worker_exec_custody.ROLES.items() if 1 <= mask <= 3 and mask & bit
        )
        reason = ", ".join(self.matched_roles) or worker_exec_custody.refusal_reason(status)
        super().__init__(f"NativeLink executable custody refused ({reason})")


class _NativeLinkLog:
    def __init__(self, *, probe: bool = False) -> None:
        self.worker_ready = threading.Event()
        self._changed = threading.Condition(threading.Lock())
        self._tail = bytearray()
        self._probe = probe
        self._partial = 0
        self._pending_action: str | None = None
        self._actions: list[str] = []
        self._probe_refused = False
        self._closed = False

    def collect(self, stream: BinaryIO) -> None:
        overlap = b""
        eof = False
        try:
            with stream:
                while chunk := stream.read(LOG_READ_BYTES):
                    with self._changed:
                        excess = max(0, len(self._tail) + len(chunk) - LOG_TAIL_BYTES)
                        start = len(self._tail) - self._partial - excess
                        if excess:
                            del self._tail[:excess]
                        self._tail.extend(chunk)
                        if self._probe and not self._probe_refused:
                            self._record_probe_lines(start)
                    if not self.worker_ready.is_set():
                        window = overlap + chunk
                        if READY_SIGNAL in window:
                            self.worker_ready.set()
                        else:
                            overlap = window[-(len(READY_SIGNAL) - 1):]
                eof = True
        finally:
            if self._probe:
                with self._changed:
                    self._closed = True
                    self._probe_refused |= not eof or self._partial != 0
                    self._changed.notify_all()

    def _record_probe_lines(self, start: int) -> None:
        # A dropped line prefix could conceal another Start or exit fence.
        if start < 0:
            self._probe_refused = True
        while not self._probe_refused and (end := self._tail.find(b"\n", start)) >= 0:
            line = _ANSI_SGR.sub(b"", self._tail[start:end])
            if _PROBE_START in line:
                if self._pending_action is not None or len(self._actions) == 2:
                    self._probe_refused = True
                else:
                    self._pending_action = _probe_action_digest(line)
                    self._probe_refused = self._pending_action is None
            elif worker_exec_custody.PROBE_EXIT_LOG in line:
                fence = worker_exec_custody.PROBE_EXIT_LOG + bytes([ord("1") + len(self._actions)])
                if line != fence or self._pending_action is None:
                    self._probe_refused = True
                else:
                    self._actions.append(self._pending_action)
                    self._pending_action = None
            start = end + 1
        self._partial = len(self._tail) - max(start, 0)
        self._changed.notify_all()

    def tail(self) -> bytes:
        with self._changed:
            return bytes(self._tail)

    def probe_checkpoint(self, count: int, *, closed: bool = False) -> None:
        with self._changed:
            if (not self._probe or self._probe_refused or len(self._actions) != count
                    or self._pending_action is not None or self._closed != closed):
                raise NativeLinkExecutableCustodyError(worker_exec_custody.Refusal.STREAM)

    def probe_action(self, ordinal: int) -> str:
        with self._changed:
            self._changed.wait_for(
                lambda: len(self._actions) >= ordinal or self._closed or self._probe_refused,
                timeout=2,
            )
            if self._probe_refused or len(self._actions) != ordinal or self._pending_action is not None:
                raise NativeLinkExecutableCustodyError(worker_exec_custody.Refusal.STREAM)
            return self._actions[ordinal - 1]


@dataclass(frozen=True)
class _ProbeEntrypoint:
    image: Path
    digest: str
    launch: tuple[int, int, int]


@dataclass(frozen=True)
class NativeLinkService:
    endpoint: str
    process: subprocess.Popen[bytes]
    config_path: Path
    root: Path
    _log: _NativeLinkLog
    _collector: threading.Thread
    _worker_executable_custody: bool = False
    _probe_receipt: BinaryIO | None = None

    def log_tail(self) -> bytes:
        """Snapshot the last LOG_TAIL_BYTES of merged process output."""
        return self._log.tail()

    def require_probe_checkpoint(self, completed: int) -> None:
        self._log.probe_checkpoint(completed)

    def require_probe_exit(self, ordinal: int) -> str:
        receipt = self._probe_receipt
        if receipt is None or ordinal not in (1, 2):
            raise ValueError("expected a bounded NativeLink probe exit")
        if not select.select([receipt], [], [], 2)[0] or receipt.read(1) != bytes([ordinal]):
            raise NativeLinkExecutableCustodyError(worker_exec_custody.Refusal.STREAM)
        return self._log.probe_action(ordinal)


def _is_executable(path: Path) -> bool:
    return path.is_file() and os.access(path, os.X_OK)


def discover_nativelink_binary() -> Path | None:
    env_path = os.environ.get("SLUG_V2_NATIVELINK_BIN")
    if env_path:
        path = Path(env_path)
        if _is_executable(path):
            return path
        raise FileNotFoundError(
            f"SLUG_V2_NATIVELINK_BIN={env_path} is not an executable file"
        )
    for candidate in (
        REPO_ROOT.parent / "nativelink" / "target" / "release" / "nativelink",
        REPO_ROOT.parent / "nativelink" / "target" / "smol" / "nativelink",
        REPO_ROOT.parent / "nativelink" / "target" / "debug" / "nativelink",
    ):
        if _is_executable(candidate):
            return candidate
    return None


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def _port_ready(port: int) -> bool:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.settimeout(0.25)
        return sock.connect_ex(("127.0.0.1", port)) == 0


def write_config(
    path: Path,
    root: Path,
    frontend_port: int,
    worker_port: int,
    worker_platform_properties: tuple[str, ...] = (),
    *,
    cas_retention_bytes: int = DEFAULT_CAS_RETENTION_BYTES,
    worker_cache_bytes: int = DEFAULT_WORKER_CACHE_BYTES,
    active_input_leases: bool = False,
    _probe_entrypoint: Path | None = None,
) -> None:
    if type(cas_retention_bytes) is not int or not 0 < cas_retention_bytes < 1 << 64:
        raise ValueError("NativeLink CAS retention requires a positive u64 byte capacity")
    if type(worker_cache_bytes) is not int or not 0 < worker_cache_bytes < 1 << 64:
        raise ValueError("NativeLink worker cache requires a positive u64 byte capacity")
    if type(active_input_leases) is not bool:
        raise ValueError("NativeLink active input leases require a boolean")
    if _probe_entrypoint is not None and (
        not re.fullmatch(r"/[A-Za-z0-9_./-]+", str(_probe_entrypoint))
        or _probe_entrypoint.resolve(strict=True) != _probe_entrypoint
    ):
        raise ValueError("probe entrypoint requires a canonical, literal executable path")
    path.parent.mkdir(parents=True, exist_ok=True)
    # Build platform property entries. cpu_count is always present (minimum
    # match strategy); additional fixture-declared properties are added so the
    # scheduler can route actions that request them.
    scheduler_props_lines = ['          "cpu_count": "minimum",']
    worker_props_lines = ['          "cpu_count": { values: ["1"] },']
    for prop in worker_platform_properties:
        if "=" not in prop:
            raise ValueError(
                f"worker_platform_properties entry must be key=value, got {prop!r}"
            )
        key, val = prop.split("=", 1)
        # cpu_count uses the minimum (numeric) strategy; string properties use
        # exact match so the worker must provide the identical value.
        scheduler_props_lines.append(f'          "{key}": "exact",')
        worker_props_lines.append(f'          "{key}": {{ values: ["{val}"] }},')
    scheduler_props = "\n".join(scheduler_props_lines)
    worker_props = "\n".join(worker_props_lines)
    # Active input trees can temporarily exceed the eviction ceilings.
    # Opted-in fixtures must separately bound their filesystem growth.
    lease_policy = "        experimental_active_input_leases: true,\n" if active_input_leases else ""

    ac_policy = "" if _probe_entrypoint is None else ', upload_ac_results_strategy: "success_only"'
    entrypoint = "" if _probe_entrypoint is None else (
        f"        entrypoint: {json.dumps(str(_probe_entrypoint))},\n"
    )

    # Client-facing CAS writes must validate bytes before persistent publication.
    # The local worker requires the raw FastSlowStore; both names share storage.
    # AC keys are action digests, so content verification does not apply to AC.
    path.write_text(
        f"""
{{
  stores: [
    {{
      name: "CAS_RAW",
      fast_slow: {{
        fast: {{
          filesystem: {{
            content_path: "{root}/cas/fast-content",
            temp_path: "{root}/cas/fast-temp",
            eviction_policy: {{ max_bytes: {worker_cache_bytes} }},
          }},
        }},
        slow: {{
          filesystem: {{
            content_path: "{root}/cas/slow-content",
            temp_path: "{root}/cas/slow-temp",
            eviction_policy: {{ max_bytes: {cas_retention_bytes} }},
          }},
        }},
      }},
    }},
    {{
      name: "CAS",
      verify: {{
        backend: {{ ref_store: {{ name: "CAS_RAW" }} }},
        verify_size: true,
        verify_hash: true,
      }},
    }},
    {{
      name: "AC",
      filesystem: {{
        content_path: "{root}/ac/content",
        temp_path: "{root}/ac/temp",
        eviction_policy: {{ max_bytes: 1000000000 }},
      }},
    }},
  ],
  schedulers: [
    {{
      name: "SIMPLE",
      simple: {{
        supported_platform_properties: {{
{scheduler_props}
        }},
      }},
    }},
  ],
  workers: [
    {{
      local: {{
        name: "worker-1",
        worker_api_endpoint: {{ uri: "grpc://127.0.0.1:{worker_port}" }},
        cas_fast_slow_store: "CAS_RAW",
        upload_action_result: {{ ac_store: "AC"{ac_policy} }},
{entrypoint}{lease_policy}        work_directory: "{root}/worker/work",
        platform_properties: {{
{worker_props}
        }},
      }},
    }},
  ],
  servers: [
    {{
      listener: {{ http: {{ socket_address: "127.0.0.1:{frontend_port}" }} }},
      services: {{
        cas: [{{ cas_store: "CAS" }}],
        ac: [{{ ac_store: "AC" }}],
        execution: [{{ cas_store: "CAS", scheduler: "SIMPLE" }}],
        bytestream: [
          {{
            instance_name: "",
            cas_store: "CAS",
            // Keep interrupted-upload cleanup checks small in the local harness.
            persist_stream_on_disconnect_timeout: 1,
          }},
        ],
        capabilities: [{{ remote_execution: {{ scheduler: "SIMPLE" }} }}],
      }},
    }},
    {{
      listener: {{ http: {{ socket_address: "127.0.0.1:{worker_port}" }} }},
      services: {{ worker_api: {{ scheduler: "SIMPLE" }} }},
    }},
  ],
}}
""".lstrip(),
        encoding="utf-8",
    )


def start_nativelink(
    binary: Path,
    root: Path,
    worker_platform_properties: tuple[str, ...] = (),
    *,
    cas_retention_bytes: int = DEFAULT_CAS_RETENTION_BYTES,
    worker_cache_bytes: int = DEFAULT_WORKER_CACHE_BYTES,
    active_input_leases: bool = False,
    worker_executable_pins: tuple[str, ...] = (),
    worker_image_digest: str | None = None,
    _probe_entrypoint: _ProbeEntrypoint | None = None,
) -> NativeLinkService:
    worker_exec_custody.parse_pins(worker_executable_pins, worker_image_digest)
    if _probe_entrypoint is not None:
        if not worker_executable_pins:
            raise ValueError("probe entrypoint requires NativeLink executable custody")
        worker_exec_custody.parse_digest(_probe_entrypoint.digest)
        worker_exec_custody.check_installed_launch(_probe_entrypoint.launch)
    root.mkdir(parents=True, exist_ok=True)
    frontend_port = _free_port()
    worker_port = _free_port()
    config_path = root / "nativelink.json5"
    write_config(
        config_path, root, frontend_port, worker_port, worker_platform_properties,
        cas_retention_bytes=cas_retention_bytes,
        worker_cache_bytes=worker_cache_bytes,
        active_input_leases=active_input_leases,
        _probe_entrypoint=None if _probe_entrypoint is None else _probe_entrypoint.image,
    )
    receipt = None
    write_fd = None
    try:
        argv = [str(binary), str(config_path)]
        # NativeLink 1.7.1 defaults to WARN. The readiness handshake below
        # needs its INFO registration message even in a fresh shell.
        launch = {"env": dict(os.environ, RUST_LOG="info")}
        probe_args = []
        if _probe_entrypoint is not None:
            read_fd, write_fd = os.pipe2(os.O_CLOEXEC | os.O_NONBLOCK)
            receipt = os.fdopen(read_fd, "rb", buffering=0)
            dev, ino, mode = _probe_entrypoint.launch
            probe_args = [
                f"--probe-exit={write_fd}:{dev}:{ino}:{mode}:{_probe_entrypoint.digest}",
            ]
            launch["pass_fds"] = (write_fd,)
            launch["env"] = dict(os.environ, RUST_LOG="info,nativelink_worker::running_actions_manager=debug")
        if worker_executable_pins:
            argv = [sys.executable, "-I", worker_exec_custody.__file__,
                    worker_image_digest, *worker_executable_pins, *probe_args, "--", *argv]
        process = subprocess.Popen(
            argv, cwd=config_path.parent, bufsize=0,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, **launch,
        )
    except BaseException:
        if receipt is not None:
            receipt.close()
        raise
    finally:
        if write_fd is not None:
            os.close(write_fd)
    assert process.stdout is not None
    log = _NativeLinkLog(probe=_probe_entrypoint is not None)
    collector = threading.Thread(target=log.collect, args=(process.stdout,), daemon=True)
    service = NativeLinkService(
        endpoint=f"grpc://127.0.0.1:{frontend_port}",
        process=process,
        config_path=config_path,
        root=root,
        _log=log,
        _collector=collector,
        _worker_executable_custody=bool(worker_executable_pins),
        _probe_receipt=receipt,
    )
    collector.start()

    deadline = time.monotonic() + READY_TIMEOUT_SECONDS
    failure = "NativeLink did not become ready"
    try:
        while time.monotonic() < deadline:
            if process.poll() is not None:
                failure = "NativeLink exited before becoming ready"
                break
            if _port_ready(frontend_port) and log.worker_ready.is_set():
                return service
            time.sleep(0.05)
    except BaseException:
        stop_nativelink(service)
        raise

    try:
        stop_nativelink(service)
    except NativeLinkExecutableCustodyError as error:
        if _probe_entrypoint is not None:
            detail = service.log_tail()[-1536:].decode("utf-8", errors="replace")
            error.add_note(f"{failure}: {detail!r}")
        raise
    raise RuntimeError(f"{failure}:\n" + service.log_tail().decode("utf-8", errors="replace"))


def stop_nativelink(service: NativeLinkService) -> int | None:
    process = service.process
    receipt = service._probe_receipt
    try:
        try:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)
        finally:
            service._collector.join(LOG_DRAIN_TIMEOUT_SECONDS)
        if service._worker_executable_custody:
            if service._collector.is_alive():
                raise NativeLinkExecutableCustodyError(worker_exec_custody.Refusal.STREAM)
            if process.returncode != 0:
                raise NativeLinkExecutableCustodyError(process.returncode)
        if receipt is not None:
            count = receipt.read(2)
            if not count or len(count) != 1 or count[0] not in (0x80, 0x81, 0x82) or receipt.read(1) != b"":
                raise NativeLinkExecutableCustodyError(worker_exec_custody.Refusal.STREAM)
            completed = count[0] - 0x80
            service._log.probe_checkpoint(completed, closed=True)
            return completed
        return None
    finally:
        if receipt is not None:
            receipt.close()
