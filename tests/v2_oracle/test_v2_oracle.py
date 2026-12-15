from __future__ import annotations

import hashlib
import io
import json
import os
import shutil
import socket
import stat
import subprocess
import sys
import threading
import tempfile
from collections.abc import Callable, Iterator
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.v2_oracle_lib import nativelink
from tools.v2_oracle_lib.compare import compare_result, load_expected, write_failure_artifacts
from tools.v2_oracle_lib.evidence import validate_evidence
from tools.v2_oracle_lib.fixture import (
    Fixture,
    FixtureCommand,
    Mutation,
    ReapiConfig,
    discover_fixtures,
    load_fixture,
)
from tools.v2_oracle_lib.manifest import collect_manifest
from tools.v2_oracle_lib.normalize import normalize_text, path_replacements
from tools.v2_oracle_lib.payload import Entry as PayloadEntry
from tools.v2_oracle_lib.payload import encode as encode_payload
from tools.v2_oracle_lib.payload import extract as extract_payload
from tools.v2_oracle_lib.payload import pack as pack_payload
from tools.v2_oracle_lib.payload import parse as parse_payload
from tools.v2_oracle_lib.payload import projection as payload_projection
from tools.v2_oracle_lib.runner import (
    BazelServerIdentity,
    RunOptions,
    ServerEpochs,
    ToolConfig,
    _argv,
    _apply_mutations,
    _extract_startup_diagnostics,
    _extract_reapi_evidence,
    _parse_loopback_endpoint,
    _read_bazel_server_identity,
    _shutdown_bazel_daemon,
    _wait_for_bazel_shutdown,
    _slug_reapi_argv,
    _run_loading_inflight_group,
    _stop_group,
    run_fixture,
)

FIXTURES = ROOT / "tests" / "v2_oracle" / "fixtures"


@pytest.fixture
def scratch_dir() -> Iterator[Callable[[str], Path]]:
    with tempfile.TemporaryDirectory(prefix="v2o-") as directory:
        parent = Path(directory)

        def create(name: str) -> Path:
            path = parent / name
            path.mkdir()
            return path

        yield create


def test_fixture_listing_includes_initial_stage1_set() -> None:
    names = {fixture.name for fixture in discover_fixtures(FIXTURES)}
    assert {
        "version-bazel9",
        "empty-module-build",
        "exports-and-filegroup",
        "simple-rule-action",
        "load-invalidation",
        "module-local-override",
        "negative-no-workspace",
        "glob-directory-invalidation",
    } <= names


PROJECTION_HASHES = {
    "simple-rule-action": "3b8a1425ef7ea5b92de2f363465e5d52d92ce25c2b1818450bffc9098277f5fb",
    "recursive-custom-rule-providers-actions": "56584525959da70efe9fa64ef5acd862cb70fdf19ed5466d4c2d8f7a8d900c0f",
    "build-file-loading": "a54763ef1ff899547f4620bc2c3ec912d9c1cdca1d30714a2e43fcfc851f9cbf",
    "query-parser-and-sets": "0be99e30892443f9262e9618dd38c4a89522e107e0176f122a7a8cf4162542d6",
    "tests-query-expansion": "8b9ee022d4736bc58d3adc1adb67b6a1e6de5569950a475b6cc6c03cb70ffdee",
    "query-visible-visibility": "5bed82ad5b929c8d5f64dcfb2bb800ffdfa3fa13126ba22d02438bd5fe12cb9a",
    "query-build-load-files-provenance": "85a2e8fdedbe19e46f4b11a9e6e008d44b290d56c672775e018938eacaec9f7a",
    "query-siblings-build-file-node": "c2c102d891f2095f07878eae45fa0d3ad75bff269b32a213b7f4b2826d63b2b9",
    "query-loading-thin-vertical": "74e8d13fceff7c8868431a3e57653f70d7dea73bc3d203c7000090d66fceb330",
    "query-labels-attribute-metadata": "6ee33fce813b0ea9f286fea78dfde2a8e98389afdb01647c1e6d4892fed6ff5d",
    "query-executables-rule-capability": "7d320eb69086edf9ca85ca512d65b7259baabc7ac35fa7077c011536a57af227",
    "query-rdeps-and-subtree-patterns": "c4f5d3970fd6a3c8e04ebe277e12072311ef87dfccd372303d86dc1515260110",
    "query-path-topology": "50e86ad2c6528567aa9b106cd487e024f562b34020b84174a96e1012d24b52be",
    "query-some-selection": "9c0422b184f725508bd598d6b554f635a0f6ceeb507ac79c2bc59d2a3b1bc121",
    "query-attr-observable-candidates": "0091158c1bae6e2d7dec1d2997ce23069da916bcf7b4a0b3cd62abce61ba85b0",
}


def test_canonical_fixture_payload_has_frozen_inventory_and_projections() -> None:
    payload = (ROOT / "tests" / "v2_fixture_payload" / "fixtures.payload").read_bytes()
    entries = parse_payload(payload)
    assert (len(entries), sum(entry.directory for entry in entries)) == (285, 117)
    assert sum(len(entry.body) for entry in entries) == 50_078
    assert hashlib.sha256(payload).hexdigest() == (
        "ec920183c2777faf183f6143cca131650c770067c9583952333b947ac7b21df0"
    )
    assert {
        name: hashlib.sha256(payload_projection(payload, name)).hexdigest()
        for name in PROJECTION_HASHES
    } == PROJECTION_HASHES


def _payload_document(*records: bytes, footer: bytes) -> bytes:
    return b"slug-fixture-payload-v1\n" + b"".join(records) + footer


def _directory_record(path: bytes, mode: bytes = b"0755") -> bytes:
    return b"D\t" + mode + b"\t" + path + b"\n"


def _file_record(
    path: bytes,
    body: bytes = b"",
    *,
    length: bytes | None = None,
    digest: bytes | None = None,
    mode: bytes = b"0644",
    terminator: bytes = b"\n",
) -> bytes:
    return b"F\t" + mode + b"\t" + (length or str(len(body)).encode()) + b"\t" + (
        digest or hashlib.sha256(body).hexdigest().encode()
    ) + b"\t" + path + b"\n" + body + terminator


def _path_payload(path: bytes) -> bytes:
    records = [_directory_record(b"root")] if path.startswith(b"root/") else []
    records.append(_directory_record(path))
    return _payload_document(*records, footer=f"E\t{len(records)}\t0\t0\n".encode())


def test_fixture_payload_named_conformance_matrix() -> None:
    canonical = {
        "canonical_empty_directory": encode_payload([PayloadEntry("root", True)]),
        "canonical_empty_file": encode_payload(
            [PayloadEntry("root", True), PayloadEntry("root/empty", False)]
        ),
        "canonical_no_final_newline": encode_payload(
            [PayloadEntry("root", True), PayloadEntry("root/text", False, b"line")]
        ),
        "canonical_binary_body": encode_payload(
            [PayloadEntry("root", True), PayloadEntry("root/data", False, b"\x00\x09\x0a\xff")]
        ),
    }
    for name, value in canonical.items():
        assert parse_payload(value), name

    empty_hash = hashlib.sha256(b"").hexdigest().encode()
    malformed = {
        "invalid_header": b"not-the-header\nE\t0\t0\t0\n",
        "invalid_footer_shape": _payload_document(footer=b"E\t0\t0\n"),
        "invalid_footer_count": _payload_document(_directory_record(b"root"), footer=b"E\t0\t0\t0\n"),
        "unknown_type": _payload_document(b"X\t0755\troot\n", footer=b"E\t0\t0\t0\n"),
        "directory_mode": _payload_document(_directory_record(b"root", b"0700"), footer=b"E\t1\t0\t0\n"),
        "file_mode": _payload_document(_file_record(b"root/a", mode=b"0600"), footer=b"E\t0\t1\t0\n"),
        "file_length": _payload_document(_file_record(b"root/a", length=b"1"), footer=b"E\t0\t1\t0\n"),
        "oversized_length": _payload_document(_file_record(b"root/a", length=b"18446744073709551615"), footer=b"E\t0\t1\t0\n"),
        "file_hash": _payload_document(_file_record(b"root/a", digest=b"0" * 64), footer=b"E\t0\t1\t0\n"),
        "uppercase_hash": _payload_document(_file_record(b"root/a", digest=empty_hash.upper()), footer=b"E\t0\t1\t0\n"),
        "missing_body_terminator": _payload_document(_file_record(b"root/a", b"x", terminator=b""), footer=b"E\t0\t1\t1\n"),
        "trailing_data": _payload_document(footer=b"E\t0\t0\t0\nextra"),
        "out_of_order": _payload_document(_directory_record(b"b"), _directory_record(b"a"), footer=b"E\t2\t0\t0\n"),
        "duplicate_path": _payload_document(_directory_record(b"root"), _directory_record(b"root"), footer=b"E\t2\t0\t0\n"),
        "case_collision": _payload_document(_directory_record(b"A"), _directory_record(b"a"), footer=b"E\t2\t0\t0\n"),
        "absolute_path": _path_payload(b"/root"),
        "dot_component": _path_payload(b"root/."),
        "dot_dot_component": _path_payload(b"root/.."),
        "trailing_dot": _path_payload(b"root/name."),
        "device_name": _path_payload(b"root/con.txt"),
        "backslash_path": _path_payload(b"root\\name"),
        "tab_path": _path_payload(b"root\tname"),
        "newline_path": _path_payload(b"root\nname"),
        "carriage_return_path": _path_payload(b"root\rname"),
        "nul_path": _path_payload(b"root\x00name"),
        "space_path": _path_payload(b"root name"),
        "colon_path": _path_payload(b"root:name"),
        "non_ascii_path": _path_payload(b"root/\xff"),
        "missing_parent": _payload_document(_directory_record(b"root"), _file_record(b"root/a/b"), footer=b"E\t1\t1\t0\n"),
        "file_parent": _payload_document(_directory_record(b"root"), _file_record(b"root/a"), _directory_record(b"root/a/b"), footer=b"E\t2\t1\t0\n"),
    }
    for name, value in malformed.items():
        with pytest.raises((ValueError, OverflowError), match="."):
            parse_payload(value)


@pytest.mark.skipif(os.name != "posix", reason="packing is deliberately POSIX-only")
def test_fixture_payload_pack_and_extract_are_no_follow_mode_exact_and_fresh(
    scratch_dir: Callable[[str], Path],
) -> None:
    source = scratch_dir("payload-pack-source")
    source.chmod(0o755)
    (source / "empty").mkdir(mode=0o755)
    file = source / "file"
    file.write_bytes(b"body")
    file.chmod(0o644)
    payload = pack_payload([("sample", source)])
    assert [(entry.path, entry.directory) for entry in parse_payload(payload)] == [
        ("sample", True),
        ("sample/empty", True),
        ("sample/file", False),
    ]

    destination = source.parent / "payload-extract"
    extract_payload(payload, "sample", destination)
    assert stat.S_IMODE(destination.stat().st_mode) == 0o755
    assert stat.S_IMODE((destination / "file").stat().st_mode) == 0o644
    with pytest.raises(FileExistsError):
        extract_payload(payload, "sample", destination)

    file.chmod(0o600)
    with pytest.raises(ValueError, match="0644"):
        pack_payload([("sample", source)])
    file.chmod(0o644)
    (source / "link").symlink_to(file)
    with pytest.raises((OSError, ValueError)):
        pack_payload([("sample", source)])


def test_fixture_parser_reads_commands_and_mutations() -> None:
    fixture = load_fixture(FIXTURES / "load-invalidation")
    assert fixture.name == "load-invalidation"
    assert [command.name for command in fixture.commands] == [
        "cold_success_v1_order",
        "unchanged_warm_build_no_replay",
        "valid_empty_warm_query",
        "empty_query_after_dependency_edit",
        "unchanged_warm_query_no_replay",
        "build_after_query_edit_only_analysis",
        "eligible_analysis_failure_prefix",
        "execution_failure_after_semantic_output",
        "warm_message_after_failures_no_replay",
        "restored_message_v1",
    ]
    changed = fixture.commands[3]
    restored = fixture.commands[-1]
    assert [
        (mutation.path, mutation.find, mutation.replace)
        for mutation in changed.mutations
    ] == [
        (
            "pkg/message.bzl",
            "SLUG_TERMINAL_EVENT_DEP_BZL_V1",
            "SLUG_TERMINAL_EVENT_DEP_BZL_V2",
        ),
        (
            "pkg/message.bzl",
            'MESSAGE = "one"',
            'MESSAGE = "two"',
        ),
    ]
    assert [
        (mutation.path, mutation.find, mutation.replace) for mutation in restored.mutations
    ] == [
        (mutation.path, mutation.replace, mutation.find) for mutation in changed.mutations
    ]


def test_fixture_parser_reads_file_operations_and_provenance() -> None:
    fixture = load_fixture(FIXTURES / "glob-directory-invalidation")
    assert fixture.required_host_os == "posix"
    assert fixture.observe_server_epochs
    assert [command.name for command in fixture.commands] == [
        "initial",
        "after_create",
        "after_rename",
        "after_delete",
        "kind_baseline",
        "kind_absent_after_regular",
        "kind_directory",
        "kind_absent_after_directory",
        "kind_symlink_to_special",
        "kind_direct_fifo",
        "kind_regular_restored",
        "matched_cycle_failure",
        "matched_cycle_recovery",
    ]
    assert len(fixture.commands) == 13
    assert all(command.capture_server_epoch for command in fixture.commands)
    assert [command.mutations[0].op for command in fixture.commands[1:4]] == [
        "create",
        "rename",
        "delete",
    ]
    assert fixture.commands[2].mutations[0].destination == "pkg/renamed.txt"
    assert [mutation.op for mutation in fixture.commands[4].mutations] == [
        "fifo",
        "fifo",
    ]
    assert fixture.provenance.bazel_release == "9.2.0"
    assert fixture.provenance.bazel_commit == "8220c6198837d5c13d53fea211cf3282aa12408a"
    assert len(fixture.provenance.source_anchors) == 20

    expected = json.loads(fixture.expected_oracle.read_text(encoding="utf-8"))
    first_four = []
    for command in expected["commands"][:4]:
        projected = dict(command)
        assert projected.pop("server_epoch") == 1
        first_four.append(projected)
    projection = json.dumps(first_four, sort_keys=True, separators=(",", ":")).encode()
    assert hashlib.sha256(projection).hexdigest() == (
        "8b071ed78fd40d7046f2b7e4e96461b53ee85346e37d41006e22a53d4137b393"
    )


@pytest.mark.parametrize("value", ['""', '"windows"', "true"])
def test_fixture_parser_rejects_unsupported_required_host_os(
    scratch_dir: Callable[[str], Path], value: str
) -> None:
    root = scratch_dir("required-host-parser")
    (root / "workspace").mkdir()
    (root / "expected").mkdir()
    (root / "fixture.toml").write_text(
        (
            "[fixture]\n"
            'name = "required-host-parser"\n'
            f"required_host_os = {value}\n\n"
            "[[commands]]\n"
            'argv = ["query", "//:BUILD.bazel"]\n'
        ),
        encoding="utf-8",
    )
    with pytest.raises(ValueError, match="required_host_os"):
        load_fixture(root)


def test_fixture_parser_accepts_linux_raw_file_operations(
    scratch_dir: Callable[[str], Path],
) -> None:
    root = scratch_dir("linux-raw-mutation-parser")
    (root / "workspace").mkdir()
    (root / "expected").mkdir()
    (root / "fixture.toml").write_text(
        """
[fixture]
name = "linux-raw-mutation-parser"
required_host_os = "linux"

[[commands]]
argv = ["query", "//pkg:all"]

[[commands.mutations]]
op = "raw_create"
path = "pkg"
name_bytes_hex = "e92e747874"
content = "raw\\n"

[[commands.mutations]]
op = "raw_delete"
path = "pkg"
name_bytes_hex = "e92e747874"
""".strip(),
        encoding="utf-8",
    )

    fixture = load_fixture(root)
    assert fixture.required_host_os == "linux"
    assert [
        (
            mutation.op,
            mutation.path,
            mutation.name_bytes_hex,
            mutation.content,
        )
        for mutation in fixture.commands[0].mutations
    ] == [
        ("raw_create", "pkg", "e92e747874", "raw\n"),
        ("raw_delete", "pkg", "e92e747874", None),
    ]


def test_startup_fixture_parser_and_argv_merge_are_strict(
    scratch_dir: Callable[[str], Path],
) -> None:
    root = scratch_dir("startup-parser")
    (root / "workspace").mkdir()
    (root / "expected").mkdir()
    (root / "fixture.toml").write_text(
        """
[fixture]
name = "startup-parser"
daemon = true
startup_argv = ["--nosystem_rc", "--noworkspace_rc"]
observe_server_epochs = true

[fixture.env]
BAZELRC = ""
PRECEDENCE = "fixture"

[[commands]]
name = "capture"
startup_argv = ["--host_jvm_args=-Dfile.encoding=UTF-8"]
argv = ["query", "//:BUILD.bazel"]
capture_server_epoch = true
capture_startup_diagnostics = true

[commands.env]
PRECEDENCE = "command"
""".strip(),
        encoding="utf-8",
    )
    fixture = load_fixture(root)
    command = fixture.commands[0]
    assert fixture.startup_argv == ("--nosystem_rc", "--noworkspace_rc")
    assert dict(fixture.env) == {"BAZELRC": "", "PRECEDENCE": "fixture"}
    assert fixture.observe_server_epochs is True
    assert command.startup_argv == ("--host_jvm_args=-Dfile.encoding=UTF-8",)
    assert command.capture_server_epoch is True
    assert command.capture_startup_diagnostics is True
    assert _argv(
        ToolConfig(name="bazel", executable=Path("/usr/bin/bazel")),
        fixture,
        command,
        Path("/tmp/output-base"),
    ) == [
        "/usr/bin/bazel",
        "--output_base=/tmp/output-base",
        "--nosystem_rc",
        "--noworkspace_rc",
        "--host_jvm_args=-Dfile.encoding=UTF-8",
        "query",
        "//:BUILD.bazel",
    ]


