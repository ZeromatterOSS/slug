# The host pins the exact selected cache rust_library declaration and
# rules_rust source. transform_deps constructs these direct variants from
# actual canonical Target provider keys; rustc_compile_action retains them.
_DIRECT_VARIANT_FIELDS = ("build_info", "cc_info", "crate_group_info", "crate_info", "dep_info")

def _direct_variants(available):
    crate = available.get(_CRATE_PROVIDER)
    deps = getattr(crate, "deps", None)
    if type(deps) != "depset" or deps != depset(transitive = [deps]):
        return None
    variants = deps.to_list()
    if len(variants) > _MAX_BUILD_INFO_ROWS:
        return None
    for variant in variants:
        if dir(variant) != list(_DIRECT_VARIANT_FIELDS) or variant.crate_group_info != None:
            return None
    return variants

def _direct_aliases(value, available, budget, file_budget):
    if value != depset(transitive = [value]):
        return _open("depset_order_unavailable")
    crate = available.get(_CRATE_PROVIDER)
    variants = _direct_variants(available)
    if variants == None:
        return _open("wire_limit")
    # In the actual cache cohort these are all empty. If a different
    # recipe has aliases, extra named deps or proc macros, keep it open.
    aliases = getattr(crate, "aliases", None)
    extra = getattr(crate, "extra_named_deps", None)
    proc = getattr(crate, "proc_macro_deps", None)
    if type(aliases) != "dict" or aliases or type(extra) != "depset" or extra or type(proc) != "depset" or proc:
        return _open("wire_limit")
    crates = [variant.crate_info for variant in variants if variant.crate_info != None]
    members = value.to_list()
    if not members or len(members) != len(crates) or len(members) > _MAX_BUILD_INFO_ROWS:
        return _open("wire_limit")
    rows = []
    size = len('["direct_aliases","default",[]]')
    for alias, info in zip(members, crates):
        if dir(alias) != ["dep", "name"] or alias.dep != info or alias.name != getattr(info, "name", None):
            return _open("nested_identity_unavailable", len(members), 0)
        name = alias.name
        if type(name) != "string" or not name or len(name) > _MAX_FIELD_BYTES or not _coordinate_characters(name):
            return _open("wire_limit")
        owner = _canonical_label(getattr(info, "owner", None))
        output = _file(getattr(info, "output", None))
        metadata = getattr(info, "metadata", None)
        pipelining = getattr(info, "metadata_supports_pipelining", None)
        if owner == None or output == None or output[0] != owner or output[3] or output[4] or output[5] or type(pipelining) != "bool":
            return _open("wire_limit")
        meta = _file(metadata) if metadata != None else None
        if metadata != None and (meta == None or meta[0] != owner or meta[3] or meta[4] or meta[5]):
            return _open("wire_limit")
        coordinates = "".join(output[:3]) + ("".join(meta[:3]) if meta != None else "")
        if not _wire_safe(coordinates):
            return _open("wire_limit")
        count = 1 if meta == None else 2
        if count > file_budget[0]:
            return _open("member_limit")
        file_budget[0] -= count
        row = json.encode((name, owner, output, meta, pipelining))
        size += len(row) + (1 if rows else 0)
        if size > budget:
            return _open("wire_limit")
        rows.append(row)
    return '["direct_aliases","default",[' + ",".join(rows) + ']]'


