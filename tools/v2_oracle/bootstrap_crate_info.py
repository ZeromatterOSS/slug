"""Bounded Stage10.3 observation of selected CrateInfo fields."""

import hashlib
import json
from pathlib import Path
import re

from tools.v2_oracle import bootstrap_dep_info as shared
from tools.v2_oracle.bootstrap_profile import pinned

FORMATTER = Path(__file__).with_name("bootstrap_crate_info.bzl")
FORMATTER_BYTES = 8905
FORMATTER_SHA256 = "999cca30b4cd38f4aaf3742675c5c4e29acc1c79eb18b5b446828a1962491a4b"
SECTION = "slug-crate-info-observable-v1"
EMPTY_LITERAL_SECTION = "slug-crate-info-observable-empty-literals-v2"
EMPTY_LITERAL_FORMATTER_BYTES = 10962
EMPTY_LITERAL_FORMATTER_SHA256 = "f22cba41dec38f38ccdb56d8bc85ef56981e63e4a340a95572edc95edf211fe9"
EMPTY_LITERAL_FRAGMENT = Path(__file__).with_name("bootstrap_crate_info_empty_literals.bzl")
EMPTY_LITERAL_FRAGMENT_BYTES = 2035
EMPTY_LITERAL_FRAGMENT_SHA256 = "04e77b450f95c682df55452e40620aa5f2d63f65e59f2af47b58d367a3079315"
PROVIDER = "@@rules_rust+//rust/private:providers.bzl%CrateInfo"
FIELDS = ('aliases', 'cfgs', 'compile_data', 'compile_data_targets', 'data', 'deps', 'edition', 'extra_named_deps', 'is_test', 'metadata', 'metadata_supports_pipelining', 'name', 'output', 'owner', 'proc_macro_deps', 'root', 'root_path', 'rustc_env', 'rustc_env_files', 'rustc_output', 'rustc_rmeta_output', 'srcs', 'std_dylib', 'type', 'wrapped_crate_type')
REQUIRED = frozenset(("owner", "name", "type", "edition", "root", "output", "data"))
LITERALS = frozenset(("edition", "name", "type", "wrapped_crate_type"))
BOOLS = frozenset(("is_test", "metadata_supports_pipelining"))
FILES = frozenset(("metadata", "output", "root", "rustc_output", "rustc_rmeta_output", "std_dylib"))
FILE_SETS = frozenset(("compile_data", "data", "srcs"))
NULLABLE = frozenset(("metadata", "rustc_output", "rustc_rmeta_output", "wrapped_crate_type"))
COVERED = LITERALS | BOOLS | FILES | FILE_SETS | {"cfgs", "owner", "rustc_env_files"}
EMPTY_DEPSETS = frozenset(("compile_data_targets", "deps", "extra_named_deps", "proc_macro_deps"))
LITERAL_FIELDS = EMPTY_DEPSETS | {"aliases", "root_path", "rustc_env"}
MAX_WIRE = shared.MAX_WIRE
MAX_LABELS = shared.MAX_LABELS
MAX_FIXTURE = shared.MAX_FIXTURE
MAX_FILE_MEMBERS = shared.MAX_FILE_MEMBERS
MAX_REPORT = shared.MAX_REPORT
MAX_CHILD_OUTPUT = shared.MAX_CHILD_OUTPUT
BAZEL_CONFIGURATION = shared.BAZEL_CONFIGURATION
SHA256 = shared.SHA256
MARKER = b"SLUG_CQUERY_CRATE_INFO_OBSERVABLE "
SIDECAR = "bazel-crate-info-observable.jsonl"

_selected = shared._selected
_label = shared._label
_configured_pair = shared._configured_pair
_json_object = shared._json_object
configured_query = shared.configured_query


