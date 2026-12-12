"""Compare public Cquery's visible configured endpoint and directed edge sets."""
from __future__ import annotations

from array import array
import hashlib
import re

from .release_query_topology import _ROOT, _canonical_label, _unfactored_rows

# Same selected-node and traversal limits as the configured receipt. These
# bound this independent ordinary-output check, even without typed receipts.
MAX_NODES = 32_768
MAX_EDGES = 1_150_000
MAX_CONFIGURATIONS = 512
MAX_LABEL_BYTES = 4_096
_BAZEL_CHECKSUM = re.compile(rb"[0-9a-f]{64}")
_SLUG_TOKEN = re.compile(rb"slugcfg-v2:[0-9a-f]{64}")
_NULL = b"null"


def _configuration_bijection(bazel_configurations, action_configuration_pairs,
                             selected_configurations):
    prefixes = {}
    for full in bazel_configurations:
        if type(full) is not bytes or not _BAZEL_CHECKSUM.fullmatch(full):
            raise ValueError("invalid full Bazel Cquery configuration checksum")
        prefix = full[:7]  # BuildOptions.shortId() in pinned Bazel 9.2.
        if prefix in prefixes:
            raise ValueError("duplicate or ambiguous Bazel Cquery configuration prefix")
        if len(prefixes) == MAX_CONFIGURATIONS:
            raise ValueError("Bazel Cquery configuration catalog limit")
        prefixes[prefix] = full
    bazel, slug = {_NULL: 0}, {_NULL: 0}
    seen_bazel, seen_slug = set(), set()
    for left, right in action_configuration_pairs:
        if (type(left) is not bytes or not _BAZEL_CHECKSUM.fullmatch(left)
                or type(right) is not bytes or not _SLUG_TOKEN.fullmatch(right)):
            raise ValueError("invalid full-token action configuration pair")
        if left in seen_bazel or right in seen_slug:
            raise ValueError("action configuration pairs are not bijective")
        if len(seen_bazel) == MAX_CONFIGURATIONS:
            raise ValueError("action configuration pair limit")
        seen_bazel.add(left)
        seen_slug.add(right)
        # An Aquery-only class never resolves a short Cquery checksum or
        # marks a Slug Cquery endpoint as paired.
        if left in selected_configurations:
            bazel[left] = slug[right] = len(bazel)
    return prefixes, bazel, slug


