"""Exact narrow command-family join to the held Stage 0 release edge graph."""

import hashlib
import json
import re
import struct
import subprocess

from tools.v2_oracle_lib.bounded_process import DiskGrowthExceeded

from tools.v2_oracle import bootstrap_cache_rustc_graph as graph

FAMILIES = ("CargoBuildScriptRun", "CppCompile")
MAX_SIDECAR = 4 << 20
MAX_RUSTC_SEARCH = 64
MAX_WIDE_SEARCH = 213
MAX_WIDE_DIRECT = 32
MAX_WIDE_CARGO_TREES = 36
MAX_LONG_ARGS = 39
MAX_LONG_SEARCH = 283
MAX_LONG_DIRECT = 43
CLI_SEARCH = 284
CLI_SOURCE = "app/slug_cli_v2/bootstrap_main.rs"


class FamilyGraphJoin:
    def __init__(self, *, census=False, wide_search=False, long_args=False):
        self.work = graph.RUST_WORK_LIMIT
        searches = MAX_WIDE_SEARCH if wide_search else MAX_RUSTC_SEARCH
        # The CLI has two extra Rustc compile_data binaries in addition
        # to its compiled wrapper. All retained keys still pay scratch.
        self.rustc_roster_limit = 1 + (CLI_SEARCH + 2 if long_args else searches)
        self.spent = {} if census else None
        self.exhausted = None
        self.cache_hits = [0, 0, 0, 0]  # full path, parent, identical roots, carried coordinates

    def debit(self, category, count):
        if count > self.work:
            if self.spent is not None:
                self.exhausted = [category, self.work, count]
            self.work = 0
            raise ValueError("family command graph work")
        self.work -= count
        if self.spent is not None:
            self.spent[category] = self.spent.get(category, 0) + count

    @staticmethod
    def tables(raw):
        return {table: graph.index(raw, table) for table in (
            "targets", "configuration", "artifacts", "pathFragments", "depSetOfFiles", "ruleClasses")}

    @staticmethod
    def enable_path_cache(t):
        t["path_cache"] = {}
        t["path_cache_left"] = 256 << 10
        # Preserve half of the original single cache for shared ancestor paths.
        t["path_leaf_left"] = 128 << 10

    @staticmethod
    def reserve_path(t, fragment, size, *, parent, declarations=False):
        cache = t["sysroot_outputs"] if declarations else t["path_cache"]
        quote = size + 128
        if (fragment in cache or len(t["path_cache"]) + len(t.get("sysroot_outputs", ())) >= 4096
                or quote > t["path_cache_left"]
                or not parent and quote > t["path_leaf_left"]):
            return False
        t["path_cache_left"] -= quote
        if not parent:
            t["path_leaf_left"] -= quote
        return True

    def index_sysroot_output(self, t, artifact):
        # Check every declaration, including other producer kinds. A second
        # artifact at a physical coordinate invalidates even a valid first one.
        self.debit("sysroot_output", 1)
        output = t["artifacts"][artifact]
        fragments = t["pathFragments"]
        leaf = fragments[graph.graph_id(output["pathFragmentId"])]
        if leaf["label"] not in (graph.SYSROOT_ANCHOR, "rustc"):
            return
        pieces, size = graph.artifact_components(output, fragments, self.debit, "path")
        name = "/".join(pieces)
        index = t["sysroot_outputs"]
        if name in index:
            index[name] = None
        elif self.reserve_path(t, name, size, parent=False, declarations=True):
            index[name] = artifact
        # If the quote fails, this name is absent. No space is ever released
        # during the walk, so a later declaration cannot make it unique.

    def path(self, t, artifact):
        raw = t["artifacts"][artifact]
        fragments = t["pathFragments"]
        cache = t.get("path_cache")
        if cache is None:
            return "/".join(graph.artifact_components(raw, fragments, self.debit, "path")[0])
        # The same immutable path fragment may be named by several Artifact IDs.
        # Keep the original per-member ID/path ambiguity checks in memberships.
        fragment = graph.graph_id(raw["pathFragmentId"])
        self.debit("path", 1)
        if fragment in cache:
            self.cache_hits[0] += 1
            return cache[fragment]
        label, parent = graph.path_fragment_component(fragments, fragment)
        size = len(label.encode("utf-8"))
        if size > graph.PATH_LIMIT:
            raise ValueError("Bazel input path exceeds its byte bound")
        if parent is None:
            value = label
        elif parent in cache:
            self.debit("path", 1)
            self.cache_hits[1] += 1
            prefix = cache[parent]
            size += len(prefix.encode("utf-8")) + 1
            if size > graph.PATH_LIMIT:
                raise ValueError("Bazel input path exceeds its byte bound")
            value = "/".join((prefix, label))
        else:
            # Reuse the standard bounded chain traversal including cycle,
            # malformed component, and total byte-length refusal behavior.
            pieces, prefix_size = graph.artifact_components(
                {"pathFragmentId": parent}, fragments, self.debit, "path")
            size += prefix_size + 1
            if size > graph.PATH_LIMIT:
                raise ValueError("Bazel input path exceeds its byte bound")
            # Allocate a retained ancestor string only after its cache quote
            # is admitted. Otherwise materialize just the requested path.
            if self.reserve_path(t, parent, prefix_size, parent=True):
                cache[parent] = "/".join(pieces)
            pieces.append(label)
            value = "/".join(pieces)
        if self.reserve_path(t, fragment, size, parent=False):
            cache[fragment] = value
        return value

    def coordinate(self, t, artifact):
        artifact = graph.graph_id(artifact)
        return self.path(t, artifact), graph.flag(t["artifacts"][artifact], "isTreeArtifact")

    def identity(self, t, action, families):
        target = t["targets"][graph.graph_id(action["targetId"])]
        rule = t["ruleClasses"][graph.graph_id(target["ruleClassId"])]["name"]
        config = t["configuration"][graph.graph_id(action["configurationId"])]
        family, key, checksum = action["mnemonic"], action["actionKey"], config["checksum"]
        outputs = graph.rows(action,"outputIds")
        primary = graph.graph_id(action["primaryOutputId"])
        if (family not in families or not graph.SHA256.fullmatch(key) or not graph.SHA256.fullmatch(checksum)
                or not 0<len(outputs)<=graph.MAX_ACTION_OUTPUTS or outputs.count(primary)!=1
                or graph.rows(action,"aspectDescriptorIds") or "unresolvedSymlinkTarget" in action
                or type(rule) is not str or not 0<len(rule)<=128 or not rule.isascii()):
            raise ValueError("family command identity")
        output_paths = tuple(sorted(self.coordinate(t, value) for value in outputs))
        if len({name for name,_ in output_paths}) != len(outputs):
            raise ValueError("family command ambiguous output")
        return (family, graph._label(target["label"],graph.PATH_LIMIT), rule,
                checksum,graph.flag(config,"isTool"),graph._label(action["executionPlatform"],graph.PATH_LIMIT),key,
                self.coordinate(t,primary),output_paths,graph.flag(action,"discoversInputs"))

    def memberships(self, t, action, *, with_ids=False, bounded=False, prior=None, rustc_inputs=None, producer=None):
        ids = graph.input_artifact_ids(action, t["depSetOfFiles"], t["artifacts"], self.debit,
                                       limit=8192 if bounded else graph.MEMBERSHIP_LIMIT)
        remaining = MAX_SIDECAR
        roster_bytes = 0
        members = {} if with_ids else set()

        def record(row, artifact):
            nonlocal remaining, roster_bytes, rustc_inputs
            if bounded:
                quote = len(row[0].encode("utf-8")) + 128
                remaining -= quote
                if remaining < 0:
                    raise ValueError("Rustc family membership scratch bound")
                # Collect borrowed keys on the paid broad member visit,
                # including carried hits. Reserve room for the eventual
                # parent lookup as well. Never publish a truncated roster.
                if rustc_inputs is not None:
                    declaration = producer.get(artifact)
                    rustc = declaration is not None and declaration["mnemonic"] in RUSTC_FAMILIES
                    if rustc:
                        roster_bytes += quote
                    if roster_bytes > remaining or rustc and len(rustc_inputs) == self.rustc_roster_limit:
                        # A bootstrap launch can prove an empty Rustc roster.
                        # Keep overflow distinct from that successful case.
                        rustc_inputs[:] = [None]
                        rustc_inputs = None
                    elif rustc:
                        rustc_inputs.append(row)
            if row in members:
                raise ValueError("family command ambiguous input")
            if with_ids:
                members[row] = artifact
            else:
                members.add(row)

        # The previous map belongs to this immutable graph only. Drain it
        # before decoding new paths. Every probe costs a visit, including
        # a miss. A hit completes that member's visit and scratch charge.
        # Discard a much larger predecessor instead of probing across it
        # for a small set of distinct IDs. Rebuild at the normal rates.
        if prior and len(prior) > 3 * len(ids):
            prior.clear()
        while prior and ids:
            self.debit("membership_probe", 1)
            row, artifact = prior.popitem()
            if artifact in ids:
                ids.remove(artifact)
                record(row, artifact)
                self.cache_hits[3] += 1
        if prior is not None:
            prior.clear()  # Release the old table before resolving new paths.
            row = None  # Do not hold the last discarded path across the rebuild.
        for artifact in ids:
            self.debit("membership", 1)
            record(self.coordinate(t, artifact), artifact)
        if len({name for name, _ in members}) != len(members):
            raise ValueError("family command ambiguous input kind")
        return members


