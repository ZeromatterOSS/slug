"""Join exact broad and narrow Bazel cache Rustc action-graph captures."""

import hashlib
import json
import re
import subprocess


CAPTURE_BYTES = 12 << 20
ACTION_LIMIT = 8192
OUTPUT_LIMIT = 32768
MEMBERSHIP_LIMIT = 262144
RUST_WORK_LIMIT = 2_000_000
TABLE_LIMIT = 2 * MEMBERSHIP_LIMIT
PATH_LIMIT = 4096


SELECTED_OWNER = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2"
SOURCE_ROOT = "app/slug_reapi_cache_v2/src/lib.rs"
SYSROOT_ANCHOR = "rust.sysroot"
WRAPPER_OWNER = "@@rules_rust+//util/process_wrapper:process_wrapper"
SELECTED_LIMIT = 4 << 20
REPORT_LIMIT = 8 << 10
LOGICAL_REPORT_LIMIT = REPORT_LIMIT + 64 * 4096
LOGICAL_WORD_BYTES = 4 << 20
MAX_SELECTED = 8
MAX_ACTION_OUTPUTS = 64
MAX_OPERANDS = 32
MAX_ARGV = 4096
PATH_REFUSALS = frozenset({
    "rustc_path_arguments", "rustc_path_operand_overlap", "rustc_path_input_membership",
    "rustc_path_generated_source", "rustc_path_donor", "rustc_path_compiler",
    "rustc_path_donor_owner", "rustc_path_graph_shape",
})
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
# The pinned rustc.bzl constructs a wrapper prefix from these flag/operand
# pairs. Delimit it before interpreting any words belonging to rustc itself.
PREFIX_OPTIONS = frozenset({
    "--arg-file", "--env-file", "--subst", "--volatile-status-file",
    "--stable-status-file", "--out-dir", "--rustc-output-format",
    "--rustc-quit-on-rmeta", "--output-file", "--require-explicit-unstable-features",
})


def rows(row, field):
    data = row.get(field, [])
    if not isinstance(data, list):
        raise ValueError(f"invalid {field} array")
    return data


def graph_id(value):
    if type(value) is not int or not 0 < value < 1 << 32:
        raise ValueError("invalid Bazel graph ID")
    return value


def optional_id(row, key):
    value = row.get(key, 0)
    return None if type(value) is int and value == 0 else graph_id(value)


def flag(row, field):
    value = row.get(field, False)
    if type(value) is not bool:
        raise ValueError(f"invalid {field} flag")
    return value


def index(graph, field):
    records = rows(graph, field)
    if len(records) > TABLE_LIMIT:
        raise ValueError(f"{field} census table limit")
    result = {}
    for row in records:
        key = graph_id(row["id"])
        if key in result:
            raise ValueError(f"duplicate {field} ID")
        result[key] = row
    return result


def path_fragment_component(fragments, fragment):
    row = fragments[fragment]
    label = row["label"]
    if not isinstance(label, str) or not label or label in (".", "..") or "/" in label or "\0" in label:
        raise ValueError("invalid Bazel path fragment")
    return label, optional_id(row, "parentId")


def artifact_components(artifact, fragments, debit, category):
    fragment = graph_id(artifact["pathFragmentId"])
    pieces, size = [], 0
    while fragment is not None:
        debit(category, 1)
        label, fragment = path_fragment_component(fragments, fragment)
        size += bool(pieces) + len(label.encode())
        if size > PATH_LIMIT:
            raise ValueError("Bazel input path exceeds its byte bound")
        pieces.append(label)
    return pieces[::-1], size

def input_artifact_ids(action, sets, artifacts, debit, *, limit=None):
    roots = rows(action, "inputDepSetIds")
    debit("root_refs", len(roots))
    ids, visited, active = set(), set(), set()
    stack = [(None, reversed(roots))]
    while stack:
        owner, iterator = stack[-1]
        try:
            node = graph_id(next(iterator))
        except StopIteration:
            stack.pop()
            if owner is not None:
                active.remove(owner)
                visited.add(owner)
            continue
        if node in visited:
            continue
        if node in active:
            raise ValueError("cyclic Bazel input depset")
        active.add(node)
        debit("depset_nodes", 1)
        depset = sets[node]
        direct = rows(depset, "directArtifactIds")
        debit("direct_slots", len(direct))
        for value in direct:
            artifact = graph_id(value)
            if artifact not in artifacts:
                raise ValueError("unknown Bazel input artifact")
            if limit is not None and len(ids) >= limit and artifact not in ids:
                raise ValueError("Bazel input membership exceeds its bound")
            ids.add(artifact)
        children = rows(depset, "transitiveDepSetIds")
        debit("transitive_slots", len(children))
        stack.append((node, reversed(children)))
    return ids


