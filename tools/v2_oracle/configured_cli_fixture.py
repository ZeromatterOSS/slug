#!/usr/bin/env python3
"""Verify and assemble the repository-owned configured CLI fixture."""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import uuid
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import Any, BinaryIO, Iterator

try:
    import tomllib
except ModuleNotFoundError as error:  # pragma: no cover - Python 3.11 is required.
    raise RuntimeError("configured_cli_fixture requires Python 3.11+") from error


REPO_ROOT = Path(__file__).resolve().parents[2]
if __package__ in (None, ""):
    sys.path.insert(0, str(REPO_ROOT))

from tools.v2_oracle.scoped_run import scratch_env, supervised_scratch_directory
from tools.v2_oracle_lib.bounded_process import capture

DEFAULT_FIXTURE_ROOT = (
    REPO_ROOT / "tests" / "v2_oracle" / "fixtures" / "configured-cli-authentic"
)
DRIVER = REPO_ROOT / "tools" / "v2_oracle" / "run_payload_demand_probe.sh"
SHA256_RE = re.compile(r"[0-9a-f]{64}")
HUNK_RE = re.compile(r"@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@")
MAX_OBJECT_BYTES = 16 << 20
MAX_ARCHIVE_OBJECT_BYTES = 32 << 20
MAX_FIXTURE_BYTES = 32 << 20
MAX_RETAINED_BYTES = 16 << 20
ARCHIVE_CHUNK_BYTES = 64 << 10
MAX_PROOF_DRIVER_OUTPUT = 320 << 10


class FixtureError(ValueError):
    """The checked-in fixture is incomplete, corrupt, or internally inconsistent."""


def _deadline_seconds(value: str) -> int:
    if not value.isdecimal():
        raise argparse.ArgumentTypeError("deadline must be an integer")
    deadline = int(value)
    if not 1 <= deadline <= 30:
        raise argparse.ArgumentTypeError("deadline must be between 1 and 30 seconds")
    return deadline


def _proof_limits(deadline: int) -> dict[str, int]:
    return dict(deadline_seconds=deadline, cpu_seconds=deadline + 3,
                shell_timeout_seconds=deadline + 3, python_timeout_seconds=deadline + 5)


def _driver_limits(stdout: str) -> object:
    return json.loads(stdout.splitlines()[-1]).get("limits")


@dataclass(frozen=True)
class Object:
    source: str
    destination: str
    sha256: str
    size: int
    source_url: str
    kind: str


@dataclass(frozen=True)
class VerifiedArchive:
    item: Object
    identity: tuple[int, ...]
    ancestors: tuple[tuple[int, ...], ...]


@dataclass(frozen=True)
class VerifiedFixture:
    root: Path
    objects: tuple[Object, ...]
    bytes_by_source: dict[str, bytes]
    archives_by_source: dict[str, VerifiedArchive]
    total_bytes: int
    inventory_sha256: str
    registry_entries: dict[str, bytes]


def _relative(value: Any, field: str) -> str:
    if not isinstance(value, str) or not value:
        raise FixtureError(f"{field} must be a non-empty relative path")
    path = Path(value)
    if path.is_absolute() or ".." in path.parts or path.as_posix() != value:
        raise FixtureError(f"{field} must be a canonical relative POSIX path")
    return value


def _load_manifest(root: Path) -> tuple[dict[str, Any], tuple[Object, ...]]:
    manifest = root / "fixture.toml"
    try:
        with manifest.open("rb") as stream:
            raw = tomllib.load(stream)
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise FixtureError(f"cannot read fixture manifest: {error}") from error
    authentic = raw.get("authentic")
    if not isinstance(authentic, dict) or authentic.get("inventory_version") != 1:
        raise FixtureError("[authentic] inventory_version must be 1")
    rows = raw.get("objects")
    if not isinstance(rows, list) or not rows:
        raise FixtureError("fixture manifest must contain [[objects]] rows")
    objects: list[Object] = []
    sources: set[str] = set()
    destinations: set[str] = set()
    for index, row in enumerate(rows):
        if not isinstance(row, dict):
            raise FixtureError(f"objects[{index}] must be a table")
        source = _relative(row.get("source"), f"objects[{index}].source")
        destination = _relative(row.get("destination"), f"objects[{index}].destination")
        digest = row.get("sha256")
        size = row.get("size")
        source_url = row.get("source_url")
        kind = row.get("kind")
        if not isinstance(digest, str) or not SHA256_RE.fullmatch(digest):
            raise FixtureError(f"objects[{index}].sha256 must be lowercase SHA-256")
        limit = MAX_ARCHIVE_OBJECT_BYTES if kind == "archive" else MAX_OBJECT_BYTES
        if not isinstance(size, int) or isinstance(size, bool) or not 0 <= size <= limit:
            raise FixtureError(f"objects[{index}].size is outside the object limit")
        if not isinstance(source_url, str) or not source_url:
            raise FixtureError(f"objects[{index}].source_url must be non-empty")
        if kind not in {
            "root",
            "registry",
            "patch",
            "archive",
            "license",
            "registry_bundle",
            "registry_inventory",
        }:
            raise FixtureError(f"objects[{index}].kind is unsupported")
        if source in sources or destination in destinations:
            raise FixtureError("fixture source and destination paths must be unique")
        sources.add(source)
        destinations.add(destination)
        objects.append(Object(source, destination, digest, size, source_url, kind))
    return raw, tuple(objects)