def formatter_bytes(*, empty_literals=False):
    raw = pinned(FORMATTER, FORMATTER_BYTES, FORMATTER_SHA256)
    if not empty_literals:
        return raw
    fragment = pinned(EMPTY_LITERAL_FRAGMENT, EMPTY_LITERAL_FRAGMENT_BYTES, EMPTY_LITERAL_FRAGMENT_SHA256)
    for before, after in (
        (b'_SECTION = "slug-crate-info-observable-v1"', b'_SECTION = "slug-crate-info-observable-empty-literals-v2"'),
        (b'def _field(name, provider, budget, file_budget):', b'def _simple_field(name, provider, budget, file_budget):'),
        (b'def format(target):', fragment + b'def format(target):'),
    ):
        if raw.count(before) != 1:
            raise ValueError("CrateInfo empty-literal formatter preimage")
        raw = raw.replace(before, after)
    if len(raw) != EMPTY_LITERAL_FORMATTER_BYTES or hashlib.sha256(raw).hexdigest() != EMPTY_LITERAL_FORMATTER_SHA256:
        raise ValueError("CrateInfo empty-literal formatter differs")
    return raw


def _literal(value, cfg=False):
    return (isinstance(value, str) and len(value) <= shared.MAX_COORDINATE
            and re.fullmatch(r'[A-Za-z0-9_+.="\-]*' if cfg else r'[A-Za-z0-9_+.\-]*', value) is not None)


def _file(value):
    file = shared._file(value)
    if file[4] or file[5]:
        raise ValueError("CrateInfo regular File required")
    return file


