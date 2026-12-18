"""Exact narrow command-family join to the held Stage 0 release edge graph."""

import hashlib
import json
import re
import subprocess

from tools.v2_oracle_lib.bounded_process import DiskGrowthExceeded

from tools.v2_oracle import bootstrap_cache_rustc_graph as graph

FAMILIES = ("CargoBuildScriptRun", "CppCompile")
MAX_SIDECAR = 4 << 20


class FamilyGraphJoin:
    def __init__(self):
        self.work = graph.RUST_WORK_LIMIT

    def debit(self, _category, count):
        if count > self.work:
            self.work = 0
            raise ValueError("family command graph work")
        self.work -= count

    @staticmethod
    def tables(raw):
        return {table: graph.index(raw, table) for table in (
            "targets", "configuration", "artifacts", "pathFragments", "depSetOfFiles", "ruleClasses")}

    def path(self, t, artifact):
        cache = t.get("path_cache")
        if cache is not None and artifact in cache:
            self.debit("path", 1)
            return cache[artifact]
        value = "/".join(graph.artifact_components(t["artifacts"][artifact], t["pathFragments"], self.debit, "path")[0])
        if cache is not None:
            # Independent bounded memo of graph-local exact path strings.
            quote = len(value.encode("utf-8")) + 128
            if len(cache) < 4096 and quote <= t["path_cache_left"]:
                cache[artifact] = value
                t["path_cache_left"] -= quote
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

    def memberships(self, t, action, *, with_ids=False, bounded=False):
        ids = graph.input_artifact_ids(action,t["depSetOfFiles"],t["artifacts"],self.debit,limit=8192 if bounded else graph.MEMBERSHIP_LIMIT)
        remaining = MAX_SIDECAR
        members = {} if with_ids else set()
        for artifact in ids:
            self.debit("membership",1)
            row = self.coordinate(t,artifact)
            if bounded:
                remaining -= len(row[0].encode("utf-8")) + 128
                if remaining < 0:
                    raise ValueError("Rustc family membership scratch bound")
            if row in members:
                raise ValueError("family command ambiguous input")
            if with_ids:
                members[row] = artifact
            else:
                members.add(row)
        if len({name for name,_ in members})!=len(members):
            raise ValueError("family command ambiguous input kind")
        return members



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


def rustc_roles(words, primary, primary_path, available, producer, broad_tables):
    # Pin the existing process-wrapper CLI, exact broad File IDs, and actual
    # producer family. Unknown launch forms still contribute raw/literal evidence.
    import hashlib
    try:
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
    compiler = words[delimiter + 1]
    compiler_id = available.get((compiler, False))
    compiler_action = producer.get(compiler_id)
    if compiler_action is not None and compiler_action["mnemonic"] == "ExecutableSymlink":
        roots = [word[len("--sysroot="):] for word in words[delimiter + 2:] if word.startswith("--sysroot=")]
        if len(roots) == 1 and compiler == roots[0] + "/bin/rustc" and (roots[0] + "/rust.sysroot", False) in available:
            add(delimiter + 1, "compiler", compiler_id)
    summary = graph.logical_word_row(words, primary, primary_path, delimiter, "0" * 64)
    for position, role in summary["primary_roles"]:
        add(position, role, primary)
    result.sort()
    if len(result) > 8 or len({row[0] for row in result}) != len(result):
        raise ValueError("Rustc family role roster")
    return result


class RustcFamilyCaptureRefusal(ValueError):
    """A fixed source-owned capture refusal, safe for a bounded host marker."""


RUSTC_CAPTURE_REFUSALS = frozenset((
    "scope", "release_digest", "roster_shape", "empty_family", "wire_bound",
    "primary_id", "primary_membership", "primary_ambiguity",
    "producer_ambiguity", "producer_bound", "action_identity_ambiguity",
))


