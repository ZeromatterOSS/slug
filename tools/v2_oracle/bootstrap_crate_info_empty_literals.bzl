# Observe only complete typed empty collections and exact path-free literals.
_EMPTY_DEPSETS = ("compile_data_targets", "deps", "extra_named_deps", "proc_macro_deps")
_LITERAL_FIELDS = _EMPTY_DEPSETS + ("aliases", "root_path", "rustc_env")

def _env_key(key):
    if type(key) != "string" or not key or len(key) > _MAX_FIELD_BYTES or key[0].isdigit():
        return False
    plain = key.replace("_", "")
    return not plain or plain.isalnum()

def _env_value(value):
    return _literal(value) and value not in (".", "..")

def _field(name, provider, budget, file_budget):
    if name not in _LITERAL_FIELDS:
        return _simple_field(name, provider, budget, file_budget)
    if not hasattr(provider, name):
        return _bounded(json.encode(("absent",)), budget)
    value = getattr(provider, name)
    if name == "root_path":
        # This field is a path under a directory root. Only the empty path
        # is an independent literal; a nonempty path needs its rooted role.
        return _bounded(json.encode(("text", "")), budget) if type(value) == "string" and value == "" else _open("unsupported_shape")
    if name in _EMPTY_DEPSETS:
        if type(value) != "depset" or value:
            return _open("unsupported_shape")
        order = _depset_order(value)
        if order == None:
            return _open("depset_order_unavailable")
        return _bounded(json.encode(("empty_depset", order)), budget)
    if type(value) != "dict" or len(value) > _MAX_ROWS:
        return _open("unsupported_shape")
    if name == "aliases" and value:
        return _open("unsupported_shape")
    rows = []
    size = len('["pairs",[]]')
    for key, member in value.items():
        if not _env_key(key) or not _env_value(member):
            return _open("unsupported_shape")
        row = json.encode((key, member))
        size += len(row) + (1 if rows else 0)
        if size > budget:
            return _open("wire_limit")
        rows.append(row)
    return _bounded('["pairs",[' + ",".join(rows) + ']]', budget)


