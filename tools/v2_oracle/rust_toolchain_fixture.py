#!/usr/bin/env python3
"""Stage verified inputs for the Rust owner fixture and Slug self-query.

This tool authors test inputs only. It performs no network access, archive
extraction, repository substitution, Slug invocation or semantic result injection.
The existing configured fixture keeps its own independent byte limits.
"""
from __future__ import annotations

import argparse
import base64
import binascii
from dataclasses import replace
import hashlib
from io import BytesIO
import json
import os
import re
import shutil
import stat
import sys
import tarfile
import tomllib
from pathlib import Path
from urllib.parse import urlsplit

if __package__:
    from . import configured_cli_fixture as configured
else:
    import configured_cli_fixture as configured

REPO_ROOT = Path(__file__).resolve().parents[2]
FIXTURE_ROOT = REPO_ROOT / "tests/v2_oracle/fixtures/rules-rust-073-toolchain-owner"
INVENTORY = FIXTURE_ROOT / "native-inputs.json"
PINNED_SHA_INVENTORY = FIXTURE_ROOT / "pinned-sha-inputs.json"
SLUG_SELF_INVENTORY = FIXTURE_ROOT / "slug-self-inputs.json"
RUST_DIST_PREFIX = "https://static.rust-lang.org/dist/"
CHUNK_BYTES = 64 << 10
MAX_INVENTORY_BYTES = 64 << 10
MAX_CACHE_ROWS = 32
MAX_WORKSPACE_ROWS = 32
MAX_CARGO_BAZEL_LOCK_BYTES = 4 << 20
MAX_LOCKED_CRATE_ARCHIVES = 512
MAX_LOCKED_CRATE_BYTES = 128 << 20
MAX_EMBEDDED_CRATE_ARCHIVES = 128
MAX_EMBEDDED_CRATE_BYTES = 16 << 20
CARGO_CRATE_ID = re.compile(r"([a-zA-Z0-9_-]+) ([a-zA-Z0-9.+-]+)")
CARGO_BAZEL_SHA256 = "482b82fc521cf3bbc5b4b3946198c0f273608ee63f1691c54c2e7efc3bece656"
CARGO_BAZEL_SIZE = 19_234_336
RULES_RUST_ARCHIVE_SHA256 = "2d0c8b967b619d5717be8210f52a24c5aa624e3229a38dc4071712db1dd522f2"
RULES_RUST_CARGO_LOCK = "./cargo/3rdparty/Cargo.Bazel.lock"
RULES_RUST_CARGO_LOCK_SHA256 = "2f5d28f6258fcc1ec38cd37b290b94c9e7e06a349b5a9657981cc2a11525d6f1"
CRATES_IO_CARGO_SOURCE = "registry+https://github.com/rust-lang/crates.io-index"


def _integer(value: object, field: str) -> int:
    if type(value) is not int or value < 0:
        raise configured.FixtureError(f"{field} must be a nonnegative integer")
    return value


def _digest(value: object) -> str:
    if not isinstance(value, str) or not configured.SHA256_RE.fullmatch(value):
        raise configured.FixtureError("inventory SHA-256 is invalid")
    return value


def _read_inventory(path: Path) -> tuple[dict, str]:
    # The small checked-in inventory is control data, never a payload buffer.
    with path.open("rb") as stream:
        encoded = stream.read(MAX_INVENTORY_BYTES + 1)
    if len(encoded) > MAX_INVENTORY_BYTES:
        raise configured.FixtureError("Rust inventory exceeds its byte bound")
    raw = json.loads(encoded)
    if not isinstance(raw, dict) or raw.get("version") != 1 or raw.get("fixture") != FIXTURE_ROOT.name:
        raise configured.FixtureError("unsupported Rust input inventory")
    return raw, hashlib.sha256(encoded).hexdigest()


