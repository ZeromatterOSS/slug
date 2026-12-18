"""Capture a selected executed Bazel Rustc inside its supervised Stage 0 base."""

from contextlib import ExitStack, contextmanager
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import selectors
import signal
import stat
import subprocess
import time
import uuid

from tools.v2_oracle import bazel_compact_log
from tools.v2_oracle_lib.bounded_process import DiskGrowthExceeded


@dataclass(frozen=True)
class DecoderImages:
    """The supervised caller supplies two exact reviewed host image pins."""

    executable: tuple[Path, str]
    dependency: tuple[Path, str]

    def __post_init__(self):
        for image in (self.executable, self.dependency):
            if (type(image) is not tuple or len(image) != 2
                    or not isinstance(image[0], Path) or not image[0].is_absolute()
                    or type(image[1]) is not str):
                raise ValueError("invalid compact decoder image pin")

    def __iter__(self):
        return iter((self.executable, self.dependency))


def image_stamp(info):
    return (info.st_dev, info.st_ino, info.st_mode, info.st_size, info.st_mtime_ns, info.st_ctime_ns)



MAX_COMPACT_DECODER_STDERR = 4 << 10
COMPACT_DECODER_CLASSES = frozenset((
    "stderr_limit", "stdout_eof_missing", "signal", "input_stat", "window_limit",
    "unsupported_format", "truncated_input", "invalid_frame", "io", "silent", "other",
))


class CompactDecoderFailed(RuntimeError):
    def __init__(self, category, exit_code):
        if (category not in COMPACT_DECODER_CLASSES
                or exit_code is not None and (type(exit_code) is not int or not -255 <= exit_code <= 255)):
            raise RuntimeError("invalid compact decoder refusal disposition")
        self.category = category
        self.exit_code = exit_code
        # Do not retain the actual stderr in the exception or report.
        super().__init__(category)


def compact_decoder_exit(code, stderr):
    """Classify only pinned, fixed message classes; no path/text escapes."""
    if code < 0:
        return CompactDecoderFailed("signal", code)
    lower = stderr.lower()
    for category, markers in (
        ("input_stat", (b"can't stat ", b"can't stat open file ")),
        ("window_limit", (b"window size larger than maximum", b"frame requires too much memory")),
        ("unsupported_format", (b"unsupported format",)),
        ("truncated_input", (b"premature end", b"unexpected end of file")),
        ("invalid_frame", (b"decoding error", b"unknown frame descriptor", b"corruption detected")),
        ("io", (b"read error", b"write error", b"error while reading")),
    ):
        if any(marker in lower for marker in markers):
            return CompactDecoderFailed(category, code)
    return CompactDecoderFailed("silent" if not lower else "other", code)


class CompactCaptureRefusal(ValueError):
    pass


class CompactDecoderUnreaped(Exception):
    pass


def verify_decoder(images: DecoderImages):
    from tools.v2_oracle.public_bootstrap import verified_elf

    for path, digest in images:
        verified_elf(path, digest)