@pytest.mark.parametrize(
    ("fixture_field", "command_field", "value", "message"),
    [
        ("observe_server_epochs", None, '"yes"', "observe_server_epochs"),
        (None, "capture_server_epoch", "1", "capture_server_epoch"),
        (None, "capture_startup_diagnostics", '"yes"', "capture_startup_diagnostics"),
        ("startup_argv", None, '"bad"', "fixture.startup_argv"), ("env", None, "{ BAD = 1 }", "fixture.env.BAD"),
        (None, "startup_argv", '"bad"', "commands.startup_argv"),
    ],
)
def test_startup_fixture_parser_rejects_invalid_fields(
    scratch_dir: Callable[[str], Path],
    fixture_field: str | None,
    command_field: str | None,
    value: str,
    message: str,
) -> None:
    root = scratch_dir("startup-parser-bool")
    (root / "workspace").mkdir()
    (root / "expected").mkdir()
    fixture_setting = f"{fixture_field} = {value}\n" if fixture_field is not None else ""
    command_setting = f"{command_field} = {value}\n" if command_field is not None else ""
    (root / "fixture.toml").write_text(
        (
            "[fixture]\n"
            'name = "startup-parser-bool"\n'
            "daemon = true\n"
            f"{fixture_setting}\n"
            "[[commands]]\n"
            'argv = ["query", "//:BUILD.bazel"]\n'
            f"{command_setting}"
        ),
        encoding="utf-8",
    )
    with pytest.raises(ValueError, match=message):
        load_fixture(root)


def test_server_epoch_observation_requires_daemon_fixture(
    scratch_dir: Callable[[str], Path],
) -> None:
    root = scratch_dir("startup-parser-daemon")
    (root / "workspace").mkdir()
    (root / "expected").mkdir()
    (root / "fixture.toml").write_text(
        """
[fixture]
name = "startup-parser-daemon"
observe_server_epochs = true

[[commands]]
argv = ["query", "//:BUILD.bazel"]
""".strip(),
        encoding="utf-8",
    )
    with pytest.raises(ValueError, match="requires fixture.daemon"):
        load_fixture(root)
    text = (root / "fixture.toml").read_text().replace("observe_server_epochs = true", "daemon = true")
    (root / "fixture.toml").write_text(text.replace("[[commands]]", "[[commands]]\ncapture_server_epoch = true"))
    with pytest.raises(ValueError, match="requires fixture.observe_server_epochs"):
        load_fixture(root)


def _http_registry_fixture(root: Path, name: str, port: int = 0) -> Fixture:
    fixture_root = root / "fixture"
    workspace = fixture_root / "workspace"
    expected = fixture_root / "expected"
    registry = workspace / "registry" / "first"
    registry.mkdir(parents=True)
    expected.mkdir()
    (registry / "bazel_registry.json").write_text("{}\n", encoding="utf-8")
    shutil.copy2(
        FIXTURES / "registry-yanked-lockfile-mode" / "http_registry.py",
        fixture_root / "http_registry.py",
    )
    (fixture_root / "fixture.toml").write_text(
        f"""
[fixture]
name = "{name}"
comparison = "semantic"
http_registry = true
http_registry_port = {port}
manifest_roots = ["http_registry_request_counts.json"]

[[commands]]
name = "fetch_registry_index"
argv = [
  "-c",
  "import sys, urllib.request; print(urllib.request.urlopen(sys.argv[1] + '/first/bazel_registry.json').read().decode())",
  "{{{{http_registry}}}}",
]
expected_exit = 0
stdout_contains = ["{{}}"]
""".strip(),
        encoding="utf-8",
    )
    return load_fixture(fixture_root)


def test_fixture_http_registry_concurrent_lifecycle_and_request_manifest(
    scratch_dir: Callable[[str], Path],
) -> None:
    roots = [
        scratch_dir("http-registry-runner-a"),
        scratch_dir("http-registry-runner-b"),
    ]
    fixtures = [
        _http_registry_fixture(root, f"http-registry-runner-{index}")
        for index, root in enumerate(roots)
    ]
    for fixture in fixtures:
        assert fixture.http_registry is True
        assert fixture.http_registry_port == 0

    with ThreadPoolExecutor(max_workers=2) as executor:
        results = list(
            executor.map(
                lambda pair: run_fixture(
                    pair[1],
                    ToolConfig(name="slug", executable=Path(sys.executable)),
                    RunOptions(run_root=pair[0] / "runs", timeout_seconds=30),
                ),
                zip(roots, fixtures),
            )
        )

    endpoints: set[str] = set()
    for fixture, result in zip(fixtures, results):
        assert compare_result(fixture, result, expected=None) == []
        record = result["commands"][0]
        assert record["argv"][-1] == "{{http_registry}}"
        endpoint = record["executed_argv"][-1]
        assert endpoint.startswith("http://127.0.0.1:")
        endpoints.add(endpoint)
        assert record["http_registry_request_counts"] == {
            "/first/bazel_registry.json": 1
        }
        assert [entry["path"] for entry in record["manifest"]] == [
            "http_registry_request_counts.json"
        ]
        with pytest.raises(OSError):
            socket.create_connection(
                ("127.0.0.1", int(endpoint.rsplit(":", 1)[1])), timeout=0.2
            )
    assert len(endpoints) == 2


def test_fixture_http_registry_bind_failure_is_bounded_and_reports_stderr(
    scratch_dir: Callable[[str], Path],
) -> None:
    root = scratch_dir("http-registry-bind-failure")
    occupied = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    occupied.bind(("127.0.0.1", 0))
    occupied.listen()
    port = occupied.getsockname()[1]
    fixture = _http_registry_fixture(root, "http-registry-bind-failure", port)

    try:
        with pytest.raises(RuntimeError, match="failed to start") as error:
            run_fixture(
                fixture,
                ToolConfig(name="slug", executable=Path(sys.executable)),
                RunOptions(run_root=root / "runs", timeout_seconds=30),
            )
    finally:
        occupied.close()

    assert "Address already in use" in str(error.value)


@pytest.mark.parametrize(
    ("mutation", "message"),
    [
        ('op = "create"\npath = "x.txt"', "create mutation requires content"),
        ('op = "delete"\npath = "x.txt"\ncontent = "x"', "delete mutation permits only path"),
        ('op = "fifo"\npath = "x.txt"\ncontent = "x"', "fifo mutation permits only op and path"),
        ('op = "fifo"\npath = "x.txt"\ndestination = "y.txt"', "fifo mutation permits only op and path"),
        ('op = "fifo"\npath = "x.txt"\nextra = true', "fifo mutation permits only"),
        ('op = "rename"\npath = "x.txt"', "rename mutation requires destination"),
        ('op = "create"\npath = "../x.txt"\ncontent = "x"', "relative workspace path"),
        ('op = "rename"\npath = "x.txt"\ndestination = "/tmp/x.txt"', "relative workspace path"),
        ('path = "x.txt"\ncontent = "x"\nfind = "old"', "content mutation permits only"),
        ('op = "raw_create"\npath = "pkg"\nname_bytes_hex = "e92e747874"', "raw_create mutation requires"),
        ('op = "raw_delete"\npath = "pkg"\nname_bytes_hex = "e92e747874"\ncontent = "x"', "raw_delete mutation permits only"),
        ('op = "raw_create"\npath = "pkg"\nname_bytes_hex = "E92e747874"\ncontent = "x"', "canonical lowercase"),
        ('op = "raw_create"\npath = "pkg"\nname_bytes_hex = "e9f"\ncontent = "x"', "even-length"),
        ('op = "raw_create"\npath = "pkg"\nname_bytes_hex = "e9zz"\ncontent = "x"', "hexadecimal"),
        ('op = "raw_create"\npath = "pkg"\nname_bytes_hex = ""\ncontent = "x"', "nonempty"),
        ('op = "raw_create"\npath = "pkg"\nname_bytes_hex = "2f"\ncontent = "x"', "final component"),
        ('op = "raw_create"\npath = "pkg"\nname_bytes_hex = "00"\ncontent = "x"', "final component"),
        ('op = "raw_create"\npath = "pkg"\nname_bytes_hex = "2e"\ncontent = "x"', "final component"),
        ('op = "raw_create"\npath = "pkg"\nname_bytes_hex = "2e2e"\ncontent = "x"', "final component"),
        ('op = "raw_create"\npath = "pkg"\nname_bytes_hex = "e92e747874"\ncontent = "x"\ndestination = "y"', "raw_create mutation permits only"),
        ('op = "raw_delete"\npath = "pkg"\nname_bytes_hex = "e92e747874"\nextra = true', "raw_delete mutation permits only"),
        ('op = "create"\npath = "x.txt"\nname_bytes_hex = "e9"\ncontent = "x"', "create mutation permits only"),
        ('op = "raw_create"\npath = "pég"\nname_bytes_hex = "e9"\ncontent = "x"', "ASCII"),
    ],
)
def test_fixture_parser_rejects_illegal_file_operations(
    scratch_dir: Callable[[str], Path], mutation: str, message: str
) -> None:
    root = scratch_dir("mutation-parser")
    (root / "workspace").mkdir()
    (root / "expected").mkdir()
    (root / "fixture.toml").write_text(
        "[fixture]\nname = \"bad-mutation\"\n\n[[commands]]\nargv = [\"query\"]\n\n[[commands.mutations]]\n"
        + mutation
        + "\n",
        encoding="utf-8",
    )
    with pytest.raises(ValueError, match=message):
        load_fixture(root)


def test_runner_file_operations_and_rejections_stay_in_workspace(
    scratch_dir: Callable[[str], Path],
) -> None:
    root = scratch_dir("mutation-runner")
    workspace = root / "workspace"
    workspace.mkdir()
    (workspace / "source.txt").write_text("source\n", encoding="utf-8")
    fixture_root = root / "fixture"
    fixture_root.mkdir()
    (fixture_root / "fixture.toml").write_text(
        """
[fixture]
name = "mutation-runner"

[[commands]]
argv = ["-c", "pass"]

[[commands.mutations]]
op = "create"
path = "created.txt"
content = "created\\n"

[[commands.mutations]]
op = "rename"
path = "created.txt"
destination = "renamed.txt"

[[commands.mutations]]
op = "delete"
path = "renamed.txt"
""".strip(),
        encoding="utf-8",
    )
    command = load_fixture(fixture_root).commands[0]
    assert _apply_mutations(workspace, command) == [
        {"op": "create", "path": "created.txt"},
        {"op": "rename", "path": "created.txt", "destination": "renamed.txt"},
        {"op": "delete", "path": "renamed.txt"},
    ]
    assert not (workspace / "renamed.txt").exists()

    def mutation_command(mutation: Mutation) -> FixtureCommand:
        return FixtureCommand(
            name="rejection", argv=("-c", "pass"), compare="semantic", mutations=(mutation,)
        )

    with pytest.raises(FileNotFoundError, match="source does not exist"):
        _apply_mutations(workspace, mutation_command(Mutation(path="missing.txt", op="delete")))
    with pytest.raises(FileExistsError, match="create destination exists"):
        _apply_mutations(
            workspace,
            mutation_command(Mutation(path="source.txt", op="create", content="duplicate\n")),
        )
    with pytest.raises(FileExistsError, match="rename destination exists"):
        _apply_mutations(
            workspace,
            mutation_command(Mutation(path="source.txt", op="rename", destination="source.txt")),
        )
    with pytest.raises(FileNotFoundError, match="existing real directory"):
        _apply_mutations(
            workspace,
            mutation_command(
                Mutation(path="missing/created.txt", op="create", content="no parent\n")
            ),
        )
    with pytest.raises(FileNotFoundError, match="existing real directory"):
        _apply_mutations(
            workspace,
            mutation_command(
                Mutation(path="source.txt", op="rename", destination="missing/renamed.txt")
            ),
        )

    directory = workspace / "directory"
    directory.mkdir()
    _apply_mutations(
        workspace,
        mutation_command(
            Mutation(path="directory", op="rename", destination="renamed-directory")
        ),
    )
    assert (workspace / "renamed-directory").is_dir()

    assert _apply_mutations(
        workspace,
        mutation_command(Mutation(path="pipe", op="fifo")),
    ) == [{"op": "fifo", "path": "pipe"}]
    pipe_mode = (workspace / "pipe").lstat().st_mode
    assert stat.S_ISFIFO(pipe_mode)
    assert stat.S_IMODE(pipe_mode) == 0o600
    _apply_mutations(
        workspace,
        mutation_command(
            Mutation(path="pipe", op="rename", destination="renamed-pipe")
        ),
    )
    assert stat.S_ISFIFO((workspace / "renamed-pipe").lstat().st_mode)
    with pytest.raises(FileExistsError, match="fifo destination exists"):
        _apply_mutations(
            workspace,
            mutation_command(Mutation(path="source.txt", op="fifo")),
        )
    with pytest.raises(FileNotFoundError, match="existing real directory"):
        _apply_mutations(
            workspace,
            mutation_command(Mutation(path="missing/pipe", op="fifo")),
        )

    target_dir = workspace / "target-dir"
    target_dir.mkdir()
    (workspace / "directory-link").symlink_to(target_dir, target_is_directory=True)
    _apply_mutations(
        workspace,
        mutation_command(Mutation(path="directory-link", op="rename", destination="renamed-directory-link")),
    )
    assert (workspace / "renamed-directory-link").is_symlink()

    (workspace / "dangling-link").symlink_to("missing-target")
    (workspace / "cycle-link").symlink_to("cycle-link")
    _apply_mutations(
        workspace,
        mutation_command(Mutation(path="dangling-link", op="rename", destination="parked-dangling-link")),
    )
    assert (workspace / "parked-dangling-link").is_symlink()
    (workspace / "deletable-dangling-link").symlink_to("missing-delete-target")
    _apply_mutations(
        workspace,
        mutation_command(Mutation(path="deletable-dangling-link", op="delete")),
    )
    assert not (workspace / "deletable-dangling-link").is_symlink()
    _apply_mutations(
        workspace,
        mutation_command(Mutation(path="cycle-link", op="rename", destination="parked-cycle-link")),
    )
    _apply_mutations(
        workspace,
        mutation_command(Mutation(path="parked-cycle-link", op="rename", destination="cycle-link")),
    )
    assert (workspace / "cycle-link").is_symlink()

    (workspace / "dangling-destination").symlink_to("missing-destination")
    with pytest.raises(FileExistsError, match="rename destination exists"):
        _apply_mutations(
            workspace,
            mutation_command(Mutation(path="source.txt", op="rename", destination="dangling-destination")),
        )
    assert (workspace / "source.txt").is_file()
    assert (workspace / "dangling-destination").is_symlink()

    outside = root / "outside"
    outside.mkdir()
    (outside / "victim.txt").write_text("outside\n", encoding="utf-8")
    (workspace / "escape").symlink_to(outside, target_is_directory=True)
    with pytest.raises(ValueError, match="escapes workspace"):
        _apply_mutations(
            workspace,
            mutation_command(Mutation(path="escape/x.txt", op="create", content="nope\n")),
        )
    with pytest.raises(ValueError, match="escapes workspace"):
        _apply_mutations(
            workspace,
            mutation_command(Mutation(path="escape/pipe", op="fifo")),
        )
    with pytest.raises(ValueError, match="escapes workspace"):
        _apply_mutations(
            workspace,
            mutation_command(Mutation(path="escape/victim.txt", op="delete")),
        )
    assert (outside / "victim.txt").is_file()


