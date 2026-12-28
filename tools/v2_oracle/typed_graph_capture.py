"""Decode bounded versioned graph receipts from accepted public commands."""
from __future__ import annotations

from io import BytesIO
import json
import re

DIGEST_PREFIX = b'{"slug_graph_receipt":'
COVERAGE_PREFIX = b'{"slug_graph_coverage":'
REFUSAL_PREFIX = b'{"slug_graph_receipt_refusal":'
NO_CONFIG_PREFIX = b'{"slug_cquery_no_config":'
CQUERY_REFUSAL_COVERAGE = "configured_graph_receipt_unprojected"
CACHE_RUSTC_PARAMETER_PREFIX = b'{"slug_cache_rustc_parameter_projection":'
RUSTC_PARAMETER_PREFIX = b'{"slug_rustc_parameter_projection":'
RUSTC_PARAMETER_COVERAGE_PREFIX = b'{"slug_rustc_parameter_coverage":'
RUSTC_CRATE_ROOT_PREFIX = b'{"slug_rustc_crate_root_projection":'
RUSTC_PARAMETER_REFUSALS = {
    "selected_rustc_missing", "ambiguous_selected_rustc", "segment_offsets_unavailable",
    "forced_multiline_unavailable", "action_count_mismatch",
}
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
    sections, coverage, _ = decode_graph_sidecar(stderr, verb)
    return sections, coverage


def decode_graph_sidecar(stderr, verb):
    if verb not in ("query", "cquery", "aquery"):
        raise ValueError("invalid graph receipt verb")
    receipts = {}
    coverage = None
    refusal = None
    bytes_seen = 0
    encoded_bytes = 0
    aquery_required_visits = aquery_total_visits = 0
    for line in BytesIO(stderr):
        if not line.startswith((DIGEST_PREFIX, COVERAGE_PREFIX, REFUSAL_PREFIX)):
            continue
        bytes_seen += len(line)
        if (bytes_seen > MAX_RECEIPT_BYTES
                or line.startswith(DIGEST_PREFIX) and len(receipts) == MAX_SECTIONS):
            raise ValueError("graph receipt exceeds the section or byte bound")
        if line.startswith(REFUSAL_PREFIX) and len(line) > 1024:
            raise ValueError("oversized graph receipt refusal")
        envelope = json.loads(line, object_pairs_hook=_unique_object)
        if line.startswith(REFUSAL_PREFIX):
            if (refusal is not None or verb != "cquery"
                    or set(envelope) != {"slug_graph_receipt_refusal"}):
                raise ValueError("duplicate or invalid graph receipt refusal")
            refusal = envelope["slug_graph_receipt_refusal"]
            if (not isinstance(refusal, dict) or set(refusal) != {"version", "verb", "message"}
                    or type(refusal["version"]) is not int or refusal["version"] != 1
                    or refusal["verb"] != verb or not isinstance(refusal["message"], str)
                    or not refusal["message"]):
                raise ValueError("invalid graph receipt refusal schema")
            continue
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
        authored_aquery = verb == "aquery" and section == "aquery_authored_args"
        visit_limit = 8_000_000 if authored_aquery else 2_000_000
        for name, limit in (("rows", 2_000_000), ("visits", visit_limit), ("encoded_bytes", 64 << 20)):
            count = receipt[name]
            if type(count) is not int or not 0 <= count <= limit:
                raise ValueError("graph receipt count exceeds its bound")
        if receipt["encoded_bytes"] == 0:
            raise ValueError("graph receipt is missing its canonical section frame")
        if verb == "aquery":
            aquery_total_visits += receipt["visits"]
            if not authored_aquery:
                aquery_required_visits += receipt["visits"]
            if aquery_required_visits > 2_000_000 or aquery_total_visits > 8_000_000:
                raise ValueError("combined Aquery receipt visits exceed their bound")
        encoded_bytes += receipt["encoded_bytes"]
        if encoded_bytes > 64 << 20:
            raise ValueError("combined graph receipt encoding exceeds its byte bound")
        receipts[section] = {name: receipt[name] for name in (
            "sha256", "rows", "visits", "encoded_bytes",
        )}
    coverage = coverage or {}
    if CQUERY_REFUSAL_COVERAGE in coverage:
        if coverage[CQUERY_REFUSAL_COVERAGE] != 1 or refusal is None:
            raise ValueError("configured receipt refusal is missing or inconsistent")
    elif refusal is not None:
        raise ValueError("configured receipt refusal lacks its incomplete coverage")
    return receipts, coverage, refusal


def slug_cquery_no_config_witness(stderr):
    """Read one full token reported by the selected native configuration."""
    token = None
    for line in BytesIO(stderr):
        if not line.startswith(NO_CONFIG_PREFIX):
            continue
        if len(line) > 192 or token is not None:
            raise ValueError("duplicate or oversized Slug NoConfig witness")
        envelope = json.loads(line, object_pairs_hook=_unique_object)
        if not isinstance(envelope, dict) or set(envelope) != {"slug_cquery_no_config"}:
            raise ValueError("invalid Slug NoConfig witness envelope")
        row = envelope["slug_cquery_no_config"]
        if (not isinstance(row, dict) or set(row) != {"version", "configuration"}
                or type(row["version"]) is not int or row["version"] != 1
                or not isinstance(row["configuration"], str)
                or re.fullmatch(r"slugcfg-v2:[0-9a-f]{64}", row["configuration"]) is None):
            raise ValueError("invalid Slug NoConfig witness schema")
        token = row["configuration"].encode("ascii")
    return token


def decode_aquery_requested_roots(stderr, declarations):
    key = "slug_aquery_requested_roots"
    prefix = b'{"slug_aquery_requested_roots":'
    record = None
    for line in BytesIO(stderr):
        if line.startswith(prefix):
            if record is not None or len(line) > 192 + 128 * 67:
                raise ValueError("duplicate or oversized Aquery requested roots witness")
            record = line
    if record is None:
        return None, None
    envelope = json.loads(record, object_pairs_hook=_unique_object)
    if not isinstance(envelope, dict) or set(envelope) != {key}:
        raise ValueError("invalid Aquery requested roots envelope")
    row = envelope[key]
    fields = {"version", "declarations_sha256"}
    if (not isinstance(row, dict) or type(row.get("version")) is not int or row["version"] != 1
            or declarations is None or not isinstance(row.get("declarations_sha256"), str)
            or SHA256.fullmatch(row["declarations_sha256"]) is None
            or row["declarations_sha256"] != declarations.get("sha256")):
        raise ValueError("Aquery requested roots lack their exact declaration commitment")
    if set(row) == fields | {"refusal"}:
        refusal = row["refusal"]
        if not isinstance(refusal, str) or refusal not in {
            "invalid_section", "field_order", "sequence_length", "row_limit", "visit_limit",
            "byte_limit", "depth_limit", "unsupported_field", "coalesced_producer",
            "residual_unavailable", "coupled_runfiles",
        }:
            raise ValueError("invalid Aquery requested roots refusal")
        return None, refusal
    commitments = row.get("commitments")
    if (set(row) != fields | {"commitments"} or not isinstance(commitments, list)
            or not 0 < len(commitments) <= 128
            or any(not isinstance(value, str) or SHA256.fullmatch(value) is None for value in commitments)
            or len(set(commitments)) != len(commitments)):
        raise ValueError("invalid Aquery requested root commitments")
    return tuple(commitments), None


def decode_aquery_prerequisites(stderr, declarations, action_limit):
    key = "slug_aquery_prerequisites"
    prefix = b'{"slug_aquery_prerequisites":'
    record = None
    for line in BytesIO(stderr):
        if line.startswith(prefix):
            if record is not None or len(line) > 256:
                raise ValueError("duplicate or oversized Aquery prerequisite witness")
            record = line
    if record is None:
        return None
    envelope = json.loads(record, object_pairs_hook=_unique_object)
    if not isinstance(envelope, dict) or set(envelope) != {key}:
        raise ValueError("invalid Aquery prerequisite envelope")
    row = envelope[key]
    if (not isinstance(row, dict) or set(row) != {"version", "declarations_sha256", "count", "sha256"}
            or type(row["version"]) is not int or row["version"] != 1
            or declarations is None or not isinstance(row["declarations_sha256"], str)
            or SHA256.fullmatch(row["declarations_sha256"]) is None
            or row["declarations_sha256"] != declarations.get("sha256")):
        raise ValueError("Aquery prerequisites lack their exact declaration commitment")
    if (type(row["count"]) is not int or not 0 < row["count"] <= action_limit
            or not isinstance(row["sha256"], str) or SHA256.fullmatch(row["sha256"]) is None):
        raise ValueError("invalid Aquery prerequisite commitment")
    return row["count"], row["sha256"]