def _sha256(data):
    return hashlib.sha256(data).hexdigest()


def _json(data, limit):
    def unique(pairs):
        result = dict(pairs)
        if len(result) != len(pairs):
            raise ValueError("duplicate Bazel JSON field")
        return result

    if type(data) is not bytes or not 0 < len(data) <= limit:
        raise ValueError("Bazel graph byte limit")
    def invalid_constant(_value):
        raise ValueError("invalid Bazel JSON constant")

    value = json.loads(data, object_pairs_hook=unique, parse_constant=invalid_constant)
    if type(value) is not dict:
        raise ValueError("invalid Bazel graph")
    return value


def _word(value, limit):
    if type(value) is not str or not value or "\0" in value or len(value.encode()) > limit:
        raise ValueError("invalid Bazel action word")
    return value


def _label(value, limit):
    value = _word(value, limit)
    if value.startswith("//"):
        return "@@" + value
    if not value.startswith("@@") or "//" not in value:
        raise ValueError("Bazel action label is not canonical")
    return value


def _wrapper_operands(argv, path_limit):
    return _bounded_wrapper_operands(argv, path_limit, MAX_OPERANDS)


def _bounded_wrapper_operands(argv, path_limit, operand_limit):
    if not 3 <= len(argv) <= MAX_ARGV:
        raise ValueError("cache Rustc argv count")
    for word in argv:
        if type(word) is not str or "\0" in word:
            raise ValueError("invalid cache Rustc argv word")
    tool = _word(argv[0], path_limit)
    operands = []
    for option in range(1, len(argv), 2):
        flag = argv[option]
        if flag == "--":
            if option + 1 >= len(argv) or argv[option + 1] in ("", "--"):
                raise ValueError("cache Rustc compiler word absent")
            return tool, operands, option
        if flag not in PREFIX_OPTIONS or option + 1 >= len(argv) or argv[option + 1] == "--":
            raise ValueError("unrecognized cache Rustc wrapper prefix")
        if flag == "--arg-file":
            if len(operands) >= operand_limit:
                raise ValueError("cache Rustc wrapper operand count")
            operands.append((option + 1, _word(argv[option + 1], path_limit)))
    raise ValueError("cache Rustc compiler boundary absent")


def _path_roles(argv, delimiter, path_limit):
    source_position = delimiter + 2
    if len(argv) <= source_position or argv[source_position] != SOURCE_ROOT:
        raise ValueError("cache Rustc source-root word differs")
    sysroot = None
    for position in range(source_position + 1, len(argv)):
        word = argv[position]
        if word == "--sysroot":
            raise ValueError("cache Rustc sysroot word must use the pinned inline form")
        if word == "--":
            raise ValueError("unexpected cache Rustc compiler argument boundary")
        if word.startswith("--sysroot="):
            if sysroot is not None:
                raise ValueError("ambiguous cache Rustc sysroot word")
            directory = _word(word.removeprefix("--sysroot="), path_limit)
            if (any(component in ("", ".", "..") for component in directory.split("/"))
                    or "\r" in directory or "\n" in directory):
                raise ValueError("invalid cache Rustc sysroot directory")
            sysroot = position, _word(f"{directory}/{SYSROOT_ANCHOR}", path_limit)
            # Both the compiler symlink and the donor come from the pinned
            # rules_rust toolchain generator, with a shared sysroot directory.
            if argv[delimiter + 1] != f"{directory}/bin/rustc":
                raise ValueError("cache Rustc compiler and generated sysroot differ")
    if sysroot is None:
        raise ValueError("cache Rustc sysroot word absent")
    return source_position, sysroot