def _read_object(root: Path, item: Object) -> bytes:
    path = root / item.source
    try:
        metadata = path.lstat()
    except OSError as error:
        raise FixtureError(f"missing fixture object {item.source}: {error}") from error
    if not stat.S_ISREG(metadata.st_mode):
        raise FixtureError(f"fixture object is not a regular file: {item.source}")
    if metadata.st_size != item.size:
        raise FixtureError(
            f"size mismatch for {item.source}: expected {item.size}, got {metadata.st_size}"
        )
    try:
        data = path.read_bytes()
    except OSError as error:
        raise FixtureError(f"cannot read fixture object {item.source}: {error}") from error
    if len(data) != item.size:
        raise FixtureError(f"size mismatch for {item.source}: read length changed")
    digest = hashlib.sha256(data).hexdigest()
    if digest != item.sha256:
        raise FixtureError(
            f"hash mismatch for {item.source}: expected {item.sha256}, got {digest}"
        )
    return data


def _identity(metadata: os.stat_result, *, directory: bool = False) -> tuple[int, ...]:
    identity = (metadata.st_dev, metadata.st_ino, metadata.st_mode)
    return identity if directory else identity + (
        metadata.st_size, metadata.st_mtime_ns, metadata.st_ctime_ns
    )


@contextmanager
def _held_archive(
    root: Path, item: Object, expected: VerifiedArchive | None = None
) -> Iterator[tuple[BinaryIO, VerifiedArchive]]:
    """Anchor every component, retain descriptors only during this consumption."""
    descriptors: list[int] = []
    directories: list[tuple[int, str, int, tuple[int, ...]]] = []
    try:
        flags = os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW
        anchor = os.open("/", flags | os.O_DIRECTORY)
        descriptors.append(anchor)
        anchor_identity = _identity(os.fstat(anchor), directory=True)
        parent = anchor
        for name in root.parts[1:] + Path(item.source).parts[:-1]:
            named = os.stat(name, dir_fd=parent, follow_symlinks=False)
            if not stat.S_ISDIR(named.st_mode):
                raise FixtureError(f"archive ancestor is not a directory: {item.source}")
            held = os.open(name, flags | os.O_DIRECTORY, dir_fd=parent)
            descriptors.append(held)
            identity = _identity(os.fstat(held), directory=True)
            if identity != _identity(named, directory=True):
                raise FixtureError(f"archive ancestor identity changed: {item.source}")
            directories.append((parent, name, held, identity))
            parent = held
        leaf = Path(item.source).name
        named = os.stat(leaf, dir_fd=parent, follow_symlinks=False)
        if not stat.S_ISREG(named.st_mode):
            raise FixtureError(f"fixture object is not a regular file: {item.source}")
        descriptor = os.open(leaf, flags, dir_fd=parent)
        descriptors.append(descriptor)
        identity = _identity(os.fstat(descriptor))
        if identity != _identity(named):
            raise FixtureError(f"archive identity changed: {item.source}")
        if named.st_size != item.size:
            raise FixtureError(f"size mismatch for {item.source}: expected {item.size}, got {named.st_size}")
        snapshot = VerifiedArchive(item, identity, (anchor_identity,) + tuple(
            entry[3] for entry in directories
        ))
        if expected is not None and snapshot != expected:
            raise FixtureError(f"archive identity changed: {item.source}")

        def check_identity() -> None:
            if (_identity(os.stat("/", follow_symlinks=False), directory=True) != anchor_identity
                    or _identity(os.fstat(anchor), directory=True) != anchor_identity):
                raise FixtureError(f"archive root identity changed: {item.source}")
            for directory_parent, name, held, original in directories:
                named_identity = _identity(os.stat(name, dir_fd=directory_parent, follow_symlinks=False), directory=True)
                if (named_identity != original
                        or _identity(os.fstat(held), directory=True) != original):
                    raise FixtureError(f"archive ancestor identity changed: {item.source}")
            if (_identity(os.stat(leaf, dir_fd=parent, follow_symlinks=False)) != identity
                    or _identity(os.fstat(descriptor)) != identity):
                raise FixtureError(f"archive identity changed: {item.source}")

        check_identity()
        # One close owner for all descriptors, including the unbuffered leaf.
        with os.fdopen(descriptor, "rb", buffering=0, closefd=False) as stream:
            yield stream, snapshot
        check_identity()
    except OSError as error:
        raise FixtureError(f"cannot read or missing fixture object {item.source}: {error}") from error
    finally:
        for descriptor in reversed(descriptors):
            os.close(descriptor)


