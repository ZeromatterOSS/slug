"""Decode bounded versioned graph receipts from accepted public commands."""
from __future__ import annotations

from io import BytesIO
import json
import re

DIGEST_PREFIX = b'{"slug_graph_receipt":'
COVERAGE_PREFIX = b'{"slug_graph_coverage":'
MAX_RECEIPT_BYTES = 4 << 10
MAX_SECTIONS = 8
OMISSION = re.compile(r"[a-z][a-z0-9_]{0,47}_unprojected")
SECTION = re.compile(r"[a-z][a-z0-9_.-]{0,47}")
SHA256 = re.compile(r"[0-9a-f]{64}")
FIELDS = {"version", "verb", "section", "rows", "visits", "encoded_bytes", "sha256"}


def _unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate graph receipt field")
        result[key] = value
    return result


def decode_sections(stderr, verb):
    if verb not in ("query", "cquery", "aquery"):
        raise ValueError("invalid graph receipt verb")
    receipts = {}
    coverage = None
    bytes_seen = 0
    encoded_bytes = 0
    for line in BytesIO(stderr):
        if not line.startswith((DIGEST_PREFIX, COVERAGE_PREFIX)):
            continue
        bytes_seen += len(line)
        if (bytes_seen > MAX_RECEIPT_BYTES
                or line.startswith(DIGEST_PREFIX) and len(receipts) == MAX_SECTIONS):
            raise ValueError("graph receipt exceeds the section or byte bound")
        envelope = json.loads(line, object_pairs_hook=_unique_object)
        if line.startswith(COVERAGE_PREFIX):
            if coverage is not None or set(envelope) != {"slug_graph_coverage"}:
                raise ValueError("duplicate or invalid graph coverage envelope")
            status = envelope["slug_graph_coverage"]
            if (not isinstance(status, dict) or type(status.get("version")) is not int
                    or status["version"] != 1 or status.get("verb") != verb):
                raise ValueError("unexpected graph coverage schema or verb")
            coverage = {key: value for key, value in status.items() if key not in ("version", "verb")}
            if (not 1 <= len(coverage) <= MAX_SECTIONS
                    or any(not OMISSION.fullmatch(key) or type(value) is not int
                           or not 0 <= value <= 2_000_000 for key, value in coverage.items())):
                raise ValueError("invalid graph coverage counts")
            continue
        if not isinstance(envelope, dict) or set(envelope) != {"slug_graph_receipt"}:
            raise ValueError("malformed graph receipt envelope")
        receipt = envelope["slug_graph_receipt"]
        if (not isinstance(receipt, dict) or set(receipt) != FIELDS
                or type(receipt["version"]) is not int or receipt["version"] != 1
                or receipt["verb"] != verb):
            raise ValueError("unexpected graph receipt schema or verb")
        section = receipt["section"]
        if not isinstance(section, str) or not SECTION.fullmatch(section) or section in receipts:
            raise ValueError("invalid or duplicate graph receipt section")
        sha256 = receipt["sha256"]
        if not isinstance(sha256, str) or not SHA256.fullmatch(sha256):
            raise ValueError("malformed graph receipt digest")
        for name, limit in (("rows", 2_000_000), ("visits", 2_000_000), ("encoded_bytes", 64 << 20)):
            count = receipt[name]
            if type(count) is not int or not 0 <= count <= limit:
                raise ValueError("graph receipt count exceeds its bound")
        if receipt["encoded_bytes"] == 0:
            raise ValueError("graph receipt is missing its canonical section frame")
        encoded_bytes += receipt["encoded_bytes"]
        if encoded_bytes > 64 << 20:
            raise ValueError("combined graph receipt encoding exceeds its byte bound")
        receipts[section] = {name: receipt[name] for name in (
            "sha256", "rows", "visits", "encoded_bytes",
        )}
    return receipts, coverage or {}


def match_required_sections(first, second, required_sections):
    return {name: name in first and first[name] == second.get(name)
            for name in sorted(required_sections)}


REQUIRED_SECTIONS = {
    "query": ("loading_query_edges",),
    "cquery": (
        "configurations", "retained_configured_edges", "selected_filtered_topology",
        "selected_provider_identities", "selected_rules_rust_crate_fields",
        "selected_output_group_roots", "provider_artifact_depsets", "selected_native_default_payloads",
    ),
    "aquery": ("configurations", "aquery_declarations", "aquery_action_fields"),
}
REQUIRED_COVERAGE = {
    "query": (),
    "cquery": (
        "provider_payloads_unprojected", "native_default_auxiliary_unprojected",
        "native_default_artifact_provenance_unprojected", "native_default_wrappers_unprojected",
    ),
    "aquery": (
        "input_roles_unprojected", "extra_cpp_input_sources_unprojected",
        "spawn_recipe_details_unprojected", "inherited_environment_values_unprojected",
        "spawn_resources_unprojected", "manifest_contents_unprojected",
        "build_info_callbacks_unprojected", "other_action_fields_unprojected",
    ),
}
NONEMPTY = {
    "query": ("loading_query_edges",),
    "cquery": ("selected_filtered_topology", "selected_rules_rust_crate_fields"),
    "aquery": ("aquery_declarations",),
}


def compare_graph_evidence(verb, first, second):
    left_sections, left_coverage = first
    right_sections, right_coverage = second
    required_sections = set(REQUIRED_SECTIONS[verb])
    required_counts = set(REQUIRED_COVERAGE[verb])
    matches = match_required_sections(left_sections, right_sections, required_sections)
    complete = all(
        set(sections) == required_sections and set(coverage) == required_counts
        and not any(coverage.values())
        and all(sections.get(name, {}).get("rows", 0) > 0 for name in NONEMPTY[verb])
        for sections, coverage in (first, second)
    )
    return {"sections": matches, "coverage_complete": complete,
            "matches": complete and all(matches.values())}