def decode_cache_rustc_parameter_projection(stderr, declarations, prerequisites):
    key = "slug_cache_rustc_parameter_projection"
    row = None
    for line in BytesIO(stderr):
        if not line.startswith(CACHE_RUSTC_PARAMETER_PREFIX):
            continue
        if row is not None or not 0 < len(line) <= MAX_RECEIPT_BYTES:
            raise ValueError("duplicate or oversized cache Rustc projection")
        envelope = json.loads(line, object_pairs_hook=_unique_object)
        if not isinstance(envelope, dict) or set(envelope) != {key}:
            raise ValueError("invalid cache Rustc projection envelope")
        row = envelope[key]
        if not isinstance(row, dict):
            raise ValueError("invalid cache Rustc projection")
    if row is None:
        raise ValueError("missing cache Rustc projection")

    fields = {"version", "owner", "configuration", "action_count", "action", "local",
              "producer_sha256", "declarations_sha256", "prerequisite_count", "prerequisite_sha256",
              "primary", "path", "argument", "digest", "lines", "argv_sha256", "outputs"}
    if (set(row) != fields or type(row["version"]) is not int or row["version"] != 1
            or row["owner"] != "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2"
            or not isinstance(row["configuration"], str)
            or re.fullmatch(r"slugcfg-v2:[0-9a-f]{64}", row["configuration"]) is None
            or any(type(row[name]) is not int for name in ("action_count", "action", "local", "prerequisite_count"))
            or not 0 <= row["local"] <= row["action"] < row["action_count"] <= 8192
            or not 0 < row["prerequisite_count"] <= 4096
            or not isinstance(declarations, dict)
            or type(declarations.get("rows")) is not int or 2 * row["action_count"] > declarations["rows"]
            or row["declarations_sha256"] != declarations.get("sha256")
            or (row["prerequisite_count"], row["prerequisite_sha256"]) != prerequisites
            or any(not isinstance(row[name], str) or SHA256.fullmatch(row[name]) is None
                   for name in ("producer_sha256", "declarations_sha256", "prerequisite_sha256", "argv_sha256"))):
        raise ValueError("cache Rustc projection lacks its exact declaration and prerequisite identity")

    prefix = "bazel-out/" + row["configuration"].replace(":", "-", 1) + "/bin/"
    outputs = row["outputs"]
    if (not isinstance(outputs, list) or not 0 < len(outputs) <= 64
            or any(not isinstance(path, str) or not path.startswith(prefix)
                   or len(path) > 1024 or not re.fullmatch(r"[a-zA-Z0-9_./-]+", path)
                   or any(part in ("", ".", "..") for part in path.split("/"))
                   for path in outputs)
            or len(set(outputs)) != len(outputs)
            or row["primary"] != outputs[0] or row["path"] != outputs[0] + "-0.params"
            or row["path"] in outputs
            or type(row["argument"]) is not int or not 0 < row["argument"] < 65_536
            or type(row["lines"]) is not int or not 0 < row["lines"] <= 65_536
            or not isinstance(row["digest"], str)
            or not re.fullmatch(r"[0-9a-f]{64}/[1-9][0-9]{0,6}", row["digest"])
            or int(row["digest"].split("/")[1]) > 4 << 20):
        raise ValueError("invalid cache Rustc File roster or forced parameter")
    return row


def decode_cache_rustc_stage1_projection_packet(value, link):
    # Verify the paired analysis render's selected cache Rustc declaration.
    # The accepted Build and live CAS witness remain separate obligations.
    if (type(value) is dict and set(value) == {"status", "reason"}
            and value["status"] == "open" and type(value["reason"]) is str and value["reason"] in {
                "render_unavailable", "terminal_section_invalid",
                "terminal_packet_invalid", "terminal_projection_unavailable",
            }):
        return {"matched": False, "reason": value["reason"]}
    if (type(value) is not dict or set(value) != {"status", "packet"}
            or value["status"] != "projection_only"
            or type(value["packet"]) is not list or len(value["packet"]) != 3):
        raise ValueError("invalid cache Rustc projection packet")
    prefixes = (DIGEST_PREFIX, b'{"slug_aquery_prerequisites":', CACHE_RUSTC_PARAMETER_PREFIX)
    sizes = (512, 256, MAX_RECEIPT_BYTES)
    lines = []
    for line, prefix, limit in zip(value["packet"], prefixes, sizes, strict=True):
        if type(line) is not str or "\n" in line or "\r" in line:
            raise ValueError("invalid cache Rustc terminal packet line")
        raw = line.encode("ascii") + b"\n"
        if len(raw) > limit or not raw.startswith(prefix):
            raise ValueError("invalid cache Rustc terminal packet line")
        lines.append(raw)
    stderr = b"".join(lines)
    sections, coverage, refusal = decode_graph_sidecar(stderr, "aquery")
    if set(sections) != {"aquery_declarations"} or coverage or refusal is not None:
        raise ValueError("invalid cache Rustc terminal declaration")
    declarations = sections["aquery_declarations"]
    prerequisites = decode_aquery_prerequisites(stderr, declarations, 4096)
    projection = decode_cache_rustc_parameter_projection(stderr, declarations, prerequisites)
    if (type(link) is not dict or link.get("matched") is not True
            or link.get("scope") != "cache_rustc_same_render_parameter"
            or type(link.get("slug_action")) is not int
            or link["slug_action"] != projection["action"]
            or any(link.get(key) != projection[key] for key in (
                "declarations_sha256", "configuration", "primary", "path", "digest", "argv_sha256",
            ))
            or any(type(link.get(key)) is not int or link[key] != projection[key]
                   for key in ("argument", "lines"))):
        return {"matched": False, "reason": "paired_parameter_projection_differs"}
    return {"matched": True, "scope": "cache_rustc_stage1_projection", "projection": projection}


def decode_rustc_parameter_projection(stderr):
    record = None
    for line in BytesIO(stderr):
        if line.startswith((RUSTC_PARAMETER_PREFIX, RUSTC_PARAMETER_COVERAGE_PREFIX)):
            if record is not None or len(line) > MAX_RECEIPT_BYTES:
                raise ValueError("duplicate or oversized Rustc parameter projection")
            record = line
    if record is None:
        raise ValueError("missing Rustc parameter projection")
    envelope = json.loads(record, object_pairs_hook=_unique_object)
    if set(envelope) == {"slug_rustc_parameter_coverage"}:
        status = envelope["slug_rustc_parameter_coverage"]
        if (not isinstance(status, dict) or set(status) != {"version", "reason"}
                or type(status["version"]) is not int or status["version"] != 1
                or not isinstance(status["reason"], str)
                or status["reason"] not in RUSTC_PARAMETER_REFUSALS):
            raise ValueError("malformed Rustc parameter projection coverage")
        raise ValueError(f'Rustc parameter projection unavailable: {status["reason"]}')
    if set(envelope) != {"slug_rustc_parameter_projection"}:
        raise ValueError("invalid Rustc parameter projection envelope")
    row = envelope["slug_rustc_parameter_projection"]
    if (not isinstance(row, dict)
            or set(row) != {"version", "primary", "path", "argument", "digest", "lines", "argv_sha256"}
            or type(row["version"]) is not int or row["version"] != 1
            or not isinstance(row["primary"], str)
            or not re.fullmatch(r"bazel-out/[A-Za-z0-9_.-]+/bin/app/slug_cli_v2/slug", row["primary"])
            or len(row["primary"]) > 1024 or row["primary"].split("/")[1] in (".", "..")
            or row["path"] != f'{row["primary"]}-0.params'
            or not isinstance(row["digest"], str)
            or not re.fullmatch(r"[0-9a-f]{64}/[1-9][0-9]{0,6}", row["digest"])
            or int(row["digest"].split("/")[1]) > 4 << 20
            or type(row["argument"]) is not int or not 0 < row["argument"] < 65_536
            or type(row["lines"]) is not int or not 0 < row["lines"] <= 65_536
            or not isinstance(row["argv_sha256"], str) or not SHA256.fullmatch(row["argv_sha256"])):
        raise ValueError("malformed Rustc parameter projection")
    return row


