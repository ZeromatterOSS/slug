# Writing an implementation packet

Use this guide when choosing or changing a contract. A worker assigned an
existing check can start from the [assignment](slug-v2-subplans/current-packet.md#parallel-assignments).
The [plan](2026-06-26-slug-v2-clean-restart.md#live-status) owns priority,
the [packet](slug-v2-subplans/current-packet.md#next-check) owns dispatch
and the [stage map](2026-06-26-slug-v2-clean-restart.md#stage-map) identifies
the producer. Keep exactly one active packet.

## Required packet record

Write the first check so a new worker can reproduce it from a clean checkout.
Use the following outline. Omit inapplicable details. Link stable decisions
instead of copying them into the prompt.

| Section | Include |
|---|---|
| Next check | One observable result, baseline commit plus local changes, profile, exact command or new test to add, last measured result and expected difference. State what to inspect if it already passes. |
| Evidence | Pin the controlling Bazel source, test or fixture and the observations it actually asserts. For incremental behavior name the matching Buck2 DICE test or documented invariant. Label each claim exact, Slug-native or unsupported/deferred. |
| Decision | Name the natural producer, consumer and ownership boundary. State what changes, what stays closed and how the smallest negative would distinguish a wrong design. |
| Assignments | Name each writer's file allowlist, required predecessor, deliverable and selector. Identify shared files, serial integration order and one independent challenge. A solo worker follows the same order. |
| Validation | Give focused checks, direct consumers, changed public wrappers, environment requirements, expected counts or invariants, failure and rollback tests. State what an unavailable prerequisite leaves unproved. |
| Exit | Define acceptance, first follow-up on failure, excluded scope and concrete reasons to replan. Record the residual risk. |

Prefer one end-to-end behavior over a sequence of diagnostic counters.
Distinguish a wrong value, a missing observation and an exhausted resource.
Choose an experiment only when its possible results lead to different
implementation decisions. State those branches in advance.

## Ownership checks

Apply only the rows affected by the change.

- **DICE.** Identify the key, structural inputs, equality and validity,
  tracked dependencies, projections, cycles, cancellation, sharing and
  downstream cutoff. Decide what stays request-local. A command-side scan,
  second semantic store or direct filesystem read cannot repair a missing
  edge. Follow [DICE ownership](../../../docs/developers/dice.md).
- **Revision.** Pin options, environment, paths, mapping, repository inputs
  and observation certificates. Describe Need, error, event retention,
  final revalidation, promotion, retry and disposal. Exercise warm reuse,
  A/B/A, creation, deletion, overlap and late mutation where relevant.
  Historical Host contents cannot be inferred from a current read.
- **Memory.** Assign each new allocation to service, DICE semantic state,
  nonsemantic cache, command, phase scratch or an asynchronous transfer.
  Identify publication overlap, eviction, cancellation, join, shutdown and
  last release. A retained value cannot borrow a command's scratch or a
  dead evaluator heap. Use the [layout checks](slug-v2-subplans/zabel-adoption-roadmap.md#select-a-layout-from-live-data).
- **Temporary fallback.** Record the violated invariant, owning follow-up,
  exact deletion condition and regression test. An unidentified fallback
  is unready. Ruleset-specific substitutes cannot establish coverage.

## Upstream-test and donor policy

Follow [fixture provenance](slug-v2-subplans/01-compliance-oracle-harness.md#fixture-provenance-contract).
Prefer an existing test that can fail on the proposed defect. Distinguish
exact output, message shape and structured semantic assertions. Check exit,
ordering, multiplicity and failure diagnostics. Use the current writer and
manifest. Explain skipped upstream coverage, record physical and expanded
fixture growth and list affected replays. Start with a focused public case
before a real-workspace stress run.

For each [donor](slug-v2-subplans/zabel-adoption-roadmap.md#current-donor-leads)
choose leaf reuse, concept/test only or avoid. For copied material record
source revision, files, license, notices, modifications and the reason to
prefer it to extending the owner. Follow the [extraction rule](slug-v2-subplans/09-v1-extraction-ledger.md#extraction-rule).
For exact bytes name every ordered input, conditional field, framing rule,
domain separator, producer and consumer. Verify against pinned Bazel 9.2.
A donor vector alone establishes no parity.

## Performance decision discipline

Use [matched commands](slug-v2-subplans/08-ruleset-and-command-conformance.md#matched-command-comparisons)
for product claims. For a demonstrated hot path, predeclare the metric,
bound, noise rule and rejection threshold. Compare control and candidate
with alternating order, equal outputs and RPC invariants. Record workload,
cache state, time, peak and retained memory, instructions and cycles when
available. Reject a shifted cost or regression outside the declared band.
Preserve the decisive measurement for rejected trials.

## Delegating one implementation step

The root supplies the smallest fixture and assigns separate writers.
A reader can identify an invariant or reduce a failure while a writer
owns the shared path. Serialize Cargo per target directory and isolate
stateful runs. Use the [worker instructions](../../../.codex/skills/slug-agent-orchestration/references/implementation-worker.md)
and [review instructions](../../../.codex/skills/slug-agent-orchestration/references/design-reviewer.md).
Keep design review inside the packet when the decision is bounded.
Replan for a contradicted contract, missing prerequisite or new ownership,
authority or resource decision. Fix routine invocation and implementation
failures within scope.

## Readiness and closure

For M7A, identify the [row](slug-v2-subplans/bootstrap-readiness.md#delivery-order)
and its demanding target. Protected evidence can narrow the cause. Acceptance
needs the ordinary result at the row's stated scope. For M8 keep the graph
comparison and stage1/stage2 proof independent. A hash or successful build
does not establish these gates. Record the changed behavior, executed
selectors and counts, unchanged controls and earliest remaining gap.

## Complexity and document hygiene

Review the split when a production file exceeds 2,000 lines, a function
exceeds 150, responsibilities mix, or validation, traversal and registration
repeat. Name a bounded split or a concrete reason to keep the owner cohesive.
Growth estimates trigger review. Respect actual user limits separately.

At rollover replace the active check. Keep at most one compact predecessor
summary. When a stage completes, retain only live invariants, proof limits
and future gates that still have consumers. Archive the original by immutable
commit, path and useful range in [plan history](plan-history.md). Verify
`git show <revision>:<path>`, remove old work orders from the active tree
and repair incoming references. Never change acceptance or discard an open
decision during compaction. Keep authenticated receipt paths stable.

Keep exactly one `Packet: WP-...` line in both the plan and manifest.
Run `python3 -B scripts/v2_plan_status.py`, check links and anchored sections,
then run `git diff --check`. See the [validation guide](../../../.codex/skills/slug-agent-orchestration/references/validation.md)
for code and oracle work.
