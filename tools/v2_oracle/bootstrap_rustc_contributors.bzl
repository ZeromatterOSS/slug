"""Pinned Bazel 9.2 cquery formatter for the release Rustc dirname operand."""

_TARGET = "@@//app/slug_cli_v2:slug"
_PROVIDER = "@@rules_rust+//rust/private:providers.bzl%"
_MAX_ROWS = 4096
_MAX_FIELD_BYTES = 4096
_MAX_RECEIPT_BYTES = 1 << 20

def _ascii_coordinate(value, separators):
    if not value or len(value) > _MAX_FIELD_BYTES:
        fail("Rustc contributor coordinate exceeds its bounds")
    plain = value
    for separator in separators:
        plain = plain.replace(separator, "")
    if not plain.isalnum():
        fail("Rustc contributor coordinate is outside the pinned ASCII grammar")

def _canonical_label(value):
    if type(value) != "Label":
        fail("Rustc contributor File lacks its owner Label")
    result = "@@%s//%s:%s" % (value.repo_name, value.package, value.name)
    _ascii_coordinate(result, ("@", "/", ":", "-", "_", ".", "+"))
    return result

def _file_row(file):
    if type(file) != "File" or file.is_source or file.is_directory or file.is_symlink:
        fail("Rustc contributor output is not a regular generated File")
    path = file.path
    _ascii_coordinate(path, ("/", "-", "_", ".", "+"))
    wrapped = "/" + path + "/"
    if "//" in wrapped or "/./" in wrapped or "/../" in wrapped:
        fail("Rustc contributor output path is not contained")

    # Preserve the configured root. Aquery must bind this complete path and
    # owner to one actual producing action/output ID under the same profile.
    root = file.root.path
    parts = root.split("/", 3)
    if (len(parts) != 3 or parts[0] != "bazel-out" or parts[2] != "bin" or
        not path.startswith(root + "/")):
        fail("Rustc contributor output is outside a configured bin root")
    dirname = path.rsplit("/", 1)[0]
    if file.dirname != dirname:
        fail("Rustc contributor dirname differs from its output coordinate")
    return (_canonical_label(file.owner), root, path, dirname)

def format(target):
    if _canonical_label(target.label) != _TARGET:
        fail("Rustc contributor projection requires the release target")
    available = providers(target)
    if available == None or _PROVIDER + "CrateInfo" not in available or _PROVIDER + "DepInfo" not in available:
        fail("Rustc contributor projection requires the pinned release providers")
    primary = _file_row(available[_PROVIDER + "CrateInfo"].output)
    if primary[0] != _TARGET or primary[2] != primary[1] + "/app/slug_cli_v2/slug":
        fail("Rustc contributor projection requires the exact release primary")

    depset = available[_PROVIDER + "DepInfo"].transitive_crates
    if type(depset) != "depset":
        fail("Rustc contributor projection requires DepInfo.transitive_crates")
    # Bazel exposes no bounded iterator over a depset. The supervised Bazel
    # process owns this flattening; the formatter bounds all emitted rows.
    crates = depset.to_list()
    if not crates or len(crates) > _MAX_ROWS:
        fail("Rustc contributor row count exceeds its bound")

    prefix = '{"version":1,"target":"' + _TARGET + '","primary":' + json.encode(primary) + ',"contributors":['
    size = len(prefix) + 3  # Closing array/object and the formatter's LF.
    if size > _MAX_RECEIPT_BYTES:
        fail("Rustc contributor wire bytes exceed their bound")
    rows = []
    files = {}
    for crate in crates:
        file = getattr(crate, "output", None)
        row = _file_row(file)
        path = row[2]
        previous = files.get(path)
        if path == primary[2] or (previous != None and previous != file):
            fail("ambiguous Rustc contributor output path")
        files[path] = file
        # Preserve repeated occurrences and original to_list traversal order.
        encoded = json.encode(row)
        size += len(encoded) + (1 if rows else 0)
        if size > _MAX_RECEIPT_BYTES:
            fail("Rustc contributor wire bytes exceed their bound")
        rows.append(encoded)
    return prefix + ",".join(rows) + "]}"