def decode_rustc_crate_root_projection(stderr, declaration, parameter):
    record = None
    for line in BytesIO(stderr):
        if line.startswith(RUSTC_CRATE_ROOT_PREFIX):
            if record is not None or len(line) > 1024:
                raise ValueError("duplicate or oversized Rustc crate-root projection")
            record = line
    if record is None:
        return None
    envelope = json.loads(record, object_pairs_hook=_unique_object)
    if set(envelope) != {"slug_rustc_crate_root_projection"}:
        raise ValueError("invalid Rustc crate-root projection envelope")
    row = envelope["slug_rustc_crate_root_projection"]
    if (
        not isinstance(row, dict)
        or set(row) != {
            "version", "action_count", "action", "producer", "output", "argument",
            "param_digest", "first_word_digest", "declarations_sha256",
        }
        or type(row["version"]) is not int or row["version"] != 1
        or type(row["action_count"]) is not int or not 2 <= row["action_count"] <= 8192
        or any(type(row[key]) is not int or not 0 <= row[key] < row["action_count"]
               for key in ("action", "producer"))
        or row["action"] == row["producer"]
        or type(row["output"]) is not int or row["output"] != 0
        or type(row["argument"]) is not int
        or not isinstance(row["declarations_sha256"], str)
        or not SHA256.fullmatch(row["declarations_sha256"])
        or not isinstance(row["first_word_digest"], str)
        or not re.fullmatch(r"[0-9a-f]{64}/[1-9][0-9]{0,3}", row["first_word_digest"])
    ):
        raise ValueError("malformed Rustc crate-root projection")
    if (
        declaration is None
        or row["declarations_sha256"] != declaration["sha256"]
        # Each action writes two rows. Further Runfiles DAG rows are not actions.
        or 2 * row["action_count"] > declaration["rows"]
    ):
        raise ValueError("Rustc crate-root declaration binding differs")
    if (
        parameter is None
        or row["argument"] != parameter["argument"]
        or row["param_digest"] != parameter["digest"]
    ):
        raise ValueError("Rustc crate-root parameter binding differs")
    first_word_bytes = int(row["first_word_digest"].split("/")[1])
    if (
        first_word_bytes > 4096
        or first_word_bytes + parameter["lines"] > int(parameter["digest"].split("/")[1])
    ):
        raise ValueError("Rustc crate-root first word exceeds its bound")
    return row


def rustc_parameter_matches(projection, witness):
    return (
        isinstance(projection, dict) and isinstance(witness, dict)
        and witness.get("is_executable") is True
        and all(key in projection and projection[key] == witness.get(key) for key in (
            "primary", "path", "argument", "digest", "lines", "argv_sha256",
        ))
    )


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


# Wire order of the authored_blocker_groups.single array.
_AQUERY_AUTHORED_COUNT_KEYS = (
    "file_depset_origin_unknown", "empty_depset_origin_unknown", "string_depset",
    "integer_depset", "other_depset", "map_each_sequence", "map_each_depset",
    "workspace_status_argument",
)


# Wire order of map_each_depset_only.cargo.dispositions.
_AQUERY_CARGO_MANIFEST_DISPOSITIONS = (
    "recipe_shape", "mapper_shape", "operand_shape", "input_shape", "slot_limit",
    "missing", "ambiguous", "root_node", "root_occurrence", "child_node", "child_occurrence",
)


def _validate_cpp_owner_progress(progress):
    counts = ("primary", "queued", "attempted", "closed", "open")
    keys = {*counts, "first_refusal"}
    if (not isinstance(progress, dict) or set(progress) - {"first_function"} != keys
            or any(type(progress[key]) is not int or not 0 <= progress[key] <= 8192 for key in counts)):
        raise ValueError("invalid C++ owner progress")
    primary, queued, attempted, closed, open_rows = (progress[key] for key in counts)
    if not 0 < primary + queued <= 8192 or not closed + open_rows <= attempted <= queued:
        raise ValueError("invalid C++ owner progress counts")
    refusal = progress["first_refusal"]
    if "first_function" in progress:
        _validate_cpp_function_refusal(progress["first_function"], open_rows, refusal)
    completed = closed + open_rows
    if refusal is None:
        if not completed == attempted == queued:
            raise ValueError("missing C++ owner first refusal")
        return
    if (not isinstance(refusal, dict) or set(refusal) != {"ordinal", "phase", "reason"}
            or type(refusal["ordinal"]) is not int or not 0 <= refusal["ordinal"] < 8192
            or not isinstance(refusal["phase"], str) or not isinstance(refusal["reason"], str)):
        raise ValueError("invalid C++ owner first refusal")
    phase, reason = refusal["phase"], refusal["reason"]
    if phase == "authored_receipt":
        valid = queued > 0 and attempted == 0 and reason == "unavailable"
    else:
        reasons = {
            "invalid_section", "field_order", "sequence_length", "row_limit",
            "visit_limit", "byte_limit", "depth_limit", "unsupported_field",
        }
        valid = (
            completed + 1 == attempted <= refusal["ordinal"] + 1
            and ((phase == "producer_binding" and reason == "unsupported_field")
                 or (phase in {"frame", "context", "definitions", "frozen_aliases"} and reason in reasons))
        )
    if not valid:
        raise ValueError("invalid C++ owner refusal phase or counts")


def _validate_cpp_function_refusal(trace, open_rows, frame_refusal):
    if not open_rows or type(trace) is not list or len(trace) != 12:
        raise ValueError("invalid C++ function refusal")
    ordinal, definition, reason, domain, original, start, end, params, captures, globals_, deps, source = trace
    reasons = {
        "signature", "original_slot", "owner_domain", "definition", "environment", "source_pin",
        "dependencies", "owner_limit", "owner_witness", "source_limit", "source_witness",
    }
    domains = {"bzl_load", "configured_rule", "configured_aspect"}
    if (type(ordinal) is not int or not 0 <= ordinal < 8192
            or type(definition) is not int or not 0 <= definition < 4096
            or not isinstance(reason, str) or reason not in reasons
            or not isinstance(domain, str) or domain not in domains
            or type(original) is not bool
            or any(type(n) is not int or not 0 <= n < 2**32 for n in (start, end, params, captures, globals_))
            or end < start
            or deps is not None and (type(deps) is not int or not 0 <= deps < 2**32)
            or source is not None and (not isinstance(source, str) or not re.fullmatch(r"[0-9a-f]{64}", source))
            or frame_refusal is not None and (
                not isinstance(frame_refusal, dict)
                or type(frame_refusal.get("ordinal")) is not int
                or ordinal >= frame_refusal["ordinal"]
            )):
        raise ValueError("invalid C++ function refusal")
    if (reason == "original_slot" and original
            or reason not in {"signature", "original_slot"} and not original
            or reason == "owner_domain" and domain == "bzl_load"
            or reason not in {"signature", "original_slot", "owner_domain"} and domain != "bzl_load"):
        raise ValueError("inconsistent C++ function refusal")


def _validate_prerequisite_balances(record):
    balances = record["prerequisite_capture_balances"]
    phase = record.get("prerequisite_capture_phase")
    entered = {None: 3, "walk": 1, "fingerprint": 2, "family": 2, "provider": 2,
               "sort": 3, "envelope": 3}.get(phase) if isinstance(phase, str) or phase is None else None
    if (entered is None or type(balances) is not list or len(balances) != 4
            or any(row is not None for row in balances[entered:3])
            or (phase is None) != ("prerequisite_capture_refusal" not in record)):
        raise ValueError("invalid prerequisite phase balances")
    previous = (8_000_000, 64 << 20)
    for row in (*balances[:entered], balances[3]):
        if (type(row) is not list or len(row) != 2
                or any(type(value) is not int or not 0 <= value <= limit
                       for value, limit in zip(row, previous))):
            raise ValueError("invalid prerequisite phase balances")
        previous = row
    if phase is not None:
        settlement = record.get("prerequisite_capture_settlement")
        if settlement is None:
            raise ValueError("missing prerequisite settlement budget")
        offered_visits, offered_bytes, required_visits, required_bytes = settlement
        if balances[0] != [offered_visits - required_visits, offered_bytes - required_bytes]:
            raise ValueError("inconsistent prerequisite walk entry balance")


