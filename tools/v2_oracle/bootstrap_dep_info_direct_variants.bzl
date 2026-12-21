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

def _direct_aliases(value, available, budget, file_budget, probes):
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
        if probes[0] == 0:
            return _open("member_limit")
        probes[0] -= 1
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

# The host substitutes only library and proc-macro declarations from the
# pinned cargo-bazel lock. The selected root has its own pinned BUILD.
_CRATE_KINDS = {}

def _provider_witnesses(available, probes):
    # rules_rust 0.73 rust/private/{rust,utils,rustc}.bzl: transform_deps
    # reads Target[BuildInfo] and Target[CrateInfo]. collect_deps propagates
    # BuildInfos even across proc macros whose crates it omits from
    # transitive_crates. Never seed this walk from the members under test.
    pending = [available[_CRATE_PROVIDER]]
    seen = {}
    witnesses = []
    left = _MAX_TARGET_WITNESSES
    for index in range(_MAX_TARGET_WITNESSES + 1):
        if index == len(pending):
            break
        crate = pending[index]
        for attr in ("deps", "proc_macro_deps"):
            deps = getattr(crate, attr, None)
            if type(deps) != "depset" or deps != depset(transitive = [deps]):
                return [], {}
            variants = deps.to_list()
            # Include the root deps inspected separately by _direct_aliases.
            cost = len(variants) * (2 if index == 0 and attr == "deps" else 1)
            if cost > left:
                return [], {}
            left -= cost
            for variant in variants:
                if dir(variant) != list(_DIRECT_VARIANT_FIELDS) or variant.crate_group_info != None:
                    return [], {}
                child = variant.crate_info
                if child == None:
                    if variant.build_info != None:
                        if len(witnesses) == _MAX_BUILD_INFO_ROWS:
                            return [], {}
                        witnesses.append(variant.build_info)
                    continue
                owner = _canonical_label(getattr(child, "owner", None))
                output = getattr(child, "output", None)
                if owner not in _CRATE_KINDS or _CRATE_KINDS[owner] != getattr(child, "type", None):
                    return [], {}
                if type(output) != "File" or output.is_source or output.is_directory or output.is_symlink or output.owner != child.owner:
                    return [], {}
                # Validate every repeated edge before sharing a configured
                # File's one independently reachable provider.
                if output in seen:
                    if probes[0] == 0:
                        return [], {}
                    probes[0] -= 1
                    if seen[output] != child:
                        return [], {}
                else:
                    seen[output] = child
                    pending.append(child)
    return witnesses, seen

def _closure(available):
    probes = [_MAX_NOMINAL_PROBES]
    builds, crates = _provider_witnesses(available, probes)
    return struct(available = available, builds = builds, crates = crates, probes = probes, outputs = [])

def _crate_members(value, closure, budget):
    if value != depset(transitive = [value]):
        return _open("depset_order_unavailable")
    members = value.to_list()
    if not members or len(members) > _MAX_BUILD_INFO_ROWS:
        return _open("member_limit")
    # The independent walk includes dependencies behind proc macros.
    # Only the already emitted, ordered File field determines membership.
    if len(members) != len(closure.outputs):
        return _open("nested_identity_unavailable", len(members), 0)
    opening = '["crate_members","default",['
    size = len(opening) + 2
    rows = []
    paths = {}
    for child, output in zip(members, closure.outputs):
        if closure.probes[0] < 2:
            return _open("member_limit")
        closure.probes[0] -= 2
        witness = closure.crates.get(output)
        if witness == None or child != witness or child.output != output or output.path in paths:
            return _open("nested_identity_unavailable", len(members), 0)
        paths[output.path] = True
        name = getattr(child, "name", None)
        if type(name) != "string" or not name or len(name) > _MAX_FIELD_BYTES:
            return _open("wire_limit")
        plain = name.replace("_", "")
        if plain and not plain.isalnum():
            return _open("wire_limit")
        row = json.encode((name, child.type))
        size += len(row) + (1 if rows else 0)
        if size > budget:
            return _open("wire_limit")
        rows.append(row)
    return opening + ",".join(rows) + "]]"

def _field(name, provider, budget, file_budget, closure):
    if name in ("direct_crates", "transitive_build_infos", "transitive_crates"):
        value = getattr(provider, name, None)
        if type(value) == "depset" and value:
            if name == "direct_crates":
                return _direct_aliases(value, closure.available, budget, file_budget, closure.probes)
            if name == "transitive_crates":
                return _crate_members(value, closure, budget)
            return _build_info_members(value, value.to_list(), closure, budget, file_budget)
    outputs = closure.outputs if name == "transitive_crate_outputs" else None
    return _simple_field(name, provider, budget, file_budget, outputs = outputs)