def _load_inventory(
    *, variant: str = "original",
) -> tuple[dict, tuple[configured.Object, ...], tuple[configured.Object, ...]]:
    if variant not in ("original", "pinned-sha", "slug-self"):
        raise configured.FixtureError("unknown Rust fixture variant")
    raw, inventory_digest = _read_inventory(INVENTORY)
    rows = raw.get("objects")
    workspace = raw.get("workspace")
    if not isinstance(rows, list) or not 1 <= len(rows) <= MAX_CACHE_ROWS:
        raise configured.FixtureError("Rust cache inventory count refused")
    if not isinstance(workspace, list) or not 1 <= len(workspace) <= MAX_WORKSPACE_ROWS:
        raise configured.FixtureError("Rust workspace inventory count refused")
    original_count = len(rows)
    if variant != "original":
        variant_inventory, variant_digest = _read_inventory(PINNED_SHA_INVENTORY)
        archive = variant_inventory["archive"]
        if (variant_inventory.get("variant") != "pinned-sha" or not isinstance(archive, dict)
                or archive.get("kind") != "archive"):
            raise configured.FixtureError("unsupported pinned-SHA Rust input inventory")
        rows = [*rows, archive]
    if variant == "slug-self":
        self_inventory, self_digest = _read_inventory(SLUG_SELF_INVENTORY)
        tool = self_inventory.get("tool_archive")
        if (self_inventory.get("variant") != variant or not isinstance(tool, dict)
                or tool.get("kind") != "tool_archive"):
            raise configured.FixtureError("unsupported Slug self-query input inventory")
        rows.append(tool)
    if len(rows) > MAX_CACHE_ROWS:
        raise configured.FixtureError("Rust cache inventory count refused")

    objects: list[configured.Object] = []
    destinations: set[str] = set()
    for row in rows:
        destination = configured._relative(row["destination"], "destination")
        digest = _digest(row["sha256"])
        size = _integer(row["size"], "size")
        url = row["source_url"]
        parsed = urlsplit(url)
        if parsed.scheme != "https" or not parsed.netloc or parsed.query or parsed.fragment:
            raise configured.FixtureError("Rust inventory requires an exact HTTPS source URL")
        kind = row["kind"]
        if kind in {"registry", "patch"}:
            expected = "registry" + parsed.path
            if parsed.netloc != "bcr.bazel.build":
                raise configured.FixtureError("registry object has a foreign origin")
        elif kind == "archive":
            expected = "mirror/" + parsed.netloc + parsed.path
        elif kind == "tool_archive":
            expected = "distdir/rust/" + Path(parsed.path).name
            if url.startswith(RUST_DIST_PREFIX):
                dated = "distdir/rust/" + url.removeprefix(RUST_DIST_PREFIX)
                if destination == dated:
                    expected = dated
        else:
            raise configured.FixtureError("unknown Rust input kind")
        if destination != expected or destination in destinations:
            raise configured.FixtureError("Rust inventory destination association refused")
        destinations.add(destination)
        objects.append(configured.Object(
            source=f"{digest}/file", destination=destination, sha256=digest,
            size=size, source_url=url, kind=kind,
        ))
    files: list[configured.Object] = []
    for row in workspace:
        relative = configured._relative(row["path"], "workspace path")
        destination = "workspace/" + relative
        if destination in destinations:
            raise configured.FixtureError("duplicate Rust workspace path")
        destinations.add(destination)
        files.append(configured.Object(
            source=destination, destination=destination, sha256=_digest(row["sha256"]),
            size=_integer(row["size"], "workspace size"),
            source_url="repository-owned unchanged Rust owner fixture", kind="root",
        ))
    if (sum(item.size for item in objects[:original_count]) != _integer(raw["aggregate_cache_bytes"], "cache aggregate")
            or sum(item.size for item in files) != _integer(raw["aggregate_workspace_bytes"], "workspace aggregate")):
        raise configured.FixtureError("Rust inventory aggregate differs from its declared bound")
    raw["inventory_sha256"] = inventory_digest
    if variant != "original":
        raw["objects"] = rows
        raw["aggregate_cache_bytes"] += sum(item.size for item in objects[original_count:])
        raw["variant_inventory_sha256"] = variant_digest
        checksums = _tool_checksums(variant_inventory["tool_paths"], objects[:original_count])
        for row in rows:
            if row["source_url"].removeprefix(RUST_DIST_PREFIX) in checksums:
                row["provenance"] = (
                    "Bazel 9.2.0 canonical reproducibility diagnostic in expected/oracle.json "
                    "with bytes verified against the digest-addressed cache"
                )
        raw["tool_checksums"] = checksums
    if variant == "slug-self":
        raw["self_inventory_sha256"] = self_digest
    return raw, tuple(objects), tuple(files)


