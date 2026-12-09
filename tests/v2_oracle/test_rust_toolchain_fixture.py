from __future__ import annotations

import ast
import base64
import hashlib
from io import BytesIO
import json
from dataclasses import replace
from pathlib import Path
import tarfile
from unittest import mock

from tools.v2_oracle import rust_toolchain_fixture as fixture


def test_pinned_sha_variant_adds_only_five_tool_pins_and_tinyjson() -> None:
    original, objects, workspace = fixture._load_inventory()
    pinned, pinned_objects, pinned_workspace = fixture._load_inventory(variant="pinned-sha")

    assert pinned_workspace == workspace
    assert pinned_objects[:-1] == objects
    assert pinned["inventory_sha256"] == original["inventory_sha256"]
    assert pinned["variant_inventory_sha256"] == hashlib.sha256(fixture.PINNED_SHA_INVENTORY.read_bytes()).hexdigest()
    tinyjson = pinned_objects[-1]
    assert tinyjson.kind == "archive"
    assert tinyjson.destination == "mirror/static.crates.io/crates/tinyjson/tinyjson-2.5.1.crate"
    assert tinyjson.size == 13_479
    assert pinned["aggregate_cache_bytes"] == original["aggregate_cache_bytes"] + tinyjson.size

    prefix = "https://static.rust-lang.org/dist/2025-09-14/"
    expected = {
        item.source_url.removeprefix("https://static.rust-lang.org/dist/"): item.sha256
        for item in objects
        if item.kind == "tool_archive" and item.source_url.startswith(prefix)
    }
    assert len(expected) == 5
    reported = [row for row in pinned["objects"] if row["source_url"].startswith(prefix)]
    assert len(reported) == 5
    assert all("expected/oracle.json" in row["provenance"] for row in reported)
    module, = (item for item in workspace if item.destination == "workspace/MODULE.bazel")
    original_source = (fixture.FIXTURE_ROOT / module.source).read_bytes()
    authored = fixture._pinned_module(module, pinned["tool_checksums"])
    tree = ast.parse(authored)
    pins, = (node for node in ast.walk(tree) if isinstance(node, ast.keyword) and node.arg == "sha256s")
    assert ast.literal_eval(pins.value) == expected
    lines = authored.splitlines(keepends=True)
    del lines[pins.lineno - 1 : pins.end_lineno]
    assert b"".join(lines) == original_source


def test_self_query_stages_different_pins_for_the_same_basename(tmp_path: Path) -> None:
    pinned, original, workspace = fixture._load_inventory(variant="pinned-sha")
    owner, objects, self_workspace = fixture._load_inventory(variant="slug-self")
    assert self_workspace == workspace
    assert objects[:-1] == original
    supplemental = objects[-1]
    assert owner["aggregate_cache_bytes"] == pinned["aggregate_cache_bytes"] + supplemental.size
    assert owner["tool_checksums"] == pinned["tool_checksums"]
    name = Path(supplemental.destination).name
    selected, = (item for item in original if Path(item.destination).name == name)
    assert selected.sha256 != supplemental.sha256

    # Use tiny contents to exercise the actual verification and hardlink
    # paths. The real manifest and its order are checked above.
    items = []
    for data, item in ((b"host", selected), (b"target", supplemental)):
        path = tmp_path / item.destination
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        items.append(replace(item, size=len(data), sha256=hashlib.sha256(data).hexdigest()))
    archives = tuple(items)
    groups = fixture._flat_archive_groups(archives)
    assert list(groups) == ["flat-distdir", "flat-distdir-1"]
    storage = fixture._flat_archive_links(tmp_path, archives, groups)
    for group, item in zip(groups, archives, strict=True):
        assert (tmp_path / group / name).samefile(tmp_path / item.destination)
    assert storage["flat_paths"] == 2
    assert storage["unique_inode_bytes"] == len(b"hosttarget")


def test_self_query_supplement_uses_only_verified_patch_descriptors(tmp_path: Path) -> None:
    def pin(data: bytes) -> str:
        return "sha256-" + base64.b64encode(hashlib.sha256(data).digest()).decode("ascii")

    module = "modules/example/1.0"
    patch = fixture.configured.Object(
        source="patch", destination=f"registry/{module}/patches/one.patch",
        sha256=hashlib.sha256(b"patch").hexdigest(), size=5, source_url="https://bcr.bazel.build/patch",
        kind="patch",
    )
    archive_data = b"tiny archive"
    archive_digest = hashlib.sha256(archive_data).hexdigest()
    archive_file = tmp_path / archive_digest / "file"
    archive_file.parent.mkdir()
    archive_file.write_bytes(archive_data)
    url = "https://example.invalid/example.tar.gz"
    registry = json.dumps({
        "url": url, "integrity": pin(archive_data),
        "patches": {"one.patch": pin(b"patch"), "two.patch": pin(b"patch")},
    }).encode()
    descriptor = fixture.configured.Object(
        source="descriptor.json", destination=f"registry/{module}/source.json",
        sha256=hashlib.sha256(registry).hexdigest(), size=len(registry),
        source_url=f"https://bcr.bazel.build/{module}/source.json", kind="registry",
    )
    (tmp_path / descriptor.source).write_bytes(registry)
    base = fixture.configured.VerifiedFixture(tmp_path, (), {}, {}, 0, "", {})
    patches = (patch, replace(patch, destination=f"registry/{module}/patches/two.patch"))
    archive, = fixture._supplemental_patch_archives(base, (*patches, descriptor), tmp_path)
    assert (archive.source_url, archive.sha256, archive.size) == (url, archive_digest, len(archive_data))
    assert not fixture._supplemental_patch_archives(base, (*patches, descriptor, archive), tmp_path)

    (tmp_path / descriptor.source).write_bytes(registry.replace(b"example.invalid", b"changed.invalid"))
    try:
        fixture._supplemental_patch_archives(base, (*patches, descriptor), tmp_path)
    except fixture.configured.FixtureError as error:
        assert "supplemental source descriptor differs" in str(error)
    else:
        raise AssertionError("the rewritten registry descriptor was accepted")


