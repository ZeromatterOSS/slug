# V2 Oracle CLI

Run with Python from the repository root:

```bash
python3 tools/v2_oracle list
python3 tools/v2_oracle run --fixture empty-module-build --bazel /path/to/bazel --update-expected
SLUG_V2_BIN=target/debug/slug python3 tools/v2_oracle run --fixture version-bazel9
```

Runs remove the temporary workspace and output bases after comparison. Pass
`--run-root` or set `SLUG_V2_ORACLE_ROOT` to retain them for debugging.

Configured CLI proofs and the native demand diagnostic share the checkout's
supervised scratch slot. They emit bounded summaries and discard fixtures and
logs on exit. Querying the driver's portable limits needs no scratch space.

`SLUG_V2_BIN` points the harness at the Slug V2 binary created by
`slug_cli_v2`. The harness does not assume the V1 `app/slug` binary is the V2
implementation.

## Local REAPI smoke

Build the ordinary Linux CLI with `cargo build -p slug_cli_v2`. From the
repository root, choose one of these commands. Use `--slug PATH` for a custom
Cargo target directory and `--scratch-dir DIR` for a parent outside the checkout.

```bash
# Start and stop a private NativeLink worker (tested with 1.7.1).
python3 -B -m tools.v2_oracle.local_reapi_smoke

# Use an already running actiond VM on 127.0.0.1:8980.
python3 -B -m tools.v2_oracle.local_reapi_smoke --actiond-port 8980
```

For NativeLink, set `SLUG_V2_NATIVELINK_BIN` or use the sibling
`../nativelink/target/release/nativelink`. For actiond, start
[`serve-vm`](https://github.com/hermeticbuild/actiond#start-the-worker) separately.
The port selects the service by operator declaration. Verify the running
worker and image separately for backend qualification. Neither mode falls
back to another service or a local spawn.

The smoke requests `--remote_default_exec_properties=requires-bash=` and
uses one executor for Execute, AC and CAS. A per-run shell comment forces a
new action even against a warm VM. The two JSON lines record a cold miss
with uploads and a cleared-output hit with the same action digest, file
bytes, path and mode, no new uploads and zero direct-local actions. The
probe only needs Bash builtins. It does not qualify FileWrite tools, full
bootstrap, or the VM itself. The bootstrap runners still require pinned
NativeLink and their own executable and cache observations.

When passing multiple execution properties to Slug, repeat
`--remote_default_exec_properties=key=value` for each property.
Commas belong to the value, as in Bazel 9.2.

## Retained Rust Build comparison

Run the retained Rust Build comparison with the O3
[`installed_repository_qualification`](../../tests/v2_fixture_support/installed_repository_qualification/README.md)
example installed in a protected directory.

```bash
python3 -B -m tools.v2_oracle.rust_build_compare \
  --slug "$installed_slug" --bazel "$bazel_9_2" \
  --bazel-install-base "$bazel_install" --nativelink "$nativelink_1_7_1" \
  --cache-root "$archive_cas" --scratch-dir "$scratch_parent"
```

Each lane verifies exact CrateInfo before timing the first and repeat Builds
on one retained daemon. Both Slug lanes and the final Bazel lane must reproduce
the first pinned Bazel lane's executable bytes. Slug-only comparisons use the
recorded executable digest. The runner checks cache records and reports wall
time and peak daemon RSS in one bounded JSON result.
It creates one temporary run root outside the checkout and removes each lane
before starting the next. Use
`--baseline-slug` in place of both Bazel options for a Slug before-and-after run.
