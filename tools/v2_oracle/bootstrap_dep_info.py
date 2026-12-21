"""Bounded Stage 10.3 DepInfo transport and protected comparison verifier."""

import hashlib
import json
from pathlib import Path
import re

from tools.v2_oracle.bootstrap_profile import pinned
from tools.v2_oracle.release_cquery_topology import MAX_CONFIGURATIONS


FORMATTER = Path(__file__).with_name("bootstrap_dep_info.bzl")
FORMATTER_BYTES = 7901
FORMATTER_SHA256 = "df10f1034b6108a2d4d7f5c67a4630edaeddcc50a5bb07bbfa9abea9d39ef5aa"
SECTION = "slug-dep-info-observable-v1"
BUILD_INFO_SECTION = "slug-dep-info-observable-build-infos-v2"
BUILD_INFO_FRAGMENT = Path(__file__).with_name("bootstrap_dep_info_build_infos.bzl")
BUILD_INFO_FORMATTER_BYTES = 12073
BUILD_INFO_FORMATTER_SHA256 = "0614149f4cd3273bc05599643c9e0b21147c4b327f025eded9d7104400ab40e0"
BUILD_INFO_FRAGMENT_BYTES = 4077
BUILD_INFO_FRAGMENT_SHA256 = "f7e6dbd609330b19ee600a284b6c20123a6f4eeff9a4a78816f6cdebc9705b6c"
DIRECT_VARIANT_SECTION = "slug-dep-info-observable-crate-closure-v5"
DIRECT_VARIANT_OWNER = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2"
DIRECT_VARIANT_FORMATTER_BYTES = 52957
DIRECT_VARIANT_FORMATTER_SHA256 = "671de4d009800e092102e2136604bac41f676f3baf4f907cc40fe56ff9a558c3"
DIRECT_VARIANT_FRAGMENT = Path(__file__).with_name("bootstrap_dep_info_direct_variants.bzl")
DIRECT_VARIANT_FRAGMENT_BYTES = 8703
DIRECT_VARIANT_FRAGMENT_SHA256 = "16b40086515ea5c5f91af601cd0beb06e936acebe82b19ef4135de995d9c0eaa"
DIRECT_VARIANT_BUILD_BYTES = 1111
DIRECT_VARIANT_BUILD_SHA256 = "6a0a6c24491096477855208582fa97371c62d1d18cd8136fbdcc67dfefeb5cd2"
CRATE_SOURCE_SECTION = "slug-dep-info-crate-sources-v1"
CRATE_SOURCE_SIDECAR = "bazel-crate-sources.json"
CRATE_SOURCE_FORMATTER_BYTES = 54828
CRATE_SOURCE_FORMATTER_SHA256 = "70a748b0cecaa843bd0e87dc5019ab5f2083450135cd4b053aa907a49c19c61d"
MAX_CRATE_SOURCE_WIRE = 256 << 10
BUILD_INFO_FIELDS = ("compile_data", "dep_env", "flags", "link_search_paths", "linker_flags", "out_dir", "rustc_env")
MAX_BUILD_INFO_ROWS = 128
PROVIDER = "@@rules_rust+//rust/private:providers.bzl%DepInfo"
FIELDS = (
    "dep_env", "direct_crates", "link_search_path_files", "transitive_build_infos",
    "transitive_crate_outputs", "transitive_crates", "transitive_data",
    "transitive_metadata_outputs", "transitive_noncrates", "transitive_proc_macro_data",
)
NESTED = frozenset(("direct_crates", "transitive_build_infos", "transitive_crates", "transitive_noncrates"))
ORDERS = frozenset(("default", "postorder", "preorder", "topological"))
MAX_WIRE = 1 << 20
MAX_LABELS = 128
MAX_FIXTURE = 16 << 10
MAX_REPORT = 4096
MAX_CHILD_OUTPUT = 512 << 10
MARKER = b"SLUG_CQUERY_DEP_INFO_OBSERVABLE "
SIDECAR = "bazel-dep-info-observable.jsonl"
MAX_FILE_MEMBERS = 4096
MAX_COORDINATE = 4096
BAZEL_CONFIGURATION = re.compile(r"[0-9a-f]{64}")
SLUG_CONFIGURATION = re.compile(r"slugcfg-v2:[0-9a-f]{64}")
SHA256 = BAZEL_CONFIGURATION
COMPONENT = re.compile(r"[A-Za-z0-9_+.-]+")


def _crate_kinds(root):
    """Admit generated producers only in the reviewed offline bootstrap.

    MODULE pins rules_rust 0.73 and the unmodified crate extension. The
    bootstrap inventory authenticates its archive and cargo-bazel binary.
    Restrict traversal to declared registry targets, excluding local, Git
    and build-script rules. An owner string never certifies a member.
    """
    pinned(root / "MODULE.bazel", 2780, "144c59f5f145825c4c91f0d20df19fca8abf525175974a0a1f760bacbb8ccfdd")
    pinned(root / "MODULE.bazel.lock", 58371, "bcdda78dd82aab5fd7ab1796985a78322b50178dceed7669c1b20173c2634302")
    lock = pinned(root / "Cargo.Bazel.lock", 800242, "b5283ccdc92dd10bfd778d3fb65495ebbaf123cc60238dc94b5898276eb6b570")
    kinds = {"Library": "rlib", "ProcMacro": "proc-macro"}
    owners = {}
    for crate in json.loads(lock)["crates"].values():
        if "Http" not in (crate.get("repository") or {}):
            continue
        repo = f"@@rules_rust++crate+slug_crates__{crate['name']}-{crate['version']}"
        for target in crate["targets"]:
            for kind, data in target.items():
                if kind in kinds:
                    owner = f"{repo}//:{data['crate_name']}"
                    if owner in owners:
                        raise ValueError("ambiguous generated CrateInfo producer")
                    owners[owner] = kinds[kind]
    return owners


