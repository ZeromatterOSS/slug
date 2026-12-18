# Same immutable library rows already emitted by the core field. Source: pinned
# rules_cc 0.2.17 archive SHA256 283fa1cdaaf172337898749cf4b9b1ef5ea269da59540954e51fba0e7b8f277a.
# create_library_to_link.bzl SHA256 5f57423312f24392f106aeb5959485c4f30c54ee2d8e926a45934de51a2455d1;
# lto_compilation_context.bzl SHA256 a17435cd56fa165c71081e99f9af73407f7b4cc1dc086e53771dcf74df81b3f4.
_PRIVATE_LIBRARY_NAMES = (
    "linking_context.linker_inputs.private_library_payload",
    "_legacy_transitive_native_libraries.private_library_payload",
    "dep_info.transitive_noncrates.private_library_payload",
)

def _library_stem(path, short):
    # create_library_to_link.bzl:234-235 strips only these suffixes, then
    # bazel_skylib paths.replace_extension. Refuse ambiguous basenames.
    if short:
        path = path.removesuffix(".pic.a").removesuffix(".nopic.a").removesuffix(".pic.lo")
    basename = path.rsplit("/", 1)[-1]
    if not basename or basename.startswith("."):
        return None
    dot = basename.rfind(".")
    return path[:len(path) - len(basename) + dot] if dot >= 0 else path

def _empty_private(value, lto):
    if value == None:
        return 0
    if lto:
        if not _schema(value, ("lto_bitcode_inputs",)):
            return None
        value = value.lto_bitcode_inputs
    # An empty LTO body is observable. Its nominal provider key is not
    # available to the stock query dialect; the complete verdict stays open.
    return 1 if type(value) == "dict" and not value else None

def _private_library(value, budget):
    if not _charge(budget, 1, 40) or not _schema(value, _LIB_FILE_FIELDS + _LIB_LIST_FIELDS + _LIB_BOOL_FIELDS + _LIB_PRIVATE_FIELDS):
        return None
    identifier = value._library_identifier
    if type(identifier) != "string" or not identifier or not _coordinate(identifier):
        return None
    role = None
    artifact = None
    for index in range(4):
        candidate = getattr(value, _LIB_FILE_FIELDS[index])
        if candidate != None:
            role, artifact = index, candidate
            break
    if type(artifact) != "File" or artifact.is_directory or artifact.is_symlink:
        return None
    if not _coordinate(artifact.short_path) or not _coordinate(artifact.path):
        return None
    if not _charge(budget, 1, len(identifier) + len(artifact.short_path) + len(artifact.path)):
        return None
    # The first present role is authoritative. The other two forms are
    # rules_cc's linked artifact and toolchain runtime library paths.
    choices = (_library_stem(artifact.short_path, True), artifact.path, _library_stem(artifact.path, False))
    derivation = None
    for index in range(len(choices)):
        if identifier == choices[index]:
            derivation = index
            break
    if derivation == None:
        return None
    states = [_empty_private(getattr(value, name), i < 2) for i, name in enumerate(_LIB_PRIVATE_FIELDS[1:])]
    if None in states:
        return None
    return (role, derivation, states[0], states[1], states[2], states[3])

def _private_libraries(values, cores, budget):
    if type(values) != "list" or len(values) != len(cores) or not _charge(budget, len(values), 8 + len(values)):
        return None
    rows = []
    for value in values:
        row = _private_library(value, budget)
        if row == None:
            return None
        rows.append(row)
    return rows

def _capture_private(root, dep, name, core, budget):
    libraries = name == _PRIVATE_LIBRARY_NAMES[1]
    if core[0] != ("libraries" if libraries else "linkers"):
        return ("open",)
    value = _select(root, dep, name)
    if type(value) != "depset":
        return ("open",)
    members = value.to_list()
    if len(members) != len(core[1]) or not _charge(budget, len(members), 8 + len(members)):
        return ("open",)
    if libraries:
        rows = _private_libraries(members, core[1], budget)
        return ("private_libraries", rows) if rows != None else ("open",)
    rows = []
    for member, expected in zip(members, core[1]):
        if not _schema(member, _LINKER_FIELDS):
            return ("open",)
        libraries = _private_libraries(member.libraries, expected[1], budget)
        if libraries == None:
            return ("open",)
        rows.append(libraries)
    return ("private_linkers", rows)

