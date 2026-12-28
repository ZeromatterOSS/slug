# Bootstrap readiness: M7A to M8

## Authority and finite production boundary

Canonical Live Status and `current-packet.md` select work. This document maps
capabilities to the finite bootstrap root `//app/slug_cli_v2:slug` and its runtime
files; it supplies no runtime manifest, generated graph or execution bypass.

Use the current Stage 10 production inventory, Cargo/Bazel lock and feature
reconciliation. The original inventory had 33 local packages; WP910 reconciled
36 local / 316 external Cargo packages and compiled the CLI with Bazel. These
are dated evidence, not a fresh audit of the dirty checkout. Generated inputs
include LALRPOP, the cache leaf's pinned REAPI/Google protocol inputs and
compiler/build-script configuration. The
43-test developer manifest proves the Bazel development lane; Slug `test` is
not a prerequisite for self-hosting.

`AGENTS.md` bans ruleset-specific semantic adapters. Existing source-pinned Args,
Cargo runfiles, toolchain helper and repository profiles are replacement-required
implementation gaps. Their historical results may supply regression vectors;
they do not establish general compatibility or close M7A/M8. Replace them with
actual rule evaluation through shared APIs, including user-defined caller proof.

## Readiness matrix

Bounded acceptance applies only to the stated behavior. Every required family
needs its real production consumers; prove absence from the selected closure
before omitting a family. Detailed subsystem invariants belong to their owners.

| Obligation | Current evidence / gap | Owner and exit proof |
|---|---|---|
| Bazel production root | WP910 builds the CLI; WP911/930/931 record generated cfg, arguments and env subsets | Stage 10: reconcile live source/features/generated inputs; historical snapshots do not prove current freshness |
| Authentic source closure | Verbatim builtins, local registry, verified archive capture and request-scoped distdir slices exist; complete portable configured closure is open | Stages 4/5: real MODULE/extension/repository evaluation and reproducible source preparation |
| General repository APIs | Current archive profiles and caller-authenticated effect gates require replacement | Stages 4/5/Core: normal API execution for upstream and user-defined repository rules; same semantics across caller names/locations |
| Rules/providers/transitions/toolchains | Bounded configured graph and artifact/output-group ownership exist; authentic Rust configured command remains open | Stages 4/6: ordinary source-derived providers, target/exec transitions and toolchain resolution; remove special helper dispatch |
| Generic retained callables and Args | Historical finite recipes cover selected Rust/Cargo callbacks, not acceptable general compatibility | Stages 4/6: execute actual supported Starlark callbacks with retained captures/dependencies; exact argv/paramfile bytes and unrelated caller tests |
| Execution groups | Bounded combined R2 acceptance at `71d9ce4bf` | Stages 4/6: retain group selection, property precedence, ordering and source-derived target/exec ownership |
| Computed defaults and configurable alias | Bounded acceptance at `71d9ce4bf` | Stages 4/6: invocation/explicit bypass, lexical context, selected branch, A/B/A and target/exec evidence |
| Requested-root conflict freedom | `ValidatedActionClosure` and joint R2 acceptance at `71d9ce4bf` | Stage 6/Core: reject A+B conflicts before execution/publication, preserve positive sharing and complete semantic/query owners |
| FileWrite | Bounded query/REAPI plus executable/external-owner extensions WP919/920 | Stages 6/8/7: exact content, platform and CAS bytes; broader requests require source-owner evidence |
| Spawn | Common declarations and bounded source/generated File/Directory execution exist; authentic compiler/linker/proc-macro/build-script execution is open | Stages 6/8/7: source-derived tool/env/argv/input/output semantics, structural invalidation and same-owner REAPI handoff |
| Args/paramfiles | Vector ownership and forced virtual paramfile input bytes exist; generic callbacks and full family coverage remain open | Stages 6/8/7: encoding/order, producer ownership, input-tree placement and actual uploaded bytes |
| Symlink/runfiles/Solib | WP47–52 bounded support execution/backing; WP913–915 query slices; two Solib declarations observed | Stages 6/8/7: each demanded family has query, execution, durable backing and output type/mode/link proof |
| Source/generated/tree transfer | WP31–46 bounded input staging and output publication, including retained-daemon Build | Stages 6/7: verified content/topology/digests, generated consumers/reupload, corruption/failure and validated-root-only publication |
| Action comparison | Selected FileWrite, Spawn, Symlink and support text projections exist; production graph comparison open | Stages 6/8/10: typed argv/env/paramfile path correspondence and explicit per-family ActionKey classification |
| Shared cache core | FileWrite leaf exists; wider production coverage open | Stages 7/11: graph-independent CAS/AC used by demanded artifacts; standalone release remains post-M8 |
| Production REAPI/cache | WP46 small public CLI/daemon mixed-action cold/warm/A/B/A proof exists | Stage 7: authentic compiler/toolchain closure, complete action/output accounting and zero direct-local build actions |
| Stage0/1/2 fixed point | Open | Stage 10: stage1 launches stage2, independent miss execution, separate warm replay, graph and output-manifest equality |