def _stream_archive(stream: BinaryIO, item: Object, output: BinaryIO | None = None) -> None:
    """Prove exact full EOF and SHA while optionally copying bounded chunks."""
    digest = hashlib.sha256()
    remaining = item.size
    while remaining:
        data = stream.read(min(ARCHIVE_CHUNK_BYTES, remaining))
        if not data:
            raise FixtureError(f"size mismatch for {item.source}: short archive EOF")
        remaining -= len(data)
        digest.update(data)
        if output is not None and output.write(data) != len(data):
            raise FixtureError(f"incomplete staged archive write: {item.source}")
    if stream.read(1):
        raise FixtureError(f"size mismatch for {item.source}: archive exceeds expected length")
    actual = digest.hexdigest()
    if actual != item.sha256:
        raise FixtureError(f"hash mismatch for {item.source}: expected {item.sha256}, got {actual}")


def _source_totals(objects: tuple[Object, ...]) -> int:
    total = sum(item.size for item in objects)
    if total > MAX_FIXTURE_BYTES:
        raise FixtureError("fixture exceeds the total byte limit")
    if sum(item.size for item in objects if item.kind != "archive") > MAX_RETAINED_BYTES:
        raise FixtureError("fixture exceeds the retained small byte limit")
    return total


def _apply_unified_patch(original: bytes, patch: bytes) -> bytes:
    try:
        original_lines = original.decode("utf-8").splitlines(keepends=True)
        patch_lines = patch.decode("utf-8").splitlines(keepends=True)
    except UnicodeDecodeError as error:
        raise FixtureError(f"patch check requires UTF-8 text: {error}") from error
    result: list[str] = []
    cursor = 0
    index = 0
    hunks = 0
    while index < len(patch_lines):
        header = HUNK_RE.match(patch_lines[index].rstrip("\n"))
        if header is None:
            index += 1
            continue
        hunks += 1
        old_start = int(header.group(1)) - 1
        if old_start < cursor or old_start > len(original_lines):
            raise FixtureError("patch hunk has an invalid or overlapping source range")
        result.extend(original_lines[cursor:old_start])
        cursor = old_start
        index += 1
        while index < len(patch_lines) and not patch_lines[index].startswith("@@ "):
            line = patch_lines[index]
            if line.startswith(("--- ", "+++ ", "====")):
                break
            if line.startswith("\\ No newline at end of file"):
                index += 1
                continue
            if not line or line[0] not in " +-":
                break
            marker, content = line[0], line[1:]
            if marker in " -":
                if cursor >= len(original_lines) or original_lines[cursor] != content:
                    raise FixtureError("patch preimage does not match the archived file")
                cursor += 1
            if marker in " +":
                result.append(content)
            index += 1
    if hunks == 0:
        raise FixtureError("patch contains no unified diff hunks")
    result.extend(original_lines[cursor:])
    return "".join(result).encode("utf-8")


