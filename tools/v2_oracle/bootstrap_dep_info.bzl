"""Ordinary Bazel 9.2 cquery projection of observable DepInfo fields.

Run through the exact full-checksum configured selection in the accompanying
driver. Original DAG edges and Provider reference aliases have a separate
owner-side proof.
"""

_SECTION = "slug-dep-info-observable-v1"
_PROVIDER = "@@rules_rust+//rust/private:providers.bzl%DepInfo"
_FIELDS = (
    "dep_env",
    "direct_crates",
    "link_search_path_files",
    "transitive_build_infos",
    "transitive_crate_outputs",
    "transitive_crates",
    "transitive_data",
    "transitive_metadata_outputs",
    "transitive_noncrates",
    "transitive_proc_macro_data",
)
_NESTED_PROVIDER = (
    "direct_crates",
    "transitive_build_infos",
    "transitive_crates",
    "transitive_noncrates",
)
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


def _field(name, provider, budget, file_budget):
    if not hasattr(provider, name):
        return _open("field_absent")
    value = getattr(provider, name)
    if name == "dep_env":
        if value == None:
            return json.encode(("none",))
        file_budget[0] -= 1  # dep_env is the first field and projects at most one File.
        file = _file(value)
        if file == None:
            return _open("unsupported_file")
        coordinate = "".join(file[:3])
        if not _wire_safe(coordinate):
            return _open("unsupported_file")
        # ["file",ROW] adds nine bytes beyond the bounded File row.
        if _file_wire_size(file, coordinate) + 9 > budget:
            return _open("wire_limit")
        return json.encode(("file", file))
    if type(value) != "depset":
        return _open("expected_depset")

    # Bazel exposes no bounded depset iterator. The supervised Bazel child
    # owns flattening; no result beyond the original capture cap is emitted.
    members = value.to_list()
    count = len(members)
    if count > _MAX_ROWS:
        return _open("member_limit")
    if count and name in _NESTED_PROVIDER:
        # Nested provider identity is unavailable through the query dialect.
        return _open("nested_identity_unavailable", count, 0)
    if count > file_budget[0]:
        return _open("member_limit")
    # The host already caps the complete capture at this many Files. Reserve
    # each field's attempts before visiting members, including refused fields.
    file_budget[0] -= count

    files, coordinates = [], []
    # Exact compact frame, excluding the order word until it is known.
    size = len('["depset","",[]]') + max(0, count - 1)
    for i, member in enumerate(members):
        file = _file(member)
        if file == None:
            return _open("unsupported_file", count, i)
        coordinate = "".join(file[:3])
        size += _file_wire_size(file, coordinate)
        if size > budget:
            return _open("wire_limit")
        files.append(file)
        coordinates.append(coordinate)
    # The coordinate join and native scan are bounded by the paid raw size.
    # Only this alphabet makes the precomputed JSON size exact in UTF-8.
    if not _wire_safe("".join(coordinates)):
        return _open("unsupported_file", count, _first_unsafe(coordinates))
    order = _depset_order(value)
    if order == None:
        return _open("depset_order_unavailable")
    size += len(order)
    if size > budget:
        return _open("wire_limit")
    encoded = json.encode(("depset", order, files))
    if len(encoded) != size:
        fail("DepInfo compact File JSON byte quote differs")
    return encoded


def format(target):
    label = _canonical_label(target.label)
    if label == None:
        fail("DepInfo row lacks a bounded canonical selected label")
    available = providers(target)
    if available == None or _PROVIDER not in available:
        return json.encode((_SECTION, label, None, False, ()))

    provider = available[_PROVIDER]
    schema = dir(provider) == list(_FIELDS)
    prefix = json.encode((_SECTION, label, _PROVIDER, schema))[:-1] + ",["
    size = len(prefix) + 3  # Closing arrays and the formatter LF.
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
