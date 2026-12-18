"""Bounded ordinary CcInfo sidecar for the shared provider comparison."""

import hashlib
import json
from pathlib import Path
import re

from . import bootstrap_dep_info as common

FORMATTER = Path(__file__).with_name("bootstrap_cc_info.bzl")
FORMATTER_BYTES = 13338
FORMATTER_SHA256 = "f9c01f41d929849857c448f9c22003146102fc9ecb436444bd624b88a1001a02"
SECTION = "slug-cc-info-observable-v1"
PROVIDER = "@@rules_cc+//cc/private:cc_info.bzl%CcInfo"
SIDECAR = "bazel-cc-info-observable.jsonl"
MARKER = b"SLUG_CQUERY_CC_INFO_OBSERVABLE "
PAIRING_MARKER = b"SLUG_CQUERY_CC_INFO_ACTION_PAIRING "
FIELDS = (
    ('compilation_context.headers', 'FileSet'),
    ('compilation_context.validation_artifacts', 'FileSet'),
    ('compilation_context._exporting_module_map_files', 'FileSet'),
    ('compilation_context._non_code_inputs', 'FileSet'),
    ('compilation_context._transitive_modules', 'FileSet'),
    ('compilation_context._transitive_pic_modules', 'FileSet'),
    ('compilation_context._modules_info_files', 'FileSet'),
    ('compilation_context._pic_modules_info_files', 'FileSet'),
    ('compilation_context._module_files', 'FileSet'),
    ('compilation_context._pic_module_files', 'FileSet'),
    ('compilation_context.direct_headers', 'Files'),
    ('compilation_context.direct_public_headers', 'Files'),
    ('compilation_context.direct_private_headers', 'Files'),
    ('compilation_context.direct_textual_headers', 'Files'),
    ('compilation_context.defines', 'Strings'),
    ('compilation_context.local_defines', 'Strings'),
    ('compilation_context.includes', 'Open'),
    ('compilation_context.quote_includes', 'Open'),
    ('compilation_context.system_includes', 'Open'),
    ('compilation_context.framework_includes', 'Open'),
    ('compilation_context.external_includes', 'Open'),
    ('compilation_context._direct_module_maps', 'Open'),
    ('compilation_context._exporting_module_maps', 'Open'),
    ('compilation_context._module_map', 'Open'),
    ('compilation_context._virtual_to_original_headers', 'Open'),
    ('compilation_context._header_info.header_module', 'One'),
    ('compilation_context._header_info.pic_header_module', 'One'),
    ('compilation_context._header_info.separate_module', 'One'),
    ('compilation_context._header_info.separate_pic_module', 'One'),
    ('compilation_context._header_info.modular_public_headers', 'Files'),
    ('compilation_context._header_info.modular_private_headers', 'Files'),
    ('compilation_context._header_info.textual_headers', 'Files'),
    ('compilation_context._header_info.separate_module_headers', 'Files'),
    ('compilation_context._header_info.deps', 'Open'),
    ('_debug_context.files', 'FileSet'),
    ('_debug_context.pic_files', 'FileSet'),
    ('linking_context.linker_inputs.core', 'Linkers'),
    ('linking_context.linker_inputs.order', 'Order'),
    ('linking_context.linker_inputs.linkstamps', 'EmptyLinkstamps'),
    ('linking_context.linker_inputs.private_library_payload', 'Open'),
    ('linking_context._extra_link_time_libraries', 'Open'),
    ('_legacy_transitive_native_libraries.core', 'Libraries'),
    ('_legacy_transitive_native_libraries.order', 'Order'),
    ('_legacy_transitive_native_libraries.private_library_payload', 'Open'),
    ('dep_info.transitive_noncrates.core', 'Linkers'),
    ('dep_info.transitive_noncrates.order', 'Order'),
    ('dep_info.transitive_noncrates.linkstamps', 'EmptyLinkstamps'),
    ('dep_info.transitive_noncrates.private_library_payload', 'Open'),
)
KNOWN_FLAGS = frozenset(("-pthread", "-static", "-static-libgcc", "-static-libstdc++", "-shared", "-s", "-pie", "-no-pie", "-rdynamic", "-Wl,--gc-sections", "-Wl,--as-needed", "-Wl,--no-as-needed", "-Wl,--no-undefined", "-Wl,--start-group", "-Wl,--end-group", "-Wl,--whole-archive", "-Wl,--no-whole-archive",))
MAX_NODES = 65_536
MAX_WIRE = common.MAX_WIRE
MAX_FIXTURE = common.MAX_FIXTURE
MAX_REPORT = common.MAX_REPORT
MAX_CHILD_OUTPUT = common.MAX_CHILD_OUTPUT
_selected = common._selected
_json_object = common._json_object
_configured_pair = common._configured_pair

LITERAL = re.compile(r"""[A-Za-z0-9_ +.,='"/():*\-]*""")
LIB_NAME = re.compile(r"[A-Za-z0-9_+.-]*[A-Za-z0-9][A-Za-z0-9_+.-]*")

def formatter_bytes():
    return common.pinned(FORMATTER, FORMATTER_BYTES, FORMATTER_SHA256)

