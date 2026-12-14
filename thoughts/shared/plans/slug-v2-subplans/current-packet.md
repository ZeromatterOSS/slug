# General sequential repository workspace and process APIs

Packet: WP-7-425-m7a-general-repository-process

Status: INACTIVE_IMPLEMENTATION_IN_PROGRESS. General production remains Disabled.

## Current result and next checks

**Next check.** Verify cleared-output replay of `//app/slug_cli_v2:slug`
with the [bootstrap runner](../../../../tools/v2_oracle/public_bootstrap.py)
in `--warm-republish-only` mode. At `f774a54c3` the full cold build passed
but the warm request failed during initial Archive verification. The
focused control at `79252e599` now passes with the same 9,135 bytes free.
Only the full replay can show whether subsequent operations fit and every
action hits the cache.

Use a freshly built stage0 from the reviewed Linux O3 profile, both
executable observers, the existing limits and a fresh supervised scratch
directory. Require `warm_republish_passed=true`, one hit per cold action,
zero direct-local actions and unchanged action order, producers, published
outputs and cache records. Verify both observers close and the original
output root is restored. On failure, record the first failing operation
and, for a resource refusal, the required and available bytes. Reproduce
that boundary in a focused check before another full run.

On success, recheck retained Aquery after the predecessor request change
at `25aeab8aa`. Use the terminal provider counters from `d2e02f710` before
changing traversal order. Warm Build, typed graph coverage and the
independent stage2 build each need their own evidence.

### Measured results

Fresh installed O3 Query at `75b8afd10` completes in 878.87 s with complete
typed coverage. Its 20,773 nodes and 50,299 edges match pinned Bazel 9.2.

At `14481fc58`, pinned Bazel matches 18,024 configured nodes, 68,931 edges,
4,027 actions, 80,160 generated and status memberships, and 305,807 source
memberships. The installed Cargo mapper joins its guarded providers at action
519 through a child occurrence and refuses the reversed pair. At `13560139a`,
the 130 literal FileWrite bodies, RepoMappingManifest, and selected Rustc
crate-root binding matched. Bazel reproduced Stage 0 from the 319-line parameter.

Installed O3 Cquery at `f774a54c3` completes in 1,053.33 s and proves 124 of
861 SourceTarget fields. Original work ends before the native filegroup turn.
Of 2,706 provider omissions, 965 are CrateInfo, 815 CcInfo, 811 DepInfo, and
115 BuildInfo. The DepInfo retry uses all 743,385 traversal visits and writes
76 rows. CcInfo gets no retry work with 6,737 of 14,425 definitions occupied.
BuildInfo has 102 terminal original-work, 12 ordinal-entry, and one
depset-ordinal refusal. The work split at `74a0371d3` gains nine CcInfo rows
and loses 104 other provider rows and 68 SourceTarget fields. The earlier
order is restored. A later CcInfo retry needs isolated occurrence and wire
work.

Fresh O3 Aquery at `07c7db8ad` completes in 1,453.41 s and commits five exact
publication roots. It reports 1,073 authored recipe omissions and eight C++
action-field omissions. Cargo build scripts account for all 126 sole mapped
depset omissions. Retained Aquery at `ff806c295` passes Archive backing before refusing Host
read admission. Direct, credited final-Arc reads and packed comparison
controls clear the operation at the observed headroom. At `74a0371d3`, trusted
Delete 2 clears mutation and capture before refusing `CompletionScratch` with
5,895 bytes free against 7,808. Seven O3 controls at `f774a54c3` verify exact
survivor reuse, the full quote for foreign bodies, and retirement of unused
name-construction credit. The retained replay at `f774a54c3` refuses earlier
at `ExpectedRequest` after 424.92 s. It has 12,219 bytes free against 14,326
for the second request reservation. Authorized Execute 1 returns 903 entries.
The O3 request control reuses the paid exact predecessor request at that
headroom and checks the one-byte-short fallback for independent requests and replay.
Whole typed coverage and the isolated REAPI fixed point remain open.

Fourteen focused O3 checks pass at `065fc2752`. The installed first-Archive
fixture publishes and replays a complete successor with 86,529 bytes free
after mount setup. Native phases pay for the buffers they use, and packed
encoding derives its quote from actual buffer capacities and body length.

At `8e5cd46e8`, 17 focused O3 checks and 75 Python workflow checks pass.
Packed comparison releases its decoder before encoding a replacement. The
strict Build join verifies the exact publication set from ordinary Aquery,
including validation, alias backing, and Runfiles constituents. At `1d913d300`
the strict join also checks the exact consumed producer set. Full installed
fit for that proof remains open.