def formatter_bytes(*, build_infos=False, direct_variants=False):
    if direct_variants and not build_infos:
        raise ValueError("DepInfo direct-variant schema")
    raw = pinned(FORMATTER, FORMATTER_BYTES, FORMATTER_SHA256)
    if not build_infos:
        return raw
    fragment = pinned(BUILD_INFO_FRAGMENT, BUILD_INFO_FRAGMENT_BYTES, BUILD_INFO_FRAGMENT_SHA256)
    replacements = (
        (b'_SECTION = "slug-dep-info-observable-v1"', b'_SECTION = "slug-dep-info-observable-build-infos-v2"'),
        (b"def _field(name, provider, budget, file_budget):", b"def _simple_field(name, provider, budget, file_budget, build = False):"),
        (b'if name == "dep_env":', b'if name == "dep_env" or (build and name != "compile_data"):'),
        (b"file_budget[0] -= 1  # dep_env is the first field and projects at most one File.",
         b'if file_budget[0] == 0:\n            return _open("wire_limit")\n        file_budget[0] -= 1'),
        (b"def format(target):", fragment + b"\n\ndef format(target):"),
        (b"_field(name, provider, left - len(head) - 2, file_budget)",
         b"_field(name, provider, left - len(head) - 2, file_budget, available)"),
    )
    for before, after in replacements:
        if raw.count(before) != 1:
            raise ValueError("nested BuildInfo formatter preimage")
        raw = raw.replace(before, after)
    if len(raw) != BUILD_INFO_FORMATTER_BYTES or hashlib.sha256(raw).hexdigest() != BUILD_INFO_FORMATTER_SHA256:
        raise ValueError("nested BuildInfo generated formatter differs")
    if not direct_variants:
        return raw
    build = FORMATTER.parents[2] / "app/slug_reapi_cache_v2/BUILD.bazel"
    pinned(build, DIRECT_VARIANT_BUILD_BYTES, DIRECT_VARIANT_BUILD_SHA256)
    fragment = pinned(DIRECT_VARIANT_FRAGMENT, DIRECT_VARIANT_FRAGMENT_BYTES, DIRECT_VARIANT_FRAGMENT_SHA256)
    owners = json.dumps(_crate_kinds(FORMATTER.parents[2]), sort_keys=True, separators=(",", ":")).encode("ascii")
    fragment = fragment.replace(b"_CRATE_KINDS = {}", b"_CRATE_KINDS = " + owners)
    start = raw.index(b"def _build_info_witnesses(")
    stop = raw.index(b"def _build_info_members(", start)
    dispatch = raw.index(b"def _field(", stop)
    formatter = raw.index(b"def format(target):", dispatch)
    replacements = (
        (b'_SECTION = "slug-dep-info-observable-build-infos-v2"', f'_SECTION = "{DIRECT_VARIANT_SECTION}"'.encode("ascii")),
        # Share one independently discovered closure and nominal probe budget
        # across all three provider fields. Keep the v2 body encoder intact.
        (raw[start:stop], b""),
        (raw[dispatch:formatter], fragment + b"\n"),
        (b"def _build_info_members(value, members, available, dep, budget, file_budget):",
         b"def _build_info_members(value, members, closure, budget, file_budget):"),
        (b"    witnesses = _build_info_witnesses(available, dep)\n    probes = _MAX_NOMINAL_PROBES",
         b"    witnesses = closure.builds\n    probes = closure.probes"),
        (b"if probes == 0:", b"if probes[0] == 0:"),
        (b"probes -= 1", b"probes[0] -= 1"),
        (b"file_budget, build = False):", b"file_budget, build = False, outputs = None):"),
        (b"    return encoded\n",
         b'    if outputs != None and count <= _MAX_BUILD_INFO_ROWS and order == "default" and value == depset(transitive = [value]):\n'
         b'        outputs.extend(members)\n    return encoded\n'),
        (b"    file_budget = [_MAX_ROWS]", b"    file_budget = [_MAX_ROWS]\n    closure = _closure(available)"),
        (b"left - len(head) - 2, file_budget, available)", b"left - len(head) - 2, file_budget, closure)"),
        (b'    available = providers(target)\n    if available == None or _PROVIDER not in available:', b'    available = providers(target)\n    if label != "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2" or available == None:\n        fail("DepInfo direct-variant producer scope")\n    crate = available.get(_CRATE_PROVIDER)\n    if crate == None or _canonical_label(getattr(crate, "owner", None)) != label:\n        fail("DepInfo direct-variant owner differs")\n    if available == None or _PROVIDER not in available:'),
    )
    for before, after in replacements:
        if raw.count(before) != 1:
            raise ValueError("DepInfo direct-variant formatter preimage")
        raw = raw.replace(before, after)
    if len(raw) != DIRECT_VARIANT_FORMATTER_BYTES or hashlib.sha256(raw).hexdigest() != DIRECT_VARIANT_FORMATTER_SHA256:
        raise ValueError("DepInfo direct-variant formatter differs")
    return raw


