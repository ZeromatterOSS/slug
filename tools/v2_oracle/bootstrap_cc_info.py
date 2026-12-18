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
MERGE_ORDER_SECTION = "slug-cc-info-observable-merge-order-v2"
MERGE_ORDER_OWNER = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2"
MERGE_ORDER_FIELD = "linking_context.linker_inputs.order"
MERGE_ORDER_FORMATTER_BYTES = 14207
MERGE_ORDER_FORMATTER_SHA256 = "198ac1a31616da830ad226d7e5240669a619785f00f24a8ffecfddf5699e2a03"
EMPTY_FIELD_SECTION = "slug-cc-info-observable-empty-fields-v3"
EMPTY_FIELD_FORMATTER_BYTES = 16275
EMPTY_FIELD_FORMATTER_SHA256 = "99364c4343afcb3789bab9d1b32fb4f6b7c162118fb7bab0b1a44486f778b503"
EMPTY_FIELD_FRAGMENT = Path(__file__).with_name("bootstrap_cc_info_empty_fields.bzl")
EMPTY_FIELD_FRAGMENT_BYTES = 2010
EMPTY_FIELD_FRAGMENT_SHA256 = "7afd39d6e80e71221b276aefe228c4caafa2287f5199984a2120e442c8999327"
PRIVATE_LIBRARY_SECTION = "slug-cc-info-observable-private-libraries-v4"
PRIVATE_LIBRARY_FORMATTER_BYTES = 21095
PRIVATE_LIBRARY_FORMATTER_SHA256 = "e6fc9e80ccfeeb2b73110f09a384b98d0abf9484da27aa61316b94d9ad7b5afb"
PRIVATE_LIBRARY_FRAGMENT = Path(__file__).with_name("bootstrap_cc_info_private_libraries.bzl")
PRIVATE_LIBRARY_FRAGMENT_BYTES = 4346
PRIVATE_LIBRARY_FRAGMENT_SHA256 = "8a3110e22ae0a528587857dd5acfadba0ab7079b80b6528a26ba2a09c38c1ac8"
MERGE_ORDER_BUILD_BYTES = 1111
MERGE_ORDER_BUILD_SHA256 = "6a0a6c24491096477855208582fa97371c62d1d18cd8136fbdcc67dfefeb5cd2"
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
EMPTY_SETS = frozenset((
    "compilation_context.includes",
    "compilation_context.quote_includes",
    "compilation_context.system_includes",
    "compilation_context.framework_includes",
    "compilation_context.external_includes",
    "compilation_context._direct_module_maps",
    "compilation_context._exporting_module_maps",
    "compilation_context._virtual_to_original_headers",
    "linking_context.linker_inputs.private_library_payload",
    "_legacy_transitive_native_libraries.private_library_payload",
    "dep_info.transitive_noncrates.private_library_payload",
))
KNOWN_FLAGS = frozenset(("-pthread", "-static", "-static-libgcc", "-static-libstdc++", "-shared", "-s", "-pie", "-no-pie", "-rdynamic", "-Wl,--gc-sections", "-Wl,--as-needed", "-Wl,--no-as-needed", "-Wl,--no-undefined", "-Wl,--start-group", "-Wl,--end-group", "-Wl,--whole-archive", "-Wl,--no-whole-archive",))
PRIVATE_LIBRARY_NAMES = (
    "linking_context.linker_inputs.private_library_payload",
    "_legacy_transitive_native_libraries.private_library_payload",
    "dep_info.transitive_noncrates.private_library_payload",
)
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

