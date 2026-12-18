"""Exact narrow command-family join to the held Stage 0 release edge graph."""

import hashlib
import json

from tools.v2_oracle import bootstrap_cache_rustc_graph as graph

FAMILIES = ("CargoBuildScriptRun", "CppCompile")
MAX_SIDECAR = 4 << 20


def decode(release, release_sha256, selected):
    if hashlib.sha256(release).hexdigest() != release_sha256:
        raise ValueError("family command release digest")
    broad = graph._json(release, graph.CAPTURE_BYTES)
    narrow = graph._json(selected, graph.CAPTURE_BYTES)
    work = graph.RUST_WORK_LIMIT

    def debit(_category, count):
        nonlocal work
        if count > work:
            raise ValueError("family command graph work")
        work -= count

    def tables(raw):
        return {table: graph.index(raw, table) for table in (
            "targets", "configuration", "artifacts", "pathFragments", "depSetOfFiles", "ruleClasses")}

    def path(t, artifact):
        return "/".join(graph.artifact_components(t["artifacts"][artifact], t["pathFragments"], debit, "path")[0])

    def coordinate(t, artifact):
        artifact = graph.graph_id(artifact)
        return path(t, artifact), graph.flag(t["artifacts"][artifact], "isTreeArtifact")

    def identity(t, action):
        target = t["targets"][graph.graph_id(action["targetId"])]
        rule = t["ruleClasses"][graph.graph_id(target["ruleClassId"])]["name"]
        config = t["configuration"][graph.graph_id(action["configurationId"])]
        family, key, checksum = action["mnemonic"], action["actionKey"], config["checksum"]
        outputs = graph.rows(action,"outputIds")
        primary = graph.graph_id(action["primaryOutputId"])
        if (family not in FAMILIES or not graph.SHA256.fullmatch(key) or not graph.SHA256.fullmatch(checksum)
                or not 0<len(outputs)<=graph.MAX_ACTION_OUTPUTS or outputs.count(primary)!=1
                or graph.rows(action,"aspectDescriptorIds") or "unresolvedSymlinkTarget" in action
                or type(rule) is not str or not 0<len(rule)<=128 or not rule.isascii()):
            raise ValueError("family command identity")
        output_paths = tuple(sorted(coordinate(t, value) for value in outputs))
        if len({name for name,_ in output_paths}) != len(outputs):
            raise ValueError("family command ambiguous output")
        return (family, graph._label(target["label"],graph.PATH_LIMIT), rule,
                checksum,graph.flag(config,"isTool"),graph._label(action["executionPlatform"],graph.PATH_LIMIT),key,
                coordinate(t,primary),output_paths,graph.flag(action,"discoversInputs"))

    def memberships(t, action):
        ids = graph.input_artifact_ids(action,t["depSetOfFiles"],t["artifacts"],debit,limit=graph.MEMBERSHIP_LIMIT)
        members = set()
        for artifact in ids:
            debit("membership",1)
            row = coordinate(t,artifact)
            if row in members:
                raise ValueError("family command ambiguous input")
            members.add(row)
        if len({name for name,_ in members})!=len(members):
            raise ValueError("family command ambiguous input kind")
        return members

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
