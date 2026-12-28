# Stage 2: Rust Skeleton and Runtime Substrate

## Selected repository validation ownership

Source anchors retain their own exact materialization request and observed paths.
Selection groups by source scope plus exact request ID: a module name may cover
distinct canonical repositories. Same-ID differing requests, path-bearing anchors
with zero/multiple requests, foreign workspaces and nested-anchor borrowing fail
closed. Validation keeps original requests and paths through acceptance, with
canonical request order; no new authority, observation, DICE key or lock.

## Current status and reading guide

M1 shared DICE/request/source-certificate ownership is accepted. This document
owns the runtime integration contract and its remaining boundaries. The
[canonical plan](../2026-06-26-slug-v2-clean-restart.md) and
[current packet](current-packet.md) own scheduling; historical packet orders
and file/line budgets are not current instructions.

[AGENTS.md](../../../../AGENTS.md) owns compatibility and implementation
invariants, including the ban on ruleset-specific semantic adapters. Existing
special cases are compatibility debt, not an accepted way to implement rules.
Implement the shared Starlark/Bazel capability exercised by real rule sources.
[The DICE reference](../../../../docs/developers/dice.md) owns detailed key,
locking and live-context lifecycle rules; read it before changing those owners.

## Goal

Supply the Rust runtime in which repository acquisition, loading, configured
analysis, action declaration and execution compose through explicit producers.
The bootstrap path consumes this substrate to compile Slug using authentic
`rules_rust` sources. Runtime acceptance alone does not establish that build.

## Scope

| Owner | Responsibility |
|-------|----------------|
| `slug_cli_v2` | Parse commands and format accepted results; no evaluator semantics. |
| `slug_server_v2` | Transport, shutdown and one retained workspace runtime. |
| `slug_core_v2` | Request coordination, shared DICE graph and terminal publication. |
| Workspace/Bzlmod/loading keys | Tracked inputs, repositories, modules and packages. |
| Analysis/action keys | Providers, configured dependencies and declared actions. |
| REAPI integration | Consume declared actions and authenticated input trees. |
| `slug_oracle_v2` and Stage 1 harness | External reference evidence, never production semantics. |

Commands project facts from these owners. No command handler reconstructs a
semantic subgraph or independently resolves a rule. Keep capability helpers
local to their natural owner and introduce a shared interface only when another
consumer needs that same contract.

## Reuse Policy

Use real `dice`, `starlark-rust`, and narrowly wrapped REAPI/client/materializer
infrastructure. Events and console infrastructure may be reused without
exposing Buck semantics. A capability trait alone does not establish reuse:
a build must execute DICE computations and evaluate Starlark through the
retained runtime crates.

Do not import V1 app dependencies, Buck cells, BUCK/TARGETS discovery, Buck
target patterns or Buck executor configuration into the user contract. CLI
help advertises supported commands; unsupported flags/commands return
structured diagnostics without silently accepting them. Version and oracle
entry points retain the Bazel-9-compatible V2 identity contract.

## 2.5 Unified DICE Semantic Spine Gate

One workspace runtime retains one DICE graph across daemon commands. Typed
one-shot wrappers use the same native command methods and `AcceptedCommand`
publication boundary on a fresh runtime. Loading, Bzlmod, analysis, query,
cquery and aquery consume tracked producers on that graph.

Inject primitive observations and policy, not semantic results computed by a
parallel engine. Relevant file contents/absence, directory listings,
environment, options, repository mapping, lockfile policy and materialization
observations must participate in keys or tracked dependencies. Create, edit,
delete and recreate are explicit transitions. Watchers and scanners cannot
certify freshness; exact source observations and final validation do.

Snapshot-based `evaluate_workspace_targets*`, `evaluate_observations*` and
snapshot-query conveniences remain bounded non-published test/compatibility
APIs. They are outside the accepted typed-command path. Do not migrate them
merely for uniformity or use them to bypass native acceptance.