@contextmanager
def pinned_compact_decoder(compressed, disk_growth, images: DecoderImages):
    """Supply full reads from a pinned host decoder, with explicit EOF/reap."""
    from tools.v2_oracle.public_bootstrap import verified_elf

    with ExitStack() as descriptors:
        pins = []
        for path, expected in images:
            named = verified_elf(path, expected)
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
            descriptors.callback(os.close, fd)
            info = os.fstat(fd)
            stamp = image_stamp(info)
            if (((info.st_dev, info.st_ino), stat.S_IMODE(info.st_mode)) != named
                    or image_stamp(path.lstat()) != stamp):
                raise RuntimeError("compact decoder executable custody differs")
            pins.append((path, expected, fd, stamp, named))
        decoder, dependency = (row[2] for row in pins)
        child = subprocess.Popen(
            # The pinned host CLI treats '-' following '--' as a file name.
            # With no file operands, it decodes the exact inherited stdin FD.
            [str(images.executable[0]), "-q", "-d", "-c", "--memory=32MB"],
            executable=f"/proc/self/fd/{decoder}", pass_fds=(decoder, dependency),
            stdin=compressed.fileno(), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            env={"LC_ALL": "C", "PATH": "/usr/bin:/bin", "LD_PRELOAD": f"/proc/self/fd/{dependency}"},
            start_new_session=True,
        )
        deadline = time.monotonic() + 60

        def remaining():
            time_left = deadline - time.monotonic()
            if time_left <= 0:
                raise subprocess.TimeoutExpired(child.args, 60)
            return time_left

        try:
            with selectors.DefaultSelector() as poll:
                poll.register(child.stdout, selectors.EVENT_READ)
                poll.register(child.stderr, selectors.EVENT_READ)
                stderr = bytearray()
                stderr_eof = False

                def read_stderr():
                    nonlocal stderr_eof
                    block = os.read(child.stderr.fileno(), MAX_COMPACT_DECODER_STDERR - len(stderr) + 1)
                    if not block:
                        stderr_eof = True
                        poll.unregister(child.stderr)
                    elif len(block) > MAX_COMPACT_DECODER_STDERR - len(stderr):
                        raise CompactDecoderFailed("stderr_limit", None)
                    else:
                        stderr.extend(block)

                class Decoded:
                    eof = False

                    def read(self, size):
                        data = bytearray()
                        while not self.eof and len(data) < size:
                            disk_growth.check()
                            for key, _ in poll.select(min(remaining(), .25)):
                                if key.fileobj is child.stderr:
                                    read_stderr()
                                    continue
                                block = os.read(child.stdout.fileno(), min(65536, size - len(data)))
                                if block:
                                    data.extend(block)
                                else:
                                    self.eof = True
                                    poll.unregister(child.stdout)
                        return bytes(data)

                stream = Decoded()

                def finish_decoder():
                    if not stream.eof:
                        raise CompactDecoderFailed("stdout_eof_missing", None)
                    # The stdout pipe has been unregistered, but stderr may
                    # still carry a small final diagnostic. Drain it before
                    # wait so neither pipe can deadlock the decoder.
                    while not stderr_eof:
                        disk_growth.check()
                        for key, _ in poll.select(min(remaining(), .25)):
                            if key.fileobj is not child.stderr:
                                raise RuntimeError("unexpected compact decoder pipe")
                            read_stderr()
                    code = child.wait(timeout=remaining())
                    if code != 0:
                        raise compact_decoder_exit(code, stderr)

                try:
                    yield stream
                except ValueError as error:
                    # True pipe EOF permits bounded verification of the child exit.
                    # Earlier parser refusal still retires the child immediately.
                    if stream.eof:
                        try:
                            finish_decoder()
                        except CompactDecoderFailed as failure:
                            raise failure from error
                    raise
                finish_decoder()
            for path, expected, fd, stamp, named in pins:
                if (image_stamp(os.fstat(fd)) != stamp or image_stamp(path.lstat()) != stamp
                        or verified_elf(path, expected) != named):
                    raise RuntimeError("compact decoder image changed during readback")
        finally:
            child.stdout.close()
            child.stderr.close()
            if child.returncode is None:
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                try:
                    child.wait(timeout=5)
                except subprocess.TimeoutExpired as error:
                    # Escape the optional diagnostic boundary and let Stage 0's
                    # outer supervisor retire descendants before scratch cleanup.
                    raise CompactDecoderUnreaped("compact decoder is still live") from error