def _tool_checksums(paths: object, objects: list[configured.Object]) -> dict[str, str]:
    if (not isinstance(paths, list) or len(paths) != 5
            or any(not isinstance(path, str) for path in paths) or len(set(paths)) != len(paths)):
        raise configured.FixtureError("pinned-SHA Rust inventory requires five distinct tool paths")
    tools = {item.source_url: item.sha256 for item in objects if item.kind == "tool_archive"}
    urls = {path: f"{RUST_DIST_PREFIX}{path}" for path in sorted(paths)}
    if any(url not in tools for url in urls.values()):
        raise configured.FixtureError("pinned-SHA Rust tool path is missing from the original inventory")
    return {path: tools[url] for path, url in urls.items()}


def _pinned_module(module: configured.Object, checksums: dict[str, str]) -> bytes:
    dates = {path.partition("/")[0] for path in checksums}
    if len(dates) != 1 or module.size > MAX_INVENTORY_BYTES:
        raise configured.FixtureError("pinned-SHA Rust module input refused")
    date, = dates
    anchor = f'    versions = [{json.dumps("nightly/" + date)}],\n'.encode("ascii")
    buffer = BytesIO()
    with configured._held_archive(FIXTURE_ROOT, module) as (source, _):
        configured._stream_archive(source, module, buffer)
    original = buffer.getvalue()
    if original.count(anchor) != 1:
        raise configured.FixtureError("pinned-SHA Rust nightly does not match the original MODULE")
    lines = ["    sha256s = {\n"]
    for path, digest in checksums.items():
        lines.append(f"        {json.dumps(path)}: {json.dumps(digest)},\n")
    lines.append("    },\n")
    return original.replace(anchor, anchor + "".join(lines).encode("ascii"), 1)


def _copy(source_root: Path, item: configured.Object, destination: Path) -> None:
    destination.parent.mkdir(parents=True, exist_ok=True)
    # The inherited helper opens every ancestor and the leaf O_NOFOLLOW,
    # correlates name/FD identity and rechecks them after full EOF consumption.
    # It has no large-buffer allocation or configured-fixture size-cap override.
    with configured._held_archive(source_root, item) as (source, _):
        with destination.open("xb", buffering=0) as output:
            digest = hashlib.sha256()
            remaining = item.size
            while remaining:
                block = source.read(min(CHUNK_BYTES, remaining))
                if not block:
                    raise configured.FixtureError(f"short staged input: {item.destination}")
                digest.update(block)
                remaining -= len(block)
                if output.write(block) != len(block):
                    raise configured.FixtureError(f"short staged write: {item.destination}")
            if source.read(1) or digest.hexdigest() != item.sha256:
                raise configured.FixtureError(f"staged input size/SHA mismatch: {item.destination}")
    destination.chmod(0o644)


def _locked_crate_archives(lockfile: Path) -> tuple[str, list[tuple[str, str, str]]]:
    flags = os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK
    with os.fdopen(os.open(lockfile, flags), "rb") as stream:
        metadata = os.fstat(stream.fileno())
        if not stat.S_ISREG(metadata.st_mode) or not 0 < metadata.st_size <= MAX_CARGO_BAZEL_LOCK_BYTES:
            raise configured.FixtureError("invalid Cargo.Bazel.lock kind or size")
        content = stream.read(metadata.st_size + 1)
        identity = configured._identity(metadata)
        if (len(content) != metadata.st_size
                or configured._identity(os.fstat(stream.fileno())) != identity
                or configured._identity(lockfile.lstat()) != identity):
            raise configured.FixtureError("Cargo.Bazel.lock changed during cache preparation")
    crates = json.loads(content)["crates"]
    if not isinstance(crates, dict):
        raise configured.FixtureError("expected Cargo.Bazel.lock crate records")
    archives = []
    for crate, record in crates.items():
        repository = record.get("repository")
        if repository is None or repository.keys() == {"Git"}:
            continue
        if repository.keys() != {"Http"}:
            raise configured.FixtureError(f"unsupported locked crate source: {crate}")
        identity = CARGO_CRATE_ID.fullmatch(crate)
        if identity is None:
            raise configured.FixtureError(f"invalid locked crate identity: {crate}")
        name, version = identity.groups()
        url = f"https://static.crates.io/crates/{name}/{version}/download"
        archive = repository["Http"]
        if archive["url"] != url:
            raise configured.FixtureError(f"unexpected locked crate URL: {crate}")
        archives.append((f"{name}-{version}.crate", _digest(archive["sha256"]), url))
        if len(archives) > MAX_LOCKED_CRATE_ARCHIVES:
            raise configured.FixtureError("locked crate archive count exceeds its bound")
    return hashlib.sha256(content).hexdigest(), archives


