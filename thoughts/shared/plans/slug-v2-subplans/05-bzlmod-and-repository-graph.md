# Stage 5 · Bzlmod and repository graph

For the selected Linux self-build start at the [ordinary command checkpoint](#ordinary-command-checkpoint).
The [packet](current-packet.md#next-check) selects the writable scope. The other
sections locate a producer when a discriminator fails. The shared M1 graph
remains accepted. The default configured CLI closure is still open.

## Selected extension scratch/process decision

### Ordinary command checkpoint

The [current packet](current-packet.md#next-check) starts with one real
configured consumer. See the [archived diagnostic checks](../plan-history.md#december-2026-bootstrap-checkpoints)
for the test-only path through two GCC probes and twelve tool searches.
Keep those tests as controls. The [measured three-template result](bootstrap-review-2026-12-28.md#existing-candidate-and-independent-checks)
stops before the linker. Neither path enables a default invocation.

Use three separate decisions.

1. **Who requested the operation?** Loading evaluates original extension and
   repository code. The existing owner certificate, DICE dependencies,
   source snapshots, exact operation, predecessor and command origin bind
   the request. Check the entire mixed Need before any I/O. Keep pure-first
   evaluation and commit events only at terminal selection.
2. **May Core perform it?** Use the declared Linux capabilities, approved
   executable and runtime sources, confinement, current writer and quotas.
   Review the complete typed request before dispatch. An authorization check
   can restrict sources and tools. It must never choose replacement semantics.
   Keep fixture names, module versions, ordinals, expected calls and digests
   as assertions in tests. Never learn authority from a discovered command.
   Missing policy, a forbidden operation or a changed binding fails closed.
3. **Can the result be used now?** Drain before progress and transfer. Verify
   the actual successor tree, modes, bytes, nonzero result, observations,
   watches, invocation order and lease. Revalidate replay on the current
   command and final certificate on publication. Start a fresh process epoch
   on the next command. Preserve rollback, revocation and last-owner release.

The ordinary entry is `slug_cli_v2/src/lib.rs::main` (Generic). The helper-only
installed path can exercise repository rules but refuses the selected
extension at ordinal zero. The admitted installation and bootstrap release
are distinct positive controls. Inspect
`guest_namespace.rs::drive_installed_configured_replay_with_clock` and
`installed_cquery_admission.rs::matching_execute`. Matching a site and tool
positions alone cannot certify a live replay. Keep the full typed and
prepared-view checks, issued-generation evidence and role checks when
generalizing the driver. No default branch may select a helper or allow a
process from an observed call alone. Before public activation pin how the
ordinary distribution supplies its built helper, verified runtime inputs
and user-visible capability policy. Require a fresh, unrelated extension
with different names and arguments to use the same path.

**Compiler discriminator.** In `rules_cc` 0.2.17,
`cc/private/toolchain/unix_cc_configure.bzl` lines 144–207, 430–529 and
561–630, the three templates precede the LLD call. A nonzero LLD exit
can lead to Gold. Later probes consume stderr patterns and include paths.
Preserve actual branches, seen environment, output, ordering and Host
freshness. Prove both outcomes on a confined small fixture before the
installed transcript. Stop at an unadmitted capability. No host fallback
or per-linker production modes. Slug reads Java toolchain declarations as
metadata and never fetches a JDK or launches Java for these semantics.

### Resource decision before the cold graph

The [fresh oracle](bootstrap-review-2026-12-28.md#fresh-oracle-and-acquisition-floor)
counts 313 distinct HTTP crate inputs, before the Git spoke and toolchains.
A single 64-attempt scope cannot discharge that workload. A single writer
also cannot hold all 314 crate reservations in 128 slots. Distinguish active
writers from sealed publications. The existing
[staging design](wp1225-general-repository-workspace-design.md#cold-repository-realization-across-bounded-stages)
already covers retirement and transfer. Verify both before changing them.

- Use `repository_workspace_driver.rs::new_command_source_scope` and
  `source_service/command_scope.rs::{SourceWorkBudget,PendingSourceStage}`.
  Trace a small two-writer command first. After drain, retire the predecessor
  and transfer only the remaining six counters, original deadline and bank.
  Keep read-only generation evidence alive until the last reader. Test
  exact fit, one over, stale lease, successor failure and cancellation.
  The current 27 s work + 3 s cleanup, per-stage ceilings and total bank
  stay fixed. Diagnostic read-ahead of three named 8 KiB inputs is optional
  and unavailable as a production assumption.
- In `source_service/scope.rs` the default six counters are 128 registry
  attempts, 128 MiB registry bytes, 64 Source attempts and 2 GiB each for
  transferred, decoded and written bytes. Non-test `MAX_SOURCE_ATTEMPTS`
  is also 64. Distinguish a writer's `SourceServiceLimits` from the
  command's remaining `SourceWorkBudget`. Use the Linux test-only
  `source_service/source_charge_census.rs` to attribute attempts. Report
  saturation and unassociated charges. Compare the [one-pass byte model](bootstrap-review-2026-12-28.md#decoded-volume-and-replay-sensitivity)
  with actual repeated decode, capture and write counters. Do not extrapolate
  a charge from compressed file length.
- Inventory those counters, live roots, descriptors, backing and native
  high-water at each handoff. Separate cumulative work from simultaneous
  retention. If a per-stage limit binds,
  prove earlier quiescent retirement helps on this same workload. If a
  cumulative limit binds, no amount of handoff resets it. If time binds,
  separate root recomputation, actual I/O, validation and child waits.
- Before a whole-root run, the root must select and independently review an
  explicit bounded request envelope supported by those counts, or a proven
  lower-work path within existing authority. Document which limits are
  operator policy and which are fixed. No silent promotion of the protected
  512-attempt, 6 GiB decoded/written allowances or installed clocks. Never
  override an explicit user ceiling. When it precludes the full run, keep
  the precise blocked row open and proceed on small ordinary fixtures.

## Locate the first divergence

Paths are relative to `app/`. Follow the first mismatching row on the same
request. Keep unrelated breadth behind the [milestone queue](../2026-06-26-slug-v2-clean-restart.md#live-status).

| Evidence | Inspect first | Focused discriminator |
|---|---|---|
| Wrong module or version | `slug_bzlmod_v2/src/{module_eval,host_module,registry,registry_dice}.rs` and Bazel `ModuleFileFunction`, `BazelModuleResolutionFunction`, `IndexRegistry` | Vary an override, skipped dev dependency, yanked selection or registry order. Compare the selected graph after discovery reaches a fixed point. Preserve nodep pruning and lazy payload demand. |
| Wrong repository mapping or generated owner | `canonical_repository_route.rs`, `selected_repo_spec.rs` and `BazelDepGraphValue` | Two owners use the same apparent name differently. Compare canonical owner, ordered entries, scope, mapping and A/B/A reuse. Preserve `selected_command_local_route_shares_mapping_and_classifies_source`. |
| Wrong extension result or load | `slug_loading_v2/src/module_extension_repository_file_effect.rs`, `SingleExtensionEvalFunction` and `ModuleExtensionRepoMappingEntriesFunction` | Vary a tag, defining .bzl, observed environment and dependency independently. Verify only the selected invocation contributes effects. Reject self, reciprocal and longer generated-owner cycles without publication. |
| Incorrect lock reuse | `slug_bzlmod_v2/src/{host_lockfile,lockfile_v28}.rs` and Bazel `BazelLockFileValue`, `BazelLockFileModule` | Compare absent, stale and changed recorded inputs under off, update, refresh and error modes. Preserve unrelated entries and stable bytes. No write on refusal, cancellation or failed final validation. |
| Missing content or wrong tree | `slug_core_v2/src/runtime/repository_workspace_driver.rs` and [workspace ownership](wp1225-general-repository-workspace-design.md) | Separate unrequested input, bad bytes, unsupported operation, resource cutoff and failed adoption. Verify real paths, modes, symlinks, manifest, digest and exact generation across mutation and restore. |

For new exact claims use the [pinned Bazel source](01-compliance-oracle-harness.md#canonical-bazel-9-baseline)
under `src/main/java/com/google/devtools/build/lib/bazel/bzlmod/` and
`src/test/py/bazel/bzlmod/`. Bazel 9.2 uses visible lockfile version 28.
Start with `bazel-lockfile-v28-schema`, `lockfile-error-registry-mutation`,
`module-extension-dynamic-getenv` or `module-extension-bzl-change-invalidation`
in `tests/v2_oracle/fixtures/`. Check the selected fixture's actual version,
generated status and assertions before reuse. Historical 9.1.1 or schema 26
captures cannot prove a 9.2 field. For demand-gated payloads follow the
[portable fixture](configured-cli-fixture.md).

## Scoped module-extension aggregates

Preserve the Slug-native `RootUsages` view and default `AllSelected`.
Carry scope and the complete predecessor graph through the key, observed
children, result and ordered validation. A successful root-only view says
nothing about unsupported nonroot usages. Independent generated Label paths
require a completed source certificate, the guarded canonical route and actual
immutable materialization.

## Ordered repository filesystem mutations

Keep the selected legacy Archive/Delete stream distinct from the General
workspace protocol. Legacy delete-only output still requires terminal
realization and a verified manifest. Check owner, nonce, ordinal, preceding
effects and the combined call index. Preserve 128 operations, 131,072 visited
entries, 4 MiB cumulative delete path work, depth 256 and 4 MiB + 64 KiB
frontier credit. Discard the taken prefix on failure. A successful scoped
delete grants no right to mutate a Host root, follow escaping links or
mix a separate legacy Execute tree into that transcript.

## 5.6A Repository semantic owner, materializer, and remote reuse contract

Bzlmod owns canonical descriptors and recorded inputs. Loading owns original
evaluation and projection of tracked inputs. Core alone realizes and publishes
the physical repository. A Stage 7 cache may supply verified content. A
matching cache key, directory name or marker file cannot authorize a result.

- Include defining loads, attributes, mappings, declared environment,
  watches, downloads and ordered process effects in the applicable structural
  identity. Keep typed errors separate from rendered diagnostic text.
- Reuse an immutable generation only after checking the current request and
  source certificates. An old root may prove backing for a live reader.
  It cannot satisfy a new request solely because the same path still exists.
- Exercise cold A, warm A, changed B, restored A, a late edit, overlapping
  callers and cancellation. Check selected output, reads, events, previous
  snapshot, actual cleanup and last-owner release. A change to irrelevant
  input must leave equal downstream facts reusable. Keep process epochs fresh.
- For future remote repository reuse, require reproducibility, complete
  recorded inputs, verified manifest and blobs, and atomic local promotion.
  Reject missing or corrupt entries without replacing accepted state. Skip
  reuse when inputs are unknown or volatile. No default activation follows.

For historical source profiles, byte ceilings, native prerequisites and
earlier focused acceptances use [the archive](../plan-history.md#consolidated-snapshot).
