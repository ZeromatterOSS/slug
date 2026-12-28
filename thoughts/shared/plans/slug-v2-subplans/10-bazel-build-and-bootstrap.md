# Stage 10: Bazel Build and Bootstrap

## Goal

Make Bazel 9 a fast, supported way to build and test Slug through BuildBuddy,
then use the resulting binary to build Slug again until the analysis/action
graph and declared outputs reach a self-hosted fixed point.

## Ordering

This stage has two tracks with different gates:

1. The Bazel developer graph is accepted and may continue to accelerate Rust
   builds/tests and supply a first-party query/aquery corpus.
2. Stage 10.3 analysis and Stage 10.4 self-hosting begin immediately after M7A
   accepts the bootstrap action closure: its repository sources,
   rules_rust/provider/toolchain semantics, action kinds and input trees,
   normalized aquery, and Stage 7 REAPI execution/materialization.

The bounded M2, M5, and M6 slices are accepted prerequisites but do not alone
cover the bootstrap action set. Conversely, M8 does not wait for M7B run/test/
BEP, unrelated public-ruleset, or command-format breadth. M9 exact Bazel
configuration/output identity and unadmitted exact ActionKey bytes are not
bootstrap prerequisites. Per-family compatibility classification and the typed
comparison contract below are mandatory. [Bootstrap readiness](./bootstrap-readiness.md) ties
these prerequisites to the finite production inventory and records open gates.

A Bazel-built `slug` binary is not self-hosting evidence. A passing self-build
is not enough unless the stage1/stage2 action graphs and declared output
manifests reach the fixed point below.

The first product milestone is Linux self-hosting through the ordinary REAPI
boundary, with pinned platform/toolchain inputs and the selected local actiond
or hosted executor. Stage 7 establishes the reusable cache core while implementing
bootstrap execution. Standalone library packaging, direct Bazel disk-cache
interoperability, language bindings and mixed-language repository breadth are
post-bootstrap work under [Stage 11](./11-bazel-compatible-cache-library.md)
and Stage 8. Reconcile extracted crate/proto dependencies in the production
inventory before the fixed-point gate.

## Source and Version Policy

- Pin the bootstrap oracle/tool to Bazel 9.2.0 at
  `8220c6198837d5c13d53fea211cf3282aa12408a` and retain the root
  `.bazelversion` pin `9.2.0`.
- Use bzlmod and `rules_rust` 0.73.0 from the BCR archive with integrity
  `sha256-LQyLlnthnVcXvoIQ9SokxapiTjIpo43EBxcS2x3VIvI=`. Its registry
  presubmit includes Bazel 9.x. No WORKSPACE file, legacy repository rules, or
  native language-rule fallback is allowed.
- Keep Cargo as a supported development path while the Bazel graph matures.
  `Cargo.lock` and the Bazel Rust dependency graph must have an explicit,
  reviewed synchronization policy rather than drifting silently.
- Treat archived V1 root Bazel/Buck metadata as source-inventory reference
  only. Build a fresh Bazel 9 graph; do not revive Buck-shaped ownership or
  generated V1 targets.

## BuildBuddy and Credentials

- Use the workspace `.bazelrc` for checked-in, non-secret BuildBuddy/RBE/cache
  configuration. Preserve any live untracked `.bazelrc` as user state until a
  scoped packet reviews only the repository-safe options with the user.
- Authentication remains in `~/.bazelrc` or injected CI secrets. Agents and
  tests must never open, print, copy, snapshot, or commit `~/.bazelrc`.
  Invoking Bazel normally may allow the Bazel client to consume its rc files;
  logs/evidence must not echo credentials or expanded headers.
- Do not put tokens, remote headers, certificates, or credential-helper output
  into plans, fixture expected files, command lines recorded in evidence, or
  the repository `.bazelrc`.
- BuildBuddy is the primary remote developer lane; CI is not admitted. Sibling `../actiond`
  provides a local REAPI conformance lane when a hosted service is undesirable.
  Both remain execution services behind REAPI, not Slug-core dependencies.

