# Stage 1 · Oracle evidence

Use this contract when the [current packet](current-packet.md) needs new
evidence. First check whether an existing fixture already distinguishes the
expected result from the failure.

## Canonical Bazel 9 baseline

Use Bazel **9.2.0** at `8220c6198837d5c13d53fea211cf3282aa12408a`.
Verify the binary and read the pinned source with
`git -C ../bazel show 8220c6198837d5c13d53fea211cf3282aa12408a:<path>`.
Regenerate and independently verify older results before relying on them.
[Stage 8](08-ruleset-and-command-conformance.md#versioned-compatibility)
owns comparisons with later releases and promotion of a new pin.

## Fixture provenance contract

For each new or refreshed case under `tests/v2_oracle/fixtures/<name>/`,
retain the workspace, ordered commands, expected exits, mutations and
comparison modes in the fixture and its `fixture.toml`. The `[provenance]`
table or equivalent manifest consumed by the runner must record

- `bazel_release`, `bazel_commit` and `source_anchors` with exact upstream
  paths and migrated test classes, methods or shell functions
- `translation_notes` covering reduced scope, platform, normalization and
  any skipped upstream behavior
- `generation_command` and a separate `verification_command` for the expected
  artifacts, including any required input preparation.

[fixture.py](../../../../tools/v2_oracle_lib/fixture.py) permits missing
provenance on legacy cases. Check the actual inputs and expected command rows
before using a passing run as evidence. A standalone captured bundle needs the
same provenance, a reproducible consumer and explicit assertions for each claim.

## Choose an assertion that can fail

[compare.py](../../../../tools/v2_oracle_lib/compare.py) checks commands in
order. With an oracle row it compares the exit code in every mode. Without
one, the runner can still pass on declared expectations alone.

| Mode | What the harness compares |
|---|---|
| `exact` | Normalized stdout and stderr and the output manifest against the oracle. Assert raw bytes separately where normalization could hide a difference. |
| `message_shape` | Declared contains and regex assertions. Supply both tool-specific sets if the diagnostics differ. |
| `semantic` | Declared assertions and a nonempty expected manifest. Use a focused comparator for graph edges, order, multiplicity or other structured claims. |

At `4797eb00c`, 32 `message_shape` rows have no stream assertions. Before
claiming dependency topology from the two `exec-configured-label-attributes`
Cqueries or expansion from the five positive `registration-target-pattern-syntax`
Queries, check the actual labels and exclusions. Show a wrong result with the
same exit status fails. Apply this check to any affected row as it is reused.

## Verify the affected case

1. Keep generation, independent Bazel replay and rebuilt Slug replay in
   separate clean runs. Preserve the same output base **within** a mutation
   sequence. Keep the ordering and synchronization of concurrent fixtures.
2. For a new or intentionally refreshed generic oracle, run the first line
   below and inspect the changes to `expected/oracle.json`. For an unchanged
   oracle start with the second line. Substitute the fixture name in `case_name`.

   ```sh
   python3 -B -m tools.v2_oracle run --fixture "$case_name" --tool bazel --bazel "$BAZEL_9_BIN" --update-expected
   python3 -B -m tools.v2_oracle run --fixture "$case_name" --tool bazel --bazel "$BAZEL_9_BIN"
   python3 -B -m tools.v2_oracle run --fixture "$case_name" --tool slug --slug "$SLUG_V2_BIN"
   ```

3. For harness edits, check discovery with `python3 -B -m tools.v2_oracle list`
   and select affected tests in `tests/v2_oracle/test_v2_oracle.py`, such as
   `test_fixture_parser_reads_file_operations_and_provenance` and
   `test_compare_selects_only_matching_tool_message_shape`. For remote actions
   also verify [REAPI evidence](../../../../tools/v2_oracle/README.md#local-reapi-smoke).
4. Apply the [fixture growth review](../../../../.codex/skills/slug-agent-orchestration/references/validation.md#daemons-oracles-and-large-runs)
   to changes since the latest accepted reset (WP877 at `8541e15dc` as of
   this review). Count physical and expanded payloads, commands and symlinks.
   Check duplicated content for distinct purpose and replay every affected
   consumer after pruning.
