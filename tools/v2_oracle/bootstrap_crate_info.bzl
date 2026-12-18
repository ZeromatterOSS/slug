"""Observable pinned CrateInfo fields. Unmodeled path and nested roles stay open."""
_SECTION = "slug-crate-info-observable-v1"
_PROVIDER = "@@rules_rust+//rust/private:providers.bzl%CrateInfo"
_FIELDS = ("aliases", "cfgs", "compile_data", "compile_data_targets", "data", "deps", "edition", "extra_named_deps", "is_test", "metadata", "metadata_supports_pipelining", "name", "output", "owner", "proc_macro_deps", "root", "root_path", "rustc_env", "rustc_env_files", "rustc_output", "rustc_rmeta_output", "srcs", "std_dylib", "type", "wrapped_crate_type",)
_REQUIRED = ("owner", "name", "type", "edition", "root", "output", "data",)
_LITERALS = ("edition", "name", "type", "wrapped_crate_type",)
_BOOLEANS = ("is_test", "metadata_supports_pipelining",)
_FILES = ("metadata", "output", "root", "rustc_output", "rustc_rmeta_output", "std_dylib",)
_FILE_SETS = ("compile_data", "data", "srcs",)
_ROW_BITS = 12
_MAX_ROWS = 1 << _ROW_BITS
_MAX_FIELD_BYTES = 4096
_MAX_RECEIPT_BYTES = 1 << 20
_FALLBACK_BYTES = 160  # A field name, one typed refusal and separator.
def _coordinate_characters(value):
    # Pinned Starlark isalnum accepts only ASCII letters and digits. The
    # native string calls avoid a formatter step for every path character.
    plain = value.replace("_", "").replace("-", "").replace("+", "").replace(".", "")
    return not plain or plain.isalnum()


def _relative(value, empty = False):
    if not value:
        return empty
    if len(value) > _MAX_FIELD_BYTES:
        return False
    wrapped = "/" + value + "/"
    if "//" in wrapped or "/./" in wrapped or "/../" in wrapped:
        return False
    return _coordinate_characters(value.replace("/", ""))


def _canonical_label(value):
    if type(value) != "Label" or not _relative(value.package, empty = True) or not _relative(value.name):
        return None
    if not _coordinate_characters(value.repo_name):
        return None
    rendered = "@@%s//%s:%s" % (value.repo_name, value.package, value.name)
    return rendered if len(rendered) <= _MAX_FIELD_BYTES else None


def _file(file):
    if type(file) != "File" or file.owner == None:
        return None
    # Pinned Label.str uses canonical syntax. Only the main repository can
    # omit the two leading at signs under legacy stringification.
    owner = str(file.owner)
    if owner.startswith("//"):
        owner = "@@" + owner
    root = file.root.path
    path = file.path
    if max(len(owner), len(root), len(path)) > _MAX_FIELD_BYTES:
        return None
    return (owner, root, path, file.is_source, file.is_directory, file.is_symlink)


def _wire_safe(text):
    # These separators are already allowed within canonical coordinates.
    # Host decoders check their exact placement and component grammar.
    return _coordinate_characters(text.replace("/", "").replace("@", "").replace(":", ""))


def _first_unsafe(coordinates):
    # The caller has proved that the complete batch contains an unsafe byte.
    # Character-set membership is independent of where strings are joined.
    begin, end = 0, len(coordinates)
    for _ in range(_ROW_BITS):
        if end - begin == 1:
            break
        middle = (begin + end) // 2
        if _wire_safe("".join(coordinates[begin:middle])):
            begin = middle
        else:
            end = middle
    return begin


def _file_wire_size(file, coordinate):
    _, _, _, source, directory, symlink = file
    # Two brackets, five separators, six quotes and three Boolean literals.
    return len(coordinate) + 28 - (1 if source else 0) - (1 if directory else 0) - (1 if symlink else 0)


def _open(reason, members = None, first = None):
    return json.encode(("open", reason, members, first))


def _depset_order(ds):
    # A singleton default-order transitive wrapper preserves the exact
    # NestedSet identity only when the child's order is also default.
    if ds == depset(transitive = [ds]):
        return "default"
    # The remaining orders are exposed by the pinned repr suffix. Its File
    # members and coordinate lengths are already bounded.
    rendered = repr(ds)
    if rendered.endswith("])"):
        return "default"
    for order in ("postorder", "preorder", "topological"):
        if rendered.endswith('], order = "%s")' % order):
            return order
    return None