def crate_source_formatter_bytes():
    """Use the same pinned provider walk and the observed CrateInfo schema."""
    from tools.v2_oracle import bootstrap_crate_info as crate

    fragment = pinned(Path(__file__).with_name("bootstrap_dep_info_crate_sources.bzl"), 2914,
                      "4add432eda780dc127a1672c37afdd0cbf0f0103464c9d13d14c683dbedce10f")
    helpers = formatter_bytes(build_infos=True, direct_variants=True).split(b"def format(target):")[0]
    present = json.dumps([key for key in crate.FIELDS if key != "std_dylib"]).encode("ascii")
    source = helpers + b"_PRESENT = " + present + b"\n" + fragment
    if len(source) != CRATE_SOURCE_FORMATTER_BYTES or hashlib.sha256(source).hexdigest() != CRATE_SOURCE_FORMATTER_SHA256:
        raise ValueError("DepInfo crate source formatter differs")
    return source


def _path(value, *, empty=False):
    return (isinstance(value, str) and len(value) <= MAX_COORDINATE
            and ((empty and not value) or all(
                part not in (".", "..") and COMPONENT.fullmatch(part)
                for part in value.split("/")
            )))


def _label(value):
    if not isinstance(value, str) or len(value) > MAX_COORDINATE or not value.startswith("@@"):
        return False
    repository, slash, remainder = value[2:].partition("//")
    package, colon, name = remainder.partition(":")
    return (slash == "//" and colon == ":" and
            (not repository or COMPONENT.fullmatch(repository)) and
            _path(package, empty=True) and _path(name))


def _selected(labels):
    labels = tuple(labels)
    if (not 0 < len(labels) <= MAX_LABELS or not all(_label(label) for label in labels)
            or len(set(labels)) != len(labels)):
        raise ValueError("invalid selected configured DepInfo labels")
    return labels


def configured_query(labels, checksum):
    """Select one full Bazel configuration from the caller's paired catalog."""
    if not isinstance(checksum, str) or not BAZEL_CONFIGURATION.fullmatch(checksum):
        raise ValueError("invalid full Bazel DepInfo configuration")
    labels = _selected(labels)
    expression = "config(set(" + " ".join(json.dumps(label) for label in labels) + "), " + json.dumps(checksum) + ")"
    if len(expression) > MAX_WIRE:
        raise ValueError("configured DepInfo selector exceeds its bound")
    return expression


def _file(value):
    if not isinstance(value, list) or len(value) != 6:
        raise ValueError("invalid typed DepInfo File")
    owner, root, path, source, directory, symlink = value
    if (not _label(owner) or any(type(flag) is not bool for flag in (source, directory, symlink))
            or not _path(root, empty=source) or not _path(path)
            or root and not path.startswith(root + "/")):
        raise ValueError("invalid DepInfo File coordinate")
    return tuple(value)


