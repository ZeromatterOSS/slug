# Slug V2 Clean-Restart Implementation Plan

## Canonical Status

Build a Rust-native Bazel 9+ tool that wins on complete cold and incremental
commands, with Buck2 DICE as the single semantic graph. The first product
milestone is a Linux self-build. The [performance contract](slug-v2-subplans/08-ruleset-and-command-conformance.md#86-real-workspace-and-measured-performance-ratchet)
defines a win. The [compatibility policy](slug-v2-subplans/08-ruleset-and-command-conformance.md#versioned-compatibility)
keeps exact behavior pinned while making room for later Bazel versions.

This plan owns priority and acceptance. Start with the [current packet](slug-v2-subplans/current-packet.md#next-check).
It is the only active contract. The [delivery order](slug-v2-subplans/bootstrap-readiness.md#delivery-order)
explains what unlocks the next one. Stage plans supply owner decisions,
the [authoring guide](slug-v2-plan-authoring-guide.md) supplies readiness
criteria and [history](plan-history.md) preserves the evidence.

## Live Status

| Milestone | Status | Accepted boundary / remaining gate |
|---|---|---|
| M0: archive and baseline | accepted | V1 archive refs and clean-root baseline in `9897e940`; keep archive identities |
| M1: one semantic spine | accepted | shared daemon DICE, immutable requests/observations/source certificates, atomic publication, overlapping isolation and warm reuse; historical acceptance inventory in plan-history |
| M2: analysis graph | accepted, Slug-native identity | recursive configured graph; exact configuration/output bytes remain M9 |
| M3: query | accepted | 16 default functions and admitted text formats, including `attr()` through `ed38f82a`; Sky Query/non-text breadth deferred |
| M4: cquery | accepted | shared configured graph, structural/null identity, admitted topology/formats, error and daemon lifecycle behavior |
| M5: aquery | accepted, bounded FileWrite | owner-complete configured graph and admitted literal/deps output; per-family ActionKey fields have independent exact/Slug-native/deferred classifications |
| M6: execution/caching | accepted, bounded FileWrite | sole resolved semantic input, canonical REAPI SHA-256, selected platform and daemon restoration; zero direct-local actions |
| M7A: bootstrap-critical breadth | partial; current milestone | complete the [production closure](./slug-v2-subplans/bootstrap-readiness.md#readiness-matrix), including provider and action fields, repository replay and ordinary execution |
| M8: bootstrap | blocked on M7A | Bazel developer graph and BuildBuddy cache/RBE gates accepted; CI not admitted; Stage 10.3/10.4 self-hosting remains unproved |
| Cache library release | deferred until M8 | Stage 11 standalone Rust consumer, remote AC/CAS and Bazel disk-cache interoperability; bootstrap establishes the shared core |
| M7B: remaining breadth | deferred until M8; mixed-language repository follows cache library release | run/test/BEP, unrelated rulesets, extra formats and product extensions not demanded by bootstrap |
| M9: exact identity/inspection bytes | deferred until functional bootstrap | retain four-domain evidence `f00e99db`; exact configuration/output bytes and unadmitted exact ActionKey projections |

Current platform priority is Linux bootstrap. Windows-specific functionality
may remain minimal stubs or explicit unsupported boundaries until a suitable
platform is available for effective testing; do not expand Windows execution
or compatibility work merely to close a Linux bootstrap packet.

### Current packet

Packet: WP-7-425-m7a-general-repository-process

The [December review](slug-v2-subplans/bootstrap-review-2026-12-28.md)
confirmed that a protected NativeLink replay and a sequence of test-only
repository checks have not yielded an ordinary self-build. General production
remains Disabled. [Next check](slug-v2-subplans/current-packet.md#next-check)
uses a small configured target to return authenticated extension results to
the existing guarded command loop. Keep the compiler-script candidate separate.
The [Stage 5 resource decision](slug-v2-subplans/05-bzlmod-and-repository-graph.md#ordinary-command-checkpoint)
must precede a cold full-graph attempt. No milestone changed in this review.

### Bootstrap command queue

| Gate | Required result for the CLI target |
|---|---|
| M7A | Close the bootstrap-critical rows in the readiness matrix through ordinary commands. Keep graph topology, required field coverage, cold execution and cleared-output replay as separate results. |
| M8, Stage 10.3 | Compare the complete required graph and action fields against pinned Bazel 9.2 on the same inputs. |
| M8, Stage 10.4 | Launch stage2 with the verified stage1 executable. Prove independent cold misses, the graph and output fixed point, and separate warm replay. |

Track [ordinary command substitution](./slug-v2-subplans/10-bazel-build-and-bootstrap.md#ordinary-command-substitution)
separately before claiming a drop-in replacement for this build. The
protected profile alone cannot establish that claim.

Source preparation belongs to the capability it serves. Milestone priority
remains M7A, M8, cache-library release, M7B, then M9.

## Non-Negotiables

- Bazel 9+ is the product target. Bazel 9.2.0 is the active oracle. Require
  a separate delta review for another release. Exclude pre-9 behavior,
  WORKSPACE and legacy toolchain resolution.
- Bazel source and Bazel tests are the compliance oracle. A parity claim needs
  a local Bazel source citation or an oracle fixture result.
- Slug-native behavior includes Rust Host observations, valid-Unicode strings
  and regex, and structural configuration, path and action identity. Exact
  HotSpot, Java UTF-16 and `Pattern` edge behavior remain outside that scope.
  A Bazel ActionKey requires the family's verified, ordered fingerprint inputs.
  Preserve exact content, repository, lockfile and REAPI digests. The remote
  action cache uses the REAPI Action digest. JVM restrictions on Slug
  semantics do not restrict user-declared actions that execute Java.
- DICE owns semantic build state. Do not hide semantic discovery inside
  synchronous Starlark-visible APIs.
- REAPI is the execution boundary. Use managed NativeLink for the working
  Linux bootstrap and regression checks. Use an existing actiond VM for
  [local conformance](../../../tools/v2_oracle/README.md#local-reapi-smoke)
  where available. BuildBuddy is the hosted developer backend. CI remains
  outside scope. Never silently substitute a backend or run a build action
  directly on the host.
- Bazel invocations may use ordinary RC discovery and consume the user's
  `~/.bazelrc` for BuildBuddy authentication. Agents and inspection tools must
  never read or copy its contents, and credentials or derived secret material
  must never enter this checkout, logs intended for commit, or Git history.
- Slug-local sandbox implementation is deferred until after analysis, admitted
  `aquery` semantics, remote execution, and cache correctness. Backend isolation supplied
  by BuildBuddy or actiond does not count as a Slug sandbox implementation.
- Progress is demonstrated by a vertical Bazel-shaped build, not by independent
  identity, parser, DICE-shaped, action, or REAPI data models. A wrapper trait
  or stable-serialization helper is scaffolding until the owner fixture drives
  it through the real runtime boundary.
- V2 output layout targets Bazel-shaped paths. Any deliberate Slug-specific
  divergence must be explicitly documented as an extension, not assumed.
- V1 plans and code are evidence and extraction sources, not the V2 source of
  truth.
- New packets and replans follow
  [slug-v2-plan-authoring-guide.md](./slug-v2-plan-authoring-guide.md): name
  learned facts, decisions and non-decisions, exact/Slug-native/deferred
  classification, natural producer ownership, request/revision behavior,
  memory lifetime, upstream tests, fallback deletion, scope, and stops.

## Current Milestone Overlay

Stages are ownership boundaries, not execution order. Preserve
**M7A → M8 → cache library release → M7B → M9**. Linux self-hosting is the first
product milestone. Establish the graph-independent cache core within demanded
M7A execution work; standalone packaging, direct Bazel disk-cache compatibility,
C/Python bindings and mixed-language breadth are post-bootstrap work.
After bootstrap, [opt-in experiments](slug-v2-subplans/08-ruleset-and-command-conformance.md#85-slug-native-explain-and-watch-extensions)
may reuse accepted observations without changing the default Bazel path.
Exact Bazel ActionKeys do not gate functional action admission or self-hosting.
Preserve accepted exact fields, complete semantic identity/invalidation and
exact REAPI/CAS digests; classify each unadmitted inspection field explicitly.
The finite bootstrap readiness matrix owns the
capability-to-target/evidence mapping. Stage 10 comparison uses ordinary graph
owners; no bootstrap-only path, precomputed runtime graph or hidden Cargo/Bazel
executor is admitted.

## Stage Map

| Stage | Owner Plan | Parallelism | Checkpoint |
|-------|------------|-------------|------------|
| 0 | [00-v1-archive-and-clean-root.md](./slug-v2-subplans/00-v1-archive-and-clean-root.md) | Serial | V1 is tagged/branched, V2 root docs and metadata are active, archive policy is clear. |
| 1 | [01-compliance-oracle-harness.md](./slug-v2-subplans/01-compliance-oracle-harness.md) | Parallel | A fixture runner compares Java Bazel and Slug V2 for exit status, outputs, events, and selected diagnostics. |
| 2 | [02-rust-skeleton-and-runtime-substrate.md](./slug-v2-subplans/02-rust-skeleton-and-runtime-substrate.md) | Parallel | Minimal Rust CLI/server skeleton uses actual Buck2 runtime crates without exposing Buck semantics. |
| 3 | [03-bazel-identity-and-layout.md](./slug-v2-subplans/03-bazel-identity-and-layout.md) | Parallel after Stage 2 starts | Labels, repositories, packages, target ids, execroot, and output paths are Bazel-shaped. |
| 4 | [04-starlark-loading-and-build-packages.md](./slug-v2-subplans/04-starlark-loading-and-build-packages.md) | Parallel after Stage 3 basics | `BUILD.bazel` and `.bzl` loading work for small packages with Bazel globals. |
| 5 | [05-bzlmod-and-repository-graph.md](./slug-v2-subplans/05-bzlmod-and-repository-graph.md) | Parallel after Stage 3 basics | Starlark-evaluated `MODULE.bazel`, registry, repo mapping, extensions, repo specs, and lockfile policy are DICE-owned. |
| 6 | [06-analysis-toolchains-and-actions.md](./slug-v2-subplans/06-analysis-toolchains-and-actions.md) | Parallel after Stages 4/5 | Configured-target analysis, toolchains, providers, depsets, and action declarations pass focused oracle fixtures. |
| 7 | [07-reapi-native-execution.md](./slug-v2-subplans/07-reapi-native-execution.md) | Parallel with synthetic actions, then after Stage 6 | Shell and ruleset actions execute through REAPI with upload, AC, materialization, and zero direct-local proof. |
| 8 | [08-ruleset-and-command-conformance.md](./slug-v2-subplans/08-ruleset-and-command-conformance.md) | Query after loading/analysis; execution commands after admitted aquery semantics | `query`, `cquery`, and classified `aquery` comparisons pass before the corresponding ruleset, run, test, and BEP breadth. |
| 9 | [09-v1-extraction-ledger.md](./slug-v2-subplans/09-v1-extraction-ledger.md) | Continuous | Every V1 or Buck2-derived extraction has an owner, oracle proof, and cleanup decision. |
| 10 | [10-bazel-build-and-bootstrap.md](./slug-v2-subplans/10-bazel-build-and-bootstrap.md) | Bazel developer graph may start now; self-hosting follows classified aquery comparison and execution | Bazel 9 builds/tests Slug through BuildBuddy, then Slug reaches a stage1/stage2 self-build fixed point. |
| 11 | [11-bazel-compatible-cache-library.md](./slug-v2-subplans/11-bazel-compatible-cache-library.md) | Core boundary with M7A execution; standalone release after M8 | Slug consumes a graph-independent cache core; external Rust applications share remote and Bazel disk caches. |

## Supporting contracts

- [DICE ownership](../../../docs/developers/dice.md) owns runtime invariants.
- [Stage 9](./slug-v2-subplans/09-v1-extraction-ledger.md) owns retained reuse
  decisions; V1 is archival reference only.
- [Adoption roadmap](./slug-v2-subplans/zabel-adoption-roadmap.md) records
  measured Zabel, Blaze and Buck2 leads. Only the admitted oracle establishes compatibility.
- [Plan history](./plan-history.md) preserves original acceptance inventories,
  source audits, and rejected experiments at immutable Git revisions.

Future branding consideration: Rubin (Red Rubin basil) remains a product
choice outside implementation milestones.