At `c5a630e40`, finalization verifies with 93,696 bytes available and matches
the digest at compact-buffer headroom. The selected helper now binds its
running image before the first fork. Five O3 controls include the pinned
Query and Generate fixture with 903 entries in 13.67 s. O3 worker and
prepared Build controls detect renamed Cargo after retirement. The prepared
Build preserves the exact staged Action, Command, input root and output in
both lanes. Strict Stage 10 reports comparison evidence separately and
requires installed outer Slug executor custody for qualification. The O3
installed daemon authenticates its observer before publication and stays
traced across two queries and exact retirement. The O3 Repository image
also completes both pinned rules_rust handoffs for an exported-file Cquery,
authenticates a descendant thread, and refuses a foreign close before daemon
retirement. The Bootstrap runner now binds each client and the retiring
daemon to the stage image. A Bazel-built O3 smoke passes cold and cleared-output
warm REAPI builds, the Bootstrap profile check, and independent worker
retirement. The full O3 cold self-build at `f774a54c3` takes 3,925.61 s with
2,571 REAPI misses and zero direct-local actions. Its cleared-output replay
refuses initial Archive root verification after 221.45 s with 9,135 bytes free
against 22,436. Both executable observers close and scratch retires. The
installed O3 Archive fixture now verifies and publishes at 9,135 bytes free,
then replays the committed result. The full warm replay and independent
Stage 2 remain open.

The O3 archive action fixture proves a configured string mapper across
attribute and dependency A/B/A changes. C++ controls prove native package
specifications and preserve variable aliases across rows. With `f1f326561`
the pinned legacy ConfigInfo graph proves shared and independently frozen
cases in 35,812 and 52,721 work units.

The protected O3 self-query returned the exact Slug CLI label. Scoped configured
Rust comparisons passed on both CLI routes. In the [earlier two-stage
run][cold-history] at `9fa2e6c79` the executable and manifest matched while
four input roots differed. Whole action-field parity remains open.
[Configured query][configured-frontier] [Protected checks][installed-sweep]

The Stage 10 replay keeps the 8 GiB scratch guard and restores the original
output root on retirement. Verify cold identity before warm replay and reject
extra outputs. Preserve full CAS readback and rooted scope, frame and EOF
checks. Source staging batches at most 32 compatible paths. Carried roots
retain exact successor-scope authority. Frozen Archive and finalized Process
certificates reuse demanded bytes after fresh rooted frame checks.

Source-path lookahead, phase-sized selection, and borrowed certificate
comparison clear preparation under the 512 MiB retained bank. Frozen Args
replay meters carrier work across the batch and retains scratch only for
omitted slots. The O3 regression projects 209 independently published inputs
in order. After source validation, public Build admits one terminal window
with 300 s plus one second per planned action, a 1,200 s minimum and a 4,096-action
limit. Preparation has 2,400 s for the CLI and helper configurations. Failure
receipts carry the planned action count, completed prefix and phase.
NativeLink 1.7.1 active input leases guard worker hardlinks.
A cold O3 smoke verifies 256 KiB of executable inputs under a 128 KiB fast
tier and verifies CAS output and post-action eviction.

The opt-in static O3 worker renders both manifests, creates the physical
SymlinkTree, and reads virtual RunfilesTree metadata from bound inputs. The
client checks exact topology, mode and digest. Fresh and warm NativeLink
fixtures pass for runfiles, aliases and downstream FilesToRun consumers.
Ordinary runfiles publication, 18 worker and 26 transport controls also pass.

### Configured publication

Pinned Bazel 9.2 confirms implicit source visibility and the paired Starlark
location and Make expansion. The installed O3 query returns the exact
`@@//:vendored_protoc_inputs` label in 19.95 s. All 503 Build API, two parser and
24 configured integration checks pass. Earlier publication work preserves
exact File, HeaderInfo and depset backing and retains the separate producer
and frozen closure limits. [File and import evidence][file-cover-history]

### Retained Build and profiling

Finish correctness before comparing performance. The user accepts up to
10× Bazel time on each matched cold or retained lane. The ordinary installed
command keeps its 27 s work deadline.

[Retained Build profiles][retained-build-history] [Query profiles][critical-profile]

## Outcome and compatibility

Qualify sequential repository workspace and process APIs for
`//app/slug_cli_v2:slug` across fresh and retained requests. Keep the
production activation decision separate from protected measurements.
[Retirement][retirement] covers both
removed profiles and Disabled Execute refusal, including replay and mixed frontiers.

- **Exact, pinned Bazel 9.2.** Operation order, String/Path/Label arguments,
  environment removal and override, cwd and quiet, normal exit and Latin1
  streams, sequential file/read/template/execute effects including nonzero writes.
- **Slug-native.** Physical paths and structural identity, finite quotas,
  confined Linux Host reads and command-fresh nonhermetic process observations.
- **Unsupported/deferred.** Networking in Execute, async, unconstrained Host
  mutation, cross-command process replay, unadmitted node/link forms and
  non-Linux native source IO/upload. The [selected-source bridge][bridge]
  admits direct Label/Path text, read/template and Execute. Derived Source
  Path operations/listings, reserved string-read roundtrips, Legacy LocalTar
  and Source-to-Source external links remain unsupported.

## Semantic ownership and limits