def _field(name, body, *, build_infos=False, direct_variants=False):
    if not isinstance(body, list) or not body:
        raise ValueError("invalid DepInfo field evidence")
    tag = body[0]
    if tag == "crate_members" and direct_variants and name == "transitive_crates" and len(body) == 3:
        _, order, members = body
        if order != "default" or type(members) is not list or not 1 <= len(members) <= MAX_BUILD_INFO_ROWS:
            raise ValueError("invalid transitive crate depset")
        for row in members:
            if (type(row) is not list or len(row) != 2 or type(row[0]) is not str
                    or not 1 <= len(row[0]) <= MAX_COORDINATE or not re.fullmatch(r"[A-Za-z0-9_]+", row[0])
                    or row[1] not in ("rlib", "proc-macro")):
                raise ValueError("invalid transitive crate member")
        return ("crate_members", order, tuple(map(tuple, members)))
    if tag == "direct_aliases" and direct_variants and name == "direct_crates" and len(body) == 3:
        _, order, members = body
        if order != "default" or type(members) is not list or not 1 <= len(members) <= MAX_BUILD_INFO_ROWS:
            raise ValueError("invalid direct alias depset")
        rows = []
        for row in members:
            if type(row) is not list or len(row) != 5:
                raise ValueError("invalid direct alias row")
            alias, owner, output, metadata, pipelining = row
            if (not isinstance(alias, str) or not 0 < len(alias) <= MAX_COORDINATE
                    or COMPONENT.fullmatch(alias) is None or not _label(owner) or type(pipelining) is not bool):
                raise ValueError("invalid direct alias fields")
            output = _file(output)
            metadata = _file(metadata) if metadata is not None else None
            if any(file[3] or file[4] or file[5] or file[0] != owner
                   for file in (output, metadata) if file is not None):
                raise ValueError("direct alias generated File role")
            rows.append((alias, owner, output, metadata, pipelining))
        return ("direct_aliases", order, tuple(rows))
    if tag == "build_infos" and build_infos and name == "transitive_build_infos" and len(body) == 3:
        _, order, members = body
        if (type(order) is not str or order != "default" or type(members) is not list
                or not 1 <= len(members) <= MAX_BUILD_INFO_ROWS):
            raise ValueError("invalid nested BuildInfo depset")
        rows = []
        for member in members:
            if (type(member) is not list or len(member) != 2 or type(member[0]) is not bool
                    or type(member[1]) is not list or len(member[1]) != len(BUILD_INFO_FIELDS)):
                raise ValueError("invalid nested BuildInfo member")
            fields = tuple(_field("compile_data" if index == 0 else "dep_env", field)
                           for index, field in enumerate(member[1]))
            rows.append((member[0], fields))
        return ("build_infos", order, tuple(rows))
    if tag == "none" and name == "dep_env" and len(body) == 1:
        return ("none",)
    if tag == "file" and name == "dep_env" and len(body) == 2:
        return ("file", _file(body[1]))
    if tag == "depset" and name != "dep_env" and len(body) == 3:
        _, order, members = body
        if (not isinstance(order, str) or order not in ORDERS
                or not isinstance(members, list) or len(members) > MAX_FILE_MEMBERS
                or name in NESTED and members):
            raise ValueError("invalid observed DepInfo depset")
        return ("depset", order, tuple(_file(member) for member in members))
    if tag == "open" and len(body) == 4:
        _, reason, count, first = body
        if (reason == "nested_identity_unavailable" and name in NESTED and
                type(count) is int and 0 < count <= MAX_FILE_MEMBERS and type(first) is int and first == 0):
            return ("open", reason, count, first)
        if (reason == "unsupported_file" and name not in NESTED and name != "dep_env" and
                type(count) is int and 0 < count <= MAX_FILE_MEMBERS and type(first) is int and 0 <= first < count):
            return ("open", reason, count, first)
        if count is None and first is None and (
                reason in ("field_absent", "wire_limit")
                or reason == "unsupported_file" and name == "dep_env"
                or reason in ("expected_depset", "member_limit", "depset_order_unavailable") and name != "dep_env"):
            return ("open", reason, count, first)
    raise ValueError("invalid DepInfo field disposition")


def _file_coordinates(evidence):
    if evidence[0] == "file":
        yield evidence[1]
    elif evidence[0] == "depset":
        yield from evidence[2]
    elif evidence[0] == "direct_aliases":
        for _, _, output, metadata, _ in evidence[2]:
            yield output
            if metadata is not None:
                yield metadata
    elif evidence[0] == "build_infos":
        for _, fields in evidence[2]:
            for field in fields:
                yield from _file_coordinates(field)


def file_coordinates(rows):
    for complete, fields in rows.values():
        if complete:
            for evidence in fields.values():
                yield from _file_coordinates(evidence)


def decode_capture(raw, labels, configuration, *, build_infos=False, direct_variants=False):
    """Bind a supervised command's bytes to its exact selected configuration.

    The caller supplies the established label catalog for the selected nodes.
    This decoder cannot establish that a query actually used that selection.
    """
    expected = set(_selected(labels))
    if direct_variants and (not build_infos or expected != {DIRECT_VARIANT_OWNER}):
        raise ValueError("DepInfo direct-variant producer scope")
    expected_section = DIRECT_VARIANT_SECTION if direct_variants else BUILD_INFO_SECTION if build_infos else SECTION
    if not isinstance(configuration, str) or not BAZEL_CONFIGURATION.fullmatch(configuration):
        raise ValueError("invalid configured DepInfo capture identity")
    if type(raw) is not bytes or not 0 < len(raw) <= MAX_WIRE or not raw.endswith(b"\n"):
        raise ValueError("configured DepInfo capture exceeds its bound")
    try:
        lines = raw.decode("ascii").splitlines()
    except UnicodeError as error:
        raise ValueError("DepInfo capture is not ASCII") from error
    if len(lines) != len(expected):
        raise ValueError("configured DepInfo capture row count differs")
    rows, file_rows, build_rows = {}, 0, 0
    for line in lines:
        try:
            row = json.loads(line)
        except (ValueError, RecursionError) as error:
            raise ValueError("invalid DepInfo capture JSON") from error
        if not isinstance(row, list) or len(row) != 5:
            raise ValueError("invalid DepInfo capture row")
        section, label, provider, complete, fields = row
        if (section != expected_section or not _label(label) or label not in expected or label in rows
                or type(complete) is not bool or not isinstance(fields, list)):
            raise ValueError("DepInfo capture differs from selected configured nodes")
        if provider is None and not complete and not fields:
            rows[label] = (False, None)
            continue
        if provider != PROVIDER or len(fields) != len(FIELDS):
            raise ValueError("invalid DepInfo provider or schema")
        normalized = {}
        for name, field in zip(FIELDS, fields):
            if not isinstance(field, list) or len(field) != 2 or field[0] != name:
                raise ValueError("DepInfo field order differs")
            evidence = _field(name, field[1], build_infos=build_infos, direct_variants=direct_variants)
            if complete and evidence[:2] == ("open", "field_absent"):
                raise ValueError("DepInfo complete schema has a missing field")
            if evidence[0] == "crate_members":
                outputs = normalized["transitive_crate_outputs"]
                if (outputs[:2] != ("depset", "default") or len(outputs[2]) != len(evidence[2])
                        or any(any(file[3:]) for file in outputs[2])
                        or len({file[2] for file in outputs[2]}) != len(outputs[2])):
                    raise ValueError("transitive crates require distinct ordered generated outputs")
            file_rows += sum(1 for _ in _file_coordinates(evidence))
            if evidence[0] == "build_infos":
                build_rows += len(evidence[2])
            if file_rows > MAX_FILE_MEMBERS or build_rows > MAX_FILE_MEMBERS:
                raise ValueError("DepInfo configured File coordinate limit")
            normalized[name] = evidence
        rows[label] = (complete, normalized)
    return configuration, rows