def _configured_manifest(raw: dict) -> Path:
    manifest = configured.DEFAULT_FIXTURE_ROOT / "fixture.toml"
    expected = raw["provenance"]["configured_fixture_manifest_sha256"]
    if hashlib.sha256(manifest.read_bytes()).hexdigest() != expected:
        raise configured.FixtureError("configured fixture manifest differs from Rust inventory provenance")
    return manifest


def _embedded_crate_archives(
    bazel_sha256: Path, objects: tuple[configured.Object, ...],
) -> list[tuple[str, str, str]]:
    release = next((item for item in objects
                    if item.kind == "archive" and item.sha256 == RULES_RUST_ARCHIVE_SHA256), None)
    if release is None:
        raise configured.FixtureError("pinned rules_rust release is missing from the inventory")
    try:
        with configured._held_archive(bazel_sha256, release) as (stream, _):
            configured._stream_archive(stream, release)
            stream.seek(0)
            with tarfile.open(fileobj=stream, mode="r|gz") as archive:
                for member in archive:
                    if member.name != RULES_RUST_CARGO_LOCK:
                        continue
                    if not member.isfile() or not 0 < member.size <= MAX_INVENTORY_BYTES:
                        raise configured.FixtureError("invalid rules_rust embedded Cargo lock member")
                    with archive.extractfile(member) as lock:
                        content = lock.read(member.size + 1)
                    if (len(content) != member.size
                            or hashlib.sha256(content).hexdigest() != RULES_RUST_CARGO_LOCK_SHA256):
                        raise configured.FixtureError("rules_rust embedded Cargo lock SHA-256 mismatch")
                    break
                else:
                    raise configured.FixtureError("rules_rust embedded Cargo lock member is missing")
        data = tomllib.loads(content.decode("utf-8"))
    except (OSError, tarfile.TarError, UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        raise configured.FixtureError("cannot read the pinned rules_rust Cargo lock") from error
    packages = data.get("package")
    if data.get("version") != 4 or not isinstance(packages, list) or len(packages) > MAX_EMBEDDED_CRATE_ARCHIVES:
        raise configured.FixtureError("invalid pinned rules_rust Cargo lock format or package count")
    archives = []
    seen = set()
    for package in packages:
        if not isinstance(package, dict):
            raise configured.FixtureError("invalid rules_rust embedded Cargo package")
        if "source" not in package:
            continue
        if package["source"] != CRATES_IO_CARGO_SOURCE:
            raise configured.FixtureError("unsupported rules_rust embedded Cargo source")
        name, version = package.get("name"), package.get("version")
        if (not isinstance(name, str) or not isinstance(version, str)
                or CARGO_CRATE_ID.fullmatch(f"{name} {version}") is None):
            raise configured.FixtureError("invalid rules_rust embedded Cargo package identity")
        filename = f"{name}-{version}.crate"
        if filename in seen:
            raise configured.FixtureError(f"duplicate rules_rust embedded Cargo package: {filename}")
        seen.add(filename)
        archives.append((filename, _digest(package.get("checksum")),
                         f"https://static.crates.io/crates/{name}/{version}/download"))
    if not archives:
        raise configured.FixtureError("rules_rust embedded Cargo lock has no registry packages")
    return archives


def embedded_crate_archives(bazel_sha256: Path) -> list[tuple[str, str, str]]:
    """Return verified embedded Cargo filenames, SHA-256 pins and exact HTTPS URLs."""
    _, objects, _ = _load_inventory(variant="slug-self")
    return _embedded_crate_archives(bazel_sha256.absolute(), objects)


def _registry_digest(integrity: object) -> str:
    if not isinstance(integrity, str) or not integrity.startswith("sha256-"):
        raise configured.FixtureError("registry artifact integrity must be SHA-256")
    try:
        digest = base64.b64decode(integrity.removeprefix("sha256-"), validate=True)
    except (ValueError, binascii.Error) as error:
        raise configured.FixtureError("invalid registry artifact integrity") from error
    return _digest(digest.hex())


def _supplemental_patch_archives(
    base: configured.VerifiedFixture, objects: tuple[configured.Object, ...], bazel_sha256: Path,
) -> tuple[configured.Object, ...]:
    known = {item.sha256 for item in (*base.objects, *objects) if item.kind == "archive"}
    descriptors = {item.destination: item for item in objects if item.kind == "registry"}
    archives = []
    archive_bytes = 0
    for patch in objects:
        if patch.kind != "patch":
            continue
        module, separator, patch_name = patch.destination.removeprefix("registry/").partition("/patches/")
        if not separator or not patch_name:
            raise configured.FixtureError(f"invalid supplemental patch destination: {patch.destination}")
        source_path = f"{module}/source.json"
        try:
            source_bytes = base.registry_entries.get(source_path)
            if source_bytes is None:
                descriptor = descriptors[f"registry/{source_path}"]
                if descriptor.size > MAX_INVENTORY_BYTES:
                    raise configured.FixtureError(f"supplemental source descriptor exceeds its byte bound: {source_path}")
                with configured._held_archive(bazel_sha256, descriptor) as (stream, _):
                    source_bytes = stream.read(descriptor.size + 1)
                    if (len(source_bytes) != descriptor.size
                            or hashlib.sha256(source_bytes).hexdigest() != descriptor.sha256):
                        raise configured.FixtureError(f"supplemental source descriptor differs: {source_path}")
            source = json.loads(source_bytes)
            patch_integrity = source["patches"][patch_name]
            digest = _registry_digest(source["integrity"])
            url = source["url"]
        except (KeyError, TypeError, json.JSONDecodeError, UnicodeDecodeError) as error:
            raise configured.FixtureError(f"missing verified source for supplemental patch: {patch.destination}") from error
        if _registry_digest(patch_integrity) != patch.sha256:
            raise configured.FixtureError(f"supplemental patch integrity differs: {patch.destination}")
        if digest in known:
            continue
        parsed = urlsplit(url) if isinstance(url, str) else None
        if parsed is None or parsed.scheme != "https" or not parsed.netloc or parsed.query or parsed.fragment:
            raise configured.FixtureError(f"invalid supplemental archive URL: {source_path}")
        source = f"{digest}/file"
        metadata = (bazel_sha256 / source).lstat()
        if (not stat.S_ISREG(metadata.st_mode)
                or not 0 < metadata.st_size <= configured.MAX_ARCHIVE_OBJECT_BYTES):
            raise configured.FixtureError(f"invalid supplemental archive: {source_path}")
        archive_bytes += metadata.st_size
        if archive_bytes > configured.MAX_FIXTURE_BYTES:
            raise configured.FixtureError("supplemental archives exceed the configured fixture byte bound")
        archives.append(configured.Object(
            source=source, destination=Path(parsed.path).name, sha256=digest,
            size=metadata.st_size, source_url=url, kind="archive",
        ))
        known.add(digest)
    return tuple(archives)


def assemble_self_query_cache(
    bazel_sha256: Path, cargo_cache: Path, lockfile: Path, destination: Path,
    *, extra_cargo_cache: Path | None = None,
) -> dict:
    """Copy pinned self-query objects into a fresh Bazel repository cache."""
    lock_sha256, crates = _locked_crate_archives(lockfile)
    raw, objects, _ = _load_inventory(variant="slug-self")
    base = configured.verify_fixture(_configured_manifest(raw).parent)
    generator = configured.Object(
        source=f"{CARGO_BAZEL_SHA256}/file",
        destination="cargo-bazel-x86_64-unknown-linux-musl",
        sha256=CARGO_BAZEL_SHA256,
        size=CARGO_BAZEL_SIZE,
        source_url=("https://github.com/bazelbuild/rules_rust/releases/download/0.73.0/"
                    "cargo-bazel-x86_64-unknown-linux-musl"),
        kind="tool_archive",
    )
    bazel_sha256 = bazel_sha256.absolute()
    cargo_cache = cargo_cache.absolute()
    if extra_cargo_cache is not None:
        extra_cargo_cache = extra_cargo_cache.absolute()
    destination = destination.absolute()
    resolved_destination = destination.resolve()
    if any(resolved_destination.is_relative_to(root.resolve())
           for root in (base.root, bazel_sha256, cargo_cache, extra_cargo_cache) if root is not None):
        raise configured.FixtureError("self-query destination overlaps a source cache")
    embedded = _embedded_crate_archives(bazel_sha256, objects)
    cache_root = destination / "content_addressable" / "sha256"
    planned: dict[str, tuple[Path, configured.Object]] = {}
    pinned_bytes = 0
    base_artifacts = ((base.root, item) for item in base.objects if item.kind in {"archive", "patch"})
    archives = _supplemental_patch_archives(base, objects, bazel_sha256)
    supplemental = ((bazel_sha256, item) for item in (*objects, generator, *archives))
    for root, item in (*base_artifacts, *supplemental):
        if item.sha256 in planned:
            if planned[item.sha256][1].size != item.size:
                raise configured.FixtureError(f"conflicting cache sizes: {item.sha256}")
            continue
        metadata = (root / item.source).lstat()
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_size != item.size:
            raise configured.FixtureError(f"invalid pinned self-query object: {item.destination}")
        planned[item.sha256] = (root, item)
        pinned_bytes += item.size

    crate_bytes = 0
    for rows, byte_limit in ((crates, MAX_LOCKED_CRATE_BYTES), (embedded, MAX_EMBEDDED_CRATE_BYTES)):
        added_bytes = 0
        for filename, digest, url in rows:
            if digest in planned:
                continue
            candidates = ((bazel_sha256, f"{digest}/file"), (cargo_cache, filename))
            if extra_cargo_cache is not None:
                candidates += ((extra_cargo_cache, filename),)
            for root, source in candidates:
                try:
                    metadata = (root / source).lstat()
                except FileNotFoundError:
                    continue
                break
            else:
                raise configured.FixtureError(f"missing locked crate archive: {filename} ({digest})")
            if (not stat.S_ISREG(metadata.st_mode)
                    or not 0 < metadata.st_size <= configured.MAX_ARCHIVE_OBJECT_BYTES):
                raise configured.FixtureError(f"invalid locked crate archive: {filename}")
            added_bytes += metadata.st_size
            if added_bytes > byte_limit:
                raise configured.FixtureError("locked crate archives exceed their aggregate byte bound")
            planned[digest] = (root, configured.Object(
                source=source, destination=filename, sha256=digest, size=metadata.st_size,
                source_url=url, kind="archive",
            ))
        crate_bytes += added_bytes

    destination.mkdir(mode=0o700)
    try:
        for digest, (root, item) in planned.items():
            _copy(root, item, cache_root / digest / "file")
        # Bazel's default canonical ID for a single URL is the URL itself.
        # Associate only lock-authenticated URLs after verifying their payloads.
        for digest, url in dict.fromkeys((digest, url) for _, digest, url in (*crates, *embedded)):
            canonical_id = hashlib.sha256(url.encode("utf-8")).hexdigest()
            (cache_root / digest / f"id-{canonical_id}").touch(exist_ok=False)
        return {
            "repository_cache": str(destination),
            "cache_root": str(cache_root),
            "cargo_bazel_lock_sha256": lock_sha256,
            "crate_count": len(crates),
            "embedded_crate_count": len(embedded),
            "object_count": len(planned),
            "bytes": pinned_bytes + crate_bytes,
            "generator": str(cache_root / CARGO_BAZEL_SHA256 / "file"),
        }
    except BaseException as error:
        try:
            shutil.rmtree(destination)
        except OSError as cleanup:
            error.add_note(f"retiring self-query cache {destination}: {cleanup}")
        raise


def _archive_objects(base_manifest: dict, objects: tuple[configured.Object, ...]) -> tuple[configured.Object, ...]:
    archives = [configured.Object(**row) for row in base_manifest["objects"] if row["kind"] == "archive"]
    archives.extend(item for item in objects if item.kind in {"archive", "tool_archive"})
    for item in archives:
        configured._relative(item.destination, "archive destination")
    return tuple(archives)


def _flat_archive_groups(
    archives: tuple[configured.Object, ...],
) -> dict[str, dict[str, configured.Object]]:
    # Each distdir exposes only one digest per basename. Keep first occurrence
    # order so a verified same-name alternative can use the normal search.
    groups: list[dict[str, configured.Object]] = [{}]
    for item in archives:
        name = Path(item.destination).name
        for group in groups:
            existing = group.get(name)
            if existing is None:
                group[name] = item
                break
            if existing.sha256 == item.sha256:
                if existing.size != item.size:
                    raise configured.FixtureError(f"conflicting archive size: {name}")
                break
        else:
            groups.append({name: item})
    return {
        "flat-distdir" if index == 0 else f"flat-distdir-{index}": group
        for index, group in enumerate(groups)
    }


def _link_flat_archive_group(
    destination: Path,
    root_fd: int,
    flat_name: str,
    representatives: dict[str, configured.Object],
    flags: int,
) -> None:
    root_identity = configured._identity(os.fstat(root_fd), directory=True)
    if root_identity != configured._identity(destination.lstat(), directory=True):
        raise configured.FixtureError("staging root identity changed")
    os.mkdir(flat_name, dir_fd=root_fd)
    named_flat = os.stat(flat_name, dir_fd=root_fd, follow_symlinks=False)
    flat_fd = os.open(flat_name, flags, dir_fd=root_fd)
    try:
        flat_identity = configured._identity(os.fstat(flat_fd), directory=True)
        if flat_identity != configured._identity(named_flat, directory=True):
            raise configured.FixtureError("flat directory identity changed")
        for name, item in sorted(representatives.items()):
            source_item = replace(item, source=item.destination)
            source_path = destination / item.destination
            # Link side effects use pinned directories, never an ambient
            # absolute source/destination traversal. Only fresh exclusively
            # owned staging copies are eligible, never the external cache.
            source_parent = os.open(source_path.parent, flags)
            try:
                with configured._held_archive(destination, source_item) as (stream, before):
                    if (configured._identity(os.fstat(source_parent), directory=True)
                            != before.ancestors[-1]
                            or before.ancestors[len(destination.parts) - 1] != root_identity):
                        raise configured.FixtureError(f"staged archive parent changed: {name}")
                    configured._stream_archive(stream, source_item)
                # Creating a hardlink changes ctime. Close the file verification
                # context first; keep both correlated directory FDs armed.
                named_source = os.stat(source_path.name, dir_fd=source_parent, follow_symlinks=False)
                if (configured._identity(named_source) != before.identity
                        or configured._identity(os.fstat(root_fd), directory=True) != root_identity
                        or configured._identity(destination.lstat(), directory=True) != root_identity
                        or configured._identity(os.fstat(flat_fd), directory=True) != flat_identity
                        or configured._identity(os.stat(flat_name, dir_fd=root_fd,
                                                       follow_symlinks=False), directory=True) != flat_identity):
                    raise configured.FixtureError(f"flat archive pre-link identity changed: {name}")
                os.link(source_path.name, name, src_dir_fd=source_parent,
                        dst_dir_fd=flat_fd, follow_symlinks=False)
                flat_item = replace(item, source=f"{flat_name}/{name}")
                with configured._held_archive(destination, source_item) as (source, current):
                    with configured._held_archive(destination, flat_item) as (linked, linked_current):
                        if (current.identity[:-1] != before.identity[:-1]
                                or current.ancestors != before.ancestors
                                or current.identity[:2] != linked_current.identity[:2]
                                or current.ancestors[-1] != configured._identity(
                                    os.fstat(source_parent), directory=True)
                                or linked_current.ancestors[-1] != flat_identity):
                            raise configured.FixtureError(f"flat archive identity changed: {name}")
                        configured._stream_archive(source, source_item)
                        configured._stream_archive(linked, flat_item)
            finally:
                os.close(source_parent)
    finally:
        os.close(flat_fd)


def _flat_archive_links(
    destination: Path,
    archives: tuple[configured.Object, ...],
    groups: dict[str, dict[str, configured.Object]],
) -> dict:
    flags = os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_DIRECTORY
    root_fd = os.open(destination, flags)
    try:
        for name, representatives in groups.items():
            _link_flat_archive_group(destination, root_fd, name, representatives, flags)
    finally:
        os.close(root_fd)
    # Inventory bytes count consumed inputs. Report archive inode storage and
    # logical pathname bytes separately: links add names, never another payload.
    unique: dict[tuple[int, int], int] = {}
    logical_bytes = 0
    linked_paths = [f"{group}/{name}" for group, items in groups.items() for name in items]
    for relative in [item.destination for item in archives] + linked_paths:
        metadata = (destination / relative).lstat()
        unique[(metadata.st_dev, metadata.st_ino)] = metadata.st_size
        logical_bytes += metadata.st_size
    return {
        "source_paths": len(archives), "flat_paths": len(linked_paths),
        "unique_inode_bytes": sum(unique.values()), "logical_path_bytes": logical_bytes,
        "additional_payload_copies": 0,
        "classification": "File-length accounting, not kernel metadata allocation or RSS",
    }


def assemble(cache_root: Path, destination: Path, *, variant: str = "original") -> dict:
    raw, objects, workspace = _load_inventory(variant=variant)
    cache_root = cache_root.absolute()
    destination = destination.absolute()
    if destination.exists() or destination.is_symlink():
        raise configured.FixtureError("Rust staging destination already exists")
    # Refuse a changed base manifest before consuming any large external input.
    manifest = _configured_manifest(raw)
    with manifest.open("rb") as stream:
        base_manifest = tomllib.load(stream)
    # Validate the WHOLE base+extension set before creating any destination.
    archives = _archive_objects(base_manifest, objects)
    groups = _flat_archive_groups(archives)
    original_module = None
    module = None
    if variant != "original":
        original_module = next((item for item in workspace if item.destination == "workspace/MODULE.bazel"), None)
        if original_module is None:
            raise configured.FixtureError("original Rust MODULE missing from the inventory")
        module = _pinned_module(original_module, raw["tool_checksums"])
        effective_module = replace(original_module, size=len(module), sha256=hashlib.sha256(module).hexdigest())
        workspace = tuple(effective_module if item is original_module else item for item in workspace)
    workspace_bytes = sum(item.size for item in workspace)
    base = configured.assemble(destination)
    try:
        # The base registry/mirror paths stay valid after replacing its conflicts workspace.
        shutil.rmtree(destination / "workspace")
        for item in workspace:
            path = destination / item.destination
            if module is not None and item.destination == "workspace/MODULE.bazel":
                path.parent.mkdir(parents=True, exist_ok=True)
                with path.open("xb") as stream:
                    if stream.write(module) != len(module):
                        raise configured.FixtureError("short staged write: workspace/MODULE.bazel")
                path.chmod(0o644)
            else:
                _copy(FIXTURE_ROOT, item, path)
        for item in objects:
            _copy(cache_root, item, destination / item.destination)
        base_inventory = destination / "inventory.json"
        base_inventory.rename(destination / "configured-inventory.json")
        archive_storage = _flat_archive_links(destination, archives, groups)
        result = {
            "fixture": FIXTURE_ROOT.name,
            "inventory_sha256": raw["inventory_sha256"],
            "configured_inventory_sha256": base["inventory_sha256"],
            "workspace": str(destination / "workspace"),
            "registry_uri": (destination / "registry").as_uri().rstrip("/") + "/",
            "files": [
                {"relative": item.source.removeprefix("workspace/"),
                 "bytes": item.size, "sha256": item.sha256}
                for item in workspace
            ],
            "distdirs": [str(destination / name) for name in groups],
            "archive_storage": archive_storage,
            "cache_object_count": len(objects),
            "objects": raw["objects"],
            "cache_source_bytes": raw["aggregate_cache_bytes"],
            "workspace_source_bytes": workspace_bytes,
            "configured_source_bytes": base["source_bytes"],
            "aggregate_source_bytes": base["source_bytes"] + raw["aggregate_cache_bytes"] + workspace_bytes,
            "classification": raw["classification"],
        }
        if original_module is not None:
            result.update(
                variant=variant,
                variant_inventory_sha256=raw["variant_inventory_sha256"],
                original_module={"bytes": original_module.size, "sha256": original_module.sha256},
                classification="Authored pinned-SHA workspace; verified original repository source archives.",
            )
        if variant == "slug-self":
            result["self_inventory_sha256"] = raw["self_inventory_sha256"]
        (destination / "inventory.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        return result
    except BaseException:
        # Only this newly-created, exclusively owned staging destination retires.
        shutil.rmtree(destination, ignore_errors=True)
        raise


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache-root", type=Path, required=True,
                        help="Bazel content_addressable/sha256 directory (not extracted repository cache)")
    parser.add_argument("--output", type=Path, required=True,
                        help="fresh destination; never an existing workspace")
    parser.add_argument("--variant", choices=("original", "pinned-sha", "slug-self"), default="original")
    args = parser.parse_args()
    try:
        print(json.dumps(assemble(args.cache_root, args.output, variant=args.variant), sort_keys=True))
        return 0
    except (configured.FixtureError, OSError, ValueError, KeyError, TypeError) as error:
        print(f"Rust fixture staging refused: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