class CacheRustcExecutionLane:
    LOG = "cache-rustc.exec.zst"

    def __init__(self, expected_ordinal, decoder_images: DecoderImages):
        if type(expected_ordinal) is not int or not 0 <= expected_ordinal < 8192:
            raise ValueError("invalid expected compact action ordinal")
        if not isinstance(decoder_images, DecoderImages):
            raise ValueError("compact decoder images must be explicit")
        self.decoder_images = decoder_images
        self.expected_ordinal = expected_ordinal
        self.ordinal = None
        self.sidecar_sha256 = None
        self.selected = None
        self.base = None
        self.base_fd = None
        self.invocation = None
        self.report = {"status": "open", "reason": "capture_unavailable"}

    def prepare(self, bazel_base, build):
        if (self.base_fd is not None or build.count("--strategy=Rustc=local") != 1
                or any(flag.startswith(("--execution_log_", "--invocation_id=")) for flag in build)):
            raise RuntimeError("invalid compact Stage 0 launch")
        self.base = Path(bazel_base)
        self.base_fd = os.open(self.base, bazel_compact_log.DIRECTORY_FLAGS)
        info = os.fstat(self.base_fd)
        if (info.st_uid != os.geteuid() or info.st_mode & 0o077
                or os.path.lexists(self.base / self.LOG)):
            raise RuntimeError("compact Stage 0 base must be private with an absent log")
        self.invocation = str(uuid.uuid4())
        return [*build, f"--invocation_id={self.invocation}",
                f"--execution_log_compact_file={self.base / self.LOG}"]

    def close(self):
        if self.base_fd is not None:
            os.close(self.base_fd)
            self.base_fd = None

    def settle_required_capture(self, emit):
        if self.report == {"status": "open", "reason": "capture_unavailable"}:
            if self.base_fd is None:
                raise RuntimeError("required compact capture lost its base owner")
            self.close()
            self.report = {"status": "open", "refusal_phase": "selection",
                           "reason": "paired_aquery_capture_unavailable"}
            emit("bazel_cache_rustc_execution", **self.report)
        elif self.base_fd is not None:
            raise RuntimeError("required compact capture retained its base owner")
        if self.report["status"] not in ("open", "captured"):
            raise RuntimeError("invalid required compact capture disposition")
        return self.report["status"] == "captured"

    def select(self, ordinal, key, outputs, argv, artifact, argv_sha):
        # The adapter derives the logical ordinal from the broad declaration
        # order. The requested coordinate only selects a row to authenticate.
        if ordinal != self.expected_ordinal:
            raise ValueError("compact selected action ordinal differs")
        if self.selected is not None:
            raise ValueError("repeated compact selected Rustc action")
        (configuration, _), _, action_key, primary, _ = key
        self.ordinal = ordinal
        self.selected = (bazel_compact_log.SelectedRustc(configuration, action_key, primary, outputs, argv),
                         artifact, argv_sha)

    def capture(self, bazel_base, execroot, result, release_graph_sha, disk_growth, emit):
        if self.report != {"status": "open", "reason": "capture_unavailable"}:
            raise RuntimeError("repeated compact Stage 0 capture")
        phase = "selection"
        try:
            if self.base_fd is None or Path(bazel_base) != self.base or self.selected is None:
                raise CompactCaptureRefusal("selected_action_or_owner_missing")
            phase = "base_custody"
            named = self.base.lstat()
            held = os.fstat(self.base_fd)
            if (named.st_dev, named.st_ino) != (held.st_dev, held.st_ino):
                raise CompactCaptureRefusal("base_identity_changed")
            phase = "aquery_pair"
            selection, artifact, argv_sha = self.selected
            observed = [(row["primary_artifact"], row["configuration_checksum"],
                         row["action_key"], row["argv_sha256"]) for row in result["actions"]]
            if (observed.count((artifact, selection.configuration, selection.action_key, argv_sha)) != 1
                    or result["release_graph_sha256"] != release_graph_sha):
                raise CompactCaptureRefusal("selected_aquery_identity_differs")
            phase = "execroot_custody"
            relative_execroot = execroot.relative_to(self.base)
            disk_growth.check()
            phase = "log_readback"
            received = bazel_compact_log.read_owned_compact(
                self.base_fd, self.LOG, str(relative_execroot), self.invocation, (selection,),
                lambda compressed: pinned_compact_decoder(compressed, disk_growth, self.decoder_images),
            )[selection.primary]
            phase = "base_custody"
            named = self.base.lstat()
            if (named.st_dev, named.st_ino) != (held.st_dev, held.st_ino):
                raise CompactCaptureRefusal("base_identity_changed_after_readback")
            phase = "receipt"
            self.sidecar_sha256 = hashlib.sha256(json.dumps(
                result, sort_keys=True, separators=(",", ":"),
            ).encode("ascii")).hexdigest()
            outputs = received["outputs"]
            output_hash = hashlib.sha256(b"slug-bazel-cache-rustc-executed-outputs-v1\0")
            for path, digest, mode in outputs:
                output_hash.update(json.dumps(
                    [path, digest.sha256, digest.size, mode], separators=(",", ":"),
                ).encode("ascii"))
                output_hash.update(b"\n")
            param = received["parameter_digest"]
            self.report = {
                "status": "captured", "scope": "bazel_executed_parameter", "invocation": self.invocation,
                "digest_function": "SHA-256", "bazel_action": self.ordinal, "primary_artifact": artifact,
                "release_graph_sha256": release_graph_sha, "selected_aquery_sha256": result["selected_aquery_sha256"],
                "argv_sha256": argv_sha, "configuration": selection.configuration, "action_key": selection.action_key,
                "param": [received["parameter_argument"], received["parameter_bytes"].count(b"\n"),
                          param.sha256, param.size],
                "outputs": [len(outputs), sum(digest.size for _, digest, _ in outputs), output_hash.hexdigest()],
            }
            disk_growth.check()
        except DiskGrowthExceeded:
            raise
        except CompactCaptureRefusal as error:
            self.report = {"status": "open", "refusal_phase": phase, "reason": error.args[0]}
        except bazel_compact_log.CompactRefusal as error:
            self.report = {"status": "open", "refusal_phase": phase, "reason": error.reason}
        except (OSError, RuntimeError, ValueError, subprocess.TimeoutExpired) as error:
            if isinstance(error, CompactDecoderFailed):
                reason = "decoder_exit_or_eof"
            elif isinstance(error, subprocess.TimeoutExpired):
                reason = "timeout"
            elif isinstance(error, FileNotFoundError):
                reason = "path_missing"
            elif isinstance(error, OSError):
                reason = "io"
            elif isinstance(error, ValueError):
                reason = "invalid_value"
            else:
                reason = "runtime"
            self.report = {"status": "open", "refusal_phase": phase, "reason": reason}
            if isinstance(error, CompactDecoderFailed):
                self.report.update(decoder_class=error.category, decoder_exit=error.exit_code)
        finally:
            self.close()
        emit("bazel_cache_rustc_execution", **self.report)

    def verdict(self, wrapper, paths):
        if self.report["status"] != "captured":
            return self.report
        if (wrapper.get("matched") is not True or paths.get("matched") is not True
                or self.ordinal is None or self.sidecar_sha256 is None
                or wrapper.get("bazel_action") != self.ordinal or paths.get("bazel_action") != self.ordinal
                or wrapper.get("slug_action") != paths.get("slug_action")
                or wrapper.get("sidecar_sha256") != self.sidecar_sha256
                or paths.get("sidecar_sha256") != self.sidecar_sha256):
            return {"status": "open", "reason": "executed_action_not_the_paired_action"}
        return {**self.report, "status": "bound", "slug_action": wrapper["slug_action"]}
