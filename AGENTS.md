# Slug V2

- Inspect `git status --short --branch`, staged and unstaged diffs and untracked
  inputs before editing. Preserve other work, including overlapping hunks.
- Read any named plan or prompt. To follow or continue the [V2 plan](thoughts/shared/plans/2026-06-26-slug-v2-clean-restart.md),
  use [orchestration](.codex/skills/slug-agent-orchestration/SKILL.md).
  Parallelize independent work with disjoint writers. Serialize Cargo per target directory.
- Before changing DICE keys, ownership or locking, read [DICE](docs/developers/dice.md).
  DICE owns semantic state. Never hold a lock across a DICE compute.
- For retained layouts, hashing, interning or allocation accounting, use
  [Buck2 utility reuse](.codex/skills/slug-buck2-utility-reuse/SKILL.md).
  Check the [matched-command](thoughts/shared/plans/slug-v2-subplans/08-ruleset-and-command-conformance.md#matched-command-comparisons)
  peak RSS ceiling of 1.25× Bazel during bring-up.

## Boundaries

- Target Bazel 9+ with Bzlmod. Prove exact behavior against pinned Bazel 9.2.0
  source or fixtures. Label the rest Slug-native or unsupported. No WORKSPACE,
  legacy toolchain resolution or pre-9 compatibility. Port `@bazel_tools` verbatim.
  Add migration shims only on request.
- Evaluate original Starlark through general APIs. Never select substitute
  semantics by ruleset, version, source hash, caller or expected effects.
  Existing adapters remain gaps and cannot establish parity.
- Slug semantics stay Rust-native. No JVM, Java bytecode or Bazel delegation.
  Pinned Bazel is an external oracle. Run build actions through REAPI.
- Track all semantic inputs structurally. Fail closed on unknown inputs.
  Keep display paths, Bazel checksums, ActionKeys and REAPI digests distinct.
- Bazel may load `~/.bazelrc` for authentication. Never inspect, print, copy or
  commit it. Keep secrets and derived credentials out of the checkout and logs.
