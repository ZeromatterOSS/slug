# Slug V2 Clean-Restart Implementation Plan

## Canonical Status

Build a Rust-native Bazel 9+ tool that wins on complete cold and incremental
commands, with Buck2 DICE as the single semantic graph. The first product
milestone is a Linux self-build. The [performance contract](slug-v2-subplans/08-ruleset-and-command-conformance.md#86-real-workspace-and-measured-performance-ratchet)
defines a win. The [compatibility policy](slug-v2-subplans/08-ruleset-and-command-conformance.md#versioned-compatibility)
keeps exact behavior pinned while making room for later Bazel versions.

## Start here

1. Run `python3 scripts/v2_plan_status.py` from the repository root. Match
   the packet below to the [next check](slug-v2-subplans/current-packet.md#next-check).
2. Implementers read their assignment, the failing case and the relevant
   section of that packet. Open the [owner reference](#stage-map)
   for each boundary the task crosses. Use the test and source names there
   to locate the producer. No stage-by-stage reading is required.
3. The root checks [delivery dependencies](slug-v2-subplans/bootstrap-readiness.md#delivery-order)
   when choosing the next result. This plan sets priority. Only the packet
   assigns work. Earlier "next" instructions in saved evidence have expired.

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
the existing guarded command loop. The compiler-template diagnostic is
already in main. Its measured tree `4e96da7bb` remains a separate control.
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
- Run original Starlark through general APIs. A ruleset, repository name,
  version, caller, hash or expected result cannot choose substitute semantics.
  Preserve genuine integrity, provenance and access checks. An adapter-dependent
  observation cannot close M7A or M8.
- DICE owns semantic build state. Do not hide semantic discovery inside
  synchronous Starlark-visible APIs.
- REAPI is the execution boundary. Use managed NativeLink for Linux
  bootstrap development and regression checks. Use an existing actiond VM for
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

Keep the ordinary graph owners and structural invalidation intact. Preserve
exact REAPI/CAS digests and all accepted exact fields. An explicitly deferred
inspection field cannot excuse a missing semantic input. A protected profile,
precomputed graph or hidden Cargo/Bazel executor cannot satisfy the production
[readiness matrix](slug-v2-subplans/bootstrap-readiness.md#readiness-matrix).

### After the fixed point

These are prerequisites for future packets. Dispatch none during R1.

| Milestone | First useful result | Required boundary |
|---|---|---|
| Cache release | [Stage 11](slug-v2-subplans/11-bazel-compatible-cache-library.md#implementation-slices) exercises the existing leaf from an independent Rust consumer. | Verify both directions with Bazel remote and disk caches before claiming interoperability. Bindings are separate. |
| M7B | Select one [public ruleset](slug-v2-subplans/08-ruleset-and-command-conformance.md#public-ruleset-checks) and trace a real missing Run, Test or BEP field to its producer. | Demonstrate a successful command and a genuine failure on the same fixture. Extend to mixed-language work only after the individual edges are proven. |
| Optional M7B experiment | Explain one recomputation against an independent edit log, then consider [watched requests](slug-v2-subplans/08-ruleset-and-command-conformance.md#85-slug-native-explain-and-watch-extensions). | Prove identical ordinary semantics, bounded retention, cancellation and no measurable disabled-path regression. |
| M9 | Pick one [configuration or path coordinate](slug-v2-subplans/03-bazel-identity-and-layout.md#when-a-path-claim-needs-more-evidence) or [ActionKey family](slug-v2-subplans/06-analysis-toolchains-and-actions.md#per-family-actionkey-feasibility-checkpoint). | Trace all bytes to real owners. Vary one input at a time and compare against the pinned oracle without changing runtime identity domains. |

## Stage Map

Look up the owner by the first observable that diverges. Stage numbers are
stable references. Several stages contribute to one milestone.

| When the issue is… | Open only this contract | First distinction |
|---|---|---|
| Oracle or fixture | [1 · Compliance](slug-v2-subplans/01-compliance-oracle-harness.md) | Pinned observation, asserted output or missing coverage |
| Runtime or request reuse | [2 · Runtime](slug-v2-subplans/02-rust-skeleton-and-runtime-substrate.md) and [DICE](../../../docs/developers/dice.md) | Stale dependency, wrong equality cutoff or leaked attempt |
| Labels, roots or identity | [3 · Identity](slug-v2-subplans/03-bazel-identity-and-layout.md) | Structural identity, display path or exact comparison bytes |
| Starlark or package loading | [4 · Loading](slug-v2-subplans/04-starlark-loading-and-build-packages.md) | Original evaluation, unobserved input or replay |
| Repository, extension or source | [5 · Bzlmod](slug-v2-subplans/05-bzlmod-and-repository-graph.md) | Typed request, authority, execution or publication |
| Configured provider or action | [6 · Analysis](slug-v2-subplans/06-analysis-toolchains-and-actions.md) | Producer missing a field or consumer unable to read it |
| Transfer, cache or execution | [7 · REAPI](slug-v2-subplans/07-reapi-native-execution.md) | Wrong digest, backend response or materialization |
| Command output or speed | [8 · Conformance](slug-v2-subplans/08-ruleset-and-command-conformance.md) | Semantic mismatch, missing projection or unmatched workload |
| Representation or extraction | [9 · Reuse](slug-v2-subplans/09-v1-extraction-ledger.md) and [donor leads](slug-v2-subplans/zabel-adoption-roadmap.md) | Existing owner, measured bottleneck or unsupported reuse |
| Self-hosting | [10 · Bootstrap](slug-v2-subplans/10-bazel-build-and-bootstrap.md) | Developer build, ordinary substitution or stage1/stage2 proof |
| Standalone cache | [11 · Cache](slug-v2-subplans/11-bazel-compatible-cache-library.md) | Shared protocol needed now or release work after M8 |

## Supporting contracts

Use the [authoring guide](slug-v2-plan-authoring-guide.md) for a new or
changed contract. For a historical review only, the [archive index](plan-history.md)
locates Stage 0, completed work, old limits and prior experiments by revision.
The machine-readable receipts retain their original paths for pinned checks.
Read a receipt only when a selected control needs its evidence.

Future branding consideration: Rubin (Red Rubin basil) remains a product
choice outside implementation milestones.