## Implementation Slices

### 10.1 Accepted Bazel 9 Rust graph and coverage policy

- Preserve root `MODULE.bazel`, `.bazelversion`, Bazel build metadata, and
  pinned Rust toolchains/dependencies for the V2 workspace.
- The accepted boundary is `slug_cli_v2` and its transitive V2/retained
  infrastructure crates; broader workspace coverage is separately admitted. Each
  source has one owning Bazel target and focused test target; avoid monolithic filegroup compilation.
- Preserve Bazel 9 package boundaries and visibility. Do not expose archived
  V1 paths or introduce `buck-out`-shaped outputs.
- Require a deterministic build-info input so bootstrap comparisons can normalize
  the expected compiler/version stamp without hiding semantic differences.

#### Accepted production inventory

The root production target is `//app/slug_cli_v2:slug`, declared in
[app/slug_cli_v2/BUILD.bazel](../../../../app/slug_cli_v2/BUILD.bazel). Its
accepted first closure contains these 33 first-party packages:

- 14 V2 packages: `slug_cli_v2`, `slug_commands_v2`, `slug_core_v2`,
  `slug_reapi_v2`, `slug_server_v2`, `slug_analysis_v2`, `slug_bep_v2`,
  `slug_build_api_v2`, `slug_bzlmod_v2`, `slug_events_v2`, `slug_identity_v2`,
  `slug_loading_v2`, `slug_query_v2`, and `slug_workspace_v2`.
- 19 retained packages: `allocative`, `allocative_derive`, `cmp_any`, `dice`,
  `dice_error`, `dice_futures`, `display_container`, `dupe`, `dupe_derive`,
  `gazebo`, `gazebo_derive`, `lock_free_hashtable`, `lock_free_vec`, `starlark`,
  `starlark_derive`, `starlark_map`, `starlark_syntax`, `strong_hash`, and
  `strong_hash_derive`.

The five local proc-macro targets are the five listed `_derive` packages.
`slug_configuration_v2`, `pagable`, `pagable_derive`, and `static_interner` were
outside this accepted closure; external crates/proc macros belong to the pinned
crate universe. This is the accepted inventory, not a fresh audit of every
current Cargo change. Before bootstrap admission, reconcile live Cargo/Bazel
coverage against it and record any delta in the readiness matrix.

#### Current offline CLI inventory (2026-10-06)

The latest recorded inventory is 36 local/316 external packages and 977 dependency
rows ([WP900](wp900-production-inventory-2026-10-06.json)). The 503 planned
compilation units are root-reachable; 22 external units have narrower features
than the workspace-wide generated lock ([WP901](wp901-linux-unit-features-2026-10-06.json)).
These are declared/planned facts, not current Slug analysis evidence.

Bazel's configured inventory has 514 Rustc and 67 CargoBuildScriptRun actions;
local and external direct feature sets match their selected declarations
([WP904](wp904-configured-rustc-accounting-2026-10-06.json)). The unfiltered
inventory records 2,164 actions across 16 mnemonics, with producers for all 1,633
wrapper-file bindings and 1,385 action records in the declared root walk
([WP905](wp905-configured-producer-inventory-2026-10-06.json)). Preserve duplicate
record multiplicities and tool-configuration distinctions. C++ archives/Solib/
build-info outputs without consumer edges do not justify broader execution work.

The ordinary Bazel CLI build succeeds, including generated sources
([WP910](wp910-current-cli-root-build-2026-10-06.json)); prerequisite compiler
receipts are WP906/WP908/WP909. WP911 observes generated cfg bytes, but complete
effective compiler arguments remain unproved
([generated arguments](wp911-generated-argument-cfg-2026-10-06.json)). These
receipts certify their recorded inputs, not subsequent working-tree changes,
Slug compatibility, fresh generation or self-hosting. Reconcile live coverage
and selected action families at the bootstrap boundary; readiness owns open gates.

