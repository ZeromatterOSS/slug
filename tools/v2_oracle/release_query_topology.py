"""Compare ordinary unfactored Query endpoints for the pinned release root."""
from __future__ import annotations

from dataclasses import dataclass
import hashlib
from io import BytesIO
import re

MAX_DOT_BYTES = 64 << 20
# The retained Query writer admits 2M visits, with at least 35 per node and
# 19 per retained edge. Ordinary DOT projects unique endpoint pairs.
MAX_DOT_NODES = 2_000_000 // 35
MAX_DOT_EDGES = 2_000_000 // 19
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


def parse_release_query_topology(data: bytes) -> ReleaseQueryTopology:
    if not 0 < len(data) <= MAX_DOT_BYTES:
        raise ValueError("release Query DOT raw byte limit")
    stream = BytesIO(data)
    if stream.read(len(_HEADER)) != _HEADER:
        raise ValueError("invalid release Query DOT header")

    names: dict[bytes, bytes] = {}
    nodes: set[bytes] = set()
    edges: set[tuple[bytes, bytes]] = set()

    def intern(label: bytes) -> bytes:
        if not _LABEL.fullmatch(label):
            raise ValueError("release Query DOT requires explicit canonical labels")
        if label.startswith(b"@@//"):
            label = label[2:]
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

    for row in stream:
        if row == b"}\n":
            if stream.read(1):
                raise ValueError("trailing release Query DOT data")
            if _ROOT not in nodes or len(nodes) != len(names):
                raise ValueError("release Query DOT lacks the root or an endpoint declaration")
            return ReleaseQueryTopology(hashlib.sha256(data).hexdigest(), len(data),
                                        frozenset(nodes), frozenset(edges))
        match = _ROW.fullmatch(row)
        if match is None:
            raise ValueError("invalid release Query DOT row")
        first, second = match.groups()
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
    raise ValueError("missing release Query DOT trailer")


def compare_release_query_topology(bazel: ReleaseQueryTopology, slug_dot: bytes):
    slug = parse_release_query_topology(slug_dot)
    difference = {
        "missing_nodes": sum(label not in slug.nodes for label in bazel.nodes),
        "extra_nodes": sum(label not in bazel.nodes for label in slug.nodes),
        "missing_edges": sum(edge not in slug.edges for edge in bazel.edges),
        "extra_edges": sum(edge not in bazel.edges for edge in slug.edges),
    }
    return {"matched": not any(difference.values()), "bazel": bazel.inventory(),
            "slug": slug.inventory(), **difference}
