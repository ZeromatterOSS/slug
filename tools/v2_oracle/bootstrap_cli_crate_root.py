"""Bind the CLI Rustc's first parameter word to a held Stage 0 execution."""

import hashlib
import os
import re
import stat

from tools.v2_oracle import bazel_compact_log as log
from tools.v2_oracle import bootstrap_cache_rustc_graph as graph
from tools.v2_oracle.bootstrap_action_family_commands import FamilyGraphJoin


TARGET = log.CLI_OWNER.removeprefix("@@")
QUERY = f'mnemonic("^Rustc$", {TARGET})'
PRIMARY = re.compile(r"bazel-out/[A-Za-z0-9_.-]+/bin/app/slug_cli_v2/slug")


def _check_primary(path):
    if not PRIMARY.fullmatch(log.relative_path(path)) or len(path) > 1024:
        raise ValueError("invalid CLI Rustc primary")


def _select(broad, narrow):
    join = FamilyGraphJoin()
    full, filtered = join.tables(broad), join.tables(narrow)
    actions = graph.rows(broad, "actions")
    selected = graph.rows(narrow, "actions")
    if not 0 < len(actions) <= graph.ACTION_LIMIT or len(selected) != 1:
        raise ValueError("CLI Rustc action roster")
    action, = selected
    key = join.identity(filtered, action, ("Rustc",))
    _, owner, _, configuration, is_tool, _, action_key, (primary, _), outputs, _ = key
    if owner != log.CLI_OWNER or is_tool or any(tree for _, tree in outputs):
        raise ValueError("CLI Rustc target or output type")
    _check_primary(primary)

    matching = None
    for row in actions:
        if row["mnemonic"] != "Rustc":
            continue
        target = full["targets"][graph.graph_id(row["targetId"])]
        if graph._label(target["label"], graph.PATH_LIMIT) != owner:
            continue
        if matching is not None or join.identity(full, row, ("Rustc",)) != key:
            raise ValueError("ambiguous or different CLI Rustc identity")
        matching = row
    if matching is None:
        raise ValueError("missing CLI Rustc in the release graph")

    # The family join sorts outputs. The compact log commits to original order.
    def ordered(table, row):
        return tuple(join.coordinate(table, artifact)[0] for artifact in row["outputIds"])

    ordered_outputs = ordered(full, matching)
    if ordered_outputs != ordered(filtered, action):
        raise ValueError("CLI Rustc output order differs")
    output_ids = set(matching["outputIds"])
    remaining = graph.OUTPUT_LIMIT
    for row in actions:
        declared = graph.rows(row, "outputIds")
        remaining -= len(declared)
        if not declared or remaining < 0:
            raise ValueError("CLI Rustc producer roster bound")
        if row is not matching and any(graph.graph_id(value) in output_ids for value in declared):
            raise ValueError("another producer declares a CLI Rustc output")
    inputs = join.memberships(full, matching, bounded=True)
    if not inputs or inputs != join.memberships(filtered, action, bounded=True):
        raise ValueError("CLI Rustc input membership differs")
    arguments = graph.rows(action, "arguments")
    if not 0 < len(arguments) <= log.MAX_ARGV:
        raise ValueError("CLI Rustc logical argument count")
    if "arguments" in matching and graph.rows(matching, "arguments") != arguments:
        raise ValueError("CLI Rustc logical arguments differ")
    selection = log.SelectedRustc(configuration, action_key, primary, ordered_outputs,
                                  tuple(arguments), owner=owner)
    log.validate_selection((selection,))
    return selection


def select(graph_raw: bytes, narrow_raw: bytes) -> log.SelectedRustc:
    """Pair the held release graph with QUERY's jsonproto including artifacts and argv."""
    try:
        return _select(graph._json(graph_raw, graph.CAPTURE_BYTES),
                       graph._json(narrow_raw, graph.SELECTED_LIMIT))
    except (AttributeError, KeyError, TypeError, RecursionError) as error:
        raise ValueError("invalid CLI Rustc action graph") from error


def capture(selection, base_fd, log_relative, execroot_relative, invocation_id, decode_zstd):
    """Run inside the caller's private base and return only the pinned Rust fixture fields."""
    if type(selection) is not log.SelectedRustc or selection.owner != log.CLI_OWNER:
        raise ValueError("CLI Rustc selection required")
    _check_primary(selection.primary)
    # Hold the execroot across decoding and all materialized reads. A new tree
    # at the same spelling must not stand in for the one present at entry.
    anchor = log.relative_path(execroot_relative) + "/bazel-out"
    with log.owned_parent(base_fd, anchor) as (held, _, _):
        before = log.identity(os.fstat(held))
        observed = log.read_owned_compact(
            base_fd, log_relative, execroot_relative, invocation_id, (selection,), decode_zstd,
        )[selection.primary]
        with log.owned_parent(base_fd, anchor) as (named, _, _):
            if before != log.identity(os.fstat(held)) or before != log.identity(os.fstat(named)):
                raise ValueError("CLI Rustc execution root changed")

    # read_owned_compact authenticates the single local non-hit, ordered outputs,
    # parameter input digest, materialized files and exact argv reconstruction.
    _, executable, mode = observed["outputs"][selection.outputs.index(selection.primary)]
    if not 0 < executable.size <= log.MAX_OUTPUT_BYTES or not mode & stat.S_IXUSR or mode & ~0o777:
        raise ValueError("CLI Rustc output is not a bounded executable")
    parameter = observed["parameter_digest"]
    payload = observed["parameter_bytes"]
    first = payload.partition(b"\n")[0]
    log.relative_path(first.decode("ascii"))
    return {"bazel": {
        "target": TARGET, "runner": "local", "spawn_rows": 1,
        "primary": selection.primary, "output_digest": f"{executable.sha256}/{executable.size}",
        "param_path": selection.primary + "-0.params", "param_argv_index": observed["parameter_argument"],
        "param_digest": f"{parameter.sha256}/{parameter.size}", "param_lines": payload.count(b"\n"),
        "param_first_word_digest": f"{hashlib.sha256(first).hexdigest()}/{len(first)}",
    }}