def _validate_build_info_terminal_reference(progress, refusals):
    counts = ("eligible", "attempted", "written", "exact_descriptor_hits", "exact_descriptor_refusals")
    limits = {"work": 2_000_000, "first_refused_body_work": 262_144}
    if type(progress) is not dict or set(progress) != {*counts, *limits}:
        raise ValueError("invalid BuildInfo terminal reference schema")
    if any(type(progress[key]) is not int or not 0 <= progress[key] <= 512 for key in counts):
        raise ValueError("invalid BuildInfo terminal reference counts")
    for key, limit in limits.items():
        row = progress[key]
        if (type(row) is not list or len(row) != 2
                or any(type(value) is not int or not 0 <= value <= limit for value in row)):
            raise ValueError("invalid BuildInfo terminal reference work")
    eligible, attempted, written, hits, exact_refusals = (progress[key] for key in counts)
    offered, charged = progress["work"]
    before, after = progress["first_refused_body_work"]
    if (not eligible or attempted > eligible or max(written, hits) > attempted
            or exact_refusals > min(hits, attempted - written)
            or hits - exact_refusals > written
            or not 2 * attempted <= charged <= offered or bool(charged) != bool(attempted)
            or after > before or eligible - written > refusals.get("build_info_original_budget", 0)):
        raise ValueError("inconsistent BuildInfo terminal reference")


def decode_cquery_build_info_terminal_reference_marker(stdout):
    marker = b"SLUG_CQUERY_BUILD_INFO_TERMINAL_REFERENCE "
    rows = [line[len(marker):] for line in stdout.splitlines() if line.startswith(marker)]
    if len(rows) != 1 or len(rows[0]) > 224:
        raise ValueError("expected one bounded ordinary BuildInfo terminal reference")
    row = json.loads(rows[0])
    if row is None:
        return None
    if (type(row) is not list or len(row) != 2
            or type(row[0]) is not int or not 0 <= row[0] <= 32_768):
        raise ValueError("invalid ordinary BuildInfo terminal reference")
    omitted, progress = row
    _validate_build_info_terminal_reference(progress, {"build_info_original_budget": omitted})
    return {"remaining_original_budget": omitted, "terminal_reference": progress}


