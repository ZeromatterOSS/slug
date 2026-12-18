"""Bounded observable CcInfo fields from the pinned ordinary Cquery."""
_SECTION = "slug-cc-info-observable-v1"
_PROVIDER = "@@rules_cc+//cc/private:cc_info.bzl%CcInfo"
_DEP_PROVIDER = "@@rules_rust+//rust/private:providers.bzl%DepInfo"
_MAX_WIRE = 1 << 20
_MAX_CELLS = 2048
_MAX_COORD = 4096
_FIELDS = (
    ("compilation_context.headers", "FileSet"),
    ("compilation_context.validation_artifacts", "FileSet"),
    ("compilation_context._exporting_module_map_files", "FileSet"),
    ("compilation_context._non_code_inputs", "FileSet"),
    ("compilation_context._transitive_modules", "FileSet"),
    ("compilation_context._transitive_pic_modules", "FileSet"),
    ("compilation_context._modules_info_files", "FileSet"),
    ("compilation_context._pic_modules_info_files", "FileSet"),
    ("compilation_context._module_files", "FileSet"),
    ("compilation_context._pic_module_files", "FileSet"),
    ("compilation_context.direct_headers", "Files"),
    ("compilation_context.direct_public_headers", "Files"),
    ("compilation_context.direct_private_headers", "Files"),
    ("compilation_context.direct_textual_headers", "Files"),
    ("compilation_context.defines", "Strings"),
    ("compilation_context.local_defines", "Strings"),
    ("compilation_context.includes", "Open"),
    ("compilation_context.quote_includes", "Open"),
    ("compilation_context.system_includes", "Open"),
    ("compilation_context.framework_includes", "Open"),
    ("compilation_context.external_includes", "Open"),
    ("compilation_context._direct_module_maps", "Open"),
    ("compilation_context._exporting_module_maps", "Open"),
    ("compilation_context._module_map", "Open"),
    ("compilation_context._virtual_to_original_headers", "Open"),
    ("compilation_context._header_info.header_module", "One"),
    ("compilation_context._header_info.pic_header_module", "One"),
    ("compilation_context._header_info.separate_module", "One"),
    ("compilation_context._header_info.separate_pic_module", "One"),
    ("compilation_context._header_info.modular_public_headers", "Files"),
    ("compilation_context._header_info.modular_private_headers", "Files"),
    ("compilation_context._header_info.textual_headers", "Files"),
    ("compilation_context._header_info.separate_module_headers", "Files"),
    ("compilation_context._header_info.deps", "Open"),
    ("_debug_context.files", "FileSet"),
    ("_debug_context.pic_files", "FileSet"),
    ("linking_context.linker_inputs.core", "Linkers"),
    ("linking_context.linker_inputs.order", "Order"),
    ("linking_context.linker_inputs.linkstamps", "EmptyLinkstamps"),
    ("linking_context.linker_inputs.private_library_payload", "Open"),
    ("linking_context._extra_link_time_libraries", "Open"),
    ("_legacy_transitive_native_libraries.core", "Libraries"),
    ("_legacy_transitive_native_libraries.order", "Order"),
    ("_legacy_transitive_native_libraries.private_library_payload", "Open"),
    ("dep_info.transitive_noncrates.core", "Linkers"),
    ("dep_info.transitive_noncrates.order", "Order"),
    ("dep_info.transitive_noncrates.linkstamps", "EmptyLinkstamps"),
    ("dep_info.transitive_noncrates.private_library_payload", "Open"),
)
_CC_FIELDS = ("_debug_context", "_legacy_transitive_native_libraries", "compilation_context", "linking_context",)
_COMPILATION_FIELDS = ("_direct_module_maps", "_exporting_module_map_files", "_exporting_module_maps", "_header_info", "_module_files", "_module_map", "_modules_info_files", "_non_code_inputs", "_pic_module_files", "_pic_modules_info_files", "_transitive_modules", "_transitive_pic_modules", "_virtual_to_original_headers", "defines", "direct_headers", "direct_private_headers", "direct_public_headers", "direct_textual_headers", "external_includes", "framework_includes", "headers", "includes", "local_defines", "quote_includes", "system_includes", "validation_artifacts",)
_LINKING_FIELDS = ("_extra_link_time_libraries", "linker_inputs",)
_DEBUG_FIELDS = ("files", "pic_files",)
_LINKER_FIELDS = ("additional_inputs", "libraries", "linkstamps", "owner", "user_link_flags",)
_LIB_FILE_FIELDS = ("static_library", "pic_static_library", "dynamic_library", "interface_library", "resolved_symlink_dynamic_library", "resolved_symlink_interface_library",)
_LIB_LIST_FIELDS = ("objects", "pic_objects", "lto_bitcode_files", "pic_lto_bitcode_files",)
_LIB_BOOL_FIELDS = ("alwayslink", "_contains_objects", "_disable_whole_archive", "_must_keep_debug",)
_LIB_PRIVATE_FIELDS = ("_library_identifier", "_lto_compilation_context", "_pic_lto_compilation_context", "_shared_non_lto_backends", "_pic_shared_non_lto_backends",)
_KNOWN_FLAGS = ("-pthread", "-static", "-static-libgcc", "-static-libstdc++", "-shared", "-s", "-pie", "-no-pie", "-rdynamic", "-Wl,--gc-sections", "-Wl,--as-needed", "-Wl,--no-as-needed", "-Wl,--no-undefined", "-Wl,--start-group", "-Wl,--end-group", "-Wl,--whole-archive", "-Wl,--no-whole-archive",)

