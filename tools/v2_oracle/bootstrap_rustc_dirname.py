"""Transport a verified Stage 0 Rustc dirname witness to the edge fixture.

The qualification caller owns the private Bazel output and verifies the
execution log, parameter range, and producer/input joins. This module checks
the bounded transport and writes no files outside that caller's scope.
"""

import base64
import binascii
import hashlib
import os
from pathlib import Path
import re
import struct

from tools.v2_oracle.bootstrap_profile import pinned


FORMATTER_SHA256 = "dfa635e7f54627c3fb392eba48a90c43cdf45ac2faf87b03253b28cbd172b063"
FORMATTER = Path(__file__).with_name("bootstrap_rustc_contributors.bzl")
SIDECAR = "rustc-dirname-groups.bin"
MAX_GROUPS = 4096
HEADER = struct.Struct(">8sHH")
ROW = struct.Struct(">IH")
GROUP_BYTES = HEADER.size + MAX_GROUPS * ROW.size
MAGIC = b"SLUGDR\x01\0"
SHA256 = re.compile(r"[0-9a-f]{64}")
DIGEST = re.compile(r"[0-9a-f]{64}/([1-9][0-9]{0,6})")
PRIMARY = re.compile(r"bazel-out/([A-Za-z0-9_.+\-]+)/bin/app/slug_cli_v2/slug")


def formatter_bytes() -> bytes:
    return pinned(FORMATTER, 3960, FORMATTER_SHA256)


def _bounded_digest(value, limit):
    match = DIGEST.fullmatch(value) if isinstance(value, str) else None
    return match is not None and int(match[1]) <= limit


def decode_group_stream(encoded: str, digest: str) -> tuple[bytes, int, int]:
    if (not isinstance(encoded, str) or not encoded.isascii()
            or not 0 < len(encoded) <= (GROUP_BYTES + 2) // 3 * 4):
        raise ValueError("Bazel Rustc dirname group text exceeds its bound")
    try:
        data = base64.b64decode(encoded, validate=True)
    except binascii.Error as error:
        raise ValueError("invalid Bazel Rustc dirname group encoding") from error
    if (not HEADER.size < len(data) <= GROUP_BYTES
            or base64.b64encode(data).decode("ascii") != encoded
            or f"{hashlib.sha256(data).hexdigest()}/{len(data)}" != digest):
        raise ValueError("Bazel Rustc dirname group stream differs from its digest")
    magic, count, groups = HEADER.unpack_from(data)
    if (magic != MAGIC or not 0 < groups <= count <= MAX_GROUPS
            or len(data) != HEADER.size + ROW.size * count):
        raise ValueError("invalid Bazel Rustc dirname group header")
    seen = 0
    for artifact, group in ROW.iter_unpack(memoryview(data)[HEADER.size:]):
        if artifact == 0 or group >= groups or group > seen:
            raise ValueError("invalid Bazel Rustc dirname group order or artifact ID")
        if group == seen:
            seen += 1
    if seen != groups:
        raise ValueError("Bazel Rustc dirname group count differs from its rows")
    return data, count, groups


def write_fixture_sidecar(graph: Path, graph_sha256: str, witness: dict) -> dict[str, str]:
    """Write the existing private fixture field from the caller's bound witness."""
    if (not graph.is_absolute() or not isinstance(graph_sha256, str)
            or not SHA256.fullmatch(graph_sha256)
            or witness.get("scope") != "bazel_only"
            or witness.get("graph_sha256") != graph_sha256):
        raise ValueError("Bazel Rustc dirname witness differs from the captured graph")
    primary = witness.get("primary")
    match = PRIMARY.fullmatch(primary) if isinstance(primary, str) and len(primary) <= 1024 else None
    parameter, argument_range = witness.get("parameter_digest"), witness.get("range_digest")
    if (match is None or match[1] in (".", "..")
            or not _bounded_digest(parameter, 4 << 20)
            or not _bounded_digest(argument_range, 1 << 20)):
        raise ValueError("Bazel Rustc dirname witness has invalid primary or digests")
    data, count, groups = decode_group_stream(
        witness.get("group_stream"), witness.get("group_stream_digest"),
    )
    if (type(witness.get("contributors")) is not int or witness["contributors"] != count
            or type(witness.get("directories")) is not int or witness["directories"] != groups):
        raise ValueError("Bazel Rustc dirname witness group counts differ")
    path = graph.with_name(SIDECAR)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC, 0o400)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
    except BaseException:
        path.unlink(missing_ok=True)
        raise
    return {
        "scope": "bazel_only", "graph_sha256": graph_sha256, "primary": primary,
        "path": str(path), "sha256": hashlib.sha256(data).hexdigest(),
        "param_digest": parameter, "range_digest": argument_range,
    }
