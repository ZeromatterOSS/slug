# Slug V2 adoption roadmap for Zabel, Blaze and Buck2

## Decision and scheduling boundary

Use [Live Status](../2026-06-26-slug-v2-clean-restart.md#live-status) and the
[current packet](current-packet.md#next-check) to choose work. The checklists
below are a catalog of design and test ideas. Unchecked items can already have
bounded coverage. Check the owning stage and existing tests before adding work.
M1 through M6 have accepted scopes. Preserve them.

1. For M7A, select only a demonstrated gap in the [bootstrap closure](bootstrap-readiness.md#readiness-matrix).
2. After M7A, qualify M8 analysis and the self-hosted fixed point. Release
   the standalone cache library next, followed by M7B and then M9.
3. Keep progress, explain, watch and unrelated rule breadth out of the
   bootstrap path. Admit exact ActionKey projections per family only with
   pinned Bazel 9.2 evidence.

## Current donor leads

These are **concept and test leads**. Order experiments by the first
measured constraint in [the ordinary route](bootstrap-readiness.md#delivery-order).
Use counters in a diagnostic build to select one. Confirm the change with
instrumentation off against the [same workload](08-ruleset-and-command-conformance.md#86-real-workspace-and-measured-performance-ratchet).
The [local screen](bootstrap-review-2026-12-28.md#memory-screens) supplies
inline sizes and a rejected packing idea. No donor speedup is a Slug estimate.

### Zabel

The December source drop in `../zabel` has no Git metadata or top-level
license file. Its changelog includes v0.0.11. Do not identify it with the
earlier v0.0.7 checkout (`0795445f3`) or copy its code. Identify the files
below by the first 16 hex digits of SHA-256. The historical inventory at
`c7298478e2e56262a2f438e9c065325744c9f0fc` remains below.

#### Count repeated registration work first

In `WORKLOG.md` (`6761e2151c8f606b`), 11 June, a warm LLVM Cquery kept
26,937 sorted rows. Direct dependencies fell from 6,406,464 to 260,806,
maximum RSS from 768,966,656 to 436,158,464 bytes and elapsed time from
15.37 to 9.18 s. See `RegisteredToolchainsKey` in
`src/toolchain/session_loaded_native_toolchain_inputs_projection.zig`
(`1ff43797938d6cf7`). It shares ordered declaration preparation by source
and configuration. This suggests reducing graph fan-out before packing edges.

1. In `app/slug_analysis_v2/src/dice.rs::compute_configured_toolchain_resolution`
   check the already shared platform and registration expansion keys. Extend
   `dice/toolchain_resolution_probe.rs` temporarily. Count **completed**
   declaration/type/setting/constraint visits separately from Need exits and
   retries. Group successful resolutions by workspace, revision, structural
   configuration, mode and tracked registration inputs. Count distinct
   requirements and execution preferences in each group.
2. Stop if no material scan repeats across at least two distinct successful
   keys. Otherwise prove the common prefix has identical dependencies. Test
   two requirements against one registration list, then reorder it, change a
   setting, introduce an invalid declaration, restore and cancel. Use pinned
   `RegisteredToolchainsFunction.java` and `RegisteredToolchainsFunctionTest.java`
   under Bazel's `lib/skyframe/toolchains` for target-pattern order, wildcard
   exclusions, target-setting error and reload behavior. Check explicit
   versus wildcard declaration aliases separately against
   `FilteringPolicies.ruleTypeExplicit("toolchain")`. For toolchain **type**
   aliases use `ToolchainTypeLookupUtilTest.testToolchainTypeLookup_toolchainAlias`.
3. Only then extract one immutable ordered DICE value in Analysis. Track the
   inputs through existing dependencies. Keep the empty-requirement fast path,
   required-type validation, Need and first-error order. Leave type filtering,
   platform matching, preference and exec groups with their consumers.
   Preserve [declaration laziness](wp1213-toolchain-declaration-laziness-acceptance-2026-10-13.json).
   Rejected implementations must not trigger repository loads. Never cache
   a partial result as a complete registration. Require one
   completed scan per unchanged group, fewer net edges and a measured time
   or retained-byte win including the producer. Exercise
   `registration_error_shared_identity_restoration_and_release`,
   `registration_error_execution_only_need_outer_and_temporary_release` and
   `candidate_preparation_keeps_toolchain_need_and_outer_failure`.

#### Select a layout from live data

Start with `src/dice/root.zig::SessionStore.memorySnapshotAlloc`
(`af9a9ec97e10ba1b`) for the questions to ask. On Slug, sample at quiescence
after cold acceptance, no-op, edit, restore, discarded request and final
reader drop. Reuse `dice/dice/src/impls/core/state.rs::CoreStateHandle::visit`
and Core's `runtime/probe_observer/family_counts.rs` where available. Bound
the walk. Report logical occurrences, distinct live owners, versions, edges,
payload, spare capacity, unmeasured bytes and temporary peaks separately.
Count a shared allocation once and track who still pins it. Measure overlap
while publishing or refunding a generation separately from steady state.

| Symptom | Smallest experiment and owner | Falsifier or safety check |
|---|---|---|
| Repeated short file-depset walks allocate traversal scratch | See `src/analysis/file_depset_action_importer.zig::Importer.Call.push` (`1c056e386b9ef90f`) and `providers.zig::Builder.finishImpl` (`c564004afdf7fdac`). If the current local `analysis_value/published.rs::visit_verified_file_depset_occurrences` candidate is adopted, count leaf-only roots and frame allocations. Try a direct-only path before allocating a stack. Reuse operation-local scratch on deeper walks. | Require zero traversal-frame allocations on the leaf path. Prove identical ordered raw and anchored occurrences, repeated aliases, shared diamond, depth/work refusal, prefix, rollback and last drop. Reuse the witness owner. Do not create another index. |
| Region storage dominates retained bytes | Histogram live variants by region in `slug_build_api_v2/src/published_value/regions.rs`. A `PublishedNode` slot is 144 bytes even for a 24-byte leaf on the measured build. Model a checked region-local ID and cold slice for rare large functions. Include the next-largest variant, alignment, handles, spare slots, extra allocation and lookup cost. Check existing packed aliases and `edge_backing.rs` first. | Skip if predicted net savings are small or the borrowed API requires a graph rewrite. Test invalid/foreign ID, equality under collision, order, alias identity and release. Compare peak, cycles and retention. Zabel's 7 September generic depset split cost 6.693% more cycles with no measured peak win. |
| Command rendering repeatedly copies full buffers | Compare `src/analysis/spawn_command_line_expansion.zig::Collector.appendRecipe` (`3c4fcdad4726e0ca`) with `actions/spec.rs::RetainedCommandLine::render_with_budget`, which already moves strings. Count growth and copies by spill class. Only trial direct output for an observed unspilled copy. | Preserve parameter bytes and grouping, mapper evaluation count, ranges, failure order and rollback. Zabel removed a step copying 134,041,696 bytes, yet instructions fell only 0.449% and peak footprint rose 1.496%. |

### Buck2

Use the sibling at `088c75c7e36805df99c3de29062baa95db700b8b` for usage
patterns. Slug's [DICE contract](../../../../docs/developers/dice.md) and
vendored API govern changes. Keep revision inputs at the boundary, pure
semantic producers in DICE and effects on the guarded attempt.

- **Find the critical path.** Compare Buck2 `app/buck2_build_signals_impl/src/`
  (`BuildSignalSender::key_activated` and `backend/longest_path_graph.rs`)
  with Slug `dice/dice/src/api/activation_tracker.rs`,
  `AuditedRuntimeActivationTracker` and Core `runtime/probe_observer/`.
  On a bounded diagnostic sample separate root retries, compute, validation,
  reuse, writer waits and effects. Follow dependency and wait intervals to
  the longest blocking chain. Report dropped samples and cancellations.
  `ComputeFinished` alone cannot prove success. Do not sum overlapping waits
  or retain all keys. Remove instrumentation from timing builds.
- **Cut invalidation where facts stay equal.** Buck2
  `app/buck2_common/src/legacy_configs/dice.rs` uses `compute_opaque` and
  a projection for errors. `file_ops/dice.rs::FileChangeTracker::write_to_dice`
  demonstrates changed inputs. Slug already has `NativePathInputLedger`,
  `HostPackageInventoryResultProjection`, registration projections and
  `SemanticBzlEvaluationKey`. If editing an unused sibling recomputes a hot
  target, trace `compute_configured_package_input` to the broad dependency.
  Project only the proven consumer facts. Keep current path observations,
  package defaults, visibility, errors and event provenance. Compare unused
  edits with relevant edits, failure/recovery and overlapping old/new requests.
- **Join only measured independent reads.** Buck2
  `app/buck2_interpreter_for_build/src/interpreter/dice_calculation_delegate.rs`
  uses cycle-aware `try_compute_join`. Slug `bzl_module.rs::compute_external_bzl_children`
  already combines Needs. Trial bounded fan-out only for a measured serial
  pure load chain with independent siblings. Fold in source order, preserve
  first failure, cycle and print order, cancel and drain losers. Reject if
  speculative effects, memory, wait time or extra work erase the win.

Recheck `projected_inventory_reuses_payload_and_keeps_current_observation_dependencies`,
`observed_registration_projections_reuse_on_refresh_and_recover_from_need`,
`cquery_observed_compute_cancellation_discards_child_events_and_recovers`
and `overlapping_post_demand_requests_discard_v1_and_accept_only_v2`.
Avoid a DICE engine rewrite or blanket worker increase. Prior [retry hints](wp1225-registration-retry-hints-trial-2026-11-29.json)
saved 10,424 match workers and lost the timing gate. [Wider concurrency](wp1225-bounded-dice-qualification.json)
hit the deadline. Check the [actual history costs](wp1225-dice-history-work-2026-11-28.json)
before changing version retention.

### Blaze

Updated the review from `b80e3980` to [liamwarfield/blaze at 7a3fb98f][blaze].
Its `UPSTREAM.json` pins Linux Bazel 9.3.2. Use Slug's [versioned
policy](08-ruleset-and-command-conformance.md#versioned-compatibility) for
every semantic comparison. Keep these practices independent of its runtime.

1. **Three-way incremental oracle.** Adapt the ideas in
   [fuzz][fuzz] and [reuse-check][reuse] to one repo-owned fixture.
   After each seeded mutation compare retained Slug, fresh Slug and pinned
   Bazel. Require retained = fresh across all deterministic Slug fields,
   then compare the exact admitted fields to Bazel. Start with equal-size
   edit, rename/delete/recreate, transitive load or toolchain edit, broken
   input, repair, missing output, cancellation and restore. Check exit,
   label multiplicities and artifact digest/type/mode/link. Assert ordered
   events and cache hits versus executions separately for each state.
   A warm request must not replay old prints. Compare only the accepted
   final revision on cancellation.
   Minimize any mismatch into a fixture with seed and exact edit sequence.
2. **Retention and scale.** Follow [arena-growth][arena] and
   [lattice][lattice]. Change a loaded constant while keeping action keys
   stable, warm the daemon, then repeat for 20 cycles and extend to 200 on
   a rising trend. Track live owners, peak and post-drain RSS. Use a bounded
   generated fan-out/diamond with a known node and edge count, initially 1k
   then 10k if within the envelope. Measure cost per extra node and edge,
   including release. Keep this separate from real CLI timing.
3. **Nested sets.** Inspect [node layout][nested] and [fingerprint
   caches][fingerprints] only after a measured flatten or fingerprint
   bottleneck. Compare empty, singleton, repeated and shared subgraphs with
   different mappers and parameter boundaries. Keep mapper-specific identity
   and natural lifetimes. Avoid unsafe pointer layouts, global caches or a
   second representation of Stage 6 values.

The earlier compatibility leads below still require pinned 9.2 evidence.

| Gap and owner | Reviewed source and disposition | Discriminator |
|---|---|---|
| Rustc parameter inputs, Stages 1/6/8 | [Compact spawn log][compact] and [parameter writer][params], concept/test only. Slug already owns virtual files in `spawn_command_line.rs` and quoting in `args_expansion.rs`. | Bazel 9.2 `CompactSpawnLogContext.logFile` gives virtual parameters per-spawn identity. Check same-spelled paths from different owners against selected input-set membership, actual bytes and producer. A path match alone cannot prove word 92. |
| Provider visit limits, Stages 4/6 | [Nested-set visitor][visitor], concept/test only. Its visitor separates seen-node decisions from delivery, but clones node handles and recurses. | Compare shared diamonds and repeated leaves with `NestedSetVisitor.java` and the required provider ordering. Preserve occurrences, bounded stack, exact prefix and rollback credit. Skip this if the first refusal is a missing field. |
| Default platform properties, Stage 7 | [Platform probe][probe] and [platform projection][projection], test ideas only. | Check Command and Action together. An absent default, an empty named value and a platform override must remain distinct where applicable. Reuse Slug's native Spawn tests and Bazel 9.2 `PlatformUtils` and `AssignmentConverterTest`. |
| Runtime and dependencies | Avoid importing Skyframe, the vendored interpreter, install base or executor. | Preserve DICE, existing Starlark ownership, Rust-native semantics and the REAPI boundary. |

**Reuse decision.** No Blaze source or test files were copied. The reviewed
paths overlap existing Slug owners or depend on Blaze-specific types.
A future isolated leaf must save work after adaptation and testing. Pin its
commit and files, inspect their own licenses and transitive origins, and
follow [Apache-2.0 section 4][license] for distribution. Include the license,
retain applicable source notices, mark changed files prominently and carry
forward applicable [NOTICE][notice] attributions, including relevant upstream
Bazel or Starlark material. Keep Apache-only material distinct from Slug's
MIT-or-Apache grant. Check vendored components separately.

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

## Adoption matrix

| Workstream | Owner | Compatibility | Prerequisite | Status |
|------------|-------|---------------|--------------|--------|
| Plan/prompt readiness guide | canonical/orchestration | Slug-native process | none | adopted in planning |
| Just-in-time Starlark/provider/action/aquery/toolchain oracle subsets | Stage 1 with Stages 4/6/8 | exact observable behavior | Bazel 9.2 provenance and a selected semantic owner | planned as bounded prerequisites, never one M1-blocking wave |
| Immutable request overlays, source certificates, and provisional publication | Stage 2/M1 | exact isolation/invalidation; Slug-native representation | accepted source-consumer cutover, focused mutation/concurrency oracle, and accepted Buck2 DICE audit | accepted M1 scope, preserve as regression coverage |
| Six-class memory-lifetime review | all stages | Slug-native architecture | packet touches retained/cache/async state | adopted in planning |
| Optional storage and packed Source rows | Stage 7 | nullable shareable maps and one safe `ThinArc` for each captured tree | allocation counts and native Build proof | adopted in WP-7-425 |
| Natural evaluated `.bzl` producer and repository owner/materializer split | Stages 4/5 | exact semantics; Slug-native Rust boundaries | accepted graph owners and first private source-observation consumer | preserve admitted scopes, general production Execute remains Disabled |
| Immutable action-owner context | Stage 6 | exact platform/exec-group semantics; Slug-native storage | M1 request-revision vertical and relevant oracle subset | preserve admitted owners and check each new action family |
| Bazel ActionKey fingerprint leaves | Stages 6/8 | exact per admitted action family | immutable action row/owner context plus Bazel 9.2 source and oracle | preserve accepted fields and classify each new family |
| REAPI concurrency/interoperability oracle wave | Stage 7 | exact REAPI behavior | M7A action kinds/input trees | extend only for an observed gap in the active closure |
| Sparse AC/CAS repository-output cache | Stages 5/7 | exact only after Bazel-compatible initial identity; otherwise Slug-native | generated-repository owner and recorded inputs | deferred |
| Producer-owned truthful progress | Stages 7/8 | Slug-native presentation | stable execution observations | deferred |
| Explain/provenance command | Stages 6/8 | Slug-native diagnostic format | immutable action owner and revision provenance | deferred |
| Dependency-driven query/cquery/build watch | Stages 2/7/8 | Slug-native command feature over exact invalidation | source certificates and atomic output generations | deferred |
| Real-workspace LLVM ratchet | Stage 8 | supplemental stress evidence | focused fixtures green | deferred |
| Complexity and measured-performance gates | orchestration/all stages | Slug-native process | applicable packet trigger | adopted in planning |

## Planning integration checklist

- [x] Preserve concise worker/root prompts and route durable requirements into
      a shared plan-authoring guide.
- [x] Require learned facts, decisions, non-decisions, proof, producer/key
      ownership, compatibility class, request behavior, memory lifetime,
      fallback deletion, and stop conditions.
- [x] Require Bazel and Buck2 upstream-test mining before local-only semantic or
      DICE coverage.
- [x] Preserve Slug's stronger `fixture.toml` provenance and comparison modes.
- [x] Add donor classification, complexity triggers, active-document hygiene,
      and measured rejected-experiment discipline.
- [x] Record all agreed architecture, fixture, product, and non-adoption items
      in their owning stage plans.
- [x] Keep structural action identity, exact Bazel ActionKey projection, and
      REAPI ActionDigest as three independently derived domains; feed the exact
      Bazel byte stream per family and never use ActionKey as an AC key.
- [x] Accept the first private consumer as the fixed cutover and pivot only to
      the focused M1 oracle/DICE gate before request-revision Rust.

## Fixture adoption checklist

Translate fixture themes into the Slug oracle harness. Zabel output is design
evidence only; generate acceptance results from the pinned Bazel 9.2 oracle.

Split the catalog by natural owner. Add only the missing cases that
discriminate the selected implementation.

### Wave A: just in time before the relevant analysis/action owner

- [ ] Port the Starlark call/error-order matrix: callable lookup, positional
      and named expansion, duplicate/error precedence, `*args`/`**kwargs`,
      provider initializers, dict/comprehension evaluation, and `ctx.actions`.
- [ ] Add provider schema ordering, missing-versus-`None`, large-schema,
      initializer, key-immutability, hashability, forwarding, cross-owner
      identity, and depset-topology cases.
- [ ] Add action-conflict/error precedence, including failures after action
      registration and execution-time argument expansion failures.
- [ ] Expand aquery structured artifact, depset, param-file, command-filter,
      quoting, and stable ID-topology coverage.
- [ ] Add zero-requested-toolchain versus broken-registration, direct-platform
      deduplication, exec-config `config_setting`, dependency-aspect, and native
      test implicit-input cases.

### Wave B: after the relevant execution/repository owners exist

- [ ] Add REAPI execute concurrency, upload coalescing, ByteStream read
      interoperability, tree-artifact input, and authenticated progress cases.
- [ ] Add remote repository cache mutation/reversion, alternative recorded
      inputs, missing CAS data, transport retry, dependent materialization,
      and sparse control/`.bzl` fetch cases.
- [ ] Add source-symlink manifest path, target, and executable metadata.
- [ ] Promote LLVM Support/Demangle first, then larger LLVM slices, as stress
      ratchets only after every discovered mismatch has a focused fixture.

## Architecture adoption checklist

### Request revisions and source certificates

Repository capability, path, source-input, and source-observation certificates
accepted before the cutover are producer-owned leaf facts. They are not the M1
request-level source certificate until one request unions every demanded
observation and tracked dependency, reobserves mutable inputs, and atomically
accepts or retries one compatible effective revision. Do not mark this
workstream complete from the presence of a type named `Certificate`.

- [ ] Define a complete immutable request overlay with narrow projections;
      command-local expressions and output modes never become semantic keys.
- [ ] Replace production whole-workspace authority with lazy typed file,
      directory, environment, registry, lockfile, mapping, and repository-rule
      observations.
- [ ] Record exact observed inputs in source certificates.
- [ ] Keep source-facing computation request-private until final reobservation
      accepts one effective revision.
- [ ] Atomically promote compatible provisional values or discard/retry; never
      return mixed-version output.
- [ ] Permit cross-request sharing only when the relevant key, projection, and
      effective revision are compatible.
- [ ] Treat watcher events as invalidation candidates, never correctness proof.
- [ ] Implement this contract using Buck2 DICE; do not import Zabel's custom
      engine or scheduler.

### Action ownership

- [ ] Retain configured owner, semantic configuration identity, admitted
      checksum/display projection, explicit default or named exec group,
      selected execution platform, merged exec properties, toolchain context,
      and aspect provenance at action registration.
- [ ] Make the default exec group an explicit identity, not missing context.
- [ ] Do not reconstruct an action's platform later from only a label or by
      rerunning toolchain resolution.
- [ ] Feed aquery, execution, action identity, progress, and explain output from
      this one immutable owner context.

### Repository and operational extensions

- [ ] Keep bzlmod semantic identities, mappings, descriptors, recorded inputs,
      and repository views above physical archive/Git/rule realization.
- [ ] Keep paths and cache availability out of semantic repository identity.
- [ ] Make any repository-output cache a validated accelerator with sparse
      metadata/control-file demand and lazy ordinary source bytes.
- [ ] Make progress presentation process-owned and producer-observed; never add
      it to DICE identity, action digests, or retained providers.
- [ ] Make explain output cite retained configuration, revision, platform,
      toolchain, action-owner, and reuse/rebuild provenance.
- [ ] Add watch only after exact observations, final validation, fresh
      command-memory iterations, and atomic accepted/provisional output
      generations exist.

## Product improvements over Bazel

- [ ] Native dependency-driven `query --watch`, `cquery --watch`, and
      `build --watch` with exact final source validation.
- [ ] Atomic watched-build output publication and repair of damaged requested
      outputs.
- [ ] Cross-workspace sparse remote repository reuse through validated AC/CAS
      records.
- [ ] Truthful bounded terminal progress without guessed totals or unsupported
      remote queue states.
- [ ] Slug-native explain/provenance output for configuration, toolchain,
      action ownership, and incremental reuse.
- [ ] Preserve remote-only deterministic execution and fail loudly rather than
      introduce semantic local fallback.
- [ ] Preserve separate semantic configuration, display/path, Bazel checksum
      and ActionKey, and REAPI/CAS digest domains.

## Explicit non-adoptions

- [x] Do not port Zabel's custom DICE engine, scheduler, or source-certificate
      implementation wholesale.
- [x] Do not replace `starlark-rust` with Zabel's interpreter/bytecode runtime;
      take tests and performance methods only.
- [x] Do not require all tests to be colocated in production modules.
- [x] Do not create giant central key, provider, action, evaluator, daemon, or
      command files.
- [x] Do not copy giant active worklogs, exhaustive review choreography, or
      prompts that keep agents busy speculatively.
- [x] Do not claim Bazel remote-repository-cache interoperability until exact
      initial identity and wire behavior are demonstrated.
- [x] Do not use Zabel output vectors alone for an exact claim or copy its
      monolithic dispatcher; reverify every ActionKey field/order against Bazel
      9.2 and fail closed for incomplete families.
- [x] Do not let a cache, watcher, progress renderer, or explain surface become
      semantic authority.

## Donor evidence index

The original Zabel review used these non-hermetic design inputs at `c7298478`.

- ActionKey leaf references: `src/core/bazel_fingerprint.zig`,
  `src/core/bazel_internal_string_java_utf8.zig`,
  `src/analysis/action_key_fingerprint.zig`,
  `src/analysis/file_write_content.zig`,
  `src/analysis/file_write_action_key.zig`, and
  `src/analysis/complete_action_key.zig`;
- `plans/AGENTS.md` and `plans/01-prior-art-review.md`;
- `plans/04-memory-lifetime-architecture.md`;
- `plans/07-concurrent-sessions-and-input-revisions.md`;
- `plans/08-transitions-configurations-and-action-ownership.md`;
- `plans/11-remote-repository-contents-cache.md`;
- `plans/15-watch-mode.md` and `plans/16-terminal-progress-reporting.md`;
- `plans/21-pre-remote-build-performance.md` and
  `plans/24-starlark-runtime-unification-and-specialization.md`;
- `tests/bazel_oracle/starlark_call_order_test.sh`;
- `tools/verification/analysis_*_bazel_fixture_test.sh`;
- `tools/verification/aquery_*_differential_test.sh`; and
- `tools/recording_reapi_server/*_test.py`.

Each implementation packet must replace these donor references with the exact
Bazel 9.2 source/test anchors and Slug fixture provenance needed for acceptance.
