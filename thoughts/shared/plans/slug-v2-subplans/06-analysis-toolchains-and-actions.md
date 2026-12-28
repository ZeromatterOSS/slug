# Stage 6: Analysis, Toolchains, and Actions

## Scope and handoff

M2 accepted the configured graph with Slug-native identity. The [current
packet](current-packet.md#next-check) still owns dispatch. Use the
[delivery order](bootstrap-readiness.md#delivery-order) for dependencies.
Protected observations can narrow a failure during R1–R3. Acceptance of
P needs ordinary configured closure at R4. A also needs the corresponding
provider producers. The [readiness matrix](bootstrap-readiness.md#readiness-matrix)
defines the required families. A covered example cannot establish the whole
closure. Never branch on a ruleset, source digest, caller or expected effects
to substitute for original Starlark.

## P. Required providers

1. **Identify one missing body.** Start with the cache target's DepInfo
   `direct_crates` and `transitive_crates`. The protected result covered
   eight of ten fields. Run [the DepInfo controls](../../../../tests/v2_oracle/test_bootstrap_dep_info.py)
   for `test_cache_member_totals_cannot_close_nested_bodies` and
   `test_crate_sources_require_joint_rustc_inputs_and_complete_counts`.
   In [`verify_protected_report`](../../../../tools/v2_oracle/bootstrap_dep_info.py)
   keep `crate_sources_raw` and `crate_inputs=(configured_raw, contributors_raw)`
   tied to the same graph, action pairing, target and configuration. Check
   [CrateInfo](../../../../tools/v2_oracle/bootstrap_crate_info.py) and
   [CcInfo](../../../../tools/v2_oracle/bootstrap_cc_info.py) only at the
   corresponding required edges.
2. **Find the first loss.** Separate a missing oracle capture, an omitted
   observation, a work-limit refusal and an unequal value. Trace the same
   occurrence from [published values](../../../../app/slug_analysis_v2/src/analysis_value/published.rs)
   through [configured receipts](../../../../app/slug_core_v2/src/runtime/configured_receipt.rs)
   and [sealed crate fields](../../../../app/slug_core_v2/src/runtime/configured_receipt/sealed_crate_fields.rs).
   Repair the producing layer. An absent field cannot be inferred from
   a label, count, another run or a larger sample of optional rows.
3. **Prove the fix.** Reduce to a shared diamond with repeated occurrences,
   equal-but-distinct values and an ordered suffix. Check complete alias
   relationships, producer roots, file kinds and order. Use
   `sealed_compile_data_source_targets_preserve_alias_order_and_refuse_foreign_bodies`
   and `terminal_depset_ordinals_preserve_the_paid_prefix_and_exact_tail`.
   Exercise exact and one-over limits, failure rollback and last-owner
   release. Recheck the full demanded body in one evaluation. A larger
   prefix with omitted required rows still fails.

## A. Required actions

Compare the same retained action through [configured owner and result](../../../../app/slug_analysis_v2/src/result.rs),
[Stage 8](08-ruleset-and-command-conformance.md) and
[Stage 7](07-reapi-native-execution.md#trace-one-requested-action).
Record required scope, observed count and first failing owner per field.
Preserve owner multiplicity when equivalent actions share execution.

| Producer check | Positive and negative evidence |
|---|---|
| `ConfiguredAction` joins `ActionSpec` to immutable `ConfiguredActionOwnerContext`. Keep configured owner, group, raw and effective platform, constraints, toolchain and aspect provenance. | Vary target vs exec, platform and command defaults independently. Use [the Spawn view](../../../../app/slug_analysis_v2/src/configured_spawn_action_view.rs) to refuse unresolved platforms. Do not rebuild a view from label or formatter text. |
| Arguments, environment, artifacts, runfiles and output groups | Compare [files](../../../../tools/v2_oracle/bootstrap_action_files.py), [environment](../../../../tools/v2_oracle/bootstrap_action_environment.py) and [commands](../../../../tools/v2_oracle/bootstrap_action_family_commands.py) against the same graph. Vary precedence, order, path role, duplicate inputs, executable bit, Directory kind, mode and link target. Preserve absent vs empty. |
| Actual parameter-file bytes | Bind two spawns using the same path and different bytes to their own producer and input tree. Verify logical expansion, replacement argv, encoding and uploaded bytes. Reject swapped owner, one changed byte and a missing sidecar. An ordered argv match alone leaves execution evidence open. |

Use [the existing edge comparison](../../../../app/slug_core_v2/src/runtime/runfiles_manifest/aquery_qualification_tests.rs)
to isolate a single field before [10.3](10-bazel-build-and-bootstrap.md#103-slug-as-bazel-analysis-gate).
FileWrite, typed Spawn, regular artifact symlinks and default runfiles support
have bounded proofs. [Solib Aquery](wp916-solib-aquery-2026-10-06.json)
covers a generated ordinary File. Check the [construction inventory](solib-construction-inventory.md)
before extending it. Neither a configured declaration nor a query row
authorizes execution. Prove any claimed absence from the actual closure.

## Accepted analysis graph invariants

- [`ConfiguredNodeAnalysisKey` and its observation key](../../../../app/slug_analysis_v2/src/dice.rs)
  compute the node under the workspace. [`ConfiguredTargetKey`](../../../../app/slug_analysis_v2/src/key.rs)
  carries structural label, configuration, transition application and optional
  toolchain execution platform. Track loaded package, repository mappings,
  selected attributes, configuration, transitions, dependencies and platform
  observations through DICE. A display hash cannot establish equality.
- `Need` remains transient. Keep preparation errors distinct from failed
  analysis and successful configured values. Preserve the observation key's
  equality/validity and successful local event batch. Do not publish a
  provisional root. Record independent dependency computations in DICE
  and retain deterministic edge order. Never hold a lock across a compute.
- Role-specific getters use prepared facts only. The original implementation
  returns the authoritative provider collection. Validate duplicate and
  required providers. Never infer `DefaultInfo` or output groups from side
  effects. Cquery and Aquery consume the same `ConfiguredNodeResult`.
- Prove same-daemon edit/restore for a selected dependency, .bzl file,
  toolchain, mapping and configuration as applicable. Include create/delete,
  aliases, cycles, an unrelated edit that prunes and overlapping commands.
  Keep old observations and events isolated. Follow [DICE](../../../../docs/developers/dice.md).

### Toolchains and execution groups

Use `ConfiguredConditionKey` for selected conditions and the configured
platform and toolchain resolution keys for selection. Preserve registration
and flag order, setting defaults, target settings, alias resolution and
mandatory vs optional types. A registered implementation label is a
`NODEP_LABEL`. Prepare the implementation package only after selection.
An unselected implementation's failure must not affect the result.
Selected Need, errors, cycles and provider validation follow ordinary DICE.

Preserve the bounded `71d9ce4bf` controls for named and automatic groups,
computed `attr.label` defaults and configurable aliases at `71d9ce4bf`.
Check [group names and property precedence](../../../../app/slug_analysis_v2/src/execution_groups.rs)
with `runtime_names_and_property_rows_follow_bazel_canonical_form` and
`property_precedence_target_default_beats_platform_group`. Keep omitted
default invocation, explicit bypass, original lexical context and separate
target/exec ownership. This does not reopen the timed-out F3 fixture.
Broader aspects, subrules and C++ rules need concrete demand and their own
source-backed oracle. Do not infer them from a bounded constructor.

### Configured-action closure integrity

[`ValidatedActionClosure::new`](../../../../app/slug_core_v2/src/runtime/configured_action_closure.rs)
checks the whole requested owner set before Build, Aquery or admitted Run
success. Keep structural output roots, collision detection, deterministic
order and segment-strict prefixes. Preserve only the explicit runfiles
manifest exemption. Exact duplicates require the existing family predicate
for scalar FileWrite, native Solib or admitted artifact links. An unknown
equivalence fails closed. Keep the original rows and map proven execution
aliases to a representative. Check `configured_action_conflicts_` tests,
including raw platform facts. A and B alone can pass while A+B must refuse
cold and warm before any transport, execution or materialization.

## Retained Starlark values

### Original function-valued providers (WP1221)

Use [the original frozen callable](wp1221-general-provider-callables-acceptance-2026-10-14.json)
and its actual publication owner. Code, complete source/mapping authority,
defaults, captures, constructors, native values and alias relationships
participate in structural equality across providers and actions. Preserve
ordered depset DAGs, imported owner identity and typed File views. Charge
logical visits and storage before allocating. Reject captured analysis
capabilities, unaudited opaque classes and foreign or stale references.
Do not add a registry, recipe substitute, second graph or command cache.

### General deferred Args callbacks

Registration and freeze never invoke mappers. Each vector uses a fresh
transient evaluator with the original callable. Preserve formatting,
uniqueness, joining, parameter bytes and error order. Query uses explicit
no-metadata directory behavior. Execution needs tracked tree metadata.
Keep cancellation request-local and never retain evaluator scratch.

### General retained resource callbacks

[Registration and numeric evaluation](wp1223-general-resource-set-acceptance-2026-10-18.json)
cover direct and subrule `run` and `run_shell`. Only explicit evaluation
calls the original with Host OS and distinct parent-input count. Remote
execution retains metadata without invoking it. Local scheduling, estimate
caching and fallback are outside scope.

### General retained build-info transforms

[Observed Source transforms](wp1224-general-build-info-transform-acceptance-2026-10-18.json)
use the original callback, immutable observed template and workspace-status
bytes once per active attempt, outside publication locks. Revalidate source
and physical receipt before consuming rendered bytes. A cloned terminal or
failed validation cannot grant a second invocation. Derived template execution
needs a genuine producer receipt. Remote execution remains deferred. Existing
cooperative evaluation bounds do not prove whole-command RSS or latency.

### Executable environment publication

Only a declared executable rule or actual Test capability may return top-level
`RunEnvironmentInfo`. Keep fixed and inherited launch values separate and
preserve overlapping fallback names. Deduplicate only in the launch projection.
This does not resolve ambient values or change SymlinkTree action environment.

## Per-family ActionKey feasibility checkpoint

For each family classify semantic inputs, query fields and REAPI separately.
FileWrite has a Slug-native inspection token. Preserve any accepted exact
bytes. Mark unsupported keys explicitly. Unknown semantics block admission
even when exact keys are deferred to M9. No fallback key or global omission.

Before claiming an exact projection, enumerate each ordered input, conditional
field, GUID, framing and `ActionKeyComputer` platform/property tail against
Bazel 9.2.0 `8220c6198837d5c13d53fea211cf3282aa12408a`. Name the ordinary
producer and effective path mapping for each. Use `SpawnAction.computeKey`,
`AbstractCommandLine.addToFingerprint` and `PathMapper.forActionKey` to
discriminate mapped and unmapped spellings in two configurations. If a
required byte lacks a producer, record the precise M9 dependency. For
FileWrite distinguish regular/compressed GUIDs, Java threshold and gzip bytes,
executable bit, content and platform from the independent output name.
Check raw keys against pinned Bazel. Neither [comparison mappings](10-bazel-build-and-bootstrap.md#bazel-versus-slug-graph-comparison)
nor REAPI digests supply fingerprint bytes.

Earlier decisions and detailed evidence are in
`git show 4797eb00c:thoughts/shared/plans/slug-v2-subplans/06-analysis-toolchains-and-actions.md`.