class ExactInputMembershipMemo:
    def __init__(self, join, broad, narrow, producer=None):
        self.join = join
        self.broad = broad
        self.narrow = narrow
        self.producer = producer
        self.rustc_inputs = None
        self.last = None

    def members(self, previous, action):
        # The returned broad map is borrowed until the next call. Detach
        # both maps before any fallible probe. Only a fully verified pair
        # can be reused, and never beyond this cohort's narrow capture.
        last, self.last = self.last, None
        roster, self.rustc_inputs = self.rustc_inputs, None
        roots = (graph.rows(previous, "inputDepSetIds"), graph.rows(action, "inputDepSetIds"))
        broad = narrow = None
        if last is not None:
            verified, broad, narrow = last
            if all(len(a) == len(b) <= 8 for a, b in zip(roots, verified, strict=True)):
                same = True
                for actual, known in zip(roots, verified, strict=True):
                    self.join.debit("root_memo_probe", len(actual))
                    for raw, prior in zip(actual, known, strict=True):
                        # bool/int and float/int equality cannot authenticate a graph ID.
                        if graph.graph_id(raw) != prior:
                            same = False
                if same:
                    self.join.cache_hits[2] += 1
                    self.last = last
                    self.rustc_inputs = roster
                    return broad
        # The roster borrows this map only. Release it before draining the
        # old keys and reuse it unchanged only on the exact root hit above.
        roster = [] if self.producer is not None else None
        available = self.join.memberships(self.broad, previous, with_ids=True, bounded=True, prior=broad,
                                          rustc_inputs=roster, producer=self.producer)
        observed = self.join.memberships(self.narrow, action, with_ids=True, bounded=True, prior=narrow)
        if available.keys() != observed.keys():
            raise ValueError("Rustc family input membership")
        self.rustc_inputs = roster
        self.last = roots, available, observed
        return available