def capture_rustc(root, bazel_base, run_bazel, startup, common, release, release_sha256,
                  edge_tools, *, max_wire, observe_roster=None, observe_progress=None):
    """One held Stage0 base, complete broad roster, bounded compact cohorts.

    Refused cohorts admit no partial rows. The full original primary roster
    remains in the report, including every action not captured within the cap.
    """
    def phase(name):
        if observe_progress is not None:
            observe_progress(name)

    phase("scope")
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
    join = FamilyGraphJoin()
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
    tables["path_cache"] = {}
    tables["path_cache_left"] = 256 << 10
    phase("producer_index")
    for action in actions:
        for raw in graph.rows(action, "outputIds"):
            join.debit("producer", 1)
            raw = graph.graph_id(raw)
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
        if action["mnemonic"] not in RUSTC_FAMILIES:
            continue
        try:
            key = join.identity(tables, action, RUSTC_FAMILIES)
        except ValueError:
            if join.work == 0:
                raise
            continue  # unsupported actual row remains explicit in the full roster
        if key in candidates:
            raise RustcFamilyCaptureRefusal("action_identity_ambiguity")
        candidates[key] = action
    report = {"version":1, "scope":"bazel_rustc_family_logical_words", "release_graph_sha256":release_sha256,
              "roster":roster, "all":sorted(all_rows), "actions":[], "cohorts":[]}
    def encode(value):
        return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
    # Bound aggregate materialized compact wire before appending each cohort.
    phase("wire")
    wire = len(encode(report))
    if wire > max_wire:
        raise RustcFamilyCaptureRefusal("wire_bound")
    phase("cohorts")
    for keys in rustc_cohorts(candidates):
        if len(report["cohorts"]) == MAX_RUSTC_COHORTS or join.work == 0:
            break
        if len(keys) > MAX_RUSTC_COHORT_ROWS:
            marker = [len(keys), 0, "owner_bound"]
            if wire + len(encode(marker)) + 1 > max_wire:
                break
            report["cohorts"].append(marker)
            wire += len(encode(marker)) + 1
            continue
        try:
            selected = run_bazel([*startup, "aquery", rustc_cohort_query(keys, edge_tools["TARGET"]), "--output=jsonproto",
                                  "--consistent_labels", "--include_artifacts", "--include_commandline", *common], 210, limit=graph.CAPTURE_BYTES)
        except DiskGrowthExceeded:
            raise
        except (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired, subprocess.CalledProcessError):
            # Do not repeat a query/transport failure across different owners.
            # All unattempted coordinates stay in the exact broad denominator.
            marker = [len(keys), 0, "query_refused"]
            added = len(encode(marker))+1
            if wire + added <= max_wire:
                report["cohorts"].append(marker)
                wire += added
            break
        try:
            narrow = graph._json(selected, graph.CAPTURE_BYTES)
            nt = join.tables(narrow)
            nt["path_cache"] = {}
            nt["path_cache_left"] = 256 << 10
            expected = set(keys)
            rows = []
            narrow_actions = graph.rows(narrow, "actions")
            if len(narrow_actions) != len(expected):
                raise ValueError("Rustc family cohort roster")
            for action in narrow_actions:
                key = join.identity(nt, action, RUSTC_FAMILIES)
                if key not in expected:
                    raise ValueError("Rustc family cohort identity")
                expected.remove(key)
                previous = candidates[key]
                available = join.memberships(tables, previous, with_ids=True, bounded=True)
                if available.keys() != join.memberships(nt, action, bounded=True):
                    raise ValueError("Rustc family input membership")
                words = graph.rows(action, "arguments")
                if len(words) > graph.MAX_ARGV:
                    raise ValueError("Rustc family word bound")
                for word in words:
                    if type(word) is not str:
                        raise ValueError("Rustc family word type")
                    join.debit("word", 1 + len(word.encode("utf-8"))//256)
                primary = graph.graph_id(previous["primaryOutputId"])
                roles = rustc_roles(words, primary, key[7][0], available, producer, tables)
                rows.append([primary, key[0], key[2], key[3], key[6], key[9], rustc_word_summary(words, roles), roles])
            if expected:
                raise ValueError("Rustc family cohort missing rows")
            marker = [len(keys),len(rows),hashlib.sha256(selected).hexdigest()]
            added = len(encode(marker))+1+sum(len(encode(row))+1 for row in rows)
            if wire + added > max_wire:
                break
            report["cohorts"].append(marker)
            report["actions"].extend(rows)
            wire += added
        except DiskGrowthExceeded:
            raise
        except (ValueError, KeyError, TypeError, RecursionError, RuntimeError, subprocess.TimeoutExpired, subprocess.CalledProcessError):
            marker = [len(keys), 0, "work_bound" if join.work == 0 else "cohort_refused"]
            added = len(encode(marker))+1
            if wire + added > max_wire:
                break
            report["cohorts"].append(marker)
            wire += added
        finally:
            # No raw narrow capture, word array or graph-local table survives to the next cohort.
            selected = narrow = nt = narrow_actions = rows = available = words = action = roles = None
    phase("serialize")
    report["actions"].sort(key=lambda row: row[0])
    result = encode(report)
    if len(result) > max_wire or len(result) > wire:
        raise RustcFamilyCaptureRefusal("wire_bound")
    return result
