# Plan evidence archive index

## Authority

**Historical review only.** Use [Live Status](2026-06-26-slug-v2-clean-restart.md#live-status)
and the [current packet](slug-v2-subplans/current-packet.md#next-check) for
implementation. Archived scheduling, branch names, local paths and permissions
describe their original run. Acceptance remains scoped to its actual inputs.

## Consolidated snapshot

The [complete pre-pass plans](https://github.com/ZeromatterOSS/slug/tree/4797eb00cf098471f2690825b6cf4707ee71b863/thoughts/shared/plans/slug-v2-subplans)
are preserved together at `4797eb00cf098471f2690825b6cf4707ee71b863`.
Recover just the section needed, without switching branches. For example,
to check the Stage 0 acceptance record from the repository root, run

```sh
rev=4797eb00cf098471f2690825b6cf4707ee71b863
dir=thoughts/shared/plans/slug-v2-subplans
git ls-tree --name-only "$rev:$dir" | grep '\.md$'
git show "$rev:$dir/00-v1-archive-and-clean-root.md" | sed -n '196,210p'
```

| At that revision, under `slug-v2-subplans/` | Where to look |
|---|---|
| `00-v1-archive-and-clean-root.md` | M0 setup and remediation, archived in full. Current ref checks stay in [V1_ARCHIVE.md](../../../V1_ARCHIVE.md) and `scripts/v2_archive_status.sh`. |
| `01-` through `04-` | Original oracle inventory, runtime and daemon bring-up, identity and loading checkpoints. Search by fixture, test or key name. |
| `05-bzlmod-and-repository-graph.md` | Lines 139–1040 for protected profiles, observed sources, backend and runtime facts. Lines 1041–1751 for original slices, verification and accepted leaves. The three `05-bzlmod-checkpoint-evidence*.md` files pointed to the older ranges below. |
| `configured-cli-fixture.md` and `wp899-*.md` | Historical F1–F3, request-conflict R1–R4, the stopped callback/census work and seven WP899 diagnostic contracts. Independent of the newer repository gates with similar names. |
| `06-` through `11-`, `solib-construction-inventory.md` | Configured action family history, execution, command evidence, V1/Buck2 ledger, bootstrap and proposed release. Search the old Stage 9 ledger by crate or original path before repeating an extraction. |
| `bootstrap-readiness.md` | Lines 95–331 for historical Cargo and feature inventory, 332–612 for per-family claims and open proof boundaries. |
| `wp1225-general-repository-workspace-design.md` | Lines 12–695 for runtime projection and cold staging, 696–1348 for API, lease and replay, 1349–3083 for retention, observations and hashing, 3084–4090 for archive and body work, 4091–4362 for trusted I/O and runner checks. |
| `wp1225-repository-api-source-contract.md` and `zabel-adoption-roadmap.md` | Original gap analysis, source pins and donor checklist before reconciliation with the implementation. |
| `wp*.json`, `memory-*.json`, `solib-*.json` | Original machine receipts at stable paths. Some authenticate other files by path and hash. The October memory trial and 52 additional receipts are in historical commit `1e2dcffff4`. |

## Earlier compactions

Unless a section gives its own revision, the ranges below refer to
`c5e7414d7`, the September compaction baseline. Search the old document
by heading before reading a large range. For example, to find the original
Stage 6 sections, run

```sh
git show c5e7414d7:thoughts/shared/plans/slug-v2-subplans/06-analysis-toolchains-and-actions.md | rg -n '^#'
```

## December 2026 bootstrap checkpoints

The pre-review snapshot is main `7f1b090b255e1c4770a46c0b0184bacf8b67d935`.
The [review](slug-v2-subplans/bootstrap-review-2026-12-28.md) separates that
commit from the local template candidate and a new default-profile Bazel census.
To retrieve the old procedure locally, select the required range below.

```sh
dir=thoughts/shared/plans/slug-v2-subplans
git show 7f1b090b2:"$dir/current-packet.md" | sed -n '25,62p'
git show 7f1b090b2:"$dir/05-bzlmod-and-repository-graph.md" | sed -n '45,224p'
```

| File at the snapshot | Lines | Preserved subject |
|---|---|---|
| current-packet.md | 7–62 | Previous three-script check, ordered windows, sidecars and protected Cquery floor |
| current-packet.md | 63–343 | Original writer, hub, registry, language registrations, tool archives, glob and compiler witnesses |
| current-packet.md | 344–415 | Installed selectors, profile and policy digests, exact handoff and dispatch requirements |
| current-packet.md | 416–597 | Installed launch, paired arguments, providers, remaining omissions, rejected trials, retained Build and time gate |
| current-packet.md | 598–719 | Compatibility, limits, activation and earlier evidence anchors |
| 05-bzlmod-and-repository-graph.md | 45–224 | Original diagnostic permit boundaries through the compiler tool search |

## October 5 WP899 scheduling compaction

Completed WP899 chronology and source-launch instructions were removed from active
scheduling documents. This changes no acceptance, compatibility, ownership or
resource/source gate. Current local memory work and unwaived deferred requirements
remain in the manifest. Source attempts16/17 are spent; historical pending approval
or retry text is superseded by their terminal receipts.

The following ranges are pinned to immutable commit
`dfea1798826170fb4db0eb5cfda0574eb39b6538`:

| Path under thoughts/shared/plans | Archived lines | Topic |
|---|---|---|
| `slug-v2-subplans/current-packet.md` | 1–514 | Accepted local memory components, source observations and terminal chronology |
| `slug-v2-subplans/current-packet.md` | 515–727 | Full WP899 result, frozen APIs and natural owners; requirements inherited unwaived |
| `slug-v2-subplans/current-packet.md` | 728–1105 | Proof/source-service envelope, source parser/harness preservation and accounting extensions; requirements inherited unwaived |
| `2026-06-26-slug-v2-clean-restart.md` | 35–1121 | Current-packet chronology, earlier generated-input receipt and historical gate progression |
| `2026-06-26-slug-v2-clean-restart.md` | 1222–1234 | Closed legacy activation audit: sole replay accepted with 2,488 evaluated path callbacks at 220/220/219 cutoff, all immediate shard dependencies; no identity/invalidation causality, necessity, cost or avoidability proof. Aggregate chain closed; historical launch/successor wording is not current authorization |

Use exact commit/path retrieval for historical evidence, never as active launch
instructions. Use the manifest at the pinned revision for the original local-memory receipts.
The [global17 terminal](slug-v2-subplans/wp899-lexer-growth-source-terminal-2026-10-05.json)
retains the latest result; actual source fit remains unproved.

## Immutable source locations

| Path under thoughts/shared/plans | Baseline lines | Evidence |
|---|---|---|
| `2026-06-26-slug-v2-clean-restart.md` | 15–822 | Milestone evidence and September 10 current/prerequisite history |
| `2026-06-26-slug-v2-clean-restart.md` | 822–6640 | Accepted architecture and chronological M1–M7 checkpoints |
| `2026-06-26-slug-v2-clean-restart.md` | 6640–7080 | Direction resets, stage/milestone map and retained integration gates |
| `2026-06-26-slug-v2-clean-restart.md` | 7081–8106 | Historical query packet designs |
| `slug-v2-subplans/05-bzlmod-and-repository-graph.md` | 58–899 | Original M1 Bzlmod integration chain |
| `slug-v2-subplans/05-bzlmod-and-repository-graph.md` | 1160–4960 | Repository/canonical route, Host and built-in source ownership |
| `slug-v2-subplans/05-bzlmod-and-repository-graph.md` | 4961–5092 | Imported genrule and nodep pruning |
| `slug-v2-subplans/05-bzlmod-and-repository-graph.md` | 5093–5365 | Archive mode and verified local-file capture |
| `slug-v2-subplans/05-bzlmod-and-repository-graph.md` | 5366–5670 | Authentic metadata/payload demand and sentinel attempts |
| `slug-v2-subplans/05-bzlmod-and-repository-graph.md` | 5670–5975 | Typed registration diagnostics and observer design |
| `slug-v2-subplans/05-bzlmod-checkpoint-evidence.md` | 1–884 | Early module/discovery/MVS checkpoints |
| `slug-v2-subplans/05-bzlmod-checkpoint-evidence-2.md` | 1–1354 | Repository source/materialization design checkpoints |
| `slug-v2-subplans/05-bzlmod-checkpoint-evidence-3.md` | 1–19280 | Repository/extension/source observation chronology |
| `slug-v2-subplans/05-bzlmod-checkpoint-evidence-3.md` | 19281–19454 | Observer receipt and source diagnostic implementation |
| `slug-v2-subplans/05-bzlmod-checkpoint-evidence-3.md` | 19455–19714 | Run registry and daemon launch/bind corrections |
| `slug-v2-subplans/05-bzlmod-checkpoint-evidence-3.md` | 19715–19788 | Test-selector/Cargo launcher correction and registry acceptance |
| `slug-v2-subplans/05-bzlmod-checkpoint-evidence-3.md` | 19789–19819 | Former authentic fixture policy decision stop |
| `slug-v2-subplans/06-analysis-toolchains-and-actions.md` | 664–23284 | Accepted configured analysis, providers, transitions, actions and loading handoffs |
| `slug-v2-subplans/06-analysis-toolchains-and-actions.md` | 23285–23421 | Execution-group runtime source matrix |
| `slug-v2-subplans/06-analysis-toolchains-and-actions.md` | 23422–23632 | Selected-toolchain request identity contract |
| `slug-v2-subplans/06-analysis-toolchains-and-actions.md` | 23633–23694 | Cross-owner conflict discovery |
| `slug-v2-subplans/06-analysis-toolchains-and-actions.md` | 23695–23876 | Validated requested-root closure and sharing contract |
| `slug-v2-subplans/06-analysis-toolchains-and-actions.md` | 23877–23981 | Combined R2 stop, candidate and baseline attribution |
| `slug-v2-subplans/08-ruleset-and-command-conformance.md` | 364–4826 | Query/cquery/aquery and ruleset acceptance chronology; finer index in Stage 8 at `4797eb00c` |
| `slug-v2-subplans/10-bazel-build-and-bootstrap.md` | 76–2542 | Developer graph, fixture migration, BuildBuddy cache/RBE and no-CI evidence; finer index in Stage 10 at `4797eb00c` |
| `slug-v2-subplans/10-bazel-build-and-bootstrap.md` | 2543–2644 | Original bootstrap and superseded comparison contract |

## Accepted boundaries retained by the compact status

M0 acceptance is `9897e940`. M1's full accepted producer inventory and its exit
audit are recorded in the archived canonical Live Status; do not infer that
compaction drops those accepted source/observed package/loading/query/build
frontiers. M2/M4 retain the shared configured graph; M3's 16 default functions
include `attr()` evidence at `4ea8f6c7`, retained descriptors at `83fe6037` and
activation at `ed38f82a`. M5/M6 retain only the stated FileWrite handoff.
For the finer Stage 8 and 10 indexes, use the [consolidated snapshot](#consolidated-snapshot).

## Output-conflict candidate and acceptance

The original review branch `review/output-conflict-r2` at `27e9e9c0c` is
unavailable in this checkout. Its recorded patch digest was
`90c725e40a7aa46f5f0e81112bfe5f91a429679d9bd3824ae7dda9417725d94e`.
Use the [bounded acceptance record](https://github.com/ZeromatterOSS/slug/blob/8b3294404057cfbf4afd280f17e9808833a66eea/thoughts/shared/plans/slug-v2-subplans/configured-cli-fixture.md#L122-L125)
for the corrected stack through `71d9ce4bf`. Those R1–R4 labels apply to
request conflicts and sharing. The [configured fixture](slug-v2-subplans/configured-cli-fixture.md#acceptance-dependencies)
tracks the separate open F3 proof.

## October 15 WP1222 scoped builtin Apple/version acceptance

[WP1222 acceptance](slug-v2-subplans/wp1222-general-builtin-apple-exports-acceptance-2026-10-15.json)
records the original six-file Apple export/version family and its generic guarded
publication/source/mapping prerequisites. The prepared diagnostic Rust cquery
completed with equivalent output (67.425s, 340,924 KiB); both FULL checks and
actual 74-file preservation pass. Exact owned source/document atomic integration
is pending. Repository/resource/build-info adapters, authentic Rust/M7A/M8,
action/REAPI, Stage10 and whole-goal memory fit remain open; this scope does not
select successor implementation.

## October 18 WP1223 general resource callbacks

[Scoped acceptance](slug-v2-subplans/wp1223-general-resource-set-acceptance-2026-10-18.json) records actual original resource callback
registration/numeric evaluation and remote no-use. Both focused views, broader
guards, default CLI provenance and all three actual NativeLink integrity cases pass.
The predecessor was integrated in 0433a9a6842f. Repository/build-info replacement,
authentic Rust, full closure and Stage 10 remain open. Failed fixture attempts
are preserved separately; this record predicts no future integration commit.

## October 18 WP1224 original build-info callbacks

[Scoped acceptance](slug-v2-subplans/wp1224-general-build-info-transform-acceptance-2026-10-18.json) records original callback publication and
one-shot native Source rendering, replacing the build-info recipe family. Both
focused views, broader guards and default CLI provenance pass. Failed attempts
remain preserved; prior NativeLink results are historical. Repository-process
profiles are the next blocker; authentic Rust, full closure and Stage 10 remain
open. This preintegration record predicts no future commit result.