def _crate_source_count(raw, rows, capture_bytes):
    """Check source positions against the already joined v5 generated Files."""
    if (type(raw) is not bytes or not 0 < len(raw) <= MAX_CRATE_SOURCE_WIRE
            or len(raw) + capture_bytes > MAX_WIRE or not raw.endswith(b"\n")
            or raw.count(b"\n") != 1 or b"\r" in raw):
        raise ValueError("DepInfo crate source capture exceeds its wire bound")
    try:
        sources = json.loads(raw.decode("ascii"))
    except (ValueError, RecursionError) as error:
        raise ValueError("invalid DepInfo crate source JSON") from error
    complete, fields = rows[DIRECT_VARIANT_OWNER]
    if (not complete or fields["transitive_crates"][0] != "crate_members"
            or type(sources) is not list or len(sources) != len(fields["transitive_crates"][2])):
        raise ValueError("DepInfo crate sources require the full ordered v5 cohort")
    count = 0
    for row, output in zip(sources, fields["transitive_crate_outputs"][2], strict=True):
        if type(row) is not list or len(row) != 4:
            raise ValueError("invalid DepInfo crate source row")
        path, edition, root, names = row
        repo, separator, _ = output[0][2:].partition("//:")
        if (path != output[2] or not separator or not _path(repo)
                or edition not in ("2015", "2018", "2021", "2024")
                or type(names) is not list or type(root) is not int or not 0 <= root < len(names)):
            raise ValueError("invalid DepInfo crate source binding")
        count += len(names)
        if count > MAX_FILE_MEMBERS:
            raise ValueError("DepInfo crate source member limit")
        seen = set()
        for name in names:
            if (not _path(name) or name in seen or len(f"@@{repo}//:{name}") > MAX_COORDINATE
                    or len(f"external/{repo}/{name}") > MAX_COORDINATE):
                raise ValueError("invalid DepInfo crate source coordinate")
            seen.add(name)
    return count


def fixture_sidecar(raw, labels, configuration, fixture, *, build_infos=False, direct_variants=False,
                    crate_sources_raw=None):
    """Prepare the bounded manifest entry for a supervised Bazel capture.

    The caller publishes raw bytes to the returned reserved sibling paths
    under the existing private output custody. This helper performs no I/O.
    """
    entry, rows, _ = _prepare_sidecar(raw, labels, configuration, fixture, build_infos=build_infos,
                                      direct_variants=direct_variants, crate_sources_raw=crate_sources_raw)
    return entry, rows


def _prepare_sidecar(raw, labels, configuration, fixture, *, build_infos, direct_variants, crate_sources_raw):
    labels = _selected(labels)
    _, rows = decode_capture(raw, labels, configuration, build_infos=build_infos, direct_variants=direct_variants)
    if not isinstance(fixture, dict):
        raise ValueError("DepInfo requires a protected fixture manifest")
    graph = fixture.get("bazel_graph")
    graph_sha = fixture.get("bazel_graph_sha256")
    flags = fixture.get("configuration_flags")
    if ("dep_info_observable" in fixture
            or fixture.get("production_edge_profile") != "installed_bootstrap"
            or not isinstance(graph, str) or not Path(graph).is_absolute()
            or not isinstance(graph_sha, str) or not SHA256.fullmatch(graph_sha)
            or not isinstance(flags, list) or not 1 <= len(flags) <= 32
            or any(not isinstance(flag, str) or not 0 < len(flag) <= 4096 for flag in flags)):
        raise ValueError("DepInfo capture lacks the protected graph scope")
    entry = {
        "scope": DIRECT_VARIANT_SECTION if direct_variants else BUILD_INFO_SECTION if build_infos else SECTION,
        "formatter_sha256": DIRECT_VARIANT_FORMATTER_SHA256 if direct_variants else BUILD_INFO_FORMATTER_SHA256 if build_infos else FORMATTER_SHA256,
        "configuration_flags": flags.copy(),
        "bazel_graph_sha256": graph_sha,
        "configuration": configuration,
        "labels": list(labels),
        "path": str(Path(graph).with_name(SIDECAR)),
        "sha256": hashlib.sha256(raw).hexdigest(),
    }
    source_count = None
    if crate_sources_raw is not None:
        if not direct_variants:
            raise ValueError("DepInfo crate sources require the v5 cache capture")
        source_count = _crate_source_count(crate_sources_raw, rows, len(raw))
        entry["crate_sources"] = {
            "scope": CRATE_SOURCE_SECTION,
            "formatter_sha256": CRATE_SOURCE_FORMATTER_SHA256,
            "sha256": hashlib.sha256(crate_sources_raw).hexdigest(),
            "path": str(Path(graph).with_name(CRATE_SOURCE_SIDECAR)),
        }
    if len(json.dumps({**fixture, "dep_info_observable": entry}).encode("ascii")) > MAX_FIXTURE:
        raise ValueError("DepInfo fixture manifest byte limit")
    return entry, rows, source_count