def decode_omission_samples(stderr, verb):
    """Read bounded optional hints independently of qualification."""
    record = None
    for line in BytesIO(stderr):
        if not line.startswith(b'{"slug_graph_omissions":'):
            continue
        max_bytes = (48 if verb == "cquery" else 8) << 10
        if record is not None or len(line) > max_bytes:
            raise ValueError("duplicate or oversized graph omission diagnostics")
        envelope = json.loads(line, object_pairs_hook=_unique_object)
        if not isinstance(envelope, dict) or set(envelope) != {"slug_graph_omissions"}:
            raise ValueError("invalid graph omission envelope")
        record = envelope["slug_graph_omissions"]
        keys = {"version", "verb", "samples"}
        if verb == "aquery" and isinstance(record, dict) and "cpp_owner" in record:
            keys.add("cpp_owner")
        if verb == "aquery" and isinstance(record, dict) and "prerequisite_capture_refusal" in record:
            keys.add("prerequisite_capture_refusal")
            reason = record["prerequisite_capture_refusal"]
            if not isinstance(reason, str) or reason not in {
                "invalid_section", "field_order", "sequence_length", "row_limit",
                "visit_limit", "byte_limit", "depth_limit", "unsupported_field",
                "residual_unavailable",
            }:
                raise ValueError("invalid prerequisite capture refusal")
            if "prerequisite_capture_phase" in record:
                keys.add("prerequisite_capture_phase")
                phase = record["prerequisite_capture_phase"]
                if (not isinstance(phase, str) or phase not in {
                    "capture", "residual", "seeds", "settlement", "walk",
                    "fingerprint", "family", "provider", "sort", "envelope",
                } or (phase == "residual") != (reason == "residual_unavailable")):
                    raise ValueError("invalid prerequisite capture phase")
        if verb == "aquery" and isinstance(record, dict) and "prerequisite_capture_settlement" in record:
            keys.add("prerequisite_capture_settlement")
            settlement = record["prerequisite_capture_settlement"]
            phase = record.get("prerequisite_capture_phase")
            reason = record.get("prerequisite_capture_refusal")
            # Two million receipt visits plus the 128 seed words on the quote.
            limits = (8_000_000, 64 << 20, 2_000_128, (56 << 20) + 1024)
            if (type(settlement) is not list or len(settlement) != len(limits)
                    or any(type(value) is not int or not 0 <= value <= limit
                           for value, limit in zip(settlement, limits))
                    or phase in (None, "capture", "residual", "seeds")):
                raise ValueError("invalid prerequisite settlement budget")
            offered_visits, offered_bytes, required_visits, required_bytes = settlement
            if phase == "settlement":
                consistent = (reason == "unsupported_field"
                              or reason == "visit_limit" and required_visits > offered_visits
                              or reason == "byte_limit" and required_visits <= offered_visits
                              and required_bytes > offered_bytes)
            else:
                consistent = required_visits <= offered_visits and required_bytes <= offered_bytes
            if not consistent:
                raise ValueError("inconsistent prerequisite settlement budget")
        if verb == "aquery" and isinstance(record, dict) and "prerequisite_capture_balances" in record:
            keys.add("prerequisite_capture_balances")
            _validate_prerequisite_balances(record)
        if verb == "aquery" and isinstance(record, dict) and "prerequisite_provider_membership" in record:
            keys.add("prerequisite_provider_membership")
            membership = record["prerequisite_provider_membership"]
            if (not isinstance(membership, list) or len(membership) != 2
                    or any(type(count) is not int or not 0 <= count <= 2_000_000 for count in membership)
                    or not 1 <= sum(membership) <= 2_000_000):
                raise ValueError("invalid prerequisite provider membership counts")
        if verb == "cquery":
            keys.add("oversize_identity_skipped")
            if isinstance(record, dict):
                keys |= {
                    "proof_work", "late_rust_shape", "build_info_original_budget_causes",
                    "build_info_terminal_reference", "terminal_shapes",
                    *_CONFIGURED_PROVIDER_REFUSALS,
                } & record.keys()
        if isinstance(record, dict) and "counts" in record:
            keys.add("counts")
            if verb == "aquery" and "authored_blocker_groups" in record:
                keys.add("authored_blocker_groups")
                if "map_each_depset_only" in record:
                    keys.add("map_each_depset_only")
                if "rustc_mixed_file_shapes" in record:
                    keys.add("rustc_mixed_file_shapes")
        if (not isinstance(record, dict) or set(record) != keys
                or type(record.get("version")) is not int or record["version"] != 1
                or record.get("verb") != verb or verb not in ("cquery", "aquery")):
            raise ValueError("invalid graph omission schema")
        samples = record["samples"]
        if (not isinstance(samples, list) or len(samples) > (6 if verb == "cquery" else 10)
                or any(not isinstance(sample, dict) for sample in samples)):
            raise ValueError("invalid graph omission sample count")
        if verb == "cquery":
            if type(record["oversize_identity_skipped"]) is not bool:
                raise ValueError("invalid configured omission bound")
            if "proof_work" in record:
                phases = ("before_cc", "before_dep_info", "after_source_targets")
                proof = record["proof_work"]
                if not isinstance(proof, dict) or set(proof) != set(phases):
                    raise ValueError("invalid configured proof work phases")
                previous = [0, 0, 0]
                for phase in phases:
                    row = proof[phase]
                    if (not isinstance(row, list) or len(row) != 3
                            or any(type(count) is not int or not earlier <= count <= limit
                                   for count, earlier, limit in zip(row, previous, (262_144, 65_536, 4_096)))):
                        raise ValueError("invalid configured proof work usage")
                    previous = row
            if "counts" in record:
                _validate_provider_omission_counts(record["counts"], record["oversize_identity_skipped"])
            elif len(line) > 8 << 10:
                raise ValueError("oversized legacy graph omission diagnostics")
            if "late_rust_shape" in record:
                _validate_late_rust_shape(record["late_rust_shape"], record.get("proof_work"))
            untracked = sum(
                _validate_configured_provider_refusals(key, record[key], record.get("counts"))
                for key in _CONFIGURED_PROVIDER_REFUSALS if key in record
            )
            if untracked and untracked > record["counts"]["outside_slots"]:
                raise ValueError("configured provider refusals exceed untracked omissions")
            if "terminal_shapes" in record:
                dep_other = record.get("dep_info_refusals", {}).get("other", 0)
                _validate_terminal_shapes(record["terminal_shapes"], dep_other)
            if "build_info_original_budget_causes" in record:
                causes = record["build_info_original_budget_causes"]
                total = record.get("build_info_refusals", {}).get("build_info_original_budget", 0)
                if (not isinstance(causes, list) or len(causes) != 6
                        or any(type(count) is not int or not 0 <= count <= total for count in causes)
                        or not any(causes) or sum(causes[:4]) > total or sum(causes[4:]) > total):
                    raise ValueError("invalid BuildInfo original budget causes")
            if "build_info_terminal_reference" in record:
                _validate_build_info_terminal_reference(
                    record["build_info_terminal_reference"], record.get("build_info_refusals", {}),
                )
        for row in samples:
            if (not isinstance(row.get("reason"), str)
                    or not re.fullmatch(r"[a-z][a-z0-9_]{0,47}", row["reason"])):
                raise ValueError("invalid graph omission reason")
            if verb == "cquery":
                _validate_provider_omission(row)
            else:
                _validate_action_omission(row)
        if "cpp_owner" in record:
            if any(row["category"] == "field_receipt_refusal" and row["ordinal"] is None
                   for row in samples):
                raise ValueError("C++ owner progress requires committed action fields")
            _validate_cpp_owner_progress(record["cpp_owner"])
        if verb == "aquery" and "counts" in record:
            counts = record["counts"]
            categories = {row["category"] for row in samples}
            if (not isinstance(counts, dict) or set(counts) != set(_AQUERY_AUTHORED_COUNT_KEYS)
                    or any(type(count) is not int or not 0 <= count <= 8192 for count in counts.values())
                    or not 0 < sum(counts.values()) <= 8192
                    or "spawn_recipe_details_unprojected" not in categories
                    or categories & {"field_receipt_refusal", "authored_args_refusal"}):
                raise ValueError("invalid authored recipe omission counts")
            if "authored_blocker_groups" in record:
                groups = record["authored_blocker_groups"]
                if not isinstance(groups, dict) or set(groups) != {"single", "mixed"}:
                    raise ValueError("invalid authored recipe blocker groups")
                single, mixed = groups["single"], groups["mixed"]
                if (not isinstance(single, list) or len(single) != len(_AQUERY_AUTHORED_COUNT_KEYS)
                        or any(type(value) is not int or not 0 <= value <= counts[key]
                               for key, value in zip(_AQUERY_AUTHORED_COUNT_KEYS, single))
                        or type(mixed) is not int or not 0 <= mixed <= 8192
                        or sum(single) + mixed != sum(counts.values())):
                    raise ValueError("authored recipe blocker groups disagree with first counts")
                if "rustc_mixed_file_shapes" in record:
                    # Neither, evaluator only, raw only, both, evaluator-only
                    # subset with a published mapped depset and no other shapes.
                    shapes = record["rustc_mixed_file_shapes"]
                    if (not isinstance(shapes, list) or len(shapes) != 5
                            or any(type(n) is not int or not 0 <= n <= 8192 for n in shapes)
                            or not 0 < sum(shapes[:4]) <= mixed
                            or shapes[4] > shapes[1]):
                        raise ValueError("invalid mixed Rustc File operand census")
                if "map_each_depset_only" in record:
                    census = record["map_each_depset_only"]
                    expected = single[_AQUERY_AUTHORED_COUNT_KEYS.index("map_each_depset")]
                    if (not isinstance(census, dict)
                            or set(census) not in ({"by_family", "other"}, {"by_family", "other", "cargo"})):
                        raise ValueError("invalid mapped depset family census")
                    families, other = census["by_family"], census["other"]
                    if (not isinstance(families, dict) or len(families) > 4
                            or any(not re.fullmatch(r"[A-Za-z][A-Za-z0-9_]{0,47}", name)
                                   or type(n) is not int or not 1 <= n <= 8192
                                   for name, n in families.items())
                            or type(other) is not int or not 0 <= other <= 8192
                            or not 0 < expected == sum(families.values()) + other):
                        raise ValueError("invalid mapped depset family counts")
                    if "cargo" in census:
                        cargo = census["cargo"]
                        base = {"dispositions", "native_only"}
                        if not isinstance(cargo, dict) or set(cargo) not in (
                                base, base | {"operand_proofs"},
                                base | {"operand_proofs", "normalized_operand_proofs"}):
                            raise ValueError("invalid Cargo manifest input census")
                        dispositions, native_only = cargo["dispositions"], cargo["native_only"]
                        if (not isinstance(dispositions, list)
                                or len(dispositions) != len(_AQUERY_CARGO_MANIFEST_DISPOSITIONS)
                                or any(type(n) is not int or not 0 <= n <= 8192 for n in dispositions)
                                or sum(dispositions) != families.get("CargoBuildScriptRun")
                                or type(native_only) is not int
                                or not 0 <= native_only <= sum(dispositions[3:])):
                            raise ValueError("invalid Cargo manifest input counts")
                        if "operand_proofs" in cargo:
                            proofs = cargo["operand_proofs"]
                            if (not isinstance(proofs, list) or len(proofs) != 2
                                    or any(type(n) is not int for n in proofs)
                                    or not 0 <= proofs[1] <= proofs[0] <= sum(dispositions)
                                    or proofs[0] == 0
                                    or proofs[1] > min(sum(dispositions[7:]), sum(dispositions) - native_only)):
                                raise ValueError("invalid Cargo operand proof counts")
                        if "normalized_operand_proofs" in cargo:
                            normalized = cargo["normalized_operand_proofs"]
                            if (not isinstance(normalized, list) or len(normalized) != 3
                                    or any(type(n) is not int for n in normalized)
                                    or not 0 <= normalized[2] <= normalized[1] <= normalized[0]
                                        <= proofs[0] - proofs[1]
                                    or normalized[0] == 0
                                    or proofs[1] + normalized[1] > sum(dispositions) - native_only):
                                raise ValueError("invalid normalized Cargo operand proof counts")
    return record


_CRATE_SHAPE_KEY = "slug_graph_crate_info_shapes"
_CRATE_SHAPE_PREFIX = b'{"slug_graph_crate_info_shapes":'
_CRATE_SHAPE_MAX_BYTES = 2 << 10
_CRATE_SHAPE_MAX_ROWS = 32_768
_CRATE_SHAPE_FIELDS = {"aliases", "compile_data_targets", "deps", "extra_named_deps", "proc_macro_deps"}
_CRATE_SHAPE_KINDS = {
    "absent", "native_empty_dict", "original_empty_dict", "nonempty_dict",
    "native_empty_depset", "original_empty_depset", "target_depset", "label_depset",
    "struct_projection_depset", "other",
}


