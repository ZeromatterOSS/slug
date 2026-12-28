# Measured experiments from Zabel, Buck2 and Blaze

## Current donor leads

Use this guide only for a gap selected by the [current packet](current-packet.md#next-check).
These are **concepts and test designs**. No source import or additional
work queue is approved. [Stage 9](09-v1-extraction-ledger.md#extraction-rule)
governs extraction. Bazel 9.2.0 owns compatibility. Keep Rust, DICE,
`starlark-rust`, producer-owned semantics and the REAPI execution boundary.

| First observation | Read only this section |
|---|---|
| Repeated toolchain scans after successful analysis | [Registration](#count-repeated-registration-work-first) |
| Heap growth or a hot allocation site | [Layout](#select-a-layout-from-live-data) |
| A long wait, serial dependency or unexpected recomputation | [Buck2](#buck2) |
| Warm and fresh requests disagree, or old values stay live | [Blaze](#blaze) |

Before editing, name one producer, one workload, the claimed saving, a
numeric rejection threshold and the correctness controls. Capture the
baseline first. Separate diagnostic counters from uninstrumented timings.
Use [matched command comparisons](08-ruleset-and-command-conformance.md#matched-command-comparisons)
for elapsed time, peak and post-drain memory. Reject a change that shifts
cost to another phase, breaks a protected result or misses the declared
threshold. A donor measurement cannot predict Slug's result.

### Zabel

The local `../zabel` drop mentions v0.0.11 but lacks Git metadata and a
top-level license. Use the SHA-256 prefixes below to identify individual
files. Do not copy code or conflate it with historical reviews of
`0795445f3ab60f4e49070bdd0b94425c5610f73a` or
`c7298478e2e56262a2f438e9c065325744c9f0fc`.

#### Count repeated registration work first

Zabel's 11 June warm LLVM Cquery retained 26,937 sorted rows. Direct edges
fell from 6,406,464 to 260,806, maximum RSS from 768,966,656 to 436,158,464
bytes and elapsed time from 15.37 to 9.18 s. See `WORKLOG.md`
(`6761e2151c8f606b`) and `RegisteredToolchainsKey` in
`src/toolchain/session_loaded_native_toolchain_inputs_projection.zig`
(`1ff43797938d6cf7`). Test for duplicated work before proposing a shared key.

1. Inspect Analysis [compute_configured_toolchain_resolution](../../../../app/slug_analysis_v2/src/dice.rs)
   and its existing platform and registration expansion dependencies.
   The feature-only [probe](../../../../app/slug_analysis_v2/src/dice/toolchain_resolution_probe.rs)
   uses process-wide counters. Entry minus returned Needs cannot count
   successes. In an isolated diagnostic run count completed declaration,
   type, setting and constraint visits separately from retries, Needs,
   errors and cancellations. Bound samples and mark overflow.
2. Group by workspace, revision, structural configuration, mode and tracked
   registration inputs. Count distinct requirements and execution preferences.
   Stop unless two distinct successful resolutions repeat material work on
   the same ordered prefix with identical dependencies.
3. Use two requirements against one registration list. Reorder the list,
   change a setting, break a declaration, restore and cancel. Check Bazel
   `RegisteredToolchainsFunction` and its test for wildcard exclusions,
   ordering, target-setting errors and reload. Distinguish explicit and
   wildcard declaration aliases via `FilteringPolicies.ruleTypeExplicit("toolchain")`
   from type aliases in `ToolchainTypeLookupUtilTest.testToolchainTypeLookup_toolchainAlias`.
4. Only if selected, share the proven prefix as one immutable Analysis DICE
   value. Preserve the empty-requirement path, validation order, first error,
   Need and [declaration laziness](wp1213-toolchain-declaration-laziness-acceptance-2026-10-13.json).
   No early implementation loads or partial-success reuse. Keep filtering,
   platform matching, preferences and exec groups with their consumers.
   Require one completed scan per unchanged group, fewer net edges and a
   measured time or retained-byte saving including publication and release.

Run these controls on the corresponding `slug_analysis_v2` library test
binary. Resolve `exe` as in [focused validation](../../../../.codex/skills/slug-agent-orchestration/references/validation.md).
Check three tests passed. Measure successful scans separately.

```sh
set -- dice::registration_error_tests::registration_error_shared_identity_restoration_and_release \
       dice::registration_error_tests::registration_error_execution_only_need_outer_and_temporary_release \
       dice::registration_error_tests::candidate_preparation_keeps_toolchain_need_and_outer_failure
python3 scripts/v2_test_preflight.py "${exe:?}" --exact "$@" && "$exe" --exact "$@"
```

#### Select a layout from live data

Use `src/dice/root.zig::SessionStore.memorySnapshotAlloc` (`af9a9ec97e10ba1b`)
as a measurement reference. In Slug inspect `CoreStateHandle::visit` in
`dice/dice/src/impls/core/state.rs` and Core `runtime/probe_observer/family_counts.rs`.
Sample at quiescence after cold acceptance, no-op, edit, restore, discard and
final reader drop. Bound the walk. Report occurrences, distinct live owners,
versions, edges, payload, spare capacity and unmeasured bytes. Count shared
storage once. Track which owner pins it and sample publication/refund overlap
separately. Check the [memory screen](bootstrap-review-2026-12-28.md#memory-screens)
before modeling a change. The measured archive table would save just 1,204
bytes. Reopen only for many simultaneously live multi-input tables.

| Observed cost | Smallest candidate and stop condition |
|---|---|
| Direct File depsets allocate traversal frames | [Analysis](../../../../app/slug_analysis_v2/src/analysis_value/published.rs) now reserves a depth stack in `visit_verified_file_depset_occurrences`. Count direct-only roots and frame allocations. Try a direct-only path with zero frame allocations. Preserve scratch admission, work, original and anchored order, aliases, prefix, refusal, rollback and last drop. Use `analysis_value::published::streamed_file_depset_occurrences_keep_ordered_diamond_and_rewrap_aliases`. Reuse the witness owner. |
| Region buffers dominate live bytes | Histogram live `PublishedNode` variants in Build API `published_value/regions.rs`. The measured 144-byte slot includes even a 24-byte leaf. Model checked region-local IDs and a cold slice for rare functions only after counting alignment, the next-largest variant, spare slots, handles, extra allocation and lookup. Check existing packed aliases and `edge_backing.rs`. Reject on negligible savings, graph-wide rewrites, invalid-ID acceptance, collision, order or release changes. |
| Rendering repeatedly copies full buffers | `RetainedCommandLine::render_with_budget` in `actions/spec.rs` already moves strings. Measure copied bytes and growth by spill class. Only trial direct output for an observed unspilled copy. Preserve parameter bytes, grouping, mapper count, ranges, failure order and rollback. |

Zabel references under `src/analysis/` are `file_depset_action_importer.zig`
(`1c056e386b9ef90f`), `providers.zig` (`c564004afdf7fdac`) and
`spawn_command_line_expansion.zig` (`3c4fcdad4726e0ca`). Its generic
depset split cost 6.693% more cycles with no measured peak win. Removing
134,041,696 bytes of copying elsewhere cut instructions only 0.449% and
raised peak footprint 1.496%. Verify the complete command.

### Buck2

Use `088c75c7e36805df99c3de29062baa95db700b8b` for reference and
[Slug's DICE contract](../../../../docs/developers/dice.md) for implementation.

- **Blocking time.** Compare Buck2 `app/buck2_build_signals_impl/src/`
  (`BuildSignalSender::key_activated`, `backend/longest_path_graph.rs`) with
  Slug `dice/dice/src/api/activation_tracker.rs`, `AuditedRuntimeActivationTracker`
  and Core `runtime/probe_observer/`. Sample one request. Separate retries,
  compute, validation, reuse, writer waits and effects. Follow dependencies
  and wait intervals along the longest blocking chain. Never add overlapping
  waits. Record cancellations and drops. `ComputeFinished` alone cannot prove
  success. Do not retain every key.
- **Over-invalidation.** Buck2 `app/buck2_common/src/legacy_configs/dice.rs`
  uses `compute_opaque` and a projection. Compare `file_ops/dice.rs` with
  Slug `NativePathInputLedger` and `HostPackageInventoryResultProjection`.
  If an unused sibling edit recomputes a hot target, trace
  `compute_configured_package_input`. Project just the proven consumer facts.
  Require reuse on the unused edit and correct changes on a selected edit,
  error and repair. Preserve current path observations, visibility, defaults,
  events and overlapping-request isolation.
- **Independent reads.** Compare `try_compute_join` in Buck2
  `app/buck2_interpreter_for_build/src/interpreter/dice_calculation_delegate.rs`
  with Slug `compute_external_bzl_children`, which already combines Needs.
  Trial bounded fan-out only on a measured serial pure load chain. Fold in
  source order, preserve first failure, cycles and prints, cancel and drain
  losers. Reject speculative effects or increased work that erases the gain.

Use Loading `projected_inventory_reuses_payload_and_keeps_current_observation_dependencies`
and `observed_registration_projections_reuse_on_refresh_and_recover_from_need`,
Core `cquery_observed_compute_cancellation_discards_child_events_and_recovers`
and `overlapping_post_demand_requests_discard_v1_and_accept_only_v2`.
[Retry hints](wp1225-registration-retry-hints-trial-2026-11-29.json) saved
10,424 match workers but lost on timing. [Wider concurrency](wp1225-bounded-dice-qualification.json)
hit the deadline. Inspect [history costs](wp1225-dice-history-work-2026-11-28.json)
before changing version retention. Keep the existing engine.

### Blaze

[Blaze at 7a3fb98f][blaze] pins Linux Bazel 9.3.2. Use the [version
policy](08-ruleset-and-command-conformance.md#versioned-compatibility).
Its runtime, interpreter, executor and diagnostic output have no authority
in Slug.

- **Incremental correctness.** Adapt [fuzz][fuzz] and [reuse-check][reuse]
  to one repo-owned fixture. Record a seed and exact edits. Start with an
  equal-size edit, rename/delete/recreate, transitive load or toolchain change,
  broken input and repair. Add missing output, cancellation and restore when
  applicable. After each step compare retained Slug against fresh Slug on
  deterministic fields, then compare exact fields against pinned Bazel.
  Verify exits, label multiplicity and artifact digest/type/mode/link.
  Check events, cache hits and executions separately. Reject stale prints
  or publication of a cancelled revision. Minimize a mismatch before scaling.
- **Retention.** Adapt [arena-growth][arena] and [lattice][lattice]. Warm
  the daemon. Change a loaded constant with unchanged action identity for
  20 edit/restore cycles. Compare live owners, peak and post-drain RSS.
  Extend to 200 on a rising trend within budget. Use a separate bounded
  diamond with known node/edge counts, first 1k nodes then 10k if admitted.
  Measure incremental cost per node and edge and verify release.
- **Narrow compatibility gaps.** For virtual Rustc params compare [compact
  logs][compact] and [parameter writing][params] against Bazel 9.2
  `CompactSpawnLogContext.logFile`. Discriminate same-spelled paths by
  producer, selected input-set membership and actual bytes. For platform
  properties compare [probe][probe] and [projection][projection] with
  `PlatformUtils` and `AssignmentConverterTest`. Check absent, empty and
  overridden values in both Command and Action.
- **Nested sets.** Only on measured visit or fingerprint cost, inspect
  [layout][nested], [visitor][visitor] and [fingerprint cache][fingerprints].
  Compare empty, singleton, duplicate and diamond cases against
  `NestedSetVisitor.java` and the relevant provider. Preserve mapper identity,
  parameter boundaries, occurrences, bounded stack and rollback. Avoid
  global caches, unsafe pointer layouts and duplicate representations.

No Blaze files were copied. For any later leaf verify its license and
transitive origins, preserve applicable notices, mark modifications, include
the license and check [Apache-2.0 section 4][license] and [NOTICE][notice].
Keep Apache-only material distinct from Slug's MIT-or-Apache grant.

## Other deferred ideas

Follow the owning stage for sparse repository-output AC/CAS reuse,
producer-observed progress and [explain or watch](08-ruleset-and-command-conformance.md#85-slug-native-explain-and-watch-extensions).
A cache hit still needs recorded-input validation, exact identity and
verified content. Progress requires observed states and bounded redaction.
Neither may supply semantic facts. The [archive](../plan-history.md#consolidated-snapshot)
preserves the earlier fixture themes, ActionKey source paths and adoption
matrix at lines 203–392 of this file at `4797eb00cf098471f2690825b6cf4707ee71b863`.

[fuzz]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/scripts/incremental/fuzz
[reuse]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/scripts/incremental/reuse-check
[arena]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/scripts/incremental/arena-growth
[lattice]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/scripts/perf/lattice
[nested]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/crates/blaze_collect/src/nestedset/nested_set.rs
[fingerprints]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/crates/blaze_collect/src/nestedset/nested_set_fingerprint_cache.rs
[blaze]: https://github.com/liamwarfield/blaze/tree/7a3fb98fc999f7c8b04e4c2addc5486c757a808d
[compact]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/crates/blaze_exec/src/exec/compact_spawn_log_context.rs
[params]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/crates/blaze_actions/src/actions/parameter_file.rs
[visitor]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/crates/blaze_collect/src/nestedset/nested_set_visitor.rs
[probe]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/scripts/remote/platform-probe
[projection]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/crates/blaze_remote/src/platform_utils.rs
[license]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/LICENSE
[notice]: https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/NOTICE
