"""Compare public bootstrap builds using two cold stores and a retained replay.

Run as `python -m tools.v2_oracle.public_bootstrap`. Supply the approved Stage 0
profile and keep its local inputs available through both builds. Graph checks
compare the exact projections from the public Slug commands.
"""
from __future__ import annotations

import argparse
from bisect import bisect_left
from collections import Counter
from contextlib import ExitStack, contextmanager, nullcontext, suppress
from dataclasses import replace
import errno
import fcntl
import hashlib
from itertools import zip_longest
import json
import os
from pathlib import Path
import re
import stat
import struct
import subprocess
import sys
import tempfile
import time

from tools.v2_oracle_lib.bounded_process import (
    CaptureOutputLimit, DiskGrowthExceeded, DiskGrowthGuard, capture,
)
from tools.v2_oracle_lib.nativelink import NativeLinkExecutableCustodyError, start_nativelink, stop_nativelink

from .bootstrap_action_witness import (
    MAX_ACTIONS, ActionDirectoryArchive, PinnedActionHarness,
    capture_components, capture_directory_witness,
    capture_rustc_parameter, compare_components, compare_directory_archives, summarize_components,
)
from .bootstrap_profile import RELEASE_FLAGS
from .bootstrap_publication_manifest import collect_publication_manifest
from .installed_daemon_witness import InstalledDaemon
from .installed_stage_controller import InstalledStageObserverError, observe_installed_stage
from .output_custody import DIRECTORY_FLAGS, checkout_output_scratch
from .release_query_topology import compare_release_query_topology
from .rust_build_compare import BAZEL_SHA256, NATIVELINK_SHA256
from .scoped_run import REPO_ROOT, scratch_env
from .typed_graph_capture import (
    compare_graph_evidence, decode_crate_info_shapes, decode_crate_source_targets,
    decode_native_default_auxiliary,
    decode_aquery_prerequisites, decode_aquery_requested_roots, decode_graph_sidecar, decode_omission_samples,
    decode_rustc_crate_root_projection, decode_rustc_parameter_projection,
    rustc_parameter_matches,
)


TARGET = "//app/slug_cli_v2:slug"
WORKER_ABI = "slug-native-support-abi=linux-x86_64-v1"
# Cargo is the exact regular cargo/bin/cargo member in the MODULE-pinned
# nightly/2025-09-14 x86_64 GNU archive. Bazel is the Stage 0 9.2.0 Linux ELF.
WORKER_EXECUTABLE_PINS = (
    "cargo:6d3e324c36d9e908a21584f2bbf76a560fa87778fa7bbabc8042b8fa16da031c/40981808",
    f"bazel:{BAZEL_SHA256}/65942537",
)
DIGEST = re.compile(r"[0-9a-f]{64}/[1-9][0-9]{0,18}")
OUTPUT = re.compile(r"bazel-out/[A-Za-z0-9_.-]+/bin/app/slug_cli_v2/slug")
OUTPUT_DIGEST = re.compile(r"[0-9a-f]{64}/(?:0|[1-9][0-9]{0,18})")
OUTPUT_CONFIG = re.compile(r"[A-Za-z0-9_.-]+")
PRODUCER_SHA256 = re.compile(r"[0-9a-f]{64}")
NATIVELINK_DIGEST_FILE = re.compile(r"([0-9a-f]{64})-([1-9][0-9]{0,18})-(0|[1-9][0-9]{0,19})")
MAX_ACTION_CACHE_BYTES = 1_000_000_000  # The isolated AC store's configured byte allowance.
MAX_PUBLISHED_OUTPUTS = 4096
MAX_ELF_BYTES = 1 << 30
MAX_PUBLISHED_PATH_BYTES = 512 << 10
CONFIGURATION_MARKERS = ".slug-configurations"
MAX_BUILD_LOG = 8 << 20
MAX_GRAPH_LOG = 64 << 20
GRAPH_VERBS = ("query", "cquery", "aquery")
# The protected configured graphs can load both release configurations. Leave time
# for the command's bounded cleanup and the installed daemon receipt.
GRAPH_TIMEOUT_BY_VERB = {"query": 1300, "cquery": 2500, "aquery": 2500}


def repository_environment(entries):
    names = set()
    argv = []
    for value in entries:
        name, equals, contents = value.partition("=")
        if (not equals or not contents or "\0" in value
                or not re.fullmatch(r"[A-Za-z_][A-Za-z_0-9]*", name)
                or name in names):
            raise ValueError("repository overrides must be unique reviewed NAME=VALUE rows")
        names.add(name)
        argv.append(f"--repo_env={value}")
    if not argv:
        raise ValueError("supply the reviewed repository environment explicitly")
    return argv


def identity(info):
    return info.st_dev, info.st_ino


def _elf_digest(expected):
    if not isinstance(expected, str) or not DIGEST.fullmatch(expected):
        raise ValueError("expected an explicit REAPI image digest")
    digest, size = expected.split("/")
    size = int(size)
    if size > MAX_ELF_BYTES:
        raise ValueError("executable size exceeds its bound")
    return digest, size


def _elf_header(header):
    if (header[:7] != b"\x7fELF\x02\x01\x01"
            or header[16:20] not in (b"\x02\x00\x3e\x00", b"\x03\x00\x3e\x00")):
        raise ValueError("expected one executable Linux x86-64 ELF")


def verified_elf(path, expected):
    expected_hash, size = _elf_digest(expected)
    if path.resolve(strict=True) != path:
        raise ValueError("expected a canonical regular executable path")
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb", buffering=0) as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or not info.st_mode & 0o111:
            raise ValueError("expected a regular executable")
        if info.st_size != size:
            raise ValueError("executable size differs from its reviewed receipt")
        header = stream.read(20)
        _elf_header(header)
        digest = hashlib.sha256(header)
        left = size - len(header)
        while left:
            block = stream.read(min(left, 1 << 20))
            if not block:
                raise ValueError("executable shrank while checking its receipt")
            digest.update(block)
            left -= len(block)
        if stream.read(1):
            raise ValueError("executable grew while checking its receipt")
        end = os.fstat(stream.fileno())

    def stamp(info):
        return (*identity(info), info.st_mtime_ns, info.st_ctime_ns, info.st_size, info.st_mode)

    if (digest.hexdigest() != expected_hash or stamp(end) != stamp(info)
            or stamp(path.lstat()) != stamp(info)):
        raise ValueError("executable bytes or identity differ from the receipt")
    return identity(info), stat.S_IMODE(info.st_mode)


def _clone_action_extent(source, target, size):
    command = getattr(fcntl, "FICLONERANGE", None)
    if command is None:
        return False
    try:
        # Linux file_clone_range. Positive src_length bounds the ioctl.
        fcntl.ioctl(target, command, struct.pack("=qQQQ", source, 0, size, 0))
    except OSError as error:
        if error.errno not in (errno.EXDEV, errno.EINVAL, errno.ENOTTY,
                               errno.ENOSYS, errno.EOPNOTSUPP):
            raise
        return False
    return True


