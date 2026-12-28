# Stage 2 · Request ownership and publication

M1 is accepted. Use this reference when the [current packet](current-packet.md)
changes a command, its dependencies or its publication boundary. Core paths
below are relative to [app/slug_core_v2/src/runtime](../../../../app/slug_core_v2/src/runtime).
[DICE ownership](../../../../docs/developers/dice.md) covers equality,
invalidation, cycle detection, cancellation and locks.

## One command through the runtime

1. **Bind the request.** One-shot and daemon commands use the same native
   command roots. The daemon retains `dice.rs::WorkspaceRuntime` and its DICE
   graph. Keep policy inputs, events, effects, resource credit and revision
   guards scoped to their request. `request_revision.rs` binds the cycle
   detector after commit to the exact live context. A reopened cache at the
   same semantic version has a new context.
2. **Compute and retry.** `dice.rs::drive_guarded_command_attempts` drives
   one root. Missing observations return typed needs. Retire the attempt,
   drop transactions and drain cancellation work before progressing effects.
   Validate the full need against command authority. Preserve the original
   scope, writer and accumulated charges over retries. A reusable DICE value
   grants no permission to dispatch or publish.
3. **Select from the terminal root.** `demands.rs::select_demands` uses
   evaluated and reused dependencies. Each source anchor retains its own
   observations and exact materialization request. Group by source scope
   and request ID, preserving canonical order. Reject conflicting requests
   under one ID, missing or ambiguous bindings for path-bearing anchors,
   foreign workspaces and borrowing a parent anchor's request. Cached
   dependencies must still contribute demands without replaying old events.
4. **Validate before publishing.** `prepare_accept_with_revision_events`
   prepares the selected state. For a source certificate,
   `RequestRevisionRuntime::finalize_native_with_publication` checks the
   terminal version and reobserves the exact selected facts. A newer version
   or changed source requires retry without output publication. Commit the
   accepted revision before publishing its outputs under the same owner.
   Finish the prepared snapshot through Core. On refusal, cancellation or
   unwind, restore the previous accepted inputs, discard provisional events
   and release the lease. Never hold a shared lock across a DICE compute.

## Raw inputs and retained state

[PathObservationInputKey](../../../../app/slug_workspace_v2/src/path_observation.rs)
addresses a namespace, normalized path and operation. `None` means unknown
or revoked and requires discovery. An observed missing path is a concrete
result. Keep cumulative epochs for certificates and merge work. Ordinary
commands inject per-demand facts. Legacy snapshot and shard fixtures have
their own mode.

`path_inputs.rs` remembers even abandoned staged demands so restoration can
revoke them. Check the corresponding `materialization_inputs.rs` and
`repository_workspace_inputs.rs` ledgers when changing that set. Equal
payloads may share storage across a revocation while old transactions retain
their own version ranges. The server's `workspace_metrics.rs` reports advisory
metadata changes only. A zero count cannot justify semantic reuse.

## Checks for a changed boundary

Start with the affected test in the indicated owner, then exercise the
consuming command on a fresh and retained runtime. For retained-state changes,
compare cold, unchanged, edited and restored results, including events.

| Change | Existing discriminators |
|---|---|
| Revision or cancellation | `request_revision.rs` — `overlapping_post_demand_requests_discard_v1_and_accept_only_v2`, `one_waiter_and_last_waiter_cancellation_release_request_state` |
| Terminal demands | `demands.rs` — `equal_source_scopes_keep_distinct_exact_requests_and_paths_across_reselection`, `nested_equal_scope_anchor_cannot_borrow_its_outer_request` |
| Publication or rollback | `request_revision.rs` — `native_source_and_version_retries_never_invoke_output_publication`. `dice.rs` — `native_demand_acceptance_failure_restores_prior_snapshot_and_reopens_lease` |
| Raw path reuse | `slug_workspace_v2` — `per_demand_equal_reread_reuses_penultimate_payload_with_revocation_and_old_versions`. `slug_server_v2` — `advisory_miss_does_not_hide_configured_content_edit_or_restoration` |

For a repository continuation additionally prove that the configured root
still selects the authenticated owner and its generation at finalization.
The [handoff checks](current-packet.md#next-check) define the reproducer
and negative controls. This extension of the runtime remains unproved.
