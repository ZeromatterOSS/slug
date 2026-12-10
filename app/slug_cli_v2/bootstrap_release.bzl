"""Build settings and the reviewed source inputs for the installed bootstrap image."""

def _bool_flag_impl(_ctx):
    return [DefaultInfo()]

bootstrap_bool_flag = rule(
    implementation = _bool_flag_impl,
    build_setting = config.bool(flag = True),
)

def _bootstrap_source_impl(ctx):
    source = ctx.file.source
    if source == None or not source.is_source:
        fail("%s requires a reviewed source file selected by its bootstrap flag" % ctx.label)

    # Keep the execpath named by rustc_env in compile_data. With generated
    # inputs rules_rust can replace sources below its package with symlinks.
    path = source.path
    root = source.root.path
    if root:
        prefix = root + "/"
        if not path.startswith(prefix):
            fail("bootstrap input is outside its declared source root: %s" % source)
        path = path[len(prefix):]
    package = ctx.label.package
    if ctx.label.workspace_root:
        package = ctx.label.workspace_root + "/" + package
    if path.startswith(package + "/"):
        fail("bootstrap input must be outside the Slug CLI package: %s" % source)

    return [DefaultInfo(files = depset([source]))]

bootstrap_source = rule(
    implementation = _bootstrap_source_impl,
    attrs = {
        "source": attr.label(allow_single_file = True, mandatory = True),
    },
)