@pytest.mark.skipif(sys.platform != "linux", reason="raw filename mutations are Linux-only")
def test_runner_raw_file_operations_are_byte_exact_and_bounded(
    scratch_dir: Callable[[str], Path],
) -> None:
    root = scratch_dir("raw-mutation-runner")
    workspace = root / "workspace"
    package = workspace / "pkg"
    package.mkdir(parents=True)
    outside = root / "outside"
    outside.mkdir()

    def mutation_command(mutation: Mutation) -> FixtureCommand:
        return FixtureCommand(
            name="raw-rejection",
            argv=("-c", "pass"),
            compare="semantic",
            mutations=(mutation,),
        )

    raw_name_hex = "e92e747874"
    create = Mutation(
        path="pkg",
        op="raw_create",
        name_bytes_hex=raw_name_hex,
        content="raw\n",
    )
    assert _apply_mutations(workspace, mutation_command(create)) == [
        {
            "op": "raw_create",
            "path": "pkg",
            "name_bytes_hex": raw_name_hex,
        }
    ]
    raw_path = os.fsencode(package) + b"/" + bytes.fromhex(raw_name_hex)
    assert os.path.isfile(raw_path)
    with open(raw_path, "rb") as handle:
        assert handle.read() == b"raw\n"

    with pytest.raises(FileExistsError, match="destination exists"):
        _apply_mutations(workspace, mutation_command(create))

    delete = Mutation(
        path="pkg",
        op="raw_delete",
        name_bytes_hex=raw_name_hex,
    )
    assert _apply_mutations(workspace, mutation_command(delete)) == [
        {
            "op": "raw_delete",
            "path": "pkg",
            "name_bytes_hex": raw_name_hex,
        }
    ]
    assert not os.path.lexists(raw_path)
    with pytest.raises(FileNotFoundError, match="source does not exist"):
        _apply_mutations(workspace, mutation_command(delete))

    (package / "directory").mkdir()
    with pytest.raises(ValueError, match="regular file"):
        _apply_mutations(
            workspace,
            mutation_command(
                Mutation(
                    path="pkg",
                    op="raw_delete",
                    name_bytes_hex=b"directory".hex(),
                )
            ),
        )

    target = package / "target"
    target.write_text("target\n", encoding="utf-8")
    (package / "target-link").symlink_to("target")
    with pytest.raises(ValueError, match="regular file"):
        _apply_mutations(
            workspace,
            mutation_command(
                Mutation(
                    path="pkg",
                    op="raw_delete",
                    name_bytes_hex=b"target-link".hex(),
                )
            ),
        )
    assert target.read_text(encoding="utf-8") == "target\n"

    (workspace / "package-link").symlink_to("pkg", target_is_directory=True)
    with pytest.raises(FileNotFoundError, match="existing real directory"):
        _apply_mutations(
            workspace,
            mutation_command(
                Mutation(
                    path="package-link",
                    op="raw_create",
                    name_bytes_hex="e9",
                    content="x",
                )
            ),
        )

    (workspace / "missing-parent-link").symlink_to("missing", target_is_directory=True)
    with pytest.raises(FileNotFoundError, match="existing real directory"):
        _apply_mutations(
            workspace,
            mutation_command(
                Mutation(
                    path="missing-parent",
                    op="raw_create",
                    name_bytes_hex="e9",
                    content="x",
                )
            ),
        )
    with pytest.raises(FileNotFoundError, match="existing real directory"):
        _apply_mutations(
            workspace,
            mutation_command(
                Mutation(
                    path="missing-parent-link",
                    op="raw_create",
                    name_bytes_hex="e9",
                    content="x",
                )
            ),
        )

    (workspace / "escape").symlink_to(outside, target_is_directory=True)
    with pytest.raises(ValueError, match="escapes workspace"):
        _apply_mutations(
            workspace,
            mutation_command(
                Mutation(
                    path="escape",
                    op="raw_create",
                    name_bytes_hex="e9",
                    content="x",
                )
            ),
        )
    assert list(outside.iterdir()) == []


def test_runner_rejects_raw_file_operations_off_linux(
    scratch_dir: Callable[[str], Path],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    workspace = scratch_dir("raw-mutation-non-linux") / "workspace"
    (workspace / "pkg").mkdir(parents=True)
    command = FixtureCommand(
        name="raw-non-linux",
        argv=("-c", "pass"),
        compare="semantic",
        mutations=(
            Mutation(
                path="pkg",
                op="raw_create",
                name_bytes_hex="e9",
                content="x",
            ),
        ),
    )
    monkeypatch.setattr("tools.v2_oracle_lib.runner.sys.platform", "darwin")
    with pytest.raises(RuntimeError, match="requires a Linux host"):
        _apply_mutations(workspace, command)


def test_required_host_rejection_precedes_workspace_copy(
    scratch_dir: Callable[[str], Path],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fixture = Fixture(
        name="posix-only",
        root=Path("/fixture"),
        workspace=Path("/fixture/workspace"),
        expected=Path("/fixture/expected"),
        required_host_os="posix",
    )
    monkeypatch.setattr("tools.v2_oracle_lib.runner.os.name", "nt")
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._copy_workspace",
        lambda fixture, run_dir: pytest.fail("workspace copied"),
    )
    with pytest.raises(RuntimeError, match="requires a POSIX host"):
        run_fixture(
            fixture,
            ToolConfig(name="bazel", executable=Path("/usr/bin/bazel")),
            RunOptions(run_root=scratch_dir("required-host-run")),
        )


def test_linux_required_host_rejection_precedes_workspace_copy(
    scratch_dir: Callable[[str], Path],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fixture = Fixture(
        name="linux-only",
        root=Path("/fixture"),
        workspace=Path("/fixture/workspace"),
        expected=Path("/fixture/expected"),
        required_host_os="linux",
    )
    monkeypatch.setattr("tools.v2_oracle_lib.runner.sys.platform", "darwin")
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._copy_workspace",
        lambda fixture, run_dir: pytest.fail("workspace copied"),
    )
    with pytest.raises(RuntimeError, match="requires a Linux host"):
        run_fixture(
            fixture,
            ToolConfig(name="bazel", executable=Path("/usr/bin/bazel")),
            RunOptions(run_root=scratch_dir("linux-required-host-run")),
        )


def test_runner_expands_workspace_uri_only_in_copied_utf8_regular_files(
    scratch_dir: Callable[[str], Path],
) -> None:
    root = scratch_dir("workspace-uri-initial")
    fixture_root = root / "fixture"
    source_workspace = fixture_root / "workspace"
    expected = fixture_root / "expected"
    source_workspace.mkdir(parents=True)
    expected.mkdir()
    source_text = (
        b"first {{workspace_uri}}\r\n"
        b"second {{workspace_uri}} {{unknown_token}} {{http_registry}}\r\n"
    )
    (source_workspace / "text.txt").write_bytes(source_text)
    binary = b"\xff{{workspace_uri}}\x00"
    (source_workspace / "binary.dat").write_bytes(binary)
    outside = root / "outside.txt"
    outside.write_text("{{workspace_uri}}\n", encoding="utf-8")
    (source_workspace / "linked.txt").symlink_to(outside)
    (fixture_root / "fixture.toml").write_text(
        """
[fixture]
name = "workspace-uri-initial"

[[commands]]
argv = ["-c", "pass"]
""".strip(),
        encoding="utf-8",
    )

    result = run_fixture(
        load_fixture(fixture_root),
        ToolConfig(name="slug", executable=Path(sys.executable)),
        RunOptions(run_root=root / "runs", timeout_seconds=30),
    )
    copied_workspace = Path(result["commands"][0]["cwd"])
    workspace_uri = copied_workspace.resolve().as_uri()
    assert (copied_workspace / "text.txt").read_bytes() == (
        f"first {workspace_uri}\r\n"
        f"second {workspace_uri} {{{{unknown_token}}}} {{{{http_registry}}}}\r\n"
    ).encode("utf-8")
    assert (source_workspace / "text.txt").read_bytes() == source_text
    assert (copied_workspace / "binary.dat").read_bytes() == binary
    assert (copied_workspace / "linked.txt").is_symlink()
    assert outside.read_text(encoding="utf-8") == "{{workspace_uri}}\n"


def test_mutations_expand_workspace_uri_operands_but_record_raw_templates(
    scratch_dir: Callable[[str], Path],
) -> None:
    workspace = scratch_dir("workspace-uri-mutations") / "workspace"
    workspace.mkdir()
    workspace_uri = workspace.resolve().as_uri()
    (workspace / "message.txt").write_text(f"before {workspace_uri}\n", encoding="utf-8")
    (workspace / "content.txt").write_text("old\n", encoding="utf-8")
    raw_find = "before {{workspace_uri}}"
    raw_replace = "after {{workspace_uri}}"
    raw_content = "created {{workspace_uri}} {{unknown_token}}\n"
    raw_path = "literal-{{workspace_uri}}.txt"
    raw_destination = "renamed-{{workspace_uri}}.txt"
    command = FixtureCommand(
        name="workspace-uri-mutations",
        argv=("-c", "pass"),
        compare="semantic",
        mutations=(
            Mutation(path="message.txt", find=raw_find, replace=raw_replace),
            Mutation(path=raw_path, op="create", content=raw_content),
            Mutation(path=raw_path, op="rename", destination=raw_destination),
            Mutation(path="content.txt", content="replacement {{workspace_uri}}\n"),
        ),
    )

    applied = _apply_mutations(workspace, command)
    assert (workspace / "message.txt").read_text(encoding="utf-8") == f"after {workspace_uri}\n"
    assert (workspace / raw_destination).read_text(encoding="utf-8") == (
        f"created {workspace_uri} {{{{unknown_token}}}}\n"
    )
    assert not (workspace / raw_path).exists()
    assert (workspace / "content.txt").read_text(encoding="utf-8") == (
        f"replacement {workspace_uri}\n"
    )
    assert applied == [
        {
            "path": "message.txt",
            "find": raw_find,
            "replace": raw_replace,
            "old_digest_hint": str(len(f"before {workspace_uri}\n")),
        },
        {"op": "create", "path": raw_path, "content": raw_content},
        {"op": "rename", "path": raw_path, "destination": raw_destination},
        {
            "path": "content.txt",
            "find": None,
            "replace": None,
            "content": "replacement {{workspace_uri}}\n",
            "old_digest_hint": str(len("old\n")),
        },
    ]


def test_runner_preserves_registry_argv_and_conditional_http_registry_substitution() -> None:
    tool = ToolConfig(name="slug", executable=Path(sys.executable))
    fixture = Fixture(
        name="transport-tokens",
        root=Path("/fixture"),
        workspace=Path("/fixture/workspace"),
        expected=Path("/fixture/expected"),
    )
    command = FixtureCommand(
        name="transport-tokens",
        argv=("-c", "pass", "--registry=file://%workspace%/registry", "{{http_registry}}"),
        compare="semantic",
    )
    assert _argv(tool, fixture, command, Path("/tmp/output-base")) == [
        str(Path(sys.executable)),
        "-c",
        "pass",
        "--registry=file://%workspace%/registry",
        "{{http_registry}}",
    ]


def _startup_bep(path: Path, combined_forms: list[object], payload_label: str = "original") -> None:
    options = []
    for value in combined_forms:
        if value is None:
            options.append({})
        elif isinstance(value, dict):
            options.append(value)
        else:
            options.append({"combinedForm": value})
    path.write_text(
        "\n".join(
            [
                json.dumps({"id": {"started": {}}, "started": {"uuid": "ignored"}}),
                json.dumps(
                    {
                        "id": {
                            "structuredCommandLine": {
                                "commandLineLabel": "original"
                            }
                        },
                        "structuredCommandLine": {
                            "commandLineLabel": payload_label,
                            "sections": [
                                {
                                    "sectionLabel": "startup options",
                                    "optionList": {"option": options},
                                },
                                {"sectionLabel": "command", "chunkList": {}},
                            ],
                        },
                    }
                ),
            ]
        )
        + "\n",
        encoding="utf-8",
    )


def test_startup_diagnostics_preserve_absent_duplicates_and_exact_rc_messages(
    scratch_dir: Callable[[str], Path],
) -> None:
    root = scratch_dir("startup-diagnostics")
    workspace = root / "workspace"
    run_dir = root / "run"
    output_base = root / "output-base"
    workspace.mkdir()
    run_dir.mkdir()
    output_base.mkdir()
    bep = run_dir / "startup.json"
    _startup_bep(
        bep,
        [
            f"--output_base={output_base}",
            None,
            "--host_jvm_args=-Dduplicate",
            "--host_jvm_args=-Dduplicate",
        ],
    )
    stderr = (
        "INFO: Reading 'startup' options from "
        f"{workspace}/startup-diagnostics.bazelrc: "
        "--host_jvm_args=-Dfile.encoding=ISO-8859-1, "
        "--host_jvm_args=-Dfile.encoding=UTF-8\n"
        "INFO: unrelated\n"
        "Reading 'startup' options from partial\n"
    )
    combined, announcements = _extract_startup_diagnostics(
        bep,
        stderr,
        path_replacements(
            workspace=workspace, run_dir=run_dir, output_base=output_base
        ),
    )
    assert combined == [
        "--output_base=<output_base>",
        "",
        "--host_jvm_args=-Dduplicate",
        "--host_jvm_args=-Dduplicate",
    ]
    assert announcements == [
        "Reading 'startup' options from <workspace>/startup-diagnostics.bazelrc: "
        "--host_jvm_args=-Dfile.encoding=ISO-8859-1, "
        "--host_jvm_args=-Dfile.encoding=UTF-8"
    ]


@pytest.mark.parametrize(
    ("payload", "message"),
    [
        ("[]\n", "object"),
        ("{}\n", "original"),
        (
            json.dumps(
                {
                    "id": {
                        "structuredCommandLine": {"commandLineLabel": "original"}
                    },
                    "structuredCommandLine": {
                        "commandLineLabel": "original",
                        "sections": [],
                    },
                }
            )
            + "\n",
            "startup options",
        ),
    ],
)
def test_startup_diagnostics_reject_schema_and_cardinality(
    scratch_dir: Callable[[str], Path],
    payload: str, message: str
) -> None:
    bep = scratch_dir("startup-schema") / "startup.json"
    bep.write_text(payload, encoding="utf-8")
    with pytest.raises(RuntimeError, match=message):
        _extract_startup_diagnostics(bep, "", {})


@pytest.mark.parametrize("value", [1, {"optionName": "synthetic"}])
def test_startup_diagnostics_reject_nonstring_or_nonempty_missing_combined_form(
    scratch_dir: Callable[[str], Path], value: object
) -> None:
    bep = scratch_dir("startup-schema-value") / "startup.json"
    _startup_bep(bep, [value])
    with pytest.raises(RuntimeError, match="combinedForm"):
        _extract_startup_diagnostics(bep, "", {})
    _startup_bep(bep, [], "not-original")
    with pytest.raises(RuntimeError, match="payload label"):
        _extract_startup_diagnostics(bep, "", {})


@pytest.mark.parametrize(
    ("raw", "expected"),
    [
        ("127.0.0.1:1234", ("127.0.0.1", 1234)),
        ("[::1]:4321", ("::1", 4321)),
    ],
)
def test_parse_loopback_endpoint(raw: str, expected: tuple[str, int]) -> None:
    assert _parse_loopback_endpoint(raw) == expected


@pytest.mark.parametrize(
    "raw",
    ["example.com:1234", "127.0.0.1:0", "::1:1234", "[::1]", "garbage"],
)
def test_parse_loopback_endpoint_rejects_invalid_values(raw: str) -> None:
    with pytest.raises(RuntimeError, match="endpoint"):
        _parse_loopback_endpoint(raw)


def test_server_epochs_are_stable_and_reject_endpoint_changes() -> None:
    epochs = ServerEpochs()
    first = BazelServerIdentity(101, "one", ("127.0.0.1", 1001))
    second = BazelServerIdentity(102, "two", ("::1", 1002))
    assert epochs.observe(first) == 1
    assert epochs.observe(first) == 1
    assert epochs.observe(second) == 2
    with pytest.raises(RuntimeError, match="endpoint changed"):
        epochs.observe(BazelServerIdentity(101, "one", ("127.0.0.1", 9999)))
    assert epochs.identities == (first, second)


def test_bazel_identity_rejects_missing_stale_and_unreachable_metadata(
    scratch_dir: Callable[[str], Path],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    output_base = scratch_dir("bazel-identity")
    server = output_base / "server"
    server.mkdir()
    with pytest.raises(RuntimeError, match="server.pid.txt"):
        _read_bazel_server_identity(output_base)
    (server / "server.pid.txt").write_text("4321\n", encoding="utf-8")
    (server / "server.starttime").write_text("99\n", encoding="utf-8")
    (server / "command_port").write_text("127.0.0.1:9876\n", encoding="utf-8")
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._process_identity_alive", lambda identity: False
    )
    with pytest.raises(RuntimeError, match="stale"):
        _read_bazel_server_identity(output_base)
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._process_identity_alive", lambda identity: True
    )
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._endpoint_reachable", lambda endpoint: False
    )
    with pytest.raises(RuntimeError, match="unreachable"):
        _read_bazel_server_identity(output_base)


def test_opted_runner_executes_one_process_per_row_and_observes_every_epoch(
    scratch_dir: Callable[[str], Path],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    root = scratch_dir("startup-runner")
    workspace = root / "fixture" / "workspace"
    workspace.mkdir(parents=True)
    (workspace / "BUILD.bazel").write_text("", encoding="utf-8")
    commands = (
        FixtureCommand(
            name="uncaptured-first",
            argv=("query", "//:BUILD.bazel"),
            compare="semantic",
            startup_argv=("--host_jvm_args=-Done",),
            env=(("ROW", "first"),),
        ),
        FixtureCommand(
            name="captured-second",
            argv=("query", "//:BUILD.bazel"),
            compare="semantic",
            capture_server_epoch=True,
        ),
        FixtureCommand(
            name="diagnostic-third",
            argv=("query", "//:BUILD.bazel"),
            compare="semantic",
            capture_server_epoch=True,
            capture_startup_diagnostics=True,
        ),
    )
    fixture = Fixture(
        name="startup-runner",
        root=workspace.parent,
        workspace=workspace,
        expected=workspace.parent / "expected",
        daemon=True,
        startup_argv=("--nosystem_rc",),
        env=(("BASELINE", "fixture"), ("ROW", "fixture")),
        observe_server_epochs=True,
        commands=commands,
    )
    calls: list[tuple[list[str], dict[str, str]]] = []

    def fake_run(
        argv: list[str], **kwargs: object
    ) -> subprocess.CompletedProcess[str]:
        calls.append((list(argv), dict(kwargs["env"])))  # type: ignore[arg-type]
        bep_args = [
            arg for arg in argv if arg.startswith("--build_event_json_file=")
        ]
        if bep_args:
            assert len(bep_args) == 1
            _startup_bep(Path(bep_args[0].split("=", 1)[1]), ["--nosystem_rc"])
        return subprocess.CompletedProcess(argv, 0, "//:BUILD.bazel\n", "")

    identities = iter(
        [
            BazelServerIdentity(101, "one", ("127.0.0.1", 1001)),
            BazelServerIdentity(102, "two", ("127.0.0.1", 1002)),
            BazelServerIdentity(102, "two", ("127.0.0.1", 1002)),
        ]
    )
    shutdown: list[tuple[BazelServerIdentity, ...]] = []
    monkeypatch.setattr("tools.v2_oracle_lib.runner.subprocess.run", fake_run)
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._read_bazel_server_identity",
        lambda output_base: next(identities),
    )
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._shutdown_bazel_daemon",
        lambda *args: shutdown.append(args[5]),
    )
    tool = ToolConfig(name="bazel", executable=Path("/usr/bin/bazel"))
    result = run_fixture(fixture, tool, RunOptions(run_root=root / "runs"))
    assert len(calls) == len(commands)
    assert [record["name"] for record in result["commands"]] == [command.name for command in commands]
    assert calls[0][0][2:5] == ["--nosystem_rc", "--host_jvm_args=-Done", "query"]
    assert calls[0][1]["BASELINE"] == "fixture"
    assert calls[0][1]["ROW"] == "first"
    assert "server_epoch" not in result["commands"][0]
    assert result["commands"][1]["server_epoch"] == 2
    assert result["commands"][2]["server_epoch"] == 2
    bep_paths = [
        arg
        for argv, _ in calls
        for arg in argv
        if arg.startswith("--build_event_json_file=")
    ]
    assert len(bep_paths) == len(set(bep_paths)) == 1
    assert bep_paths[0].endswith("/startup-bep/03.json")
    assert calls[2][0][-1] == bep_paths[0]
    assert not (Path(result["run_dir"]) / "startup-bep").exists()
    assert shutdown == [
        (
            BazelServerIdentity(101, "one", ("127.0.0.1", 1001)),
            BazelServerIdentity(102, "two", ("127.0.0.1", 1002)),
        )
    ]
    monkeypatch.setattr("tools.v2_oracle_lib.runner._read_bazel_server_identity", lambda _: BazelServerIdentity(103, "three", ("127.0.0.1", 1003)))
    monkeypatch.setattr("tools.v2_oracle_lib.runner.shutil.rmtree", lambda _: (_ for _ in ()).throw(OSError("purge failed")))
    with pytest.raises(OSError, match="purge failed"):
        run_fixture(fixture, tool, RunOptions(run_root=root / "purge-runs"))