def formatter_bytes(*, merge_order=False, empty_fields=False, private_libraries=False):
    if private_libraries and not empty_fields:
        raise ValueError("CcInfo private libraries require empty-field producer scope")
    if empty_fields and not merge_order:
        raise ValueError("CcInfo empty-field capture requires reviewed merge producer")
    raw = common.pinned(FORMATTER, FORMATTER_BYTES, FORMATTER_SHA256)
    if not merge_order:
        return raw
    # This exact checked-in declaration calls the pinned rules_rust
    # rust_library, whose CcInfo is produced via rules_cc merge_cc_infos.
    build = FORMATTER.parents[2] / "app/slug_reapi_cache_v2/BUILD.bazel"
    common.pinned(build, MERGE_ORDER_BUILD_BYTES, MERGE_ORDER_BUILD_SHA256)
    replacements = (
        (b'_SECTION = "slug-cc-info-observable-v1"', b'_SECTION = "slug-cc-info-observable-merge-order-v2"'),
        ((
            b'    available = providers(target)\n'
            b'    if available == None or _PROVIDER not in available:'
        ), (
            b'    available = providers(target)\n'
            b'    if owner != "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2" or available == None:\n'
            b'        fail("CcInfo merge-order owner differs")\n'
            b'    crate = available.get("@@rules_rust+//rust/private:providers.bzl%CrateInfo")\n'
            b'    if crate == None or _label(getattr(crate, "owner", None)) != owner:\n'
            b'        fail("CcInfo merge-order Rust producer differs")\n'
            b'    if available == None or _PROVIDER not in available:'
        )),
        ((
            b'    if mode == "Order":\n'
            b'        order = _order(value, not members)\n'
            b'        return ("order", order) if order != None else ("open",)'
        ), (
            b'    if mode == "Order":\n'
            b'        order = _order(value, not members)\n'
            b'        if name == "linking_context.linker_inputs.order":\n'
            b'            # The reviewed Rust library returns merge_cc_infos, whose\n'
            b'            # pinned merge uses topological order. Verify the actual set\n'
            b'            # by singleton identity. Incompatible order refuses the capture.\n'
            b'            if not members or order != None:\n'
            b'                return ("open",)\n'
            b'            if value == depset(order = "topological", transitive = [value]):\n'
            b'                return ("order", "topological")\n'
            b'            return ("open",)\n'
            b'        return ("order", order) if order != None else ("open",)'
        )),
    )
    for before, after in replacements:
        if raw.count(before) != 1:
            raise ValueError("CcInfo merge-order formatter preimage")
        raw = raw.replace(before, after)
    if len(raw) != MERGE_ORDER_FORMATTER_BYTES or hashlib.sha256(raw).hexdigest() != MERGE_ORDER_FORMATTER_SHA256:
        raise ValueError("CcInfo merge-order formatter differs")
    if not empty_fields:
        return raw
    fragment = common.pinned(EMPTY_FIELD_FRAGMENT, EMPTY_FIELD_FRAGMENT_BYTES, EMPTY_FIELD_FRAGMENT_SHA256)
    for before, after in (
        (b'_SECTION = "slug-cc-info-observable-merge-order-v2"', b'_SECTION = "slug-cc-info-observable-empty-fields-v3"'),
        (b'if part in ("core", "order", "linkstamps"):', b'if part in ("core", "order", "linkstamps", "private_library_payload"):'),
        (b'def _capture(root, dep, name, mode, budget):', fragment + b'def _capture(root, dep, name, mode, budget):'),
        (b'    if mode == "Open":\n        return ("open",)', b'    if mode == "Open":\n        return _capture_empty(root, dep, name, budget)'),
    ):
        if raw.count(before) != 1:
            raise ValueError("CcInfo empty-field formatter preimage")
        raw = raw.replace(before, after)
    if len(raw) != EMPTY_FIELD_FORMATTER_BYTES or hashlib.sha256(raw).hexdigest() != EMPTY_FIELD_FORMATTER_SHA256:
        raise ValueError("CcInfo empty-field formatter differs")
    if not private_libraries:
        return raw
    fragment = common.pinned(PRIVATE_LIBRARY_FRAGMENT, PRIVATE_LIBRARY_FRAGMENT_BYTES, PRIVATE_LIBRARY_FRAGMENT_SHA256)
    for before, after in (
        (b'_SECTION = "slug-cc-info-observable-empty-fields-v3"', b'_SECTION = "slug-cc-info-observable-private-libraries-v4"'),
        (b'def format(target):', fragment + b'def format(target):'),
        (b'    wire = json.encode((_SECTION, owner, _PROVIDER, schema, rows))', b'    if schema:\n        for index in range(len(rows)):\n            name, body = rows[index]\n            if name in _PRIVATE_LIBRARY_NAMES and body == ("open",):\n                core_name = name.replace("private_library_payload", "core")\n                for other in range(len(rows)):\n                    if rows[other][0] == core_name:\n                        rows[index] = (name, _capture_private(root, dep, name, rows[other][1], budget))\n                        break\n    wire = json.encode((_SECTION, owner, _PROVIDER, schema, rows))'),
    ):
        if raw.count(before) != 1:
            raise ValueError("CcInfo private-library formatter preimage")
        raw = raw.replace(before, after)
    if len(raw) != PRIVATE_LIBRARY_FORMATTER_BYTES or hashlib.sha256(raw).hexdigest() != PRIVATE_LIBRARY_FORMATTER_SHA256:
        raise ValueError("CcInfo private-library formatter differs")
    return raw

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

