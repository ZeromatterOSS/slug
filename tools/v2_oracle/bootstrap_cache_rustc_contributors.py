"""Bounded configured Rustc callback contributor capture for Stage 0.

The callable capture receives the existing held Bazel base, selected raw argv,
and the graph decoder's exact producer/input join functions. It records only
observable member bodies and refuses ambiguous callback derivations.
"""

import json
import re

from tools.v2_oracle import bootstrap_rustc_dirname as dirname

OWNER = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2"
MAX_ROWS = 4096
MAX_WIRE = 1 << 20
MAX_FIELD = 4096
NAME = re.compile(r"[A-Za-z0-9_]+\Z")
PREFIX = "--extern="
DIR_PREFIX = "-Ldependency="


def formatter_bytes():
    # The reviewed original owns canonical Label and regular generated File
    # extraction. Keep its independent bootstrap selector and pin unchanged.
    original = dirname.formatter_bytes()
    prefix, marker, _ = original.partition(b"def format(target):\n")
    expected = b'_TARGET = "@@//app/slug_cli_v2:slug"'
    if not marker or prefix.count(expected) != 1:
        raise ValueError("Rustc contributor formatter preimage")
    return prefix.replace(expected, ('_TARGET = "' + OWNER + '"').encode()) + b'''
def _checked_file(file, primary, files):
    row = _file_row(file)
    path = row[2]
    previous = files.get(path)
    if path == primary[2] or (previous != None and previous != file):
        fail("ambiguous Rustc contributor output path")
    files[path] = file
    return row

def _extern_member(member, primary, files):
    alias = hasattr(member, "dep")
    crate = member.dep if alias else member
    name = member.name
    _ascii_coordinate(name, ("_",))
    metadata = getattr(crate, "metadata", None)
    pipelines = getattr(crate, "metadata_supports_pipelining", None)
    if metadata != None and type(pipelines) != "bool":
        fail("Rustc contributor metadata type")
    output = _checked_file(crate.output, primary, files)
    meta = _checked_file(metadata, primary, files) if metadata != None else None
    return [alias, name, output, meta, pipelines == True]

def format(target):
    if _canonical_label(target.label) != _TARGET:
        fail("Rustc contributor projection requires the selected cache target")
    available = providers(target)
    if available == None or _PROVIDER + "CrateInfo" not in available or _PROVIDER + "DepInfo" not in available:
        fail("Rustc contributor projection requires the pinned providers")
    primary = _file_row(available[_PROVIDER + "CrateInfo"].output)
    if primary[0] != _TARGET:
        fail("Rustc contributor owner mismatch")
    dep = available[_PROVIDER + "DepInfo"]
    direct, transitive = dep.direct_crates, dep.transitive_crates
    if type(direct) != "depset" or type(transitive) != "depset":
        fail("Rustc contributor depset shape")
    direct = direct.to_list()
    union = depset(transitive = [dep.direct_crates, transitive]).to_list()
    transitive = transitive.to_list()
    if not direct or not union or not transitive or len(direct) + len(union) + len(transitive) > _MAX_ROWS:
        fail("Rustc contributor rows exceed their bound")
    prefix = '{"version":1,"target":"' + _TARGET + '","primary":' + json.encode(primary)
    size = len(prefix) + 2
    sections = []
    files = {}
    for field, members, extern in [("direct", direct, True), ("union", union, True), ("dirnames", transitive, False)]:
        opening = ',"' + field + '":['
        size += len(opening) + 1
        rows = []
        for member in members:
            encoded = json.encode(_extern_member(member, primary, files) if extern else _checked_file(member.output, primary, files))
            size += len(encoded) + (1 if rows else 0)
            if size > _MAX_RECEIPT_BYTES:
                fail("Rustc contributor wire bound")
            rows.append(encoded)
        sections.append(opening + ",".join(rows) + "]")
    return prefix + "".join(sections) + "}"
'''


def _text(value):
    if type(value) is not str or not 0 < len(value) <= MAX_FIELD or not value.isascii():
        raise ValueError("Rustc contributor coordinate")
    if any(c in value for c in "\0\r\n"):
        raise ValueError("Rustc contributor coordinate")
    return value


def file_row(value):
    if type(value) is not list or len(value) != 4:
        raise ValueError("Rustc contributor File shape")
    owner, root, path, parent = map(_text, value)
    if (not re.fullmatch(r"@@[A-Za-z0-9_.+\-]*//[A-Za-z0-9_.+/\-]*:[A-Za-z0-9_.+/\-]+", owner)
            or not re.fullmatch(r"bazel-out/[A-Za-z0-9_.+\-]+/bin", root)
            or not re.fullmatch(r"[A-Za-z0-9_.+/\-]+", path)
            or any(p in ("", ".", "..") for p in path.split("/"))
            or not path.startswith(root + "/") or parent != path.rpartition("/")[0]):
        raise ValueError("Rustc contributor File coordinate")
    return owner, root, path, parent