## Composition and remaining demand

The next visible results are configured Rust analysis, required action-family
comparison and a small authentic Rust REAPI build, then Slug's complete closure
and Stage 10 fixed point. Implement one reusable API family with its producer,
query projection and execution consumer together. Source files, metadata rows
and probe allowlists are preparation details within that capability packet.

Preserve these distinctions when selecting work:

- Rustc and Cargo use virtual Args paramfiles. `aquery --include_param_files`
  describes a different artifact-backed path and does not prove virtual CAS bytes.
- Runfiles support needs real source/generated backing after CLI exit, FilesToRun
  tool inputs and verified regular-file aliases. Cargo `_runfiles_map` must run
  as an actual callable; its old structural recipe cannot close the callback gap.
- [Solib demand](solib-demand.json) and the
  [construction inventory](solib-construction-inventory.md) record two allocator
  library declarations in target/exec configurations. Construction is not REAPI
  execution, full `cc_library`, or downstream-use proof.
- C++ feature/Variables/header/compile/link primitives have bounded source and
  construction evidence. Reconcile actual consumers before activating discovery,
  execution or additional platform breadth. Saved WP905 gave all four
  TranslateBuildInfo outputs zero consumers; declared header support is not
  evidence that the default CLI requires header execution. Rules-specific
  build-info/callback selectors also require general API replacement.
- Pure action construction, memory-copy fixtures and input acquisition do not
  establish a successful configured command, root build or whole-workload fit.

## Family admission and completion procedure

1. Name the production target/command that demands a capability. Reuse pinned
   Bazel 9.2 evidence and obtain a new observation only for a concrete gap.
2. Implement general API semantics through natural owners. Keep source integrity
   and Bazel-defined access policy; remove caller/label/hash/callsite or fixed
   effect-sequence selectors. Prove the API with both real upstream rules and an
   independently authored or relocated equivalent caller, including invalidation.
3. Classify semantics, query fields and REAPI separately. Exact ActionKeys do not
   gate functional bootstrap; preserve accepted exact fields, structural identity
   and exact CAS/protobuf derivation. Use Stage 6's
   [ActionKey checkpoint](06-analysis-toolchains-and-actions.md#per-family-actionkey-feasibility-checkpoint)
   for additional projections under M9.
4. Close only the evidenced requested-consumer boundary. Incomplete commands and
   prerequisites leave it open. Use equivalent completed public commands for the
   AGENTS memory ratio; distinguish operational safety stops from performance.
5. All required rows except the fixed point close M7A, including adapter removal
   from the bootstrap path. Stage 10.3 full comparison and 10.4 fixed point close
   M8. Unrelated rulesets, `run`/`test`/BEP breadth and extra formats remain M7B.

## Evidence and implementation limits

Stages 4/5 own evaluation and repository inputs; Stage 6 owns configured actions
and conflicts; Stage 7 owns execution/CAS; Stage 8 owns command projections;
Stage 10 owns graph comparison and fixed-point proof. The
[portable fixture policy](configured-cli-fixture.md) owns authentic test inputs.
No hidden Cargo/Bazel executor, authored provider envelope or precomputed graph.

Useful current receipts: [Bazel CLI build](wp910-current-cli-root-build-2026-10-06.json),
[compiler arguments](wp930-effective-compiler-arguments-2026-10-06.json),
[generated env](wp931-generated-compiler-env-files-2026-10-06.json), and
[78-label public toolchain query](wp1205-external-package-query-2026-10-12.json).
The query's 0.353x memory ratio is command-specific, not configured-build proof.

## Historical evidence

Completed inventory reconciliation, packet chronology and detailed bounded
results remain at commit `ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea` in this same
path: lines 29–265 inventory, 266–308 original readiness table, 309–539 action
family/source observations, 540–594 admission procedure. Retrieve with `git show
<commit>:thoughts/shared/plans/slug-v2-subplans/bootstrap-readiness.md`.
Older history remains indexed in `../plan-history.md`. Historical profiles and
launch/cap instructions cannot override current architecture or scheduling.