## 2.5A Request revisions, source certificates, and memory lifetimes

### Required request contract

Each request owns its base revision/runtime identity, immutable normalized
options and relevant environment, cancellation/deadline state, typed roots,
and presentation-only state. Semantic producers consume narrow structural
option projections. Expressions, output formatting and profiles stay local
unless their semantics affect a producer's result.

The runtime revision owner coordinates every potentially competing production
commit. DICE transactions remain fixed; `into_updater` is not a conditional
successor commit. The revision owner may compare current state, reobserve exact
sources, inject a batch and publish a successor. It never computes DICE keys,
evaluates Starlark or invokes a reentrant callback while holding its lock.

1. Compute a provisional result from immutable typed observations.
2. Preserve its exact demanded observations and dependency closure.
3. Validate terminal/selected-epoch association and reobserve the source
   certificate before releasing user-visible results or events.
4. Accept one compatible revision, or discard provisional state and retry.
5. On cancellation, failure or retry, release transactions, evaluators,
   continuations, effects, RPC interests and transfer-owned buffers.

A version advance retries without committing a stale selected snapshot.
Changed certificate demands replace only those observations in the complete
command epoch before a successor retry. Equal and unrelated observations keep
their shared result Arcs. Restorable failures preserve prior accepted state;
failures after irreversible acceptance fail closed. Never fabricate historical
filesystem reads or publish observations from incompatible source epochs.

`SourceCertificate` is a nonempty compact `PathObservationEpoch` with exact
shared result Arcs. It must be an exact subset of the terminal and selected
epochs. Native finalization reobserves Host and Materialization demands through
the active repository session, including missing, wrong-kind, symlink and read
error cases. Certificates are command-owned; they are not a second semantic
cache or a reason to copy dependency-owned values.

### Observed producer composition

Observed producer families cover path resolution/file/listing, REPO and ignore
policy, package lookup/boundaries, MODULE/includes, routed repository sources,
recursive `.bzl`, glob traversal and package loading. One mode-aware driver per
owner preserves semantics while selecting matching child families. Neither
legacy nor observed keys compute the other's key as a shortcut.

A carrier normally retains one natural semantic Result Arc plus one compact
path epoch. Merge exact completed child epochs in semantic evaluation order
before inspecting their results. Equal duplicate demands retain the first Arc;
conflicting values or operation mismatch remain typed outer failures. Need,
outer failure and cancellation publish no parent carrier or local event.
Completed semantic errors retain their decisive observation prefix.

Preserve each producer's terminal algebra rather than imposing one global
error reducer. Sequential evaluation stops at its first decisive terminal.
Issued full-batch analysis/query/build reductions scan in order and select
outer failure, incompatible Need, combined compatible Need, then the first
semantic terminal. Glob and include frontiers retain their accepted
prefix-bounded ordering: an earlier semantic terminal excludes later child
outcomes from its certificate. Later speculative work remains child-owned.

Package loading preserves anchor/source order, AST-order direct loads and
first-demand glob replay. Evaluator attempts use prepared values as local
scratch; drop the synchronous evaluator and borrows before computing a needed
DICE dependency. Only the terminal attempt publishes its local event batch.
Recursive child batches remain owned by those children.

Observed configured analysis retains its semantic Result Arc; its path epochs
remain dependency-owned. Semantic analysis errors stay transient/unequal;
outer observation errors keep their typed contract. Root event aggregation
must not turn a transient analysis error into a valid cached result.

### Command publication and events

Observed roots cover root PackageAll, neutral root Single, external Single,
root-only multi-build, loading query and cquery within their admitted surfaces.
This is ownership acceptance, not a claim of arbitrary rule/action breadth.
Native acceptance validates exact demand/value/Arc association before moving
the semantic Result Arc and events into `AcceptedCommand`.