def configured_query(labels, checksum):
    return common.configured_query(labels, checksum)

def _members(value, length=None):
    if type(value) is not list or len(value) > common.MAX_FILE_MEMBERS or (length is not None and len(value) != length):
        raise ValueError("invalid CcInfo member list")
    return value

def _file(value):
    result = common._file(value)
    if result[4] or result[5]:
        raise ValueError("CcInfo requires regular File")
    return result

def _files(value):
    return len([_file(v) for v in _members(value)])

def _order(value):
    if not isinstance(value,str) or value not in common.ORDERS:
        raise ValueError("invalid CcInfo depset order")

def _literal(value):
    if not isinstance(value,str) or len(value)>common.MAX_COORDINATE or not LITERAL.fullmatch(value):
        raise ValueError("invalid CcInfo literal")

def _flag(value):
    if (not isinstance(value,str) or len(value)>common.MAX_COORDINATE
            or value not in KNOWN_FLAGS and not (value.startswith("-l") and LIB_NAME.fullmatch(value[2:]))):
        raise ValueError("unproved CcInfo flag role")

def _library(row):
    singles, lists, bits = _members(row,3)
    total = 0
    for file in _members(singles,6):
        if file is not None:
            _file(file)
            total += 1
    total += sum(_files(rows) for rows in _members(lists,4))
    if any(type(flag) is not bool for flag in _members(bits,4)):
        raise ValueError("CcInfo library Boolean field")
    return total

def _linker(row):
    owner, libraries, flags, additional = _members(row,4)
    if not common._label(owner):
        raise ValueError("CcInfo linker owner")
    for flag in _members(flags):
        _flag(flag)
    return sum(_library(v) for v in _members(libraries)) + _files(additional)

def _field(mode, row):
    row = _members(row)
    if row == ["open"]:
        return 0
    if not row or type(row[0]) is not str:
        raise ValueError("invalid CcInfo field")
    tag = row[0]
    if mode == "One" and tag == "one" and len(row)==2:
        if row[1] is not None:
            _file(row[1])
            return 1
        return 0
    if mode == "Files" and tag == "files" and len(row)==2:
        return _files(row[1])
    if mode in ("FileSet","Strings") and tag==("file_set" if mode=="FileSet" else "strings") and len(row)==3:
        _order(row[1])
        if mode=="FileSet":
            return _files(row[2])
        for value in _members(row[2]):
            _literal(value)
        return 0
    if mode in ("Linkers","Libraries") and tag==("linkers" if mode=="Linkers" else "libraries") and len(row)==2:
        walk = _linker if mode=="Linkers" else _library
        return sum(walk(v) for v in _members(row[1]))
    if mode=="Order" and tag=="order" and len(row)==2:
        _order(row[1])
        return 0
    if mode=="EmptyLinkstamps" and tag=="empty_linkstamps" and len(row)==2 and type(row[1]) is int and 0<=row[1]<=common.MAX_FILE_MEMBERS:
        return 0
    raise ValueError("invalid CcInfo field shape")

def _nodes(value, depth, budget):
    budget[0] -= 1
    if not depth or budget[0]<0 or type(value) is dict:
        raise ValueError("CcInfo decode bound")
    if type(value) is list:
        for row in value:
            _nodes(row,depth-1,budget)

def decode_capture(raw, labels, configuration):
    labels=set(common._selected(labels))
    if not isinstance(configuration,str) or not common.BAZEL_CONFIGURATION.fullmatch(configuration):
        raise ValueError("CcInfo configuration")
    if type(raw) is not bytes or not 0<len(raw)<=common.MAX_WIRE or not raw.endswith(b"\n"):
        raise ValueError("CcInfo carrier bound")
    lines = raw.decode("ascii").splitlines()
    if len(lines)!=len(labels):
        raise ValueError("CcInfo selected row count")
    rows={}
    nodes=[MAX_NODES]
    file_count=0
    for line in lines:
        row=json.loads(line)
        _nodes(row,20,nodes)
        section, owner, provider, schema, values = _members(row,5)
        if section!=SECTION or not common._label(owner) or owner not in labels or owner in rows or type(schema) is not bool:
            raise ValueError("CcInfo selected owner")
        if provider is None and not schema and values==[]:
            rows[owner]=(False,None)
            continue
        if provider!=PROVIDER:
            raise ValueError("CcInfo nominal provider")
        parsed={}
        for (name,mode),field in zip(FIELDS,_members(values,len(FIELDS))):
            actual, body=_members(field,2)
            if actual!=name or not schema and body!=["open"]:
                raise ValueError("CcInfo field schema")
            file_count += _field(mode,body)
            if file_count>common.MAX_FILE_MEMBERS:
                raise ValueError("CcInfo File coordinate limit")
            parsed[name]=body
        rows[owner]=(schema,parsed)
    return configuration,rows

