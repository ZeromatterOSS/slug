"""Compare public Cquery's visible configured endpoint and directed edge sets."""
from __future__ import annotations

from array import array
from bisect import insort
import hashlib
import re

from .release_query_topology import _ROOT, _canonical_label, _endpoint, _unfactored_rows

# Same selected-node and traversal limits as the configured receipt. These
# bound this independent ordinary-output check, even without typed receipts.
MAX_NODES = 32_768
MAX_EDGES = 1_150_000
MAX_CONFIGURATIONS = 512
MAX_LABEL_BYTES = 4_096
MAX_MISMATCH_EXAMPLES = 3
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
    unpaired_examples = []
    boundary = {"incoming": [], "outgoing": []}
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

    def coordinate(label, token):
        return {"label": _endpoint(label), "configuration": token.decode("ascii")}

    # Samples follow this capture's DOT order. Pairing still comes entirely
    # from the full-configuration action witness.
    # A node or arc carries at most two bounded labels, tokens and framing.
    for first, second in _unfactored_rows(data, "release Cquery", 2 * (MAX_LABEL_BYTES + 104)):
        source, label, token = intern(first)
        if second is None:
            if source in declared:
                raise ValueError("duplicate release Cquery DOT node")
            if catalog_nodes is not None and (label, token) not in catalog_nodes:
                raise ValueError("Bazel Cquery DOT node is absent from the catalog")
            declared.add(source)
            if source not in paired and len(unpaired_examples) < MAX_MISMATCH_EXAMPLES:
                unpaired_examples.append(coordinate(label, token))
            has_root |= label == root and token != _NULL
            continue
        if len(edges) == MAX_EDGES:
            raise ValueError("release Cquery DOT edge limit")
        destination, destination_label, destination_token = intern(second)
        if source == destination:
            raise ValueError("reflexive release Cquery DOT edge")
        if unpaired_configurations and (source in paired) != (destination in paired):
            direction = "incoming" if source in paired else "outgoing"
            sample = boundary[direction]
            if len(sample) < MAX_MISMATCH_EXAMPLES:
                sample.append([coordinate(label, token),
                               coordinate(destination_label, destination_token)])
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
    if unpaired_configurations:
        inventory["unpaired_configuration_examples"] = [
            token.decode("ascii") for token in sorted(unpaired_configurations)[:MAX_MISMATCH_EXAMPLES]
        ]
        inventory["unpaired_node_examples"] = unpaired_examples
        if any(boundary.values()):
            inventory["unpaired_boundary_edge_examples"] = {
                direction: sample for direction, sample in boundary.items() if sample
            }
    return inventory, paired, known


def _different_nodes(left, right):
    count = 0
    examples = []
    for node in left:
        if node not in right:
            count += 1
            if len(examples) < MAX_MISMATCH_EXAMPLES or node < examples[-1]:
                insort(examples, node)
                del examples[MAX_MISMATCH_EXAMPLES:]
    return count, examples


def _compare_edges(left, right):
    right = iter(right)
    candidate = next(right, None)
    same = 0
    missing, extra = [], []
    for edge in left:
        while candidate is not None and candidate < edge:
            if len(extra) < MAX_MISMATCH_EXAMPLES:
                extra.append(candidate)
            candidate = next(right, None)
        if candidate == edge:
            same += 1
            candidate = next(right, None)
        elif len(missing) < MAX_MISMATCH_EXAMPLES:
            missing.append(edge)
    while candidate is not None and len(extra) < MAX_MISMATCH_EXAMPLES:
        extra.append(candidate)
        candidate = next(right, None)
    return same, missing, extra


def _difference_examples(endpoint_ids, bazel, slug, nodes, edges):
    # Rank samples by this capture's interned coordinates. Reverse only the
    # selected slots, never the full endpoint table.
    selected = {node for sample in nodes.values() for node in sample}
    for sample in edges.values():
        for edge in sample:
            selected.update((edge >> 16, edge & 0xFFFF))
    if not selected:
        return {}
    keys = {ordinal: key for key, ordinal in endpoint_ids.items() if ordinal in selected}
    configurations = {paired for _, paired in keys.values()}
    bazel_tokens = {paired: token.decode("ascii") for token, paired in bazel.items()
                    if paired in configurations}
    slug_tokens = {paired: token.decode("ascii") for token, paired in slug.items()
                   if paired in configurations}

    def endpoint(index):
        label, paired = keys[index]
        return {"label": _endpoint(label), "bazel_config": bazel_tokens[paired],
                "slug_config": slug_tokens[paired]}

    examples = {kind: [endpoint(node) for node in sample]
                for kind, sample in nodes.items() if sample}
    examples.update({
        kind: [[endpoint(edge >> 16), endpoint(edge & 0xFFFF)] for edge in sample]
        for kind, sample in edges.items() if sample
    })
    return examples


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
    missing_nodes, missing_node_examples = _different_nodes(left_nodes, right_nodes)
    extra_nodes, extra_node_examples = _different_nodes(right_nodes, left_nodes)
    same_edges, missing_edge_examples, extra_edge_examples = _compare_edges(left_edges, right_edges)
    difference = {
        "missing_paired_nodes": missing_nodes,
        "extra_paired_nodes": extra_nodes,
        "missing_paired_edges": len(left_edges) - same_edges,
        "extra_paired_edges": len(right_edges) - same_edges,
    }
    complete = left["unpaired_nodes"] == right["unpaired_nodes"] == 0
    result = {"matched": complete and not any(difference.values()),
              "configuration_coverage_complete": complete,
              "bazel": left, "slug": right, **difference}
    examples = _difference_examples(
        endpoint_ids, bazel, slug,
        {"missing_nodes": missing_node_examples, "extra_nodes": extra_node_examples},
        {"missing_edges": missing_edge_examples, "extra_edges": extra_edge_examples},
    )
    if examples:
        result["paired_difference_examples"] = examples
    return result
