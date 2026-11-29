"""Apply the installed helper's release profile to its target dependency graph."""

_FLAGS = "@rules_rust//rust/settings:extra_rustc_flags"
_MODE = "//command_line_option:compilation_mode"

def _release(settings, _attr):
    return {
        _FLAGS: settings[_FLAGS] + ["-Cpanic=abort"],
        _MODE: "opt",
    }

_release_transition = transition(
    implementation = _release,
    inputs = [_FLAGS],
    outputs = [_FLAGS, _MODE],
)

def _release_image(ctx):
    return DefaultInfo(files = depset([ctx.file.image]))

release_image = rule(
    implementation = _release_image,
    attrs = {
        "image": attr.label(
            allow_single_file = True,
            cfg = _release_transition,
            mandatory = True,
        ),
        "_allowlist_function_transition": attr.label(
            default = "@bazel_tools//tools/allowlists/function_transition_allowlist",
        ),
    },
)
