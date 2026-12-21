# Appended to the configured v5 formatter helpers. A separate cquery on the
# same configuration keeps both observations inside Bazel's step limit.
# Each row preserves source order and identifies its root by exact File.
# _PRESENT contains the pinned CrateInfo fields except absent std_dylib.
def format(target):
    if _canonical_label(target.label) != "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2":
        fail("configured owner")
    available = providers(target)
    if available[_CRATE_PROVIDER].owner != target.label:
        fail("crate provider owner")
    dep = available[_PROVIDER]
    closure = _closure(available)
    crates = dep.transitive_crates
    if crates != depset(transitive = [crates]):
        fail("crate order")
    crates = crates.to_list()
    if not crates or len(crates) > _MAX_BUILD_INFO_ROWS:
        fail("crate count")
    rows = []
    count = 0
    left = 256 * 1024 - 2  # Outer brackets and newline, net of the last comma.
    for c in crates:
        out = c.output
        if not closure.probes[0]:
            fail("crate witness budget")
        closure.probes[0] -= 1
        if c != closure.crates.get(out) or c.owner.package or not c.owner.repo_name:
            fail("configured crate")
        if (dir(c) != _PRESENT or c.metadata != None or c.rustc_output != None or
            c.rustc_rmeta_output != None or c.wrapped_crate_type != None):
            fail("field presence")
        if c.is_test != False or c.metadata_supports_pipelining != False or c.root_path != "" or c.cfgs != []:
            fail("crate literals")
        for empty in (c.data, c.extra_named_deps):
            if empty or empty != depset(transitive = [empty]):
                fail("empty default depset")
        if c.edition not in ("2015", "2018", "2021", "2024") or c.srcs != depset(transitive = [c.srcs]):
            fail("source order or edition")
        if type(c.root) != "File":
            fail("crate root type")
        files = c.srcs.to_list()
        count += len(files)
        if not files or count > _MAX_ROWS:
            fail("source count")
        repo = c.owner.repo_name
        prefix = "external/" + repo + "/"
        names = []
        root = None
        for f in files:
            if type(f) != "File":
                fail("source member type")
            label = f.owner
            if (label.repo_name != repo or label.package or not f.is_source or f.root.path or
                f.is_directory or f.is_symlink or f.path != prefix + label.name):
                fail("source identity")
            if f == c.root:
                root = len(names)
            names.append(label.name)
        if root == None:
            fail("missing crate root")
        row = (out.path, c.edition, root, names)
        left -= len(json.encode(row)) + 1
        if left < 0:
            fail("source budget")
        rows.append(row)
    return json.encode(rows)