def _json_object(pairs):
    output = {}
    for key, value in pairs:
        if key in output:
            raise ValueError("duplicate DepInfo report key")
        output[key] = value
    return output


def _configured_pair(pairing, configuration):
    if not isinstance(pairing, dict):
        raise ValueError("DepInfo requires an action pairing report")
    paths = pairing.get("source_exec_paths")
    pairs = pairing.get("configuration_pairs")
    if (pairing.get("production_edge_profile") != "installed_bootstrap"
            or pairing.get("edges_equal") is not True
            or not isinstance(paths, dict) or paths.get("edges_equal") is not True
            or not isinstance(pairs, list) or not 0 < len(pairs) <= MAX_CONFIGURATIONS):
        raise ValueError("DepInfo requires complete protected action and source pairing")
    by_bazel, slug_tokens = {}, set()
    for pair in pairs:
        if not isinstance(pair, list) or len(pair) != 2:
            raise ValueError("invalid DepInfo configuration pair row")
        bazel, slug = pair
        if (not isinstance(bazel, str) or not BAZEL_CONFIGURATION.fullmatch(bazel)
                or not isinstance(slug, str) or not SLUG_CONFIGURATION.fullmatch(slug)
                or bazel in by_bazel or slug in slug_tokens):
            raise ValueError("invalid or ambiguous DepInfo full configuration pair")
        by_bazel[bazel] = slug
        slug_tokens.add(slug)
    slug = by_bazel.get(configuration)
    if slug is None:
        raise ValueError("DepInfo configuration lacks an action-derived counterpart")
    return [configuration, slug]


def _verify_alias_consumer(stats, fixture, pairing):
    # The configured observer and the Rustc observer independently commit
    # to the ordered names and producer/output slots. A count cannot bind them.
    wrapper = fixture.get("rustc_wrapper")
    attachment = wrapper.get("contributors") if isinstance(wrapper, dict) else None
    proof = pairing.get("cache_rustc_contributor_groups")
    roles = proof.get("direct_alias_roles") if isinstance(proof, dict) else None
    selected = pairing.get("cache_rustc_wrapper_arg_files")
    if (pairing.get("bazel_graph_sha256") != fixture["bazel_graph_sha256"]
            or not isinstance(attachment, dict) or set(attachment) != {"path", "sha256"}
            or attachment["path"] != str(Path(fixture["bazel_graph"]).with_name("rustc-cache-contributors.json"))
            or not isinstance(attachment["sha256"], str) or not SHA256.fullmatch(attachment["sha256"])
            or not isinstance(roles, dict) or set(roles) != {"members", "branch", "sha256"}
            or proof.get("scope") != "cache_rustc_contributor_groups" or proof.get("matched") is not True
            or proof.get("sha256") != attachment["sha256"]
            or not isinstance(selected, dict) or selected.get("matched") is not True
            or any(type(proof.get(key)) is not int or proof[key] < 0
                   or type(selected.get(key)) is not int or selected[key] != proof[key]
                   for key in ("bazel_action", "slug_action"))
            or type(roles["members"]) is not int or roles["members"] != stats["members"]
            or roles["branch"] not in ("objects", "metadata")
            or not isinstance(roles["sha256"], str) or not SHA256.fullmatch(roles["sha256"])
            or roles["sha256"] != stats["roles_sha256"]):
        raise ValueError("DepInfo direct aliases lack the paired Rustc contributor proof")


