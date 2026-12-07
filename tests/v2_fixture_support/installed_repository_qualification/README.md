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
and checks one-shot cquery, two retained cqueries, refusal of a foreign
workspace, and two clients contending for a fresh output base. Successful
queries must publish the confinement witness and the same target. The runner
checks the socket peer, retained generation and read-only sealed helper
against the installed image. Shutdown waits for that generation to retire.
The runner discards the workspace and output bases on exit.

The first payload checks retired capabilities, no-new-privileges, seccomp,
and closed setup descriptors. Its Unix socket attempt must return `EPERM`
after the same operation succeeds on the Host. The repository exports its
target after the first nonzero Execute, rooted read, template and delete, and
a second Execute that verifies the same root identity. Each output stream
is capped at 16 KiB.
