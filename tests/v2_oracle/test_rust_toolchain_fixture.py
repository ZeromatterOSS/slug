from __future__ import annotations

import ast
import hashlib
from dataclasses import replace
from pathlib import Path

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