def read_capture(data):
    def unique(pairs):
        row = dict(pairs)
        if len(row) != len(pairs):
            raise ValueError("duplicate Rustc contributor field")
        return row
    if type(data) is not bytes or not 0 < len(data) <= MAX_WIRE:
        raise ValueError("Rustc contributor wire bound")
    row = json.loads(data, object_pairs_hook=unique)
    if (type(row) is not dict or set(row) != {"version", "target", "primary", "direct", "union", "dirnames"}
            or type(row["version"]) is not int or row["version"] != 1 or row["target"] != OWNER):
        raise ValueError("Rustc contributor capture schema")
    if any(type(row[k]) is not list or not row[k] for k in ("direct", "union", "dirnames")):
        raise ValueError("Rustc contributor collection shape")
    if sum(len(row[k]) for k in ("direct", "union", "dirnames")) > MAX_ROWS:
        raise ValueError("Rustc contributor row bound")
    primary = file_row(row["primary"])
    if primary[0] != OWNER:
        raise ValueError("Rustc contributor owner")
    files = {}
    def checked(file):
        row = file_row(file)
        if row[2] == primary[2] or files.setdefault(row[2], row) != row:
            raise ValueError("ambiguous Rustc contributor File coordinate")
        return row
    def members(values):
        for member in values:
            if type(member) is not list or len(member) != 5:
                raise ValueError("Rustc contributor member")
            alias, name, output, metadata, pipelines = member
            if type(alias) is not bool or type(pipelines) is not bool or not NAME.fullmatch(_text(name)):
                raise ValueError("Rustc contributor member")
            yield alias, name, checked(output), None if metadata is None else checked(metadata), pipelines
    return (primary, tuple(members(row["direct"])), tuple(members(row["union"])),
            tuple(map(checked, row["dirnames"])))


def verify_crate_inputs(configured_raw, contributors_raw, *, outputs, fixture, pairing):
    """Join paired Rustc search inputs to the ordered DepInfo output projection.

    The caller has already checked the configured capture, direct alias
    consumer and action pairing. The paired graph supplies the artifact IDs.
    Each directory can produce one word for several distinct crate outputs.
    """
    from tools.v2_oracle import bootstrap_cache_rustc_graph as graph

    wrapper = fixture["rustc_wrapper"]
    proof = pairing["cache_rustc_contributor_groups"]
    words = pairing.get("cache_rustc_logical_words")
    logical = wrapper.get("logical_words")
    carrier = graph._json(contributors_raw, MAX_WIRE)
    selected = carrier.get("selected")
    if (type(selected) is not dict or type(words) is not dict or type(logical) is not dict
            or graph._sha256(contributors_raw) != proof["sha256"]
            or type(carrier.get("version")) is not int or carrier["version"] != 1
            or carrier.get("scope") != "bazel_only"
            or carrier.get("wrapper_sha256") != wrapper.get("sha256")
            or carrier.get("logical_words_sha256") != logical.get("sha256")
            or not all(isinstance(carrier.get(key), str) and graph.SHA256.fullmatch(carrier[key])
                       for key in ("wrapper_sha256", "logical_words_sha256"))
            or words.get("matched") is not True or words.get("sidecar_sha256") != logical["sha256"]
            or any(type(words.get(key)) is not int or words[key] != proof[key]
                   for key in ("bazel_action", "slug_action"))
            or graph.graph_id(selected.get("primary_artifact")) != graph.graph_id(words.get("bazel_primary"))
            or selected.get("configuration_checksum") != fixture["dep_info_observable"]["configuration"]):
        raise ValueError("Rustc crate inputs differ from the selected action")

    _, _, _, directories = read_capture(configured_raw)
    ids = selected.get("dirnames")
    counts = proof.get("members")
    if (selected.get("configured_sha256") != graph._sha256(configured_raw)
            or type(ids) is not list or len(ids) != len(outputs) or len(ids) != len(directories)
            or type(counts) is not list or len(counts) != 2
            or type(counts[1]) is not int or counts[1] != len(ids)):
        raise ValueError("Rustc crate input capture or count differs")
    groups = {}
    artifacts = set()
    for output, file, row in zip(outputs, directories, ids, strict=True):
        group = groups.setdefault(file[3], len(groups))
        if (output != (*file[:3], False, False, False)
                or type(row) is not list or len(row) != 2
                or graph.graph_id(row[0]) in artifacts or type(row[1]) is not int or row[1] != group):
            raise ValueError("Rustc crate input coordinate or group differs")
        artifacts.add(row[0])

    ranges = proof.get("ranges")
    if (type(ranges) is not list or len(ranges) != 2
            or any(type(lane) is not list or len(lane) != 2
                   or type(lane[1]) is not list or len(lane[1]) != 2
                   or any(type(n) is not int or not 0 < n <= graph.MAX_ARGV for n in lane[1])
                   or lane[1][1] - lane[1][0] != len(groups) for lane in ranges)
            or ranges[0][1] != selected.get("dirname_range")
            or any(type(n) is not int for n in selected["dirname_range"])):
        raise ValueError("Rustc crate search word ranges differ")