MAX_ENV_FILES = 64
MAX_TREE_ROLES = 64


def tree_operands(argv, delimiter, path_limit):
    result = []
    for position in range(1, delimiter, 2):
        flag, word = argv[position:position + 2]
        if flag == "--out-dir":
            role, name = "out_dir", word
        elif flag == "--subst":
            key, separator, value = word.partition("=")
            if not separator or not key or key != value:
                continue
            role, name = "subst_dir", key
        else:
            continue
        try:
            name = _word(name, path_limit)
        except ValueError:
            continue
        if "%" not in name and "=" not in name:
            result.append((position + 1, role, name))
        if len(result) > MAX_TREE_ROLES:
            return []
    return result


def logical_word_row(argv, primary, primary_path, delimiter, argv_sha256, env_files=None, directory_roles=None):
    """Exact unspilled word hashes plus independently declared primary roles."""
    if not 0 < len(argv) <= MAX_ARGV:
        raise ValueError("Rustc logical word count")
    raw = hashlib.sha256(b"slug.stage103.logical-argv\0v1")
    hashes = []
    total = 0
    for word in argv:
        if type(word) is not str or "\0" in word:
            raise ValueError("Rustc logical word shape")
        encoded = word.encode("utf-8")
        total += len(encoded) + 4
        if total > LOGICAL_WORD_BYTES:
            raise ValueError("Rustc logical word byte limit")
        raw.update(len(encoded).to_bytes(4, "big"))
        raw.update(encoded)
        hashes.append(_sha256(encoded))
    roles = []
    prefix = [position + 1 for position in range(1, delimiter, 2)
              if argv[position] == "--output-file" and argv[position + 1] == primary_path]
    if len(prefix) == 1:
        roles.append([prefix[0], "wrapper_output"])
    for name, affix in (("emit_link", "--emit=link="), ("emit_metadata", "--emit=metadata="),
                        ("emit_dep_info", "--emit=dep-info=")):
        found = [position for position in range(delimiter + 2, len(argv))
                 if argv[position] == affix + primary_path]
        if len(found) == 1:
            roles.append([found[0], name])
    if "/" in primary_path:
        expected = [("primary_out_dir", "--out-dir=" + primary_path.rsplit("/", 1)[0])]
        parts = primary_path.split("/", 3)
        if len(parts) == 4 and parts[0] == "bazel-out" and parts[2] == "bin":
            expected.append(("primary_bin_remap", "--remap-path-prefix=" + "/".join(parts[:3]) + "/="))
        for name, word in expected:
            found = [position for position in range(delimiter + 2, len(argv)) if argv[position] == word]
            if len(found) == 1:
                roles.append([found[0], name])
    roles.sort()
    row = {"primary_artifact": primary, "argv_sha256": argv_sha256,
           "logical_sha256": raw.hexdigest(), "word_sha256s": "".join(hashes),
           "primary_roles": roles}
    if env_files is not None:
        row["env_files"] = env_files
    if directory_roles is not None:
        row["directory_roles"] = directory_roles
    return row


