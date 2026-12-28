# Focused validation

Run owner tests plus one direct compile dependent for private Rust changes,
all named direct dependents for public changes, and relevant lifecycle or
platform checks. Format changed Rust. Reserve broad runs for integration.
Reuse evidence only for the same inputs and environment. Investigate recurring
runs over three minutes. For tests over 30 seconds explain why a smaller check
cannot establish the result. These are review thresholds.

## Rust

Resolve tools with `rustup which --toolchain <channel> cargo` using `rust-toolchain`.
After copying sources, check Cargo freshness across affected features. Old
mtimes can leave stale binaries. After changes affecting the CLI run
`cargo build -p slug_cli_v2` and verify `SLUG_V2_BIN` points to the rebuilt CLI.

Get test executables from `cargo test … --no-run --message-format=json`.
Set `exe` to the executable path and pass full test names as positional
arguments. Preflight ordinary selectors together for each unchanged binary.

```sh
python3 scripts/v2_test_preflight.py "$exe" --exact "$@" && "$exe" --exact "$@"
```

Verify executed and passed counts. Recheck new names or rebuilt binaries.
For ignored probes verify `--ignored --list`
and use the packet’s supervised invocation. Empty selections prove nothing.

## Daemons, oracles and large runs

- Check socket support. Clean only stale test-owned `slugd` processes before
  and after. Use separate `TMPDIR` parents and serialize shared observed ancestors.
- Run the harness and changed or protected fixtures. Use the current writer
  or manifest. Reserve fresh roots for stateful or nonhermetic differences.
  Review fixture growth before the sixth accepted oracle packet or at +100
  files or +10,000 text lines. Prune only proven redundancy.
- Use [managed NativeLink locally and actiond for VM checks](../../../../tools/v2_oracle/README.md#local-reapi-smoke).
  Record backend, revision, features and environment. Separate compilation
  from runtime measurements. Use one target cache with `CARGO_INCREMENTAL=0` for O3.
- Run solo batches serially in the active checkout. Keep overlays, outputs
  and bounded logs in one external `tools.v2_oracle.scoped_run` slot. Reserve
  free space, enforce `--max-disk-growth-bytes` and verify teardown. After
  interruption stop owned daemons and clean only the recorded slot and marker.
