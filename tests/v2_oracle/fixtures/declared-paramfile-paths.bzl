def _impl(ctx):
    value = ctx.actions.declare_file("value.txt")
    runner = ctx.actions.declare_file("runner")
    params = ctx.actions.declare_file("recipe.params")
    result = ctx.actions.declare_file("result.txt")
    ctx.actions.write(value, "input")
    ctx.actions.write(runner, "#!/bin/sh\nexit 0\n", is_executable = True)

    recipe = ctx.actions.args()
    recipe.set_param_file_format("multiline")
    recipe.add("before")
    recipe.add(value)
    recipe.add("after")
    ctx.actions.write(params, recipe)

    arguments = ctx.actions.args()
    arguments.add("fixed")
    arguments.add(value)
    arguments.add(params, format = "@%s")
    arguments.add("literal=bazel-out/k8-fastbuild/bin/value.txt")
    arguments.add("done")
    ctx.actions.run(
        outputs = [result],
        inputs = [value, params],
        executable = runner,
        arguments = [arguments],
        env = {"GENERATED": value.path, "LITERAL": "keep=this"},
        mnemonic = "SlugCompareSpawn",
    )
    return [DefaultInfo(files = depset([result]))]

subject = rule(implementation = _impl)