def _verify_patch(raw: dict[str, Any], verified: VerifiedFixture) -> None:
    checks = raw.get("patch_checks")
    if not isinstance(checks, list) or not checks:
        raise FixtureError("fixture manifest must contain [[patch_checks]] rows")
    for index, check in enumerate(checks):
        if not isinstance(check, dict):
            raise FixtureError(f"patch_checks[{index}] must be a table")
        prefix = f"patch_checks[{index}]"
        archive = _relative(check.get("archive"), f"{prefix}.archive")
        member = _relative(check.get("member"), f"{prefix}.member")
        patch = _relative(check.get("patch"), f"{prefix}.patch")
        expected = _relative(check.get("expected"), f"{prefix}.expected")
        preimage = check.get("preimage_sha256")
        if not isinstance(preimage, str) or not SHA256_RE.fullmatch(preimage):
            raise FixtureError(f"{prefix}.preimage_sha256 must be lowercase SHA-256")
        try:
            listed = verified.archives_by_source[archive]
        except KeyError as error:
            raise FixtureError(f"patch check references an unlisted archive: {archive}") from error
        try:
            with _held_archive(verified.root, listed.item, listed) as (held, _):
                _stream_archive(held, listed.item)
                held.seek(0)
                with tarfile.open(fileobj=held, mode="r:gz") as bundle:
                    info = None
                    for candidate in bundle:
                        if candidate.name in (member, "./" + member):
                            if info is not None:
                                raise FixtureError("patch archive member is ambiguous")
                            info = candidate
                    if info is None:
                        raise FixtureError("patch archive member is missing")
                    if not info.isfile() or info.size > MAX_OBJECT_BYTES:
                        raise FixtureError("patch archive member is not a bounded regular file")
                    stream = bundle.extractfile(info)
                    if stream is None:
                        raise FixtureError("patch archive member could not be opened")
                    original = stream.read(MAX_OBJECT_BYTES + 1)
                    if len(original) != info.size:
                        raise FixtureError("patch archive member size mismatch")
                if hashlib.sha256(original).hexdigest() != preimage:
                    raise FixtureError("patch archive member preimage hash mismatch")
                try:
                    patched = _apply_unified_patch(original, verified.bytes_by_source[patch])
                    expected_bytes = verified.bytes_by_source.get(expected)
                    if expected_bytes is None:
                        expected_bytes = verified.registry_entries[expected]
                except KeyError as error:
                    raise FixtureError(f"patch check references an unlisted object: {error}") from error
                if patched != expected_bytes:
                    raise FixtureError("patched archive member does not equal pinned registry metadata")
                held.seek(0)
                _stream_archive(held, listed.item)
        except (OSError, KeyError, tarfile.TarError, EOFError) as error:
            raise FixtureError(f"cannot verify patch archive member: {error}") from error


def _verify_registry_bundle(
    raw: dict[str, Any], verified: VerifiedFixture
) -> dict[str, bytes]:
    config = raw.get("registry_bundle")
    if not isinstance(config, dict):
        raise FixtureError("fixture manifest must contain [registry_bundle]")
    archive_source = _relative(config.get("archive"), "registry_bundle.archive")
    inventory_source = _relative(config.get("inventory"), "registry_bundle.inventory")
    expected_entries = config.get("entry_count")
    if not isinstance(expected_entries, int) or isinstance(expected_entries, bool):
        raise FixtureError("registry_bundle.entry_count must be an integer")
    try:
        inventory_raw = json.loads(verified.bytes_by_source[inventory_source])
        archive_bytes = verified.bytes_by_source[archive_source]
    except (KeyError, json.JSONDecodeError, UnicodeDecodeError) as error:
        raise FixtureError(f"cannot read registry bundle inventory: {error}") from error
    if not isinstance(inventory_raw, list) or len(inventory_raw) != expected_entries:
        raise FixtureError("registry bundle inventory count mismatch")
    inventory: dict[str, dict[str, Any]] = {}
    demand_indices: set[int] = set()
    for index, row in enumerate(inventory_raw):
        if not isinstance(row, dict) or set(row) != {
            "demand_index",
            "path",
            "sha256",
            "size",
            "source_url",
        }:
            raise FixtureError(f"registry bundle inventory row {index} has invalid fields")
        path = _relative(row["path"], f"registry bundle row {index}.path")
        if not re.fullmatch(
            r"modules/[A-Za-z0-9_.+-]+/[A-Za-z0-9_.+-]+/(?:MODULE\.bazel|source\.json)",
            path,
        ):
            raise FixtureError(f"registry bundle inventory path is not BCR metadata: {path}")
        digest = row["sha256"]
        size = row["size"]
        source_url = row["source_url"]
        demand_index = row["demand_index"]
        if not isinstance(digest, str) or not SHA256_RE.fullmatch(digest):
            raise FixtureError(f"registry bundle row {index} has invalid SHA-256")
        if not isinstance(size, int) or isinstance(size, bool) or not 0 <= size <= MAX_OBJECT_BYTES:
            raise FixtureError(f"registry bundle row {index} has invalid size")
        if source_url != f"https://bcr.bazel.build/{path}":
            raise FixtureError(f"registry bundle row {index} has invalid source URL")
        if not isinstance(demand_index, int) or isinstance(demand_index, bool):
            raise FixtureError(f"registry bundle row {index} has invalid demand index")
        if path in inventory or demand_index in demand_indices:
            raise FixtureError("registry bundle inventory has duplicate path or demand index")
        inventory[path] = row
        demand_indices.add(demand_index)
    if demand_indices != set(range(1, expected_entries + 1)):
        raise FixtureError("registry bundle demand indices are not contiguous")

    entries: dict[str, bytes] = {}
    try:
        with tarfile.open(fileobj=io.BytesIO(archive_bytes), mode="r:") as bundle:
            members = bundle.getmembers()
            if len(members) != expected_entries:
                raise FixtureError("registry bundle archive count mismatch")
            for member in members:
                if (
                    not member.isfile()
                    or member.name not in inventory
                    or member.mode != 0o644
                    or member.uid != 0
                    or member.gid != 0
                    or member.mtime != 0
                ):
                    raise FixtureError(f"unsafe or unexpected registry bundle entry: {member.name}")
                stream = bundle.extractfile(member)
                if stream is None:
                    raise FixtureError(f"cannot open registry bundle entry: {member.name}")
                data = stream.read(MAX_OBJECT_BYTES + 1)
                row = inventory[member.name]
                if len(data) != row["size"] or hashlib.sha256(data).hexdigest() != row["sha256"]:
                    raise FixtureError(f"registry bundle entry mismatch: {member.name}")
                entries[member.name] = data
    except (OSError, tarfile.TarError) as error:
        raise FixtureError(f"cannot read registry bundle archive: {error}") from error
    if entries.keys() != inventory.keys():
        raise FixtureError("registry bundle archive and inventory paths differ")
    return entries