Bzlmod owns immutable reservations, operations, full states, authenticated
records, epochs and realization equality. Loading evaluates originals and
owns Path text, Need/replay, options and print. Core owns the single actual
root, ordered mutation, child quiescence, complete snapshots, adoption and
release. No DICE transaction, Starlark evaluation or mutex spans child work.
Reserve the eventual absolute root and observation instance before evaluation.
Adopt the same root with unchanged embedded paths. A fresh empty process epoch
precedes any prepared or materialization reuse. Each new operation index
performs its actual operation, including a fresh process sample for Execute.
Only its exact completed record may replay in the command.
DICE retains immutable observations. Mutation authority stays with Core.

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
Keep 136 MiB XZ logical/codec bounds, 128 MiB compressed allowance, and
512 MiB/call and 1 GiB aggregate decoded limits. The [selected design][design]
owns all unchanged Source, archive, process, construction and backing limits,
exact/+1 boundaries, rooted IO and file split. Timeout, cancel, overflow and
setup failure kill and reap before disposal. Normal nonzero exits retain the
actual result and next tree, including modes, deletes and admitted literal links.

Root owns scheduling, evidence and integration. Keep Bzlmod execution types,
Loading context and effects, and Core native resources and progress within their
existing boundaries. See [pinned APIs][api], [Stage 5][stage5], [Stage 9][stage9]
and [DICE ownership][dice].

## Decision and acceptance gates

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

The installed daemon verifies the running image, bundled helper and optional
Execute admission in both startup and the command prelude. One server and
eight CLI O3 checks cover same-base profile refusal, legacy frames, generation
cleanup and workspace revalidation.

The Stage 10 action graph comparison and isolated REAPI fixed point follow
the configured correctness gate. See [bootstrap readiness][readiness].

## Evidence and history

The [pre-update manifest][current-history] retains detailed configured and
action comparisons, Build and REAPI receipts, Query and Aquery refusals and
profiling evidence at `eaf9123fd`.

The previous live packet preserves the original correctness receipts, resource
refusals and retention measurements. Both histories keep their original links
and ordering. [Recent history][previous-packet] [Prior physical refusal][physical-refusal]

- [Input custody, CPU profiles and staged Archive realization](https://github.com/ZeromatterOSS/slug/blob/b218b2cf2ba055d15e229300990a9a10e2061ea0/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L8-L147).
- [Configured publication, File cover and guarded closure](https://github.com/ZeromatterOSS/slug/blob/b218b2cf2ba055d15e229300990a9a10e2061ea0/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L149-L267).
- [Deadline profiles, label ownership and allocation trials](https://github.com/ZeromatterOSS/slug/blob/b218b2cf2ba055d15e229300990a9a10e2061ea0/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L268-L376).
- [Installed correctness and retained Build](https://github.com/ZeromatterOSS/slug/blob/b218b2cf2ba055d15e229300990a9a10e2061ea0/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L377-L423).
- [Repository lifecycle, quota receipts and earlier Git anchors](https://github.com/ZeromatterOSS/slug/blob/b218b2cf2ba055d15e229300990a9a10e2061ea0/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L424-L541).

[retirement]: wp1225-profile-retirement-acceptance-2026-11-08.json
[bridge]: wp1225-general-repository-workspace-design.md#selected-source-snapshot-bridge-accepted-inactive-component
[lease]: wp1225-general-repository-workspace-design.md#physical-root-spelling-and-repeated-attachment
[design]: wp1225-general-repository-workspace-design.md
[cold-stages]: wp1225-general-repository-workspace-design.md#cold-repository-realization-across-bounded-stages
[configured-frontier]: wp1225-pinned-configured-frontier.json
[file-cover-history]: https://github.com/ZeromatterOSS/slug/blob/e8c155698641b48c55d4fd8818a18d7c74c5e293/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L17-L80
[retained-build-history]: https://github.com/ZeromatterOSS/slug/blob/0e282de98d9dac5a3b2165f8f9a9d8619a92bf3d/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L325-L375
[critical-profile]: wp1225-current-critical-profile.json
[public-self-query]: wp1225-generated-route-diagnostic-2026-11-30.json
[api]: wp1225-repository-api-source-contract.md
[stage5]: 05-bzlmod-and-repository-graph.md
[stage9]: 09-v1-extraction-ledger.md
[dice]: ../../../../docs/developers/dice.md
[readiness]: bootstrap-readiness.md
[prequeue-current]: wp1225-retained-gate-after-upload-body-sha-2026-11-30.json
[installed-sweep]: wp1225-current-protected-correctness-2026-11-29.json
[installed-quota]: wp1225-installed-lease-quota-sweep-2026-11-29.json
[cold-build]: wp1225-current-cold-build-2026-11-29.json
[startup-query]: wp1225-query-startup-2026-11-29.json
[cold-history]: https://github.com/ZeromatterOSS/slug/blob/eaf9123fd146dad8dc0061277d7d7a2808f10172/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L86-L95
[current-history]: https://github.com/ZeromatterOSS/slug/blob/eaf9123fd146dad8dc0061277d7d7a2808f10172/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L7-L136
[previous-packet]: https://github.com/ZeromatterOSS/slug/blob/558cfcadfd75b0bcd85e55077ff2f974862f926d/thoughts/shared/plans/slug-v2-subplans/current-packet.md
[physical-refusal]: https://github.com/ZeromatterOSS/slug/blob/3d8818046dd389c997ceceba4caefbcf6bb685da/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L14-L19