# One aggregate budget, including refused fields. Leave space for the
# bounded field names, array delimiters, and all refusal envelopes.
def _charge(budget, cells, size):
    if cells > budget[0] or size > budget[1]:
        return False
    budget[0] -= cells
    budget[1] -= size
    return True

def _coordinate(text):
    plain = text.replace("_", "").replace("-", "").replace("+", "").replace(".", "").replace("/", "").replace("@", "").replace(":", "")
    return len(text) <= _MAX_COORD and (not plain or plain.isalnum())

def _label(value):
    if type(value) != "Label":
        return None
    result = "@@%s//%s:%s" % (value.repo_name, value.package, value.name)
    return result if _coordinate(result) else None

def _file(value, budget):
    if type(value) != "File" or value.owner == None or value.is_directory or value.is_symlink:
        return None
    owner = str(value.owner)
    if owner.startswith("//"):
        owner = "@@" + owner
    root, path = value.root.path, value.path
    if max(len(owner), len(root), len(path)) > _MAX_COORD:
        return None
    if not _charge(budget, 1, len(owner) + len(root) + len(path) + 64):
        return None
    if not _coordinate(owner) or not _coordinate(root) or not _coordinate(path):
        return None
    return (owner, root, path, value.is_source, False, False)

def _schema(value, fields):
    return value != None and sorted(dir(value)) == sorted(fields)

def _files(values, budget):
    if type(values) != "list" or not _charge(budget, len(values), 8 + len(values)):
        return None
    out = []
    for value in values:
        row = _file(value, budget)
        if row == None:
            return None
        out.append(row)
    return out

def _order(value, leaf):
    if value == depset(transitive = [value]):
        return "default"
    if not leaf:
        return None
    rendered = repr(value)
    for order in ("postorder", "preorder", "topological"):
        if rendered.endswith('], order = "%s")' % order):
            return order
    return None

def _literal(value, budget):
    # Strings are literal macro definitions. JSON escaping is bounded by
    # six bytes per Starlark byte; non-ASCII and control bytes refuse.
    if type(value) != "string" or len(value) > _MAX_COORD:
        return False
    if not _charge(budget, 1, 6 * len(value) + 8):
        return False
    plain = value
    for separator in ("_", "-", "+", ".", "=", ",", " ", '"', "'", "(", ")", "/", ":", "*"):
        plain = plain.replace(separator, "")
    return not plain or plain.isalnum()

def _flag(value):
    if type(value) != "string" or len(value) > _MAX_COORD:
        return False
    if value in _KNOWN_FLAGS:
        return True
    if value.startswith("-l") and len(value) > 2:
        name = value[2:].replace("_", "").replace("-", "").replace("+", "").replace(".", "")
        return bool(name) and name.isalnum()
    return False

def _library(value, budget):
    if not _charge(budget, 1, 96) or not _schema(value, _LIB_FILE_FIELDS + _LIB_LIST_FIELDS + _LIB_BOOL_FIELDS + _LIB_PRIVATE_FIELDS):
        return None
    singles, lists, bits = [], [], []
    for field in _LIB_FILE_FIELDS:
        item = getattr(value, field)
        row = _file(item, budget) if item != None else None
        if item != None and row == None:
            return None
        singles.append(row)
    for field in _LIB_LIST_FIELDS:
        rows = _files(getattr(value, field), budget)
        if rows == None:
            return None
        lists.append(rows)
    for field in _LIB_BOOL_FIELDS:
        item = getattr(value, field)
        if type(item) != "bool":
            return None
        bits.append(item)
    return (singles, lists, bits)