def decode_capture(release, release_sha256, selected, *, include_path_roles=False,
                   on_path_refusal=None, execution=None, logical_words=None, contributors=None):
    """Rejoin exact Bazel IDs. Version 2 adds logical Source and sysroot roles."""
    if type(include_path_roles) is not bool or (logical_words is not None and not include_path_roles):
        raise ValueError("cache Rustc path role selection must be explicit")
    if contributors is not None and logical_words is None:
        raise ValueError("cache Rustc contributors require the logical words capture")
    contributor_row = None
    logical_rows = [] if logical_words is not None else None
    logical_remaining = MAX_ARGV
    env_remaining = MAX_ENV_FILES
    tree_remaining = MAX_TREE_ROLES
    if type(release) is not bytes or not 0 < len(release) <= CAPTURE_BYTES:
        raise ValueError("Bazel release graph byte limit")
    if _sha256(release) != release_sha256:
        raise ValueError("cache Rustc release graph digest differs")
    broad = _json(release, CAPTURE_BYTES)
    narrow = _json(selected, SELECTED_LIMIT)
    path_limit = PATH_LIMIT
    left = RUST_WORK_LIMIT

    def debit(_category, cost):
        nonlocal left
        if cost > left:
            raise ValueError("cache Rustc graph work limit")
        left -= cost

    def tables(raw):
        return {name: index(raw, name) for name in (
            "targets", "configuration", "artifacts", "pathFragments", "depSetOfFiles",
        )}

    def path(table, artifact):
        return "/".join(artifact_components(table["artifacts"][artifact], table["pathFragments"], debit, "path")[0])

    def owner(table, action):
        label = table["targets"][graph_id(action["targetId"])]["label"]
        return _label(label, path_limit)

    def configuration(table, action):
        row = table["configuration"][graph_id(action["configurationId"])]
        checksum = row["checksum"]
        if type(checksum) is not str or not SHA256.fullmatch(checksum):
            raise ValueError("invalid cache Rustc configuration")
        return checksum, flag(row, "isTool")

    def identity(table, action):
        outputs = rows(action, "outputIds")
        primary = graph_id(action["primaryOutputId"])
        key = action["actionKey"]
        if (not 0 < len(outputs) <= MAX_ACTION_OUTPUTS or outputs.count(primary) != 1
                or rows(action, "aspectDescriptorIds") or "unresolvedSymlinkTarget" in action
                or type(key) is not str or not SHA256.fullmatch(key)):
            raise ValueError("invalid cache Rustc action identity")
        debit("output", len(outputs))
        output_roles = tuple((path(table, graph_id(value)), flag(table["artifacts"][value], "isTreeArtifact"))
                             for value in outputs)
        if (len({name for name, _ in output_roles}) != len(outputs)
                or flag(table["artifacts"][primary], "isTreeArtifact")):
            raise ValueError("cache Rustc output role ambiguity")
        return (configuration(table, action), _label(action["executionPlatform"], path_limit),
                key, path(table, primary), output_roles)

    def selected_action(table, action):
        return action["mnemonic"] == "Rustc" and owner(table, action) == SELECTED_OWNER

    def named_inputs(table, action, names, optional, trees=frozenset()):
        artifacts = table["artifacts"]
        found = {}
        wanted = names | optional
        basenames = {name.rpartition("/")[2] for name in wanted}
        for artifact in input_artifact_ids(action, table["depSetOfFiles"], artifacts, debit,
                                  limit=MEMBERSHIP_LIMIT):
            debit("input", 1)
            fragment = table["pathFragments"][graph_id(artifacts[artifact]["pathFragmentId"])]
            if fragment["label"] not in basenames:
                continue
            name = path(table, artifact)
            if name in wanted:
                if name in found or flag(artifacts[artifact], "isTreeArtifact") != (name in trees):
                    if name in names:
                        raise ValueError("ambiguous or nonregular cache Rustc wrapper input")
                    found[name] = None
                else:
                    found[name] = artifact
        if not names <= found.keys():
            raise ValueError("cache Rustc wrapper operand is not a declared File")
        return found

    broad_actions = rows(broad, "actions")
    narrow_actions = rows(narrow, "actions")
    if not (0 < len(broad_actions) <= ACTION_LIMIT and 0 < len(narrow_actions) <= MAX_SELECTED):
        raise ValueError("cache Rustc action count limit")
    broad_tables, narrow_tables = tables(broad), tables(narrow)
    narrow_roles, wanted_anchors, narrow_outputs = [], set(), set()
    if include_path_roles:
        for action in narrow_actions:
            outputs = rows(action, "outputIds")
            if not 0 < len(outputs) <= MAX_ACTION_OUTPUTS:
                raise ValueError("cache Rustc narrow output count limit")
            debit("narrow_outputs", len(outputs))
            narrow_outputs.update(map(graph_id, outputs))
            argv = rows(action, "arguments")
            tool, operands, delimiter = _wrapper_operands(argv, path_limit)
            debit("logical_arguments", len(argv))
            try:
                paths = _path_roles(argv, delimiter, path_limit)
            except ValueError:
                paths = None
            else:
                wanted_anchors.add(paths[1][1])
            narrow_roles.append((tool, operands, delimiter, paths))
    candidates, producers, anchors, output_count = {}, {}, {}, 0
    selected_ordinals, repeated_outputs, logical_ordinal = {}, {}, 0
    for action in broad_actions:
        outputs = rows(action, "outputIds")
        if execution is not None:
            repeated = len(outputs) == 1 and graph_id(outputs[0]) in producers
            if repeated:
                artifact = graph_id(outputs[0])
                previous = repeated_outputs.get(artifact, producers[artifact])
                if (action["mnemonic"] != "Symlink" or graph_id(action["primaryOutputId"]) != artifact
                        or flag(broad_tables["artifacts"][artifact], "isTreeArtifact") or action != previous):
                    raise ValueError("unproved compact graph repeated Symlink")
                repeated_outputs[artifact] = previous
            else:
                if selected_action(broad_tables, action):
                    selected_ordinals[graph_id(action["primaryOutputId"])] = logical_ordinal
                logical_ordinal += 1
        output_count += len(outputs)
        if not outputs or output_count > OUTPUT_LIMIT:
            raise ValueError("cache Rustc broad output count limit")
        debit("declarations", 1 + len(outputs))
        for value in outputs:
            artifact = graph_id(value)
            if artifact in producers:
                # The release-edge collector admits certain repeated symlinks.
                # A wrapper input must have a unique ordinary producer instead.
                producers[artifact] = None
            else:
                producers[artifact] = action
            if wanted_anchors:
                debit("sysroot_output", 1)
                output = broad_tables["artifacts"][artifact]
                leaf = broad_tables["pathFragments"][graph_id(output["pathFragmentId"])]
                if leaf["label"] == SYSROOT_ANCHOR:
                    name = path(broad_tables, artifact)
                    if name in wanted_anchors:
                        anchors[name] = None if name in anchors else artifact
        if selected_action(broad_tables, action):
            key = identity(broad_tables, action)
            if key in candidates or len(candidates) >= MAX_SELECTED:
                raise ValueError("ambiguous broad cache Rustc action")
            candidates[key] = action

    def generated_input(artifact):
        action = producers.get(artifact)
        if (action is None or rows(action, "aspectDescriptorIds")
                or "unresolvedSymlinkTarget" in action
                or action["mnemonic"] in ("ExecutableSymlink", "Symlink", "UnresolvedSymlink", "SymlinkTree")):
            raise ValueError("cache Rustc input has no unique regular producer")
        return action

    def sole_output(artifact, family, reason):
        producer = producers.get(artifact)
        if (producer is None or producer["mnemonic"] != family
                or rows(producer, "outputIds") != [artifact]
                or graph_id(producer["primaryOutputId"]) != artifact
                or rows(producer, "aspectDescriptorIds") or "unresolvedSymlinkTarget" in producer
                or flag(broad_tables["artifacts"][artifact], "isTreeArtifact")):
            raise ValueError(reason)
        return producer

    observed = []
    path_refusal = None
    for number, action in enumerate(narrow_actions):
        if not selected_action(narrow_tables, action):
            raise ValueError("unexpected narrowed Bazel action")
        key = identity(narrow_tables, action)
        broad_action = candidates.pop(key, None)
        if broad_action is None:
            raise ValueError("cache Rustc action/configuration/outputs differ across captures")
        primary = graph_id(broad_action["primaryOutputId"])
        if producers.get(primary) is not broad_action:
            raise ValueError("cache Rustc primary lacks an exact broad producer")
        argv = rows(action, "arguments")
        if include_path_roles:
            tool, operands, delimiter, paths = narrow_roles[number]
        else:
            tool, operands, _ = _wrapper_operands(argv, path_limit)
        names = {name for _, name in operands}
        if tool in names:
            raise ValueError("cache Rustc tool cannot be a wrapper argument File")
        names.add(tool)
        optional = set()
        if include_path_roles and paths is not None:
            compiler = argv[delimiter + 1]
            if compiler in names or SOURCE_ROOT in names:
                paths = None
                path_refusal = path_refusal or "rustc_path_operand_overlap"
            else:
                optional = {compiler, SOURCE_ROOT}
        path_optional = optional.copy()
        env_operands = []
        if logical_rows is not None:
            for position in range(1, delimiter, 2):
                if argv[position] == "--env-file":
                    try:
                        name = _word(argv[position + 1], path_limit)
                    except ValueError:
                        continue
                    env_operands.append((position + 1, name))
            if len(env_operands) > env_remaining:
                env_operands = []
            optional.update(name for _, name in env_operands)
        directories = tree_operands(argv, delimiter, path_limit) if logical_rows is not None else []
        # Optional Directory classification cannot alter any established File
        # or source/tool role. Check exact tree type in both graph-local tables.
        directories = [row for row in directories if row[2] not in names and row[2] not in optional]
        if len(directories) > tree_remaining:
            directories = []
        trees = {name for _, _, name in directories}
        optional.update(trees)
        narrow_inputs = named_inputs(narrow_tables, action, names, optional, trees)
        inputs = named_inputs(broad_tables, broad_action, names, optional, trees)
        wrapper = generated_input(inputs[tool])
        if (wrapper["mnemonic"] != "Rustc" or owner(broad_tables, wrapper) != WRAPPER_OWNER
                or not configuration(broad_tables, wrapper)[1]
                or graph_id(wrapper["primaryOutputId"]) != inputs[tool]):
            raise ValueError("cache Rustc executable is not the configured process wrapper")
        for _, name in operands:
            generated_input(inputs[name])
        row = {
            "primary_artifact": primary,
            "configuration_checksum": key[0][0],
            "action_key": key[2],
            "wrapper_artifact": inputs[tool],
            "argv_sha256": _sha256(json.dumps(argv, ensure_ascii=False, separators=(",", ":")).encode()),
            # Keep ordered occurrences, including repeats. The Rust release-edge
            # decoder maps these graph-local IDs to exact producer/output slots.
            "arg_files": [[position, inputs[name]] for position, name in operands],
        }
        if include_path_roles and path_refusal is None:
            try:
                if paths is None:
                    raise ValueError("rustc_path_arguments")
                if any(inputs.get(name) is None or narrow_inputs.get(name) is None for name in path_optional):
                    raise ValueError("rustc_path_input_membership")
                source_position, (sysroot_position, anchor) = paths
                source_id = inputs[SOURCE_ROOT]
                if source_id in producers or narrow_inputs[SOURCE_ROOT] in narrow_outputs:
                    raise ValueError("rustc_path_generated_source")
                anchor_id = anchors.get(anchor)
                if anchor_id is None:
                    raise ValueError("rustc_path_donor")
                compiler_id = inputs[compiler]
                compiler_producer = sole_output(compiler_id, "ExecutableSymlink", "rustc_path_compiler")
                donor = sole_output(anchor_id, "FileWrite", "rustc_path_donor")
                if (flag(donor, "isExecutable")
                        or graph_id(donor["targetId"]) != graph_id(compiler_producer["targetId"])
                        or graph_id(donor["configurationId"]) != graph_id(compiler_producer["configurationId"])):
                    raise ValueError("rustc_path_donor_owner")
                owner(broad_tables, donor)
                configuration(broad_tables, donor)
                row["source_root"] = [source_position, source_id]
                row["sysroot_donor"] = [sysroot_position, anchor_id, compiler_id]
            except (ValueError, KeyError, TypeError) as error:
                reason = error.args[0] if error.args else None
                path_refusal = (reason if type(reason) is str and reason in PATH_REFUSALS
                                else "rustc_path_graph_shape")
        if execution is not None and execution.expected_ordinal == selected_ordinals[primary]:
            selected_paths = {}
            for artifact, (name, tree) in zip(rows(broad_action, "outputIds"), key[4], strict=True):
                artifact = graph_id(artifact)
                if tree or producers.get(artifact) is not broad_action:
                    raise ValueError("unproved compact selected regular output producer")
                selected_paths[name] = artifact
            basenames = {name.rsplit("/", 1)[-1] for name in selected_paths}
            for artifact in producers:
                debit("compact_output", 1)
                fragment = broad_tables["pathFragments"][graph_id(broad_tables["artifacts"][artifact]["pathFragmentId"])]
                if fragment["label"] in basenames:
                    name = path(broad_tables, artifact)
                    if name in selected_paths and artifact != selected_paths[name]:
                        raise ValueError("ambiguous compact physical output coordinate")
            execution.select(selected_ordinals[primary], key, tuple(selected_paths),
                             tuple(argv), primary, row["argv_sha256"])
        if logical_rows is not None:
            logical_remaining -= len(argv)
            if logical_remaining < 0 or path_refusal is not None:
                logical_rows = None
            else:
                try:
                    env_rows = []
                    for position, name in env_operands:
                        artifact = inputs.get(name)
                        if artifact is None or narrow_inputs.get(name) is None:
                            continue
                        try:
                            generated_input(artifact)
                        except ValueError:
                            continue
                        env_rows.append([position, artifact])
                    env_remaining -= len(env_rows)
                    directory_rows = []
                    for position, role, name in directories:
                        artifact = inputs.get(name)
                        if artifact is None or narrow_inputs.get(name) is None:
                            continue
                        try:
                            generated_input(artifact)
                        except ValueError:
                            continue
                        directory_rows.append([position, role, artifact])
                    tree_remaining -= len(directory_rows)
                    logical_rows.append(logical_word_row(argv, primary, path(broad_tables, primary), delimiter,
                                                         row["argv_sha256"], env_rows, directory_rows))
                except ValueError:
                    logical_rows = None
        if contributors is not None and len(narrow_actions) == 1 and logical_rows:
            try:
                from tools.v2_oracle import bootstrap_cache_rustc_contributors as carrier
                configured, _ = contributors
                raw = configured(key[0][0])
                primary_file, direct, union, dirs = carrier.read_capture(raw)
                all_files = set(dirs)
                for members in (direct, union):
                    for _, _, obj, meta, _ in members:
                        all_files.add(obj)
                        if meta is not None:
                            all_files.add(meta)
                wanted = {file[2] for file in all_files}
                basenames = {name.rpartition("/")[2] for name in wanted}
                broad_inputs = named_inputs(broad_tables, broad_action, set(), wanted)
                narrow_inputs = named_inputs(narrow_tables, action, set(), wanted)
                by_path = {}
                for artifact, producer in producers.items():
                    debit("contributor_output", 1)
                    fragment = broad_tables["pathFragments"][graph_id(broad_tables["artifacts"][artifact]["pathFragmentId"])]
                    if fragment["label"] not in basenames:
                        continue
                    name = path(broad_tables, artifact)
                    if name in wanted:
                        by_path[name] = None if name in by_path or producer is None else artifact
                def resolve(file, required):
                    name = file[2]
                    artifact = by_path.get(name)
                    if artifact is None or flag(broad_tables["artifacts"][artifact], "isTreeArtifact"):
                        raise ValueError("Rustc contributor producer path")
                    producer = generated_input(artifact)
                    config = configuration(broad_tables, producer)
                    if (owner(broad_tables, producer) != file[0]
                            or (required and (broad_inputs.get(name) != artifact or narrow_inputs.get(name) is None))):
                        raise ValueError("Rustc contributor producer/configuration/input join")
                    # Actual graph-local producer identity, never an object address.
                    return artifact, (config, graph_id(producer["targetId"]), tuple(rows(producer, "outputIds"))), producer["mnemonic"]
                # Match the configured Cquery primary to the exact selected broad
                # and narrow graph identity before authorizing any operand role.
                if primary_file[2] != path(broad_tables, primary):
                    raise ValueError("Rustc contributor primary")
                contributor_row = carrier.select(raw, argv, primary_file[2], resolve, debit, delimiter=delimiter)
                contributor_row.update({
                    "primary_artifact": primary, "argv_sha256": row["argv_sha256"],
                    "logical_sha256": logical_rows[-1]["logical_sha256"],
                    "configured_sha256": _sha256(raw), "configuration_checksum": key[0][0],
                })
            except (ValueError, KeyError, TypeError, RuntimeError, OSError, RecursionError, subprocess.TimeoutExpired) as error:
                from tools.v2_oracle_lib.bounded_process import DiskGrowthExceeded
                if isinstance(error, DiskGrowthExceeded):
                    raise
                contributor_row = None
        observed.append(row)
    if candidates:
        raise ValueError("cache Rustc narrow capture omitted a broad action")
    if path_refusal is not None:
        if on_path_refusal is None:
            raise ValueError(path_refusal)
        on_path_refusal(path_refusal)
        for row in observed:
            row.pop("source_root", None)
            row.pop("sysroot_donor", None)
    report = {
        "scope": "bazel_only", "version": 2 if include_path_roles and path_refusal is None else 1,
        "release_graph_sha256": release_sha256,
        "selected_aquery_sha256": _sha256(selected),
        "actions": sorted(observed, key=lambda row: row["primary_artifact"]),
    }
    if len(json.dumps(report, separators=(",", ":")).encode()) > REPORT_LIMIT:
        raise ValueError("cache Rustc wrapper report byte limit")
    if logical_words is not None:
        companion = (None if logical_rows is None or path_refusal is not None else {
            "version": 1, "scope": "bazel_only",
            "wrapper_sha256": _sha256(json.dumps(report, sort_keys=True, separators=(",", ":")).encode("ascii")),
            "actions": sorted(logical_rows, key=lambda row: row["primary_artifact"]),
        })
        if companion is not None and len(json.dumps(companion, sort_keys=True, separators=(",", ":")).encode("ascii")) > LOGICAL_REPORT_LIMIT:
            companion = None
        logical_words(companion)
    if contributors is not None:
        carrier = (None if contributor_row is None or companion is None else {
            "version": 1, "scope": "bazel_only",
            "wrapper_sha256": companion["wrapper_sha256"],
            "logical_words_sha256": _sha256(json.dumps(companion, sort_keys=True, separators=(",", ":")).encode("ascii")),
            "selected": contributor_row,
        })
        if carrier is not None and len(json.dumps(carrier, sort_keys=True, separators=(",", ":")).encode("ascii")) > 1 << 20:
            carrier = None
        contributors[1](carrier)
    return report