def test_self_query_cache_marks_only_verified_locked_urls(tmp_path: Path) -> None:
    def digest(data: bytes) -> str:
        return hashlib.sha256(data).hexdigest()

    bazel = tmp_path / "bazel"
    cargo = tmp_path / "cargo"
    cargo.mkdir()
    extra = tmp_path / "extra"
    extra.mkdir()
    crate_data, generator_data = b"crate data", b"generator"
    crate_pin, generator_pin = digest(crate_data), digest(generator_data)
    for data, pin in ((crate_data, crate_pin), (generator_data, generator_pin)):
        (bazel / pin).mkdir(parents=True)
        (bazel / pin / "file").write_bytes(data)
    urls = [f"https://static.crates.io/crates/{crate}/1.0/download" for crate in ("one", "two")]
    embedded_data = b"embedded crate"
    embedded_name = "embedded-1.0+spec-1.0.crate"
    embedded_pin = digest(embedded_data)
    embedded_url = "https://static.crates.io/crates/embedded/1.0+spec-1.0/download"
    (extra / embedded_name).write_bytes(embedded_data)
    lockfile = tmp_path / "Cargo.Bazel.lock"
    lockfile.write_text(json.dumps({"crates": {
        f"{crate} 1.0": {"repository": {"Http": {"url": url, "sha256": crate_pin}}}
        for crate, url in zip(("one", "two"), urls, strict=True)
    }}))
    base_root = tmp_path / "fixture"
    base_root.mkdir()
    base = fixture.configured.VerifiedFixture(base_root, (), {}, {}, 0, "", {})

    with (
        mock.patch.object(fixture, "_load_inventory", return_value=({}, (), ())),
        mock.patch.object(fixture, "_configured_manifest", return_value=base_root / "fixture.toml"),
        mock.patch.object(fixture, "_embedded_crate_archives", return_value=[(embedded_name, embedded_pin, embedded_url)]),
        mock.patch.object(fixture.configured, "verify_fixture", return_value=base),
        mock.patch.multiple(fixture, CARGO_BAZEL_SHA256=generator_pin, CARGO_BAZEL_SIZE=len(generator_data)),
    ):
        receipt = fixture.assemble_self_query_cache(bazel, cargo, lockfile, tmp_path / "staged", extra_cargo_cache=extra)
        cache_root = Path(receipt["cache_root"])
        assert (receipt["object_count"], receipt["crate_count"], receipt["embedded_crate_count"]) == (3, 2, 1)
        assert {path.name for path in (cache_root / crate_pin).iterdir()} == {
            "file", *(f"id-{digest(url.encode('utf-8'))}" for url in urls),
        }
        assert (cache_root / crate_pin / "file").read_bytes() == crate_data
        assert (cache_root / embedded_pin / "file").read_bytes() == embedded_data
        assert (cache_root / embedded_pin / f"id-{digest(embedded_url.encode('utf-8'))}").is_file()
        assert [path.name for path in (cache_root / generator_pin).iterdir()] == ["file"]
        assert [path.name for path in (bazel / crate_pin).iterdir()] == ["file"]

        (bazel / crate_pin / "file").write_bytes(b"wrong data")
        refused = tmp_path / "refused"
        try:
            fixture.assemble_self_query_cache(bazel, cargo, lockfile, refused, extra_cargo_cache=extra)
        except fixture.configured.FixtureError as error:
            assert "staged input size/SHA mismatch" in str(error)
        else:
            raise AssertionError("the mismatched locked archive was accepted")
        assert not refused.exists()


def test_embedded_crate_archive_requires_both_pins_and_keeps_plus_version(tmp_path: Path) -> None:
    checksum = hashlib.sha256(b"crate").hexdigest()
    lock = f'''version = 4
[[package]]
name = "workspace"
version = "1.0.0"
[[package]]
name = "parser"
version = "1.1.1+spec-1.1.0"
source = "{fixture.CRATES_IO_CARGO_SOURCE}"
checksum = "{checksum}"
'''.encode()
    buffer = BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        member = tarfile.TarInfo(fixture.RULES_RUST_CARGO_LOCK)
        member.size = len(lock)
        archive.addfile(member, BytesIO(lock))
    release_data = buffer.getvalue()
    release_pin = hashlib.sha256(release_data).hexdigest()
    lock_pin = hashlib.sha256(lock).hexdigest()
    release = fixture.configured.Object(
        source="rules_rust.tar.gz", destination="rules_rust.tar.gz", sha256=release_pin,
        size=len(release_data), source_url="https://example.invalid/rules_rust.tar.gz", kind="archive",
    )
    (tmp_path / release.source).write_bytes(release_data)
    with mock.patch.multiple(fixture, RULES_RUST_ARCHIVE_SHA256=release_pin, RULES_RUST_CARGO_LOCK_SHA256=lock_pin):
        assert fixture._embedded_crate_archives(tmp_path, (release,)) == [(
            "parser-1.1.1+spec-1.1.0.crate", checksum,
            "https://static.crates.io/crates/parser/1.1.1+spec-1.1.0/download",
        )]
        with mock.patch.object(fixture, "RULES_RUST_CARGO_LOCK_SHA256", checksum):
            try:
                fixture._embedded_crate_archives(tmp_path, (release,))
            except fixture.configured.FixtureError as error:
                assert "embedded Cargo lock SHA-256 mismatch" in str(error)
            else:
                raise AssertionError("an unauthenticated embedded lock was accepted")