def _libraries(values, budget):
    if type(values) != "list" or not _charge(budget, len(values), 8 + len(values)):
        return None
    rows = []
    for value in values:
        row = _library(value, budget)
        if row == None:
            return None
        rows.append(row)
    return rows

def _linkers(values, budget):
    rows = []
    for value in values:
        if not _charge(budget, 1, 64) or not _schema(value, _LINKER_FIELDS):
            return None
        owner = _label(value.owner)
        if owner == None or not _charge(budget, 1, len(owner) + 8):
            return None
        libraries = _libraries(value.libraries, budget)
        additional = _files(value.additional_inputs, budget)
        flags = value.user_link_flags
        if libraries == None or additional == None or type(flags) != "list" or not _charge(budget, len(flags), 8 + len(flags)):
            return None
        for flag in flags:
            if not _flag(flag) or not _charge(budget, 1, len(flag) + 8):
                return None
        rows.append((owner, libraries, flags, additional))
    return rows

def _select(root, dep, name):
    parts = name.split(".")
    if parts[0] == "dep_info":
        return getattr(dep, "transitive_noncrates", None)
    current = root
    for part in parts:
        if not hasattr(current, part):
            # The core/order/linkstamps groups borrow their containing set.
            if part in ("core", "order", "linkstamps"):
                return current
            return None
        current = getattr(current, part)
        if part == "compilation_context" and not _schema(current, _COMPILATION_FIELDS):
            return None
        if part == "linking_context" and not _schema(current, _LINKING_FIELDS):
            return None
        if part == "_debug_context" and not _schema(current, _DEBUG_FIELDS):
            return None
    return current

def _capture(root, dep, name, mode, budget):
    if mode == "Open":
        return ("open",)
    # Distinguish an optional None module from a missing native header root.
    if mode == "One":
        parent = _select(root, dep, ".".join(name.split(".")[:-1]))
        field = name.split(".")[-1]
        if parent == None or not hasattr(parent, field):
            return ("open",)
        value = getattr(parent, field)
        if value == None:
            return ("one", None)
        row = _file(value, budget)
        return ("one", row) if row != None else ("open",)
    value = _select(root, dep, name)
    if mode == "Files":
        rows = _files(value, budget)
        return ("files", rows) if rows != None else ("open",)
    if type(value) != "depset":
        return ("open",)
    members = value.to_list()
    if not _charge(budget, len(members), 8 + len(members)):
        return ("open",)
    if mode == "FileSet":
        rows = _files(members, budget)
        order = _order(value, True) if rows != None else None
        return ("file_set", order, rows) if order != None else ("open",)
    if mode == "Strings":
        for member in members:
            if not _literal(member, budget):
                return ("open",)
        order = _order(value, True)
        return ("strings", order, members) if order != None else ("open",)
    if mode == "Order":
        order = _order(value, not members)
        return ("order", order) if order != None else ("open",)
    if mode == "Linkers":
        rows = _linkers(members, budget)
        return ("linkers", rows) if rows != None else ("open",)
    if mode == "Libraries":
        rows = _libraries(members, budget)
        return ("libraries", rows) if rows != None else ("open",)
    if mode == "EmptyLinkstamps":
        for member in members:
            if not _schema(member, _LINKER_FIELDS) or type(member.linkstamps) != "list" or member.linkstamps:
                return ("open",)
        return ("empty_linkstamps", len(members))
    return ("open",)

def format(target):
    owner = _label(target.label)
    if owner == None:
        fail("CcInfo row requires a bounded canonical target")
    available = providers(target)
    if available == None or _PROVIDER not in available:
        return json.encode((_SECTION, owner, None, False, ()))
    root = available[_PROVIDER]
    dep = available.get(_DEP_PROVIDER)
    schema = _schema(root, _CC_FIELDS)
    budget = [_MAX_CELLS, _MAX_WIRE - 16384]
    rows = []
    for name, mode in _FIELDS:
        body = _capture(root, dep, name, mode, budget) if schema else ("open",)
        rows.append((name, body))
    wire = json.encode((_SECTION, owner, _PROVIDER, schema, rows))
    if len(wire) + 1 > _MAX_WIRE:
        fail("CcInfo bounded row forecast")
    return wire