def select(data, argv, primary_path, resolve, debit, *, delimiter):
    """Resolve rows with the raw graph owner. `resolve(File, input)` returns
    exact `(artifact_id, producer_id, family)` or raises ValueError. Both the
    raw selected input closures must agree for input=True. No path-only join.
    The observed raw word runs are contiguous and preserve encounter order.
    """
    primary, direct, union, directories = read_capture(data)
    if primary[2] != primary_path:
        raise ValueError("Rustc contributor selected primary")
    if not 0 < len(argv) <= 4096 or type(delimiter) is not int or not 0 <= delimiter < len(argv) or argv[delimiter] != "--":
        raise ValueError("Rustc contributor argv bound")
    actual = [[(n, word) for n, word in enumerate(argv) if word.startswith(prefix)]
              for prefix in (PREFIX, DIR_PREFIX)]
    for words in actual:
        if not words or words[0][0] <= delimiter + 1 or any(n != words[0][0] + i for i, (n, _) in enumerate(words)):
            raise ValueError("Rustc contributor argv order")
    if actual[0][-1][0] + 1 != actual[1][0][0]:
        raise ValueError("Rustc contributor argv adjacency")

    def grouped(rows, words):
        # Python dict preserves first insertion order. Every row retains its
        # exact group ordinal, including repeated equal callback words.
        groups = {}
        result = []
        for row, word in zip(rows, words, strict=True):
            debit("contributor", 1 + len(word))
            group = groups.setdefault(word, len(groups))
            result.append((*row, group))
        return tuple(result), tuple(groups)

    # Derive all semantically possible pinned callback branches from the
    # configured provider fields; a raw run must select an unambiguous ordered
    # body. If direct and union (or object and metadata) produce the same words
    # but differ in any underlying contributor, leave the role open.
    matches = set()
    dirs, words = [], []
    for file in directories:
        artifact, _, family = resolve(file, True)
        if family != "Rustc":
            raise ValueError("Rustc dirname producer")
        dirs.append((artifact,))
        words.append(DIR_PREFIX + file[3])
    dirs, directory_words = grouped(dirs, words)
    if directory_words != tuple(word for _, word in actual[1]):
        raise ValueError("Rustc dirname raw words")
    for candidates in (direct, union):
        for metadata_branch in (False, True):
            words = []
            chosen = []
            for alias, name, output, metadata, pipelines in candidates:
                selected = metadata if metadata_branch and metadata is not None and pipelines else output
                chosen.append((alias, name, output, selected))
                words.append(PREFIX + name + "=" + selected[2])
                debit("contributor_candidate", 1 + len(words[-1]))
            if tuple(dict.fromkeys(words)) != tuple(word for _, word in actual[0]):
                continue
            rows = []
            for alias, name, output, selected in chosen:
                object_id, object_owner, object_family = resolve(output, selected == output)
                selected_id, selected_owner, selected_family = resolve(selected, True)
                if object_family != "Rustc" or output[0:2] != selected[0:2]:
                    raise ValueError("Rustc extern object owner")
                if selected == output and object_id == selected_id:
                    role = 0
                elif object_id != selected_id and object_owner == selected_owner and selected_family == "Rustc":
                    role = 1
                elif object_id != selected_id and object_owner != selected_owner and selected_family == "RustcMetadata":
                    role = 2
                else:
                    raise ValueError("Rustc extern metadata role")
                rows.append((alias, name, object_id, selected_id, role))
            grouped_rows, _ = grouped(rows, words)
            matches.add(grouped_rows)
    if len(matches) != 1:
        raise ValueError("Rustc extern raw words ambiguous or unavailable")
    return {
        "extern_range": [actual[0][0][0], actual[0][-1][0] + 1],
        "dirname_range": [actual[1][0][0], actual[1][-1][0] + 1],
        "extern": [list(row) for row in matches.pop()],
        "dirnames": [list(row) for row in dirs],
    }
