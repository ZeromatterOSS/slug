# Only typed empty bodies are independently observable here. The reviewed
# merge producer is still required by the enclosing v2 formatter.
_EMPTY_SETS = (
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
)

def _capture_empty(root, dep, name, budget):
    if name in _EMPTY_SETS:
        if not _charge(budget, 1, 64):
            return ("open",)
        value = _select(root, dep, name)
        # Native depset truth() tests emptiness without flattening nested
        # values. The order helper may inspect repr only after that proof.
        if type(value) != "depset" or value:
            return ("open",)
        order = _order(value, True)
        return ("empty_set", order) if order != None else ("open",)
    if name not in ("compilation_context._module_map", "linking_context._extra_link_time_libraries"):
        return ("open",)
    if not _charge(budget, 1, 64):
        return ("open",)
    parent_name, field = name.split(".")
    parent = _select(root, dep, parent_name)
    if parent == None or not hasattr(parent, field):
        return ("open",)
    value = getattr(parent, field)
    if value == None:
        return ("none",)
    # The pinned merge's ExtraLinkTimeLibrariesInfo has one ordered list.
    # Nonempty libraries retain private callbacks and are still open.
    if (field == "_extra_link_time_libraries" and _schema(value, ("libraries",))
            and type(value.libraries) == "list" and not value.libraries):
        return ("empty_extras",)
    return ("open",)


