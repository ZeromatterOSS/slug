# General sequential repository workspace and process APIs

Packet: WP-7-425-m7a-general-repository-process

Status: INACTIVE_IMPLEMENTATION_IN_PROGRESS. General production remains Disabled.

## Next check

Identify the first refused Source and tag 26 coordinates on clean main.
Keep compact coordinates and deferred sibling confirmation together, with
the ordinary limits. Count committed rows separately from preparation.
Fail the selector after printing the evidence if either comparison fails.

1. Use a clean export of main, Linux x86-64 O3, the pinned nightly and the
   reviewed absolute `SLUG_AQUERY_EDGE_FIXTURE` for `installed_bootstrap`.
   Check the ignored selector in the `slug_core_v2` library harness with
   `installed-cquery-diagnostic`. Run it once with `--ignored --exact`,
   `--nocapture` and one test thread.

   ```text
   runtime::dice::runfiles_manifest::aquery::qualification_tests::fixture::installed_bootstrap_clean_compile_data_pair_preparation
   ```

2. Read all three `SLUG_INSTALLED_CLEAN_*` records from the same evaluation.
   Require both comparisons to pass. Preserve at least 171 SourceTargets,
   12 tag 26 pairs, seven unchanged sections and the exact ordered provider
   prefix. Record the image digest, Source stop, visits and preparation counts.
3. Compare a change against the previous path on the same evaluation. Check
   each committed coordinate and digest before accepting any additional rows.
   Keep [provider totals](../../../../tools/v2_oracle/typed_graph_capture.py)
   separate from CrateInfo-only counts and expanded-work diagnostics.

## Current result and next checks

Clean `adc820b91` (O3 `97a95fad…`, 984 s) exited successfully despite a
failed comparison. Bitmap and compact Source stopped at 165 and 168 after
354 and 121 provider visits. Both exhausted 43,616 frozen work units.
The compact lane preserved the reference Source prefix. Legacy preparation
committed all seven pairs. Deferred preparation spent 36,872 of 36,874
visits and committed only eight of 23 prepared pairs. Seven sections, tag
24 and the seven-row prefix (`d8f5b8c2…`) matched. The 171/12 gate remains open.

A full 2,048-entry table with a missing DepInfo root cannot justify skipping
discovery. Schema, definition capacity and either derived File configuration
can refuse first. The sealed owner now reuses admitted shape during File
configuration checks. This preserves refusal order and the existing charges.
The overlay's broad root cutoff is excluded.

The retained Cquery → Aquery probe on `e10a8285a` plus the 72-file working
overlay (`54e748d1…`, O3 image `f0ec7824…`) passed in 2,622 s. All three
Source lanes stopped at 165 on legacy node 3,633, slot 2, before the native
retry. Frozen work was exhausted. Eleven tag 26 pairs preserved the reference
prefix (`5b2f8e26…` to `31571b98…`). All 139 DepInfo occurrence refusals
started with 2,048 entries and failed at a sealed root after 547,040 total
tail visits. Aquery confirmed Cargo callback 519, all 2,571 Build prerequisites
and the Rustc dirname binding. Cargo left nine bytes in the overlay's
ordinary work allowance. The receipt writer still had room.

| Evidence | Proved | Still open |
|---|---|---|
| Protected graph, `bb7ee5406` | 20,808 Query nodes and 50,334 edges, 18,041 configured nodes and 68,964 edges, 4,027 paired actions in four configurations | Field completeness and ordinary command substitution |
| Retained Cquery, `2b307907…` | 165 SourceTargets, 11 tag 26 pairs, exact prefix `cd342531…` and 2,692 provider omissions | Preserve the retained result while measuring new coverage. At the cache target 46/48 CcInfo, 24/25 CrateInfo and 7/10 DepInfo fields matched |
| Clean Cquery, distinct O3 candidates | `8eb8451e…` reached 171 SourceTargets and 12 tag 26 pairs. `2c1d069a…` preserved seven sections and the exact prefix, with 2,695 provider omissions, but only 167 SourceTargets | Preserve 171 and 12 together with the prefix. Account for 139 DepInfo occurrence refusals |
| Aquery, `eb3923f79` | All 126 Cargo commands, fixed maps and orders and eight C++ commands matched. All 947 Rustc actions rendered. Preserve 191 literal projections, 184/24/184 wrapper/link/output roles and the first 127 membership with 120/14/120 roles | Zero whole Rustc commands proved. Track 1,073 recipe omissions and eight other fields separately. C++ executable File identity and a Rustc fixed map remain open |
| Clean Aquery, `e10a8285a` + four-file tree `3fc2c57f7`, O3 image `97a95fad…` | Pinned Bazel 9.2 graph `085f9080…` paired 4,027 actions, 80,160 generated and 305,846 Source memberships. Cache Rustc 254 ↔ 274 matched 209/209 logical words (57 raw, 152 typed, `5bcd94cb…`). Word 92 used all 36 standard-library Files in one directory within 8,192 visits | Selected diagnostic only. The provider body, executed cache-target parameter bytes and whole Rustc family remain open |
| Installed O3, `7e4edac6e`, 39-file overlay `b4226769…` | NativeLink cold build 2,571 misses in 3,864.70 s, cleared-output replay 2,571 hits in 1,988.25 s, zero direct-local actions. Both produced `18d64474…/98650808`. The witness verified all Action blobs and the selected 46,015-byte parameter file | This single-stage result cannot qualify another revision, the separate 19,302-byte parameter projection, ordinary production execution or the stage1/stage2 fixed point |

[Full receipts, profile distinctions and rejected trials](https://github.com/ZeromatterOSS/slug/blob/eb3923f79385bd684ac8436e1e48449eec9395a8/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L7-L121)
remain available locally via `git show eb3923f79:thoughts/shared/plans/slug-v2-subplans/current-packet.md`.

Use one supervised scratch slot with the 8 GiB growth cap. Close every
[readiness row][readiness] except the fixed point through ordinary commands.
Review coverage independently before [Stage 10.3](10-bazel-build-and-bootstrap.md#103-slug-as-bazel-analysis-gate).
Only then run independent cold stages and separate warm replay under
[Stage 10.4](10-bazel-build-and-bootstrap.md#104-self-hosted-fixed-point).
After correctness, compare matched O3 lanes independently. Slug elapsed
time must be at most 10× Bazel time in each cold and retained lane.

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
[api]: wp1225-repository-api-source-contract.md
[stage5]: 05-bzlmod-and-repository-graph.md
[stage9]: 09-v1-extraction-ledger.md
[dice]: ../../../../docs/developers/dice.md
[readiness]: bootstrap-readiness.md
[current-history]: https://github.com/ZeromatterOSS/slug/blob/eaf9123fd146dad8dc0061277d7d7a2808f10172/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L7-L136
[previous-packet]: https://github.com/ZeromatterOSS/slug/blob/558cfcadfd75b0bcd85e55077ff2f974862f926d/thoughts/shared/plans/slug-v2-subplans/current-packet.md
[physical-refusal]: https://github.com/ZeromatterOSS/slug/blob/3d8818046dd389c997ceceba4caefbcf6bb685da/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L14-L19