def _mode(name, mode, empty_fields, private_libraries=False):
    if private_libraries and name in PRIVATE_LIBRARY_NAMES:
        return "PrivateLibraries" if name == PRIVATE_LIBRARY_NAMES[1] else "PrivateLinkers"
    if not empty_fields:
        return mode
    if name in EMPTY_SETS:
        return "EmptySet"
    if name == "compilation_context._module_map":
        return "NoneOnly"
    if name == "linking_context._extra_link_time_libraries":
        return "EmptyExtras"
    return mode


def _private_row(row):
    role, derivation, first, second, third, fourth = _members(row, 6)
    if (type(role) is not int or not 0 <= role < 4 or type(derivation) is not int or not 0 <= derivation < 3
            or any(type(n) is not int or n not in (0, 1) for n in (first, second, third, fourth))):
        raise ValueError("invalid CcInfo private-library slot")


def _private_aligned(body, core):
    if body[0] not in ("private_libraries", "private_linkers"):
        return
    if core[0] != ("libraries" if body[0] == "private_libraries" else "linkers") or len(body[1]) != len(core[1]):
        raise ValueError("CcInfo private-library core alignment")
    groups = [(body[1], core[1])] if body[0] == "private_libraries" else [(rows, linker[1]) for rows, linker in zip(body[1], core[1])]
    for rows, libraries in groups:
        if len(rows) != len(libraries):
            raise ValueError("CcInfo private-library count")
        for row, library in zip(rows, libraries):
            first = next((i for i, value in enumerate(library[0][:4]) if value is not None), None)
            if row[0] != first:
                raise ValueError("CcInfo private-library role differs")


def _private_nominal_open(body):
    if body[0] == "private_libraries":
        return any(row[2] or row[3] for row in body[1])
    if body[0] == "private_linkers":
        return any(row[2] or row[3] for group in body[1] for row in group)
    return False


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
    if mode == "PrivateLibraries" and tag == "private_libraries" and len(row) == 2:
        for library in _members(row[1]):
            _private_row(library)
        return 0
    if mode == "PrivateLinkers" and tag == "private_linkers" and len(row) == 2:
        for group in _members(row[1]):
            for library in _members(group):
                _private_row(library)
        return 0
    if mode in ("EmptySet", "PrivateLibraries", "PrivateLinkers") and tag == "empty_set" and len(row) == 2:
        _order(row[1])
        return 0
    if mode in ("NoneOnly", "EmptyExtras") and row == ["none"]:
        return 0
    if mode == "EmptyExtras" and row == ["empty_extras"]:
        return 0
    raise ValueError("invalid CcInfo field shape")

def _nodes(value, depth, budget):
    budget[0] -= 1
    if not depth or budget[0]<0 or type(value) is dict:
        raise ValueError("CcInfo decode bound")
    if type(value) is list:
        for row in value:
            _nodes(row,depth-1,budget)

