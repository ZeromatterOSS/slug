"""Bind the installed graph's root repository mapping and literal FileWrite verdicts."""

from pathlib import Path

from tools.v2_oracle import bootstrap_cache_rustc_graph as graph


OWNER = "@@//app/slug_cli_v2:slug"
SIDECAR = "bazel-file-writes.txt"
MAX_TEXT = 2 << 20


def fixture_sidecar(graph_raw, text_raw, fixture):
    """Return the fixture entry. The caller retains both captures under private custody."""
    return text_sidecar(graph_raw, text_raw, fixture, SIDECAR, "installed_bootstrap_file_write_v1")


def text_sidecar(graph_raw, text_raw, fixture, name, scope):
    if not isinstance(fixture, dict):
        raise ValueError("missing action file fixture")
    path = fixture.get("bazel_graph")
    if not isinstance(path, str) or "\0" in path:
        raise ValueError("invalid Bazel graph path")
    path = Path(path)
    flags = fixture.get("configuration_flags")
    if (fixture.get("production_edge_profile") != "installed_bootstrap"
            or not path.is_absolute() or not path.name or path.name == name or ".." in path.parts
            or type(flags) is not list or not 1 <= len(flags) <= 32
            or any(type(flag) is not str or not 0 < len(flag) <= 4096 for flag in flags)
            or type(graph_raw) is not bytes or not 0 < len(graph_raw) <= graph.CAPTURE_BYTES
            or fixture.get("bazel_graph_sha256") != graph._sha256(graph_raw)
            or type(text_raw) is not bytes or not 0 < len(text_raw) <= MAX_TEXT):
        raise ValueError("action file capture differs from the protected graph scope")
    return {
        "scope": scope,
        "path": str(path.with_name(name)),
        "sha256": graph._sha256(text_raw),
        "bazel_graph_sha256": fixture["bazel_graph_sha256"],
        "configuration_flags": flags.copy(),
    }


def distinct_actions(raw):
    """Yield actions in edge-graph ordinal order, folding shared source symlinks."""
    actions = graph.rows(raw, "actions")
    if not 0 < len(actions) <= graph.ACTION_LIMIT:
        raise ValueError("Bazel action count limit")
    distinct = {}
    for action in actions:
        primary = graph.graph_id(action["primaryOutputId"])
        family = action["mnemonic"]
        if primary in distinct:
            # The accepted edge comparison folds identical shared source Symlinks.
            if family != "Symlink" or action["outputIds"] != [primary] or action != distinct[primary]:
                raise ValueError("ambiguous Bazel action primary output")
            continue
        distinct[primary] = action
        yield action


def _inventory(raw):
    targets = graph.index(raw, "targets")
    configs = graph.index(raw, "configuration")
    manifest = None
    writes = 0
    for count, action in enumerate(distinct_actions(raw), 1):
        family = action["mnemonic"]
        primary = action["primaryOutputId"]
        if family == "FileWrite":
            writes += 1
        if family != "RepoMappingManifest":
            continue
        owner = targets[graph.graph_id(action["targetId"])]["label"]
        config_id = graph.optional_id(action, "configurationId")
        if owner not in (OWNER, OWNER[2:]) or config_id is None:
            continue
        config = configs[config_id]
        if graph.flag(config, "isTool") or config["checksum"] == "none":
            continue
        contents = action.get("fileContents")
        if (manifest is not None or not graph.SHA256.fullmatch(config["checksum"])
                or graph.flag(action, "isExecutable") or action["outputIds"] != [primary]
                or not isinstance(contents, str) or not 0 < len(contents) <= 1 << 20):
            raise ValueError("invalid or ambiguous root repository mapping")
        # Bazel widens each internal byte to a Latin-1 character in jsonproto.
        manifest = contents.encode("latin-1")
    if manifest is None:
        raise ValueError("missing target root repository mapping")
    return count, writes, manifest


def _literal_count(text, writes):
    # Rust joins every text row to its exact action and checks its body and mode.
    # Only explicit providers count. An omitted JSON string cannot prove emptiness.
    if not 0 < writes <= 1024 or text.count(b"\n\n") != writes or not text.endswith(b"\n\n"):
        raise ValueError("FileWrite text roster differs from the graph")
    count = 0
    for block in text[:-2].split(b"\n\n"):
        lines = block.split(b"\n", 12)
        if not 2 <= len(lines) <= 12 or lines[1] != b"  Mnemonic: FileWrite":
            raise ValueError("unexpected FileWrite text row")
        bodies = [line for line in lines if line.startswith(b"  FileWriteContents:")]
        if bool(bodies) != any(line.startswith(b"  IsExecutable:") for line in lines):
            raise ValueError("incomplete FileWrite provider row")
        if bodies:
            if (bodies != [lines[-1]] or not lines[-1].startswith(b"  FileWriteContents: [")
                    or not lines[-1].endswith(b"]")
                    or lines[-2] not in (b"  IsExecutable: true", b"  IsExecutable: false")):
                raise ValueError("invalid FileWrite provider row")
            count += 1
    if not count:
        raise ValueError("missing literal FileWrite providers")
    return count


def verify_report(graph_raw, text_raw, fixture, report):
    """Verify both optional verdicts in an accepted generated-edge report."""
    expected = fixture_sidecar(graph_raw, text_raw, fixture)
    if (fixture.get("compare_repo_mapping_manifest") is not True
            or fixture.get("compare_file_write_fields") is not True
            or fixture.get("bazel_file_write_text") != expected
            or not isinstance(report, dict)
            or report.get("production_edge_profile") != "installed_bootstrap"
            or report.get("bazel_graph_sha256") != expected["bazel_graph_sha256"]
            or report.get("edges_equal") is not True
            or not isinstance(report.get("source_exec_paths"), dict)
            or report["source_exec_paths"].get("edges_equal") is not True):
        raise ValueError("action file proof lacks the protected graph pairing")
    try:
        actions, writes, manifest = _inventory(graph._json(graph_raw, graph.CAPTURE_BYTES))
    except (KeyError, TypeError, AttributeError, RecursionError) as error:
        raise ValueError("invalid Bazel action graph") from error
    count = _literal_count(text_raw, writes)
    mapping = report.get("repo_mapping_manifest")
    literal = report.get("literal_file_write_fields")
    for proof, size in ((mapping, actions), (literal, count)):
        if (not isinstance(proof, dict) or proof.get("matched") is not True
                or proof.get("action_key_compared") is not False
                or type(proof.get("paired_actions")) is not int or proof["paired_actions"] != size):
            raise ValueError("missing or incomplete action file comparison")
    if (type(report.get("paired_actions")) is not int or report["paired_actions"] != actions
            or mapping.get("owner") != OWNER or mapping.get("mnemonic") != "RepoMappingManifest"
            or mapping.get("executable") is not False or type(mapping.get("bytes")) is not int
            or mapping["bytes"] != len(manifest) or mapping.get("sha256") != graph._sha256(manifest)
            or literal.get("mnemonic") != "FileWrite" or literal.get("scope") != "scalar content"):
        raise ValueError("root repository mapping or scalar FileWrite scope differs")
    return count
