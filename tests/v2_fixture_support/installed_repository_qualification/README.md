# Installed repository launcher qualification

Run the qualification as the unprivileged CLI user. The host needs a
root-owned `/usr/bin/bwrap` and `/usr/bin/python3`. Choose a short, protected
local directory for the executable, scratch and daemon socket. Each ancestor
of the executable must be owned by root or the CLI user and disallow group
and other writes.

```bash
cargo build --locked --profile release-symbols -p slug_cli_v2 \
    --example installed_repository_qualification
install -m 0555 target/release-symbols/examples/installed_repository_qualification \
    "$QUALIFICATION_PARENT/slug"
python3 -B tests/v2_fixture_support/installed_repository_qualification/run.py \
    "$QUALIFICATION_PARENT/slug" --output-parent "$QUALIFICATION_PARENT"
```

Bazel builds the installed qualification executable with the helper's release
profile.

```bash
bazel build -c opt --@rules_rust//rust/toolchain/channel=nightly \
    //app/slug_cli_v2:installed_repository_qualification
```

Install `bazel-bin/app/slug_cli_v2/installed_repository_qualification` with
mode `0555` to run the same qualification. Both builds embed the helper from
their own Core dependency graph. The runner assembles the offline registry
and checks one-shot and retained Cqueries, refusal of a foreign
workspace, and two clients contending for a fresh output base. Successful
queries must publish the confinement witness and the same target. The runner
checks the socket peer, retained generation and read-only sealed helper
against the installed image. Shutdown waits for that generation to retire.
The runner discards the workspace and output bases on exit.

The retained requests use the same command and workspace. The runner
leaves a one-byte Host file unchanged, edits it, then restores it. The
repository rule reads that file and copies it into its own root. The
first Execute must report the sequence `A, A, B, A`. A fresh child-generated
nonce in each output detects replay even when the bytes recur. The nonce
is never a command argument or a repository file. This checks the installed
launcher without bootstrap or Cquery admission. Use the default example
features shown above.

The runner temporarily replaces the module extension in each disposable
workspace. It derives a scratch child path, overwrites a file, registers a
provisional repository and requests Execute. The one-shot request and two
consecutive retained requests must each refuse execution at ordinal zero
during admission. No target, print or repository witness may escape.
After restoring the original extension, the runner requires the same
target and a fresh A witness on the same daemon and sealed helper.

The first payload checks retired capabilities, no-new-privileges, seccomp,
and closed setup descriptors. Its Unix socket attempt must return `EPERM`
after the same operation succeeds on the Host. The repository exports its
target after the first nonzero Execute, rooted read, template and delete, and
a second Execute that verifies the same root identity. Each output stream
is capped at 16 KiB.