@contextmanager
def _stage_action_harness(path, scratch, disk_growth):
    """Own one disk-backed, read-only witness descriptor until the scope exits."""
    source_path = path.resolve(strict=True)
    fd = os.open(source_path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with ExitStack() as cleanup:
        with (os.fdopen(fd, "rb", buffering=0) as source,
              tempfile.TemporaryFile(dir=scratch) as writer):
            info = os.fstat(fd)
            if (not stat.S_ISREG(info.st_mode) or not 20 <= info.st_size <= MAX_ELF_BYTES
                    or info.st_mode & (stat.S_ISUID | stat.S_ISGID)
                    or not os.access(f"/proc/self/fd/{fd}", os.X_OK, effective_ids=True)):
                raise ValueError("expected a bounded executable Action witness")
            try:
                os.getxattr(fd, "security.capability")
            except OSError as error:
                if error.errno not in (errno.ENODATA, errno.EOPNOTSUPP):
                    raise
            else:
                raise ValueError("unexpected Action witness file capabilities")

            if not _clone_action_extent(fd, writer.fileno(), info.st_size):
                remaining = info.st_size
                while remaining:
                    block = source.read(min(1 << 20, remaining))
                    if not block:
                        raise ValueError("Action witness shrank while staging")
                    writer.write(block)
                    remaining -= len(block)
                    disk_growth.check()
                if source.read(1):
                    raise ValueError("Action witness grew while staging")
            writer.flush()
            stamp = PinnedActionHarness.stamp(info)
            if (PinnedActionHarness.stamp(os.fstat(fd)) != stamp
                    or PinnedActionHarness.stamp(source_path.lstat()) != stamp
                    or os.fstat(writer.fileno()).st_size != info.st_size):
                raise ValueError("Action witness identity changed while staging")
            os.fchmod(writer.fileno(), (stat.S_IMODE(info.st_mode) & 0o555) | 0o500)
            read_only = os.open(f"/proc/self/fd/{writer.fileno()}", os.O_RDONLY | os.O_CLOEXEC)
            cleanup.callback(os.close, read_only)
        # Close the sole write-mode descriptor before exec. The staged inode
        # has no pathname to replace between successive witness invocations.
        disk_growth.check()
        image = PinnedActionHarness(
            source_path, read_only, PinnedActionHarness.stamp(os.fstat(read_only)),
        )
        with os.fdopen(read_only, "rb", buffering=0, closefd=False) as reader:
            header = reader.read(20)
            _elf_header(header)
            digest = hashlib.sha256(header)
            remaining = info.st_size - len(header)
            while remaining:
                block = reader.read(min(1 << 20, remaining))
                if not block:
                    raise ValueError("staged Action witness shrank during verification")
                digest.update(block)
                remaining -= len(block)
            if reader.read(1):
                raise ValueError("staged Action witness grew during verification")
        image.check()
        yield image, f"{digest.hexdigest()}/{info.st_size}"


def profile_flags(path):
    with path.open("rb") as stream:
        data = stream.read(64 * 1024 + 1)
    if len(data) > 64 * 1024:
        raise ValueError("Stage 0 profile exceeds its byte bound")
    profile = json.loads(data)
    repositories = profile["repository_flags"]
    if (profile["release_flags"] != list(RELEASE_FLAGS) or not isinstance(repositories, list)
            or not 5 <= len(repositories) <= 64
            or any(not isinstance(flag, str) or "\0" in flag or len(flag) > 4096
                   or (flag != "--lockfile_mode=off" and not flag.startswith((
                       "--registry=file:///", "--distdir=/", "--repository_cache=/",
                   ))) for flag in repositories)
            or len(set(repositories)) != len(repositories)
            or "--lockfile_mode=off" not in repositories
            or sum(flag.startswith("--registry=") for flag in repositories) != 2
            or sum(flag.startswith("--repository_cache=") for flag in repositories) != 1
            or not any(flag.startswith("--distdir=") for flag in repositories)):
        raise ValueError("use the reviewed local Stage 0 registry profile")
    worker = profile["worker_reapi_digest"]
    if not isinstance(worker, str) or not DIGEST.fullmatch(worker):
        raise ValueError("Stage 0 profile has no exact worker pin")
    return repositories, hashlib.sha256(data).hexdigest(), worker


def _unique_build_fields(pairs):
    fields = {}
    for key, value in pairs:
        if key in fields:
            raise ValueError("duplicate public Build receipt field")
        fields[key] = value
    return fields


def _require_completed_warm_build(result):
    if result.returncode == 0:
        return
    # The managed server writes invalidated_files only after retiring the
    # serialized Build request. The CLI's local transport errors omit it.
    refused = []
    if result.returncode == 2:
        for line in result.stderr.splitlines():
            if not line.startswith(b'{"error":'):
                continue
            try:
                row = json.loads(line, object_pairs_hook=_unique_build_fields)
            except ValueError:
                continue
            if (set(row) == {"error", "command", "message", "runtime_mode", "invalidated_files"}
                    and row["command"] == "build" and row["runtime_mode"] == "daemon"
                    and isinstance(row["error"], str) and isinstance(row["message"], str)
                    and type(row["invalidated_files"]) is int and row["invalidated_files"] >= 0):
                refused.append(row)
    if len(refused) != 1:
        raise RuntimeError("warm Build did not return a completed daemon response")


def _check_stage_boundary(active, expected, daemon, generation, *, controller=None):
    info = active.lstat()
    if not stat.S_ISDIR(info.st_mode) or identity(info) != expected:
        raise RuntimeError("bootstrap stage output custody changed")
    sampled = daemon.sample() if controller is None else controller.sample(daemon)
    if sampled != generation:
        raise RuntimeError("installed daemon generation changed between checkpoints")


def build_receipt(result, warm, *, report=None, stage=None, seconds=None,
                  require_producer_outputs=False):
    if result.returncode:
        raise RuntimeError(f"public Build exited {result.returncode}, stderr tail {result.stderr[-3072:]!r}")
    lines = [line for line in result.stderr.splitlines()
             if line.startswith(b'{"success":true,"command":"build",')]
    if len(lines) != 1:
        raise RuntimeError("expected one public Build success receipt")
    row = json.loads(lines[0], object_pairs_hook=_unique_build_fields)
    count_names = ("reapi_actions", "direct_local_actions", "ac_hits", "ac_misses")
    execution_counts = tuple(row.get(key) for key in count_names)
    if report is not None:
        counts = {
            key: count for key, count in zip(count_names, execution_counts)
            if type(count) is int and 0 <= count <= 1 << 32
        }
        materialized = row.get("materialized_outputs")
        if isinstance(materialized, list):
            counts["materialized_count"] = len(materialized)
        report("public_bootstrap_build_execution", stage=stage, warm=warm, seconds=seconds, **counts)
    receipt = row["bootstrap_receipt"]
    if "incomplete" in receipt:
        raise RuntimeError(f"public Build returned an incomplete bootstrap receipt: {str(receipt['incomplete'])[:512]}")
    count = receipt.get("planned_actions")
    actions = row["action_digests"]
    hits = receipt.get("cache_hits_by_action")
    if (type(receipt.get("version")) is not int or receipt["version"] != 1
            or type(count) is not int or not 0 < count <= MAX_ACTIONS
            or row["runtime_mode"] != "daemon" or row["completed_boundary"] != "reapi_native_execution"
            or any(type(value) is not int for value in execution_counts)
            or execution_counts != (count, 0, count if warm else 0, 0 if warm else count)
            or not isinstance(actions, list) or len(actions) != count
            or not all(isinstance(action, str) and DIGEST.fullmatch(action) for action in actions)
            or not isinstance(hits, list) or len(hits) != count or any(hit is not warm for hit in hits)):
        raise RuntimeError("public Build does not prove the requested cache disposition for every action")
    producers = receipt.get("producer_sha256")
    if (not isinstance(producers, list) or len(producers) != count
            or not all(isinstance(item, str) and PRODUCER_SHA256.fullmatch(item) for item in producers)
            or len(set(producers)) != count):
        raise RuntimeError("public Build is missing valid producer fingerprints")
    outputs = receipt.get("producer_output_sha256")
    refusal = receipt.get("producer_output_incomplete")
    if ("producer_output_sha256" in receipt
            and (not isinstance(outputs, list) or len(outputs) != count
                 or not all(isinstance(item, str) and PRODUCER_SHA256.fullmatch(item) for item in outputs)
                 or len(set(outputs)) != count or "producer_output_incomplete" in receipt)):
        raise RuntimeError("public Build returned invalid producer output commitments")
    if ("producer_output_incomplete" in receipt
            and (not isinstance(refusal, str) or not 0 < len(refusal) <= 256 or not refusal.isprintable())):
        raise RuntimeError("public Build returned invalid producer output commitment refusal")
    if outputs is None:
        reason = refusal or "producer output commitments absent"
        if report is not None:
            report("public_bootstrap_producer_outputs_incomplete", stage=stage, warm=warm, reason=reason)
        if require_producer_outputs:
            raise RuntimeError(f"public Build lacks required producer output commitments: {reason}")
    output = receipt["published_output"]
    path = output["path"]
    if (output.get("kind") != "file" or output.get("owner") != f"@@{TARGET}"
            or output.get("wire_executable") is not True
            or not isinstance(path, str) or not OUTPUT.fullmatch(path)
            or type(output["producer"]) is not int or not 0 <= output["producer"] < count
            or not isinstance(output["digest"], str) or not DIGEST.fullmatch(output["digest"])):
        raise RuntimeError("public Build does not attest the selected Slug executable")
    publications = receipt["published_outputs"]
    materialized = row["materialized_outputs"]
    validate_publications(
        publications, materialized, output, count, require_directory_paths=require_producer_outputs,
    )
    return actions, output, (publications, materialized), producers, outputs


def validate_publications(publications, materialized, primary, count, *, require_directory_paths=False):
    if (not isinstance(publications, list) or not 0 < len(publications) <= MAX_PUBLISHED_OUTPUTS
            or not isinstance(materialized, list)
            or any(not isinstance(digest, str) or not OUTPUT_DIGEST.fullmatch(digest)
                   for digest in materialized)):
        raise RuntimeError("public Build has no bounded publication inventory")
    end = path_bytes = 0
    paths = set()
    for item in publications:
        spelling = item["path"]
        if not isinstance(spelling, str):
            raise RuntimeError("public Build has a malformed publication path")
        parts = spelling.split("/")
        size = len(spelling.encode("utf-8"))
        path_bytes += size
        if (size > 4096 or path_bytes > MAX_PUBLISHED_PATH_BYTES or spelling in paths
                or len(parts) < 4 or parts[0] != "bazel-out" or parts[2] != "bin"
                or not OUTPUT_CONFIG.fullmatch(parts[1])
                or any(part in ("", ".", "..") for part in parts) or "\0" in spelling):
            raise RuntimeError("public Build has an invalid or duplicate publication path")
        paths.add(spelling)
        producer, kind, physical = item["producer"], item["kind"], item["physical_kind"]
        start, length = item["materialized_start"], item["materialized_count"]
        if (type(producer) is not int or not 0 <= producer < count
                or type(start) is not int or start != end or type(length) is not int
                or not 0 <= length <= len(materialized) - end
                or (kind, physical) not in (("file", "file"), ("file", "symlink"),
                                            ("directory", "directory"), ("runfiles_tree", "directory"))
                or kind == "file" and length != 1
                or kind == "runfiles_tree" and length != 0):
            raise RuntimeError("public Build has an invalid publication producer, kind, or digest range")
        layout = item.get("directory_paths_sha256")
        if ("directory_paths_sha256" in item and
                (kind != "directory" or not isinstance(layout, str)
                 or not PRODUCER_SHA256.fullmatch(layout))
                or kind == "directory" and require_directory_paths and layout is None):
            raise RuntimeError("public Build lacks a valid ordinary directory path commitment")
        end += length
        if spelling == primary["path"] and (
            producer != primary["producer"] or (kind, physical) != ("file", "file")
            or materialized[start:end] != [primary["digest"]]
        ):
            raise RuntimeError("publication inventory disagrees with the selected Slug executable")
    if end != len(materialized) or primary["path"] not in paths:
        raise RuntimeError("publication inventory does not cover the selected Slug executable and all digests")


def _requested_publication_commitment(producer, publication):
    """Use the Aquery root framing, excluding local paths and Build plan positions."""
    kind = {"file": 1, "directory": 2, "runfiles_tree": 4}[publication["kind"]]
    path = publication["path"].encode("utf-8")
    return hashlib.sha256(
        b"slug.bootstrap-requested-root\0\x01" + bytes.fromhex(producer) + bytes([kind])
        + len(path).to_bytes(8, "big") + path
    ).hexdigest()


def _prerequisite_commitment(producers):
    digest = hashlib.sha256(b"slug.bootstrap-prerequisite-membership\0\x01")
    digest.update(len(producers).to_bytes(8, "big"))
    for producer in sorted(producers):
        digest.update(bytes.fromhex(producer))
    return len(producers), digest.hexdigest()


def _requested_publication_roots_status(commitments, producers, publications):
    if not commitments:
        return "missing_witness"
    expected = set(commitments)
    actual = {
        _requested_publication_commitment(producers[row["producer"]], row)
        for row in publications
    }
    if not expected.issubset(actual):
        return "missing_requested"
    # Coupled runfiles and alias backing require the same graph proof as
    # ordinary roots before strict qualification can accept them.
    if len(publications) != len(commitments) or actual != expected:
        return "unverified_supplement"
    return "exact"


def _json_digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def _build_digests(actions, output):
    return {
        "action_order_sha256": _json_digest(actions),
        "action_membership_sha256": _json_digest(sorted(actions)),
        "selected_action_digest": actions[output["producer"]],
        "manifest_sha256": output["manifest_sha256"],
        "publication_sha256": _json_digest(output),
        "executable_digest": output["digest"],
    }


def _cache_records(root: Path, actions: list[str]) -> dict[str, tuple[int, str]]:
    # The verified NativeLink v1.7.1 worker stores each encoded ActionResult
    # under the Action digest. FilesystemStore V2 encodes that digest and a
    # separate write generation in d2/<hash>-<Action size>-<generation>.
    # https://github.com/TraceMachina/nativelink/blob/v1.7.1/nativelink-worker/src/running_actions_manager.rs#L2751-L2784
    # https://github.com/TraceMachina/nativelink/blob/v1.7.1/nativelink-store/src/filesystem_store.rs#L766-L791
    if len(actions) > MAX_ACTIONS:
        raise RuntimeError("invalid action cache membership request")
    expected = set(actions)
    if len(expected) != len(actions):
        raise RuntimeError("invalid action cache membership request")

    def stamp(info):
        return (*identity(info), info.st_size, info.st_mtime_ns, info.st_ctime_ns)

    records = {}
    remaining_bytes = MAX_ACTION_CACHE_BYTES
    with ExitStack() as cleanup:
        def directory(path, parent=None):
            fd = os.open(path, DIRECTORY_FLAGS, dir_fd=parent)
            cleanup.callback(os.close, fd)
            return fd

        content = directory("content", directory("ac", directory(root)))
        before = stamp(os.fstat(content))
        with os.scandir(content) as entries:
            folders = set()
            for entry in entries:
                if entry.name not in {"d2", "s2"} or not entry.is_dir(follow_symlinks=False):
                    raise RuntimeError("unexpected NativeLink action cache layout")
                folders.add(entry.name)
        if folders != {"d2", "s2"}:
            raise RuntimeError("missing NativeLink action cache layout")
        digests, strings = directory("d2", content), directory("s2", content)
        digests_before = stamp(os.fstat(digests))
        strings_before = stamp(os.fstat(strings))
        with os.scandir(strings) as entries:
            if next(entries, None) is not None:
                raise RuntimeError("unexpected NativeLink string-keyed action cache record")
        with os.scandir(digests) as entries:
            for entry in entries:
                match = NATIVELINK_DIGEST_FILE.fullmatch(entry.name)
                if match is None:
                    raise RuntimeError("invalid NativeLink action cache record name")
                digest_hash, action_size, generation = match.groups()
                generation = int(generation)
                if int(action_size) >= 1 << 63 or generation >= 1 << 64:
                    raise RuntimeError("invalid NativeLink action cache record key")
                digest = f"{digest_hash}/{action_size}"
                if digest not in expected or digest in records:
                    raise RuntimeError("NativeLink action cache has an unreported or duplicate Action key")
                fd = os.open(entry.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=digests)
                with os.fdopen(fd, "rb", buffering=0) as stream:
                    info = os.fstat(fd)
                    if not stat.S_ISREG(info.st_mode) or not 0 <= info.st_size <= remaining_bytes:
                        raise RuntimeError("invalid NativeLink action cache body or byte budget")
                    remaining_bytes -= info.st_size
                    left = info.st_size
                    body = hashlib.sha256()
                    while left:
                        block = stream.read(min(left, 64 << 10))
                        if not block:
                            raise RuntimeError("NativeLink action cache body shrank")
                        body.update(block)
                        left -= len(block)
                    if stream.read(1) or stamp(os.fstat(fd)) != stamp(info):
                        raise RuntimeError("NativeLink action cache body changed during read")
                records[digest] = generation, body.hexdigest()
        if (stamp(os.fstat(content)) != before or stamp(os.fstat(digests)) != digests_before
                or stamp(os.fstat(strings)) != strings_before):
            raise RuntimeError("NativeLink action cache changed during read")
    if records.keys() != expected:
        raise RuntimeError("NativeLink action cache lacks reported Action keys")
    return records


def _action_difference(first, second):
    first_counts, second_counts = Counter(first), Counter(second)
    first_difference = None
    differing_positions = 0
    for ordinal, (left, right) in enumerate(zip_longest(first, second)):
        if left != right:
            differing_positions += 1
            if first_difference is None:
                first_difference = {"ordinal": ordinal, "first": left, "second": right}
    return {
        "differing_positions": differing_positions,
        "first_difference": first_difference,
        "first_only_occurrences": sum((first_counts - second_counts).values()),
        "second_only_occurrences": sum((second_counts - first_counts).values()),
    }


def _report_checkpoint(phase, **fields):
    print(json.dumps({"phase": phase, **fields}, sort_keys=True), file=sys.stderr, flush=True)


def _directory_paths_sha256(manifest, descendants, prefix, directories, files):
    digest = hashlib.sha256(b"slug.bootstrap-publication-paths\0\x01")
    for kind, count in (("directory", directories), ("file", files)):
        digest.update(count.to_bytes(8, "big"))
        if kind == "directory":
            digest.update(bytes(8))  # The root has an empty relative path.
        for index in descendants:
            leaf = manifest[index]
            if leaf["type"] == kind:
                path = leaf["path"]
                encoded = path[len(prefix):].encode("utf-8")
                digest.update(len(encoded).to_bytes(8, "big"))
                digest.update(encoded)
    return digest.hexdigest()


def publication(active, received, inventory):
    primary = received["path"].partition("/")[2]
    rows, digests = inventory
    expected_hash, primary_size = _elf_digest(received["digest"])
    manifest, (info, header) = collect_publication_manifest(
        active, rows, primary, primary_size, CONFIGURATION_MARKERS,
    )
    if not info.st_mode & 0o111:
        raise ValueError("expected a regular executable")
    _elf_header(header)
    image, mode = identity(info), stat.S_IMODE(info.st_mode)
    path = active / primary
    by_path = {entry["path"]: entry for entry in manifest}
    selected = by_path[primary]
    if selected["digest"] != expected_hash:
        raise RuntimeError("published executable digest differs from its receipt")
    for item in rows:
        entry = by_path.get(item["path"].partition("/")[2])
        if entry is None or entry["type"] != item["physical_kind"]:
            raise RuntimeError("publication inventory differs from the physical stage output paths or kinds")
        if item["physical_kind"] == "file":
            actual = f"{entry['digest']}/{entry['size']}"
            if actual != digests[item["materialized_start"]]:
                raise RuntimeError("published file does not match its physical digest")
        elif item["kind"] == "directory":
            prefix = entry["path"] + "/"
            # Both walks order ordinary directory leaves by relative path.
            # Preserve that association when checking the physical publication.
            directories = 1
            actual = []
            first = bisect_left(manifest, prefix, key=lambda leaf: leaf["path"])
            end = first
            for index in range(first, len(manifest)):
                leaf = manifest[index]
                if not leaf["path"].startswith(prefix):
                    break
                end = index + 1
                if leaf["type"] == "directory":
                    directories += 1
                elif leaf["type"] == "file":
                    actual.append(f"{leaf['digest']}/{leaf['size']}")
            start = item["materialized_start"]
            expected = digests[start:start + item["materialized_count"]]
            if actual != expected:
                raise RuntimeError("published directory does not match its ordered physical file digests")
            if (expected_layout := item.get("directory_paths_sha256")) is not None:
                paths = _directory_paths_sha256(manifest, range(first, end), prefix, directories, len(actual))
                if paths != expected_layout:
                    raise RuntimeError("published directory does not match its verified relative paths")
    return (path, image), {
        **received, "mode": mode, "manifest_entries": len(manifest),
        "manifest_sha256": _json_digest(manifest), "publication_rows": len(rows),
        "publication_inventory_sha256": _json_digest(inventory),
    }


def _clear_stage_publication(active, expected, scratch):
    # The output root and configuration claims remain attached to the daemon.
    # TemporaryDirectory removes sealed stage trees without following symlinks.
    with ExitStack() as fds:
        root = os.open(active, DIRECTORY_FLAGS)
        fds.callback(os.close, root)
        root_info = os.fstat(root)
        if identity(root_info) != expected or root_info.st_uid != os.geteuid():
            raise RuntimeError("refusing to clear a different stage output root")
        marker = os.stat(CONFIGURATION_MARKERS, dir_fd=root, follow_symlinks=False)
        if (not stat.S_ISDIR(marker.st_mode) or marker.st_uid != os.geteuid()
                or marker.st_dev != expected[0]):
            raise RuntimeError("stage output configuration claims are not an owned directory")
        with tempfile.TemporaryDirectory(prefix="replay-", dir=scratch) as parked:
            destination = os.open(parked, DIRECTORY_FLAGS)
            try:
                info = os.fstat(destination)
                if info.st_dev != expected[0] or info.st_uid != os.geteuid() or info.st_mode & 0o077:
                    raise RuntimeError("warm reset requires same-filesystem private scratch")
                for name in os.listdir(root):
                    if name != CONFIGURATION_MARKERS:
                        os.rename(name, name, src_dir_fd=root, dst_dir_fd=destination)
            finally:
                os.close(destination)
            if (os.listdir(root) != [CONFIGURATION_MARKERS] or identity(active.lstat()) != expected
                    or identity(os.stat(CONFIGURATION_MARKERS, dir_fd=root, follow_symlinks=False))
                    != identity(marker)):
                raise RuntimeError("stage output was not cleared under the same custody")


class _GraphCaptureAbort(Exception):
    def __init__(self, verb, evidence, *, kind):
        super().__init__(verb)
        self.verb = verb
        self.evidence = evidence
        self.kind = kind


def graph_capture(run, repositories, configured, *, stage, report, typed=False, verbs=GRAPH_VERBS,
                  bazel_query_topology=None, stop_on_incomplete=False, require_complete=False,
                  verify_result=None):
    # Byte-exact same-tool graph projections. Do not rewrite path/configuration
    # tokens or claim cross-tool typed normalization from text.
    dependency = f"deps({TARGET})"
    cases = {
        "query": [dependency, "--output=graph", "--nograph:factored", *repositories,
                  *(flag for flag in configured if flag.startswith("--repo_env="))],
        "cquery": [dependency, "--output=graph", "--noimplicit_deps", "--nograph:factored", *configured],
        "aquery": [dependency, "--output=text", "--include_file_write_contents", *configured],
    }
    evidence = {}
    for verb in verbs:
        flags = cases[verb]
        aborted = None
        try:
            result = run([verb, *flags, *(["--slug_graph_receipt"] if typed else [])], MAX_GRAPH_LOG)
        except DiskGrowthExceeded:
            raise
        except subprocess.TimeoutExpired as error:
            aborted = error, "timeout"
            row = {"error": "TimeoutExpired"}
        except CaptureOutputLimit as error:
            aborted = error, "capture_limit"
            row = {"error": "CaptureOutputLimit", "stream": error.stream, "limit": error.limit}
        except InstalledStageObserverError as error:
            aborted = error, "custody_refused"
            row = {"error": type(error).__name__, "observer_status": error.status,
                   "observer_reason": error.reason, "matched_roles": list(error.matched_roles)}
        except RuntimeError as error:
            row = {"error": type(error).__name__}
        else:
            if verify_result is not None:
                verify_result()
            if result.returncode or not result.stdout:
                row = {"exit": result.returncode, "stderr_tail": repr(result.stderr[-512:])}
            else:
                row = {"bytes": len(result.stdout), "sha256": hashlib.sha256(result.stdout).hexdigest()}
                if verb == "query" and bazel_query_topology is not None:
                    try:
                        topology = compare_release_query_topology(bazel_query_topology, result.stdout)
                    except ValueError as error:
                        topology = {"matched": False, "error": str(error)}
                    row["bazel_endpoint_topology"] = topology
                if typed:
                    try:
                        sections, coverage, refusal = decode_graph_sidecar(result.stderr, verb)
                        row["typed"] = {"sections": sections, "coverage": coverage}
                        if refusal is not None:
                            row["typed"]["refusal"] = refusal
                    except ValueError as error:
                        row["typed"] = {"error": str(error)[-300:]}
                    if verb == "aquery":
                        try:
                            row["rustc_parameter_projection"] = decode_rustc_parameter_projection(result.stderr)
                        except ValueError as error:
                            row["rustc_parameter_projection_error"] = True
                            row["rustc_parameter_projection_reason"] = str(error)[-96:]
                        declarations = row["typed"].get("sections", {}).get("aquery_declarations")
                        try:
                            roots, refusal = decode_aquery_requested_roots(result.stderr, declarations)
                        except ValueError:
                            row["requested_publication_roots_error"] = True
                        else:
                            if roots is not None:
                                row["requested_publication_roots"] = roots
                            if refusal is not None:
                                row["requested_publication_roots_refusal"] = refusal
                        try:
                            prerequisites = decode_aquery_prerequisites(
                                result.stderr, declarations, MAX_ACTIONS,
                            )
                        except ValueError:
                            row["prerequisite_membership_error"] = True
                        else:
                            if prerequisites is not None:
                                row["prerequisite_membership"] = prerequisites
                        try:
                            crate_root = decode_rustc_crate_root_projection(
                                result.stderr, declarations, row.get("rustc_parameter_projection"),
                            )
                        except ValueError as error:
                            row["rustc_crate_root_projection_error"] = True
                            row["rustc_crate_root_projection_reason"] = str(error)[-96:]
                        else:
                            if crate_root is not None:
                                row["rustc_crate_root_projection"] = crate_root
                    try:
                        omissions = decode_omission_samples(result.stderr, verb)
                    except ValueError:
                        row["omission_diagnostics_error"] = True
                    else:
                        if omissions is not None:
                            row["omission_diagnostics"] = omissions
            if typed and verb == "cquery":
                sections = row.get("typed", {}).get("sections")
                crate_rows = (sections or {}).get("selected_rules_rust_crate_fields", {}).get("rows")
                if sections is not None:
                    total = row["typed"]["coverage"].get("native_default_auxiliary_unprojected")
                    try:
                        auxiliary = decode_native_default_auxiliary(result.stderr, total)
                    except ValueError:
                        row["native_default_auxiliary_diagnostics_error"] = True
                    else:
                        if auxiliary is not None:
                            row["native_default_auxiliary_diagnostics"] = auxiliary
                    try:
                        source_targets = decode_crate_source_targets(result.stderr, crate_rows)
                    except ValueError:
                        row["crate_source_targets_error"] = True
                    else:
                        if source_targets is not None:
                            row["crate_source_targets"] = source_targets
                refused = (row.get("typed", {}).get("refusal") is not None
                           or result.returncode != 0 and not result.stdout)
                if sections is not None or refused:
                    try:
                        shapes = decode_crate_info_shapes(result.stderr, crate_rows, diagnostic_only=refused)
                    except ValueError:
                        row["crate_info_shapes_error"] = True
                    else:
                        if shapes is not None:
                            field = "crate_info_shapes_after_refusal" if refused else "crate_info_shapes"
                            row[field] = shapes
        evidence[verb] = row
        report("public_bootstrap_graph", stage=stage, verb=verb, evidence=row)
        if stop_on_incomplete and aborted is not None:
            error, kind = aborted
            raise _GraphCaptureAbort(verb, evidence, kind=kind) from error
        if require_complete and not _complete_graph(verb, row):
            break
    return evidence


@contextmanager
def _stage_nativelink(binary, backend_root, cas_retention_bytes, observation, *,
                      _probe_entrypoint=None):
    if _probe_entrypoint is not None and observation is None:
        raise ValueError("a probe entrypoint requires a worker custody observation")
    launch = {} if observation is None else {
        "worker_executable_pins": WORKER_EXECUTABLE_PINS,
        "worker_image_digest": observation["nativelink_image_digest"],
    }
    if _probe_entrypoint is not None:
        launch["_probe_entrypoint"] = _probe_entrypoint
    try:
        backend = start_nativelink(
            binary, backend_root, (WORKER_ABI,),
            cas_retention_bytes=cas_retention_bytes, active_input_leases=True, **launch,
        )
        try:
            yield backend
        finally:
            probe_exits = stop_nativelink(backend)
            if observation is not None:
                if _probe_entrypoint is not None:
                    observation["verified_probe_exit_1"] = probe_exits
                observation["status"] = "closed"
    except NativeLinkExecutableCustodyError as error:
        if observation is not None:
            observation.update(
                status="forbidden_exec" if error.matched_roles else "incomplete",
                matched_roles=list(error.matched_roles),
                reason=str(error),
            )
        raise


@contextmanager
def _stage_daemon(base, binary, launch_identity, observer, observation):
    with observer as controller:
        with InstalledDaemon(base, binary) as daemon:
            if daemon.binary != launch_identity:
                raise RuntimeError("managed daemon image differs from the verified launch ELF")
            yield daemon, controller
        if controller is not None:
            try:
                retired = controller.retire()
            except InstalledStageObserverError as error:
                observation.update(
                    status="forbidden_exec" if error.matched_roles else "incomplete",
                    observer_status=error.status, matched_roles=list(error.matched_roles),
                    retirement_error=error.reason,
                )
            except (OSError, RuntimeError, subprocess.SubprocessError) as error:
                observation["retirement_error"] = str(error)[:192]
            else:
                observation.update(
                    status="closed", observer_pid=retired.observer_pid,
                    daemon_pid=retired.daemon_pid, client_execs=retired.clients,
                )


def _closed_installed_outer(stage, expected_clients):
    custody = stage.get("installed_executable_custody", {})
    observer_pid = custody.get("observer_pid")
    daemon_pid = custody.get("daemon_pid")
    return (
        custody.get("scope") == "installed_outer"
        and custody.get("status") == "closed"
        and type(observer_pid) is int and observer_pid > 0
        and type(daemon_pid) is int and daemon_pid > 0 and daemon_pid != observer_pid
        and custody.get("launch_digest") == stage["launch_digest"]
        and custody.get("launch_file_identity") == stage["launch_file_identity"]
        and custody.get("launch_mode") == stage["launch_mode"]
        and daemon_pid == stage["generation"]
        and custody.get("client_execs") == expected_clients
    )


def _executable_custody_missing(rows):
    missing = []
    if not all(_closed_installed_outer(rows[name], clients)
               for name, clients in (("stage1", 4), ("stage2", 5))):
        missing.append("installed_outer")
    if not all(rows[name].get("worker_executable_custody", {}).get("status") == "closed"
               for name in ("stage1", "stage2")):
        missing.append("nativelink_worker")
    return missing


@contextmanager
def _stage_with_native_store(custody, name, *, on_retired=None):
    storage = tempfile.TemporaryDirectory(prefix="n-", dir=custody.scratch, delete=False)
    try:
        with storage as directory, custody.stage(name) as active:
            yield active, Path(directory)
    finally:
        # The stage waits for its writers before restoring the original output.
        # An uncertain restoration keeps the store in the recovery scratch.
        if not custody.recovery_required:
            storage.cleanup()
            if on_retired is not None:
                on_retired()


def _typed_graph_inputs(row):
    evidence = row.get("typed", {})
    return evidence.get("sections", {}), evidence.get("coverage", {})


def _typed_graph_coverage(graphs):
    coverage = {}
    for verb in GRAPH_VERBS:
        fields = _typed_graph_inputs(graphs.get(verb, {}))
        coverage[verb] = compare_graph_evidence(verb, fields, fields)["coverage_complete"]
    return coverage


def _complete_graph(verb, row):
    fields = _typed_graph_inputs(row)
    return "sha256" in row and compare_graph_evidence(verb, fields, fields)["coverage_complete"]


def run_stages(
    custody, options, *, disk_growth: DiskGrowthGuard | None = None,
    retained_probe=False, warm_republish_only=False, qualify=False,
):
    """Run the fixed point or a one-stage retained replay probe."""
    with ExitStack() as images:
        return _run_stages(
            custody, options, images, disk_growth=disk_growth, retained_probe=retained_probe,
            warm_republish_only=warm_republish_only, qualify=qualify,
        )


def _run_stages(
    custody, options, images, *, disk_growth, retained_probe, warm_republish_only, qualify,
):
    typed = retained_probe or getattr(options, "typed_graphs", False)
    directory_witness = getattr(options, "action_directory_witness", False)
    if warm_republish_only and (typed or directory_witness):
        raise ValueError("warm republish-only mode cannot request graph or Directory comparison")
    single_stage = retained_probe or warm_republish_only
    action_harness = getattr(options, "action_witness_harness", None)
    if qualify and (single_stage or not typed or action_harness is None):
        raise ValueError("strict qualification requires two stages, typed graphs, and an Action witness")
    repositories, profile_digest, worker = profile_flags(options.profile)
    repo_env = repository_environment(options.repo_env)
    configured = [*repositories, *RELEASE_FLAGS, "--compilation_mode=opt",
                  "--@rules_rust//rust/toolchain/channel=nightly", *repo_env]
    report = getattr(options, "report", _report_checkpoint)
    if directory_witness and action_harness is None:
        raise ValueError("Directory witness requires the compiled Action witness harness")
    archives = {}
    stage0 = options.stage0.absolute()
    nativelink = options.nativelink.resolve(strict=True)
    size = nativelink.stat().st_size
    nativelink_digest = f"{NATIVELINK_SHA256}/{size}"
    verified_elf(nativelink, nativelink_digest)
    observe_worker = getattr(options, "worker_executable_custody", False)
    observer_digest = getattr(options, "installed_executable_custody", None)
    if observer_digest is not None:
        observer_python = Path(sys.executable).resolve(strict=True)
        verified_python = verified_elf(observer_python, observer_digest)
        running_python = Path("/proc/self/exe").stat()
        if verified_python != (identity(running_python), stat.S_IMODE(running_python.st_mode)):
            raise RuntimeError("stage observer interpreter differs from the verified running image")
    scratch, workspace = custody.scratch, custody.checkout
    if disk_growth is None:
        disk_growth = DiskGrowthGuard(scratch, options.disk_growth_bytes)
    elif disk_growth.path != scratch:
        raise ValueError("bootstrap disk guard must monitor the custody scratch")
    disk_growth.check()
    if action_harness is not None:
        action_harness, harness_digest = images.enter_context(
            _stage_action_harness(action_harness, scratch, disk_growth),
        )
        report("public_bootstrap_action_witness_image", digest=harness_digest)
    env = scratch_env(scratch)
    stage_identity = {}
    rows = {}
    graph_matches = {}
    typed_matches = {}
    cold_matches = {}
    action_component_comparison = None
    action_components_verified = False
    early_refusal = None
    warm_report = None
    binary, expected = stage0, options.stage0_digest

    for number in (1,) if single_stage else (1, 2):
        name = f"stage{number}"
        launch_identity, launch_mode = verified_elf(binary, expected)
        if number == 2 and (launch_identity, launch_mode) != first_image:
            raise RuntimeError("Stage 2 launch image identity or mode differs from Stage 1 publication")
        graph_abort = None
        worker_observation = None
        installed_observation = None
        store_options = {}
        if observer_digest is not None:
            installed_observation = {
                "scope": "installed_outer",
                "observer_image_digest": observer_digest,
                "launch_digest": expected,
                "launch_file_identity": launch_identity,
                "launch_mode": launch_mode,
                "pinned_executors": WORKER_EXECUTABLE_PINS,
                "status": "incomplete",
            }
        if observe_worker:
            worker_observation = {
                "scope": "nativelink_worker",
                "nativelink_image_digest": nativelink_digest,
                "pinned_executors": WORKER_EXECUTABLE_PINS,
                "status": "incomplete",
            }
        if worker_observation is not None or installed_observation is not None:
            def report_retirement():
                if installed_observation is not None:
                    report("public_bootstrap_installed_executable_custody",
                           stage=name, **installed_observation)
                if worker_observation is not None:
                    report("public_bootstrap_worker_executable_custody",
                           stage=name, **worker_observation)

            store_options["on_retired"] = report_retirement
        # The daemon may still own the remote request after the client dies.
        # Retire it under custody before starting another independent stage.
        with (
            suppress(_GraphCaptureAbort),
            _stage_with_native_store(custody, name, **store_options) as (active, backend_root),
            ExitStack() as cleanup,
        ):
            disk_growth.check()
            stage_identity[name] = identity(active.stat())
            if number == 2 and stage_identity["stage1"] == stage_identity["stage2"]:
                raise RuntimeError("the cold stages used the same physical output root")
            backend = cleanup.enter_context(_stage_nativelink(
                nativelink, backend_root, options.cas_retention_bytes, worker_observation,
            ))
            _cache_records(backend.root, [])
            base = scratch / f"s{number}"
            observer = nullcontext()
            if installed_observation is not None:
                observer = observe_installed_stage(
                    observer_python, observer_digest, WORKER_EXECUTABLE_PINS, workspace, binary,
                    expected, base, env, launch=(*launch_identity, launch_mode), disk_growth=disk_growth,
                )
            daemon, controller = cleanup.enter_context(
                _stage_daemon(base, binary, launch_identity, observer, installed_observation)
            )
            command = [str(binary), f"--output_base={base}"]

            def run(args, limit):
                verb = args[0]
                timeout = options.timeout if verb == "build" else GRAPH_TIMEOUT_BY_VERB[verb]
                if controller is not None:
                    return controller.run(args, timeout=timeout, max_bytes=limit)
                return capture([*command, *args], cwd=workspace, env=env, timeout=timeout,
                               max_bytes=limit, disk_growth=disk_growth)

            def sample_daemon():
                return daemon.sample() if controller is None else controller.sample(daemon)

            def check_boundary():
                _check_stage_boundary(active, stage_identity[name], daemon, generation, controller=controller)

            build = ["build", TARGET, *configured, f"--remote_executor={backend.endpoint}",
                     f"--remote_cache={backend.endpoint}"]
            def run_build():
                started = time.monotonic()
                completed = run(build, MAX_BUILD_LOG)
                return completed, round(time.monotonic() - started, 2)

            report("public_bootstrap_cold_build_started", stage=name, launch_digest=expected)
            completed, cold_seconds = run_build()
            actions, receipt, inventory, producers, producer_outputs = build_receipt(
                completed, warm=False, report=report, stage=name, seconds=cold_seconds,
                require_producer_outputs=qualify,
            )
            generation = sample_daemon()
            (published, image), output = publication(active, receipt, inventory)
            cache = _cache_records(backend.root, actions)
            cold_digests = _build_digests(actions, output)
            cold_digests["action_cache_records_sha256"] = _json_digest(cache)
            cold_digests["producer_order_sha256"] = _json_digest(producers)
            cold_digests["producer_outputs_sha256"] = (
                None if producer_outputs is None else _json_digest(producer_outputs)
            )
            cold_digests["selected_producer_sha256"] = producers[receipt["producer"]]
            report("public_bootstrap_cold_build_passed", stage=name, actions=len(actions),
                   output=output, seconds=cold_seconds, **cold_digests)
            components = component_receipt = None
            if action_harness is not None:
                try:
                    captured = capture_components(
                        action_harness, scratch, workspace, env, backend.endpoint, actions,
                        disk_growth=disk_growth,
                    )
                    component_receipt = summarize_components(captured, actions, receipt["producer"])
                    components = captured
                except DiskGrowthExceeded:
                    raise
                except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
                    component_receipt = {"error": str(error)[-1200:]}
                report("public_bootstrap_action_components", stage=name, receipt=component_receipt)
            directory_sample = None
            if directory_witness and components is not None:
                archive = ActionDirectoryArchive(
                    scratch / f"{name}-directory-witness.bin",
                    tuple(actions), tuple(producers) if producers is not None else None,
                    components, receipt["producer"],
                )
                try:
                    summary = capture_directory_witness(
                        action_harness, scratch, workspace, env, backend.endpoint, archive, disk_growth,
                    )
                except DiskGrowthExceeded:
                    raise
                except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
                    summary = {"error": str(error)[-600:]}
                else:
                    archives[name] = replace(archive, archive_sha256=summary["sha256"])
                directory_sample = summary
                report("public_bootstrap_directory_witness", stage=name, receipt=directory_sample)
            parameter = None
            if action_harness is not None:
                try:
                    parameter = capture_rustc_parameter(
                        action_harness, workspace, env, backend.endpoint,
                        actions[receipt["producer"]], receipt["path"], disk_growth=disk_growth,
                    )
                    selected = (component_receipt or {}).get("selected")
                    if selected is not None and (
                        parameter.get("action") != selected["action_digest"]
                        or parameter["command"] != selected["command_digest"]
                        or parameter["input_root"] != selected["input_root_digest"]
                    ):
                        raise RuntimeError("Rustc parameter witness differs from the verified Action components")
                except DiskGrowthExceeded:
                    raise
                except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
                    parameter = {"error": str(error)[-1200:]}
                report("public_bootstrap_rustc_parameter", stage=name, receipt=parameter)
            stage = {
                "launch_digest": expected, "launch_mode": launch_mode, "generation": generation,
                "launch_file_identity": launch_identity, "output_root_identity": stage_identity[name],
                "cold_actions": len(actions), "output": output,
                "cold_action_cache_records_sha256": cold_digests["action_cache_records_sha256"],
                "rustc_parameter": parameter,
                "action_components": component_receipt,
                "warm": None, "retained_hits": 0,
            }
            if installed_observation is not None:
                stage["installed_executable_custody"] = installed_observation
            if worker_observation is not None:
                stage["worker_executable_custody"] = worker_observation
            if directory_witness:
                stage["action_directory_sample"] = directory_sample
            if number == 2:
                if first_components is not None and components is not None:
                    action_component_comparison = compare_components(
                        first_actions, actions, first_components, components,
                        first_producers=first_producers, second_producers=producers,
                    )
                    action_components_verified = (
                        action_component_comparison["paired_by"] == "producer_sha256"
                        and action_component_comparison["unpaired_slots"] == 0
                        and action_component_comparison["equal_action_component_conflicts"] == 0
                    )
                    report("public_bootstrap_action_component_comparison",
                           **action_component_comparison)
                check_boundary()
                cold_matches = {
                    "action_order": actions == first_actions,
                    "producer_order": producers == first_producers,
                    "producer_outputs": (
                        producer_outputs is not None and producer_outputs == first_producer_outputs
                    ),
                    "output_manifest": output == rows["stage1"]["output"],
                    "publication_inventory": inventory == first_inventory,
                }
                cold_equal = all(cold_matches.values())
                report("public_bootstrap_cold_build_comparison" if cold_equal
                       else "public_bootstrap_cold_build_mismatch",
                       stage1=first_cold_digests, stage2=cold_digests, matches=cold_matches,
                       action_components_verified=action_components_verified if action_harness else None,
                       **({} if cold_equal else {"actions": _action_difference(first_actions, actions)}))
            if qualify:
                missing = []
                if components is None:
                    missing.append("action_cas")
                elif number == 2 and not action_components_verified:
                    missing.append("paired_action_cas")
                if not isinstance(parameter, dict) or "error" in parameter or "argv_sha256" not in parameter:
                    missing.append("rustc_parameter_cas")
                if directory_witness and name not in archives:
                    missing.append("action_directory")
                mismatches = [key for key, matches in cold_matches.items() if not matches]
                if missing or mismatches:
                    early_refusal = {"missing_witnesses": missing, "cold_mismatches": mismatches}
                    rows[name] = stage
                    break
            if number == 2 or single_stage:
                report("public_bootstrap_warm_build_started", stage=name, **cold_digests)
                if verified_elf(published, receipt["digest"]) != (image, output["mode"]):
                    raise RuntimeError("publication identity or mode changed before the retained replay")
                _clear_stage_publication(active, stage_identity[name], scratch)
                completed, warm_seconds = run_build()
                _require_completed_warm_build(completed)
                check_boundary()
                warm = {"passed": False, "retained_hits": 0, "seconds": warm_seconds}
                try:
                    hit_actions, hit_receipt, hit_inventory, hit_producers, hit_outputs = build_receipt(
                        completed, warm=True, report=report, stage=name, seconds=warm_seconds,
                        require_producer_outputs=qualify,
                    )
                    _, hit_output = publication(active, hit_receipt, hit_inventory)
                    warm_digests = _build_digests(hit_actions, hit_output)
                    warm_digests["producer_outputs_sha256"] = (
                        None if hit_outputs is None else _json_digest(hit_outputs)
                    )
                    warm["producer_outputs_match"] = (
                        None if hit_outputs is None or producer_outputs is None
                        else hit_outputs == producer_outputs
                    )
                    report("public_bootstrap_warm_build_observed", stage=name,
                           actions=len(hit_actions), **warm_digests)
                    if (hit_actions != actions or hit_producers != producers
                            or warm["producer_outputs_match"] is False
                            or hit_inventory != inventory or hit_output != output):
                        report("public_bootstrap_warm_build_mismatch", cold=cold_digests, warm=warm_digests,
                               actions=_action_difference(actions, hit_actions))
                        raise RuntimeError("retained replay changed action identity or output")
                    warm_cache = _cache_records(backend.root, hit_actions)
                    if warm_cache != cache:
                        report("public_bootstrap_warm_cache_mismatch",
                               cold_sha256=_json_digest(cache), warm_sha256=_json_digest(warm_cache))
                        raise RuntimeError("retained replay changed the action cache")
                except (OSError, KeyError, TypeError, ValueError, RuntimeError) as error:
                    warm["error"] = str(error)[-1024:]
                else:
                    warm.update(passed=True, retained_hits=len(hit_actions),
                                action_cache_records_sha256=cold_digests["action_cache_records_sha256"])
                check_boundary()
                report("public_bootstrap_warm_build_passed" if warm["passed"]
                       else "public_bootstrap_warm_build_failed", stage=name, **warm)
                stage.update(warm=warm, retained_hits=warm["retained_hits"])
            if warm_republish_only:
                disk_growth.check()
                warm_report = {
                    "profile_sha256": profile_digest, "worker_pin": worker, "stage": stage,
                    "warm_republish_passed": warm["passed"],
                    "action_cas_witness_passed": None if action_harness is None else (
                        components is not None and isinstance(parameter, dict)
                        and "error" not in parameter and "argv_sha256" in parameter
                    ),
                }
                break
            try:
                graphs = graph_capture(
                    run, repositories, configured, stage=name, report=report, typed=typed,
                    stop_on_incomplete=True, require_complete=qualify and number == 1,
                    verify_result=check_boundary,
                )
            except _GraphCaptureAbort as error:
                graphs = error.evidence
                graph_abort = error
            else:
                check_boundary()
            if number == 2:
                for verb in GRAPH_VERBS:
                    first = rows["stage1"]["graphs"].get(verb, {})
                    second = graphs.get(verb, {})
                    graph_matches[verb] = (
                        "sha256" in first and first["sha256"] == second.get("sha256")
                        and first["bytes"] == second.get("bytes")
                    )
                    if typed:
                        evidence = compare_graph_evidence(
                            verb, _typed_graph_inputs(first), _typed_graph_inputs(second),
                        )
                        typed_matches[verb] = evidence["matches"]
                        report("public_bootstrap_typed_graph_comparison", verb=verb, **evidence)
                    if not graph_matches[verb]:
                        report("public_bootstrap_graph_mismatch", verb=verb,
                               stage1_sha256=first.get("sha256"), stage2_sha256=second.get("sha256"))
            disk_growth.check()
            stage["graphs"] = graphs
            rows[name] = stage
            if typed and action_harness is not None:
                rows[name]["rustc_parameter_aquery"] = rustc_parameter_matches(
                    graphs.get("aquery", {}).get("rustc_parameter_projection"), parameter,
                )
            if qualify:
                status = _requested_publication_roots_status(
                    graphs.get("aquery", {}).get("requested_publication_roots"), producers, inventory[0],
                )
                stage["requested_publication_roots_status"] = status
                stage["requested_publication_roots_match"] = status == "exact"
                prerequisites = graphs.get("aquery", {}).get("prerequisite_membership")
                stage["prerequisite_membership_match"] = (
                    prerequisites is not None and prerequisites == _prerequisite_commitment(producers)
                )
            if graph_abort is not None:
                stage[f"graph_{graph_abort.kind}"] = {
                    "verb": graph_abort.verb,
                    "omitted_verbs": [verb for verb in GRAPH_VERBS if verb not in graphs],
                }
                raise graph_abort
        if graph_abort is not None:
            cutoff = f"graph_{graph_abort.kind}"
            report(f"public_bootstrap_{cutoff}_retired", stage=name, **rows[name][cutoff])
        if retained_probe:
            coverage = _typed_graph_coverage(graphs)
            return {
                "profile_sha256": profile_digest, "worker_pin": worker, "stage": rows[name],
                "typed_graph_coverage": coverage,
                "retained_probe_passed": (
                    warm["passed"] and all(coverage.values())
                    and (observer_digest is None or _closed_installed_outer(rows[name], 5))
                ),
            }
        if number == 1:
            if qualify:
                incomplete_graphs = [
                    verb for verb in GRAPH_VERBS if not _complete_graph(verb, graphs.get(verb, {}))
                ]
                missing_witnesses = [] if stage.get("rustc_parameter_aquery") else ["rustc_parameter_aquery"]
                if not stage["requested_publication_roots_match"]:
                    missing_witnesses.append("requested_publication_roots")
                if not stage["prerequisite_membership_match"]:
                    missing_witnesses.append("prerequisite_membership")
                if observer_digest is not None and not _closed_installed_outer(stage, 4):
                    missing_witnesses.append("installed_outer")
                if incomplete_graphs or missing_witnesses:
                    refusal = {
                        "incomplete_graphs": incomplete_graphs,
                        "missing_witnesses": missing_witnesses,
                    }
                    report("public_bootstrap_stage1_incomplete", stage=name, **refusal)
                    return {
                        "profile_sha256": profile_digest, "worker_pin": worker, "stages": rows,
                        "stage1_refusal": refusal, "receipt_checks_passed": False,
                    }
            parked = scratch / "stage1-outputs"
            if identity(parked.stat()) != stage_identity[name]:
                raise RuntimeError("Stage 1 output was not parked with its original identity")
            binary, expected = parked / published.relative_to(active), receipt["digest"]
            first_image = (image, output["mode"])
            if verified_elf(binary, expected) != first_image:
                raise RuntimeError("parked Stage 1 executable identity or mode differs from its public Build receipt")
            first_actions = actions
            first_producers = producers
            first_producer_outputs = producer_outputs
            first_inventory = inventory
            first_cold_digests = cold_digests
            first_components = components
    if warm_report is not None:
        stage = warm_report["stage"]
        installed_closed = _closed_installed_outer(stage, 2)
        if observer_digest is not None and not installed_closed:
            warm_report["warm_republish_passed"] = False
        worker_custody = stage.get("worker_executable_custody", {})
        warm_report["observed_probe_passed"] = (
            warm_report["warm_republish_passed"]
            and warm_report["action_cas_witness_passed"] is True
            and stage["warm"]["producer_outputs_match"] is True
            and installed_closed
            and worker_custody.get("scope") == "nativelink_worker"
            and worker_custody.get("status") == "closed"
        )
        return warm_report
    directory_comparison = None
    directory_sample_collected = False
    # A cold mismatch can still have two verified archives. Compare them
    # after both stores retire and before returning the qualification refusal.
    if directory_witness and (early_refusal is None or len(archives) == 2):
        try:
            if len(archives) != 2:
                raise RuntimeError("both Directory archives are required")
            directory_comparison = compare_directory_archives(
                action_harness, workspace, env, archives["stage1"], archives["stage2"],
                action_component_comparison, disk_growth=disk_growth,
            )
        except DiskGrowthExceeded:
            raise
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            directory_comparison = {"error": str(error)[-600:]}
        else:
            # A sampled archive can have an explicit unexplored frontier,
            # even when the two declared root digest strings agree.
            directory_sample_collected = (
                "selected_rustc" in directory_comparison
                and all(isinstance(row, dict) and "error" not in row
                        and isinstance(row.get("rows"), list)
                        for row in directory_comparison.values())
            )
        report("public_bootstrap_directory_comparison", receipt=directory_comparison)
    if early_refusal is not None:
        report(f"public_bootstrap_{name}_incomplete", stage=name, **early_refusal)
        return {
            "profile_sha256": profile_digest, "worker_pin": worker, "stages": rows,
            "cold_matches": cold_matches, f"{name}_refusal": early_refusal,
            **({
                "action_directory_comparison": directory_comparison,
                "action_directory_sample_collected": directory_sample_collected,
            } if directory_comparison is not None else {}),
            "receipt_checks_passed": False,
        }
    if action_harness is not None:
        first, second = (rows[name]["rustc_parameter"] for name in ("stage1", "stage2"))
        graph_matches["rustc_parameter"] = (
            isinstance(first, dict) and isinstance(second, dict) and "digest" in first
            and first["digest"] == second.get("digest") and first.get("lines") == second.get("lines")
        )
        graph_matches["rustc_parameter_placement"] = (
            isinstance(first, dict) and isinstance(second, dict) and "path" in first
            and all(first[key] == second.get(key) for key in ("path", "argument", "is_executable"))
        )
        if typed:
            graph_matches["rustc_parameter_aquery"] = all(
                rows[name]["rustc_parameter_aquery"] for name in ("stage1", "stage2")
            )
    typed_graph_witness_passed = typed and all(typed_matches.get(verb) is True for verb in GRAPH_VERBS)
    requested_publication_roots_passed = (
        qualify
        and all(rows[name]["requested_publication_roots_match"] for name in ("stage1", "stage2"))
        and rows["stage1"]["graphs"]["aquery"]["requested_publication_roots"]
        == rows["stage2"]["graphs"]["aquery"]["requested_publication_roots"]
    )
    prerequisite_membership_passed = qualify and all(
        rows[name]["prerequisite_membership_match"] for name in ("stage1", "stage2")
    )
    action_cas_witness_passed = action_components_verified and all(
        graph_matches.get(key) is True
        for key in ("rustc_parameter", "rustc_parameter_placement", "rustc_parameter_aquery")
    )
    comparison_checks_passed = (
        qualify
        and all(cold_matches.get(key) is True for key in (
            "action_order", "producer_order", "producer_outputs",
            "output_manifest", "publication_inventory",
        ))
        and all(graph_matches.get(verb) is True for verb in GRAPH_VERBS)
        and rows["stage2"]["warm"]["passed"] is True
        and typed_graph_witness_passed and action_cas_witness_passed
        and requested_publication_roots_passed and prerequisite_membership_passed
        and (not directory_witness or directory_sample_collected)
    )
    executable_custody_missing = _executable_custody_missing(rows)
    return {
        "profile_sha256": profile_digest, "worker_pin": worker, "stages": rows,
        "cold_matches": cold_matches, "graph_matches": graph_matches,
        "typed_graph_witness_passed": typed_graph_witness_passed,
        "requested_publication_roots_passed": requested_publication_roots_passed,
        "prerequisite_membership_passed": prerequisite_membership_passed,
        "action_cas_witness_passed": action_cas_witness_passed,
        "exhaustive_post_build_cas_audit_verified": False,
        "typed_graph_matches": typed_matches,
        "action_component_comparison": action_component_comparison,
        **({
            "action_directory_comparison": directory_comparison,
            "action_directory_sample_collected": directory_sample_collected,
        } if directory_witness else {}),
        "comparison_checks_passed": comparison_checks_passed,
        "executable_custody_missing": executable_custody_missing,
        "receipt_checks_passed": comparison_checks_passed and not executable_custody_missing,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stage0", type=Path, required=True)
    parser.add_argument("--stage0-digest", required=True, help="reviewed SHA-256/size")
    parser.add_argument("--profile", type=Path, required=True, help="approved Stage 0 profile receipt")
    parser.add_argument("--nativelink", type=Path, required=True)
    parser.add_argument("--worker-executable-custody", action="store_true",
                        help="observe pinned Cargo and Bazel executable identities in the NativeLink worker")
    parser.add_argument("--installed-executable-custody", metavar="PYTHON_SHA256/SIZE",
                        help="observe each installed Slug stage using this reviewed interpreter digest")
    probe = parser.add_mutually_exclusive_group()
    probe.add_argument("--retained-probe", action="store_true",
                       help="verify one cold build followed by retained replay and typed graph coverage")
    probe.add_argument("--warm-republish-only", action="store_true",
                       help="verify one cold build and retained republish after clearing local outputs")
    parser.add_argument("--typed-graphs", action="store_true",
                        help="require complete matching typed evidence from each public graph command")
    parser.add_argument("--action-witness-harness", type=Path,
                        help="compiled slug_reapi_v2 test harness for verified Action and Rustc parameter CAS evidence")
    parser.add_argument("--repo-env", action="append", required=True, metavar="NAME=VALUE",
                        help="reviewed repository environment override, repeated as needed")
    parser.add_argument("--scratch-parent", type=Path, required=True)
    parser.add_argument("--timeout", type=int, default=7000, help="Build capture deadline in seconds")
    parser.add_argument("--cas-retention-bytes", type=int, default=3 << 30)
    parser.add_argument("--disk-growth-bytes", type=int, default=8 << 30)
    parser.add_argument("--action-directory-witness", action="store_true",
                        help="collect and compare bounded input Directory samples from both cold builds")
    options = parser.parse_args()
    if min(options.timeout, options.cas_retention_bytes, options.disk_growth_bytes) <= 0:
        parser.error("all resource limits must be positive")
    if not options.retained_probe and not options.warm_republish_only:
        if not options.typed_graphs or options.action_witness_harness is None:
            parser.error("two-stage qualification requires --typed-graphs and --action-witness-harness")
        if not options.worker_executable_custody or options.installed_executable_custody is None:
            parser.error("two-stage qualification requires both executable custody observers")
    try:
        with checkout_output_scratch(REPO_ROOT, options.scratch_parent, options.disk_growth_bytes) as custody:
            result = run_stages(
                custody, options, retained_probe=options.retained_probe,
                warm_republish_only=options.warm_republish_only,
                qualify=not (options.retained_probe or options.warm_republish_only),
            )
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Public bootstrap failed: {error}\n")
    print(json.dumps(result, sort_keys=True))
    if options.warm_republish_only:
        if (options.installed_executable_custody and options.worker_executable_custody
                and options.action_witness_harness is not None):
            return 0 if result["observed_probe_passed"] else 2
        passed = result["warm_republish_passed"] and result["action_cas_witness_passed"] is not False
        return 0 if passed else 2
    passed = "retained_probe_passed" if options.retained_probe else "receipt_checks_passed"
    return 0 if result[passed] else 2


if __name__ == "__main__":
    raise SystemExit(main())