def verify_protected_report(stdout, returncode, *, bazel_raw, fixture, action_pairing,
                            require_direct_alias_consumer=False, crate_inputs=None, crate_sources_raw=None):
    """Verify one ordinary installed Slug comparison against its staged Bazel input.

    The caller supplies the existing independently accepted Aquery pairing and
    manifest for the same guarded run. A valid report can still leave fields open.
    A joint cache qualification can additionally require Rustc consumption.
    Pass the configured contributor capture and the exact staged Rustc
    contributor bytes together as crate_inputs to require the ordered
    search inputs too. A crate source capture also requires both ordered
    Rustc joins and complete source coverage. Nested crate fields stay open.
    """
    if (type(require_direct_alias_consumer) is not bool
            or type(returncode) is not int or returncode != 0
            or type(stdout) is not bytes or not 0 < len(stdout) <= MAX_CHILD_OUTPUT):
        raise ValueError("DepInfo installed comparison did not complete")
    sidecar = fixture.get("dep_info_observable") if isinstance(fixture, dict) else None
    if not isinstance(sidecar, dict):
        raise ValueError("DepInfo fixture lacks capture binding")
    base = {key: value for key, value in fixture.items() if key != "dep_info_observable"}
    direct_variants = sidecar.get("scope") == DIRECT_VARIANT_SECTION
    if crate_sources_raw is not None and crate_inputs is None:
        raise ValueError("DepInfo crate sources require paired Rustc crate inputs")
    if crate_inputs is not None:
        if type(crate_inputs) is not tuple or len(crate_inputs) != 2:
            raise ValueError("DepInfo requires both Rustc crate input captures")
        require_direct_alias_consumer = True
    if require_direct_alias_consumer and not direct_variants:
        raise ValueError("DepInfo alias consumption requires the configured cache capture")
    build_infos = direct_variants or sidecar.get("scope") == BUILD_INFO_SECTION
    expected, rows, source_count = _prepare_sidecar(
        bazel_raw, sidecar.get("labels", ()), sidecar.get("configuration"), base,
        build_infos=build_infos, direct_variants=direct_variants, crate_sources_raw=crate_sources_raw)
    if sidecar != expected:
        raise ValueError("DepInfo fixture changed after the Bazel capture")
    expected_pair = _configured_pair(action_pairing, expected["configuration"])

    records = [line.removeprefix(MARKER) for line in stdout.splitlines()
               if line.startswith(MARKER)]
    if len(records) != 1 or not 0 < len(records[0]) <= MAX_REPORT:
        raise ValueError("missing, repeated or oversized DepInfo comparison marker")
    try:
        report = json.loads(records[0], object_pairs_hook=_json_object)
    except (ValueError, RecursionError) as error:
        raise ValueError("invalid DepInfo comparison JSON") from error
    keys = {"bazel_capture_sha256", "bazel_graph_sha256",
            "configuration_pair", "configured_rows", "fields", "matched"}
    if build_infos:
        keys.add("build_info_members")
    if direct_variants:
        keys.update(("direct_alias_members", "transitive_crate_members"))
    if source_count is not None:
        keys.add("crate_sources")
    if (not isinstance(report, dict)
            or set(report) != keys
            or report["bazel_capture_sha256"] != expected["sha256"]
            or report["bazel_graph_sha256"] != expected["bazel_graph_sha256"]
            or report["configuration_pair"] != expected_pair
            or type(report["configured_rows"]) is not int
            or report["configured_rows"] != len(rows)
            or type(report["matched"]) is not bool
            or not isinstance(report["fields"], dict)
            or set(report["fields"]) != set(FIELDS)):
        raise ValueError("DepInfo comparison lacks exact cohort and graph binding")
    verdicts = report["fields"]
    for name, counts in verdicts.items():
        open_rows = sum(not complete or fields[name][0] == "open"
                        or fields[name][0] in ("direct_aliases", "crate_members")
                        or fields[name][0] == "build_infos" and any(
                            not nominal or any(field[0] == "open" for field in body)
                            for nominal, body in fields[name][2])
                        for complete, fields in rows.values())
        if (not isinstance(counts, dict) or set(counts) != {"matched", "different", "open"}
                or any(type(count) is not int or not 0 <= count <= len(rows)
                       for count in counts.values())
                or sum(counts.values()) != len(rows) or counts["open"] < open_rows):
            raise ValueError("DepInfo field verdicts overclaim the observed cohort")
    if build_infos:
        members = [member for complete, fields in rows.values() if complete
                   and fields["transitive_build_infos"][0] == "build_infos"
                   for member in fields["transitive_build_infos"][2]]
        # Body and identity must be established on the same member.
        eligible = sum(nominal and all(field[0] != "open" for field in body)
                       for nominal, body in members)
        stats = report["build_info_members"]
        if (type(stats) is not dict or set(stats) != {"members", "body", "nominal", "complete"}
                or type(stats["members"]) is not int or stats["members"] != len(members)
                or type(stats["body"]) is not list or len(stats["body"]) != 3
                or type(stats["nominal"]) is not list or len(stats["nominal"]) != 2
                or any(type(n) is not int or not 0 <= n <= len(members)
                       for n in (*stats["body"], *stats["nominal"], stats["complete"]))
                or sum(stats["body"]) != len(members)
                or stats["body"][0] > sum(all(field[0] != "open" for field in body)
                                           for _, body in members)
                or stats["nominal"][0] != sum(int(nominal) for nominal, _ in members)
                or stats["complete"] > min(eligible, stats["body"][0], stats["nominal"][1])
                or stats["complete"] < stats["body"][0] + sum(stats["nominal"]) - 2 * len(members)
                or len(rows) == 1 and members and stats["complete"] == len(members)
                   and verdicts["transitive_build_infos"]["matched"] != 1
                or verdicts["transitive_build_infos"]["matched"] == len(rows)
                   and stats["complete"] != len(members)):
            raise ValueError("nested BuildInfo body/nominal conservation")
    if direct_variants:
        members = sum(len(fields["transitive_crates"][2]) for complete, fields in rows.values()
                      if complete and fields["transitive_crates"][0] == "crate_members")
        stats = report["transitive_crate_members"]
        if (type(stats) is not dict or set(stats) != {"members", "body"}
                or type(stats["members"]) is not int or stats["members"] != members
                or type(stats["body"]) is not list or len(stats["body"]) != 3
                or any(type(n) is not int or not 0 <= n <= members for n in stats["body"])
                or sum(stats["body"]) != members
                or stats["body"][0] and verdicts["transitive_crate_outputs"]["matched"] != len(rows)):
            raise ValueError("transitive crate member conservation")
        aliases = [member for complete, fields in rows.values() if complete
                   and fields["direct_crates"][0] == "direct_aliases"
                   for member in fields["direct_crates"][2]]
        stats = report["direct_alias_members"]
        keys = {"members", "body", "nominal", "consumer"}
        if isinstance(stats, dict) and stats.get("consumer") is True:
            keys.add("roles_sha256")
        if (type(stats) is not dict or set(stats) != keys
                or type(stats["members"]) is not int or stats["members"] != len(aliases)
                or type(stats["body"]) is not list or len(stats["body"]) != 3
                or type(stats["nominal"]) is not list or len(stats["nominal"]) != 2
                or any(type(n) is not int or not 0 <= n <= len(aliases) for n in (*stats["body"], *stats["nominal"]))
                or sum(stats["body"]) != len(aliases) or stats["nominal"][0] != len(aliases)
                or type(stats["consumer"]) is not bool
                or stats["consumer"] and (not aliases or stats["body"][0] != len(aliases)
                   or stats["nominal"][1] != len(aliases))):
            raise ValueError("direct alias body/nominal/consumer conservation")
        if stats["consumer"]:
            _verify_alias_consumer(stats, fixture, action_pairing)
        elif require_direct_alias_consumer:
            raise ValueError("DepInfo direct aliases lack Rustc consumption")
        if crate_inputs is not None:
            from tools.v2_oracle.bootstrap_cache_rustc_contributors import verify_crate_inputs

            if not members or report["transitive_crate_members"]["body"][0] != members:
                raise ValueError("DepInfo lacks matched transitive crate inputs")
            outputs = rows[DIRECT_VARIANT_OWNER][1]["transitive_crate_outputs"][2]
            verify_crate_inputs(*crate_inputs, outputs=outputs, fixture=fixture, pairing=action_pairing)
        if source_count is not None:
            stats = report["crate_sources"]
            if (type(stats) is not dict or set(stats) != {"sha256", "crates", "files", "inputs", "body"}
                    or stats["sha256"] != expected["crate_sources"]["sha256"]
                    or stats["crates"] != members or stats["files"] != source_count
                    or stats["inputs"] != [source_count, source_count] or stats["body"] != [members, 0, 0]
                    or any(type(n) is not int for n in (stats["crates"], stats["files"],
                                                        *stats["inputs"], *stats["body"]))):
                raise ValueError("DepInfo crate sources lack complete paired coverage")
    complete = all(counts["matched"] == len(rows) for counts in verdicts.values())
    if report["matched"] != complete:
        raise ValueError("DepInfo overall verdict differs from its fields")
    return report