def decode_crate_info_shapes(stderr, expected_rows, *, diagnostic_only=False):
    """Read the optional fixed census independently of graph qualification."""
    marker = b"\n" + _CRATE_SHAPE_PREFIX
    if stderr.startswith(_CRATE_SHAPE_PREFIX):
        start = 0
    else:
        previous_line = stderr.find(marker)
        if previous_line == -1:
            return None
        start = previous_line + 1
    if stderr.find(marker, start) != -1:
        raise ValueError("duplicate CrateInfo census")
    end = stderr.find(b"\n", start, start + _CRATE_SHAPE_MAX_BYTES + 1)
    if end == -1:
        end = len(stderr)
    if end - start > _CRATE_SHAPE_MAX_BYTES:
        raise ValueError("oversized CrateInfo census")
    try:
        envelope = json.loads(stderr[start:end], object_pairs_hook=_unique_object)
    except RecursionError as error:
        raise ValueError("nested CrateInfo census") from error
    if not isinstance(envelope, dict) or set(envelope) != {_CRATE_SHAPE_KEY}:
        raise ValueError("invalid CrateInfo census envelope")
    record = envelope[_CRATE_SHAPE_KEY]
    carriers = ("original_carriers", "native_carriers")
    keys = {"version", "verb", "fields", *carriers}
    if (not isinstance(record, dict) or set(record) not in (keys, keys | {"build_info_frontier"})
            or type(record["version"]) is not int or record["version"] != 1
            or record["verb"] != "cquery"):
        raise ValueError("invalid CrateInfo census schema")
    if any(type(record[key]) is not int or not 0 <= record[key] <= _CRATE_SHAPE_MAX_ROWS
           for key in carriers):
        raise ValueError("invalid CrateInfo census carrier total")
    carrier_total = sum(record[key] for key in carriers)
    if diagnostic_only and expected_rows is None:
        expected_rows = carrier_total
    if (type(expected_rows) is not int or not 1 <= expected_rows <= _CRATE_SHAPE_MAX_ROWS
            or carrier_total != expected_rows):
        raise ValueError("invalid CrateInfo census carrier total")
    fields = record["fields"]
    if not isinstance(fields, dict) or set(fields) != _CRATE_SHAPE_FIELDS:
        raise ValueError("invalid CrateInfo census fields")
    for counts in fields.values():
        if (not isinstance(counts, dict) or set(counts) != _CRATE_SHAPE_KINDS | {"original_roots"}
                or any(type(count) is not int or not 0 <= count <= expected_rows
                       for count in counts.values())
                or sum(counts[key] for key in _CRATE_SHAPE_KINDS) != expected_rows):
            raise ValueError("invalid CrateInfo census category total")
        original_empty = counts["original_empty_dict"] + counts["original_empty_depset"]
        native_empty = counts["native_empty_dict"] + counts["native_empty_depset"]
        present = expected_rows - counts["absent"]
        if not original_empty <= counts["original_roots"] <= present - native_empty:
            raise ValueError("invalid CrateInfo census root provenance")
    if "build_info_frontier" in record:
        frontier = record["build_info_frontier"]
        bounds = {
            "singleton_roots": min(fields["deps"]["original_roots"], fields["deps"]["struct_projection_depset"]),
            "sampled_roots": 128,
            "build_info_only": 128,
            "compile_data_roots": 128,
            "max_immediate_slots": 524_288,
            "inspected_immediate_slots": 4_096,
            "truncated_roots": 128,
            "sealed_children": 4_096,
            "native_children": 4_096,
            "unknown_children": 4_096,
        }
        if (not isinstance(frontier, dict) or set(frontier) != set(bounds)
                or any(type(frontier[key]) is not int or not 0 <= frontier[key] <= maximum
                       for key, maximum in bounds.items())
                or frontier["sampled_roots"] != min(frontier["singleton_roots"], 128)
                or not frontier["truncated_roots"] <= frontier["compile_data_roots"]
                    <= frontier["build_info_only"] <= frontier["sampled_roots"]
                or not sum(frontier[key] for key in ("sealed_children", "native_children", "unknown_children"))
                    <= frontier["inspected_immediate_slots"]
                    <= frontier["max_immediate_slots"] * frontier["compile_data_roots"]
                or (frontier["truncated_roots"] != 0
                    and frontier["inspected_immediate_slots"] != 4_096)):
            raise ValueError("invalid BuildInfo frontier census")
    return record


def decode_crate_source_targets(stderr, expected_rows):
    """Read the late source Target field census outside qualification."""
    key = "slug_graph_crate_source_targets"
    prefix = b'{"slug_graph_crate_source_targets":'
    start = 0 if stderr.startswith(prefix) else stderr.find(b"\n" + prefix) + 1
    if not stderr.startswith(prefix, start):
        return None
    end = stderr.find(b"\n", start, start + 448)
    if end < 0 or stderr.find(b"\n" + prefix, end) != -1:
        raise ValueError("duplicate or oversized CrateInfo source Target census")
    envelope = json.loads(stderr[start:end], object_pairs_hook=_unique_object)
    if not isinstance(envelope, dict) or set(envelope) != {key}:
        raise ValueError("invalid CrateInfo source Target census envelope")
    row = envelope[key]
    counts = ("proved", "unprojected")
    fields = {"version", "verb", *counts}
    if (not isinstance(row, dict)
            or set(row) - {"terminal_frontier", "terminal_work_transfer", "terminal_retry",
                          "terminal_original_work"} not in (
                fields, fields | {"first_gates"}, fields | {"first_gates", "origins"},
            )
            or type(row["version"]) is not int or row["version"] != 1
            or row["verb"] != "cquery" or type(expected_rows) is not int
            or not 1 <= expected_rows <= _CRATE_SHAPE_MAX_ROWS
            or any(type(row[count]) is not int or row[count] < 0 for count in counts)
            or not 0 < sum(row[count] for count in counts) <= expected_rows):
        raise ValueError("invalid CrateInfo source Target census bounds")
    if "first_gates" in row:
        gates = row["first_gates"]
        kinds = {"not_attempted", "writer_limit", "original", "shape", "selected_file"}
        if (not isinstance(gates, dict) or set(gates) != kinds
                or any(type(count) is not int or count < 0 for count in gates.values())
                or gates["writer_limit"] > 1 or sum(gates.values()) != row["unprojected"]):
            raise ValueError("invalid CrateInfo source Target first gates")
        if "origins" in row:
            # Provider origin, frozen root/target authority, frozen entries/work/other
            # limits, and native depset ordinal. These refine only the original bin.
            origins = row["origins"]
            if (not isinstance(origins, list) or len(origins) != 7
                    or any(type(count) is not int or count < 0 for count in origins)
                    or not 0 < sum(origins) == gates["original"]):
                raise ValueError("invalid CrateInfo source Target original gates")
    if "terminal_frontier" in row:
        frontier = row["terminal_frontier"]
        # Frozen identities, frontier capacity, unspent original visits and bytes.
        # Terminal original work may include the artifact registry's unused work.
        bounds = (131_072, 131_072, 524_288, 3 << 20)
        if ("first_gates" not in row or not isinstance(frontier, list)
                or len(frontier) != len(bounds)
                or any(type(value) is not int or not 0 <= value <= limit
                       for value, limit in zip(frontier, bounds))
                or not 0 < frontier[0] <= frontier[1]):
            raise ValueError("invalid CrateInfo source Target terminal frontier")
    if "terminal_work_transfer" in row:
        transfer = row["terminal_work_transfer"]
        if ("terminal_frontier" not in row or not isinstance(transfer, list)
                or len(transfer) != 2
                or any(type(value) is not int or not 0 <= value <= 262_144 for value in transfer)
                or row["terminal_frontier"][2] > sum(transfer)):
            raise ValueError("invalid CrateInfo source Target terminal work transfer")
    if "terminal_retry" in row:
        retry = row["terminal_retry"]
        if "terminal_frontier" not in row or not isinstance(retry, list) or len(retry) != 7:
            raise ValueError("invalid CrateInfo source Target terminal retry")
        # Wire order matches TerminalSourceRetry and SourceRetryStop.
        gates, stop, original, visits, byte_count, depsets, suffix = retry
        limits = (4, row["terminal_frontier"][2], 2_000_000, 64 << 20, 4095, 3)
        if (any(type(value) is not int or not 0 <= value <= limit
                for value, limit in zip(retry[1:], limits))
                or not isinstance(gates, list) or len(gates) != 11
                or any(type(count) is not int or not 0 <= count <= expected_rows for count in gates)
                or gates[0] > row["proved"]
                or sum(gates[1:]) > row.get("origins", [0] * 7)[3]
                or gates[3] != (stop == 3) or gates[8] != (stop == 4)
                or (stop == 1 and (any(gates) or original or visits or byte_count))
                or (suffix != 3 and depsets > 2048)):
            raise ValueError("invalid CrateInfo source Target terminal retry bounds")
    if "terminal_original_work" in row:
        work = row["terminal_original_work"]
        if ("terminal_retry" not in row or not isinstance(work, list) or len(work) != 6
                or any(type(value) is not int or value < 0 for value in work)):
            raise ValueError("invalid CrateInfo source Target original work")
        members, slots, ordinals, probes, committed, depsets = work
        # The remaining debit belongs to the bitmap/provider scan. The reversible
        # index pays one work unit before each group of at most four bucket probes.
        if (members + slots + ordinals + depsets > original
                or probes > 4 * ordinals or committed > slots):
            raise ValueError("invalid CrateInfo source Target original work balance")
    elif "terminal_retry" not in row and end - start >= 320:
        raise ValueError("oversized CrateInfo source Target census")
    return row


