---
name: slug-agent-orchestration
description: Execute or revise the Slug V2 implementation plan through cohesive capability packets, delegation, review, validation and integration.
---

# Slug Agent Orchestration

The root owns priority, architecture, integration, scheduling and commits.
`AGENTS.md` owns project invariants, including the ban on ruleset-specific
semantic adapters. Historical acceptance never overrides current policy.

## Start

1. Read `AGENTS.md`, the canonical plan's Live Status and
   `thoughts/shared/plans/slug-v2-subplans/current-packet.md`.
2. Check `git status --short --branch` and overlapping dirty diffs. Preserve
   active work; do not reconstruct or discard candidates for routine failures.
3. Compare the single `Packet:` marker in canonical and manifest. The root
   reconciles a mismatch before delegation; workers report it.
4. Read only relevant owner contracts and evidence. Stage 9 applies to retained
   representation/reuse work; the adoption roadmap applies only when selected.
   Historical current/next/stop text is evidence, never scheduling authority.

Before revising a packet, use the
[authoring guide](../../../thoughts/shared/plans/slug-v2-plan-authoring-guide.md).
Run `python3 scripts/v2_plan_status.py` after scheduling edits. Inspect running
agents, Cargo and `slugd` before overlapping or daemon-sensitive work.

## Deliver a capability

A packet advances a named public bootstrap command through one reusable API or
behavior family. Keep source research, implementation, fixture preparation,
corrections and proof together while outcome and ownership remain unchanged.
Individual source files, metadata entries, allowlist rows and invocation fixes
are packet details, not successor packets. Batch demanded prerequisite discovery
within existing observation, permission and resource boundaries.

Split only when a new architectural decision prevents an implementable contract
or the work has independent observable outcomes. A new boundary needs review,
not automatically a separate design packet. Resolve decisions within the current
packet where possible. Do not extend source-authenticated recipes or caller
profiles to advance a probe; replace them with actual API compatibility.

The manifest contains the current delta and links inherited contracts. Reuse
accepted discriminating evidence; add tests/oracles only for a demonstrated gap.
Use `references/implementation-worker.md` for delegation and
`references/parity-source-anchors.md` only for a listed changed surface.

## Delegate and review

Prefer three parallel workers when independent useful tasks and capacity permit;
use fewer for small or sequential work. Give writers disjoint owners/worktrees,
reuse finishing workers, and reduce concurrency for actual conflicts or resource
pressure. Use the user's model and latest usage guidance. Read routing logs only
when an analogous decision is unclear; staffing is not a quota.

Pass packet path, baseline/dirty ownership, validation summary and a concrete
question with `fork_turns="none"` unless conversation is essential. Never run
concurrent Cargo commands in one target directory. Serialize native freshness
tests that observe shared ancestor paths.

Obtain independent design and final review for shared public boundaries,
semantic identity/ownership, DICE locking, lifecycle risk and milestone closure.
Use `references/design-reviewer.md`; review consequential decisions before code,
then the actual diff and discriminating evidence. Reuse the reviewer and inspect
only affected deltas on correction. Routine compiler, selector, formatting or
invocation fixes need no new architectural review.

## Recover within the contract

- Invocation/environment failure: correct the invocation within permissions and
  rerun only the missing gate. Zero selected tests proves nothing.
- Implementation failure: fix within the accepted owner/outcome, invalidating
  only affected evidence. Repeated failure at one boundary calls for an
  owner-level diagnosis; another probe must test a changed hypothesis.
- Design/prerequisite failure: replan only for a contradicted contract, changed
  ownership/compatibility decision, unavailable prerequisite or authorization.
  Name the decision; REPLAN alone is not a user-permission request.
- Resource limit: stop that operation, preserve evidence and choose a justified
  smaller check or revise the operation within user limits. An incomplete probe
  is neither a semantic failure nor a completed-command memory comparison.

Keep substantial unfinished candidates with base revision and validation receipt
on a local review branch/worktree. Preservation is not acceptance. Reconcile
landed prerequisites, preserve valid results, and integrate coupled semantic
changes atomically; never land partial activation to bypass an unmet gate.

Compile separately from workload measurement. Apply the same-command memory
rule in `AGENTS.md`; operational safety caps and internal probe budgets are
separate. Optimize a demonstrated allocation/retention problem with a changed
hypothesis and comparable measurements, not a succession of cap failures.
Allow necessary task time; examine recurring work over three minutes. Tests over
roughly 30 seconds need a reason smaller checks cannot establish the evidence;
longer tests run infrequently. Historical 12/15-second test and 60-second
preparation limits are not general user ceilings. Preserve explicit user caps.

## Validate and close

| Change | Minimum validation |
|---|---|
| Documents/instructions | Source, link/structure and diff checks |
| Oracle only | Focused harness and affected/protected fixtures |
| Private/local Rust | Focused owner tests and one direct compile dependent |
| Public/cross-crate Rust | Focused owner tests and named direct dependents |
| DICE/daemon/platform | Relevant lifecycle and cross-target gates |

Resolve pinned Cargo/rustc/rustdoc/rustfmt with `rustup which --toolchain
<channel>` from `rust-toolchain`. Compile tests with `--no-run` and Cargo JSON;
select actual executables. Batch selectors per executable through
`python3 scripts/v2_test_preflight.py <executable> --exact <names...>`.
Rebuilds invalidate preflight; added selectors need coverage. Preflight is not
execution. Explicit ignored probes use their supervised ignored-selector check.
Check Unix-socket capability in the actual environment before daemon tests.

Run broader suites once at integration/milestone boundaries. Reviewers rerun
only missing, stale or suspect evidence. Attribute baseline failures to their
recorded revision/environment. Receipts include command, exit status, selected/
passed count, elapsed time and relevant failure output. Fresh-root Bazel replay
is needed for state/non-hermetic behavior, not every correction.

Reuse deterministic fixtures and prune nondiscriminating copies. Check fixture
growth before the sixth accepted packet or +100 files/+10,000 text lines since
the last checkpoint; preserve provenance, isolation and exact outputs.
Materialization tests use the current writer/manifest. Format changed Rust and
run `git diff --check`.

At acceptance or a genuine blocker, update the owner contract only for changed
architecture/gates, and canonical/manifest only for scheduling. Keep completed
chronology in receipts/Git, not active plans. Record elapsed and compile/test/
review time where available plus the public command or capability advanced.
Commit accepted work with compact evidence; no status commit per correction or
separate reporting packet. Record only reusable lessons in routing logs.