def _literal(value, cfg = False):
    if type(value) != "string" or len(value) > _MAX_FIELD_BYTES:
        return False
    # Literal identifiers and cfg expressions with a path-free alphabet.
    # In particular no slash, backslash or colon can enter this proof.
    return _coordinate_characters(value.replace("=", "").replace('"', "") if cfg else value)


def _bounded(body, budget):
    return body if len(body) <= budget else _open("wire_limit")


def _field(name, provider, budget, file_budget):
    if name not in _LITERALS + _BOOLEANS + _FILES + _FILE_SETS + ("owner", "cfgs", "rustc_env_files"):
        return _open("unsupported_schema")
    if not hasattr(provider, name):
        return _bounded(json.encode(("absent",)), budget)
    value = getattr(provider, name)
    if value == None and name in ("metadata", "rustc_output", "rustc_rmeta_output", "wrapped_crate_type"):
        return _bounded(json.encode(("none",)), budget)
    if name in _LITERALS:
        return _bounded(json.encode(("text", value)), budget) if _literal(value) else _open("unsupported_shape")
    if name in _BOOLEANS:
        return _bounded(json.encode(("bool", value)), budget) if type(value) == "bool" else _open("unsupported_shape")
    if name == "owner":
        rendered = _canonical_label(value)
        return _bounded(json.encode(("label", rendered)), budget) if rendered != None else _open("unsupported_shape")
    if name in _FILES:
        if file_budget[0] == 0:
            return _open("member_limit")
        file_budget[0] -= 1
        file = _file(value)
        if file == None or file[4] or file[5] or not _wire_safe("".join(file[:3])):
            return _open("unsupported_file")
        return _bounded(json.encode(("file", file)), budget)
    if name == "cfgs":
        if type(value) != "list" or len(value) > _MAX_ROWS:
            return _open("unsupported_shape")
        encoded = []
        size = len('["strings",[]]')
        for member in value:
            if not _literal(member, cfg = True):
                return _open("unsupported_shape")
            row = json.encode(member)
            size += len(row) + 1
            if size > budget:
                return _open("wire_limit")
            encoded.append(row)
        return _bounded('["strings",[' + ",".join(encoded) + ']]', budget)
    if name == "rustc_env_files":
        if type(value) != "list":
            return _open("unsupported_shape")
        members = value
    else:
        if type(value) != "depset":
            return _open("unsupported_shape")
        members = value.to_list()
    count = len(members)
    if count > _MAX_ROWS or count > file_budget[0]:
        return _open("member_limit")
    file_budget[0] -= count
    files, coordinates = [], []
    size = len('["depset","",[]]') + max(0, count - 1)
    for member in members:
        file = _file(member)
        if file == None or file[4] or file[5]:
            return _open("unsupported_file")
        coordinate = "".join(file[:3])
        size += _file_wire_size(file, coordinate)
        if size > budget:
            return _open("wire_limit")
        files.append(file)
        coordinates.append(coordinate)
    if not _wire_safe("".join(coordinates)):
        return _open("unsupported_file")
    if name == "rustc_env_files":
        return _bounded(json.encode(("files", files)), budget)
    order = _depset_order(value)
    if order == None:
        return _open("depset_order_unavailable")
    return _bounded(json.encode(("depset", order, files)), budget)


def format(target):
    label = _canonical_label(target.label)
    if label == None:
        fail("CrateInfo row lacks a bounded canonical selected label")
    available = providers(target)
    if available == None or _PROVIDER not in available:
        return json.encode((_SECTION, label, None, False, ()))
    provider = available[_PROVIDER]
    schema = all([name in _FIELDS for name in dir(provider)]) and all([hasattr(provider, name) for name in _REQUIRED])
    prefix = json.encode((_SECTION, label, _PROVIDER, schema))[:-1] + ",["
    size = len(prefix) + 3
    rows = []
    file_budget = [_MAX_ROWS]
    for i, name in enumerate(_FIELDS):
        head = "[" + json.encode(name) + ","
        left = _MAX_RECEIPT_BYTES - size - (len(_FIELDS) - i - 1) * _FALLBACK_BYTES
        value = _field(name, provider, left - len(head) - 2, file_budget)
        row = head + value + "]"
        if len(row) + 1 > left:
            row = head + _open("wire_limit") + "]"
        size += len(row) + 1
        rows.append(row)
    return prefix + ",".join(rows) + "]]"