def nested_build_info_schema():
    """Use the ordinary protected provider-capture transport with the v2 formatter."""
    from functools import partial
    from types import SimpleNamespace
    return SimpleNamespace(
        SECTION=BUILD_INFO_SECTION, FORMATTER=FORMATTER, SIDECAR=SIDECAR, MAX_WIRE=MAX_WIRE,
        MAX_FIXTURE=MAX_FIXTURE, MAX_CHILD_OUTPUT=MAX_CHILD_OUTPUT,
        FORMATTER_BYTES=BUILD_INFO_FORMATTER_BYTES, FORMATTER_SHA256=BUILD_INFO_FORMATTER_SHA256,
        formatter_bytes=partial(formatter_bytes, build_infos=True),
        configured_query=configured_query,
        decode_capture=partial(decode_capture, build_infos=True),
        fixture_sidecar=partial(fixture_sidecar, build_infos=True),
        file_coordinates=file_coordinates, _json_object=_json_object,
        _configured_pair=_configured_pair, verify_protected_report=verify_protected_report,
    )



def direct_variant_schema():
    """Pinned cache closure with direct aliases and ordered transitive crate members."""
    from functools import partial
    from types import SimpleNamespace
    return SimpleNamespace(
        SECTION=DIRECT_VARIANT_SECTION, FORMATTER=FORMATTER, SIDECAR=SIDECAR, MAX_WIRE=MAX_WIRE,
        MAX_FIXTURE=MAX_FIXTURE, MAX_CHILD_OUTPUT=MAX_CHILD_OUTPUT,
        FORMATTER_BYTES=DIRECT_VARIANT_FORMATTER_BYTES, FORMATTER_SHA256=DIRECT_VARIANT_FORMATTER_SHA256,
        formatter_bytes=partial(formatter_bytes, build_infos=True, direct_variants=True),
        crate_source_formatter_bytes=crate_source_formatter_bytes,
        configured_query=configured_query, _selected=_selected,
        decode_capture=partial(decode_capture, build_infos=True, direct_variants=True),
        fixture_sidecar=partial(fixture_sidecar, build_infos=True, direct_variants=True),
        file_coordinates=file_coordinates, _json_object=_json_object,
        _configured_pair=_configured_pair, verify_protected_report=verify_protected_report,
    )