def _parse(data, *, side, prefixes, counterparts, root, endpoint_ids, catalog_nodes=None):
    endpoints = set()
    declared = set()
    paired = set()
    configurations = set()
    unpaired_configurations = set()
    edges = array("I")
    if edges.itemsize < 4:
        raise ValueError("configured edge storage needs 32-bit words")
    has_root = False

    def intern(endpoint):
        label, separator, token = endpoint.rpartition(b" (")
        if not separator or not token.endswith(b")"):
            raise ValueError("invalid release Cquery DOT endpoint")
        token = token[:-1]
        if token != _NULL:
            if side == "bazel":
                full = prefixes.get(token)
                if full is None:
                    raise ValueError("Bazel Cquery endpoint is absent from the full catalog")
                token = full
            elif not _SLUG_TOKEN.fullmatch(token):
                raise ValueError("invalid full Slug Cquery configuration token")

        # Slug's deps renderer removes the canonical @@ prefix. Bazel must
        # have --consistent_labels; a single apparent @ prefix is refused.
        if side == "slug" and not label.startswith((b"//", b"@")):
            label = b"@@" + label
        if len(label) > MAX_LABEL_BYTES:
            raise ValueError("release Cquery DOT label byte limit")
        label = _canonical_label(label, "release Cquery")
        paired_id = counterparts.get(token)
        key = (label, (side, token) if paired_id is None else paired_id)
        index = endpoint_ids.get(key)
        if index not in endpoints:
            if len(endpoints) == MAX_NODES:
                raise ValueError("release Cquery DOT node limit")
            if index is None:
                if len(endpoint_ids) == 1 << 16:
                    raise ValueError("combined configured endpoint slot limit")
                try:
                    label.decode("utf-8")
                except UnicodeDecodeError as error:
                    raise ValueError("invalid release Cquery DOT label encoding") from error
                index = len(endpoint_ids)
                endpoint_ids[key] = index
            if token != _NULL and token not in configurations:
                if len(configurations) == MAX_CONFIGURATIONS:
                    raise ValueError("release Cquery DOT configuration limit")
                configurations.add(token)
            if paired_id is None:
                unpaired_configurations.add(token)
            else:
                paired.add(index)
            endpoints.add(index)
        return index, label, token

    # A node or arc carries at most two bounded labels, tokens and framing.
    for first, second in _unfactored_rows(data, "release Cquery", 2 * (MAX_LABEL_BYTES + 104)):
        source, label, token = intern(first)
        if second is None:
            if source in declared:
                raise ValueError("duplicate release Cquery DOT node")
            if catalog_nodes is not None and (label, token) not in catalog_nodes:
                raise ValueError("Bazel Cquery DOT node is absent from the catalog")
            declared.add(source)
            has_root |= label == root and token != _NULL
            continue
        if len(edges) == MAX_EDGES:
            raise ValueError("release Cquery DOT edge limit")
        destination, _, _ = intern(second)
        if source == destination:
            raise ValueError("reflexive release Cquery DOT edge")
        # At most two disjoint 32,768-endpoint graphs in this comparison.
        edges.append((source << 16) | destination)
    if not has_root or endpoints != declared:
        raise ValueError("release Cquery DOT lacks the configured root or an endpoint declaration")
    if catalog_nodes is not None and len(declared) != len(catalog_nodes):
        raise ValueError("Bazel Cquery DOT omits a catalog node")

    ordered = sorted(edges)
    del edges
    known = array("I")
    previous = None
    for edge in ordered:
        if edge == previous:
            raise ValueError("duplicate release Cquery DOT edge")
        previous = edge
        if edge >> 16 in paired and edge & 0xFFFF in paired:
            known.append(edge)
    inventory = {
        "sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data),
        "nodes": len(declared), "directed_edges": len(ordered),
        "unpaired_configurations": len(unpaired_configurations),
        "unpaired_nodes": len(declared) - len(paired),
        "unpaired_incident_edges": len(ordered) - len(known),
    }
    return inventory, paired, known


def _common_edges(left, right):
    right = iter(right)
    candidate = next(right, None)
    same = 0
    for edge in left:
        while candidate is not None and candidate < edge:
            candidate = next(right, None)
        same += candidate == edge
    return same


def compare_release_cquery_topology(
        bazel_dot: bytes, slug_dot: bytes, *, bazel_configurations, bazel_selected_nodes,
        action_configuration_pairs, root: bytes = _ROOT):
    """Compare visible sets using configuration identities supplied by the oracle.

    The caller must bind both ordinary successful captures to the same reviewed
    inputs and supply the complete full-checksum Bazel Cquery catalog and its
    selected coordinates. Only a verified action-incidence comparison may
    supply the token pairs. No pair is inferred from Cquery nodes or arcs.
    """
    if not 0 < len(bazel_selected_nodes) <= MAX_NODES:
        raise ValueError("Bazel Cquery selected catalog node limit")
    selected_configurations = {token for _, token in bazel_selected_nodes}
    prefixes, bazel, slug = _configuration_bijection(
        bazel_configurations, action_configuration_pairs, selected_configurations)
    root = _canonical_label(root, "release Cquery")
    endpoint_ids = {}
    left, left_nodes, left_edges = _parse(
        bazel_dot, side="bazel", prefixes=prefixes, counterparts=bazel,
        root=root, endpoint_ids=endpoint_ids, catalog_nodes=bazel_selected_nodes)
    right, right_nodes, right_edges = _parse(
        slug_dot, side="slug", prefixes=prefixes, counterparts=slug,
        root=root, endpoint_ids=endpoint_ids)
    same_nodes = sum(node in right_nodes for node in left_nodes)
    same_edges = _common_edges(left_edges, right_edges)
    difference = {
        "missing_paired_nodes": len(left_nodes) - same_nodes,
        "extra_paired_nodes": len(right_nodes) - same_nodes,
        "missing_paired_edges": len(left_edges) - same_edges,
        "extra_paired_edges": len(right_edges) - same_edges,
    }
    complete = left["unpaired_nodes"] == right["unpaired_nodes"] == 0
    return {"matched": complete and not any(difference.values()),
            "configuration_coverage_complete": complete,
            "bazel": left, "slug": right, **difference}