def field_file_coordinates(evidence):
    """Yield exact validated File tuples from a decoded observable field."""
    tag = evidence[0]
    if tag == "one":
        if evidence[1] is not None:
            yield _file(evidence[1])
    elif tag in ("files", "file_set"):
        yield from map(_file, evidence[1] if tag == "files" else evidence[2])
    elif tag in ("libraries", "linkers"):
        if tag == "linkers":
            for _, libraries, _, additional in evidence[1]:
                yield from map(_file, additional)
                yield from field_file_coordinates(("libraries", libraries))
        else:
            for singles, lists, _ in evidence[1]:
                yield from (_file(item) for item in singles if item is not None)
                for items in lists:
                    yield from map(_file, items)

def file_coordinates(rows):
    for complete, fields in rows.values():
        if complete:
            for evidence in fields.values():
                yield from field_file_coordinates(evidence)


def fixture_sidecar(raw, labels, configuration, fixture):
    labels=common._selected(labels)
    _,rows=decode_capture(raw,labels,configuration)
    graph=fixture.get("bazel_graph")
    graph_sha=fixture.get("bazel_graph_sha256")
    flags=fixture.get("configuration_flags")
    if ("cc_info_observable" in fixture or fixture.get("production_edge_profile")!="installed_bootstrap"
            or not isinstance(graph,str) or not Path(graph).is_absolute()
            or not isinstance(graph_sha,str) or not common.SHA256.fullmatch(graph_sha)
            or not isinstance(flags,list) or not 1<=len(flags)<=32
            or any(not isinstance(flag,str) or not 0<len(flag)<=4096 for flag in flags)):
        raise ValueError("CcInfo capture lacks protected graph scope")
    entry={"scope":SECTION,"formatter_sha256":FORMATTER_SHA256,"configuration_flags":flags.copy(),
           "bazel_graph_sha256":graph_sha,"configuration":configuration,"labels":list(labels),
           "path":str(Path(graph).with_name(SIDECAR)),"sha256":hashlib.sha256(raw).hexdigest()}
    if len(json.dumps({**fixture,"cc_info_observable":entry}).encode("ascii"))>common.MAX_FIXTURE:
        raise ValueError("CcInfo fixture bound")
    return entry,rows

def verify_protected_report(stdout, returncode, *, bazel_raw, fixture, action_pairing):
    if type(returncode) is not int or returncode!=0 or type(stdout) is not bytes or not 0<len(stdout)<=common.MAX_CHILD_OUTPUT:
        raise ValueError("CcInfo installed comparison did not complete")
    sidecar=fixture.get("cc_info_observable")
    if not isinstance(sidecar,dict):
        raise ValueError("CcInfo fixture binding")
    entry,rows=fixture_sidecar(bazel_raw,sidecar.get("labels",()),sidecar.get("configuration"),
                               {key:value for key,value in fixture.items() if key!="cc_info_observable"})
    if entry!=sidecar:
        raise ValueError("CcInfo sidecar changed")
    if not isinstance(action_pairing,dict) or action_pairing.get("bazel_graph_sha256") != entry["bazel_graph_sha256"]:
        raise ValueError("CcInfo action pairing graph anchor")
    pair=common._configured_pair(action_pairing,entry["configuration"])
    paired=[line[len(PAIRING_MARKER):] for line in stdout.splitlines() if line.startswith(PAIRING_MARKER)]
    if len(paired)!=1 or not 0<len(paired[0])<=common.MAX_REPORT:
        raise ValueError("CcInfo paired receipt missing or oversized")
    paired=json.loads(paired[0],object_pairs_hook=common._json_object)
    if not isinstance(paired,dict) or paired.get("bazel_graph_sha256")!=entry["bazel_graph_sha256"] or common._configured_pair(paired,entry["configuration"])!=pair:
        raise ValueError("CcInfo paired receipt anchor")
    matches=[line[len(MARKER):] for line in stdout.splitlines() if line.startswith(MARKER)]
    if len(matches)!=1 or not 0<len(matches[0])<=common.MAX_REPORT:
        raise ValueError("CcInfo report missing or oversized")
    report=json.loads(matches[0],object_pairs_hook=common._json_object)
    if (type(report) is not dict or set(report)!={"matched","bazel_capture_sha256","bazel_graph_sha256","configured_rows","configuration_pair","fields"}
            or type(report["matched"]) is not bool or type(report["configured_rows"]) is not int
            or report["configured_rows"]!=len(rows) or report["configuration_pair"]!=pair
            or report["bazel_capture_sha256"]!=entry["sha256"] or report["bazel_graph_sha256"]!=entry["bazel_graph_sha256"]):
        raise ValueError("CcInfo report lacks exact graph and cohort binding")
    complete=True
    for (name,_),field in zip(FIELDS,_members(report["fields"],len(FIELDS))):
        observed,matched,different,opened=_members(field,4)
        open_rows=sum(not schema or values[name]==["open"] for schema,values in rows.values())
        if (observed!=name or any(type(n) is not int or not 0<=n<=len(rows) for n in (matched,different,opened))
                or matched+different+opened!=len(rows) or opened<open_rows):
            raise ValueError("CcInfo verdict overclaims observable fields")
        complete &= matched==len(rows)
    if report["matched"]!=complete:
        raise ValueError("CcInfo whole verdict differs from fields")
    return report