def test_slug_epoch_observation_refuses_before_workspace_copy(
    scratch_dir: Callable[[str], Path],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fixture = Fixture(
        name="slug-refusal",
        root=Path("/fixture"),
        workspace=Path("/fixture/workspace"),
        expected=Path("/fixture/expected"),
        daemon=True,
        observe_server_epochs=True,
    )
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._copy_workspace",
        lambda fixture, run_dir: pytest.fail("workspace copied"),
    )
    with pytest.raises(RuntimeError, match="authenticated Slug Status"):
        run_fixture(
            fixture,
            ToolConfig(name="slug", executable=Path("/slug")),
            RunOptions(run_root=scratch_dir("slug-refusal-run")),
        )


def test_bazel_shutdown_reuses_fixture_baseline_environment_cwd_and_waits(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    calls: list[tuple[list[str], Path, dict[str, str]]] = []
    waited: list[tuple[BazelServerIdentity, ...]] = []

    def fake_run(
        argv: list[str], **kwargs: object
    ) -> subprocess.CompletedProcess[str]:
        calls.append(
            (
                argv,
                Path(str(kwargs["cwd"])),
                dict(kwargs["env"]),  # type: ignore[arg-type]
            )
        )
        return subprocess.CompletedProcess(argv, 0, "", "")

    monkeypatch.setattr("tools.v2_oracle_lib.runner.subprocess.run", fake_run)
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._wait_for_bazel_shutdown",
        lambda identities, timeout_seconds: waited.append(tuple(identities)),
    )
    identity = BazelServerIdentity(101, "one", ("127.0.0.1", 1001))
    _shutdown_bazel_daemon(
        ToolConfig(name="bazel", executable=Path("/usr/bin/bazel")),
        Path("/tmp/output-base"),
        Path("/tmp/workspace"),
        ("--nosystem_rc", "--noworkspace_rc", "--nohome_rc"),
        (("BAZELRC", ""),),
        (identity,),
        5,
    )
    assert calls[0][0] == [
        "/usr/bin/bazel",
        "--output_base=/tmp/output-base",
        "--nosystem_rc",
        "--noworkspace_rc",
        "--nohome_rc",
        "shutdown",
    ]
    assert calls[0][1] == Path("/tmp/workspace")
    assert calls[0][2]["BAZELRC"] == ""
    assert all("--host_jvm_args" not in arg for arg in calls[0][0])
    assert waited == [(identity,)]


def test_bazel_shutdown_exit_and_death_timeout_are_failures(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner.subprocess.run",
        lambda *args, **kwargs: subprocess.CompletedProcess(args[0], 2, "", "bad"),
    )
    with pytest.raises(RuntimeError, match="exit code 2"):
        _shutdown_bazel_daemon(
            ToolConfig(name="bazel", executable=Path("/usr/bin/bazel")),
            Path("/tmp/output-base"),
            Path("/tmp/workspace"),
            (),
            (),
            (),
            1,
        )
    identity = BazelServerIdentity(101, "one", ("127.0.0.1", 1001))
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._process_identity_alive", lambda identity: True
    )
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._endpoint_reachable", lambda endpoint: False
    )
    with pytest.raises(RuntimeError, match="did not terminate"):
        _wait_for_bazel_shutdown((identity,), 0)
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._process_identity_alive", lambda identity: False
    )
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._endpoint_reachable", lambda endpoint: True
    )
    with pytest.raises(RuntimeError, match="reachable endpoints=1"):
        _wait_for_bazel_shutdown((identity,), 0)


def test_runner_preserves_primary_failure_when_bazel_cleanup_also_fails(
    scratch_dir: Callable[[str], Path],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    root = scratch_dir("startup-cleanup-chain")
    workspace = root / "fixture" / "workspace"
    workspace.mkdir(parents=True)
    fixture = Fixture(
        name="startup-cleanup-chain",
        root=workspace.parent,
        workspace=workspace,
        expected=workspace.parent / "expected",
        daemon=True,
        observe_server_epochs=True,
        commands=(
            FixtureCommand(
                name="execution-failure",
                argv=("query", "//:BUILD.bazel"),
                compare="semantic",
                mutations=(
                    Mutation(path="missing", find="old", replace="new"),
                ),
            ),
        ),
    )
    cleanup_error = RuntimeError("cleanup failure")
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._shutdown_bazel_daemon",
        lambda *args: (_ for _ in ()).throw(cleanup_error),
    )
    with pytest.raises(FileNotFoundError) as failure:
        run_fixture(
            fixture,
            ToolConfig(name="bazel", executable=Path("/usr/bin/bazel")),
            RunOptions(run_root=root / "runs"),
        )
    assert failure.value.__cause__ is cleanup_error


def test_nonroot_startup_fixture_has_exact_22_command_contract() -> None:
    fixture = load_fixture(FIXTURES / "nonroot-interim-module-graph")
    assert fixture.startup_argv == (
        "--nosystem_rc",
        "--noworkspace_rc",
        "--nohome_rc",
    )
    assert fixture.env == (("BAZELRC", ""),)
    assert fixture.observe_server_epochs
    appended = fixture.commands[14:]
    assert [command.name for command in appended] == [
        "fresh_conflicting_last_wins_utf8",
        "fresh_conflicting_cli_startup_diagnostics",
        "reordered_same_multiset_retains_utf8",
        "reordered_cli_startup_diagnostics",
        "rc_source_change_same_multiset_reuses",
        "rc_source_startup_diagnostics",
        "occurrence_change_restarts_latin1",
        "zero_occurrences_restores_default",
    ]
    assert len(fixture.commands) == 22
    query_argv = (
        "query",
        "//:BUILD.bazel",
        "--lockfile_mode=off",
        "--registry=file://%workspace%/registry",
        "--output=label",
        "--noshow_progress",
    )
    assert [command.argv for command in appended if command.capture_startup_diagnostics] == [
        query_argv,
        query_argv,
        (*query_argv, "--announce_rc"),
    ]
    assert [len(command.mutations) for command in appended] == [
        7,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ]
    assert all(
        command.manifest_roots == ()
        for command in appended
        if command.capture_startup_diagnostics
    )
    assert all(command.stdout_patterns == (r"\A//:BUILD\.bazel\Z",) for command in appended if command.capture_startup_diagnostics)


def test_compare_checks_only_declared_startup_capture_fields() -> None:
    captured = FixtureCommand(
        name="captured",
        argv=("query", "//:BUILD.bazel"),
        compare="semantic",
        capture_server_epoch=True,
        capture_startup_diagnostics=True,
    )
    uncaptured = FixtureCommand(
        name="uncaptured", argv=("query", "//:BUILD.bazel"), compare="semantic"
    )
    fixture = Fixture(
        name="startup-compare",
        root=Path("/fixture"),
        workspace=Path("/fixture/workspace"),
        expected=Path("/fixture/expected"),
        commands=(captured, uncaptured),
    )
    expected = {
        "commands": [
            {
                "exit_code": 0,
                "manifest": [],
                "server_epoch": 2,
                "startup_combined_forms": ["one", "", "two"],
                "startup_announcements": ["announcement"], "stdout": "//:BUILD.bazel\n",
            },
            {"exit_code": 0, "manifest": [], "server_epoch": 99},
        ]
    }
    actual = {
        "tool": "bazel",
        "commands": [
            {
                "exit_code": 0,
                "normalized_stdout": "",
                "normalized_stderr": "",
                "manifest": [],
                "server_epoch": 3,
                "startup_combined_forms": ["one", "two"],
                "startup_announcements": [], "stdout": "//:BUILD.bazel\n",
            },
            {
                "exit_code": 0,
                "normalized_stdout": "",
                "normalized_stderr": "",
                "manifest": [],
                "server_epoch": 1,
            },
        ],
    }
    assert compare_result(fixture, actual, expected) == [
        "captured: server_epoch differs from oracle",
        "captured: startup_combined_forms differs from oracle",
        "captured: startup_announcements differs from oracle",
    ]
    actual["commands"][0]["stdout"] = "//:BUILD.bazel"
    assert "captured: stdout differs from oracle" in compare_result(fixture, actual, expected)
    missing = {"commands": [{"exit_code": 0, "manifest": []}, expected["commands"][1]]}
    failures = compare_result(fixture, actual, missing)
    assert "captured: server_epoch is missing from oracle" in failures
    assert "captured: startup_combined_forms is missing from oracle" in failures
    assert "captured: startup_announcements is missing from oracle" in failures


def test_compare_selects_only_matching_tool_message_shape() -> None:
    command = FixtureCommand(
        name="tool-shape",
        argv=("build", "@generated//:generated.txt"),
        compare="message_shape",
        expected_exit=0,
        stdout_contains=("common",),
        bazel_stderr_contains=("Bazel source file",),
        slug_stderr_patterns=(r'^\{"success":true\}$',),
    )
    fixture = Fixture(
        name="tool-shape",
        root=Path("/fixture"),
        workspace=Path("/fixture/workspace"),
        expected=Path("/fixture/expected"),
        commands=(command,),
    )

    def result(tool: str, stderr: str) -> dict[str, object]:
        return {
            "tool": tool,
            "commands": [{
                "exit_code": 0,
                "normalized_stdout": "common",
                "normalized_stderr": stderr,
            }],
        }

    assert compare_result(fixture, result("bazel", "Bazel source file"), None) == []
    assert compare_result(fixture, result("slug", '{"success":true}'), None) == []
    assert compare_result(fixture, result("bazel", '{"success":true}'), None) == [
        "tool-shape: stderr did not contain 'Bazel source file'"
    ]
    assert compare_result(fixture, result("slug", "Bazel source file"), None) == [
        'tool-shape: stderr did not match /^\\{"success":true\\}$/'
    ]


def test_compare_rejects_incomplete_or_unknown_tool_shape_contract() -> None:
    command = FixtureCommand(
        name="tool-shape",
        argv=("build", "//:target"),
        compare="message_shape",
        bazel_stderr_contains=("Bazel",),
    )
    fixture = Fixture(
        name="tool-shape",
        root=Path("/fixture"),
        workspace=Path("/fixture/workspace"),
        expected=Path("/fixture/expected"),
        commands=(command,),
    )
    actual = {
        "tool": "bazel",
        "commands": [{"exit_code": 0, "normalized_stdout": "", "normalized_stderr": "Bazel"}],
    }
    assert compare_result(fixture, actual, None) == [
        "tool-shape: tool-specific shape contract is incomplete for 'bazel'"
    ]
    complete = FixtureCommand(
        name="tool-shape",
        argv=("build", "//:target"),
        compare="message_shape",
        bazel_stderr_contains=("Bazel",),
        slug_stderr_contains=("Slug",),
    )
    fixture = Fixture(**{**fixture.__dict__, "commands": (complete,)})
    actual["tool"] = "other"
    assert compare_result(fixture, actual, None) == [
        "tool-shape: tool-specific shape contract is incomplete for 'other'"
    ]


def test_fixture_parser_requires_both_tool_shape_contracts(
    scratch_dir: Callable[[str], Path],
) -> None:
    fixture_root = scratch_dir("tool-shape-parser")
    (fixture_root / "fixture.toml").write_text(
        """
[fixture]
name = "tool-shape-parser"

[[commands]]
argv = ["build", "//:target"]
bazel_stderr_contains = ["Bazel"]
""".strip(),
        encoding="utf-8",
    )
    with pytest.raises(ValueError, match="requires both Bazel and Slug"):
        load_fixture(fixture_root)


def test_generated_source_fixture_has_distinct_bazel_and_slug_shapes() -> None:
    command = load_fixture(FIXTURES / "module-extension-use-repo").commands[0]
    assert "@@+ext+generated//:generated.txt is a source file" in command.bazel_stderr_contains
    assert command.slug_stderr_patterns == (
        r'\A\{"success":true,"command":"build","target_count":1,"loaded_package_count":1,"analyzed_target_count":0,"declared_action_count":0,"runtime_mode":"one-shot","completed_boundary":"dice_exported_source_file"\}\n?\Z',
    )


def test_normalize_text_strips_host_specific_noise(scratch_dir: Callable[[str], Path]) -> None:
    workspace = scratch_dir("normalize") / "workspace"
    workspace.mkdir()
    text = f"\x1b[31m{workspace}\\pkg\\x built in 1.25s id 123e4567-e89b-12d3-a456-426614174000\x1b[0m"
    normalized = normalize_text(text, path_replacements(workspace=workspace))
    assert "\x1b" not in normalized
    assert "<workspace>/pkg/x" in normalized
    assert "<duration>" in normalized
    assert "<uuid>" in normalized


def test_normalize_text_replaces_percent_encoded_workspace_uri(
    scratch_dir: Callable[[str], Path],
) -> None:
    workspace = scratch_dir("normalize-uri") / "space café"
    workspace.mkdir()
    workspace_uri = workspace.resolve().as_uri()
    assert "%20" in workspace_uri
    assert "%C3%A9" in workspace_uri
    assert normalize_text(workspace_uri, path_replacements(workspace=workspace)) == "file://<workspace>"


def test_normalize_text_strips_prior_run_workspace_paths() -> None:
    text = (
        "old --workspace_directory=c:/users/walter gray/appdata/local/temp/slug-v2-oracle/"
        "runs/query-basic/20260626-201440-11824-bazel/workspace/pkg/BUILD.bazel\n"
        "new --workspace_directory=c:/dev/kuro/target/v2o/"
        "runs/query-basic/20260626-201458-16100-bazel/workspace"
    )
    normalized = normalize_text(text)
    assert "<workspace>/pkg/BUILD.bazel" in normalized
    assert "--workspace_directory=<workspace>" in normalized
    assert "slug-v2-oracle/runs" not in normalized
    assert "target/v2o/runs" not in normalized


def test_manifest_records_digest_and_mode(scratch_dir: Callable[[str], Path]) -> None:
    root = scratch_dir("manifest")
    output = root / "out.txt"
    output.write_bytes(b"hello\n")
    manifest = collect_manifest(root)
    file_entry = next(entry for entry in manifest if entry["path"] == "out.txt")
    assert file_entry["type"] == "file"
    assert file_entry["digest"] == "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03"
    assert file_entry["mode"].startswith("0o")


def test_compare_writes_compact_failure_artifact(scratch_dir: Callable[[str], Path]) -> None:
    fixture = load_fixture(FIXTURES / "version-bazel9")
    actual = {
        "commands": [
            {
                "exit_code": 0,
                "normalized_stdout": "Slug V1",
                "normalized_stderr": "",
                "manifest": [],
            }
        ]
    }
    failures = compare_result(fixture, actual, expected=None)
    assert failures
    artifact = write_failure_artifacts(scratch_dir("compare"), fixture, failures, actual, expected=None)
    assert (artifact / "failures.txt").is_file()
    assert "Slug V2" in (artifact / "failures.txt").read_text(encoding="utf-8")


