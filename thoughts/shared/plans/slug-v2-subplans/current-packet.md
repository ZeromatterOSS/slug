# M7A · Resume configured work after an authenticated extension

Packet: WP-7-425-m7a-general-repository-process

Status: INACTIVE_IMPLEMENTATION_IN_PROGRESS. General production stays Disabled.

**Active work is R1, the test-only configured handoff.** Read the next
check and your [assignment](#parallel-assignments). Implementers of the
transition also need [the three checks](#three-checks-in-the-existing-driver).
The [activation section](#limits-and-production-activation) lists constraints
to preserve and subsequent gates. It does not authorize activation in R1.

## Next check

**Prove that one authenticated owner can hand the original Cquery back to
Core's normal command loop.** Start with a small red test. After two admitted
scratch-child calls, the real configured root must request a generated
repository, consume it, and return its target. Before the change,
`ScratchChildOwner` still counts as a pair. The pair guards reject non-path
progress or a terminal. Confirm the first actual refusal, including the
absence of publication. If the case already succeeds, trace the actual entry
point and test the first missing invariant below. Do not implement another
`ConsumeCompiler*` step or dispatch the pending LLD command.

1. Run `python3 scripts/v2_plan_status.py` and compare your checkout with
   `4797eb00c`, the reviewed integration baseline. Inspect local changes
   separately. Check the [native prerequisites](#validation-and-stops)
   before a large build. The fixture and local controls can proceed if
   the installed environment is unavailable. Keep the native gate open.
2. Use the [five verified Bazel cases](bootstrap-review-2026-12-28.md#single-owner-oracle)
   and [source bundle](wp1225-owner-resume-oracle-2026-12-28.json).
   Reuse `selected_tool_source/tests.rs::Fixture::new`, `assemble_probe_source`
   and `configured_deps_root` from the [installed test setup](../../../../app/slug_core_v2/src/runtime/guest_namespace/execute_probe.rs).
   Apply all `inputs.files`, including the public host platform. Call
   `enable_ordinary_test_workspaces` as in `ordinary_extension_replay` and
   assert `GeneralWorkspace` to rule out the `GeneratedFileEffects` path.
   Bind **one** generator, downloaded from a pinned distdir before the
   first scratch child. Query creates `work/state`. Generate checks its byte
   and creates `result`. Both exit zero silently. The extension prints after
   each success. `deps(//use:value)` must include `@@+ext+proof//:value`
   whose file contains `generated`. Keep `ORDINARY_REPLAY_EXTENSION` as
   a separate two-owner, nonzero-exit control.
3. Prove both real dispatches, a live two-record input, a verified owner
   certificate and reset to idle before calling a refusal the handoff
   regression. Diagnose an earlier failure in fixture admission or capture
   separately.
   Expect `progress_inner` to refuse a non-path Need with
   `unexpected_successor_need`. A terminal reached first currently gets
   `SelectedExtensionProcessRefused`. Record which branch actually runs.
4. Review the transition below before implementing it. Allow the new
   capability only through the test admission. Preserve all existing
   default, launch-only and protected profiles. Follow the [delivery
   order](bootstrap-readiness.md#delivery-order) after acceptance.

**Fixture admission.** Under the installed Linux test guards, reuse the
offline command setup in `source_preparation/locked_query/qualification.rs::start_child_command`.
Use a narrow fixture wrapper there if needed. `qualify_locked_query` and
`execute_locked_query` always discard. Keep them as negative controls.
Prebind the actual owner, two sites, ordinals, source and tool digests,
typed generator at index 0 and full literal verb at index 1. Require both
extra tool roles absent. The locked crate policy assumes different argv,
routes, generated set and warnings. Give the fixture separate checks at
`observe_selected_extension_handoff`, dispatch and owner verification.
`ctx.watch(Label("//:marker"))` produces a Host observation here. Check
its digest in the selected raw epoch. No `ctx.path(Label(...))` data image
exists to satisfy the locked crate watch checker. Do not weaken locked
assertions or infer admission from observed calls.

## Contract for the handoff

- **Exact on the admitted Bazel 9.2 surface.** Run the original Starlark,
  preserve argument kinds/order, environment removal vs empty, cwd, exit,
  output, ordered writes/reads and warning order. Use the
  [API sources](wp1225-repository-api-source-contract.md) and Bazel
  `src/test/shell/bazel/starlark_repository_test.sh` tests
  `test_starlark_repository_execute_env_and_workdir`,
  `test_execute_environment_remove_vars` and `test_starlark_repository_execute_stderr`.
  Use the [Stage 1 provenance contract](01-compliance-oracle-harness.md#fixture-provenance-contract).
  Core has `serde_json` in dev dependencies. Move the verified bundle to
  the test owner when the harness consumes it. Keep one copy, updating
  this link and the replay path. Compare label multiplicity, generated
  bytes and ordered success prints separately.
- **Slug-native.** Core owns the live writer, command origin, replay instance,
  lease, quotas and physical generation. Loading owns pure-first discovery,
  typed Need and original callbacks. Bzlmod owns ordered records, predecessor,
  full structural request and successor. The existing
  `HostSelectedExtensionOwnerCertificateObservationKey` plus current
  observations justify selection. The continuation and result belong to
  one request. Sharing immutable DICE facts never shares an effect, event
  buffer or launch authority. Prove two overlapping commands cannot spend
  one another's credit or publish the older revision. See [DICE ownership][dice].
- **Unsupported/deferred.** No new production execution site, network, repin, cross-command
  process reuse, public flag, Java helper, relaxed quota, new DICE key or
  platform. Preserve the [selected-source boundary][bridge]. This check
  retains its restrictions on derived paths, links and listing. General
  compiler support and public self-build remain open.

| State | Allow | Reject before the next effect |
|---|---|---|
| Before dispatch | Existing preselected admission, complete typed claim, current source/tool bindings and exact command environment | Unadmitted site, mixed claim, wrong role, swapped equal-length path, stale source, early terminal |
| Between calls | Original path retries and exact next call on the same owner, session, scope and first result | Different predecessor even with equal bytes, repeated dispatch, extra workspace, changed arguments or authority |
| Owner terminal | After the second authenticated result, validate selected effects, routes, watches, events and current raw paths. Retire the owner attempt before transferring the guard | Pair-only permit, changed owner, missing or unused record, third call, foreign effects or stale Host bytes |
| Configured continuation | Move the original guard and root into the existing guarded loop once. Apply the narrow checks below before progress and again before publication | Re-entry, authority inferred from a label or transcript length, mixed unvalidated I/O, late edit or cancellation |

### Three checks in the existing driver

1. **Transfer once.** `guest_namespace/owner.rs::verify_owner` advances
   Generate and borrows the guard. After verification and `reset_to_idle`,
   move the guard with a non-cloneable continuation into `drive_after_replay`
   on the original root. Drop the view and retain no tool images. Calling
   `resume_ordinary_with_tool_image_reuse` here advances twice. Preserve
   the exact advanced input, command scope, session and certified spec.
2. **Progress narrowly.** Keep `is_scratch_child_pair`, `keeps_writer_scope`
   and normal pair restrictions. In `drive_guarded_command_attempts` reject
   any further process claim. At `CommandAttemptResult::Retry` after drain,
   validate the whole batch against the live continuation before calling
   `progress_admitted_needs(need, false)`. Admit only the certified File
   reservation, writes, issuance and required path observations. Deny
   repository Execute, new sources, unrelated work and mixed requests.
   Never hold a transaction or lock over effects or reset work credit.
3. **Prove final selection.** Allow the `prepares_child` terminal exception
   only with this live continuation. Before `prepare_accept_with_revision_events`,
   require `SelectedExtensionProcessInputKey::equality` with the advanced
   two-record input. Match `selected.sidecars().demands().repository_requests()`
   to the current `GeneralWorkspace` realization, owner, reservation, spec
   and generation. Revalidate watches and raw paths. The certificate alone
   cannot show the configured root selected the owner. Never introduce a
   second terminal root for proof. If the selected demands cannot establish
   that link, review the missing evidence before changing DICE or Loading.

Run three separate consumer checks.

- Drop the dependency after owner validation. Abort the stale attempt,
  drain, reap and restore the previous snapshot without publishing.
- With `srcs=[]` run fresh **ordinary** Cquery on the same runtime without
  a `ScratchChildOwner` input or continuation. Only the root may appear.
  Expect no dispatch, extension event or generated file from that command.
- With the same empty consumer and a pre-handoff pair, still refuse the
  early terminal. No command can earn a continuation without both calls.

Bazel exposes a Query print on the corrupt-input control. Slug's suppression
of speculative events is Slug-native. A changed extension must fail the
old policy before dispatch. Never admit it to reproduce a Bazel failure.

**Lifetime.** Move one command-owned guard, never clone the writer or
retain an evaluator heap. Keep validation scratch local to the attempt.
Only the dispatched job owns its transfer buffers until join. Check
resource high-water and last-drop counts on success, failed validation,
cancellation and shutdown, including an overlapping reader. No new
service cache, DICE payload or retained transcript copy is needed.

## Parallel assignments

All paths below are relative to `app/slug_core_v2/src/runtime/`. The root
owns the fixture transfer, integration, test binaries, plan status and any shared file. Use one
Cargo writer and one installed run at a time. A single implementer can
take these in the order test, review, implementation, validation.

| Owner | Exact write scope | Return |
|---|---|---|
| Test worker | `guest_namespace/execute_probe.rs` for a module declaration and new `guest_namespace/execute_probe/owner_resume.rs` with `owner_resume/fixture.json` transferred by the root | A failing real-root test, path-only control, wrong-authority and rollback cases, exact selectors. Reuse existing builders. Add the separate small-case comparator to this new test module. |
| Lifecycle worker | Read only in `guest_namespace/{owner,query_handoff}.rs`, `source_service/command_scope.rs`, `repository_workspace_driver.rs` | Trace where the scope, six counters, effects and guard move or retire. Identify any branch that double-advances or resets credit. |
| Reviewer | Read only, independent design then final diff | Try a foreign or spent handoff, late Host edit, cancellation and empty prior state. Report the first uncovered branch or accept with tests. |
| Root | `guest_namespace.rs`, `guest_namespace/owner.rs`, `guest_namespace/query_handoff.rs`, new private `guest_namespace/owner_resume.rs`, narrowly scoped guard plumbing in `dice.rs`, fixture-only wiring in `source_preparation/locked_query/{launch,qualification}.rs` if needed | Production-compiled private transition with no new public caller. Test-only setup stays behind its current guards. Keep orchestration out of the large `dice.rs`. |

Keep the integrated provider, Aquery, archive, SmallMap and compiler-script
changes outside this patch. If a different owner is necessary, record the concrete
missing contract and revise this allowlist first. Drop temporary tracing at
acceptance. Keep the diagnostic prefix as a control until the ordinary
replacement proves its mutations and cleanup, then remove redundant
test-only branches in the [cutover gate](bootstrap-readiness.md#delivery-order).

## Validation and stops

**Check the host first.** For the [installed launcher](../../../../tests/v2_fixture_support/installed_repository_qualification/README.md)
use an unprivileged Linux x86-64 account, root-owned `/usr/bin/bwrap`
and `/usr/bin/python3` and a short, protected installation path. Check GNU
`as` and `ld` for the fixture. A missing helper or a namespace refusal
blocks the native proof. Record it separately from a Slug failure. Use the
[offline Bazel recipe](bootstrap-review-2026-12-28.md#single-owner-oracle)
when checking changed fixture bytes. It needs no installed Slug helper.

**Run the smallest controls first.** Use pinned `nightly-2025-09-14` via `rustup which`. Build separately with
`cargo test --locked --offline -p slug_core_v2 --lib --features
installed-cquery-diagnostic --no-run --message-format=json`, then
`cargo test --locked --offline -p slug_loading_v2 --lib --no-run --message-format=json`.
Also check the default Core library and `slug_cli_v2`. Resolve executable paths from
Cargo JSON. Match these suffixes **uniquely** against `--list`, then
use the orchestration skill's exact preflight and execution with the full
names. Include every new selector. Require the number executed to match
the number requested. A skipped or empty selection leaves that gate open.

- Core controls include `child_preparation_rejects_mixed_claim_and_terminal_before_publication`,
  `locked_pair_launch_requires_its_own_envelope_and_both_pins`,
  `locked_owner_requires_exact_ordered_warning_batch`,
  `native_demand_session_drives_real_dice_repository_then_path_then_complete`,
  `native_demand_acceptance_failure_restores_prior_snapshot_and_reopens_lease`,
  `overlapping_post_demand_requests_discard_v1_and_accept_only_v2`,
  `installed_cquery_clock_survives_writer_handoff_without_resetting_work`
  and `staged_work_preserves_each_request_limit_and_retires_the_exact_predecessor`.
- Loading controls include `scratch_child_probe_refuses_new_needs_early_execute_and_scratch_only_completion`,
  `scratch_child_owner_requires_both_calls_before_the_terminal` and `scratch_child_owner_certifies_generated_bytes_once_and_refuses_extra_work`.
  Confirm no accidental early terminal, extra call or repeated print.
- Check native selectors against `--ignored --list` separately. Use the
  supervised installed environment for `installed_ordinary_extension_replays_configured_query`,
  `configured_completed_process_replays_with_source_dependencies` and the
  new real handoff if it needs the helper. Run the
  [installed launcher](../../../../tests/v2_fixture_support/installed_repository_qualification/README.md)
  to preserve refused ordinal zero, A/A/B/A, nonce, contention and retirement.
  A missing native prerequisite leaves that gate open. Never run an
  unconfined substitute. The existing two-owner comparator silently skips
  without `SLUG_V2_BAZEL`. Also set `SLUG_V2_BAZEL_INSTALL_BASE`,
  `SLUG_V2_BAZEL_REGISTRY` and `SLUG_V2_BAZEL_REPOSITORY_CACHE`.
  Require actual comparison output.

A wrong result stays with its producer. For a missing observation, identify
the first absent dependency or selection. For a resource refusal record
the first counter, before/after, phase and cleanup, then use the bounded
[Stage 5 decision](05-bzlmod-and-repository-graph.md#ordinary-command-checkpoint).
A second identical refusal is not a reason to invent another permit.
Replan for a new authority, semantic owner or resource contract. Keep
the proven controls and work on disjoint gates. Require independent final
review and no default authority change before accepting this slice.

## Current result and next checks

- At `4797eb00c` the five [Bazel fixture cases](bootstrap-review-2026-12-28.md#single-owner-oracle)
  replayed successfully. The new single-owner Slug regression is unproved.
  The closest passing installed comparator uses two owners. Do not count
  a successful Bazel replay or a missing-helper skip as a Slug result.
- `7f1b090b2` reached the first template stat after 426 retries and
  two confined GCC probes. [The narrower `4e96da7bb` diagnostic](bootstrap-review-2026-12-28.md#existing-candidate-and-independent-checks)
  reached the eight-argument linker request after 432 retries, 63/64 Source
  attempts and three template writes. It stopped before dispatch. Treat
  this as evidence of one path only. General execution is still Disabled.
- [Protected measurements](bootstrap-review-2026-12-28.md#what-changed-the-recommendation)
  retain the separate Cquery, Aquery and NativeLink evidence. A full ordinary
  graph, required provider/action fields, execution, matched memory/latency
  and the two-stage fixed point remain open.

## Protected replay

Use the [pinned procedure and selectors](https://github.com/ZeromatterOSS/slug/blob/7f1b090b255e1c4770a46c0b0184bacf8b67d935/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L25-L68)
when those owners change. The [archive index](../plan-history.md#december-2026-bootstrap-checkpoints)
also gives local commands and ranges for the policy table, digest windows,
field omissions, prefix floors and earlier failures. Do not run the
980–2,622 s protected comparisons for a private unrelated correction.

## Limits and production activation

Reserve the final absolute root and observation instance before evaluation.
Adopt that same root with unchanged embedded paths. Each command starts a
fresh process epoch before any prepared input or materialization reuse.
Only exact records can replay within it. Never hold a DICE transaction,
Starlark evaluation or mutex while executing the child.

Use the [rolling detached lease][lease]. Trusted setup attaches the incoming
lease in its owning user namespace and mints the next clone from that attached
root. The next launch awaits quiescence, complete capture and record acceptance.
Sealed Source owners retain backing without mount authority. Every trusted
file/archive/delete/manifest operation uses the same rooted FD even if the
display path is missing or refers to another tree. No keeper, Host alias,
proc reopening, copying or privileged fallback is admitted.

Keep 128 roots, 16 MiB metadata, all initial/successor states and records, and
128 Executes per transcript and per command. Keep 1 MiB per output stream,
the 30-second operation maximum, and the 64 MiB Process tree and cumulative
history discipline. Keep the 27-second Source work plus 3-second cleanup clock,
512 MiB native bank, 512 FDs, 8 GiB backing, Source64 and 256 KiB worker stack.
Keep 136 MiB XZ logical/codec bounds, 128 MiB compressed capture allowance,
512 MiB/call and 1 GiB cumulative archive decode per applicable repository.
Track the [six command counters](05-bzlmod-and-repository-graph.md#resource-decision-before-the-cold-graph)
separately. The [selected design][design]
owns all unchanged Source, archive, process, construction and backing limits,
exact/+1 boundaries, rooted IO and file split. Timeout, cancel, overflow and
setup failure kill and reap before disposal. Normal nonzero exits retain the
actual result and next tree, including modes, deletes and admitted literal links.

Inactive protocol, rooted resolution/IO, native readers and confined runner
components may proceed. Before atomic production activation, prove actual
pre-payload lease transfer, full archive/process quota transition and retention
admission, uniform syscall/mount/socket/device/FD confinement and lifecycle.
Discriminate unrelated sequential originals, adopted absolute path bytes,
nonzero writes/deletes, env/cwd/quiet, Host mutation before warm reuse, exact/+1
quotas, foreign predecessor/lease, confinement and last-owner release. Reuse
the actual launcher and pinned Bazel evidence. Run normal/owned owner and
direct-dependent checks, one broader integration sweep, a fresh default CLI
and justified public Rust cquery at a fresh unused destination. Independent
final review precedes activation.

Reuse the [installed lease and quota sweep](wp1225-installed-lease-quota-sweep-2026-11-29.json),
daemon admission and generation checks (`81e444ef8`), and the late Host edit cases above.
These cover repository-rule Execute. Pinned extension Execute (`74b6100c1`)
requires admission.

Keep one supervised scratch slot, 8 GiB growth, the separate whole-command
[memory and latency gates](08-ruleset-and-command-conformance.md#86-real-workspace-and-measured-performance-ratchet)
and the ordinary [readiness matrix](bootstrap-readiness.md#readiness-matrix).

[bridge]: wp1225-general-repository-workspace-design.md#selected-source-snapshot-bridge-accepted-inactive-component
[lease]: wp1225-general-repository-workspace-design.md#physical-root-spelling-and-repeated-attachment
[design]: wp1225-general-repository-workspace-design.md
[dice]: ../../../../docs/developers/dice.md