def verify_fixture(root: Path = DEFAULT_FIXTURE_ROOT) -> VerifiedFixture:
    root = Path(os.path.abspath(root))
    raw, objects = _load_manifest(root)
    total = _source_totals(objects)
    bytes_by_source: dict[str, bytes] = {}
    archives_by_source: dict[str, VerifiedArchive] = {}
    inventory = hashlib.sha256()
    for item in objects:
        if item.kind == "archive":
            with _held_archive(root, item) as (stream, snapshot):
                _stream_archive(stream, item)
            archives_by_source[item.source] = snapshot
        else:
            bytes_by_source[item.source] = _read_object(root, item)
        inventory.update(
            (
                json.dumps(
                    {
                        "destination": item.destination,
                        "kind": item.kind,
                        "sha256": item.sha256,
                        "size": item.size,
                        "source": item.source,
                        "source_url": item.source_url,
                    },
                    sort_keys=True,
                    separators=(",", ":"),
                )
                + "\n"
            ).encode()
        )
    expected_total = raw["authentic"].get("total_source_bytes")
    if expected_total != total:
        raise FixtureError(
            f"fixture total mismatch: manifest declares {expected_total}, verified {total}"
        )
    verified = VerifiedFixture(
        root, objects, bytes_by_source, archives_by_source, total, inventory.hexdigest(), {}
    )
    verified = VerifiedFixture(
        root,
        objects,
        bytes_by_source,
        archives_by_source,
        total,
        inventory.hexdigest(),
        _verify_registry_bundle(raw, verified),
    )
    _verify_patch(raw, verified)
    return verified


