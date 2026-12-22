"""Check installed release Rustc, CppCompile and RunfilesSupport environment proofs."""

from collections import Counter
from pathlib import Path

from tools.v2_oracle import bootstrap_action_family_commands as family
from tools.v2_oracle import bootstrap_action_files as files
from tools.v2_oracle import bootstrap_cache_rustc_graph as graph


SIDECAR = "release-native-environment.txt"
FAMILIES = ("SourceSymlinkManifest", "RepoMappingManifest", "SymlinkTree")
QUERY = 'mnemonic("^(' + "|".join(FAMILIES) + ')$", deps(//app/slug_cli_v2:slug))'
BINARY_OWNERS = (files.OWNER, "@@//app/slug_repository_helper_v2:repository_helper_image",
                 "@@//app/slug_reapi_v2/worker:native_support_worker")


def fixture_sidecar(graph_raw, text_raw, fixture):
    """Bind the independent native text query to the same private graph and flags."""
    entry = files.text_sidecar(graph_raw, text_raw, fixture, SIDECAR,
                               "installed_bootstrap_native_environment_text_v1")
    if (fixture.get("compare_fixed_environment_map") is not True or "rustc_family_windows" in fixture
            or not text_raw.endswith(b"\n\n") or not 1 <= text_raw.count(b"\n\n") <= 1024):
        raise ValueError("invalid native environment capture")
    return entry


def _require(row, **fields):
    # JSON booleans must never impersonate counts, especially the one CLI row.
    if not isinstance(row, dict) or any(
            key not in row or type(row[key]) is not type(expected) or row[key] != expected
            for key, expected in fields.items()):
        raise ValueError("incomplete installed environment comparison")


def _indices(values, width, limit):
    if (type(values) is not list or len(values) != width
            or any(type(v) is not int or not 0 <= v < limit for v in values)):
        raise ValueError("invalid action coordinate")
    return values


def _release_coordinates(proof, actions, raw):
    count = len(actions)
    consumer = _indices(proof.get("release_coordinate"), 2, count)
    slots = graph.rows(proof, "producer_slots")
    if len(slots) != 2:
        raise ValueError("missing release producers")
    pairs = [consumer]
    for row in slots:
        left, output, right, translated = _indices(row, 4, count)
        if output != 0 or translated != 0:
            raise ValueError("expected primary binary output")
        pairs.append((left, right))
    if len({right for _, right in pairs}) != 3:
        raise ValueError("repeated Slug release action")
    targets = graph.index(raw, "targets")
    configs = graph.index(raw, "configuration")
    checksums = []
    for (ordinal, _), owner in zip(pairs, BINARY_OWNERS, strict=True):
        action = actions[ordinal]
        _require(action, mnemonic="Rustc")
        label = targets[graph.graph_id(action["targetId"])]["label"]
        config = configs[graph.graph_id(action["configurationId"])]
        outputs = graph.rows(action, "outputIds")
        if (graph._label(label, graph.PATH_LIMIT) != owner or graph.flag(config, "isTool")
                or not graph.SHA256.fullmatch(config["checksum"])
                or len(outputs) != 1 or graph.graph_id(outputs[0]) != graph.graph_id(action["primaryOutputId"])):
            raise ValueError("release producer scope differs")
        checksums.append(config["checksum"])
    cli, helper, worker = checksums
    if cli != worker or cli == helper:
        raise ValueError("release transition differs")


