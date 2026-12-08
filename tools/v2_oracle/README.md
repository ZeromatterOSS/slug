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