def decode_native_default_auxiliary(stderr, expected_total):
    key = "slug_graph_native_default_auxiliary"
    prefix = b'{"slug_graph_native_default_auxiliary":'
    start = 0 if stderr.startswith(prefix) else stderr.find(b"\n" + prefix) + 1
    if not stderr.startswith(prefix, start):
        return None
    end = stderr.find(b"\n", start, start + 1024)
    if end < 0 or stderr.find(b"\n" + prefix, end) != -1:
        raise ValueError("duplicate or oversized native DefaultInfo auxiliary census")
    envelope = json.loads(stderr[start:end], object_pairs_hook=_unique_object)
    row = envelope.get(key)
    if (set(envelope) != {key} or not isinstance(row, dict)
            or set(row) != {"version", "verb", "reasons"} or type(row["version"]) is not int
            or row["version"] != 1 or row["verb"] != "cquery"):
        raise ValueError("invalid native DefaultInfo auxiliary census")
    reasons = row["reasons"]
    allowed = ("runfiles_auxiliary_workspace_status_artifact",
               "runfiles_auxiliary_occurrence_limit", "runfiles_auxiliary_node_limit",
               "runfiles_auxiliary_work_limit")
    if not isinstance(reasons, dict) or not reasons or set(reasons).difference(allowed):
        raise ValueError("invalid native DefaultInfo auxiliary reason")
    for reason, sample in reasons.items():
        if (not isinstance(sample, dict)
                or set(sample) != {"count", "node", "slot", "view", "field", "usage"}
                or type(sample["count"]) is not int or not 1 <= sample["count"] <= 2_000_000
                or type(sample["node"]) is not int or not 0 <= sample["node"] < 32_768
                or type(sample["slot"]) is not int or not 0 <= sample["slot"] < 440_000
                or sample["view"] not in ("default_runfiles", "data_runfiles", "support")
                or sample["field"] not in ("symlinks", "root_symlinks", "empty_filenames")):
            raise ValueError("invalid native DefaultInfo auxiliary coordinate")
        usage = sample["usage"]
        if (not isinstance(usage, list) or len(usage) != 4
                or any(type(count) is not int or not 0 <= count <= cap
                       for count, cap in zip(usage, (4096, 4096, 8192, 131072)))
                or usage[0] + usage[1] > 4096
                or reason == allowed[1] and usage[2] != 8192
                or reason == allowed[2] and usage[0] + usage[1] != 4096
                or reason == allowed[3] and usage[3] != 0
                or reason in allowed[:2] and sample["field"] == "empty_filenames"):
            raise ValueError("invalid native DefaultInfo auxiliary usage")
    if sum(sample["count"] for sample in reasons.values()) != expected_total:
        raise ValueError("native DefaultInfo auxiliary census disagrees with coverage")
    return reasons


def _validate_provider_omission_counts(counts, skipped):
    if (not isinstance(counts, dict) or set(counts) != {"rows", "outside_slots", "oversize"}
            or not isinstance(counts["rows"], list) or len(counts["rows"]) > 32
            or any(type(counts[key]) is not int or not 0 <= counts[key] <= 2_000_000
                   for key in ("outside_slots", "oversize"))
            or skipped != (counts["oversize"] != 0)
            or counts["outside_slots"] and len(counts["rows"]) != 32):
        raise ValueError("invalid configured provider count bounds")
    seen = set()
    total = counts["outside_slots"] + counts["oversize"]
    for row in counts["rows"]:
        if not isinstance(row, dict) or row.get("kind") not in ("builtin", "user"):
            raise ValueError("invalid configured provider count identity")
        names = ("name", "source") if row["kind"] == "user" else ("name",)
        if (set(row) != {"kind", "count", *names}
                or any(not isinstance(row[key], str) for key in names)
                or sum(len(row[key].encode()) for key in names) > 160
                or type(row["count"]) is not int or not 1 <= row["count"] <= 2_000_000):
            raise ValueError("invalid configured provider count row")
        identity = (row["kind"], *(row[key] for key in names))
        if identity in seen:
            raise ValueError("duplicate configured provider count identity")
        seen.add(identity)
        total += row["count"]
    if not 1 <= total <= 2_000_000:
        raise ValueError("invalid configured provider count total")


def _validate_late_rust_shape(shape, proof):
    # Legacy receipts used the fixed 7,168-row frontier. The new frontier
    # is byte-derived in Rust within the reversible u16 bucket table's domain.
    capacity = shape.get("definition_capacity", 7_168) if isinstance(shape, dict) else None
    if type(capacity) is not int or not 6_144 <= capacity <= 16_384:
        raise ValueError("invalid late Rust definition capacity")
    caps = {"work": 65_536, "definitions": capacity, "rebuilt": 65_536,
            "rebuild_work": 65_536, "rebuild_refusals": 65_536}
    if isinstance(shape, dict) and "probe_work" in shape:
        caps["probe_work"] = 65_536
    if (proof is None or not isinstance(shape, dict)
            or set(shape) - {"frame_work", "failed_frames", "definition_capacity",
                             "definition_fit_hits", "prefix_link_reuse"} != {*caps, "first_refusal"}
            or any(type(shape[key]) is not int or not 0 <= shape[key] <= maximum
                   for key, maximum in caps.items())):
        raise ValueError("invalid late Rust shape census")
    if "frame_work" in shape:
        frames = shape["frame_work"]
        if (not isinstance(frames, list) or len(frames) != 2
                or any(type(units) is not int or not 0 <= units <= caps["work"] for units in frames)
                or sum(frames) > shape["work"]):
            raise ValueError("invalid late Rust selected frame work")
    if "failed_frames" in shape:
        families = {"cc_info", "allocator", "dep_info", "crate_group", "crate_info"}
        reasons = {"definition_limit", "traversal_limit", "unsupported",
                   "occurrence_limit", "writer_refusal", "other"}
        failed = shape["failed_frames"]
        if ("frame_work" not in shape or not isinstance(failed, dict) or not failed
                or set(failed) - families):
            raise ValueError("invalid late Rust failed frames")
        charged = 0
        for cells in failed.values():
            if not isinstance(cells, dict) or not cells or set(cells) - reasons:
                raise ValueError("invalid late Rust failed frame reasons")
            for cell in cells.values():
                if (not isinstance(cell, list) or len(cell) != 3
                        or any(type(units) is not int or not 1 <= units <= caps["work"]
                               for units in cell)):
                    raise ValueError("invalid late Rust failed frame work")
                count, total, maximum = cell
                if not maximum + count - 1 <= total <= maximum * count:
                    raise ValueError("inconsistent late Rust failed frame work")
                charged += total
        if charged != shape["frame_work"][1]:
            raise ValueError("inconsistent late Rust rolled-back frame work")
    if "definition_fit_hits" in shape:
        hits = shape["definition_fit_hits"]
        failures = sum(cells.get("definition_limit", [0])[0]
                       for cells in shape.get("failed_frames", {}).values())
        if (not isinstance(hits, list) or len(hits) != 2
                or any(type(count) is not int or not 0 <= count <= caps["work"] for count in hits)
                or not 0 < sum(hits) <= failures):
            raise ValueError("invalid late Rust definition fit hits")
    if "prefix_link_reuse" in shape:
        reuse = shape["prefix_link_reuse"]
        if (not isinstance(reuse, list) or len(reuse) != 2
                or any(type(count) is not int for count in reuse)
                or not 1 <= reuse[0] <= shape["work"]
                or not reuse[0] <= reuse[1] <= 15 * reuse[0]):
            raise ValueError("invalid late Rust committed prefix link reuse")
    _, start_work, start_definitions = proof["after_source_targets"]
    spent = shape["work"] - start_work
    if (shape["definitions"] < start_definitions
            or not shape["rebuilt"] <= shape["rebuild_work"]
            or shape["rebuild_work"] + shape.get("probe_work", 0) > spent
            or shape["rebuilt"] + shape["rebuild_refusals"] > spent
            or (shape["rebuilt"] == 0) != (shape["rebuild_work"] == 0)):
        raise ValueError("invalid late Rust shape work")
    first = shape["first_refusal"]
    if shape["rebuild_refusals"] == 0:
        if first is not None:
            raise ValueError("unexpected late Rust rebuild refusal")
    elif (not isinstance(first, list) or len(first) != 2
            or any(type(count) is not int for count in first)
            or not 65_536 - shape["work"] <= first[1] < first[0] <= 65_536
            or first[1] >= 65_536 - start_work):
        raise ValueError("invalid late Rust rebuild refusal")