def decode(release, release_sha256, selected):
    if hashlib.sha256(release).hexdigest() != release_sha256:
        raise ValueError("family command release digest")
    broad = graph._json(release, graph.CAPTURE_BYTES)
    narrow = graph._json(selected, graph.CAPTURE_BYTES)
    join = FamilyGraphJoin()
    tables = join.tables
    identity = lambda t, action: join.identity(t, action, FAMILIES)
    memberships = join.memberships
    debit = join.debit

    broad_tables, narrow_tables = tables(broad), tables(narrow)
    actions, selected_actions = graph.rows(broad,"actions"), graph.rows(narrow,"actions")
    if not 0<len(actions)<=graph.ACTION_LIMIT or not 0<len(selected_actions)<=graph.ACTION_LIMIT:
        raise ValueError("family command roster bound")
    candidates, primaries, roster = {}, set(), {family:0 for family in FAMILIES}
    for action in actions:
        if action["mnemonic"] not in FAMILIES:
            continue
        key = identity(broad_tables, action)
        primary = graph.graph_id(action["primaryOutputId"])
        if key in candidates or primary in primaries:
            raise ValueError("family command ambiguous action")
        primaries.add(primary)
        candidates[key]=action
        roster[key[0]]+=1
    if len(candidates)!=len(selected_actions) or not all(roster.values()):
        raise ValueError("family command incomplete roster")
    result=[]
    wire_bytes = 0
    for action in selected_actions:
        key=identity(narrow_tables,action)
        previous=candidates.pop(key,None)
        if previous is None or memberships(broad_tables,previous)!=memberships(narrow_tables,action):
            raise ValueError("family command broad/narrow input identity")
        words=graph.rows(action,"arguments")
        if len(words)>65536 or any(type(v) is not str or '\0' in v for v in words):
            raise ValueError("family command argv bound")
        # The existing per-action comparison budget includes all words.
        for word in words:
            size=len(word.encode('utf-8'))
            debit("word",1+size//256)
        row={"primary_artifact":graph.graph_id(previous["primaryOutputId"]),
             "family":key[0],"rule_class":key[2],"configuration_checksum":key[3],
             "action_key":key[6],"discovers_inputs":key[9],"argv":words}
        # Account escaping/framing, not just raw strings, before the final
        # bounded report allocation. The report envelope is checked below.
        wire_bytes += len(json.dumps(row,ensure_ascii=False,sort_keys=True,separators=(",",":")).encode('utf-8'))+1
        if wire_bytes>MAX_SIDECAR:
            raise ValueError("family command aggregate wire bound")
        result.append(row)
    if candidates:
        raise ValueError("family command incomplete capture")
    report={"version":1,"scope":"bazel_family_logical_argv","release_graph_sha256":release_sha256,
            "selected_aquery_sha256":hashlib.sha256(selected).hexdigest(),"roster":roster,
            "actions":sorted(result,key=lambda row:row["primary_artifact"])}
    data=json.dumps(report,ensure_ascii=False,sort_keys=True,separators=(",",":")).encode('utf-8')
    if len(data)>MAX_SIDECAR:
        raise ValueError("family command sidecar bound")
    return data


def capture(root,bazel_base,run_bazel,startup,common,release,release_sha256,edge_tools):
    if (release != root/"release-edges.json" or [w for w in startup if w.startswith("--output_base=")]!=[f"--output_base={bazel_base}"]
            or any(common.count(flag)!=1 for flag in edge_tools["EDGE_CONFIGURATION_FLAGS"])
            or edge_tools["MAX_EDGE_GRAPH_BYTES"]!=graph.CAPTURE_BYTES):
        raise ValueError("family command requires the exact release edge scope")
    expression=f'mnemonic("^(CargoBuildScriptRun|CppCompile)$", deps({edge_tools["TARGET"]}))'
    selected=run_bazel([*startup,"aquery",expression,"--output=jsonproto","--consistent_labels",
                        "--include_artifacts","--include_commandline",*common],210,limit=graph.CAPTURE_BYTES)
    return decode(edge_tools["read_file"](release,graph.CAPTURE_BYTES),release_sha256,selected)


RUSTC_FAMILIES = ("Rustc", "RustcMetadata")
MAX_RUSTC_COHORT_ROWS = 64
MAX_RUSTC_COHORTS = 32
LITERAL_DOMAIN = b"slug.stage103.rustc-family-literals\0v1"
RUSTC_LITERAL_FLAGS = frozenset(("--", "--test", "--crate-name", "--crate-type", "--edition", "--cfg", "--emit", "-O", "-g",
    "--emit=link", "--emit=metadata", "--color=never", "--color=always", "--error-format=json", "--error-format=human"))
RUSTC_LITERAL_PREFIXES = ("--crate-name=", "--crate-type=", "--edition=", "--color=", "--error-format=", "--cap-lints=",
    "--codegen=opt-level=", "--codegen=debuginfo=", "--codegen=metadata=", "--codegen=extra-filename=", "--codegen=panic=",
    "-Copt-level=", "-Cdebuginfo=", "-Cmetadata=", "-Cextra-filename=")
_LITERAL = re.compile(r"[A-Za-z0-9_+.-]+\Z")


def rustc_literal(word):
    if word in RUSTC_LITERAL_FLAGS:
        return True
    for prefix in RUSTC_LITERAL_PREFIXES:
        if word.startswith(prefix):
            value = word[len(prefix):]
            return value not in (".", "..") and _LITERAL.fullmatch(value) is not None
    if word.startswith('--cfg=feature="') and word.endswith('"'):
        value = word[len('--cfg=feature="'):-1]
        return value not in (".", "..") and _LITERAL.fullmatch(value) is not None
    return False


def rustc_word_summary(words, roles):
    if not 0 < len(words) <= graph.MAX_ARGV:
        raise ValueError("Rustc family word count")
    raw = hashlib.sha256(b"slug.stage103.logical-argv\0v1")
    literal = hashlib.sha256(LITERAL_DOMAIN)
    seen = {row[0] for row in roles}
    if len(seen) != len(roles):
        raise ValueError("Rustc family role overlap")
    count = size = 0
    opened = [0, 0, 0]
    for position, word in enumerate(words):
        if type(word) is not str or "\0" in word:
            raise ValueError("Rustc family word shape")
        data = word.encode("utf-8")
        size += len(data) + 4
        if size > graph.LOGICAL_WORD_BYTES:
            raise ValueError("Rustc family word bytes")
        frame = len(data).to_bytes(4, "big") + data
        raw.update(frame)
        if position in seen:
            continue
        if rustc_literal(word):
            literal.update(position.to_bytes(4, "big"))
            literal.update(frame)
            count += 1
        else:
            category = 0 if word.startswith("--extern=") else 1 if word.startswith("-Ldependency=") else 2
            opened[category] += 1
    return [len(words), raw.hexdigest(), count, literal.hexdigest(), opened]


_ORDERED_FRAME = struct.Struct(">IHH32s")


def ordered_subset_sha256(ordered, expected, selected):
    """Replay a set of previously proved primary IDs in the current render order.

    The host supplies primary -> (Bazel action ordinal, logical word count)
    from the held graph and capture. Validate the entire emitted comparison
    before projecting. Expand both ordinals and restore the held word count
    to reproduce the exact 44-byte digest input. No primary ID enters it.
    """
    frame = _ORDERED_FRAME
    encoded = ordered.get("complete_frames")
    count = ordered.get("complete")
    if (type(count) is not int or count <= 0 or type(encoded) is not str
            or len(encoded) != count * 2 * frame.size or len(encoded) > 32 << 10
            or not re.fullmatch("[0-9a-f]+", encoded)):
        raise ValueError("Rustc ordered replay frames")
    if not 0 < len(selected) <= count:
        raise ValueError("Rustc ordered replay selection")
    wanted = {graph.graph_id(value) for value in selected}
    if len(wanted) != len(selected):
        raise ValueError("Rustc ordered replay selection")
    full = hashlib.sha256(b"slug.stage103.ordered-rustc-family\0v1")
    subset = full.copy()
    frames = bytes.fromhex(encoded)
    primaries, left, right = set(), set(), set()
    for primary, bazel, slug, digest in frame.iter_unpack(frames):
        entry = expected.get(primary)
        if (not primary or primary in primaries or bazel in left or slug in right
                or max(bazel, slug) >= graph.ACTION_LIMIT
                or not isinstance(entry, tuple) or len(entry) != 2
                or type(entry[0]) is not int or entry[0] != bazel
                or type(entry[1]) is not int or not 1 <= entry[1] <= graph.MAX_ARGV):
            raise ValueError("Rustc ordered replay identity")
        primaries.add(primary)
        left.add(bazel)
        right.add(slug)
        payload = struct.pack(">III32s", bazel, slug, entry[1], digest)
        full.update(payload)
        if primary in wanted:
            subset.update(payload)
    if full.hexdigest() != ordered.get("complete_sha256") or not wanted <= primaries:
        raise ValueError("Rustc ordered replay digest or coverage")
    return subset.hexdigest()


def ordered_window_coverage(windows, controls):
    """Count distinct complete commands across separately pinned renders.

    Each pair contains an ordered report and its exact requested primary
    map, in the format of ordered_subset_sha256. The caller checks graph and
    sidecar pins. Only the specified ordered controls may repeat. Check both
    action ordinals across reports without constructing a combined digest.
    """
    if not 2 <= len(windows) <= 4 or not 0 < len(controls) <= 127:
        raise ValueError("Rustc ordered window scope")
    shared = {graph.graph_id(key) for key in controls}
    if len(shared) != len(controls):
        raise ValueError("Rustc ordered window controls")
    primaries, left, right = set(), set(), set()
    prior = None
    for report, expected in windows:
        if (type(report) is not dict or type(expected) is not dict
                or any(type(report.get(key)) is not int or report[key] != len(expected)
                       for key in ("requested", "compared", "complete"))
                or type(report.get("refused")) is not int or report["refused"] != 0):
            raise ValueError("Rustc ordered window coverage")
        digest = ordered_subset_sha256(report, expected, shared)
        if any(type(key) is not int for key in expected):
            raise ValueError("Rustc ordered window primary")
        order = []
        for key, bazel, slug, _ in _ORDERED_FRAME.iter_unpack(bytes.fromhex(report["complete_frames"])):
            if key in shared:
                # Primary IDs are deliberately absent from the digest.
                order.append(key)
                if prior is not None:
                    continue
            if key in primaries or bazel in left or slug in right:
                raise ValueError("Rustc ordered window overlap")
            primaries.add(key)
            left.add(bazel)
            right.add(slug)
        if prior is not None and prior != (digest, order):
            raise ValueError("Rustc ordered window controls")
        prior = digest, order
    return len(primaries)


def rustc_cohorts(candidates):
    by_owner = {}
    for identity in candidates:
        by_owner.setdefault(identity[1], []).append(identity)
    batch = []
    for owner in sorted(by_owner):
        rows = by_owner[owner]
        if len(rows) > MAX_RUSTC_COHORT_ROWS:
            if batch:
                yield batch
                batch = []
            yield rows  # explicit whole-owner refusal; never split configurations
            continue
        if len(batch) + len(rows) > MAX_RUSTC_COHORT_ROWS:
            yield batch
            batch = []
        batch.extend(rows)
    if batch:
        yield batch


def _rustc_window(cohorts, prefix_count, window):
    """Select the original whole-owner prefix and a disjoint half-open range."""
    start, stop = window
    selected = []
    # Validate both boundaries before issuing any queries. Skip entire
    # cohorts, never configurations within an owner or rows in the roster.
    for index in range(stop):
        keys = next(cohorts, None)
        if keys is None:
            raise RustcFamilyCaptureRefusal("scope")
        if prefix_count:
            if index >= start or len(keys) > min(prefix_count, MAX_RUSTC_COHORT_ROWS):
                raise RustcFamilyCaptureRefusal("scope")
            prefix_count -= len(keys)
        elif index < start:
            continue
        if len(selected) == MAX_RUSTC_COHORTS:
            raise RustcFamilyCaptureRefusal("scope")
        selected.append(keys)
    return selected


def rustc_cohort_query(keys, target):
    owners = sorted({row[1] for row in keys})
    # ConfiguredTargetValueAccessor.getLabel() uses Label.toString(), whose
    # repository canonical form omits @@ for main targets. The exact full
    # identity join below remains authoritative for every admitted row.
    patterns = [re.escape(owner[2:] if owner.startswith("@@//") else owner) for owner in owners]
    if any(not owner.isascii() or any(c in owner for c in ('"', "'", "\\", "\n", "\r")) for owner in owners):
        raise ValueError("Rustc family owner query grammar")
    pattern = "^(" + "|".join(patterns) + ")$"
    if len(pattern) > 64 << 10:
        raise ValueError("Rustc family owner query bound")
    return f'mnemonic("^(Rustc|RustcMetadata)$", filter("{pattern}", deps({target})))'


def _sole_file(artifact, family, producer, tables):
    action = producer[artifact]
    if (action["mnemonic"] != family or graph.rows(action, "outputIds") != [artifact]
            or graph.graph_id(action["primaryOutputId"]) != artifact
            or graph.rows(action, "aspectDescriptorIds") or "unresolvedSymlinkTarget" in action
            or graph.flag(tables["artifacts"][artifact], "isTreeArtifact")):
        raise ValueError("Rustc family File producer")
    return action


def _rustc_compiler(words, delimiter, available, producer, tables):
    compiler = words[delimiter + 1]
    compiler_id = available.get((compiler, False))
    outputs = tables["sysroot_outputs"]
    if compiler_id is None or outputs.get(compiler) != compiler_id:
        return None
    sysroot_position = None
    for position in range(delimiter + 2, len(words)):
        word = words[position]
        if word in ("--sysroot", "--"):
            return None
        if word.startswith("--sysroot="):
            if sysroot_position is not None or len(word) > len("--sysroot=") + graph.PATH_LIMIT:
                return None
            directory = word.removeprefix("--sysroot=")
            # The joined File path already has bounded, normalized components.
            if compiler != directory + "/bin/rustc" or "\r" in directory or "\n" in directory:
                return None
            marker_id = outputs.get(directory + "/" + graph.SYSROOT_ANCHOR)
            if marker_id is None:
                return None
            sysroot_position = position
    if sysroot_position is None:
        return None

    # Mirror the cache Rustc donor proof. The marker is a declaration from
    # the held graph, whereas the executable must also be a joined input.
    try:
        link = _sole_file(compiler_id, "ExecutableSymlink", producer, tables)
        marker = _sole_file(marker_id, "FileWrite", producer, tables)
        owner = graph.graph_id(marker["targetId"])
        config = graph.graph_id(marker["configurationId"])
        if (graph.flag(marker, "isExecutable") or owner != graph.graph_id(link["targetId"])
                or config != graph.graph_id(link["configurationId"])):
            return None
        graph._label(tables["targets"][owner]["label"], graph.PATH_LIMIT)
        configuration = tables["configuration"][config]
        graph.flag(configuration, "isTool")
        if not graph.SHA256.fullmatch(configuration["checksum"]):
            return None
        return compiler_id, sysroot_position, marker_id
    except (KeyError, TypeError, ValueError):
        return None


def rustc_roles(words, primary, primary_path, available, producer, broad_tables, *, observe_ordered=None,
                bootstrap=False, long=False):
    # Pin the existing process-wrapper CLI, exact broad File IDs, and actual
    # producer family. Unknown launch forms still contribute raw/literal evidence.
    import hashlib
    try:
        if long:
            wrapper, _, delimiter = graph._bounded_wrapper_operands(words, graph.PATH_LIMIT, MAX_LONG_ARGS)
        else:
            wrapper, _, delimiter = graph._wrapper_operands(words, graph.PATH_LIMIT)
    except ValueError:
        return []
    result = []
    def add(position, role, raw):
        result.append([position, role, raw, hashlib.sha256(words[position].encode("utf-8")).hexdigest()])
    wrapper_id = available.get((wrapper, False))
    wrapper_action = producer.get(wrapper_id)
    if wrapper_action is not None:
        owner = broad_tables["targets"][graph.graph_id(wrapper_action["targetId"])]["label"]
        configuration = broad_tables["configuration"][graph.graph_id(wrapper_action["configurationId"])]
        if graph._label(owner, graph.PATH_LIMIT) == graph.WRAPPER_OWNER and wrapper_action["mnemonic"] == "Rustc" and graph.flag(configuration, "isTool"):
            add(0, "wrapper", wrapper_id)
    compiler = _rustc_compiler(words, delimiter, available, producer, broad_tables)
    if compiler is not None:
        add(delimiter + 1, "compiler", compiler[0])
    summary = graph.logical_word_row(words, primary, primary_path, delimiter, "0" * 64)
    for position, role in summary["primary_roles"]:
        add(position, role, primary)
    result.sort()
    if len(result) > 8 or len({row[0] for row in result}) != len(result):
        raise ValueError("Rustc family role roster")
    if (observe_ordered is not None and compiler is not None
            and (result[0][1] == "wrapper" or bootstrap and delimiter == 1 and result[0][1] == "compiler")):
        observe_ordered((delimiter, compiler[1], compiler[2], summary["word_sha256s"]))
    return result


def _rustc_library(path, artifact, producer, primary):
    # Every Rustc primary was checked against its output roster before the
    # unique producer index was built. Other outputs may accompany this File.
    action = producer.get(artifact)
    return (artifact != primary and action is not None and action["mnemonic"] == "Rustc"
            and action["primaryOutputId"] == artifact and action.get("aspectDescriptorIds", []) == []
            and "unresolvedSymlinkTarget" not in action and path.endswith((".rlib", ".so"))
            and not any(c in path for c in ("=", "\\", "\r", "\n")))


def _extern_operand(words, at, available, producer, primary, roles, *, singleton=True):
    # Bound the split before allocating substrings, then join the exact
    # path to a regular input. A block has a separate directory order.
    word = words[at]
    if len(word) > len("--extern=") + 256 + 1 + graph.PATH_LIMIT:
        return None
    alias, separator, path = word[len("--extern="):].partition("=")
    if not separator or not 0 < len(alias) <= 256 or not alias.isascii() or not alias.isidentifier():
        return None
    artifact = available.get((path, False))
    if (not _rustc_library(path, artifact, producer, primary)
            or any(role[0] in (at, at + 1) or role[2] == artifact for role in roles)):
        return None
    if singleton:
        directory = path.rpartition("/")[0]
        if not directory or words[at + 1] != "-Ldependency=" + directory:
            return None
    return [at, artifact, alias]


def _link_search_args(words, first, count, available, producer, scripts):
    # The argument order and the tree substitution order are independent.
    # Each File must belong to a distinct, already proved primary tree.
    args = []
    for at in range(first, first + 2 * count, 2):
        path = words[at]
        artifact = available.get((path, False))
        script = producer.get(artifact)
        if (script is None or not path.endswith(".linksearchpaths")
                or any(c in path for c in ("\\", "\r", "\n"))):
            return None
        primary = script.get("primaryOutputId")
        if type(primary) is not int or scripts.pop(primary, None) is not script:
            return None
        args.append([at, artifact])
    return args


def _cli_root(key, action, words, roles, available, producer, tables):
    # rules_rust utils.bzl:954–964 transforms the source into a sibling
    # of the binary. rustc.bzl:1098–1105 maps that binary's dirname.
    from tools.v2_oracle import bootstrap_cli_crate_root as cli
    primary, tree = key[7]
    directory = primary.rpartition("/")[0]
    if (key[1] != "@@" + cli.TARGET or key[4] or tree
            or [(at, name) for at, name, *_ in roles] != [
                (0, "wrapper"), (190, "compiler"), (195, "primary_out_dir"), (202, "emit_link")]
            or words[85:87] != ["--subst", "cargo_manifest_dir=" + directory]
            or words[191:194] != [directory + "/bootstrap_main.rs", "--crate-name=slug", "--crate-type=bin"]):
        return None
    root = available.get((words[191], False))
    try:
        cli._check_primary(primary)
        link = _sole_file(root, "Symlink", producer, tables)
        if any(graph.graph_id(link[k]) != graph.graph_id(action[k]) for k in ("targetId", "configurationId")):
            return None
        return root
    except (KeyError, TypeError, ValueError):
        return None


def _cli_binary(path, artifact, primary, directory, producer, tables):
    # app/slug_cli_v2/BUILD.bazel:71–90 declares these exact compile_data
    # binaries. Only the helper goes through the release transition.
    try:
        action = _sole_file(artifact, "Rustc", producer, tables)
        owner = graph._label(tables["targets"][graph.graph_id(action["targetId"])]["label"], graph.PATH_LIMIT)
        config = graph.graph_id(action["configurationId"])
        target = graph.graph_id(producer[primary]["configurationId"])
        row = tables["configuration"][config]
        if graph.flag(row, "isTool") or not graph.SHA256.fullmatch(row["checksum"]):
            return None
        root, _, output = path.partition("/bin/")
        common = directory.partition("/bin/")[0]
        if not root.startswith("bazel-out/") or root.count("/") != 1:
            return None
        if (owner == "@@//app/slug_repository_helper_v2:repository_helper_image"
                and output == "app/slug_repository_helper_v2/repository_helper_image"
                and root != common and config != target
                and row["checksum"] != tables["configuration"][target]["checksum"]):
            return 0
        if (owner == "@@//app/slug_reapi_v2/worker:native_support_worker"
                and output == "app/slug_reapi_v2/worker/native_support_worker"
                and root == common and config == target):
            return 1
    except (KeyError, TypeError, ValueError):
        return None
    return None


def _extern_blocks(ordered, words, roles, available, producer, roster, trees, start, search, end, *,
                   arg_count, cargo_end=None, cli_root=None, tables=None):
    # Apart from the compiled wrapper and the two exact CLI binaries,
    # require one Rustc primary per directory across the entire roster.
    files = [None, None] if cli_root is not None else []
    if (len(roster) != 1 + len(files) + end - search or ordered[2][0] in range(start, end)
            or any(role[0] in range(start, end) for role in roles)):
        return None
    parents = {}
    for coordinate in roster:
        artifact = available[coordinate]
        if artifact == roles[0][2]:
            continue
        path, tree = coordinate
        if files and not tree and not path.endswith((".rlib", ".so")):
            index = _cli_binary(path, artifact, ordered[0], words[191], producer, tables)
            if index is None or files[index] is not None:
                return None
            files[index] = artifact
            continue
        if tree or not _rustc_library(path, artifact, producer, ordered[0]):
            return None
        parent = path.rpartition("/")[0]
        if not parent or parent in parents:
            return None
        parents[parent] = artifact
    directories = []
    for at in range(search, end):
        if len(words[at]) > len("-Ldependency=") + graph.PATH_LIMIT:
            return None
        artifact = parents.pop(words[at][len("-Ldependency="):], None)
        if artifact is None:
            return None
        directories.append([at, artifact])
    if parents:
        return None
    direct, aliases, ids = [], set(), set()
    for at in range(start, search):
        operand = _extern_operand(words, at, available, producer, ordered[0], roles, singleton=False)
        if operand is None or operand[1] in ids or operand[2] in aliases:
            return None
        direct.append(operand)
        ids.add(operand[1])
        aliases.add(operand[2])
    if not ids.issubset(artifact for _, artifact in directories):
        return None
    if cargo_end is not None:
        cargo = _linked_cargo_operands(words, cargo_end, ordered[3], arg_count, available, producer,
                                       wide=len(directories) > MAX_RUSTC_SEARCH)
        if cargo is None:
            return None
        fields = {"cargo": cargo}
    else:
        fields = {"env": ordered[3], "trees": trees}
        if arg_count:
            scripts = {tree: producer[tree] for _, tree in trees}
            first = 2 if ordered[3] is None else 4
            args = _link_search_args(words, first, arg_count, available, producer, scripts)
            if args is None:
                return None
            if arg_count == 1:
                fields["arg"] = args[0]
            else:
                fields["args"] = args
    if len(directories) == 1:
        fields["extern"] = direct[0]
    else:
        fields.update(externs=direct, search=directories)
    if cli_root is not None:
        if None in files or direct[0][2] != "slug_cli_v2":
            return None
        try:
            library = producer[direct[0][1]]
            owner = tables["targets"][graph.graph_id(library["targetId"])]["label"]
            config = tables["configuration"][graph.graph_id(library["configurationId"])]
            if graph._label(owner, graph.PATH_LIMIT) != "@@//app/slug_cli_v2:slug_cli_v2" or graph.flag(config, "isTool"):
                return None
        except (KeyError, TypeError, ValueError):
            return None
        fields["cli"] = {"root": [191, cli_root], "manifest": 86, "files": files}
    ordered[3] = fields
    return ordered


_WRAPPER_SUBSTITUTIONS = ["--subst", "pwd=${pwd}", "--subst", "exec_root=${exec_root}",
                          "--subst", "output_base=${output_base}"]


def _cargo_tree_producer(tree, producer):
    script = producer[tree]
    if (script["mnemonic"] != "CargoBuildScriptRun" or graph.graph_id(script["primaryOutputId"]) != tree
            or graph.rows(script, "aspectDescriptorIds") or "unresolvedSymlinkTarget" in script):
        raise ValueError("Rustc family Cargo tree producer")
    return script


def _extern_trees(words, delimiter, env_position, available, producer, *, allow_empty=False, arg_count=0, cli=False):
    # rustc.bzl emits these after the literal substitutions in the order
    # of transitive_build_infos. Require the entire prefix through "--".
    if env_position not in (None, 2):
        return None
    # The paid word walk checked each contiguous --arg-file position.
    start = (1 if env_position is None else 3) + 2 * arg_count
    end = start + len(_WRAPPER_SUBSTITUTIONS)
    positions = range(end + (3 if cli else 1), delimiter, 2)
    if (not arg_count <= len(positions) <= graph.MAX_TREE_ROLES or not allow_empty and not positions
            or arg_count == 1 and env_position is None and len(positions) != 1
            or words[start:end] != _WRAPPER_SUBSTITUTIONS):
        return None
    return _substitution_trees(words, positions, available, producer)


def _substitution_trees(words, positions, available, producer):
    pairs, seen = [], set()
    try:
        for at in positions:
            word = words[at]
            if words[at - 1] != "--subst" or len(word) > 2 * graph.PATH_LIMIT + 1:
                return None
            directory, separator, value = word.partition("=")
            if (not separator or directory != value
                    or any(c in directory for c in ("%", "\\", "\r", "\n"))):
                return None
            # The paid membership join proved the exact path, kind and ID.
            tree = available[(directory, True)]
            if tree in seen:
                return None
            _cargo_tree_producer(tree, producer)
            seen.add(tree)
            pairs.append((at, tree))
    except (KeyError, TypeError, ValueError):
        return None
    return pairs


def _linked_cargo_operands(words, delimiter, toml, arg_count, available, producer, *, wide=False):
    # rustc.bzl:1051–1056,1119–1149,2419–2485. After the one argument
    # list, OUT_DIR occurs once among the transitive substitutions and
    # once more as the final substitution. Keep both observed positions.
    envs = 1 + int(toml is not None)
    first = 1 + 2 * envs
    literals = first + 2 * arg_count
    out = literals + len(_WRAPPER_SUBSTITUTIONS) + 1
    positions = range(out + 2, delimiter - 1, 2)
    tree_limit = MAX_WIDE_CARGO_TREES if wide else arg_count
    if (not 3 <= arg_count <= graph.MAX_OPERANDS or not arg_count - 2 <= len(positions) <= tree_limit
            or wide and toml is not None
            or words[1:first:2] != ["--env-file"] * envs
            or words[literals:out - 1] != _WRAPPER_SUBSTITUTIONS or words[out - 1] != "--out-dir"
            or words[delimiter - 2] != "--subst"):
        return None
    path = words[out]
    tree = available.get((path, True))
    if tree is None or words[delimiter - 1] != path + "=" + path:
        return None
    trees = _substitution_trees(words, positions, available, producer)
    if trees is None:
        return None
    scripts = {key: producer[key] for _, key in trees}
    local = scripts.pop(tree, None)
    if local is None:
        return None
    # A proc macro contributes transitive_build_infos but no link search
    # arguments (rustc.bzl:288–292). Retain its proved tree in argv order.
    deps = _link_search_args(words, first + 1, arg_count - 3, available, producer, scripts)
    if deps is None:
        return None
    files = [] if toml is None else [toml]
    for at, suffix in ((first - 1, ".env"), (literals - 5, ".linksearchpaths"),
                       (literals - 3, ".flags"), (literals - 1, ".linkflags")):
        path = words[at]
        artifact = available.get((path, False))
        if (producer.get(artifact) is not local or not path.endswith(suffix)
                or any(c in path for c in ("\\", "\r", "\n"))):
            return None
        files.append([at, artifact])
    return [*files[:envs], *deps, *files[envs:], [out, tree], *trees, [delimiter - 1, tree]]


def _ordered_word_row(offer, primary, words, roles, available, producer, tables, position, extern_at=None, trees=None,
                      *, cli_root=None):
    delimiter, sysroot, marker, hashes = offer
    source = delimiter + 2
    if source >= sysroot or any(role[0] in (source, sysroot) for role in roles):
        return None
    source_id = available.get((words[source], False))
    if source_id is None or source_id in producer and source_id != cli_root:
        return None
    # The base v3 projection offers only a single generated env operand.
    # Keep its exact wire quote until all whole cohorts have been admitted.
    env = None
    if position and all(role[0] != position for role in roles):
        artifact = available.get((words[position], False))
        try:
            _sole_file(artifact, "ExtractCargoTomlEnvVars", producer, tables)
        except (KeyError, TypeError, ValueError):
            pass
        else:
            env = [position, artifact]
    if extern_at is not None:
        if (env is None and (position is not None or not trees)
                or extern_at <= source or sysroot in (extern_at, extern_at + 1)):
            return None
        operand = _extern_operand(words, extern_at, available, producer, primary, roles)
        if operand is None:
            return None
        env = {"env": env, "extern": operand}
    return [primary, hashes, [sysroot, marker], env]


_BOOTSTRAP_OWNER = "@@rules_rust+//util/process_wrapper:bootstrap_process_wrapper"
_BOOTSTRAP_DIR = "external/rules_rust+/util/process_wrapper/"


def _bootstrap_ordered(offer, primary, primary_path, words, roles, available, producer, tables, roster, extern_at):
    # rustc.bzl:1933–1942 sends only rustc_path and rustc_flags. The
    # executable is a script symlink, never a Rustc wrapper or dependency.
    if roster is None or len(roster) != int(extern_at is not None) or None in roster:
        return None
    script = available.get((words[0], False))
    try:
        link = _sole_file(script, "ExecutableSymlink", producer, tables)
        target = tables["targets"][graph.graph_id(link["targetId"])]
        config = graph.graph_id(link["configurationId"])
        if (target["label"] != _BOOTSTRAP_OWNER or not graph.flag(tables["configuration"][config], "isTool")
                or graph.graph_id(producer[primary]["configurationId"]) != config
                or graph.graph_id(producer[roles[0][2]]["configurationId"]) != config):
            return None
    except (KeyError, TypeError, ValueError):
        return None
    prefix, _, path = words[0].partition("/bin/")
    if (not prefix.startswith("bazel-out/") or prefix.count("/") != 1
            or path != _BOOTSTRAP_DIR + "bootstrap_process_wrapper.sh"
            or not words[2].startswith(prefix + "/bin/") or not primary_path.startswith(prefix + "/bin/")):
        return None
    row = _ordered_word_row(offer, primary, words, roles, available, producer, tables, None)
    if row is None:
        return None
    row[3] = {"bootstrap": [0, script]}
    if extern_at is not None:
        if extern_at <= 3 or offer[1] in (extern_at, extern_at + 1):
            return None
        operand = _extern_operand(words, extern_at, available, producer, primary, roles)
        if operand is None or available[roster[0]] != operand[1]:
            return None
        row[3]["extern"] = operand
    return row


def _symlink_source(row, producer, tables, join):
    # Defer this additional walk until every previous tier has been priced.
    # A short final quote cannot displace a captured cohort or earlier proof.
    try:
        cli = row[3].get("cli")
        join.debit("cli_source" if cli else "bootstrap_source", 4)
        output = cli["root"][1] if cli else row[3]["bootstrap"][1]
        expected = CLI_SOURCE if cli else _BOOTSTRAP_DIR + "private/process_wrapper.sh"
        source, = graph.input_artifact_ids(producer[output], tables["depSetOfFiles"], tables["artifacts"],
                                           join.debit, limit=1)
        return source not in producer and join.coordinate(tables, source) == (expected, False)
    except (KeyError, TypeError, ValueError):
        return False


_CARGO_WRAPPER_POSITIONS = (2, 4, 6, 8, 10, 18, 20, 22)
_SCRIPT_ENV_POSITIONS = (2, 4, 6, 8, 16, 18, 20)


def _cargo_script_paths(words, positions):
    env, search, flags, link, out, _, _ = positions[-7:]
    return (words[env].endswith(".env") and words[search].endswith(".linksearchpaths")
            and words[flags].endswith(".flags") and words[link].endswith(".linkflags")
            and not any(c in words[at] for at in (env, search, flags, link, out) for c in ("\\", "\r", "\n")))


def _cargo_wrapper_ids(words, available, producer, tables, *, script_env_only=False):
    # The wrapper grammar is already authenticated. Check only the fixed
    # process_wrapper_flags slots and delimiter from pinned rustc.bzl.
    positions = _SCRIPT_ENV_POSITIONS if script_env_only else _CARGO_WRAPPER_POSITIONS
    env_count = 1 if script_env_only else 2
    literals = positions[-4] + 1
    out, first, last = positions[-3:]
    if (len(words) <= last + 1 or words[last + 1] != "--"
            or words[1:literals:2] != ["--env-file"] * env_count + ["--arg-file"] * 3
            or words[literals:out - 1] != _WRAPPER_SUBSTITUTIONS or words[out - 1] != "--out-dir"
            or words[first - 1] != "--subst" or words[last - 1] != "--subst"):
        return None
    try:
        # The charged broad/narrow membership join has already checked every
        # ID, bounded the paths, and rejected ambiguous names or kinds.
        files = tuple(available[(words[i], False)] for i in positions[:-3])
        directory = words[out]
        tree = available[(directory, True)]
        if (len(set(files)) != len(files) or "%" in directory or "=" in directory
                or words[first] != directory + "=" + directory or words[last] != words[first]):
            return None
        if not script_env_only:
            _sole_file(files[0], "ExtractCargoTomlEnvVars", producer, tables)
        elif not _cargo_script_paths(words, positions):
            return None
        script = _cargo_tree_producer(tree, producer)
        if any(producer[file] is not script for file in files[-4:]):
            return None
        return (*files, tree, tree, tree)
    except (KeyError, TypeError, ValueError):
        return None


def _cargo_wrapper_pairs(ids):
    positions = _SCRIPT_ENV_POSITIONS if len(ids) == 7 else _CARGO_WRAPPER_POSITIONS
    return list(zip(positions, ids, strict=True))


class _LinkedRows:
    """Atomic ordered projections in admission order, after the plain and Cargo rows."""

    (SINGLE, TREES, MULTI, ARG, TWO_ARGS, MANY_ARGS, CARGO_LINK,
     PROC_MACRO, CARGO_PROC_MACRO, SCRIPT_ENV, WINDOW_LINKS, BOOTSTRAP,
     WIDE_LINK, WIDE_CARGO, LONG_ARGS, CLI) = range(16)

    def __init__(self, enabled, wide_search=False, long_args=False):
        last = self.CLI if long_args else self.WIDE_CARGO if wide_search else self.BOOTSTRAP
        self.rows = [[] for _ in range(last + 1)] if enabled else []
        self.wire = [0] * len(self.rows)
        self.discard()

    def begin(self):
        self.pending = [[] for _ in self.rows]
        self.pending_wire = [0] * len(self.rows)

    def discard(self):
        self.pending = []
        self.pending_wire = []

    def accepts(self, tier):
        return tier < len(self.pending)

    @classmethod
    def block_tier(cls, arg_count):
        return (cls.MULTI, cls.ARG, cls.TWO_ARGS)[arg_count] if arg_count < 3 else cls.MANY_ARGS

    def stage(self, offers, ordered_bytes, room, limit):
        # An unretainable base row never consumes earlier cohorts' scratch.
        if room < 0:
            self.discard()
            return
        for tier, size, _ in offers:
            self.pending_wire[tier] += size
        # All new rows include one comma. Only the first in an empty list
        # can reclaim that byte, regardless of its cohort or projection.
        room += int(not ordered_bytes)
        scratch = limit - ordered_bytes
        for tier, retained in enumerate(self.wire):
            if self.accepts(tier):
                if retained + self.pending_wire[tier] > room:
                    del self.pending[tier:]
                    del self.pending_wire[tier:]
                else:
                    retained += self.pending_wire[tier]
            room -= retained
            scratch -= retained
            if scratch < 0:
                # A later high-priority row can need the space even if its
                # cohort ultimately fails. Release whole lower projections.
                del self.pending[tier:]
                del self.pending_wire[tier:]
                del self.rows[tier:]
                del self.wire[tier:]
                break
        for tier, _, item in offers:
            if self.accepts(tier):
                self.pending[tier].append(item)

    def commit(self):
        del self.rows[len(self.pending):]
        del self.wire[len(self.pending):]
        for tier, batch in enumerate(self.pending):
            self.rows[tier].extend(batch)
            self.wire[tier] += self.pending_wire[tier]

    def append_to(self, ordered, room, symlink_source):
        credit = int(not ordered)
        size = 0
        for tier, rows in enumerate(self.rows):
            if size + self.wire[tier] > room + credit:
                break
            if tier == self.BOOTSTRAP and not all(symlink_source(row) for row in rows):
                break
            if tier == self.CLI and rows and (len(rows) != 1 or not symlink_source(rows[0][0])):
                break
            size += self.wire[tier]
            if tier == self.TREES:
                # Only apply upgrades after pricing every earlier offer,
                # including the prefix, refusal markers and Cargo wrappers.
                for row, trees in rows:
                    row[3]["trees"] = trees
                    if row[3]["env"] is None:
                        ordered.append(row)
            elif tier == self.SCRIPT_ENV:
                for row, ids in rows:
                    row[3] = _cargo_wrapper_pairs(ids)
            elif tier in (self.LONG_ARGS, self.CLI):
                # The cache parser had no roles for these commands. Replace
                # only the charged open words, together with the full proof.
                for row, raw, roles in rows:
                    raw[6][4][2] -= len(roles)
                    raw[7] = roles
                    ordered.append(row)
            else:
                ordered.extend(rows)
        return max(0, size - credit)


class RustcFamilyCaptureRefusal(ValueError):
    """A fixed source-owned capture refusal, safe for a bounded host marker."""


RUSTC_CAPTURE_REFUSALS = frozenset((
    "scope", "release_digest", "roster_shape", "empty_family", "wire_bound",
    "primary_id", "primary_membership", "primary_ambiguity",
    "producer_ambiguity", "producer_bound", "action_identity_ambiguity",
))


def capture_rustc(root, bazel_base, run_bazel, startup, common, release, release_sha256,
                  edge_tools, *, max_wire, observe_roster=None, observe_progress=None,
                  observe_capture=None, prior_prefix_count=None, observe_prefix=None, ordered_words=False,
                  cohort_window=None, wide_search=False, long_args=False):
    """One held Stage0 base, complete broad roster, bounded compact cohorts.

    Refused cohorts admit no partial rows. The full original primary roster
    remains in the report, including every action not captured within the cap.
    An ordered window retains the same control prefix and then visits
    zero-based cohorts [start, stop) in the original owner order. A wide
    window requests only old prefix controls and wide link groups. Optional
    long argument proofs carry their own raw role upgrades in the last tier.
    """
    def phase(name):
        if observe_progress is not None:
            observe_progress(name)

    phase("scope")
    if (type(ordered_words) is not bool or ordered_words and prior_prefix_count is None
            or type(wide_search) is not bool or wide_search and cohort_window is None
            or type(long_args) is not bool or long_args and not wide_search):
        raise RustcFamilyCaptureRefusal("scope")
    if cohort_window is not None and (
            not ordered_words or type(cohort_window) is not tuple or len(cohort_window) != 2
            or any(type(n) is not int for n in cohort_window)
            or not 0 < cohort_window[0] < cohort_window[1] <= graph.ACTION_LIMIT):
        raise RustcFamilyCaptureRefusal("scope")
    if (release != root/"release-edges.json" or [w for w in startup if w.startswith("--output_base=")] != [f"--output_base={bazel_base}"]
            or any(common.count(flag) != 1 for flag in edge_tools["EDGE_CONFIGURATION_FLAGS"])
            or edge_tools["MAX_EDGE_GRAPH_BYTES"] != graph.CAPTURE_BYTES):
        raise RustcFamilyCaptureRefusal("scope")
    phase("release_graph")
    data = edge_tools["read_file"](release, graph.CAPTURE_BYTES)
    if hashlib.sha256(data).hexdigest() != release_sha256:
        raise RustcFamilyCaptureRefusal("release_digest")
    broad = graph._json(data, graph.CAPTURE_BYTES)
    del data
    join = FamilyGraphJoin(census=observe_capture is not None, wide_search=wide_search, long_args=long_args)
    actions = graph.rows(broad, "actions")
    phase("roster")
    if not 0 < len(actions) <= graph.ACTION_LIMIT:
        raise RustcFamilyCaptureRefusal("roster_shape")
    # Establish the denominator from every ordinary broad action before any
    # optional graph table, primary identity, output width, or narrow query.
    # An absent family is an exact zero, not evidence of an omitted row.
    roster = {family:0 for family in RUSTC_FAMILIES}
    join.debit("roster", len(actions))
    for action in actions:
        if type(action) is not dict or type(action.get("mnemonic")) is not str or not action["mnemonic"]:
            raise RustcFamilyCaptureRefusal("roster_shape")
        family = action["mnemonic"]
        if family in roster:
            roster[family] += 1
    if observe_roster is not None:
        observe_roster(dict(roster))
    if not sum(roster.values()):
        raise RustcFamilyCaptureRefusal("empty_family")
    if type(max_wire) is not int or not 0 < max_wire <= MAX_SIDECAR:
        raise RustcFamilyCaptureRefusal("wire_bound")
    if prior_prefix_count is not None and (type(prior_prefix_count) is not int or not 0 < prior_prefix_count <= 127):
        raise RustcFamilyCaptureRefusal("wire_bound")

    phase("primaries")
    candidates, producer, all_rows = {}, {}, []
    primaries = set()
    join.debit("primary_roster", len(actions))
    for action in actions:
        family = action["mnemonic"]
        if family not in roster:
            continue
        try:
            primary = graph.graph_id(action["primaryOutputId"])
        except (KeyError, ValueError, TypeError):
            raise RustcFamilyCaptureRefusal("primary_id") from None
        outputs = graph.rows(action, "outputIds")
        if not 0 < len(outputs) <= graph.OUTPUT_LIMIT:
            raise RustcFamilyCaptureRefusal("primary_membership")
        # A wide declaration remains in the complete primary roster. The
        # existing per-action identity codec independently refuses it later.
        join.debit("primary_membership", len(outputs))
        if outputs.count(primary) != 1:
            raise RustcFamilyCaptureRefusal("primary_membership")
        if primary in primaries:
            raise RustcFamilyCaptureRefusal("primary_ambiguity")
        primaries.add(primary)
        all_rows.append([primary, family])
    phase("tables")
    tables = join.tables(broad)
    # Share the six immutable indexes. One-time output identities must not
    # fill the path cache needed by inputs across narrow query cohorts.
    candidate_tables = tables.copy()
    join.enable_path_cache(tables)
    tables["sysroot_outputs"] = {}
    phase("producer_index")
    for action in actions:
        for raw in graph.rows(action, "outputIds"):
            join.debit("producer", 1)
            raw = graph.graph_id(raw)
            join.index_sysroot_output(tables, raw)
            if raw in producer:
                # Preserve the broad edge collector's only admitted duplicate:
                # identical repeated singleton Symlink, never a Rustc action.
                if (action["mnemonic"] == "Symlink" and graph.rows(action,"outputIds") == [raw]
                        and action.get("primaryOutputId") == raw and not graph.flag(tables["artifacts"][raw],"isTreeArtifact")
                        and producer[raw] == action):
                    continue
                raise RustcFamilyCaptureRefusal("producer_ambiguity")
            if len(producer) == graph.OUTPUT_LIMIT:
                raise RustcFamilyCaptureRefusal("producer_bound")
            producer[raw] = action
    # Quote declarations first. Walk the primary roster in original order,
    # charging the complete path for every candidate output.
    join.debit("candidate", len(all_rows))
    for primary, _ in all_rows:
        action = producer[primary]
        try:
            key = join.identity(candidate_tables, action, RUSTC_FAMILIES)
        except ValueError:
            if join.work == 0:
                raise
            continue  # unsupported actual row remains explicit in the full roster
        if key in candidates:
            raise RustcFamilyCaptureRefusal("action_identity_ambiguity")
        candidates[key] = action
    del candidate_tables
    report = {"version":1, "scope":"bazel_rustc_family_logical_words", "release_graph_sha256":release_sha256,
              "roster":roster, "all":sorted(all_rows), "actions":[], "cohorts":[]}
    # Reserve the optional first-whole-cohort prefix from the existing wire.
    prefix_ids = [] if prior_prefix_count is not None else None
    prefix_wire = 0 if prior_prefix_count is None else prior_prefix_count * 11 + 16
    if prior_prefix_count is not None:
        report["version"] = 2
        report["prior_prefix"] = None
    if ordered_words:
        report["version"] = 3
        report["ordered"] = []
        # The legacy prefix reserve has 16 bytes beyond 11 per u32 ID.
        # Spend its slack on the empty field to keep the v2 cohort frontier.
        prefix_wire -= len(b',"ordered":[]')
    ordered_active = ordered_words
    ordered_wire = 0
    wrapper_offers = []
    linked = _LinkedRows(ordered_words, wide_search, long_args)
    def encode(value):
        return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
    # Bound aggregate materialized compact wire before appending each cohort.
    phase("wire")
    wire = len(encode(report))
    if wire + prefix_wire > max_wire:
        raise RustcFamilyCaptureRefusal("wire_bound")

    def ordered_room():
        # The legacy quote includes a leading comma in each nonempty list.
        # Use the exact envelope for the optional payload without changing
        # the existing cohort or prior-prefix admission rules.
        base = wire - bool(report["actions"]) - bool(report["cohorts"])
        return max_wire - base - ordered_wire

    phase("cohorts")
    stop, queries, refusal_stage = "cohorts_complete", 0, None
    cohorts = rustc_cohorts(candidates)
    if cohort_window is not None:
        cohorts = _rustc_window(cohorts, prior_prefix_count, cohort_window)
    for keys in cohorts:
        if cohort_window is not None and prefix_ids is None:
            stop = "prefix_refused"
            break
        if len(report["cohorts"]) == MAX_RUSTC_COHORTS:
            stop = "cohort_bound"
            break
        if join.work == 0:
            stop = "work_bound"
            break
        if len(keys) > MAX_RUSTC_COHORT_ROWS:
            marker = [len(keys), 0, "owner_bound"]
            if prefix_ids is not None and len(prefix_ids) < prior_prefix_count:
                prefix_ids = None
            if wire + len(encode(marker)) + 1 + prefix_wire > max_wire:
                stop = "wire_bound"
                break
            report["cohorts"].append(marker)
            wire += len(encode(marker)) + 1
            continue
        try:
            queries += 1
            selected = run_bazel([*startup, "aquery", rustc_cohort_query(keys, edge_tools["TARGET"]), "--output=jsonproto",
                                  "--consistent_labels", "--include_artifacts", "--include_commandline", *common], 210, limit=graph.CAPTURE_BYTES)
        except DiskGrowthExceeded:
            raise
        except (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired, subprocess.CalledProcessError):
            # Do not repeat a query/transport failure across different owners.
            # All unattempted coordinates stay in the exact broad denominator.
            stop, refusal_stage = "query_refused", "query"
            marker = [len(keys), 0, "query_refused"]
            added = len(encode(marker))+1
            if prefix_ids is not None and len(prefix_ids) < prior_prefix_count:
                prefix_ids = None
            if wire + added + prefix_wire <= max_wire:
                report["cohorts"].append(marker)
                wire += added
            break
        try:
            cohort_stage = "decode"
            narrow = graph._json(selected, graph.CAPTURE_BYTES)
            nt = join.tables(narrow)
            join.enable_path_cache(nt)
            linked.begin()
            memo = ExactInputMembershipMemo(join, tables, nt, producer if linked.accepts(linked.MULTI) else None)
            cohort_stage = "identity"
            expected = set(keys)
            rows = []
            ordered_rows = [] if ordered_active else None
            cohort_wrappers = []
            cohort_wire = 0
            narrow_actions = graph.rows(narrow, "actions")
            if len(narrow_actions) != len(expected):
                raise ValueError("Rustc family cohort roster")
            for action in narrow_actions:
                cohort_stage = "identity"
                key = join.identity(nt, action, RUSTC_FAMILIES)
                if key not in expected:
                    raise ValueError("Rustc family cohort identity")
                expected.remove(key)
                previous = candidates[key]
                cohort_stage = "membership"
                # Release the borrowed map before the memo can drain it.
                available = None
                available = memo.members(previous, action)
                cohort_stage = "words"
                words = graph.rows(action, "arguments")
                if len(words) > graph.MAX_ARGV:
                    raise ValueError("Rustc family word bound")
                # Classify during the existing charged word walk. The source
                # and optional env operand use indexed lookups on these same
                # inputs. No second scan may spend a later row's allowance.
                eligible = ordered_rows is not None and key[0] == "Rustc"
                prefix = True
                env_position = None
                extern_at = search_at = after = None
                allow_extern = linked.accepts(linked.SINGLE)
                arg_count = 0
                proc_macro = modern_edition = None
                proc_macro_extern = False
                standalone_at = None
                allow_standalone = linked.accepts(linked.PROC_MACRO)
                cargo_crate_name = None
                out_dir = False
                suffix = cohort_window is not None and prefix_ids is not None and len(prefix_ids) == prior_prefix_count
                window_links = (suffix or wide_search) and linked.accepts(linked.WINDOW_LINKS)
                bootstrap = (not wide_search and window_links and linked.accepts(linked.BOOTSTRAP)
                             and len(words) > 3 and words[1] == "--")
                for i, word in enumerate(words):
                    if type(word) is not str:
                        raise ValueError("Rustc family word type")
                    join.debit("word", 1 + len(word.encode("utf-8"))//256)
                    if not eligible:
                        continue
                    if bootstrap and not prefix and word in graph.PREFIX_OPTIONS:
                        bootstrap = False
                    # Pinned rustc.bzl:1355–1360 appends two literal words
                    # after the mapper batches, which may both be empty.
                    # Neither word is a File role. Keep both hashes exact.
                    if word == "--extern":
                        if proc_macro_extern or i + 1 >= len(words) or words[i + 1] != "proc_macro":
                            eligible = False
                        elif search_at is not None:
                            if (i != after or arg_count < 2
                                    and not (window_links and arg_count == 1 and env_position is None)):
                                eligible = False
                        elif prefix or not (proc_macro and modern_edition):
                            eligible = False
                        elif env_position == 2 and not arg_count:
                            standalone_at = i
                        elif (env_position == 0 and arg_count == 3
                              and cohort_window is not None and prefix_ids is not None
                              and len(prefix_ids) == prior_prefix_count and linked.accepts(linked.CARGO_PROC_MACRO)):
                            # Keep the default capture and the entire control prefix unchanged.
                            standalone_at = i
                        else:
                            eligible = False
                        proc_macro_extern = True
                    elif not prefix and env_position == 0 and (word == "--crate-name" or word.startswith("--crate-name=")):
                        cargo_crate_name = cargo_crate_name is None and i == 26 and len(word) > len("--crate-name=")
                    elif not prefix and word.startswith("--crate-type="):
                        if proc_macro is not None or modern_edition is not None or extern_at is not None:
                            window_links = False
                        proc_macro = proc_macro is None and extern_at is None and word == "--crate-type=proc-macro"
                    elif not prefix and word.startswith("--edition="):
                        if modern_edition is not None or extern_at is not None:
                            window_links = False
                        modern_edition = (modern_edition is None and extern_at is None
                                          and word in ("--edition=2018", "--edition=2021", "--edition=2024"))
                    elif not prefix and (word == "--" or word == "proc_macro" and words[i - 1] != "--extern"):
                        window_links = False
                    elif (word.startswith("-L=dependency=")
                            or i and words[i - 1] == "-L" and word.startswith("dependency=")):
                        eligible = False
                    elif word.startswith(("--extern=", "-Ldependency=")):
                        if prefix or after is not None and after != i:
                            eligible = False
                        elif word.startswith("--extern="):
                            if search_at is not None:
                                eligible = False
                            elif extern_at is None:
                                extern_at = i
                        elif extern_at is None:
                            eligible = False
                        elif search_at is None:
                            search_at = i
                        after = i + 1
                    elif word == "--arg-file":
                        # Two environment Files reserve the local Cargo form.
                        # Its complete prefix is checked after the charged walk.
                        first = 5 if env_position == 0 else 1 + (env_position or 0)
                        tier = linked.CARGO_LINK if env_position == 0 else linked.block_tier(arg_count + 1)
                        limit = MAX_LONG_ARGS if long_args and env_position is None else graph.MAX_OPERANDS
                        if (prefix and arg_count < limit and i == first + 2 * arg_count
                                and linked.accepts(tier)):
                            arg_count += 1
                        else:
                            allow_extern = False
                    elif not prefix and (word in ("--out-dir", "--subst") or word.startswith("--subst=")):
                        allow_standalone = False
                        if env_position == 0:
                            allow_extern = False
                    elif not prefix and word in ("--crate-type", "--edition"):
                        allow_standalone = False
                    elif (word.startswith(("--arg-file=", "--env-file="))
                            or word == "--env-file" and not (prefix and i % 2 == 1)):
                        allow_extern = False
                    elif prefix and i % 2 == 1:
                        if word == "--":
                            prefix = False
                        elif word == "--env-file":
                            env_position = i + 1 if env_position is None else 0
                        elif word == "--out-dir":
                            out_dir = True
                if proc_macro_extern and not (proc_macro and modern_edition):
                    eligible = False
                if standalone_at is not None and (not allow_standalone or not allow_extern or extern_at is not None):
                    eligible = False
                direct_count = search_count = 0
                # Classify only after the paid word walk. The supplemental
                # window can add wide rows in the prefix itself. It must
                # never repeat an ordinary suffix proof from another pass.
                wide = wide_search and search_at is not None and after - search_at > MAX_RUSTC_SEARCH
                long = long_args and wide and arg_count > graph.MAX_OPERANDS
                cli = long and after - search_at == CLI_SEARCH
                if wide_search and not wide:
                    window_links = False
                    if suffix:
                        eligible = False
                script_link = window_links and env_position == 2 and arg_count >= 3 and out_dir
                cargo_link = extern_at is not None and (env_position == 0 or script_link)
                if extern_at is not None:
                    if (search_at is None or not allow_extern or cargo_link and
                            (arg_count < 3 or proc_macro_extern and (not window_links or script_link))):
                        eligible = False
                    else:
                        direct_count, search_count = search_at - extern_at, after - search_at
                        if long:
                            wide_tier = linked.CLI if cli else linked.LONG_ARGS
                            if (not linked.accepts(wide_tier) or not window_links or env_position is not None
                                    or out_dir or not 1 <= direct_count <= MAX_LONG_DIRECT):
                                eligible = False
                            elif cli:
                                if (arg_count != 39 or len(words) != 510 or extern_at != 224
                                        or direct_count != 1 or proc_macro_extern):
                                    eligible = False
                            elif not MAX_WIDE_SEARCH < search_count <= MAX_LONG_SEARCH:
                                eligible = False
                        elif wide:
                            wide_tier = linked.WIDE_CARGO if cargo_link else linked.WIDE_LINK
                            if (not linked.accepts(wide_tier) or not window_links or env_position == 0
                                    or not 3 <= arg_count <= graph.MAX_OPERANDS
                                    or not 1 <= direct_count <= MAX_WIDE_DIRECT or search_count > MAX_WIDE_SEARCH):
                                eligible = False
                        elif (not 1 <= direct_count <= search_count <= MAX_RUSTC_SEARCH
                                or search_count > 1 and not linked.accepts(linked.MULTI)):
                            eligible = False
                primary = graph.graph_id(previous["primaryOutputId"])
                join.debit("sysroot_pair", 2)
                offer = None
                if not eligible:
                    roles = rustc_roles(words, primary, key[7][0], available, producer, tables)
                else:
                    offer = []
                    roles = rustc_roles(words, primary, key[7][0], available, producer, tables,
                                        observe_ordered=offer.append, bootstrap=bootstrap, long=long)
                raw_roles = [] if long else roles
                summary = rustc_word_summary(words, raw_roles)
                rows.append([primary, key[0], key[2], key[3], key[6], key[9], summary, raw_roles])
                # The unextended raw projection has no roles above the cache
                # operand bound. Only other-open positions may change, so its
                # raw and literal commitments remain exact without a rescan.
                if long and offer and any(rustc_literal(words[at]) or words[at].startswith(("--extern=", "-Ldependency="))
                                          for at, *_ in roles):
                    offer = None
                cli_root = None
                if cli and offer:
                    if offer[0][:2] == (189, 509):
                        cli_root = _cli_root(key, previous, words, roles, available, producer, tables)
                    if cli_root is None:
                        offer = None
                if offer and summary[4][:2] == [direct_count, search_count]:
                    if bootstrap and roles[0][1] == "compiler":
                        if (window_links and allow_extern and allow_standalone and not proc_macro_extern
                                and direct_count == search_count <= 1):
                            ordered = _bootstrap_ordered(offer[0], primary, key[7][0], words, roles, available,
                                                         producer, tables, memo.rustc_inputs, extern_at)
                            if ordered is not None:
                                quote = len(ordered[1]) + len(encode([primary, "", ordered[2], ordered[3]]))
                                linked.stage([(linked.BOOTSTRAP, quote + 1, ordered)], ordered_wire + cohort_wire,
                                             ordered_room() - cohort_wire, max_wire)
                        offer = ordered = None
                        continue
                    # Wrappers with link arguments require a complete dependency
                    # roster even when only one directory is searched.
                    if extern_at is None:
                        arg_count = 0
                    # A bare singleton still owes the whole dependency roster.
                    # Three literal substitutions put its delimiter at seven.
                    bare = env_position is None and search_count == 1 and not arg_count and offer[0][0] == 7
                    blocks = search_count > 1 or arg_count > 0 or bare
                    # The original two-env Cargo bundle has one substitution
                    # per search File and the final local repeat.
                    window_row = (wide or bare or env_position is None and arg_count == 1
                                  or cargo_link and (script_link or proc_macro_extern or offer[0][0] != 11 + 4 * arg_count))
                    if window_row and proc_macro_extern:
                        # rustc.bzl:1169–1171 emits root, name, then type.
                        type_at = offer[0][0] + 4
                        window_links = window_links and type_at < extern_at and words[type_at] == "--crate-type=proc-macro"
                    trees = None
                    if extern_at is not None and not cargo_link and linked.accepts(linked.TREES):
                        trees = _extern_trees(words, offer[0][0], env_position, available, producer,
                                              allow_empty=not arg_count and blocks, arg_count=arg_count, cli=cli)
                    ordered = _ordered_word_row(offer[0], primary, words, roles, available, producer, tables,
                                                2 if cargo_link else env_position, None if blocks else extern_at, trees,
                                                cli_root=cli_root)
                    if standalone_at is not None and ordered is not None:
                        # rustc.bzl:1169–1171 puts the joined Source before the
                        # crate name and type. The literal pair precedes sysroot.
                        delimiter, sysroot = offer[0][:2]
                        if (words[delimiter + 2].startswith(("--crate-type=", "--edition="))
                                or sysroot != standalone_at + 2):
                            ordered = None
                        elif env_position == 0:
                            ids = _cargo_wrapper_ids(words, available, producer, tables)
                            if (delimiter != 23 or ids is None or not cargo_crate_name or standalone_at < 29
                                    or words[27] != "--crate-type=proc-macro"
                                    or not _cargo_script_paths(words, _CARGO_WRAPPER_POSITIONS)):
                                ordered = None
                            else:
                                ordered[3] = _cargo_wrapper_pairs(ids)
                        elif delimiter != 9 or words[3:9] != _WRAPPER_SUBSTITUTIONS or ordered[3] is None:
                            ordered = None
                    if blocks and ordered is not None:
                        if (not cargo_link and trees is None or extern_at <= offer[0][0] + 2
                                or env_position is not None and ordered[3] is None and not script_link
                                or window_row and (not window_links or not allow_standalone
                                                   or bool(proc_macro) != proc_macro_extern)):
                            ordered = None
                        else:
                            ordered = _extern_blocks(ordered, words, roles, available, producer, memo.rustc_inputs,
                                                     trees, extern_at, search_at, after, arg_count=arg_count,
                                                     cargo_end=offer[0][0] if cargo_link else None,
                                                     cli_root=cli_root, tables=tables)
                        trees = None  # Already included in the complete block.
                    if ordered is not None:
                        # The hexadecimal payload is already materialized for
                        # primary roles. Quote it without a second large encode.
                        quote = len(ordered[1]) + len(encode([primary, "", ordered[2], ordered[3]]))
                        additions = []
                        if standalone_at is not None:
                            tier = linked.CARGO_PROC_MACRO if env_position == 0 else linked.PROC_MACRO
                            additions.append((tier, quote + 1, ordered))
                        elif long:
                            opened = summary[4][2]
                            extra = len(encode(roles)) - len(b"[]") + len(str(opened - len(roles))) - len(str(opened))
                            additions.append((wide_tier, quote + 1 + extra, (ordered, rows[-1], roles)))
                        elif wide:
                            additions.append((wide_tier, quote + 1, ordered))
                        elif window_row:
                            additions.append((linked.WINDOW_LINKS, quote + 1, ordered))
                        elif blocks:
                            tier = linked.CARGO_LINK if cargo_link else linked.block_tier(arg_count)
                            additions.append((tier, quote + 1, ordered))
                        elif extern_at is not None:
                            # A tree upgrade shares the original singleton row.
                            # With no env, its full row belongs to the tree tier.
                            if env_position is not None:
                                additions.append((linked.SINGLE, quote + 1, ordered))
                            if trees is not None:
                                extra = len(b',"trees":') + len(encode(trees))
                                if env_position is None:
                                    extra += quote + 1
                                additions.append((linked.TREES, extra, (ordered, trees)))
                        else:
                            cohort_wire += quote + bool(ordered_wire or cohort_wire)
                            if cohort_wire <= ordered_room():
                                ordered_rows.append(ordered)
                                if env_position == 0:
                                    ids = _cargo_wrapper_ids(words, available, producer, tables)
                                    if ids is not None:
                                        cohort_wrappers.append((ordered, ids))
                                elif (env_position == 2 and ordered[3] is None and offer[0][0] == 21
                                      and allow_extern and allow_standalone and linked.accepts(linked.SCRIPT_ENV)
                                      and cohort_window is not None and prefix_ids is not None
                                      and len(prefix_ids) == prior_prefix_count):
                                    # rustc.bzl:850–854 permits the script's env as the only env.
                                    # Keep the admitted raw row even if the final upgrade cannot fit.
                                    ids = _cargo_wrapper_ids(words, available, producer, tables, script_env_only=True)
                                    if ids is not None:
                                        extra = len(encode(_cargo_wrapper_pairs(ids))) - len(b"null")
                                        additions.append((linked.SCRIPT_ENV, extra, (ordered, ids)))
                            else:
                                ordered_rows = None
                                cohort_wrappers.clear()
                        linked.stage(additions, ordered_wire + cohort_wire, ordered_room() - cohort_wire, max_wire)
                        additions = None
                    ordered = trees = None
                offer = None
            if expected:
                raise ValueError("Rustc family cohort missing rows")
            marker = [len(keys),len(rows),hashlib.sha256(selected).hexdigest()]
            added = len(encode(marker))+1+sum(len(encode(row))+1 for row in rows)
            if wire + added + prefix_wire > max_wire:
                stop = "wire_bound"
                break
            if prefix_ids is not None and len(prefix_ids) < prior_prefix_count:
                if len(prefix_ids) + len(rows) > prior_prefix_count:
                    prefix_ids = None
                else:
                    prefix_ids.extend(row[0] for row in rows)
            report["cohorts"].append(marker)
            report["actions"].extend(rows)
            wire += added
            if ordered_active:
                # Supplemental evidence is all-or-nothing and never displaces
                # a legacy cohort. A refused cohort commits neither projection.
                if ordered_rows is None:
                    ordered_active = False
                    report["ordered"].clear()
                    wrapper_offers.clear()
                    ordered_wire = 0
                else:
                    report["ordered"].extend(ordered_rows)
                    wrapper_offers.extend(cohort_wrappers)
                    ordered_wire += cohort_wire
                linked.commit()
        except DiskGrowthExceeded:
            raise
        except (ValueError, KeyError, TypeError, RecursionError, RuntimeError, subprocess.TimeoutExpired, subprocess.CalledProcessError):
            refusal_stage = cohort_stage
            marker = [len(keys), 0, "work_bound" if join.work == 0 else "cohort_refused"]
            added = len(encode(marker))+1
            if prefix_ids is not None and len(prefix_ids) < prior_prefix_count:
                prefix_ids = None
            if wire + added + prefix_wire > max_wire:
                stop = "wire_bound"
                break
            report["cohorts"].append(marker)
            wire += added
            if join.work == 0:
                stop = "work_bound"
                break
        finally:
            # No raw narrow capture, word array or graph-local table survives to the next cohort.
            selected = narrow = nt = narrow_actions = rows = available = words = word = action = roles = raw_roles = memo = None
            linked.discard()
            ordered_rows = cohort_wrappers = offer = ordered = trees = additions = None
    phase("serialize")
    report["actions"].sort(key=lambda row: row[0])
    if prefix_ids is not None and len(prefix_ids) == prior_prefix_count:
        prefix_ids.sort()
        report["prior_prefix"] = prefix_ids
        wire += len(encode(prefix_ids)) - len(b"null")
    if observe_prefix is not None:
        observe_prefix(None if report.get("prior_prefix") is None else tuple(report["prior_prefix"]))
    if ordered_words:
        # A later refusal marker also consumes the shared envelope.
        if ordered_room() < 0:
            report["ordered"].clear()
            wrapper_offers.clear()
        else:
            extra = sum(len(encode(_cargo_wrapper_pairs(ids))) - len(b"null") for _, ids in wrapper_offers)
            if extra <= ordered_room():
                for row, ids in wrapper_offers:
                    row[3] = _cargo_wrapper_pairs(ids)
                wire += extra
            wire += linked.append_to(report["ordered"], ordered_room(),
                                     lambda row: _symlink_source(row, producer, tables, join))
            report["ordered"].sort(key=lambda row: row[0])
            wire += ordered_wire
        linked = None
    result = encode(report)
    if len(result) > max_wire or len(result) > wire:
        raise RustcFamilyCaptureRefusal("wire_bound")
    if observe_capture is not None:
        observe_capture({
            "phase": "serialize", "stop": stop, "last_refusal_stage": refusal_stage,
            "candidates": len(candidates), "query_attempts": queries, "cohorts": len(report["cohorts"]),
            "attempted": sum(row[0] for row in report["cohorts"]),
            "captured": len(report["actions"]), "wire": [len(result), max_wire],
            "work": [graph.RUST_WORK_LIMIT, join.work, join.spent, join.exhausted],
            "cache_hits": join.cache_hits,
        })
    return result