def decode_capture(raw, labels, configuration, *, merge_order=False, empty_fields=False, private_libraries=False):
    if private_libraries and not empty_fields:
        raise ValueError("CcInfo private-library producer scope")
    if empty_fields and not merge_order:
        raise ValueError("CcInfo empty-field producer scope")
    expected_section = PRIVATE_LIBRARY_SECTION if private_libraries else EMPTY_FIELD_SECTION if empty_fields else MERGE_ORDER_SECTION if merge_order else SECTION
    labels=set(common._selected(labels))
    if merge_order and labels != {MERGE_ORDER_OWNER}:
        raise ValueError("CcInfo merge-order producer scope")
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
        if section!=expected_section or not common._label(owner) or owner not in labels or owner in rows or type(schema) is not bool:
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
            file_count += _field(_mode(name, mode, empty_fields, private_libraries),body)
            if file_count>common.MAX_FILE_MEMBERS:
                raise ValueError("CcInfo File coordinate limit")
            parsed[name]=body
        if merge_order and parsed[MERGE_ORDER_FIELD] not in (["open"], ["order", "topological"]):
            raise ValueError("CcInfo merge-order shape")
        if private_libraries:
            for name in PRIVATE_LIBRARY_NAMES:
                _private_aligned(parsed[name], parsed[name.replace("private_library_payload", "core")])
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