def _validate_terminal_shapes(shapes, dep_other):
    families = ("dep_info", "cc_info")
    if not isinstance(shapes, dict) or not shapes or set(shapes) - set(families):
        raise ValueError("invalid terminal provider shape families")
    previous = None
    total_charged = 0
    for family in families:
        if family not in shapes:
            continue
        row = shapes[family]
        optional = {"other_refusals", "depset_ordinal_causes"} if family == "dep_info" else set()
        if not isinstance(row, dict) or set(row) - optional != {
            "opened", "candidates", "attempted", "written", "work", "definitions",
        }:
            raise ValueError("invalid terminal provider shape row")
        opened = row["opened"]
        candidates, attempted, written = (row[key] for key in ("candidates", "attempted", "written"))
        if (type(opened) is not bool
                or any(type(count) is not int for count in (candidates, attempted, written))
                or not 1 <= candidates <= 32_768
                or attempted != (candidates if opened else 0) or not 0 <= written <= attempted):
            raise ValueError("invalid terminal provider shape attempts")
        if "other_refusals" in row:
            detail = row["other_refusals"]
            if (not isinstance(detail, dict) or not detail
                    or not set(detail) <= _TERMINAL_DEP_INFO_OTHER_REASONS
                    or any(type(count) is not int or count <= 0 for count in detail.values())
                    or sum(detail.values()) > min(attempted - written, dep_other)):
                raise ValueError("invalid terminal DepInfo other refusals")
        if "depset_ordinal_causes" in row:
            causes = row["depset_ordinal_causes"]
            total = row.get("other_refusals", {}).get("cc_info_depset_occurrence_limit", 0)
            if (not isinstance(causes, dict)
                    or set(causes) != {"legacy_full", "prefix_append_work", "prefix_append_index"}
                    or any(type(count) is not int or not 0 <= count <= total for count in causes.values())
                    or not 0 < sum(causes.values()) <= total):
                raise ValueError("invalid terminal DepInfo depset ordinal causes")
        work = row["work"]
        if (not isinstance(work, list) or len(work) != 2
                or any(type(count) is not int for count in work)):
            raise ValueError("invalid terminal provider shape work")
        offered, charged = work
        total_charged += charged
        if (not written <= charged <= offered <= 2_000_000 or total_charged > 2_000_000
                or (opened and offered == 0) or (not opened and charged != 0)):
            raise ValueError("inconsistent terminal provider shape work")
        definitions = row["definitions"]
        if (not isinstance(definitions, list) or len(definitions) != 3
                or any(type(count) is not int for count in definitions)):
            raise ValueError("invalid terminal provider definition frontier")
        before, after, capacity = definitions
        if (not 0 <= before <= after <= capacity <= 16_384
                or (written == 0 and before != after)
                or (previous is not None and (before, capacity) != previous)):
            raise ValueError("inconsistent terminal provider definition frontier")
        previous = (after, capacity)


_CONFIGURED_PROVIDER_REFUSALS = {
    "build_info_refusals": ("BuildInfo", {
        "build_info_missing_original", "build_info_provider_work", "build_info_schema",
        "build_info_compile_data_root", "build_info_compile_data_members",
        "build_info_compile_data_type", "build_info_compile_data_work",
        "build_info_compile_data_file", "build_info_optional_file",
        "build_info_original_unavailable", "build_info_original_budget",
        "build_info_synthetic_ordinal", "build_info_ordinal_entries",
        "build_info_depset_ordinal", "build_info_native_node_ordinal",
        "build_info_transitive_deferred", "build_info_compile_data_dag",
        "build_info_terminal_work_limit",
        "selected_build_info_prior_optional_limit", "selected_build_info_late_row_limit",
        "selected_build_info_late_visit_limit", "selected_build_info_late_byte_limit",
        "selected_build_info_late_depth_limit", "cc_info_configuration_unavailable",
        "cc_info_configuration_work_limit", "other",
    }),
    "dep_info_refusals": ("DepInfo", {
        "dep_info_configured_target_payload", "dep_info_unadmitted_schema",
        "dep_info_unadmitted_child_role", "cc_info_definition_limit",
        "cc_info_occurrence_ordinal_limit", "cc_info_traversal_work_limit", "other",
    }),
    "cc_info_refusals": ("CcInfo", {
        "cc_info_definition_limit", "cc_info_traversal_work_limit",
        "cc_info_occurrence_ordinal_limit", "cc_info_occurrence_work_limit",
        "cc_info_occurrence_byte_limit", "cc_info_occurrence_arena_limit",
        "cc_info_occurrence_slot_limit", "cc_info_occurrence_table_limit",
        "cc_info_depset_occurrence_limit", "cc_info_synthetic_ordinal_limit",
        "cc_info_original_unavailable", "cc_info_occurrence_unavailable",
        "cc_info_unadmitted_payload", "cc_info_configuration_unavailable",
        "cc_info_configuration_work_limit", "cc_info_receipt_row_limit",
        "cc_info_receipt_visit_limit", "cc_info_receipt_byte_limit",
        "cc_info_receipt_depth_limit", "other",
    }),
    "allocator_archive_refusals": ("AllocatorLibrariesImplInfo", {
        "allocator_archive_schema", "allocator_archive_missing_original",
        "allocator_archive_native_file", "allocator_archive_ordinal_budget",
        "allocator_archive_ordinal_unavailable",
    }),
}


_TERMINAL_DEP_INFO_OTHER_REASONS = (
    _CONFIGURED_PROVIDER_REFUSALS["cc_info_refusals"][1]
    - _CONFIGURED_PROVIDER_REFUSALS["dep_info_refusals"][1]
) | {
    "dep_info_unadmitted_payload", "dep_info_extended_shape_deferred",
    "dep_info_build_info_shape_or_proof_limit", "allocator_libraries_unadmitted_payload",
    "crate_group_unadmitted_members", "other",
}


def _validate_configured_provider_refusals(key, refusals, counts):
    provider, reasons = _CONFIGURED_PROVIDER_REFUSALS[key]
    if key == "allocator_archive_refusals" and isinstance(refusals, dict):
        late = {
            "allocator_archive_ordinal_entries", "allocator_archive_late_configuration",
            "allocator_archive_late_receipt_limit",
        }
        if late & refusals.keys():
            reasons = reasons | late
    sparse = key in ("build_info_refusals", "cc_info_refusals")
    if (counts is None or not isinstance(refusals, dict)
            or (not set(refusals) <= reasons if sparse else set(refusals) != reasons)
            or any(type(count) is not int or not int(sparse) <= count <= 32_768
                   for count in refusals.values())
            or not 0 < sum(refusals.values()) <= 32_768):
        raise ValueError(f"invalid {provider} refusal counts")
    total = sum(refusals.values())
    source = ("@@rules_cc+//cc/private:cc_info.bzl" if key == "cc_info_refusals"
              else "@@rules_rust+//rust/private:providers.bzl")
    known = next((row["count"] for row in counts["rows"]
                  if row["kind"] == "user" and row["name"] == provider
                  and row["source"] == source), None)
    if known is None:
        return total
    if total != known:
        raise ValueError(f"{provider} refusal counts disagree with provider omissions")
    return 0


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
