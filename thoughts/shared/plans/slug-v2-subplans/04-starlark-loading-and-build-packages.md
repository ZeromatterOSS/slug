# Stage 4 · Starlark loading and BUILD packages

Loading is partial for M7A. The [current packet](current-packet.md) selects
the consumer. Start at the first incorrect load, missing observation or
refusal on that consumer. Paths below are relative to
[app/slug_loading_v2/src](../../../../app/slug_loading_v2/src).

## Follow a load to its owner

1. **Find the package and its sources.** In `bzl_module.rs`,
   `RootPackageLoadObservationKey` and `RepositoryPackageLoadObservationKey`
   retain observations for their respective roots. Resolve raw loads through
   the defining [repository mapping](03-bazel-identity-and-layout.md), with
   `root_repository_load_route.rs` or `canonical_repository_load_route.rs`.
   Preserve the requested logical path as the source origin and filename
   for repository requests. Equal bytes cannot prove alias equivalence.
   Check `bzl_visibility.rs` before evaluating an importer.
2. **Prepare the environment.** `package/environment_globals.rs` separates
   BUILD globals from those available to a module. `bzl_environment.rs`
   distinguishes Build, Bzlmod, BzlmodBootstrap and Builtin. Ordinary
   Build and Bzlmod use the original frozen exports with their own native
   globals. Bootstrap stays uninjected. Resolve bundled sources through
   the canonical defining repository's mapping, independently of main
   repository aliases. Preserve raw load order and repeated bindings in the
   semantic input. `BzlLoadManifest` deduplicates direct children by label
   and retains a flat first-seen closure with observed source digests.
3. **Evaluate the original module.** The observed Host and external keys
   own lookup, child discovery, retries and cycle evidence. Only after
   preparation does `bzl_module/semantic_evaluation.rs` compute
   `SemanticBzlEvaluationKey`. Its equality covers source bytes, identity,
   mapping, dialect, string and export modes, actual environment facts and
   ordered raw bindings to complete child facts. A changed observation with
   unchanged semantic inputs can reuse the frozen module. Resource refusals
   are invalid for reuse.
4. **Evaluate BUILD.** `evaluate_host_package_attempts_driver` in
   `bzl_module.rs` resolves the next tracked demand outside the synchronous
   evaluator. Keep glob membership, package boundaries, per-pattern errors
   and order in the observed result. `package.rs` owns rule and symbolic
   macro declarations, coercion, target origin, namespace and visibility.
   Imported functions resolve runtime `Label()` in the innermost defining
   module, including inlined calls. Analysis owns configured dependencies.

## Preserve the retained value and its events

- A semantic miss evaluates and freezes once. A fresh outer computation may
  attach an immutable captured batch once, including on an inner hit. Reuse
  of the outer key emits no new batch. Builtin computations own their local
  events. Discard speculative prints and effects on retry. Preserve the
  executed prefix on a terminal failure according to the consuming command.
- `bzl_module/semantic_evaluation/budget.rs` bounds combined semantic input
  and events at 65,536 records, 64 MiB and depth 256. Check construction and
  transfer peaks before copying. Keep complete root and child guards, source
  proofs, environments and actual catalog allocations alive. Charge distinct
  equal allocations separately. A memo of guarded references may save work
  during construction without changing equality, logical credit or event order.
- Keep traced callable values, original defaults, captures and module owners
  through freeze. Args registration records the input membership.
  `resource_set.rs` and `build_info_transform.rs` register callbacks without
  invoking them. Prove the corresponding invocation and resulting action in
  [Stage 6](06-analysis-toolchains-and-actions.md) before claiming execution.
  A source hash authenticates inputs only.
- `provider/run_environment_info.rs` snapshots the environment and inherited
  names. Preserve getter order and duplicates in inherited names, and return
  fresh mutable containers after freeze or dependency publication.

## When a repository callback needs more input

`module_extension.rs` and `module_extension_repository_file_effect.rs`
return typed needs for unprepared inputs. Release the evaluator, borrows
and speculative state before awaiting DICE. Resume with validated facts
bound to the same owner and predecessor. Recheck dynamic environment,
labels, watches and generation-specific paths. Use `dependency_cycle.rs`
for mixed owner, certificate, route, effect and module cycles. Preserve
[attempt retirement and cancellation](../../../../docs/developers/dice.md#request-scoped-detector-binding).

`module_extension_repository_validation.rs` supplies the observed owner
certificate through `HostSelectedExtensionOwnerCertificateObservationKey`.
[Stage 5](05-bzlmod-and-repository-graph.md) owns the ordered workspace
records. [Core](02-rust-skeleton-and-runtime-substrate.md) must still
authenticate dispatch and prove final selection from the original configured
root. Owner completion alone cannot authorize a handoff. General production
remains disabled.

## Focused regression choices

Select the relevant `slug_loading_v2` control first. Then replay the changed
public consumer and a negative case. For an observation change compare
fresh, warm, edited and restored results in the same graph where applicable.

| Boundary | Existing tests |
|---|---|
| Mapping and visibility | `host_package_load_tests.rs` — `extension_mapping_only_change_invalidates_legacy_and_observed_root_packages_a_b_a`, `external_bzl_visibility_uses_canonical_repo_and_stops_importer_evaluation` |
| Module reuse and release | `bzl_module/semantic_evaluation/lifecycle_tests.rs` — `capture_transitions_share_semantic_evaluation_and_outer_reuse_stays_eventless`, `closed_engine_releases_semantic_keys_while_retained_originals_remain_callable` |
| BUILD retries | `host_package_attempt_tests.rs` — `observed_build_glob_prefix_keeps_retry_order_and_terminal_prints`, `forwards_need_and_restores_outputs_in_one_dice_graph` |
| Repository observations | `module_extension.rs` — `selected_external_owner_watch_label_need_replay_and_content_invalidation`. `module_extension_repository_file_effect.rs` — `repository_label_path_retries_without_publishing_partial_attempts` |

Symbolic macro finalizers remain unsupported. If an admitted consumer reaches
one, first pin the expansion order and error behavior in a
[focused oracle](01-compliance-oracle-harness.md#fixture-provenance-contract).
For a missing native API or a surviving adapter, exercise the actual upstream
body through the relevant environment and verify changed input and failure
behavior before extending the supported surface.