def capture(root, bazel_base, run_bazel, startup, common, release_graph, release_sha256, edge_tools,
            *, include_path_roles=False, observe_stage=None, on_path_refusal=None, execution=None, logical_words=None, contributors=None):
    """Call inside the held Stage 0 base after the release graph is captured."""
    if observe_stage is not None:
        observe_stage("scope")
    output_bases = [word for word in startup if word.startswith("--output_base=")]
    if (type(include_path_roles) is not bool or release_graph != root / "release-edges.json"
            or output_bases != [f"--output_base={bazel_base}"]
            or any(common.count(option) != 1 for option in edge_tools["EDGE_CONFIGURATION_FLAGS"])
            or edge_tools["MAX_EDGE_GRAPH_BYTES"] != CAPTURE_BYTES):
        raise ValueError("cache Rustc capture requires the exact Stage 0 graph scope")
    owner = SELECTED_OWNER.removeprefix("@@")
    expression = f'mnemonic("^Rustc$", filter("^(@@)?{re.escape(owner)}$", deps({edge_tools["TARGET"]})))'
    if observe_stage is not None:
        observe_stage("narrow_aquery")
    selected = run_bazel([
        *startup, "aquery", expression, "--output=jsonproto", "--consistent_labels",
        "--include_artifacts", "--include_commandline", *common,
    ], 210, limit=SELECTED_LIMIT)
    if observe_stage is not None:
        observe_stage("release_graph")
    broad = edge_tools["read_file"](release_graph, CAPTURE_BYTES)
    if observe_stage is not None:
        observe_stage("join")
    if contributors is not None:
        from tools.v2_oracle import bootstrap_cache_rustc_contributors as carrier
        from tools.v2_oracle.bootstrap_dep_info import configured_query
        formatter = edge_tools["write_new"](root / "bootstrap_cache_rustc_contributors.bzl", carrier.formatter_bytes(), 16 << 10)
        record = contributors
        def configured(checksum):
            return run_bazel([
                *startup, "cquery", configured_query((SELECTED_OWNER,), checksum),
                "--universe_scope=//app/slug_cli_v2:slug", "--noimplicit_deps", "--tool_deps",
                "--output=starlark", f"--starlark:file={formatter}", *common,
            ], 210, limit=carrier.MAX_WIRE)
        contributors = (configured, record)
    return decode_capture(broad, release_sha256, selected, include_path_roles=include_path_roles,
                          on_path_refusal=on_path_refusal, execution=execution, logical_words=logical_words,
                          contributors=contributors)