def _env_key(key):
    return (isinstance(key, str) and 0 < len(key) <= shared.MAX_COORDINATE
            and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", key) is not None)


def _env_value(value):
    return _literal(value) and value not in (".", "..")


def _field(name, body, *, empty_literals=False):
    covered = COVERED | LITERAL_FIELDS if empty_literals else COVERED
    if not isinstance(body, list) or not body:
        raise ValueError("invalid CrateInfo field evidence")
    tag = body[0]
    if tag == "open" and len(body) == 4:
        _, reason, members, first = body
        if members is None and first is None and (
                reason == "unsupported_schema" and name not in covered
                or reason in ("unsupported_shape", "wire_limit")
                or reason in ("unsupported_file", "member_limit") and name in FILES | FILE_SETS | {"rustc_env_files"}
                or reason == "depset_order_unavailable" and (
                    name in FILE_SETS or empty_literals and name in EMPTY_DEPSETS)):
            return ("open", reason, None, None)
    if len(body) == 1:
        if tag == "absent" and name in covered or tag == "none" and name in NULLABLE:
            return (tag,)
    if len(body) == 2:
        value = body[1]
        if empty_literals:
            if tag == "text" and name == "root_path" and value == "":
                return (tag, value)
            if tag == "empty_depset" and name in EMPTY_DEPSETS and isinstance(value, str) and value in shared.ORDERS:
                return (tag, value)
            if (tag == "pairs" and name in ("aliases", "rustc_env")
                    and isinstance(value, list) and len(value) <= MAX_FILE_MEMBERS
                    and (name != "aliases" or not value)):
                keys = set()
                for row in value:
                    if (not isinstance(row, list) or len(row) != 2
                            or not _env_key(row[0]) or not _env_value(row[1]) or row[0] in keys):
                        raise ValueError("invalid CrateInfo ordered literal dictionary")
                    keys.add(row[0])
                return (tag, tuple(tuple(row) for row in value))
        if tag == "text" and name in LITERALS and _literal(value):
            return (tag, value)
        if tag == "bool" and name in BOOLS and type(value) is bool:
            return (tag, value)
        if tag == "label" and name == "owner" and _label(value):
            return (tag, value)
        if tag == "file" and name in FILES:
            return (tag, _file(value))
        if tag == "strings" and name == "cfgs" and isinstance(value, list) and len(value) <= MAX_FILE_MEMBERS and all(_literal(x, True) for x in value):
            return (tag, tuple(value))
        if tag == "files" and name == "rustc_env_files" and isinstance(value, list) and len(value) <= MAX_FILE_MEMBERS:
            return (tag, tuple(_file(x) for x in value))
    if tag == "depset" and name in FILE_SETS and len(body) == 3:
        _, order, values = body
        if isinstance(order, str) and order in shared.ORDERS and isinstance(values, list) and len(values) <= MAX_FILE_MEMBERS:
            return (tag, order, tuple(_file(x) for x in values))
    raise ValueError("invalid CrateInfo typed field evidence")


def decode_capture(raw, labels, configuration, *, empty_literals=False):
    """Bind a supervised command's bytes to its exact selected configuration.

    The caller supplies the established label catalog for the selected nodes.
    This decoder cannot establish that a query actually used that selection.
    """
    expected = set(_selected(labels))
    if not isinstance(configuration, str) or not BAZEL_CONFIGURATION.fullmatch(configuration):
        raise ValueError("invalid configured CrateInfo capture identity")
    if type(raw) is not bytes or not 0 < len(raw) <= MAX_WIRE or not raw.endswith(b"\n"):
        raise ValueError("configured CrateInfo capture exceeds its bound")
    try:
        lines = raw.decode("ascii").splitlines()
    except UnicodeError as error:
        raise ValueError("CrateInfo capture is not ASCII") from error
    if len(lines) != len(expected):
        raise ValueError("configured CrateInfo capture row count differs")
    rows, file_rows, literal_rows = {}, 0, 0
    for line in lines:
        try:
            row = json.loads(line)
        except (ValueError, RecursionError) as error:
            raise ValueError("invalid CrateInfo capture JSON") from error
        if not isinstance(row, list) or len(row) != 5:
            raise ValueError("invalid CrateInfo capture row")
        section, label, provider, complete, fields = row
        if (section != (EMPTY_LITERAL_SECTION if empty_literals else SECTION) or not _label(label) or label not in expected or label in rows
                or type(complete) is not bool or not isinstance(fields, list)):
            raise ValueError("CrateInfo capture differs from selected configured nodes")
        if provider is None and not complete and not fields:
            rows[label] = (False, None)
            continue
        if provider != PROVIDER or len(fields) != len(FIELDS):
            raise ValueError("invalid CrateInfo provider or schema")
        normalized = {}
        for name, field in zip(FIELDS, fields):
            if not isinstance(field, list) or len(field) != 2 or field[0] != name:
                raise ValueError("CrateInfo field order differs")
            evidence = _field(name, field[1], empty_literals=empty_literals)
            if complete and name in REQUIRED and evidence[0] == "absent":
                raise ValueError("CrateInfo required field absent")
            if evidence[0] == "file":
                file_rows += 1
            elif evidence[0] == "depset":
                file_rows += len(evidence[2])
            elif evidence[0] == "files":
                file_rows += len(evidence[1])
            if file_rows > MAX_FILE_MEMBERS:
                raise ValueError("CrateInfo configured File coordinate limit")
            if evidence[0] == "pairs":
                literal_rows += len(evidence[1])
                if literal_rows > MAX_FILE_MEMBERS:
                    raise ValueError("CrateInfo configured literal dictionary limit")
            normalized[name] = evidence
        rows[label] = (complete, normalized)
    return configuration, rows


def fixture_sidecar(raw, labels, configuration, fixture, *, empty_literals=False):
    """Prepare the bounded manifest entry for a supervised Bazel capture.

    The caller publishes raw bytes to the returned reserved sibling path
    under the existing private output custody. This helper performs no I/O.
    """
    labels = _selected(labels)
    _, rows = decode_capture(raw, labels, configuration, empty_literals=empty_literals)
    if not isinstance(fixture, dict):
        raise ValueError("CrateInfo requires a protected fixture manifest")
    graph = fixture.get("bazel_graph")
    graph_sha = fixture.get("bazel_graph_sha256")
    flags = fixture.get("configuration_flags")
    if ("crate_info_observable" in fixture
            or fixture.get("production_edge_profile") != "installed_bootstrap"
            or not isinstance(graph, str) or not Path(graph).is_absolute()
            or not isinstance(graph_sha, str) or not SHA256.fullmatch(graph_sha)
            or not isinstance(flags, list) or not 1 <= len(flags) <= 32
            or any(not isinstance(flag, str) or not 0 < len(flag) <= 4096 for flag in flags)):
        raise ValueError("CrateInfo capture lacks the protected graph scope")
    entry = {
        "scope": EMPTY_LITERAL_SECTION if empty_literals else SECTION,
        "formatter_sha256": EMPTY_LITERAL_FORMATTER_SHA256 if empty_literals else FORMATTER_SHA256,
        "configuration_flags": flags.copy(),
        "bazel_graph_sha256": graph_sha,
        "configuration": configuration,
        "labels": list(labels),
        "path": str(Path(graph).with_name(SIDECAR)),
        "sha256": hashlib.sha256(raw).hexdigest(),
    }
    if len(json.dumps({**fixture, "crate_info_observable": entry}).encode("ascii")) > MAX_FIXTURE:
        raise ValueError("CrateInfo fixture manifest byte limit")
    return entry, rows


def verify_protected_report(stdout, returncode, *, bazel_raw, fixture, action_pairing):
    """Verify one ordinary installed Slug comparison against its staged Bazel input.

    The caller supplies the existing independently accepted Aquery pairing and
    manifest for the same guarded run. A valid report can still leave fields open.
    """
    if (type(returncode) is not int or returncode != 0
            or type(stdout) is not bytes or not 0 < len(stdout) <= MAX_CHILD_OUTPUT):
        raise ValueError("CrateInfo installed comparison did not complete")
    sidecar = fixture.get("crate_info_observable") if isinstance(fixture, dict) else None
    if not isinstance(sidecar, dict):
        raise ValueError("CrateInfo fixture lacks capture binding")
    base = {key: value for key, value in fixture.items() if key != "crate_info_observable"}
    empty_literals = sidecar.get("scope") == EMPTY_LITERAL_SECTION
    expected, rows = fixture_sidecar(bazel_raw, sidecar.get("labels", ()),
                                     sidecar.get("configuration"), base, empty_literals=empty_literals)
    if sidecar != expected:
        raise ValueError("CrateInfo fixture changed after the Bazel capture")
    expected_pair = _configured_pair(action_pairing, expected["configuration"])

    records = [line.removeprefix(MARKER) for line in stdout.splitlines()
               if line.startswith(MARKER)]
    if len(records) != 1 or not 0 < len(records[0]) <= MAX_REPORT:
        raise ValueError("missing, repeated or oversized CrateInfo comparison marker")
    try:
        report = json.loads(records[0], object_pairs_hook=_json_object)
    except (ValueError, RecursionError) as error:
        raise ValueError("invalid CrateInfo comparison JSON") from error
    if (not isinstance(report, dict)
            or set(report) != {"bazel_capture_sha256", "bazel_graph_sha256",
                               "configuration_pair", "configured_rows", "fields", "matched"}
            or report["bazel_capture_sha256"] != expected["sha256"]
            or report["bazel_graph_sha256"] != expected["bazel_graph_sha256"]
            or report["configuration_pair"] != expected_pair
            or type(report["configured_rows"]) is not int
            or report["configured_rows"] != len(rows)
            or type(report["matched"]) is not bool
            or not isinstance(report["fields"], dict)
            or set(report["fields"]) != set(FIELDS)):
        raise ValueError("CrateInfo comparison lacks exact cohort and graph binding")
    verdicts = report["fields"]
    for name, counts in verdicts.items():
        open_rows = sum(not complete or fields[name][0] == "open"
                        for complete, fields in rows.values())
        if (not isinstance(counts, dict) or set(counts) != {"matched", "different", "open"}
                or any(type(count) is not int or not 0 <= count <= len(rows)
                       for count in counts.values())
                or sum(counts.values()) != len(rows) or counts["open"] < open_rows):
            raise ValueError("CrateInfo field verdicts overclaim the observed cohort")
    complete = all(counts["matched"] == len(rows) for counts in verdicts.values())
    if report["matched"] != complete:
        raise ValueError("CrateInfo overall verdict differs from its fields")
    return report



def empty_literal_schema():
    """Optional stock capture of complete empty and path-free CrateInfo fields."""
    from functools import partial
    from types import SimpleNamespace
    return SimpleNamespace(
        SECTION=EMPTY_LITERAL_SECTION, FORMATTER=FORMATTER, SIDECAR=SIDECAR, MAX_WIRE=MAX_WIRE,
        MAX_FIXTURE=MAX_FIXTURE, MAX_CHILD_OUTPUT=MAX_CHILD_OUTPUT,
        FORMATTER_BYTES=EMPTY_LITERAL_FORMATTER_BYTES, FORMATTER_SHA256=EMPTY_LITERAL_FORMATTER_SHA256,
        formatter_bytes=partial(formatter_bytes, empty_literals=True),
        configured_query=configured_query, _selected=_selected,
        decode_capture=partial(decode_capture, empty_literals=True),
        fixture_sidecar=partial(fixture_sidecar, empty_literals=True),
        _json_object=_json_object, _configured_pair=_configured_pair,
        verify_protected_report=verify_protected_report,
    )