The default association is exact. Root-only multi-build success may admit a
closure-selected dependency superset; terminal-only demands still fail. Only
its semantic Analysis-error lane may supplement unavailable-root selection
with already-associated local terminal demands. Repository sidecars remain
strictly controlled by the owning command's selection policy. Do not generalize
these exceptions without a discriminating capability need and proof.

Child DICE keys own event batches. One compact accepted node/batch epoch is
reconciled in closure order: changed nonempty `Some` emits, equal `Some`
suppresses, `None` removes, no-transition carries, and absent nodes drop.
`Some(empty)` remains distinct. Certificate-bearing source terminals use the
accepted matching-root current-closure policy; strict roots keep ordinary
known-None removal. Preserve the producer invariant and tombstone/reappearance
proof when changing either policy.

Prepare event/path/repository state locally, then replace it atomically only
after materializer acceptance. Need, outer failure, cancellation and restorable
abort publish no provisional batches. Accepted terminal tokens stay armed
through validation and are disarmed only after successful replacement.

### Memory-lifetime contract

Classify new retained/asynchronous allocations as service/container,
DICE-retained immutable semantic state, service-retained nonsemantic cache,
command state, phase/evaluator/action/RPC scratch, or asynchronous transfer.
State the relevant publication, replacement, invalidation, eviction, reset,
cancellation/join and shutdown release points.

Retained values may reference owned immutable dependencies and frozen modules,
never a mutable evaluator heap or command scratch. No transaction, evaluator,
mutable traversal map, prepared replay map or worker leaks into a DICE value.
Use existing compact collections, `Dupe` and `Allocative`; dropping a nonsemantic
cache cannot remove
semantic truth. Allocation taxonomy does not authorize a custom scheduler,
arena or allocator protocol. Apply the same-command memory gate in AGENTS.

## Native path-input history boundary

Normal commands inject exact-demand optional raw DICE inputs. `None` means
unknown/revoked input and yields Need; it is distinct from observed Missing.
Path epochs remain certificates and merge scratch. Explicit legacy/normal
modes prevent old cached snapshot values surviving transport installation.
Full operation, path, namespace and observation equality remain semantic.

A command-owned `SmallSet` ledger retains the union of staged demand identities,
including failed/discarded updaters. Attempt, selected acceptance and abort
restoration atomically inject desired `Some` plus removed `None`. Its
synchronous mutex never spans await, compute or commit. Source-change
finalization uses that same demand set.

Equal-payload history may reuse only the penultimate same-key `DiceValidValue`
Arc after full equality while preserving a new version range, range closure
and invalidation. A -> None -> equal A can share payload storage without hiding
Need or changing old transactions. Longer recurrence, distinct values and
version metadata remain unbounded; this is not DICE GC or whole-build memory
acceptance.

## Daemon advisory reporting boundary

`workspace_metrics` retains file metadata only for advisory `invalidated_files`.
It may count metadata touches or miss indistinguishable changes; it never owns
semantic invalidation or reads/retains file payloads. Warm scans drain prior
metadata rows and transfer overlapping path buffers. Root canonicalization
failure preserves the prior report; repeated concurrent paths use the first
observation. Legacy explicit snapshot helpers remain limited to their callers.

## Live-context cycle ownership

Follow the DICE reference's committed `DiceLiveContextId` contract. Fresh
request proxies bind to one weakly registered coordinator per exact engine,
version and live-cache epoch. Environment and effects stay request-local.
Parent-owned pending edges survive child-attempt replacement, retirement uses
exact attempt tokens, and completed unreferenced history compacts. The retained
workspace runtime owns/polls legacy actors; retries, acceptance and restoration
drain cancellation workers. Cycle plumbing owns no semantic cache or source
certificate, and no lock crosses a compute.

## Repository Label-path retry boundary

A complete-only lexical path key combines an authenticated root/repository
source route with canonical package/target address. It reuses package lookup
and materialization dependencies and returns normalized physical path plus
observation namespace without resolving or expanding a target.

