# Repository workspace ownership

This is a reference for WP425. General production execution remains **Disabled**.
The [current packet](current-packet.md#next-check) selects the change.
Use the section for the boundary being edited. The
[pre-pass design](../plan-history.md#consolidated-snapshot) preserves
the detailed algorithms, exact quota calculations, proofs and rejected
alternatives. The old experiments carry no activation authority.

## Compatibility and semantic owner

| Owner under `app/` | Owns | Reject before proceeding |
|---|---|---|
| `slug_loading_v2/src/repository_rule_context/workspace.rs` and `module_extension/selected_scratch/` | Evaluate the actual original. Prepare paths, operation arguments, typed Needs and ordered events. Distinguish the repository rule from the selected extension. | Foreign path, mixed claim, stale caller, changed argument, unused record or unobserved source |
| `slug_bzlmod_v2/src/repository_workspace/{operation,sequence,state}.rs` | Structural descriptor and reservation, epoch, ordinal, predecessor, operation, actual result, successor and terminal realization | Equal bytes under a different instance, operation at the wrong ordinal, transient prefix mistaken for completion |
| `slug_core_v2/src/runtime/` | Physical backing, FD and mount authority, source scope, transfer, process and writer lifetimes, final adoption and disposal | Wrong command or backing, unverified lease, missing credit, early delivery or changed final selection |

[DICE](../../../../docs/developers/dice.md) owns the tracked semantic graph.
Native handles, workers and printers stay with the command. Return a typed
Need, drain the attempt, validate the whole request, perform native work and
inject a complete immutable observation before reevaluation. Never keep a
DICE transaction, evaluator or shared lock across that work.

Use the [API comparison](wp1225-repository-api-source-contract.md) to
classify observable differences. Authorization can restrict a capability.
It cannot replace rule semantics. Keep admission of one installed test
separate from a public default route.

## Sequence, snapshot, API and freshness

1. Start a new process epoch on each command before considering reuse.
   Reserve the final spelling and instance before exposing a Path. Use
   that same absolute root for file, template, delete, archive, execution
   and adoption. Never rewrite an embedded path after evaluation.
2. Match the complete ordered prefix. Exact replay in one epoch returns
   the recorded result without repeating effects or rewinding the tree.
   For new operations, check the actual preceding state and append exactly
   one record after physical completion. A staged group of disjoint File
   writes still needs individual records and predecessor checks. Keep the
   eight-write, 64 KiB lookahead boundary and stop at observations.
3. Capture modes, bytes, literal link targets, directories and deletions
   after quiescence, including on a normal nonzero exit. Compare paths,
   bytes, EOF and identity before reusing a body. Incomplete capture,
   cancellation or partial failure consumes the mutable generation.
4. Revalidate selected source certificates, effects, required observations,
   watches and terminal owner on the current revision. Promote the exact
   verified generation once. On failure preserve the previous accepted
   snapshot and discard speculative events. Allow existing readers to
   finish before releasing the last immutable backing.

Start with Bzlmod tests `replay_requires_full_operation_index_predecessor_and_generation`
and `nonzero_exit_keeps_writes_deletions_modes_and_later_read`. For a
configured extension additionally prove [the original consumer](current-packet.md#contract-for-the-handoff).
A valid repository-rule replay cannot prove that selection.

## Physical root, spelling and repeated attachment

Use `repository_physical_root.rs`, `repository_mount_lease.rs` and
`repository_root_io.rs` in Core. Pay for the backing and controls before
creation. Check the real tmpfs root, device, inode, mount identity, page
size and quota pair. A bind of a subdirectory fails the root check.
Trusted I/O stays relative to the held descriptor even when the display
path disappears or names a different tree. No Host alias, copied root,
proc reopening of workspace data, keeper or privileged fallback.

In its owning user namespace, trusted setup consumes the incoming lease
and mints the next detached clone from the **attached** root before
launch. Keep that successor unavailable until the exact request's child and
descendants are reaped, all captures complete and the record is accepted.
Shared backing retains one allowance until last drop. Sealed readers have
no mount or mutation authority. Check `rolling_mount_predecessor_reuses_only_its_current_retained_credit`
and `shared_backing_clones_hold_one_allowance_and_control_until_last_release`.

## Selected-source snapshot bridge (accepted inactive component)

[Bridge evidence](wp1225-selected-source-bridge-acceptance-2026-11-08.json)
covers a separate Source reservation and closed digest manifest. Use the
natural workspace, local, immutable or builtin route and current mapping.
Demand the snapshot before revealing paths or reusing prepared data.
Bind file digests and sizes, modes, kinds and literal links to the actual
reservation. Admit only the proven Label/Path, read, template and execute
routes. An available but undeclared path, unsupported derived attribute,
listing or string round-trip never falls through to Host lookup.

Inspect `repository_workspace_driver/{source_snapshot_tests,source_link_tests}.rs`
and Loading's `general_source_string_symlink_cannot_use_available_but_undeclared_or_future_source`.
Test a stale source, a foreign or retired reservation, a late Host edit and
a still-live reader. Recompute on tracked changes and revalidate before
publication. Equal contents alone grant no physical access.

## Cold repository realization across bounded stages

Use [Stage 5's measured decision](05-bzlmod-and-repository-graph.md#resource-decision-before-the-cold-graph)
before another cold graph. Keep live writer capacity separate from
cumulative demand. Compare a tiny two-writer fixture with uninterrupted
execution. Drain and retire the predecessor, transfer only the remaining
six counters, the original clock and the bank. Revalidate read-only
publications on the successor. Refuse an old generation or a second
transfer. Test cancellation immediately before and after retirement,
resource exhaustion and last-reader release.

Start in `source_service/command_scope_tests.rs` with
`staged_work_preserves_each_request_limit_and_retires_the_exact_predecessor`.
For the supervised configured tests inspect the ignore guards in
`repository_workspace_driver/tests.rs`. Include
`configured_original_archives_replay_across_acquisition_stages` and
`configured_completed_process_replays_with_source_dependencies` when
their dependencies change. A handoff cannot cure a cumulative shortfall.

## Archive envelope and irreversible process transition

Trusted mutation starts in Archive mode. Keep archive bytes, compressed
storage, decoder scratch, descriptor slots and retained history separately
charged. Validate the prior state and quotas on the **same backing** before
the first process. The transition to Process is irreversible. Preserve
the 64 MiB body, 8,192-entry and 1 MiB name ceilings in
`slug_bzlmod_v2/src/repository_workspace.rs` and the
[other operation and command limits](current-packet.md#limits-and-production-activation).
A virtual backing quota does not establish a peak RSS bound.

For a change to accounting use the [detailed envelope and failure cases](https://github.com/ZeromatterOSS/slug/blob/4797eb00cf098471f2690825b6cf4707ee71b863/thoughts/shared/plans/slug-v2-subplans/wp1225-general-repository-workspace-design.md#archive-envelope-and-irreversible-process-transition)
and inspect `repository_quota_transition.rs`. For each changed dimension
prove exact capacity and one over, rejection before uncredited allocation,
cleanup on every error and release only after the last actual resource.

### Optional expected checksum for General archive acquisition

Keep absent expectation distinct from any digest. A provided checksum
must match. With no expected checksum, bypass checksum-keyed hits and
perform fresh admitted acquisition. Bind the actual compressed digest,
size, EOF and regular-file identity to the very FD used for extraction.
Return the actual SHA-256 and integrity. Exact within-command replay
does no I/O. Use the [omission controls](wp1225-repository-api-source-contract.md#general-archive-checksum-omission).
The separate pinned Source path still requires its original integrity.

## Confinement and implementation split

Use `repository_process_{owner,launch,helper,policy}.rs` and the
[installed launcher](../../../../tests/v2_fixture_support/installed_repository_qualification/README.md).
The trusted installation supplies the helper and confinement tools. Launch
only through the verified policy. Keep setup FDs out of the payload, isolate
the namespaces, enforce the read-only mounts and default-deny syscall policy.
Test inherited FDs, sockets, devices, nested mounts, symlinks, unsupported ABI,
foreign images and detached writers. The [full policy and owned runner](https://github.com/ZeromatterOSS/slug/blob/4797eb00cf098471f2690825b6cf4707ee71b863/thoughts/shared/plans/slug-v2-subplans/wp1225-general-repository-workspace-design.md#confinement-and-implementation-split)
define the checks required before changing a boundary.

An owning worker retains the exact PID1 witness, control handles and
credits through cleanup. A cancelled waiter or reaped monitor alone
cannot establish namespace death. Require the authenticated handshake
before releasing authority. Kill, reap and join before disposal on failure.
Restore prior state on refused publication. Check both command cancellation
and daemon shutdown. Preserve the [installed sweep](wp1225-installed-lease-quota-sweep-2026-11-29.json)
and independently review the [activation conditions](current-packet.md#limits-and-production-activation)
before any public cutover.