def fixture_sidecar(raw, labels, configuration, fixture, *, merge_order=False, empty_fields=False, private_libraries=False):
    labels=common._selected(labels)
    _,rows=decode_capture(raw,labels,configuration,merge_order=merge_order,empty_fields=empty_fields,private_libraries=private_libraries)
    graph=fixture.get("bazel_graph")
    graph_sha=fixture.get("bazel_graph_sha256")
    flags=fixture.get("configuration_flags")
    if ("cc_info_observable" in fixture or fixture.get("production_edge_profile")!="installed_bootstrap"
            or not isinstance(graph,str) or not Path(graph).is_absolute()
            or not isinstance(graph_sha,str) or not common.SHA256.fullmatch(graph_sha)
            or not isinstance(flags,list) or not 1<=len(flags)<=32
            or any(not isinstance(flag,str) or not 0<len(flag)<=4096 for flag in flags)):
        raise ValueError("CcInfo capture lacks protected graph scope")
    entry={"scope":PRIVATE_LIBRARY_SECTION if private_libraries else EMPTY_FIELD_SECTION if empty_fields else MERGE_ORDER_SECTION if merge_order else SECTION,
           "formatter_sha256":PRIVATE_LIBRARY_FORMATTER_SHA256 if private_libraries else EMPTY_FIELD_FORMATTER_SHA256 if empty_fields else MERGE_ORDER_FORMATTER_SHA256 if merge_order else FORMATTER_SHA256,"configuration_flags":flags.copy(),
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
    private_libraries = sidecar.get("scope") == PRIVATE_LIBRARY_SECTION
    empty_fields = private_libraries or sidecar.get("scope") == EMPTY_FIELD_SECTION
    merge_order = empty_fields or sidecar.get("scope") == MERGE_ORDER_SECTION
    entry,rows=fixture_sidecar(bazel_raw,sidecar.get("labels",()),sidecar.get("configuration"),
                               {key:value for key,value in fixture.items() if key!="cc_info_observable"},
                               merge_order=merge_order, empty_fields=empty_fields, private_libraries=private_libraries)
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
    keys={"matched","bazel_capture_sha256","bazel_graph_sha256","configured_rows","configuration_pair","fields"}
    if private_libraries:
        keys.add("private_library_bodies")
    if (type(report) is not dict or set(report)!=keys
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
    if private_libraries:
        private_rows = _members(report["private_library_bodies"], len(PRIVATE_LIBRARY_NAMES))
        fields_by_name = {row[0]: row for row in report["fields"]}
        for name, row in zip(PRIVATE_LIBRARY_NAMES, private_rows):
            matched, different, opened = _members(row, 3)
            if any(type(n) is not int or not 0<=n<=len(rows) for n in row) or sum(row)!=len(rows):
                raise ValueError("CcInfo private-library body census")
            possible = sum(bool(schema and values[name] != ["open"]) for schema, values in rows.values())
            nominal = sum(bool(schema and _private_nominal_open(values[name])) for schema, values in rows.values())
            _, complete_match, complete_different, complete_open = fields_by_name[name]
            aligned = sum(bool(schema and values[name][0] in ("private_libraries", "private_linkers")) for schema, values in rows.values())
            if (opened < len(rows) - possible or different != complete_different
                    or aligned and matched > fields_by_name[name.replace("private_library_payload", "core")][1]
                    or complete_match != (0 if nominal else matched) or complete_open != opened + matched - complete_match):
                raise ValueError("CcInfo private-library body overclaim")
    if report["matched"]!=complete:
        raise ValueError("CcInfo whole verdict differs from fields")
    return report


def merge_order_schema():
    """Optional same-capture proof for the reviewed Rust merge producer."""
    from functools import partial
    from types import SimpleNamespace
    return SimpleNamespace(
        SECTION=MERGE_ORDER_SECTION, FORMATTER=FORMATTER, SIDECAR=SIDECAR, MAX_WIRE=MAX_WIRE,
        MAX_FIXTURE=MAX_FIXTURE, MAX_CHILD_OUTPUT=MAX_CHILD_OUTPUT,
        FORMATTER_BYTES=MERGE_ORDER_FORMATTER_BYTES, FORMATTER_SHA256=MERGE_ORDER_FORMATTER_SHA256,
        formatter_bytes=partial(formatter_bytes, merge_order=True), configured_query=configured_query,
        decode_capture=partial(decode_capture, merge_order=True),
        fixture_sidecar=partial(fixture_sidecar, merge_order=True),
        file_coordinates=file_coordinates, _json_object=_json_object,
        _configured_pair=_configured_pair, verify_protected_report=verify_protected_report,
    )



def empty_field_schema():
    """Extend the reviewed merge-order capture with exact typed empty fields."""
    from functools import partial
    from types import SimpleNamespace
    return SimpleNamespace(
        SECTION=EMPTY_FIELD_SECTION, FORMATTER=FORMATTER, SIDECAR=SIDECAR, MAX_WIRE=MAX_WIRE,
        MAX_FIXTURE=MAX_FIXTURE, MAX_CHILD_OUTPUT=MAX_CHILD_OUTPUT,
        FORMATTER_BYTES=EMPTY_FIELD_FORMATTER_BYTES, FORMATTER_SHA256=EMPTY_FIELD_FORMATTER_SHA256,
        formatter_bytes=partial(formatter_bytes, merge_order=True, empty_fields=True),
        configured_query=configured_query, _selected=_selected,
        decode_capture=partial(decode_capture, merge_order=True, empty_fields=True),
        fixture_sidecar=partial(fixture_sidecar, merge_order=True, empty_fields=True),
        file_coordinates=file_coordinates, _json_object=_json_object,
        _configured_pair=_configured_pair, verify_protected_report=verify_protected_report,
    )


def private_library_schema():
    """Preserve core fields and admit the exact supported private payload."""
    from functools import partial
    from types import SimpleNamespace
    args = dict(merge_order=True, empty_fields=True, private_libraries=True)
    return SimpleNamespace(
        SECTION=PRIVATE_LIBRARY_SECTION, FORMATTER=FORMATTER, SIDECAR=SIDECAR, MAX_WIRE=MAX_WIRE,
        MAX_FIXTURE=MAX_FIXTURE, MAX_CHILD_OUTPUT=MAX_CHILD_OUTPUT,
        FORMATTER_BYTES=PRIVATE_LIBRARY_FORMATTER_BYTES, FORMATTER_SHA256=PRIVATE_LIBRARY_FORMATTER_SHA256,
        formatter_bytes=partial(formatter_bytes, **args), configured_query=configured_query, _selected=_selected,
        decode_capture=partial(decode_capture, **args), fixture_sidecar=partial(fixture_sidecar, **args),
        file_coordinates=file_coordinates, _json_object=_json_object,
        _configured_pair=_configured_pair, verify_protected_report=verify_protected_report,
    )