def test_runner_copies_workspace_and_applies_mutation(scratch_dir: Callable[[str], Path]) -> None:
    tmp_path = scratch_dir("runner")
    fixture_root = tmp_path / "fixture"
    workspace = fixture_root / "workspace"
    expected = fixture_root / "expected"
    workspace.mkdir(parents=True)
    expected.mkdir()
    (workspace / "message.txt").write_text("one\n", encoding="utf-8")
    (fixture_root / "fixture.toml").write_text(
        """
[fixture]
name = "runner-smoke"
comparison = "message_shape"
manifest_roots = ["message.txt"]

[[commands]]
name = "print_message"
argv = ["-c", "import os; from pathlib import Path; print(Path('message.txt').read_text().strip()); print(os.environ['SLUG_ORACLE_ENV_SMOKE'])"]
compare = "message_shape"
expected_exit = 0
stdout_patterns = ["two", "env-set"]

[commands.env]
SLUG_ORACLE_ENV_SMOKE = "env-set"

[[commands.mutations]]
path = "message.txt"
find = "one"
replace = "two"
""".strip(),
        encoding="utf-8",
    )
    fixture = load_fixture(fixture_root)
    result = run_fixture(
        fixture,
        ToolConfig(name="slug", executable=Path(sys.executable)),
        RunOptions(run_root=tmp_path / "runs", timeout_seconds=30),
    )
    failures = compare_result(fixture, result, expected=None)
    assert failures == []
    assert (workspace / "message.txt").read_text(encoding="utf-8") == "one\n"
    assert result["commands"][0]["env_overrides"] == {"SLUG_ORACLE_ENV_SMOKE": "env-set"}
    assert result["commands"][0]["manifest"][0]["digest"]