def assemble(destination: Path, root: Path = DEFAULT_FIXTURE_ROOT) -> dict[str, Any]:
    verified = verify_fixture(root)
    destination = destination.absolute()
    if destination.exists() or destination.is_symlink():
        raise FixtureError(f"assembly destination already exists: {destination}")
    destination.parent.mkdir(parents=True, exist_ok=True)
    temporary = destination.parent / f".{destination.name}.tmp-{uuid.uuid4().hex}"
    temporary.mkdir(mode=0o755)
    try:
        for item in verified.objects:
            if item.kind in {"registry_bundle", "registry_inventory"}:
                continue
            output = temporary / item.destination
            output.parent.mkdir(parents=True, exist_ok=True)
            with output.open("xb") as stream:
                if item.kind == "archive":
                    with _held_archive(verified.root, item, verified.archives_by_source[item.source]) as (source, _):
                        _stream_archive(source, item, stream)
                else:
                    stream.write(verified.bytes_by_source[item.source])
            output.chmod(0o644)
        for relative, data in verified.registry_entries.items():
            output = temporary / "registry" / relative
            if output.exists():
                raise FixtureError(f"registry bundle collides with an ordinary object: {relative}")
            output.parent.mkdir(parents=True, exist_ok=True)
            with output.open("xb") as stream:
                stream.write(data)
            output.chmod(0o644)
        registry = temporary / "registry" / "bazel_registry.json"
        registry.parent.mkdir(parents=True, exist_ok=True)
        registry.write_text(
            json.dumps(
                {"mirrors": [(destination / "mirror").as_uri()]},
                sort_keys=True,
                separators=(",", ":"),
            )
            + "\n",
            encoding="utf-8",
        )
        receipt = {
            "fixture": "configured-cli-authentic",
            "inventory_sha256": verified.inventory_sha256,
            "object_count": len(verified.objects),
            "registry_metadata_count": len(verified.registry_entries),
            "source_bytes": verified.total_bytes,
            "workspace": str(destination / "workspace"),
            "registry": (destination / "registry").as_uri(),
            "mirror": (destination / "mirror").as_uri(),
        }
        (temporary / "inventory.json").write_text(
            json.dumps(receipt, sort_keys=True, separators=(",", ":")) + "\n",
            encoding="utf-8",
        )
        temporary.rename(destination)
        return receipt
    except BaseException:
        shutil.rmtree(temporary, ignore_errors=True)
        raise


def _run_portable_proof(harness: Path, fixture_root: Path, deadline: int) -> int:
    harness = harness.resolve()
    if not harness.is_file() or not os.access(harness, os.X_OK):
        raise FixtureError(f"harness is not an executable file: {harness}")
    with supervised_scratch_directory(Path(tempfile.gettempdir())) as scratch:
        assembled = scratch / "fixture"
        assembly = assemble(assembled, fixture_root)
        limits = _proof_limits(deadline)
        command = ["/bin/bash", str(DRIVER), "--portable-run", str(assembled),
                   str(harness), str(deadline)]
        try:
            result = capture(
                command, cwd=REPO_ROOT, env=scratch_env(scratch),
                timeout=limits["python_timeout_seconds"], max_bytes=MAX_PROOF_DRIVER_OUTPUT,
            )
        except subprocess.TimeoutExpired as error:
            raise FixtureError("portable proof exceeded its Python timeout ceiling") from error
        stdout = result.stdout.decode(errors="replace")
        if result.stderr:
            sys.stderr.write(result.stderr.decode(errors="replace"))
        try:
            driver_limits = _driver_limits(stdout)
        except (IndexError, AttributeError, json.JSONDecodeError) as error:
            raise FixtureError("portable driver did not emit one JSON summary") from error
        if driver_limits != limits:
            raise FixtureError("portable driver limit receipt mismatch")
        if stdout:
            sys.stdout.write(stdout)
        if result.returncode != 0:
            return result.returncode
        print(
            json.dumps(
                {"assembly": assembly, "limits": limits,
                 "proof": "F3-configured-source-closure"},
                sort_keys=True,
                separators=(",", ":"),
            )
        )
        return 0


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--fixture-root", type=Path, default=DEFAULT_FIXTURE_ROOT, help=argparse.SUPPRESS
    )
    subcommands = parser.add_subparsers(dest="command", required=True)
    subcommands.add_parser("verify", help="verify every checked-in object and patch")
    assemble_parser = subcommands.add_parser("assemble", help="assemble into a fresh directory")
    assemble_parser.add_argument("--output", type=Path, required=True)
    prove_parser = subcommands.add_parser("prove", help="assemble and run the bounded F3 proof")
    prove_parser.add_argument("--harness", type=Path, required=True)
    prove_parser.add_argument("--deadline-seconds", type=_deadline_seconds, default=12)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    try:
        if args.command == "verify":
            verified = verify_fixture(args.fixture_root)
            print(
                json.dumps(
                    {
                        "fixture": "configured-cli-authentic",
                        "inventory_sha256": verified.inventory_sha256,
                        "object_count": len(verified.objects),
                        "registry_metadata_count": len(verified.registry_entries),
                        "source_bytes": verified.total_bytes,
                    },
                    sort_keys=True,
                    separators=(",", ":"),
                )
            )
            return 0
        if args.command == "assemble":
            print(json.dumps(assemble(args.output, args.fixture_root), sort_keys=True))
            return 0
        return _run_portable_proof(args.harness, args.fixture_root, args.deadline_seconds)
    except (OSError, ValueError, RuntimeError) as error:
        print(f"configured CLI fixture error: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