A synchronous repository evaluator may return a typed unresolved-path demand.
The outer effect key drops evaluator, heap, invocation state and borrows before
computing that dependency, then retries with a bounded invocation-local
prepared map. Speculative effects, environment names and prints are discarded;
terminal evaluation errors retain their existing terminal print batch. This
shared repository API is not a ruleset-specific semantic implementation.

## Acceptance Criteria

M1 was accepted by the exit audit from `57a7a69c` on 2026-08-18. Preserve:

- One retained daemon DICE graph and the same typed one-shot publication path.
- Exact key/dependency explanation for warm reuse and mutation invalidation.
- Relevant/irrelevant overlay separation, genuine overlapping private requests,
  and one-waiter/last-waiter cancellation proof.
- Exact certificate reobservation, stale-result suppression, atomic acceptance
  and restoration after failure.
- Create/edit/delete/recreate and A/B/A lifecycle proof, ordered cold/changed
  events and silent compatible warm commands.
- Compact retained state with no fallback scan, second graph, semantic side
  cache or lock across compute.

Bazel's source-demand/client-lock oracle establishes its public serialized
behavior. Slug request overlap, revision/certificate identity and final
reobservation remain Slug-native. Do not infer public command concurrency from
private overlap proof. Unsupported historical snapshots and exact Bazel
identity bytes remain outside M1.

## Remaining boundaries and validation

Bootstrap progress is owned by [Stage 10](10-bazel-build-and-bootstrap.md).
Extend these runtime owners only when the next authentic public command needs
a missing shared capability. Ruleset-specific adapters must be removed through
actual compatibility, including tests showing the primitive is independent of
rule repository/name/version/source location; previous acceptance is no waiver.

Use focused lifecycle/terminal/ownership tests for changed contracts plus the
relevant public Bazel oracle and dependent suites. Reuse accepted evidence;
do not rerun unrelated suites merely because a packet label changes. Keep
compilation separate from measured workload execution. Scanner/path-payload
microbenchmarks establish only their measured scopes; whole-build fit and
self-compilation require their own acceptance. Historical suite counts and
inherited failures below describe their commits, not today's test status.

## Historical evidence index

The complete pre-compaction record is preserved at commit
`ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea`, at this same path. The links below
pin that revision; historical schedules, caps and adapter allowances are not
current authority.

| Topic | Pinned record |
|-------|---------------|
| Skeleton, reuse and early daemon scaffolding | [Lines 89–833][history-skeleton] |
| Request revision and source-certificate design | [Lines 834–1165][history-request] |
| Host paths, MODULE, `.bzl`, glob and package frontiers | [Lines 1237–3051][history-host] |
| Configured analysis, singleton, cquery and repository sources | [Lines 3101–5362][history-analysis] |
| Query events, epoch certificates, external/multi publication, M1 exit | [Lines 5363–6741][history-publication] |
| Repository Label-path retry | [Lines 6742–6769][history-label] |

Memory follow-ups retain their original scope and measurements in
[memory-repair-2026-10-02.json](memory-repair-2026-10-02.json),
[memory-scan-followup-2026-10-02.json](memory-scan-followup-2026-10-02.json) and
[memory-payload-reuse-2026-10-03.json](memory-payload-reuse-2026-10-03.json).
These accept path-history, scanner and payload-sharing controls respectively;
they do not establish whole-build memory fit or bootstrap completion.

[history-skeleton]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/02-rust-skeleton-and-runtime-substrate.md#L89-L833
[history-request]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/02-rust-skeleton-and-runtime-substrate.md#L834-L1165
[history-host]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/02-rust-skeleton-and-runtime-substrate.md#L1237-L3051
[history-analysis]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/02-rust-skeleton-and-runtime-substrate.md#L3101-L5362
[history-publication]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/02-rust-skeleton-and-runtime-substrate.md#L5363-L6741
[history-label]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/02-rust-skeleton-and-runtime-substrate.md#L6742-L6769
