# Stock cquery observer: only equality against a real Target's canonically
# keyed provider can certify a nested member's nominal identity.
_BUILD_PROVIDER = "@@rules_rust+//rust/private:providers.bzl%BuildInfo"
_CRATE_PROVIDER = "@@rules_rust+//rust/private:providers.bzl%CrateInfo"
_BUILD_FIELDS = ("compile_data", "dep_env", "flags", "link_search_paths", "linker_flags", "out_dir", "rustc_env")
_MAX_BUILD_INFO_ROWS = 128
_MAX_TARGET_WITNESSES = 512
_MAX_NOMINAL_PROBES = 4096

def _build_info_witnesses(available, dep):
    witnesses = []
    if _BUILD_PROVIDER in available:
        witnesses.append(available[_BUILD_PROVIDER])
    crates = []
    if _CRATE_PROVIDER in available:
        crates.append(available[_CRATE_PROVIDER])
    transitive = getattr(dep, "transitive_crates", None)
    if type(transitive) == "depset":
        members = transitive.to_list()
        if len(members) <= _MAX_ROWS:
            crates.extend(members)
    # These are discovery paths, not assertions about the enclosing struct's
    # constructor. providers() on the actual Target supplies nominal authority.
    visited = 0
    for crate in crates:
        aliases = getattr(crate, "aliases", None)
        targets = getattr(crate, "compile_data_targets", None)
        lists = []
        if type(aliases) == "dict":
            lists.append(aliases.keys())
        if type(targets) == "depset":
            lists.append(targets.to_list())
        for candidates in lists:
            if len(candidates) > _MAX_TARGET_WITNESSES - visited:
                return witnesses
            for target in candidates:
                visited += 1
                if type(target) != "Target":
                    continue
                values = providers(target)
                if values != None and _BUILD_PROVIDER in values:
                    witnesses.append(values[_BUILD_PROVIDER])
                    if len(witnesses) == _MAX_BUILD_INFO_ROWS:
                        return witnesses
    return witnesses

def _build_info_members(value, members, available, dep, budget, file_budget):
    if len(members) > _MAX_BUILD_INFO_ROWS:
        return _open("member_limit")
    # Pinned collect_deps constructs this member set in default order. Only
    # the existing exact identity probe admits that order.
    if value != depset(transitive = [value]):
        return _open("depset_order_unavailable")
    witnesses = _build_info_witnesses(available, dep)
    probes = _MAX_NOMINAL_PROBES
    opening = '["build_infos","default",['
    size = len(opening) + 2
    rows = []
    for member in members:
        if dir(member) != list(_BUILD_FIELDS):
            return _open("nested_identity_unavailable", len(members), 0)
        nominal = False
        for witness in witnesses:
            if probes == 0:
                break
            probes -= 1
            if member == witness:
                nominal = True
                break
        head = "[" + ("true" if nominal else "false") + ",["
        row_size = len(head) + 2
        fields = []
        for name in _BUILD_FIELDS:
            # Reuse precisely the ordinary optional-File and File-depset
            # projection, including its aggregate File debit.
            encoded = _simple_field(name, member, budget - size - row_size - 1, file_budget, build = True)
            row_size += len(encoded) + (1 if fields else 0)
            if size + row_size + (1 if rows else 0) > budget:
                return _open("wire_limit")
            fields.append(encoded)
        rows.append(head + ",".join(fields) + "]]")
        size += row_size + (1 if len(rows) > 1 else 0)
    return opening + ",".join(rows) + "]]"

def _field(name, provider, budget, file_budget, available):
    if name == "transitive_build_infos":
        value = getattr(provider, name, None)
        if type(value) == "depset":
            members = value.to_list()
            if members:
                return _build_info_members(value, members, available, provider, budget, file_budget)
    return _simple_field(name, provider, budget, file_budget)
