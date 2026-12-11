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
    "aquery": (
        "configurations", "aquery_declarations", "aquery_action_fields", "aquery_authored_args",
    ),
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


def decode_omission_samples(stderr, verb):
    """Read bounded optional hints independently of qualification."""
    record = None
    for line in BytesIO(stderr):
        if not line.startswith(b'{"slug_graph_omissions":'):
            continue
        if record is not None or len(line) > 8 << 10:
            raise ValueError("duplicate or oversized graph omission diagnostics")
        envelope = json.loads(line, object_pairs_hook=_unique_object)
        if not isinstance(envelope, dict) or set(envelope) != {"slug_graph_omissions"}:
            raise ValueError("invalid graph omission envelope")
        record = envelope["slug_graph_omissions"]
        keys = {"version", "verb", "samples"}
        if verb == "cquery":
            keys.add("oversize_identity_skipped")
        if (not isinstance(record, dict) or set(record) != keys
                or type(record.get("version")) is not int or record["version"] != 1
                or record.get("verb") != verb or verb not in ("cquery", "aquery")):
            raise ValueError("invalid graph omission schema")
        samples = record["samples"]
        if (not isinstance(samples, list) or len(samples) > (6 if verb == "cquery" else 10)
                or any(not isinstance(sample, dict) for sample in samples)):
            raise ValueError("invalid graph omission sample count")
        if verb == "cquery" and type(record["oversize_identity_skipped"]) is not bool:
            raise ValueError("invalid configured omission bound")
        for row in samples:
            if (not isinstance(row.get("reason"), str)
                    or not re.fullmatch(r"[a-z][a-z0-9_]{0,47}", row["reason"])):
                raise ValueError("invalid graph omission reason")
            if verb == "cquery":
                _validate_provider_omission(row)
            else:
                _validate_action_omission(row)
    return record


def _validate_provider_omission(row):
    kind = row.get("kind")
    names = ("name", "source") if kind == "user" else ("name",)
    if (set(row) != {"node", "slot", "kind", "reason", *names} or kind not in ("user", "builtin")
            or type(row["node"]) is not int or not 0 <= row["node"] < 32_768
            or type(row["slot"]) is not int or not 0 <= row["slot"] < 440_000
            or any(not isinstance(row[key], str) for key in names)
            or sum(len(row[key].encode()) for key in names) > 160):
        raise ValueError("invalid configured provider omission")


def _validate_action_omission(row):
    whole = ("field_receipt_refusal", "authored_args_refusal")
    if (set(row) != {"category", "ordinal", "family", "reason"}
            or row["category"] not in (*REQUIRED_COVERAGE["aquery"], *whole)):
        raise ValueError("invalid action omission category")
    ordinal, family = row["ordinal"], row["family"]
    if ordinal is None and family is None and row["category"] in whole:
        return
    if (type(ordinal) is not int or not 0 <= ordinal < 8192 or not isinstance(family, str)
            or not re.fullmatch(r"[A-Za-z][A-Za-z0-9_]{0,47}", family)):
        raise ValueError("invalid action omission coordinate")