#### Live WP-7-13 cache-core inventory delta (2026-09-16)

`slug_reapi_cache_v2` owns the upstream REAPI/Google protocol closure, digest/blob
values, CAS/AC transport and protoc build script. The old `slug_reapi_v2` script
and five-proto count are historical. Preserve that leaf dependency boundary;
current source/generated-input coverage is included in the inventory above.
The immutable history index retains the earlier migration and build receipts.

#### Partial live Cargo inventory reconciliation (2026-09-16)

The historical 35-local inventory added `slug_configuration_v2` and
`slug_starlark_v2` to the original 33. Current inventory adds the cache leaf.
The five local proc macros remain `allocative_derive`, `dupe_derive`,
`gazebo_derive`, `starlark_derive` and `strong_hash_derive`. Build scripts own
`rust_nightly` configuration for allocative/starlark/starlark_map, LALRPOP's
Starlark grammar, and the cache leaf's pinned protobuf generation through
vendored protoc/tonic-build. Preserve declared producers and tool inputs; no
ambient host probes, handwritten generated Rust or Cargo execution delegation.
The earlier feature/source/producer investigations are archived below; their
superseded “next packet” instructions do not select current work.

### 10.2 Accepted Bazel/BuildBuddy developer gate

Gates A–C accepted the 33-package production boundary and transitive V2 tests.
The fixed developer manifest is
[buildbuddy_cache_targets.txt](../../../../tests/v2_oracle/buildbuddy_cache_targets.txt):
one production label and 43 test labels at acceptance. Preserve the fixture
ownership/runfiles adaptations and the strict manifest-aware gate drivers.
Current changes to source/test coverage need a new coverage audit; the historical
counts are not evidence for unreviewed additions.

The accepted full-cache proof has 1,006 local sandbox misses in prime and 1,006
remote-cache hits in replay, identical eligible action digest multisets, and
43 passed tests with zero/43 remotely cached test results. The separate full-RBE
proof has 1,006 remote SpawnExec records, 43 passed tests, no cache hits/local
fallback, and clean lifecycle. These are sufficient accepted developer evidence,
not Slug execution or self-hosting evidence; routine remote reruns are unnecessary.

The supported local no-argument gates run manually and serially:

```text
python3 tools/v2_oracle/buildbuddy_cache_gate.py
python3 tools/v2_oracle/buildbuddy_rbe_gate.py
```

Cache and RBE retain separate CLI invocations, lifecycle namespaces and closed
`PROVED_CACHE_ONLY` / `PROVED_RBE` records. Preserve strict singleton BEP and
all-SpawnExec accounting, immutable manifest/profile bindings, private bounded
no-follow/replacement-aware artifacts, identity-safe shutdown/removal and cleanup
suppression. No reconstructed combined command, relaxed parser, automatic live
retry, exposed raw credential-bearing evidence, or direct-local RBE fallback is
admitted. The baseline history below records exact command vectors, schema,
shared-parser identities, caps and accepted implementation/proof anchors.

CI was explicitly declined. No provider, workflow, triggers, credentials,
permissions, runner, concurrency or cost policy is selected; reopening CI needs
a new explicit user request. This decision parks only the developer-gate slice.
M8 still requires M7A readiness and the Stage 10.3/10.4 proofs below.

### 10.3 Slug-as-Bazel Analysis Gate

Complete capabilities in this order: verified repository inputs → authentic Rust
`cquery` → required action-family comparison → a small authentic Rust build through
REAPI → Slug's complete closure → stage1/stage2 fixed point. Each prerequisite
belongs to the capability and identifies the next public command it unlocks;
routine source/fixture corrections stay within that work. The current packet and
readiness matrix own exact commands and scheduling.

- Use the Slug repository itself as a Stage 1 oracle workspace.
- Bazel 9 and Slug evaluate the same `MODULE.bazel`/BUILD graph. Compare target
  patterns, configured targets, providers needed by rules_rust, toolchains,
  transitions, and normalized `aquery` output before executing a self-build.
