# Slug V2 adoption roadmap for Zabel and Blaze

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

### Zabel

The original review used `c7298478e2e56262a2f438e9c065325744c9f0fc`.
The local sibling at `0795445f3ab60f4e49070bdd0b94425c5610f73a` (v0.0.7)
contains 346 later commits. The upstream source ref could not be verified
on 2026-12-20. Keep the reviewed pin distinct from the local checkout.
`hermeticbuild/zabel_releases` publishes binaries. It cannot refresh the
source tree. When source access returns, fast-forward a clean sibling main
and compare the relevant paths against the recorded pin.

**Concept only.** In `git -C ../zabel show 67bb53de8 -- src/analysis/providers.zig`,
provider freezing borrows the generic depset topology in place of finishing
a scratch copy. If the Cquery measurements show repeated traversal/copying,
measure the same opportunity inside Slug's provider owner. Keep published
values independent of evaluator scratch, verify ordering and exact equality,
and compare charged visits and retained bytes. No Zabel code is imported.

### Blaze

Reviewed [liamwarfield/blaze at b80e3980][blaze] on 2026-12-20. Its target
is Bazel **9.3.2** on Linux x86-64. Use the following as leads only and check
version differences against Slug's pinned **9.2.0** sources and tests.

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

[blaze]: https://github.com/liamwarfield/blaze/tree/b80e39801f90543fd202a4da3fe2dd3b205e8035
[compact]: https://github.com/liamwarfield/blaze/blob/b80e39801f90543fd202a4da3fe2dd3b205e8035/crates/blaze_exec/src/exec/compact_spawn_log_context.rs
[params]: https://github.com/liamwarfield/blaze/blob/b80e39801f90543fd202a4da3fe2dd3b205e8035/crates/blaze_actions/src/actions/parameter_file.rs
[visitor]: https://github.com/liamwarfield/blaze/blob/b80e39801f90543fd202a4da3fe2dd3b205e8035/crates/blaze_collect/src/nestedset/nested_set_visitor.rs
[probe]: https://github.com/liamwarfield/blaze/blob/b80e39801f90543fd202a4da3fe2dd3b205e8035/scripts/remote/platform-probe
[projection]: https://github.com/liamwarfield/blaze/blob/b80e39801f90543fd202a4da3fe2dd3b205e8035/crates/blaze_remote/src/platform_utils.rs
[license]: https://github.com/liamwarfield/blaze/blob/b80e39801f90543fd202a4da3fe2dd3b205e8035/LICENSE
[notice]: https://github.com/liamwarfield/blaze/blob/b80e39801f90543fd202a4da3fe2dd3b205e8035/NOTICE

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
