# General sequential repository workspace and process APIs

Packet: WP-7-425-m7a-general-repository-process

Status: INACTIVE_IMPLEMENTATION_IN_PROGRESS. General production remains Disabled.

## Next check

Measure **retained Cquery followed by Aquery on the same runtime** for
`//app/slug_cli_v2:slug`. Find the first missing provider or Rustc operand
under the ordinary limits before changing a producer or scheduling another
full build. This is a protected Linux x86-64 O3 diagnostic. Production
repository Execute stays Disabled.

1. Identify the candidate against `eb3923f79` (comparison image
   `225586d2…`). Inspect `git diff --cached`, `git diff` and untracked modules
   separately. At handoff, the index has a `PendingStdlibMembers` experiment
   and Loading compact-log changes absent from the files on disk. The working
   tree has the combined probe and new owner diagnostics. Preserve both.
   Record the actual source set, feature flags and executable digest.
2. Use the [combined probe](../../../../app/slug_core_v2/src/runtime/runfiles_manifest/aquery_cargo_build_script_qualification.rs)
   in the candidate. Select exactly one ignored test in the
   `slug_core_v2` library harness with `installed-cquery-diagnostic`.
   Use the reviewed absolute `SLUG_AQUERY_EDGE_FIXTURE` manifest with
   `production_edge_profile="installed_bootstrap"`,
   `require_aquery_terminal_proof=true` and `require_rustc_dirname_binding=true`.
   Check the harness with `--list --ignored` before the supervised invocation
   with `--ignored --exact` and `--nocapture`. The full selector is

   ```text
   runtime::dice::runfiles_manifest::aquery::qualification_tests::cargo_build_script_qualification::installed_bootstrap_retained_cquery_then_aquery
   ```

   On clean `eb3923f79` the combined probe is absent. Recover the candidate
   before attempting this check. Separate Cquery and Aquery tests cannot
   establish retention across commands.
3. Compare the ordinary provider prefix, Source cutoff and rollback credit,
   tag 26 pairs and DepInfo refusals. Inspect `SLUG_CARGO_MAPPED_OPERAND`
   for the Cargo callback, prerequisite membership, Rustc dirname binding,
   recipe work and refusals. The completion marker only counts commands.
   `SLUG_CQUERY_INHERITED_CRATE` counts CrateInfo omissions. Use the
   [typed graph records](../../../../tools/v2_oracle/typed_graph_capture.py)
   for whole-family omissions and the pinned paired graph for whole-command
   verdicts. Compare like profiles and retain the floors below.
4. For a missing observation, fix the receipt at its owner. For a visit or
   writer refusal, isolate the first exhausted budget and measure duplicate
   work before optimizing. Keep limits fixed. For an unequal value, add the
   smallest pinned Bazel 9.2 discriminator and correct its producer. If the
   combined result holds, close the next whole provider or action family
   through the ordinary receipt path. Record the delta and replace this check.

## Current result and next checks

| Evidence | Proved | Still open |
|---|---|---|
| Protected graph, `bb7ee5406` | 20,808 Query nodes and 50,334 edges, 18,041 configured nodes and 68,964 edges, 4,027 paired actions in four configurations | Field completeness and ordinary command substitution |
| Retained Cquery, `2b307907…` | 165 SourceTargets, 11 tag 26 pairs, exact prefix `cd342531…` and 2,692 provider omissions | Preserve the retained result while measuring new coverage. At the cache target 46/48 CcInfo, 24/25 CrateInfo and 7/10 DepInfo fields matched |
| Clean Cquery, distinct O3 candidates | `8eb8451e…` reached 171 SourceTargets and 12 tag 26 pairs. `2c1d069a…` preserved seven sections and the exact prefix, with 2,695 provider omissions, but only 167 SourceTargets | Preserve 171 and 12 together with the prefix. Account for 139 DepInfo occurrence refusals |
| Aquery, `eb3923f79` | All 126 Cargo commands, fixed maps and orders and eight C++ commands matched. All 947 Rustc actions rendered. Preserve 191 literal projections, 184/24/184 wrapper/link/output roles and the first 127 membership with 120/14/120 roles | Zero whole Rustc commands proved. The selected command matched 208/209 words, with a member-visit refusal at word 92. Track 1,073 recipe omissions and eight other fields separately. C++ executable File identity and a Rustc fixed map remain open |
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
