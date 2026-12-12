"""Compare ordinary unfactored Query endpoints for the pinned release root."""
from __future__ import annotations

from dataclasses import dataclass
import hashlib
from io import BytesIO
import json
import re

MAX_DOT_BYTES = 64 << 20
# The retained Query writer admits 2M visits, with at least 35 per node and
# 19 per retained edge. Ordinary DOT projects unique endpoint pairs.
MAX_DOT_NODES = 2_000_000 // 35
MAX_DOT_EDGES = 2_000_000 // 19
# Includes the quotes and escaping of one displayed endpoint.
MAX_ENDPOINT_JSON_BYTES = 192
_HEADER = b"digraph mygraph {\n  node [shape=box];\n"
_ROOT = b"//app/slug_cli_v2:slug"
_ROW = re.compile(rb'  "([^"\\\x00-\x1f\x7f]+)"(?: -> "([^"\\\x00-\x1f\x7f]+)")?\n')
_LABEL = re.compile(rb'(?:@@[a-zA-Z0-9_.+-]*)?//[^:\s]*:[^:]+')


@dataclass(frozen=True)
class ReleaseQueryTopology:
    sha256: str
    bytes: int
    nodes: frozenset[bytes]
    edges: frozenset[tuple[bytes, bytes]]

    def inventory(self):
        return {"sha256": self.sha256, "bytes": self.bytes, "nodes": len(self.nodes),
                "directed_edges": len(self.edges)}


def _unfactored_rows(data: bytes, subject: str, max_row: int = -1):
    if not 0 < len(data) <= MAX_DOT_BYTES:
        raise ValueError(f"{subject} DOT raw byte limit")
    stream = BytesIO(data)
    if stream.read(len(_HEADER)) != _HEADER:
        raise ValueError(f"invalid {subject} DOT header")
    read_size = -1 if max_row < 0 else max_row + 1
    while row := stream.readline(read_size):
        if max_row >= 0 and len(row) > max_row:
            raise ValueError(f"{subject} DOT row byte limit")
        if row == b"}\n":
            if stream.read(1):
                raise ValueError(f"trailing {subject} DOT data")
            return
        match = _ROW.fullmatch(row)
        if match is None:
            raise ValueError(f"invalid {subject} DOT row")
        yield match.groups()
    raise ValueError(f"missing {subject} DOT trailer")


def _canonical_label(label: bytes, subject: str) -> bytes:
    if not _LABEL.fullmatch(label):
        raise ValueError(f"{subject} DOT requires explicit canonical labels")
    return label[2:] if label.startswith(b"@@//") else label


def parse_release_query_topology(data: bytes) -> ReleaseQueryTopology:
    names: dict[bytes, bytes] = {}
    nodes: set[bytes] = set()
    edges: set[tuple[bytes, bytes]] = set()

    def intern(label: bytes) -> bytes:
        label = _canonical_label(label, "release Query")
        known = names.get(label)
        if known is not None:
            return known
        if len(names) == MAX_DOT_NODES:
            raise ValueError("release Query DOT node limit")
        try:
            label.decode("utf-8")
        except UnicodeDecodeError as error:
            raise ValueError("invalid release Query DOT label encoding") from error
        names[label] = label
        return label

    for first, second in _unfactored_rows(data, "release Query"):
        source = intern(first)
        if second is None:
            if source in nodes:
                raise ValueError("duplicate release Query DOT node")
            nodes.add(source)
            continue
        if len(edges) == MAX_DOT_EDGES:
            raise ValueError("release Query DOT edge limit")
        destination = intern(second)
        edge = (source, destination)
        if edge in edges or source == destination:
            raise ValueError("duplicate or reflexive release Query DOT edge")
        edges.add(edge)
    if _ROOT not in nodes or len(nodes) != len(names):
        raise ValueError("release Query DOT lacks the root or an endpoint declaration")
    return ReleaseQueryTopology(hashlib.sha256(data).hexdigest(), len(data),
                                frozenset(nodes), frozenset(edges))


def _missing(expected, actual):
    count = 0
    first = None
    for row in expected:
        if row not in actual:
            count += 1
            if first is None or row < first:
                first = row
    return count, first


def _endpoint(label):
    if len(label) <= MAX_ENDPOINT_JSON_BYTES:
        display = label.decode("utf-8")
        if len(json.dumps(display, ensure_ascii=True)) <= MAX_ENDPOINT_JSON_BYTES:
            return display
    return {"bytes": len(label), "sha256": hashlib.sha256(label).hexdigest()}


def _first_example(node, edge):
    if edge is not None:
        return {"edge": [_endpoint(edge[0]), _endpoint(edge[1])]}
    if node is not None:
        return {"node": _endpoint(node)}
    return None


def compare_release_query_topology(bazel: ReleaseQueryTopology, slug_dot: bytes):
    slug = parse_release_query_topology(slug_dot)
    missing_nodes, missing_node = _missing(bazel.nodes, slug.nodes)
    extra_nodes, extra_node = _missing(slug.nodes, bazel.nodes)
    missing_edges, missing_edge = _missing(bazel.edges, slug.edges)
    extra_edges, extra_edge = _missing(slug.edges, bazel.edges)
    result = {
        "matched": not (missing_nodes or extra_nodes or missing_edges or extra_edges),
        "bazel": bazel.inventory(),
        "slug": slug.inventory(),
        "missing_nodes": missing_nodes,
        "extra_nodes": extra_nodes,
        "missing_edges": missing_edges,
        "extra_edges": extra_edges,
    }
    if (missing := _first_example(missing_node, missing_edge)) is not None:
        result["first_missing"] = missing
    if (extra := _first_example(extra_node, extra_edge)) is not None:
        result["first_extra"] = extra
    return result