def test_cli_list_outputs_fixture_names() -> None:
    completed = subprocess.run(
        [sys.executable, str(ROOT / "tools" / "v2_oracle"), "list"],
        cwd=ROOT,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    assert completed.returncode == 0, completed.stderr
    assert "empty-module-build" in completed.stdout


def test_expected_oracle_metadata_is_documented() -> None:
    for fixture in discover_fixtures(FIXTURES):
        data = json.loads(fixture.expected_oracle.read_text(encoding="utf-8"))
        assert data["fixture"] == fixture.name
        assert isinstance(data["generated"], bool)
        if data["generated"]:
            assert data["tool"] == "bazel"
            assert data["commands"]
        else:
            assert data["oracle_notes"]

def test_validate_evidence_accepts_reapi_rows(scratch_dir: Callable[[str], Path]) -> None:
    evidence = scratch_dir("evidence") / "evidence.jsonl"
    evidence.write_text(
        json.dumps(
            {
                "executor_boundary": "reapi",
                "backend": "nativelink",
                "reapi_actions": 1,
                "direct_local_actions": 0,
                "action_digest": "abc/1",
                "uploaded_digests": ["def/2"],
                "materialized_outputs": ["ghi/3"],
                "what_ran": ["Remote"],
            }
        )
        + "\n",
        encoding="utf-8",
    )
    assert validate_evidence(evidence) == []


def test_validate_evidence_rejects_direct_local_rows(scratch_dir: Callable[[str], Path]) -> None:
    evidence = scratch_dir("evidence-bad") / "evidence.jsonl"
    evidence.write_text(
        json.dumps(
            {
                "executor_boundary": "local",
                "backend": "local",
                "reapi_actions": 0,
                "direct_local_actions": 1,
                "action_digests": [],
                "uploaded_digests": [],
                "materialized_outputs": [],
                "what_ran": ["Local"],
            }
        )
        + "\n",
        encoding="utf-8",
    )
    failures = validate_evidence(evidence)
    assert any("executor_boundary" in failure for failure in failures)
    assert any("direct_local_actions" in failure for failure in failures)
    assert any("forbidden what_ran" in failure for failure in failures)


def test_cli_validate_evidence_outputs_status(scratch_dir: Callable[[str], Path]) -> None:
    evidence = scratch_dir("evidence-cli") / "evidence.jsonl"
    evidence.write_text(
        json.dumps(
            {
                "executor_boundary": "reapi",
                "backend": "nativelink",
                "reapi_actions": 1,
                "direct_local_actions": 0,
                "action_digests": ["abc/1"],
                "uploaded_digests": ["def/2"],
                "materialized_outputs": ["ghi/3"],
                "what_ran": [],
            }
        )
        + "\n",
        encoding="utf-8",
    )
    completed = subprocess.run(
        [sys.executable, str(ROOT / "tools" / "v2_oracle"), "validate-evidence", str(evidence)],
        cwd=ROOT,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    assert completed.returncode == 0, completed.stderr
    assert '"status": "ok"' in completed.stdout


@pytest.fixture
def nativelink_stub(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Callable[[str], Path]:
    ports = iter((12000, 12001))
    monkeypatch.setattr(nativelink, "READY_TIMEOUT_SECONDS", 2)
    monkeypatch.setattr(nativelink, "_free_port", lambda: next(ports))
    monkeypatch.setattr(nativelink, "_port_ready", lambda _port: True)

    def write_stub(code: str) -> Path:
        binary = tmp_path / "nativelink-stub"
        binary.write_text(f"#!{sys.executable}\n{code}", encoding="utf-8")
        binary.chmod(0o700)
        return binary

    return write_stub


def test_nativelink_worker_marker_survives_split_reads_and_tail_eviction() -> None:
    prefix = b"x" * (nativelink.LOG_READ_BYTES - 8)
    suffix = b"y" * nativelink.LOG_TAIL_BYTES + b"\xff-last"
    stream = io.BytesIO(prefix + nativelink.READY_SIGNAL + suffix)
    log = nativelink._NativeLinkLog()

    log.collect(stream)

    assert log.worker_ready.is_set()
    assert log.tail() == suffix[-nativelink.LOG_TAIL_BYTES:]
    assert stream.closed


def test_nativelink_probe_binds_fresh_action_rows_to_each_exit_fence() -> None:
    command = b"9d7bd4dba96d932649823ca09229df6ee03296e035d3a816aff2bd6f923a8b31"
    root = b"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    action = b"857e610b7744e416d135fabf5228b467adc99de2c8bace853e8e983d7df4495f"
    marker = (
        b"  \x1b[2m2026-12-15T03:17:03.483882Z\x1b[0m "
        b"\x1b[34mDEBUG\x1b[0m nativelink_worker::running_actions_manager: Worker received action, "
        b'action_info: ActionInfo { command_digest: DigestInfo("' + command
        + b'-354"), input_root_digest: DigestInfo("' + root + b'-0"), timeout: 0ns, '
        b'platform_properties: {"slug-native-support-abi": "linux-x86_64-v1"}, priority: 0, '
        b"load_timestamp: SystemTime { tv_sec: 1797304623, tv_nsec: 483828496 }, "
        b"insert_timestamp: SystemTime { tv_sec: 1797304623, tv_nsec: 483605275 }, "
        b'unique_qualifier: Cacheable(ActionUniqueKey { instance_name: "", digest_function: Sha256, '
        b'digest: DigestInfo("' + action + b'-141") }) }\n'
    )
    fence = nativelink.worker_exec_custody.PROBE_EXIT_LOG

    def capture(data: bytes) -> nativelink._NativeLinkLog:
        log = nativelink._NativeLinkLog(probe=True)
        log.collect(io.BytesIO(data))
        return log

    noise = b"unrelated log row\n" * nativelink.LOG_READ_BYTES
    prefix = b"x" * (nativelink.LOG_READ_BYTES - 26) + b"\n"
    log = capture(prefix + marker + fence + b"1\n" + noise + marker + fence + b"2\n")
    log.probe_checkpoint(2, closed=True)
    assert log.probe_action(2) == action.decode() + "/141"
    assert len(log.tail()) == nativelink.LOG_TAIL_BYTES
    for invalid in (
        fence + b"1\n", marker, marker + marker + fence + b"1\n",
        marker + fence + b"2\n", marker + fence + b"1\n" + marker,
        marker.replace(b"digest_function: Sha256", b"digest_function: Sha1") + fence + b"1\n",
        marker.replace(b'timeout: 0ns', b'timeout: 0ns, unique_qualifier: counterfeit') + fence + b"1\n",
        marker.replace(b'platform_properties: {', b'platform_properties: {"unclosed": "') + fence + b"1\n",
        b"x" * (nativelink.LOG_TAIL_BYTES + 1) + b"\n" + marker + fence + b"1\n",
    ):
        with pytest.raises(nativelink.NativeLinkExecutableCustodyError, match="stream"):
            capture(invalid).probe_checkpoint(1, closed=True)


def test_nativelink_durable_cas_capacity_leaves_fast_cache_and_ac_unchanged(tmp_path: Path) -> None:
    config = tmp_path / "config.json5"
    nativelink.write_config(config, tmp_path, 12000, 12001)
    baseline = config.read_text()
    assert baseline.count("max_bytes: 1000000000") == 3
    nativelink.write_config(config, tmp_path, 12000, 12001, cas_retention_bytes=3 << 30)
    retained = config.read_text()
    assert retained == baseline.replace(
        f'temp_path: "{tmp_path}/cas/slow-temp",\n            eviction_policy: {{ max_bytes: 1000000000 }}',
        f'temp_path: "{tmp_path}/cas/slow-temp",\n            eviction_policy: {{ max_bytes: {3 << 30} }}',
    )
    assert retained != baseline
    with pytest.raises(ValueError, match="positive u64"):
        nativelink.write_config(config, tmp_path, 12000, 12001, cas_retention_bytes=0)


def test_nativelink_input_leases_and_worker_capacity_preserve_durable_cas_and_ac(tmp_path: Path) -> None:
    config = tmp_path / "config.json5"
    nativelink.write_config(config, tmp_path, 12000, 12001, cas_retention_bytes=3 << 30)
    baseline = config.read_text()
    nativelink.write_config(
        config, tmp_path, 12000, 12001, cas_retention_bytes=3 << 30,
        worker_cache_bytes=128 << 10, active_input_leases=True,
    )
    assert config.read_text() == baseline.replace(
        f'temp_path: "{tmp_path}/cas/fast-temp",\n            eviction_policy: {{ max_bytes: 1000000000 }}',
        f'temp_path: "{tmp_path}/cas/fast-temp",\n            eviction_policy: {{ max_bytes: {128 << 10} }}',
    ).replace(
        '        upload_action_result: { ac_store: "AC" },\n',
        '        upload_action_result: { ac_store: "AC" },\n'
        '        experimental_active_input_leases: true,\n',
    )
    for invalid in (0, 1 << 64, True):
        with pytest.raises(ValueError, match="worker cache"):
            nativelink.write_config(config, tmp_path, 12000, 12001, worker_cache_bytes=invalid)
    with pytest.raises(ValueError, match="require a boolean"):
        nativelink.write_config(config, tmp_path, 12000, 12001, active_input_leases=1)


def test_nativelink_worker_ready_does_not_wait_for_a_newline_or_full_read(
    tmp_path: Path, nativelink_stub: Callable[[str], Path]
) -> None:
    code = f"import os, time\nos.write(2, {nativelink.READY_SIGNAL!r})\ntime.sleep(60)\n"
    service = nativelink.start_nativelink(nativelink_stub(code), tmp_path / "service")
    try:
        assert service.log_tail() == nativelink.READY_SIGNAL
    finally:
        nativelink.stop_nativelink(service)
    assert service.process.poll() is not None
    assert service.process.stdout is not None and service.process.stdout.closed


def test_nativelink_startup_error_reports_newest_bounded_bytes(
    tmp_path: Path, nativelink_stub: Callable[[str], Path]
) -> None:
    code = (
        "import os\n"
        f"os.write(1, b'outdated\\n' + b'x' * {2 * nativelink.LOG_TAIL_BYTES})\n"
        "os.write(2, b'\\xff-last-warning')\n"
    )
    with pytest.raises(RuntimeError, match="NativeLink exited before becoming ready") as failure:
        nativelink.start_nativelink(nativelink_stub(code), tmp_path / "service")
    _, tail = str(failure.value).split("\n", 1)
    assert len(tail) == nativelink.LOG_TAIL_BYTES
    assert tail.endswith("\ufffd-last-warning")
    assert "outdated" not in tail



def test_worker_executable_custody_accepts_only_supervised_sigterm_retirement() -> None:
    import signal

    from tools.v2_oracle_lib.worker_exec_custody import _root_retired

    for status in (0, signal.SIGTERM, 143 << 8):
        assert _root_retired(status, True)
        assert not _root_retired(status, False)
    for status in (1 << 8, 130 << 8, signal.SIGINT, signal.SIGKILL):
        assert not _root_retired(status, True)


def test_worker_executable_custody_observes_renamed_cargo() -> None:
    """Run the same cold action through pinned NativeLink with and without observation."""
    from tools.v2_oracle.public_bootstrap import NATIVELINK_SHA256, verified_elf
    from tools.v2_oracle.scoped_run import scratch_env, supervised_children, supervised_scratch_directory
    from tools.v2_oracle_lib.bounded_process import DiskGrowthGuard, capture

    names = ("SLUG", "SLUG_DIGEST", "NATIVELINK", "CARGO", "CARGO_DIGEST", "SCRATCH")
    settings = [os.environ.get(f"SLUG_V2_WORKER_CUSTODY_{key}") for key in names]
    if not all(settings):
        pytest.skip("requires pinned Slug, NativeLink 1.7.1, and staged Cargo")
    slug_path, slug_digest, backend_path, cargo_path, cargo_digest, scratch = settings
    slug, binary, cargo = (Path(path).resolve(strict=True)
                           for path in (slug_path, backend_path, cargo_path))
    verified_elf(slug, slug_digest)
    worker_digest = f"{NATIVELINK_SHA256}/{binary.stat().st_size}"
    verified_elf(binary, worker_digest)
    verified_elf(cargo, cargo_digest)
    assert cargo.stat().st_size <= 64 << 20

    fixture = FIXTURES / "shell-action-reapi" / "workspace"
    with supervised_scratch_directory(Path(scratch), 256 << 20) as root:
        growth = DiskGrowthGuard(root, 256 << 20)
        workspace = root / "w"
        shutil.copytree(fixture, workspace)
        definition = workspace / "pkg/defs.bzl"
        original = definition.read_text(encoding="utf-8")
        definition.write_text(
            original.replace("outputs = [out]", "inputs = [ctx.file.operand], outputs = [out]")
            .replace("printf reapi > $1", './$2 --version >/dev/null && printf reapi > $1')
            .replace("[out.path]", "[out.path, ctx.file.operand.path]")
            .replace("implementation = _impl)",
                     'implementation = _impl, attrs = {"operand": attr.label(allow_single_file = True)})'),
            encoding="utf-8",
        )
        build = workspace / "pkg/BUILD.bazel"
        build.write_text(
            build.read_text(encoding="utf-8").replace('name = "probe"', 'name = "probe", operand = "operand"'),
            encoding="utf-8",
        )
        operand = workspace / "pkg/operand"
        shutil.copyfile(cargo, operand)
        operand.chmod(0o555)
        verified_elf(operand, cargo_digest)

        growth.check()
        stage = root / "stage"
        public = workspace / "bazel-out"

        def lane(pins, *, expected_match=()):
            assert not os.path.lexists(stage) and not os.path.lexists(public)
            stage.mkdir(mode=0o700)
            with supervised_children():
                service = nativelink.start_nativelink(
                    binary, stage / "n", worker_executable_pins=pins,
                    worker_image_digest=worker_digest if pins else None,
                )
                try:
                    result = capture(
                        [str(slug), "build", "//pkg:probe", "--lockfile_mode=off",
                         f"--remote_executor={service.endpoint}"],
                        cwd=workspace, env=scratch_env(stage), timeout=40, disk_growth=growth,
                    )
                    assert result.returncode == 0, result.stderr.decode(errors="replace")[-1200:]
                    row = _extract_reapi_evidence(result.stderr.decode())
                    assert row is not None
                    assert (row["reapi_actions"], row["direct_local_actions"], row["ac_hits"]) == (1, 0, 0)
                    output, = public.glob("*/bin/pkg/probe.txt")
                    with output.open("rb") as stream:
                        assert stream.read(6) == b"reapi"
                finally:
                    if expected_match:
                        with pytest.raises(nativelink.NativeLinkExecutableCustodyError) as failure:
                            nativelink.stop_nativelink(service)
                        assert failure.value.matched_roles == expected_match, str(failure.value)
                    else:
                        nativelink.stop_nativelink(service)

            # Reuse names after the client and worker processes retire.
            with tempfile.TemporaryDirectory(prefix="retire-", dir=root) as retired:
                stage.rename(Path(retired) / "stage")
                public.rename(Path(retired) / "bazel-out")
            growth.check()
            return row["action_digests"], row["materialized_outputs"]

        pin = (f"cargo:{cargo_digest}",)
        control = lane(())
        assert lane(pin, expected_match=("cargo",)) == control

        # Keep the same declared input but never execute it.
        definition.write_text(definition.read_text(encoding="utf-8").replace(
            './$2 --version >/dev/null && ', ''
        ), encoding="utf-8")
        assert lane(pin)[0] != control[0]


def test_installed_daemon_is_traced_through_public_query_and_shutdown() -> None:
    from tools.v2_oracle.public_bootstrap import WORKER_EXECUTABLE_PINS, verified_elf
    from tools.v2_oracle.scoped_run import scratch_env, supervised_scratch_directory
    from tools.v2_oracle_lib import worker_exec_custody
    from tools.v2_oracle_lib.bounded_process import DiskGrowthGuard, capture

    installed_stage = os.environ.get("SLUG_V2_INSTALLED_DAEMON_CUSTODY_CHANNEL") == "1"
    image_path, image_digest, registry_path, scratch_parent = (
        os.environ.get(f"SLUG_V2_INSTALLED_DAEMON_CUSTODY_{field}")
        for field in ("ELF", "DIGEST", "REGISTRY", "SCRATCH")
    )
    if not image_path and not image_digest:
        pytest.skip("requires the pinned installed Slug qualification image")
    assert image_path and image_digest and registry_path and scratch_parent, "incomplete installed custody inputs"
    slug = Path(image_path).resolve(strict=True)
    verified_elf(slug, image_digest)
    registry = Path(registry_path).resolve(strict=True)
    assert (registry / "bazel_registry.json").is_file()

    # The controller remains in the observed tree across client exit and the
    # daemon's independent shutdown. Pin that exact interpreter at its exec.
    python = Path(sys.executable).resolve(strict=True)
    with python.open("rb") as stream:
        info = os.fstat(stream.fileno())
        assert stat.S_ISREG(info.st_mode) and 64 <= info.st_size <= worker_exec_custody.MAX_IMAGE
        digest = hashlib.sha256()
        pending = info.st_size
        while pending:
            block = stream.read(min(pending, 1 << 20))
            assert block, "controller image shrank"
            digest.update(block)
            pending -= len(block)
        assert stream.read(1) == b"", "controller image grew"
    python_digest = f"{digest.hexdigest()}/{info.st_size}"
    verified_elf(python, python_digest)

    fixture = FIXTURES / "shell-action-reapi" / "workspace"
    with supervised_scratch_directory(Path(scratch_parent), 64 << 20) as root:
        workspace = root / "w"
        shutil.copytree(fixture, workspace)
        controller = """
import json
import os
from pathlib import Path
import socket
import sys

repo, slug_name, slug_digest = sys.argv[1:]
sys.path.insert(0, repo)

from tools.v2_oracle.installed_daemon_witness import InstalledDaemon
from tools.v2_oracle.public_bootstrap import verified_elf
from tools.v2_oracle_lib.bounded_process import capture

slug = Path(slug_name)
identity, mode = verified_elf(slug, slug_digest)
workspace = Path.cwd()
scratch = Path(os.environ["TEST_TMPDIR"])
registry = Path(os.environ["SLUG_V2_INSTALLED_DAEMON_CUSTODY_REGISTRY"])
observer = os.getppid()
base = scratch / "d"
custody_fd = os.environ.pop("SLUG_QUALIFICATION_CUSTODY_FD", None)
use_custody = custody_fd is not None
custody_fd = int(custody_fd) if use_custody else None
if custody_fd is not None:
    os.set_inheritable(custody_fd, False)
custody_env = dict(os.environ, SLUG_QUALIFICATION_DAEMON_CUSTODY="1")

with InstalledDaemon(base, slug) as daemon:
    assert daemon.binary == identity
    query = [
        str(slug), f"--output_base={base}", "query", "//pkg:probe",
        "--lockfile_mode=off", f"--registry={registry.as_uri()}",
    ]
    if use_custody:
        # A same-UID controller cannot stand in for the separate tracer.
        parent, impostor = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        with parent, impostor:
            refused = capture(query, cwd=workspace, timeout=15, max_bytes=4096,
                              env=custody_env, stdin_fd=impostor.fileno())
        assert refused.returncode != 0
        assert b"installed custody peer is not the executable tracer" in refused.stderr
        assert not daemon.control.exists()
    generation = None
    for _ in range(2):
        result = capture(query, cwd=workspace, timeout=15, max_bytes=4096,
                         env=custody_env if custody_fd is not None else None,
                         stdin_fd=custody_fd)
        if custody_fd is not None:
            os.close(custody_fd)
            custody_fd = None
        if result.returncode != 0:
            terminal = json.loads(result.stderr.splitlines()[-1])
            raise AssertionError(str(terminal.get("message"))[:900])
        assert result.stdout.splitlines() == [b"//pkg:probe"]
        # capture has already reaped this client. The daemon must remain in
        # the outer trace ledger until the exact managed shutdown below.
        sampled = daemon.sample_traced(observer)
        assert generation in (None, sampled)
        generation = sampled
    try:
        daemon.sample_traced(os.getpid())
    except RuntimeError as error:
        assert str(error) == "installed daemon is not owned by the expected tracer"
    else:
        raise AssertionError("wrong daemon tracer was accepted")
    assert daemon.sample_traced(observer) == generation
assert verified_elf(slug, slug_digest) == (identity, mode)
print("INSTALLED_DAEMON_CUSTODY_CLOSED")
if use_custody:
    print(f"INSTALLED_DAEMON_CUSTODY_PEER={generation}")
"""
        result = capture(
            [str(python), "-I", "-B", "-c",
             "import sys; sys.path.insert(0, sys.argv.pop(1));"
             "from tools.v2_oracle_lib.worker_exec_custody import _main;"
             f"raise SystemExit(_main(foreground=True, installed_stage={installed_stage!r}))",
             str(ROOT), python_digest, *WORKER_EXECUTABLE_PINS, "--",
             str(python), "-I", "-B", "-c", controller, str(ROOT), str(slug), image_digest],
            cwd=workspace, env=dict(scratch_env(root),
                                    SLUG_V2_INSTALLED_DAEMON_CUSTODY_REGISTRY=str(registry)),
            timeout=60, max_bytes=4096,
            disk_growth=DiskGrowthGuard(root, 64 << 20),
        )
        assert result.returncode == 0, (
            result.returncode, worker_exec_custody.refusal_reason(result.returncode),
            result.stdout[-1200:], result.stderr[-1200:],
        )
        if installed_stage:
            closed, daemon_peer, observer_peer = result.stdout.splitlines()
            assert closed == b"INSTALLED_DAEMON_CUSTODY_CLOSED"
            assert daemon_peer.startswith(b"INSTALLED_DAEMON_CUSTODY_PEER=")
            assert observer_peer == daemon_peer.replace(b"_DAEMON_", b"_STAGE_")
        else:
            assert result.stdout == b"INSTALLED_DAEMON_CUSTODY_CLOSED\n"


@pytest.mark.parametrize("wrong_close", [False, True], ids=["locked", "foreign-close"])
def test_installed_selected_custody_consumes_locked_rules_rust_query(wrong_close) -> None:
    from tools.v2_oracle.public_bootstrap import (
        GRAPH_TIMEOUT_BY_VERB, RELEASE_FLAGS, WORKER_EXECUTABLE_PINS,
        profile_flags, repository_environment, verified_elf,
    )
    from tools.v2_oracle.scoped_run import supervised_scratch_directory
    from tools.v2_oracle.installed_daemon_witness import InstalledDaemon
    from tools.v2_oracle_lib import worker_exec_custody
    from tools.v2_oracle_lib.bounded_process import DiskGrowthGuard, capture

    prefix = "SLUG_V2_INSTALLED_SELECTED_CUSTODY_"
    profile = os.environ.get(prefix + "PROFILE")
    if profile is None:
        pytest.skip("requires the protected Repository ELF and staged locked rules_rust profile")
    image, digest, repo_env, parent = (
        os.environ.get(prefix + key) for key in ("ELF", "DIGEST", "REPO_ENV", "SCRATCH")
    )
    assert image and digest and repo_env and parent, "incomplete selected custody inputs"
    assert len(repo_env.encode()) <= 8 << 10
    repo_env = json.loads(repo_env)
    assert isinstance(repo_env, list) and all(isinstance(row, str) for row in repo_env)
    slug = Path(image).resolve(strict=True)
    verified_elf(slug, digest)
    repositories, _, _ = profile_flags(Path(profile).resolve(strict=True))
    assert "HOME=/__slug_module" in repo_env
    flags = [*repositories, *RELEASE_FLAGS, "--compilation_mode=opt",
             "--@rules_rust//rust/toolchain/channel=nightly", *repository_environment(repo_env)]

    python = Path(sys.executable).resolve(strict=True)
    with python.open("rb") as stream:
        info = os.fstat(stream.fileno())
        assert stat.S_ISREG(info.st_mode) and 64 <= info.st_size <= worker_exec_custody.MAX_IMAGE
        checksum = hashlib.sha256()
        left = info.st_size
        while left:
            block = stream.read(min(left, 1 << 20))
            assert block
            checksum.update(block)
            left -= len(block)
        assert not stream.read(1)
    python_digest = f"{checksum.hexdigest()}/{info.st_size}"
    verified_elf(python, python_digest)

    # The outer observer keeps its real arm/fork/close state machine. Change
    # only the authenticated reply on the negative lane, after native reap.
    observer = """
import sys
sys.path.insert(0, sys.argv.pop(1))
corrupt = sys.argv.pop(1) == "1"
from tools.v2_oracle_lib import worker_exec_custody as custody

reply = custody._InstalledStageChannel.reply
target = custody._SelectedHandoff.target
seen_thread = False

def report_target(self, local_tid):
    global seen_thread
    target(self, local_tid)
    if seen_thread:
        return
    tid = self.targets[local_tid]
    group, tracer = custody._proc_numbers(f"/proc/{tid}/status", b"Tgid", b"TracerPid")
    assert tracer == (self.init,)
    if group != (tid,):
        assert len(group) == 1 and 0 < group[0] != self.init
        seen_thread = True
        print("SELECTED_CUSTODY_DESCENDANT_THREAD", flush=True)

def report_reply(self, packet):
    kind = packet[8]
    if kind in (custody.ARM_ACK, custody.CLOSE_ACK):
        assert packet[9:] == self.selected.key
    if kind == custody.CLOSE_ACK and corrupt:
        packet = packet[:9] + bytes([packet[9] ^ 1]) + packet[10:]
    reply(self, packet)
    if kind == custody.ARM_ACK:
        print("SELECTED_CUSTODY_ARM", flush=True)
    elif kind == custody.CLOSE_ACK:
        print("SELECTED_CUSTODY_FOREIGN_CLOSE" if corrupt else "SELECTED_CUSTODY_CLOSE", flush=True)

custody._SelectedHandoff.target = report_target
custody._InstalledStageChannel.reply = report_reply
raise SystemExit(custody._main(foreground=True, installed_stage=True))
"""
    controller = r"""
import json
import os
from pathlib import Path
import sys
sys.path.insert(0, sys.argv[1])
from tools.v2_oracle.installed_daemon_witness import InstalledDaemon
from tools.v2_oracle_lib.bounded_process import capture

slug = Path(sys.argv[2])
flags = json.loads(os.environ.pop("SLUG_TEST_SELECTED_FLAGS"))
wrong_close = os.environ.pop("SLUG_TEST_SELECTED_BAD_CLOSE") == "1"
timeout = int(os.environ.pop("SLUG_TEST_SELECTED_TIMEOUT"))
fd = int(os.environ.pop("SLUG_QUALIFICATION_CUSTODY_FD"))
os.set_inheritable(fd, False)
base = Path(os.environ["TEST_TMPDIR"]) / "d"
with InstalledDaemon(base, slug) as daemon:
    try:
        result = capture(
            [str(slug), f"--output_base={base}", "cquery",
             "//app/slug_build_api_v2:tests/cpp_compile_support/mod.rs",
             "--output=label", "--noshow_progress", *flags],
            cwd=Path.cwd(), env=dict(os.environ, SLUG_QUALIFICATION_DAEMON_CUSTODY="1"),
            stdin_fd=fd, timeout=timeout, max_bytes=64 << 10,
        )
    finally:
        os.close(fd)
    peer = daemon.sample_traced(os.getppid())
    if wrong_close:
        assert result.returncode == 2 and not result.stdout, (result.returncode, result.stdout[:200])
        assert b"foreign installed custody acknowledgement" in result.stderr, result.stderr[-1800:]
        print("SELECTED_CUSTODY_CLIENT_REFUSED", flush=True)
    else:
        if result.returncode:
            terminal = result.stderr.rstrip().rpartition(b"\n")[2]
            try:
                message = json.loads(terminal).get("message", "")
            except (AttributeError, ValueError):
                message = terminal.decode(errors="replace")
            raise AssertionError(str(message)[:750])
        assert result.stdout == b"//app/slug_build_api_v2:tests/cpp_compile_support/mod.rs (null)\n"
        print(f"SELECTED_CUSTODY_CLIENT_PEER={peer}", flush=True)
"""
    timeout = GRAPH_TIMEOUT_BY_VERB["cquery"]
    with supervised_scratch_directory(Path(parent).resolve(strict=True)) as root:
        result = capture(
            [str(python), "-I", "-B", "-c", observer, str(ROOT), str(int(wrong_close)),
             python_digest, *WORKER_EXECUTABLE_PINS, "--",
             str(python), "-I", "-B", "-c", controller, str(ROOT), str(slug), digest],
            cwd=ROOT, timeout=timeout + 30, max_bytes=16 << 10,
            env={"PATH": "/usr/bin:/bin", "HOME": str(root), "LANG": "C", "LC_ALL": "C",
                 "TMPDIR": str(root), "TEST_TMPDIR": str(root),
                 "SLUG_TEST_SELECTED_FLAGS": json.dumps(flags),
                 "SLUG_TEST_SELECTED_BAD_CLOSE": str(int(wrong_close)),
                 "SLUG_TEST_SELECTED_TIMEOUT": str(timeout)},
            disk_growth=DiskGrowthGuard(root, 8 << 30),
        )
        lines = result.stdout.splitlines()
        exchange = [line for line in lines if line in {
            b"SELECTED_CUSTODY_ARM", b"SELECTED_CUSTODY_CLOSE", b"SELECTED_CUSTODY_FOREIGN_CLOSE",
        }]
        expected = worker_exec_custody.Refusal.RETIREMENT if wrong_close else 0
        assert result.returncode == expected, (
            result.returncode, worker_exec_custody.refusal_reason(result.returncode),
            result.stdout[-1600:], result.stderr[-1600:],
        )
        control = root / "d" / ".slugd-installed"
        assert not any(os.path.lexists(control / name) for name in ("stage", "live"))
        assert InstalledDaemon(root / "d", slug)._lock_vacant()
        if wrong_close:
            assert exchange == [b"SELECTED_CUSTODY_ARM", b"SELECTED_CUSTODY_FOREIGN_CLOSE"]
            assert lines.count(b"SELECTED_CUSTODY_CLIENT_REFUSED") == 1
            assert result.stderr.splitlines().count(b"installed daemon exit status 2") == 1
            assert not any(line.startswith(b"INSTALLED_STAGE_CUSTODY_PEER=") for line in lines)
        else:
            assert exchange == [b"SELECTED_CUSTODY_ARM", b"SELECTED_CUSTODY_CLOSE"] * 2
            assert lines.count(b"SELECTED_CUSTODY_DESCENDANT_THREAD") == 1
            peer, = [line.partition(b"=")[2] for line in lines
                     if line.startswith(b"SELECTED_CUSTODY_CLIENT_PEER=")]
            assert lines.count(b"INSTALLED_STAGE_CUSTODY_PEER=" + peer) == 1


def _bootstrap_reapi_relay_smoke(root, binary, digest, python_digest, native, registry):
    from tools.v2_oracle.installed_daemon_witness import InstalledDaemon
    from tools.v2_oracle.installed_stage_controller import observe_installed_stage
    from tools.v2_oracle.public_bootstrap import (
        DIGEST, NATIVELINK_SHA256, WORKER_EXECUTABLE_PINS,
        _cache_records, _stage_nativelink, verified_elf,
    )
    from tools.v2_oracle_lib.bounded_process import DiskGrowthGuard, capture
    from tools.v2_oracle_lib.runner import _copy_workspace

    python = Path(sys.executable).resolve(strict=True)
    python_identity, python_mode = verified_elf(python, python_digest)
    running = os.stat("/proc/self/exe")
    assert (python_identity, python_mode) == (
        (running.st_dev, running.st_ino), stat.S_IMODE(running.st_mode),
    )
    image, mode = verified_elf(binary, digest)
    native_digest = f"{NATIVELINK_SHA256}/{native.stat().st_size}"
    verified_elf(native, native_digest)
    assert (registry / "bazel_registry.json").is_file()
    repository_flags = ["--lockfile_mode=off", f"--registry={registry.as_uri()}"]
    worker = {"status": "incomplete", "nativelink_image_digest": native_digest}

    fixture = load_fixture(FIXTURES / "reapi-action-cache-hit")
    workspace = _copy_workspace(fixture, root)
    base = root / "d"
    disk = DiskGrowthGuard(root, 128 << 20)
    env = {"PATH": "/usr/bin:/bin", "HOME": str(root), "LANG": "C", "LC_ALL": "C",
           "TMPDIR": str(root), "TEST_TMPDIR": str(root)}
    # The same-UID peer is the controller process, not an executable tracer.
    # Refusal must happen before a daemon generation can bind or publish.
    with InstalledDaemon(base, binary) as daemon:
        peer, impostor = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        with peer, impostor:
            refused = capture(
                [str(binary), f"--output_base={base}", "query", "//pkg:probe", *repository_flags],
                cwd=workspace, env=dict(env, SLUG_QUALIFICATION_DAEMON_CUSTODY="1"),
                stdin_fd=impostor.fileno(), timeout=15, max_bytes=4096, disk_growth=disk,
            )
        assert refused.returncode == 7 and not refused.stdout
        assert json.loads(refused.stderr)["message"] == (
            "installed custody peer is not the executable tracer"
        )
        assert not os.path.lexists(daemon.control)
    base.rmdir()

    with (
        _stage_nativelink(native, root / "n", 16 << 20, worker) as backend,
        observe_installed_stage(
            python, python_digest, WORKER_EXECUTABLE_PINS, workspace, binary, digest, base,
            env, launch=(*image, mode), disk_growth=disk,
        ) as controller,
    ):
        args = ["build", "//pkg:probe", *repository_flags,
                f"--remote_executor={backend.endpoint}", f"--remote_cache={backend.endpoint}"]

        def build(hits):
            completed = controller.run(args, timeout=60, max_bytes=64 << 10)
            assert completed.returncode == 0, completed.stderr[-1800:]
            evidence = _extract_reapi_evidence(completed.stderr.decode())
            assert evidence is not None and evidence["success"] is True
            assert evidence["runtime_mode"] == "daemon"
            assert (evidence["reapi_actions"], evidence["direct_local_actions"],
                    evidence["ac_hits"], evidence["ac_misses"]) == (1, 0, hits, 1 - hits)
            assert bool(evidence["uploaded_digests"]) == (hits == 0)
            action, = evidence["action_digests"]
            assert DIGEST.fullmatch(action)
            content = b"cached"
            assert evidence["materialized_outputs"] == [
                f"{hashlib.sha256(content).hexdigest()}/{len(content)}",
            ]
            output, = (workspace / "bazel-out").glob("*/bin/pkg/probe.txt")
            assert stat.S_ISREG(output.lstat().st_mode)
            with output.open("rb") as stream:
                assert stream.read(len(content) + 1) == content
            return action, output

        assert _cache_records(backend.root, []) == {}
        with InstalledDaemon(base, binary) as daemon:
            action, output = build(0)
            peer = controller.sample(daemon)
            cache = _cache_records(backend.root, [action])

            output.unlink()
            assert build(1) == (action, output)
            assert controller.sample(daemon) == peer
            assert _cache_records(backend.root, [action]) == cache

            # The installed daemon checks the embedded profile before checking
            # this intentionally out-of-scope graph selector.
            refused = controller.run(
                ["cquery", "deps(//pkg:probe)", "--output=graph", "--noimplicit_deps",
                 "--nograph:factored", "--slug_graph_receipt", *repository_flags],
                timeout=30, max_bytes=64 << 10,
            )
            assert controller.sample(daemon) == peer
        retired = controller.retire()
        assert (retired.daemon_pid, retired.clients) == (peer, 3)
    assert worker["status"] == "closed"
    disk.check()
    assert refused.returncode == 2 and not refused.stdout
    terminal = json.loads(refused.stderr.rstrip().rsplit(b"\n", 1)[-1])
    assert terminal == {
        "error": "cquery_runtime_error",
        "command": "cquery",
        "message": (
            "--slug_graph_receipt requires depthless deps(//app/slug_cli_v2:slug), "
            "--noimplicit_deps and tool dependencies"
        ),
        "runtime_mode": "daemon",
        "invalidated_files": 0,
    }, terminal


def test_retained_preparation_accepts_bounded_full_plan_action_indices() -> None:
    from tools.v2_oracle.bootstrap_retained_preparation import MAX_ACTIONS, _terminal

    def result(index: str) -> subprocess.CompletedProcess[bytes]:
        error = {"error": "action_failed", "command": "build",
                 "message": f"Action {index} for //pkg:probe failed (exit code 1)",
                 "runtime_mode": "daemon", "invalidated_files": 0}
        return subprocess.CompletedProcess([], 1, b"", json.dumps(error).encode() + b"\n")

    for index in (1, 2, MAX_ACTIONS):
        assert _terminal(result(str(index))) == {
            "accepted": True, "owner": "//pkg:probe", "action_index": index, "invalidated_files": 0,
        }
    for index in ("", "0", "01", "+1", "-1", "１", str(MAX_ACTIONS + 1), "9" * 32):
        with pytest.raises(RuntimeError, match="unexpected daemon exit"):
            _terminal(result(index))


def test_retained_preparation_pair_matches_owner_and_action_index() -> None:
    from tools.v2_oracle.bootstrap_retained_preparation import _matched_preparation_pair

    first = {"accepted": True, "owner": "//pkg:probe", "action_index": 2,
             "action_digest": f"{'a' * 64}/141", "invalidated_files": 1}
    retained = dict(first, invalidated_files=0)
    assert _matched_preparation_pair([first, retained])
    for altered in (
        dict(retained, action_index=1),
        dict(retained, owner="//pkg:other"),
        dict(retained, action_digest=f"{'b' * 64}/141"),
        dict(retained, invalidated_files=1),
        {"accepted": False},
    ):
        assert not _matched_preparation_pair([first, altered])


def test_retained_preparation_single_action_smoke_requires_index_one(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    from tools.v2_oracle import bootstrap_retained_preparation as probe

    (tmp_path / "bazel_registry.json").touch()
    attempt = {"accepted": True, "owner": "//pkg:probe", "action_index": 1}
    receipt = {"attempts": [attempt]}
    monkeypatch.setattr(probe, "_observe_builds", lambda *args, **kwargs: receipt)
    assert probe.run_first_action_smoke(None, local_registry=tmp_path) is receipt
    attempt["action_index"] = 2
    with pytest.raises(RuntimeError, match="tiny probe did not reach"):
        probe.run_first_action_smoke(None, local_registry=tmp_path)


def test_installed_bootstrap_reapi_custody_relay() -> None:
    from tools.v2_oracle.scoped_run import supervised_scratch_directory

    prefix = "SLUG_V2_INSTALLED_BOOTSTRAP_CUSTODY_"
    image = os.environ.get(prefix + "ELF")
    if image is None:
        pytest.skip("requires a protected Bootstrap ELF with installed stage custody")
    digest, python_digest, native, parent, registry = (
        os.environ.get(prefix + key)
        for key in ("DIGEST", "PYTHON_DIGEST", "NATIVELINK", "SCRATCH", "REGISTRY")
    )
    assert digest and python_digest and native and parent and registry, "incomplete Bootstrap custody inputs"
    with supervised_scratch_directory(Path(parent).resolve(strict=True), 128 << 20) as root:
        _bootstrap_reapi_relay_smoke(
            root, Path(image).resolve(strict=True), digest, python_digest,
            Path(native).resolve(strict=True), Path(registry).resolve(strict=True),
        )
    assert not root.exists()


def test_prepared_build_executable_custody_observes_undeclared_cargo() -> None:
    from tools.v2_oracle.public_bootstrap import (
        DIGEST, NATIVELINK_SHA256, WORKER_EXECUTABLE_PINS, verified_elf,
    )
    from tools.v2_oracle.scoped_run import scratch_env, supervised_children, supervised_scratch_directory
    from tools.v2_oracle_lib import worker_exec_custody
    from tools.v2_oracle_lib.bounded_process import DiskGrowthGuard, capture

    names = (
        "SLUG_V2_PREPARED_BUILD_TEST_ELF", "SLUG_V2_PREPARED_BUILD_TEST_DIGEST",
        "SLUG_V2_WORKER_CUSTODY_NATIVELINK", "SLUG_V2_WORKER_CUSTODY_CARGO",
        "SLUG_V2_WORKER_CUSTODY_SCRATCH",
    )
    settings = [os.environ.get(name) for name in names]
    if not any(settings[:2]):
        pytest.skip("requires the prepared Build test image and protected native inputs")
    assert all(settings), "incomplete prepared Build custody inputs"
    harness_path, harness_digest, backend_path, cargo_path, scratch = settings
    harness, native, cargo = (Path(path).resolve(strict=True) for path in
                              (harness_path, backend_path, cargo_path))
    cargo_pin, = [pin for pin in WORKER_EXECUTABLE_PINS if pin.startswith("cargo:")]
    cargo_digest = cargo_pin.removeprefix("cargo:")
    worker_exec_custody.parse_digest(harness_digest)
    verified_elf(harness, harness_digest)
    verified_elf(native, f"{NATIVELINK_SHA256}/{native.stat().st_size}")
    verified_elf(cargo, cargo_digest)

    test = (
        "action_chain::requested_tests::executable_custody::"
        "prepared_build_observes_undeclared_cargo_exec"
    )
    with supervised_scratch_directory(Path(scratch), 256 << 20) as root:
        growth = DiskGrowthGuard(root, 256 << 20)
        env = scratch_env(root)
        listed = capture(
            [str(harness), "--ignored", "--list", "--format=terse", "--exact", test],
            cwd=root, env=env, timeout=10,
        )
        assert listed.returncode == 0
        discovered = [line for line in listed.stdout.splitlines() if line.endswith(b": test")]
        assert discovered == [f"{test}: test".encode()]

        operand = root / "operand"
        shutil.copyfile(cargo, operand)
        operand.chmod(0o555)
        verified_elf(operand, cargo_digest)
        growth.check()
        workspace, store = root / "workspace", root / "store"
        results = []
        for inject in (False, True):
            workspace.mkdir(mode=0o700)
            with supervised_children():
                service = nativelink.start_nativelink(
                    native, store, cas_retention_bytes=128 << 20, worker_cache_bytes=64 << 20,
                )
                try:
                    result = capture(
                        [sys.executable, "-I", "-B", "-c",
                         "import sys; sys.path.insert(0, sys.argv.pop(1));"
                         "from tools.v2_oracle_lib.worker_exec_custody import _main;"
                         "raise SystemExit(_main(foreground=True))",
                         str(ROOT), harness_digest, *WORKER_EXECUTABLE_PINS,
                         "--", str(harness), "--exact", test,
                         "--ignored", "--nocapture", "--test-threads=1"],
                        cwd=workspace,
                        env=dict(
                            env, SLUG_V2_NATIVELINK_ENDPOINT=service.endpoint,
                            SLUG_V2_PREPARED_CARGO_DIGEST=cargo_digest,
                            SLUG_V2_PREPARED_CARGO_INJECT=str(int(inject)),
                        ),
                        timeout=60, disk_growth=growth,
                    )
                finally:
                    nativelink.stop_nativelink(service)
            expected = 0
            if inject:
                expected = worker_exec_custody.MATCH_EXIT + worker_exec_custody.ROLES["cargo"]
            assert result.returncode == expected, (
                result.returncode, result.stdout[-1200:], result.stderr[-1200:],
            )
            assert b"1 passed; 0 failed" in result.stdout
            marker = b"PREPARED_BUILD "
            payload, = [
                line.split(marker, 1)[1] for line in result.stdout.splitlines() if marker in line
            ]
            receipt = json.loads(payload)
            fields = (
                "declared_action_count", "reapi_actions", "direct_local_actions",
                "ac_hits", "ac_misses",
            )
            assert tuple(receipt[key] for key in fields) == (1, 1, 0, 0, 1)
            request_marker = b"PREPARED_REQUEST "
            request, = [
                line.split(request_marker, 1)[1].decode("ascii").split()
                for line in result.stdout.splitlines() if request_marker in line
            ]
            action, command, input_root = request
            assert all(DIGEST.fullmatch(digest) for digest in request)
            assert receipt["action_digests"] == [action]
            output, = workspace.glob("bazel-out/*/bin/proof.out")
            assert stat.S_ISREG(output.lstat().st_mode)
            with output.open("rb") as stream:
                actual = stream.read(16)
            assert actual == b"prepared-proof"
            digest = f"{hashlib.sha256(actual).hexdigest()}/{len(actual)}"
            assert receipt["materialized_outputs"] == [digest]
            results.append((action, command, input_root, digest))
            with tempfile.TemporaryDirectory(prefix="retire-", dir=root) as retired:
                workspace.rename(Path(retired) / "workspace")
                store.rename(Path(retired) / "store")
            growth.check()
        assert results[0] == results[1]


def test_fixture_parser_reads_reapi_section() -> None:
    fixture = load_fixture(FIXTURES / "simple-rule-action")
    assert fixture.reapi.remote_executor is True


def test_extract_reapi_evidence_parses_slug_stderr() -> None:
    stderr = (
        '{"success":true,"command":"build","analyzed_target_count":1,'
        '"declared_action_count":1,"reapi_actions":1,"direct_local_actions":0,'
        '"ac_hits":0,"ac_misses":1,'
        '"action_digests":["abc/1"],"uploaded_digests":["def/2"],'
        '"materialized_outputs":["ghi/3"],"runtime_mode":"one-shot",'
        '"completed_boundary":"reapi_native_execution"}\n'
    )
    evidence = _extract_reapi_evidence(stderr)
    assert evidence is not None
    assert evidence["reapi_actions"] == 1
    assert evidence["direct_local_actions"] == 0
    assert evidence["action_digests"] == ["abc/1"]


def test_extract_reapi_evidence_returns_none_for_non_reapi_stderr() -> None:
    stderr = '{"error":"analysis_not_implemented","command":"build"}\n'
    assert _extract_reapi_evidence(stderr) is None


def _remote_fixture(command: FixtureCommand) -> Fixture:
    return Fixture(
        name="reapi-applicability",
        root=Path("/fixture"),
        workspace=Path("/fixture/workspace"),
        expected=Path("/fixture/expected"),
        commands=(command,),
        reapi=ReapiConfig(remote_executor=True),
    )


def _actual_command(
    command: FixtureCommand, *, actual_exit: int | None = None
) -> dict[str, object]:
    return {
        "tool": "slug",
        "commands": [
            {
                "exit_code": (
                    command.expected_exit if actual_exit is None else actual_exit
                ),
                "name": command.name,
                "normalized_stdout": "",
                "normalized_stderr": "",
                "manifest": [],
            }
        ],
    }


def test_successful_remote_build_gets_flags_and_requires_evidence() -> None:
    command = FixtureCommand(
        name="successful_build",
        argv=("build", "//pkg:probe"),
        compare="semantic",
        expected_exit=0,
    )
    argv = _slug_reapi_argv(
        ["slug", "build", "//pkg:probe"],
        command,
        "grpc://127.0.0.1:50051",
        ("cpu=x86_64",),
    )
    assert argv[-2:] == [
        "--remote_executor=grpc://127.0.0.1:50051",
        "--remote_default_exec_properties=cpu=x86_64",
    ]
    failures = compare_result(
        _remote_fixture(command), _actual_command(command), expected=None
    )
    assert any("REAPI evidence was not emitted" in failure for failure in failures)


def test_expected_failing_remote_build_gets_flags_without_evidence_requirement() -> None:
    command = FixtureCommand(
        name="failed_build",
        argv=("build", "//pkg:failure"),
        compare="message_shape",
        expected_exit=1,
    )
    argv = _slug_reapi_argv(
        ["slug", "build", "//pkg:failure"],
        command,
        "grpc://127.0.0.1:50051",
        (),
    )
    assert argv[-1] == "--remote_executor=grpc://127.0.0.1:50051"
    assert compare_result(
        _remote_fixture(command), _actual_command(command), expected=None
    ) == []


@pytest.mark.parametrize(
    ("command_argv", "base_argv", "expected"),
    [
        (
            ("run", "//pkg:probe", "--", "alpha", "beta"),
            ["slug", "run", "//pkg:probe", "--", "alpha", "beta"],
            [
                "slug",
                "run",
                "//pkg:probe",
                "--remote_executor=grpc://127.0.0.1:50051",
                "--remote_default_exec_properties=cpu=x86_64",
                "--",
                "alpha",
                "beta",
            ],
        ),
        (
            ("run", "//pkg:probe"),
            ["slug", "run", "//pkg:probe"],
            [
                "slug",
                "run",
                "//pkg:probe",
                "--remote_executor=grpc://127.0.0.1:50051",
                "--remote_default_exec_properties=cpu=x86_64",
            ],
        ),
    ],
)
def test_remote_run_gets_flags_before_program_arguments(
    command_argv: tuple[str, ...], base_argv: list[str], expected: list[str]
) -> None:
    command = FixtureCommand(
        name="run", argv=command_argv, compare="message_shape", expected_exit=0
    )
    assert _slug_reapi_argv(
        base_argv, command, "grpc://127.0.0.1:50051", ("cpu=x86_64",)
    ) == expected
    failures = compare_result(
        _remote_fixture(command), _actual_command(command), expected=None
    )
    assert any("REAPI evidence was not emitted" in failure for failure in failures)

def test_reapi_evidence_applicability_is_independent_of_actual_exit() -> None:
    successful_contract = FixtureCommand(
        name="unexpected_build_failure",
        argv=("build", "//pkg:probe"),
        compare="message_shape",
        expected_exit=0,
    )
    failures = compare_result(
        _remote_fixture(successful_contract),
        _actual_command(successful_contract, actual_exit=1),
        expected=None,
    )
    assert any("exit code 1 != 0" in failure for failure in failures)
    assert any("REAPI evidence was not emitted" in failure for failure in failures)

    failing_contract = FixtureCommand(
        name="unexpected_build_success",
        argv=("build", "//pkg:failure"),
        compare="message_shape",
        expected_exit=1,
    )
    failures = compare_result(
        _remote_fixture(failing_contract),
        _actual_command(failing_contract, actual_exit=0),
        expected=None,
    )
    assert any("exit code 0 != 1" in failure for failure in failures)
    assert not any("REAPI evidence" in failure for failure in failures)


@pytest.mark.parametrize("verb", ["query", "aquery", "cquery"])
def test_remote_fixture_queries_get_neither_flags_nor_evidence_requirement(
    verb: str,
) -> None:
    command = FixtureCommand(
        name=verb,
        argv=(verb, "//pkg:probe"),
        compare="message_shape",
        expected_exit=0,
    )
    base_argv = ["slug", verb, "//pkg:probe"]
    assert (
        _slug_reapi_argv(
            base_argv,
            command,
            "grpc://127.0.0.1:50051",
            ("cpu=x86_64",),
        )
        == base_argv
    )
    assert compare_result(
        _remote_fixture(command), _actual_command(command), expected=None
    ) == []


@pytest.mark.parametrize(
    "missing_evidence",
    [None, "build_write_file", "build_write_file_b", "build_write_file_restored_a"],
)
def test_compare_checks_reapi_evidence_for_each_filewrite_build(
    missing_evidence: str | None,
) -> None:
    fixture = load_fixture(FIXTURES / "simple-rule-action")
    expected = load_expected(fixture.expected_oracle)
    assert expected is not None
    assert [command.name for command in fixture.commands] == [
        row["name"] for row in expected["commands"]
    ] == ["build_write_file", "build_write_file_b", "build_write_file_restored_a"]
    commands = []
    for row in expected["commands"]:
        record = {
            "exit_code": row["exit_code"],
            "name": row["name"],
            "normalized_stdout": "",
            "normalized_stderr": "",
            "manifest": row["manifest"],
        }
        if row["name"] != missing_evidence:
            record["reapi_evidence"] = {
                "reapi_actions": 1,
                "direct_local_actions": 0,
                "action_digests": ["abc/1"],
                "uploaded_digests": ["def/2"],
                "materialized_outputs": ["ghi/3"],
                "platform_properties": {"container-image": "selected:v1"},
            }
        commands.append(record)
    failures = compare_result(fixture, {"tool": "slug", "commands": commands}, expected)
    if missing_evidence is None:
        assert failures == []
    else:
        assert failures == [f"{missing_evidence}: REAPI evidence was not emitted by Slug"]


def test_fixture_parser_reads_platform_exec_properties() -> None:
    fixture = load_fixture(FIXTURES / "platform-exec-properties-reapi")
    assert fixture.reapi.remote_executor is True
    assert fixture.reapi.default_exec_properties == ("container-image=toolchain:v1",)
    assert fixture.reapi.worker_platform_properties == ("container-image=toolchain:v1",)


def test_compare_rejects_missing_platform_property_in_evidence() -> None:
    fixture = load_fixture(FIXTURES / "platform-exec-properties-reapi")
    oracle_manifest = [
        {
            "digest": "ac0cb855e0243634730f146e7b14a0dbc8ed0c3271e7b6ca4974c116a87f2a28",
            "mode": "0o555",
            "path": "probe.txt",
            "root": "bazel-bin/pkg",
            "size": 5,
            "symlink_target": None,
            "type": "file",
        }
    ]
    expected = {"commands": [{"exit_code": 0, "manifest": oracle_manifest}]}
    actual = {
        "tool": "slug",
        "commands": [
            {
                "exit_code": 0,
                "name": "build_probe",
                "normalized_stdout": "",
                "normalized_stderr": "",
                "manifest": oracle_manifest,
                "reapi_evidence": {
                    "reapi_actions": 1,
                    "direct_local_actions": 0,
                    "action_digests": ["abc/1"],
                    "uploaded_digests": ["def/2"],
                    "materialized_outputs": ["ghi/3"],
                    "platform_properties": {},
                },
            }
        ],
    }
    failures = compare_result(fixture, actual, expected=expected)
    assert any("container-image" in failure for failure in failures)


def test_compare_accepts_matching_platform_property_in_evidence() -> None:
    fixture = load_fixture(FIXTURES / "platform-exec-properties-reapi")
    oracle_manifest = [
        {
            "digest": "ac0cb855e0243634730f146e7b14a0dbc8ed0c3271e7b6ca4974c116a87f2a28",
            "mode": "0o555",
            "path": "probe.txt",
            "root": "bazel-bin/pkg",
            "size": 5,
            "symlink_target": None,
            "type": "file",
        }
    ]
    expected = {"commands": [{"exit_code": 0, "manifest": oracle_manifest}]}
    actual = {
        "tool": "slug",
        "commands": [
            {
                "exit_code": 0,
                "name": "build_probe",
                "normalized_stdout": "",
                "normalized_stderr": "",
                "manifest": oracle_manifest,
                "reapi_evidence": {
                    "reapi_actions": 1,
                    "direct_local_actions": 0,
                    "action_digests": ["abc/1"],
                    "uploaded_digests": ["def/2"],
                    "materialized_outputs": ["ghi/3"],
                    "platform_properties": {"container-image": "toolchain:v1"},
                },
            }
        ],
    }
    failures = compare_result(fixture, actual, expected=expected)
    assert failures == []


def test_fixture_parser_reads_daemon_flag() -> None:
    fixture = load_fixture(FIXTURES / "load-invalidation")
    assert fixture.daemon is True
    assert fixture.reapi.remote_executor is True


def test_fixture_parser_daemon_defaults_false() -> None:
    fixture = load_fixture(FIXTURES / "simple-rule-action")
    assert fixture.daemon is False


def test_reapi_evidence_comparison_accepts_ac_hit_with_empty_uploads() -> None:
    """An action-cache hit has no uploads (blobs already in CAS)."""
    fixture = load_fixture(FIXTURES / "reapi-action-cache-hit")
    oracle_manifest = [
        {
            "digest": "3673014e72b67383be302485694555a57ad393afdebaed6ded110a775bd0556d",
            "mode": "0o555",
            "path": "probe.txt",
            "root": "bazel-bin/pkg",
            "size": 6,
        }
    ]
    cmd_miss = {
        "name": "prime_cache",
        "exit_code": 0,
        "manifest": oracle_manifest,
        "reapi_evidence": {
            "reapi_actions": 1,
            "direct_local_actions": 0,
            "ac_hits": 0,
            "ac_misses": 1,
            "action_digests": ["abc/140"],
            "uploaded_digests": ["def/10"],
            "materialized_outputs": ["3673014e.../6"],
        },
    }
    cmd_hit = {
        "name": "replay_cache",
        "exit_code": 0,
        "manifest": oracle_manifest,
        "reapi_evidence": {
            "reapi_actions": 1,
            "direct_local_actions": 0,
            "ac_hits": 1,
            "ac_misses": 0,
            "action_digests": ["abc/140"],
            "uploaded_digests": [],
            "materialized_outputs": ["3673014e.../6"],
        },
    }
    actual = {"tool": "slug", "commands": [cmd_miss, cmd_hit]}
    expected = {
        "commands": [
            {"name": "prime_cache", "exit_code": 0, "manifest": oracle_manifest},
            {"name": "replay_cache", "exit_code": 0, "manifest": oracle_manifest},
        ]
    }
    failures = compare_result(fixture, actual, expected=expected)
    assert failures == []


def test_reapi_evidence_comparison_rejects_empty_uploads_on_ac_miss() -> None:
    """An AC miss must have nonempty uploaded_digests."""
    fixture = load_fixture(FIXTURES / "reapi-action-cache-hit")
    oracle_manifest = [
        {
            "digest": "3673014e72b67383be302485694555a57ad393afdebaed6ded110a775bd0556d",
            "mode": "0o555",
            "path": "probe.txt",
            "root": "bazel-bin/pkg",
            "size": 6,
        }
    ]
    cmd_miss_empty_uploads = {
        "name": "prime_cache",
        "exit_code": 0,
        "manifest": oracle_manifest,
        "reapi_evidence": {
            "reapi_actions": 1,
            "direct_local_actions": 0,
            "ac_hits": 0,
            "ac_misses": 1,
            "action_digests": ["abc/140"],
            "uploaded_digests": [],
            "materialized_outputs": ["3673014e.../6"],
        },
    }
    cmd_hit = {
        "name": "replay_cache",
        "exit_code": 0,
        "manifest": oracle_manifest,
        "reapi_evidence": {
            "reapi_actions": 1,
            "direct_local_actions": 0,
            "ac_hits": 1,
            "ac_misses": 0,
            "action_digests": ["abc/140"],
            "uploaded_digests": [],
            "materialized_outputs": ["3673014e.../6"],
        },
    }
    actual = {"tool": "slug", "commands": [cmd_miss_empty_uploads, cmd_hit]}
    expected = {
        "commands": [
            {"name": "prime_cache", "exit_code": 0, "manifest": oracle_manifest},
            {"name": "replay_cache", "exit_code": 0, "manifest": oracle_manifest},
        ]
    }
    failures = compare_result(fixture, actual, expected=expected)
    assert any("uploaded_digests must be nonempty" in f for f in failures)



def test_group_cleanup_kills_and_reaps_after_termination_timeout(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    signals: list[int] = []

    class Process:
        pid = 17
        calls = 0

        def poll(self) -> None:
            return None

        def communicate(self, timeout: float | None = None) -> tuple[str, str]:
            self.calls += 1
            assert timeout == 5
            if self.calls == 1:
                raise subprocess.TimeoutExpired(["fake"], timeout)
            return ("", "")

    def killpg(pid: int, signal: int) -> None:
        assert pid == 17
        signals.append(signal)
        if signal == 0:
            raise ProcessLookupError

    monkeypatch.setattr("tools.v2_oracle_lib.runner.os.killpg", killpg)
    process = Process()
    _stop_group(process)  # type: ignore[arg-type]
    assert signals == [15, 9, 0]
    assert process.calls == 2
_GROUP_FIXTURE = FIXTURES / "loading-inflight-source-lock"


def _group_fixture_copy(tmp_path: Path) -> Path:
    root = tmp_path / "fixture"
    root.mkdir()
    (root / "fixture.toml").write_text(
        (_GROUP_FIXTURE / "fixture.toml").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    return root


def test_concurrent_group_fixture_parses_exact_contract() -> None:
    group = load_fixture(_GROUP_FIXTURE).concurrent_command_group
    assert group is not None
    assert (group.primary, group.contender, group.gate_path) == (
        "inflight_v1_loading",
        "same_output_base_noblock",
        "b/BUILD.bazel",
    )
    assert group.mutations == (
        Mutation(path="a/defs.bzl", find="V1_SENTINEL", replace="V2_SENTINEL"),
    )


@pytest.mark.parametrize(
    ("old", "new", "message"),
    [
        (
            "[concurrent_command_group]\n",
            "[concurrent_command_group]\nextra = true\n",
            "permits only",
        ),
        (
            'contender = "same_output_base_noblock"',
            'contender = "post_mutation_v2"',
            "adjacent commands zero and one",
        ),
        (
            'name = "post_mutation_v2"',
            'name = "inflight_v1_loading"',
            "unique command names",
        ),
        (
            "capture_server_epoch = true",
            'mutations = [{ path = "a/defs.bzl", find = "x", replace = "y" }]\n'
            "capture_server_epoch = true",
            "cannot declare mutations",
        ),
        (
            "capture_server_epoch = true",
            "capture_startup_diagnostics = true\ncapture_server_epoch = true",
            "cannot declare mutations or diagnostics",
        ),
        (
            "capture_server_epoch = true",
            "capture_server_epoch = false",
            "must capture the server epoch",
        ),
        ("expected_exit = 9", "expected_exit = 8", "must expect exit 9"),
        (
            'comparison = "semantic"',
            'comparison = "semantic"\nmanifest_roots = ["."]',
            "must not be at or under a manifest root",
        ),
        (
            'path = "a/defs.bzl"',
            'path = "b/BUILD.bazel"',
            "must differ from the FIFO gate",
        ),
    ],
)
def test_concurrent_group_parser_rejects_contract_widening(
    tmp_path: Path, old: str, new: str, message: str
) -> None:
    root = _group_fixture_copy(tmp_path)
    fixture_toml = root / "fixture.toml"
    text = fixture_toml.read_text(encoding="utf-8")
    assert old in text
    fixture_toml.write_text(text.replace(old, new, 1), encoding="utf-8")
    with pytest.raises(ValueError, match=message):
        load_fixture(root)


class _GroupProcess:
    def __init__(self, index: int, cwd: Path, behavior: str) -> None:
        self.pid = 4100 + index
        self.returncode: int | None = None
        self._index = index
        self._behavior = behavior
        self._reader: threading.Thread | None = None
        self.gate_content: str | None = None
        self.reaped = False
        if index == 0 and behavior != "gate_timeout":
            self._reader = threading.Thread(
                target=self._read_gate,
                args=(cwd / "b" / "BUILD.bazel",),
                name="test-fifo-primary",
            )
            self._reader.start()

    def _read_gate(self, gate: Path) -> None:
        with gate.open("r", encoding="utf-8") as source:
            if self._behavior == "early_exit":
                self.returncode = 1
            self.gate_content = source.read()
        if self.returncode is None:
            self.returncode = 0

    def poll(self) -> int | None:
        if self._behavior == "early_exit":
            return 1
        return self.returncode

    def communicate(self, timeout: float | None = None) -> tuple[str, str]:
        if self._index == 1:
            if self._behavior == "contender_timeout":
                raise subprocess.TimeoutExpired(["fake-contender"], timeout)
            self.returncode = 0 if self._behavior == "contender_wrong_exit" else 9
            return ("", "Another command (pid=4100) is running. Exiting immediately.")
        assert self._reader is not None
        self._reader.join(timeout)
        if self._reader.is_alive():
            raise subprocess.TimeoutExpired(["fake-primary"], timeout)
        return (
            "//a:before.txt\n//a:root\n//b:b\n//b:gate.txt\n",
            "M1_INFLIGHT_SOURCE_V1\n",
        )

    def stop(self) -> None:
        self.returncode = -15
        if self._reader is not None:
            self._reader.join(1)
        self.reaped = True


def _run_group_case(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    behavior: str = "success",
    timeout: float = 2,
    processes: list[_GroupProcess] | None = None,
) -> tuple[list[dict[str, object]], dict[str, object], Path, list[_GroupProcess]]:
    fixture = load_fixture(_GROUP_FIXTURE)
    workspace = tmp_path / "workspace"
    shutil.copytree(fixture.workspace, workspace)
    output_base = tmp_path / "output-base"
    output_base.mkdir()
    processes = [] if processes is None else processes

    def popen(argv: list[str], **kwargs: object) -> _GroupProcess:
        assert kwargs["start_new_session"] is True
        process = _GroupProcess(len(processes), Path(str(kwargs["cwd"])), behavior)
        processes.append(process)
        return process

    monkeypatch.setattr("tools.v2_oracle_lib.runner.subprocess.Popen", popen)
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._read_bazel_server_identity",
        lambda _: BazelServerIdentity(99, "start", ("127.0.0.1", 1234)),
    )
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._stop_group", lambda process: process.stop()
    )
    records, evidence = _run_loading_inflight_group(
        fixture,
        ToolConfig(name="bazel", executable=Path("/fake/bazel")),
        RunOptions(run_root=tmp_path / "runs", timeout_seconds=timeout),
        workspace,
        output_base,
        {},
        ServerEpochs(),
    )
    return records, evidence, workspace, processes


def test_concurrent_group_handshake_orders_records_and_replaces_gate(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    records, evidence, workspace, processes = _run_group_case(
        tmp_path, monkeypatch
    )
    assert [record["name"] for record in records] == [
        "inflight_v1_loading",
        "same_output_base_noblock",
    ]
    assert [record["exit_code"] for record in records] == [0, 9]
    assert [record["server_epoch"] for record in records] == [1, 1]
    assert records[1]["mutations"][0]["path"] == "a/defs.bzl"
    gate = workspace / "b" / "BUILD.bazel"
    assert gate.is_file() and not stat.S_ISFIFO(gate.stat().st_mode)
    group = load_fixture(_GROUP_FIXTURE).concurrent_command_group
    assert group is not None
    assert gate.read_text(encoding="utf-8") == group.gate_content
    assert processes[0].gate_content == group.gate_content
    assert evidence["gate_mode"] == "0600"
    assert "V2_SENTINEL" in (workspace / "a" / "defs.bzl").read_text(
        encoding="utf-8"
    )


@pytest.mark.parametrize(
    ("behavior", "message"),
    [
        ("early_exit", "primary exited before FIFO release"),
        ("gate_timeout", "FIFO gate readiness"),
        ("contender_timeout", "collecting lock contender"),
        ("contender_wrong_exit", "lock contender must exit 9"),
    ],
)
def test_concurrent_group_failure_cleans_fifo_and_processes(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    behavior: str,
    message: str,
) -> None:
    processes: list[_GroupProcess] = []
    with pytest.raises((RuntimeError, TimeoutError), match=message):
        _run_group_case(
            tmp_path,
            monkeypatch,
            behavior,
            timeout=0.05 if behavior == "gate_timeout" else 2,
            processes=processes,
        )
    assert not (tmp_path / "workspace" / "b" / "BUILD.bazel").exists()
    if behavior == "early_exit":
        assert processes[0].reaped


def test_concurrent_group_writer_and_replacement_failures_cleanup(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    original_open = Path.open

    def fail_writer(path: Path, *args: object, **kwargs: object):
        if path.name == "BUILD.bazel" and args and args[0] == "w":
            raise OSError("writer failed")
        return original_open(path, *args, **kwargs)

    monkeypatch.setattr(Path, "open", fail_writer)
    with pytest.raises(RuntimeError, match="writer failed before readiness"):
        _run_group_case(tmp_path, monkeypatch, behavior="gate_timeout")
    assert not (tmp_path / "workspace" / "b" / "BUILD.bazel").exists()

    monkeypatch.undo()
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner.os.replace",
        lambda *_: (_ for _ in ()).throw(OSError("replace failed")),
    )
    replace_root = tmp_path / "replace"
    replace_root.mkdir()
    with pytest.raises(OSError, match="replace failed"):
        _run_group_case(replace_root, monkeypatch)
    assert not (replace_root / "workspace" / "b" / "BUILD.bazel").exists()


def test_concurrent_group_preserves_primary_error_with_cleanup_cause(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = load_fixture(_GROUP_FIXTURE)
    workspace = tmp_path / "workspace"
    shutil.copytree(fixture.workspace, workspace)
    output_base = tmp_path / "output-base"
    output_base.mkdir()
    process = _GroupProcess(0, workspace, "gate_timeout")
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner.subprocess.Popen", lambda *_, **__: process
    )
    monkeypatch.setattr(
        "tools.v2_oracle_lib.runner._stop_group",
        lambda _: (_ for _ in ()).throw(RuntimeError("cleanup failed")),
    )
    with pytest.raises(TimeoutError) as error:
        _run_loading_inflight_group(
            fixture,
            ToolConfig(name="bazel", executable=Path("/fake/bazel")),
            RunOptions(run_root=tmp_path / "runs", timeout_seconds=0.05),
            workspace,
            output_base,
            {},
            ServerEpochs(),
        )
    assert isinstance(error.value.__cause__, RuntimeError)
    assert "cleanup failed" in str(error.value.__cause__)
    assert not (workspace / "b" / "BUILD.bazel").exists()