def _verify_cpp(raw, actions, roster, family_raw, fixture, report):
    # Both comparisons are over every CppCompile in the same paired graph.
    # Cross-check their denominators independently of the optional verdicts.
    count = roster["CppCompile"]
    commands = graph._json(family_raw, family.MAX_SIDECAR)
    digest = graph._sha256(family_raw)
    graph_digest = fixture["bazel_graph_sha256"]
    if not count or fixture.get("inspect_family_commands") is not True:
        raise ValueError("missing C++ command comparison")
    _require(fixture.get("family_commands"), sha256=digest,
             path=str(Path(fixture["bazel_graph"]).with_name("bazel-family-commands.json")))
    _require(commands, scope="bazel_family_logical_argv", version=1, release_graph_sha256=graph_digest)
    _require(commands.get("roster"), CppCompile=count, CargoBuildScriptRun=roster["CargoBuildScriptRun"])
    rows = graph.rows(commands, "actions")
    if len(rows) != sum(roster[name] for name in family.FAMILIES):
        raise ValueError("command roster differs")
    # Rejoin the exact primary, action key, rule and configuration. The Rust
    # observer separately checks both sides' declared artifacts at argv[0].
    join = family.FamilyGraphJoin()
    tables = join.tables(raw)
    cpp = {a["primaryOutputId"]: a for a in actions if a["mnemonic"] == "CppCompile"}
    for row in rows:
        if row["family"] != "CppCompile":
            continue
        action = cpp.pop(graph.graph_id(row["primary_artifact"]))
        identity = join.identity(tables, action, ("CppCompile",))
        _require(row, rule_class=identity[2], configuration_checksum=identity[3],
                 action_key=identity[6], discovers_inputs=True)
        pairs = graph.rows(action, "environmentVariables")
        argv = graph.rows(row, "argv")
        if (not identity[9] or [entry["key"] for entry in pairs] != ["PATH", "PWD"]
                or not argv or argv[0] != "/usr/bin/gcc"):
            raise ValueError("C++ tool or declaration order differs")
    if cpp:
        raise ValueError("incomplete C++ primary coverage")

    command = report.get("family_command_argv")
    _require(command, scope="paired_family_logical_argv", matched=True,
             release_graph_sha256=graph_digest, sidecar_sha256=digest, cpp_first_open_detail=None)
    _require(command["families"]["CppCompile"], roster=count, matched=True, normalized=count,
             projection_equal=count, open=0, first_open=None)
    tool, declared, _ = _indices(command.get("cpp_role_coverage"), 3, count + 1)
    if tool != count or declared != 0:
        raise ValueError("configured C++ tool and declared File identities differ")
    _require(report.get("canonical_cpp_compile"), roster=count, maps=count, ordered=count,
             configured_gcc_path_only=count)


def verify_report(graph_raw, text_raw, fixture, report, *, family_raw=None):
    """Require all applicable verdicts, independent of the installed test's exit code."""
    entry = fixture_sidecar(graph_raw, text_raw, fixture)
    if fixture.get("bazel_native_environment_text") != entry:
        raise ValueError("native environment capture differs")
    _require(report, production_edge_profile="installed_bootstrap", edges_equal=True,
             bazel_graph_sha256=entry["bazel_graph_sha256"], bazel_native_environment_text_sha256=entry["sha256"])
    _require(report.get("source_exec_paths"), edges_equal=True)
    _require(report.get("owner_execution_platforms"), matched=True)
    release = report.get("canonical_release_rustc_fixed_environment_roles")
    try:
        raw = graph._json(graph_raw, graph.CAPTURE_BYTES)
        actions = list(files.distinct_actions(raw))
        count = len(actions)
        roster = Counter(action["mnemonic"] for action in actions)
        _require(report, paired_actions=count)
        _require(release, scope="paired_release_rustc_fixed_environment_v2", paired_actions=count,
                 raw_unresolved=1, release_capture=True, release_refusal=None, release_roles=4,
                 changed_generated=2, normalized=True, ordered=True, matched=True)
        _release_coordinates(release, actions, raw)
        if roster["CppCompile"] or family_raw is not None:
            _verify_cpp(raw, actions, roster, family_raw, fixture, report)
    except (KeyError, TypeError, AttributeError, RecursionError) as error:
        raise ValueError("invalid release graph") from error

    trees = roster["SymlinkTree"]
    rows = sum(roster[name] for name in FAMILIES)
    if trees == 0 or rows != text_raw.count(b"\n\n"):
        raise ValueError("native text roster differs")
    _require(report.get("canonical_fixed_environment"), scope="canonical_fixed_environment_map",
             paired_actions=count, key_differences=0, refused=0)
    census = report.get("canonical_native_environment_census")
    _require(census, scope="paired_fixed_environment_residual_v1", paired_actions=count)
    _require(census.get("text"), status="captured", text_rows=rows, raw_rows=rows,
             joined=rows, ambiguous=0, unavailable=0)
    if _indices(census.get("tree_fixed_observed"), 2, trees + 1) != [trees, 0]:
        raise ValueError("incomplete SymlinkTree fixed maps")
    proof = report.get("canonical_native_symlink_tree_constructor_class")
    _require(proof, scope="pinned_bazel_9_2_runfiles_support_constructor_v1", paired_actions=count,
             matched=True, raw_unproved=trees, candidates=trees, proved=trees, first_open=None,
             action_key_fingerprint_open=trees)
    spent, limit = _indices(proof.get("work"), 2, graph.MEMBERSHIP_LIMIT + 1)
    if not 0 < spent <= limit == graph.MEMBERSHIP_LIMIT:
        raise ValueError("invalid constructor work")
    return trees