- The comparison must use the same Stage 4/6/8 graphs as ordinary commands;
  bootstrap-specific analysis shortcuts, precomputed action manifests, and
  Cargo delegation are forbidden.
- Actual rules compatibility is mandatory: no ruleset/repository identity,
  source hash, callsite, function/rule name or recognized body may dispatch to
  replacement rule/callback semantics. Replace existing finite rules-specific
  recipes through the [Stage 6 generic callable/Args contract](./06-analysis-toolchains-and-actions.md#rules-compatibility-and-retained-callables)
  before accepting the affected M7A capability or M8 bootstrap path. Genuine
  native Bazel APIs retain their admitted semantics and compatibility bounds.
- Pair unchanged rules_rust with independent user-defined rules and renamed/moved
  rule/callback fixtures using the same providers, toolchains and Args APIs.
  Compare changed captures/imports and A/B/A invalidation with Bazel; prove no
  recognizer is required for success and no pinned recipe masks changed code.
  Preserve Bazel-visible name/identity differences rather than normalizing them.

### 10.4 Self-Hosted Fixed Point

Define the stages precisely:

- stage0: Bazel 9.2.0 builds the Slug binary and its declared runtime files;
- stage1: stage0 Slug, invoked through the Bazel-compatible command surface,
  builds the same Slug targets through REAPI; and
- stage2: stage1 Slug repeats that build from an isolated output base.

Acceptance requires:

- stage1 and stage2 `query`, `cquery`, and `aquery` results match under the
  typed comparison contract below;
- stage1 and stage2 declared output path/type/mode/symlink/digest manifests
  match after only the reviewed build-info normalization;
- every stage1/stage2 build action crosses REAPI with zero direct-local actions;
  record the exact stage1 executable used to launch stage2. Isolated output
  bases alone are not a cache-miss proof: establish independent miss execution
  for the fixed-point runs with a reviewed cache-read/namespace policy, then
  prove warm replay separately without salting semantic inputs or digests;
- clearing local outputs while retaining remote cache produces explainable
  action-cache hits, and clearing the relevant cache produces explainable
  re-execution; and
- stage1/stage2 do not invoke Cargo or Bazel as a hidden executor.

Stage0 and stage1 need not be byte-identical if the compiler/toolchain embeds a
known stage identity. Any normalization must be named, minimal, and tested;
stage1 and stage2 are the required fixed point.

### 10.5 Complex-Project Stress

After the focused bootstrap gate, use a populated sibling `../llvm-project` as
an optional loading/analysis/query/aquery stress corpus. Convert every defect
into a small repository-owned Bazel 9 oracle before fixing it. The sibling was
not a valid checkout in the 2026-07-22 review and is not a prerequisite.

## Exact Test Criteria

- Bazel 9.2.0 builds and runs the focused Rust unit/integration tests for the
  CLI plus its transitive V2 crates.
- A second identical Bazel/BuildBuddy invocation records remote cache reuse
  without leaking credentials into BEP or checked-in evidence.
- Bazel and Slug `query`/`cquery` results for the bootstrap target closure match
  at the accepted Stage 8 formats.
- Bazel and Slug normalized `aquery` `ActionGraphContainer` results match for
  the initial bootstrap closure before self-hosted execution starts.
- Isolated stage1 and stage2 runs satisfy every fixed-point condition above.
- Generic compatibility evidence and a production-dispatch audit establish that
  the admitted closure contains no rules-specific adapters. Passing the pinned
  rules_rust graph alone does not satisfy this gate.
- A negative test proves the bootstrap driver fails if stage1 delegates to
  Cargo/Bazel or emits a direct-local action.

## Acceptance Criteria

- Bazel plus BuildBuddy is a documented, tested fast development path for
  building and testing Slug without repository-stored credentials.
- The Bazel graph covers all source and tests required by the bootstrapped
  binary and stays synchronized with the active Cargo workspace.
- Slug analyzes its own Bazel 9 graph through actual rule evaluation and generic
  Bazel APIs, with no bootstrap-only semantic path or rules-specific adapter.
- A Bazel-built Slug reaches the stage1/stage2 self-hosted fixed point through
  REAPI.
- Sandboxing inside Slug remains out of scope; backend isolation is recorded as
  backend evidence only.

## Validation Shape

The initial production label is `//app/slug_cli_v2:slug`. The implementation
packet freezes exact config and closure labels after reviewing the repository-safe
`.bazelrc`, Bazel graph and bootstrap readiness matrix. Record commands with
credentials and expanded headers omitted. The final validation bundle must
contain:

```text
Bazel 9 release and immutable commit
rules_rust/toolchain/dependency pins
Bazel build and test target results
BuildBuddy cache/RBE structured evidence with secrets redacted
Bazel-versus-Slug query/cquery/aquery comparison artifacts
stage0/stage1/stage2 binary identities
stage1/stage2 action and output manifest comparison
REAPI evidence proving direct_local_actions=0
Cargo-versus-Bazel active workspace coverage audit
```

## Bootstrap comparison contract

This is a future comparator contract, not an implemented comparator or new
semantic identity. Stage 10 compares ordinary Stage 4/6/8 graph results and
Stage 7 execution evidence. Structural configuration, display/path tokens,
Bazel checksum, per-family ActionKey and REAPI/CAS digests remain distinct.
No JVM, Java bytecode/helper or Bazel/Java semantic delegation may enter Slug.

### Bazel-versus-Slug graph comparison

Configuration IDs and admitted configured-output root segments may differ.
Build a command-local, graph-scoped one-to-one correspondence from matched
structural owner/configuration/artifact relationships, not from display hashes
or coincidentally equal text. Preserve null/target/exec distinctions, equality,
change/restoration, ordering, multiplicity and graph topology. Unmatched,
ambiguous or colliding mappings fail closed.

The same typed generated-path correspondence must be applied consistently to
artifact fields and proven generated-path occurrences within action argv,
environment values and paramfile contents. Each admitted action family's
comparison schema identifies those slots, their path/argument encoding, segment
boundaries and producer provenance before normalization. Preserve literal
prefixes/suffixes, option spelling, quoting/escaping, separators, argument/env
ordering, duplicate/missing fields and all other bytes. Paramfile comparison
uses the declared paramfile producer/encoding and verifies the actual uploaded
bytes separately. Never use a regex, global text replacement, substring match,
or basename heuristic to infer that arbitrary content is a generated path.
An unmodeled occurrence is an unsupported comparison and blocks that family;
it is not silently normalized or declared semantically unequal.

Each family has an explicit ActionKey classification in bootstrap readiness.
Preserve every accepted exact projection byte. For Slug-native or
unsupported/deferred ActionKey fields, the comparator schema names the precise
family/field allowance and reports it in comparison evidence; undeclared
omissions or unclassified fields fail closed. These allowances apply only to ActionKey
inspection, never to argv, environment, inputs, outputs or other action facts.
Exact projection work uses the
[Stage 6 feasibility checkpoint](./06-analysis-toolchains-and-actions.md#per-family-actionkey-feasibility-checkpoint).
Comparison-only path correspondence cannot produce runtime fingerprint bytes.
M9 owns unadmitted exact projections and exact configuration/output identity.

Do not normalize mnemonics, owner labels, selected platforms/properties,
non-path argv/env/paramfile bytes, logical FileWrite content, artifact relative
names, input/output topology, failures or ordering. Do not normalize REAPI/CAS
digests: verify their exact protobuf/content derivation for each system's actual
graph, reporting intentional projection differences separately. Bazel-versus-
Slug digest equality is not implied by graph correspondence or an exact
ActionKey; cache interoperability requires its own evidence.

### Stage1-versus-stage2 fixed point

The cross-system path/token allowances above do not relax the self-hosted
fixed point. Stage1/stage2 declared output paths, types, modes, symlink targets,
contents and digests must match. Compare their graph/action identities and
arguments using the same Slug identity scheme; do not remap unrelated differences
until they disappear. Physical isolated output-base locations may be recorded as
an execution envelope, never scrubbed from declared output content or action
inputs. Only a reviewed, named deterministic build-info normalization is allowed;
it identifies exact fields/outputs, reason and positive/negative tests. If no
normalization is named, comparison is byte exact. Record raw manifests/digests
as well as any admitted normalized comparison, and verify every raw CAS digest.

### Required comparator evidence

Before Stage 10.3 implementation, freeze the schema and reuse accepted Bazel
9.2 `ActionGraphContainer`/action-family source and oracle fixtures. Prove a
consistent configured-root change matches in artifact fields, typed argv/env
slots and encoded paramfile paths, while near-match literals, logical content,
changed suffixes, quoting, argument order, different owner/configuration edges,
missing artifacts and accepted exact ActionKey changes remain discriminating.
Prove that only declared family/ActionKey allowances match, and that unknown
families, an exact field becoming absent, and allowances applied to semantic
fields fail. Report deferred fields without claiming whole-record byte parity.
Prove malformed or ambiguous mappings fail closed, and stage1/stage2 path,
mode, symlink, content and digest changes fail outside the named build-info rule.

Comparator mappings and decoded paramfiles are command-local comparison scratch;
they create no DICE key/cache, retained semantic graph or execution fallback.
Runtime ownership, invalidation and output publication stay with the ordinary
producers. Create one cohesive comparator implementation packet with code/fixture scope,
validation and growth estimates when that readiness row is selected. Resolve
remaining schema decisions within its review; a separate design-only handoff
is needed only for a new shared boundary under the orchestration skill.

## Historical evidence index

Recent inventory chronology is preserved at
`ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea` in this same path:
`git show ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea:thoughts/shared/plans/slug-v2-subplans/10-bazel-build-and-bootstrap.md`.
Ranges refer to that immutable version; receipts retain their original scope.

| Baseline lines | Evidence |
|---|---|
| 110–203 | WP900–911 current inventory, configured producers, Bazel compilation and generated-argument observations |
| 204–295 | Cache-core inventory migration, generated inputs and first successful root build |
| 296–606 | Cargo coverage, feature-resolution and build-script/source investigations |


Completed Stage 10 chronology is preserved at Git baseline
`c5e7414d77b203a04337c980aacd0d37fd73e501` (short `c5e7414d7`) in this same path:
`git show c5e7414d7:thoughts/shared/plans/slug-v2-subplans/10-bazel-build-and-bootstrap.md`.
Ranges below refer to that immutable version. Historical “next” instructions,
M2/M5/M6 waits, CI proposals and broad ActionKey deferral are superseded by
current canonical scheduling and the contracts above; acceptance evidence stays
reachable and is not rerun merely for compaction.

| Baseline lines | Historical anchor / reusable evidence |
|---|---|
| 76–195 | “Accepted first-closure design”; inventory, pins, generated-source/dependency ownership, Gates A/B |
| 196–896 | “Gate C0 CLI test runfiles design”; C1 transitive tests and canonical fixture payload migration |
| 897–1065 | “Bazel/BuildBuddy Developer Gate”; repository-safe cloud policy and initial stop |
| 1066–2327 | “BuildBuddy cache-evidence design”; exact command vectors, strict parser, schema/privacy/lifecycle contracts and diagnostics |
| 2328–2484 | “Full-gate driver reconciliation design”; immutable manifest, shared APIs, full-cache/RBE drivers and accepted transported proofs |
| 2485–2542 | “BuildBuddy CI admission decision”; no-CI acceptance, developer-gate records and superseded diagnostic-next paragraphs |
| 2543–2644 | Original bootstrap/fixed-point gate and prior identity comparison; use the corrected contract above |
