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
boundary, with pinned platform/toolchain inputs and the managed NativeLink
worker. Stage 7 establishes the reusable cache core while implementing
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
- Use BuildBuddy for the hosted developer checks. CI is not admitted.
  Keep the pinned NativeLink 1.7.1 worker for the local bootstrap runner.
  Its worker executable observations and independent CAS reads depend on
  that implementation. An [actiond shell smoke](../../../../tools/v2_oracle/README.md#local-reapi-smoke)
  is separate evidence. Switching the runner requires equivalent observation,
  cache isolation and output proofs.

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

#### December default-profile reconciliation

The [28 December query](bootstrap-review-2026-12-28.md#fresh-oracle-and-acquisition-floor)
on `7f1b090b2` supplies an updated crate acquisition floor. It used the
default entry point, an offline registry and lockfile mode off. Keep the
earlier metadata, planned units, configured actions and protected Build
as distinct populations. Refresh only changed inputs or missing comparisons
against the candidate before 10.3. Use the [delivery order](bootstrap-readiness.md#delivery-order)
for the ordinary and protected split.

#### Current offline CLI inventory (2026-10-06)

[WP900 receipt](wp900-production-inventory-2026-10-06.json) reconciles the current
Linux normal/build CLI dependency view at25ebe9f22. One locked/offline metadata
command exited0 in0.164s without compilation/network, preserving429 source pins.
The closure has36 local/316 external packages and977 directed dependency rows.
Relative to the accepted35-local inventory, cache leaf slug_reapi_cache_v2 is
added with no removal; it replaces slug_reapi_v2 as the REAPI build-script owner.
All selected local BUILD files contain parsed literal Rust declarations and all
selected local/external package name/version keys occur in Cargo.Bazel.lock.
All316 metadata source strings match Cargo.lock;315 registry checksum/archive
URL pairs and the one Git remote/revision match their generated declarations.
These are declared correspondence facts, not fetched bytes, Git subdirectory
content, configured reachability, unit features or compilation. Current Linux
unit-feature and configured-action correspondence remain to be reconciled.
Three independent FINALs accept the bounded inventory; full M7A stays open.

The [current unit-feature receipt](wp901-linux-unit-features-2026-10-06.json)
adds one0.114s locked/offline planned-unit graph at25b4efbc7; no compilation or
build script ran. All503 units are root-reachable, with36 local/315 external
package IDs and only metadata-selected libm lacking a compilation unit. Of351
external library/proc-macro units,329 match generated Linux lock features and22
are narrower (five Linux target/seventeen host). No unit has undeclared features;
Tokio's22 Linux features exclude metadata-only windows-sys. Indexed duplicates,
platform/mode/profile and custom-build compile/run units are preserved separately.
The five target gaps match historical names/versions, but current configured
compiler flags and generated flag bytes remain unproved. Historical raw graphs
are absent and locks have changed since8f3ddef8b; do not promote old observations
into current action evidence. Three FINALs accept planned-unit accounting only.

The [current configured receipt](wp904-configured-rustc-accounting-2026-10-06.json)
adds one2.855s nofetch/download-disabled CLI query after three checksum-pinned
local repositories were prepared. No build action ran. The581 selected actions
include514 Rustc and67 CargoBuildScriptRun. All36 local packages have configured
compiler owners; all38 normal local compiler feature sets match current BUILD
attributes. All353 external normal compiler direct feature sets match Linux lock
declarations across316 selected packages; tool configuration is preserved apart
from Cargo host role. No undeclared direct feature or missing local owner was
found. The79 additional rules_rust support actions are retained separately.
All graph references resolve, with no fragment/depset cycles;1633 wrapper file
bindings are exact inputs,1234 with selected build-script-run producers and399
cargo_toml_env_vars.env producers excluded by this query filter. Recorded paramFiles
are absent, which does not exclude virtual Args. Generated file contents, complete
producer/action-family accounting, exact Cargo-role correspondence, fresh warned
repositories, compilation and actual Slug source fit remain open. Historical flag
receipts are not promoted into current generated-byte proof. Three FINALs accept
this configured direct accounting only; full M7A remains open.

The [full current action receipt](wp905-configured-producer-inventory-2026-10-06.json)
adds one2.838s unfiltered CLI deps query:2164 action records across16 mnemonics,
with all581 compiler/run records structurally matching WP904. All1633 wrapper
file bindings now have selected producers:1167 argument files/67 env files from
CargoBuildScriptRun and399 env files from ExtractCargoTomlEnvVars. Six byte-identical
paired Symlink records remain multiplicities, not independent semantic conflicts.
The declared artifact walk from the CLI compiler reaches1385 records; allocator
C++ archives/Solib/build-info outputs have no external consumer edges and do not
select new C++ execution admission. Generated bytes, actual compilation, source
freshness/fit and full M7A stay open. Three FINALs accept configured inventory only.

Current ordinary compiler preparation includes the
[compression leaf](wp906-compression-leaf-build-2026-10-06.json) (exit0/22.195s,
static archive and metadata),
[syntax library](wp908-syntax-prerequisite-build-2026-10-06.json) (exit0/12.023s,
8,259,098B rlib and618,176B generated grammar), and
[Starlark library](wp909-starlark-prerequisite-build-2026-10-06.json) (exit0/8.136s,
80,189,590B rlib and natural rust_nightly flags). Each has bounded regular/tree
observations and three accepted FINALs. Natural cache reuse is preserved; none
proves fresh generation or all-tools hermeticity. WP906's omitted runner source
pins and earlier reader caveat remain qualified in its receipt.

The accepted Starlark correction fixed an actual supervisor defect: inherited
RLIMIT_FSIZE capped compiler artifacts as well as logs. Parent-owned nonblocking
pipe capture now bounds only16MiB saved bytes per log, with fixed64KiB reads,
overflow cancellation and bounded complete EOF. Three fast controls and actual
completion support it; compile/cleanup/source-memory caps remain unchanged. Exact
original Rustc signal is unrecorded. The
[earlier root cap](wp907-cli-root-build-cap-2026-10-06.json) retains no interrupted
owner/cause attribution and was not retried identically.

With those prerequisites and the corrected supervisor, the
[current CLI root](wp910-current-cli-root-build-2026-10-06.json) succeeded in58.721s:
32 actions (2 internal/30 local),1352 cache hits,2829 unchanged enumerated pins,
clean join/group emptiness and complete non-overflow logs. Its current regular
executable is151,509,312B. Three FINALs accept current ordinary compilation/linking
preparation. The [generated-argument receipt](wp911-generated-argument-cfg-2026-10-06.json) now
observes all201 selected files/2089B through1167 ordered bindings in the declared
root walk.68cfg records contain no added named features/check-cfg;155 normal
external comparisons cover observed tokens only.691 path substitutions preserve
complete effective argv as unknown. Three FINALs accept byte/cfg accounting;
0.173s timing excludes bounded encoding, with10s enforced through it. Authentic
Slug source/runtime, complete runfiles/dynamic demand, whole-source memory fit and
M7A stay open. Next admit the required Spawn query projection from its retained
semantic producers; no Slug source retry.

#### Live WP-7-13 cache-core inventory delta (2026-09-16)

The historical 33-package receipt above is unchanged. The live Cargo root now
adds the first-party `slug_reapi_cache_v2` leaf under `slug_reapi_v2`; it owns
the pinned REAPI/Google protocol inputs, digest and blob values, and CAS/AC
transport. The `slug_reapi_v2` build script and its five handwritten proto
inputs are retired. The `slug_reapi_cache_v2` build script now owns the
upstream protocol import closure and the existing vendored protoc tool. This
is a new production dependency and generated-input owner, so the old
33-package and five-proto counts do not certify the live closure. Cargo and
Bazel lockfiles were repinned for this delta; a fresh CLI-root generated-input
and coverage audit remains a bootstrap readiness gate.
The focused leaf Bazel `cquery` exited 0 in 3.4 seconds with the explicit
nightly Rust channel flag; it includes the moved protoc producer and copied
protocol inputs and no Slug graph crate. Cargo CLI/server direct-consumer
checks exited 0 in 1.6 seconds after the final code change. Neither check
replaces the historical full-root receipt or proves a new Bazel Rustc action.
WP-7-14's single CLI-root aquery exited 0 in 5.12 seconds with zero actions
run. The new cache-leaf build-script output tree, artifact 3518, appears in
the leaf Rustc input depset chain 615 → 616 → 617. The producer has all 15
pinned proto files and eight vendored protoc inputs, selecting Linux x86_64;
the old adapter build script is absent. The LALRPOP tree, artifact 3502,
remains in its Rustc chain 884 → 885 → 886. Raw JSON SHA-256 is
`ffc50a44648f85b464988eb5dd6c6dd152269f342121a006839d3e8c7b4c0be8`.
The `--nofetch` external-repository warning limits this to first-party
declaration evidence; crate freshness, generated bytes and Bazel compilation
remain unproved.
WP-7-15 then built only `//app/slug_reapi_cache_v2:build_script` with the
nightly toolchain and `--lockfile_mode=error`. It exited 0 in 31.36 seconds,
running 396 actions and producing six nonempty Rust modules matching every
leaf `tonic::include_proto!` name. This establishes materialized generated
bytes and build-script tool/dependency resolution for this one leaf, without
proving its library Rustc action or the CLI root. The build changed no tracked
lock or source input; M7A remains open.
WP-7-16's direct adapter-target build produced the new cache-leaf library
Rustc output but failed after 42.34 seconds in `slug_bzlmod_v2`: its parent
`compile_data` glob sees only the catalog root `MODULE.bazel`, while 48
`include_bytes!` inputs sit below nine embedded upstream BUILD package
boundaries. All 49 bytes are checked in, so this is a Bazel declaration gap,
not missing source acquisition. The adapter and CLI buildability remain open.
WP-7-17 added checkout-only Bazel `BUILD.bazel` sidecars at the nine pinned
upstream BUILD package boundaries, leaving the original 49 bytes untouched.
The parent filegroup now declares exactly those 49 files to the library Rustc
action and the catalog test's runfiles; sidecars are excluded. The direct
`slug_reapi_v2` Bazel target compiles in 40.67 seconds, including the repaired
`slug_bzlmod_v2` dependency, and the exact catalog-path test passes. This
closes the named input-declaration and direct-adapter build gap, not the CLI
root or all M7A production inputs.
WP-7-18's single `--lockfile_mode=error` Bazel build of
`//app/slug_cli_v2:slug` exited 0 in 10.69 seconds and produced a
129,251,216-byte Linux x86-64 ELF. It also confirmed nonempty LALRPOP
`syntax/grammar.rs` and the six cache-leaf proto modules in Bazel output
trees. The 1,370-action current build graph completed with 1,360 cache hits
and no tracked source/lock change. This establishes the named configured
Bazel production-root build, while Cargo/Bazel feature and pin correspondence,
Slug runtime/action admission and self-hosting remain separate M7A/M8 gates.

Cargo remains authoritative for dependency declarations/resolution. Review
`Cargo.lock`, `Cargo.Bazel.lock`, `MODULE.bazel.lock`, toolchain and manifest
changes together. The accepted toolchain is `nightly/2025-09-14`; retain explicit
nightly channel selection where needed. Crate-universe rendering uses the root
manifest/lock, isolation, and generated build scripts. Bazel 9.2 removed `sync`;
a separately authorized repin uses `CARGO_BAZEL_REPIN=1 bazel mod deps`.

The selected live-inventory packet at main `39e3a89ac` permits only one
locked/offline Cargo metadata snapshot rooted at the CLI manifest and Linux
normal/build edges, plus one no-fetch/download-disabled Bazel 9.2 streamed-JSON
batch query in a network namespace. Each has 60-second TERM/three-second KILL
limits, output caps and a complete command/output/cleanup receipt. Cargo's
selected package closure and Bazel's unconfigured declared superset remain
separate with an explicit path mapping. The packet records exact deltas before
any M7A family packet is selected; it does not build, test, repin, execute
actions or change the fixed developer manifest.

The Cargo inventory view completed. The Bazel query emitted no row and exited
37 because loopback remained down inside its fresh namespace, triggering a
Bazel 9.2 metrics-collector null dereference. A separately reviewed recovery
may run the identical query once after asserting the namespace exposes only
`lo` and bringing that loopback device up. This does not add an external
interface, relax no-fetch/download controls or authorize another Cargo
snapshot. The receipt must persist pre/post interface names `["lo"]`, loopback
UP and `external_interfaces=0`.

The recovery later exited at its supervisor/interface gate before Bazel
invocation, with empty output and exact cleanup recorded in receipt
`bc4c11d4a939afa8b143f1bbc484d2d70a212a993111f79946f83f703209b252`.
No current Bazel reachability result exists. The user-clarified F3 packet later
reached its clean 30-second ceiling and closed without acceptance. Resume only
partial accounting from the preserved Cargo inventory and existing
authenticated artifacts; no Stage 10 query, build or behavioral admission is
authorized.

#### Partial live Cargo inventory reconciliation (2026-09-16)

The frozen locked/offline Linux normal/build Cargo receipt
`b3886868867d6b2c6f8d1d49575fbc0f4322ab83216e1da456ae7e2f1e2c5e2`
contains 345 selected packages and 957 selected edges: 35 first-party and 310
external packages. Its analysis SHA-256 is
`dad20c2240aa421f5d99fe30190cbe7fa9035b4e388ad64aa30e762afaf9cd10`.
Set comparison against the accepted 33-package list above finds exactly two
additions, `slug_configuration_v2` and `slug_starlark_v2`, and no removal. This
is a Cargo-selected delta, not a Bazel configured or declared-reachability
result.

The explicit path mapping for all 35 local packages is: every `slug_*_v2`
package maps to `app/<package>` (16 packages); `allocative` and
`allocative_derive` map to `allocative/<package>`; `dice`, `dice_error` and
`dice_futures` map to `dice/<package>`; `cmp_any`, `display_container`, `dupe`,
`dupe_derive`, `gazebo`, `gazebo_derive`, `strong_hash` and
`strong_hash_derive` map to `gazebo/<package>`; `lock_free_hashtable` and
`lock_free_vec` map to `shed/<package>`; and `starlark`, `starlark_derive`,
`starlark_map` and `starlark_syntax` map to `starlark-rust/<package>`.
Thirty-four directories currently contain a `BUILD.bazel` with a Rust target
named for the package. `app/slug_configuration_v2` has no BUILD file or target;
its absence is a static graph gap, not evidence about a completed Bazel query.
The new `//app/slug_starlark_v2:slug_starlark_v2` target is statically named by
the Core, loading and bzlmod BUILD files. `slug_configuration_v2` is a normal
Cargo dependency of analysis, build API, commands, Core, loading and server
packages, so its missing Bazel package is material to the selected CLI
closure. The generated `Cargo.Bazel.lock` contains its path package, but a lock
entry does not create the missing BUILD target.

The five selected local proc macros remain `allocative_derive`, `dupe_derive`,
`gazebo_derive`, `starlark_derive` and `strong_hash_derive`. The five selected
build scripts are `allocative`, `slug_reapi_v2`, `starlark`, `starlark_map` and
`starlark_syntax`. Their checked-in BUILD files still declare script owners:
three `rust_nightly` probes, the five checked-in REAPI/protobuf inputs with
vendored protoc, and the Starlark syntax LALRPOP grammar. The Cargo receipt
records enabled local features. Only six packages have nonempty feature sets:
`slug_cli_v2`, `slug_core_v2` and `starlark_map` have `default`; `gazebo` has
`str_pattern_extensions`; `strong_hash` has `num-bigint,triomphe`; and
`allocative` has the 19-feature set in the frozen analysis. The other 29 have
no enabled features in this selected resolution. The accepted 33-package
inventory did not freeze feature vectors, so this cannot establish a feature
delta against that baseline.

The nine authority-file SHA-256 values in the frozen receipt still match the
current files, including `.bazelversion`, `rust-toolchain`, both Cargo locks,
`MODULE.bazel` and its lock. This proves no authority-file change since that
Cargo snapshot; it does not prove historical pin parity with the original
33-package developer gate. Static key comparison finds only 34 of the 35
selected local packages in `Cargo.Bazel.lock`'s `workspace_members`:
`slug_starlark_v2 0.1.0` is absent despite its BUILD target. Of 310 selected
external package name/version keys, 302 appear in its `crates` map; the eight
absent keys are `adler2 2.0.1`, `crc32fast 1.5.1`, `filetime 0.2.29`,
`flate2 1.1.9`, `miniz_oxide 0.8.9`, `simd-adler32 0.3.10`, `tar 0.4.46`
and `xattr 1.6.1`. These are missing pinned package entries, not a proven
Bazel configured dependency set or a license to invent lock contents.

The live Bazel query and its recovery produced zero rows. Bazel declared
reachability, generated action coverage, package source/checksum equality and
Cargo-to-Bazel feature equivalence remain unknown. Fixing the static
configuration BUILD gap, synchronizing the missing lock entries under a
separate reviewed packet and obtaining Bazel evidence are prerequisites to
closing M7A coverage; this accounting admits no action family, exact key,
REAPI behavior or self-hosting.

The first graph-sync design was rejected before mutation: rules_rust repin
needs full-workspace Cargo inputs, while the host cache then lacked 54 of 448 locked
registry archive/source pairs. A locked/offline full-workspace metadata
preflight failed on `anstyle-wincon 3.0.11` in 0.15 seconds. The selected
`WP-7-10-m7a-cargo-cache-acquisition-r1` stages exact lock inputs only, under
one bounded locked fetch and a short offline metadata gate. Its frozen gap
inventory SHA-256 is
`5c8294dcbebbefea8602f891c28ee2545ff701d572084ae236049fdd0eba3189`.
The missing configuration BUILD owner, six normal consumer edges, generated
Bazel lock synchronization, fresh graph evidence and M7A readiness remain
unaccepted and require a separate reviewed packet.
The single locked fetch and checksum check now found all 448 registry archives
and source directories present, with unchanged `Cargo.lock`; the sole offline
full-workspace metadata output includes exactly those 448 registry keys.
Fetch receipt SHA-256 is
`861309ac82fcf02d8d8385b25622757ea0f4c04ffd4e568122532db0031f31b6`.
Its metadata wrapper failed only while processing a local package with null
source after Cargo completed; recovered output/cleanup receipt SHA-256 is
`f5163a1827114cdc71acc9c325369db93f23a3cbc807cf821203e5486fbb5bea`.
Independent final review `ACCEPT` confirmed the recovered metadata evidence
without a rerun. The graph and M7A gates remain open.
The `WP-7-10-m7a-bazel-graph-sync-r2` packet used that accepted
offline cache to add the missing configuration BUILD owner and six normal
first-party edges, then attempted one bounded, offline crate-universe repin.
The generated lock was not changed; live Bazel reachability, owner
compilation and M7A readiness remain separate gates.
The first repin stopped in 1.098 seconds at Bazel 9.2.0's system-network
profiler null dereference, before generated-lock mutation. Receipt SHA-256
`86995d8a436d74b7db448d5fdbb3aa652a30c7f3ab50477036a3f6dca37b1051`.
The selected `WP-7-10-m7a-bazel-graph-sync-recovery-r1` changes only Bazel's
profiler flag to disable system-network collection for one bounded offline
repin; independent design review `ACCEPT` confirmed the flag-only correction.
Static BUILD edits remain uncommitted
until generated lock and final review.
The flag-only recovery command exited 0 in 6.722 seconds but added two blank
lines to root `Cargo.lock`'s unused-patch section. Receipt SHA-256 is
`2322f3a8481e3e7393ca0d81f0572153f979a0a5cf2e8d4c44da73aff4806cfb`.
Exact root-lock bytes were restored and parsed TOML remained equal, yet the
packet's byte-hash gate rejects the invocation. Generated-lock candidate
analysis SHA-256
`19b365fff8230f71021edf660901769d8a940744879dc2f5d6ac5486b1325997`
finds all 35/310 selected keys and all 448 registry checksums with nine
additive crate keys and no removals. The selected
`WP-7-10-m7a-generated-lock-candidate-validation-r1` permits one read-only,
fresh-output-base, no-repin lock-coherence check before final static-sync
review. Bazel graph and M7A evidence remain open.
The sole no-repin, fresh-output-base validation exited 0 in 2.171 seconds;
all tracked authority/BUILD hashes and status stayed unchanged. Receipt
SHA-256 is
`290a3c2fce004a895b4470bd985d3618b047eb890457404daa37b182ebcbe278`.
Together with parsed Cargo-lock equality and all 448 registry checksums,
this supports the generated-lock candidate for independent final review,
without admitting target reachability or M7A behavior.
Independent final review `ACCEPT` found exact 497/497 Cargo-lock package keys,
448 matching registry checksums and seven BUILD files aligned with Cargo.
Static BUILD/lock synchronization is accepted. The next packet must obtain
fresh target graph evidence; this result proves no compilation or M7A
behavior.
The selected `WP-7-10-m7a-bazel-declared-root-query-r1` permits one fresh
offline/download-disabled target dependency query under a 30-second ceiling.
It reports selected local path reachability and any gap; query labels are an
unconfigured declared view and cannot close configured/action or M7A gates.
The one query exited 0 in 2.952 seconds and yielded 18,846 valid distinct
labels. All 35 selected local package paths, the configuration/Starlark
targets and all eight previously missing selected external repositories are
present in this unconfigured declared closure. Command receipt SHA-256 is
`1935a3d026a6a31566d6250ac2fc49747b1f08de04d36819984e9dd34ae89b8a`;
parsed analysis SHA-256 is
`f734391152ac608a0787b7443575b6fe3253294b8211494ba161d6f1545f0b13`.
Independent final review `ACCEPT` confirmed the saved label set and strict
unconfigured classification. Configured/action and buildability evidence is
still absent.
The selected `WP-7-10-m7a-bazel-configured-root-cquery-r1` obtains one
full-root configured dependency view with cached offline inputs and a
30-second ceiling. It preserves only displayed seven-character configuration
tokens, not full identities or target/exec classification, and records any
analysis failure; no build, action, test or M7A behavior is selected.
That one cquery exited 1 in 2.862 seconds with no configured rows because
the registered nightly Rust toolchains did not match the default stable
channel setting. Receipt SHA-256 is
`80e255dbdffa001fa48f05d78d3b10d1ba9ed3c489a4c184e95b6238b06cd4d9`;
tracked inputs stayed unchanged. Configured reachability remains open; the
existing developer-gate invocation supplies the missing
`--@rules_rust//rust/toolchain/channel=nightly` flag.
The selected `WP-7-10-m7a-bazel-configured-root-nightly-flag-r1` corrects
only that invocation setting for one fresh, offline, 30-second-capped
full-root cquery. It leaves all configured/action/buildability gates open
pending a successful result and separate inspection.
That sole corrected cquery selected the nightly toolchain but exited 1 before
configured rows because the pinned Linux x86_64 compiler archive was not
available to the download-disabled repository rule. Receipt SHA-256 is
`9f305306861c887bffc9ca6dbde4c1930cf8733cfa91cbe97b41c3b55364ab5c`;
tracked inputs stayed unchanged. The selected toolchain pin/cache packet uses
the official dated release manifest to pin six Linux x86_64 archives and
prepare offline repository materialization, without retrying cquery or
claiming buildability.
The six Linux x86_64 archive hashes and matching rustfmt date are now in
`MODULE.bazel`. Offline module resolution changed no lockfile; all six
official archives passed the manifest checksum gate, and one corrected
download-disabled Bazel fetch materialized the selected toolchain-tools repo
in 11.147 seconds with tracked inputs unchanged. Acquisition and fetch
receipt SHA-256 values are
`c84576af16f7c46bac05eb878d052b2196278473e32a280db9e2219b072162e2`
and `1a47242a21971bbd5b63ae5d21f49f9a7a079d916643e8b02e187ef4ab7e8b10`.
This proves Linux x86_64 toolchain input provenance/materialization only;
configured CLI analysis and buildability are still open.
Independent final review `ACCEPT` confirmed exact official archive hashes,
the MODULE delta and clean selected-repository materialization; the bytes may
have come from the supplied distdir or Bazel's checksum-keyed cache.
The selected `WP-7-10-m7a-bazel-configured-root-offline-r1` now obtains one
full-root configured cquery using the pinned nightly toolchain, verified
archives and download-disabled Bazel. It cannot infer features, generated
inputs, action execution or buildability from label rows alone.
The one offline cquery exited 0 in 5.337 seconds with 17,685 valid
configured label/token rows and unchanged tracked inputs. All 35 selected
local package paths have non-null rows; the CLI, configuration and Starlark
V2 targets appear. Receipt and parsed analysis SHA-256 values are
`459c41aad42c9259adc239b74271c0e7b380bb6970135e4e266ee91e13b322bc`
and `266cf64932c2ef555ca5d36bb8d87ad95a8b0fe6a641a4c41973527f0c711dde`.
This is configured label reachability only; full configuration identity,
features, generated inputs, actions and buildability still need proof.
Independent final review `ACCEPT` independently confirmed every row and
the 35 Cargo manifest-parent paths, without widening the configured-label
claim to action or buildability evidence.
The selected `WP-7-10-m7a-local-feature-flags-r1` corrects only selected local
Rust rule and build-script feature inputs against the frozen Cargo snapshot.
Its discriminating check is exact attribute comparison plus pinned rules_rust
source transformation; no new Bazel analysis, build or test is selected.
External feature parity, generated inputs, actions and buildability remain
open.
The four BUILD edits passed a frozen Cargo snapshot comparison for all 35
local packages, 36 production Rust rules and five build scripts, with no
feature-set mismatch. Pinned rules_rust source hashes and diff/plan checks
passed; no Cargo/Bazel command, build or test ran. Independent final review
`ACCEPT` confirmed the mapping and unchanged frozen locks/MODULE. This is
local attribute parity only; action and buildability gates remain open.
The selected `WP-7-10-m7a-external-tokio-feature-probe-r1` classifies one
Cargo metadata versus platform-select feature ambiguity for Tokio. It allows
one offline, capped unit-graph observation of the Linux CLI without build
actions. No external feature parity or compilation claim is selected.
The one unit-graph observation exited 0 in 0.506 seconds without compiling.
The CLI root reaches one normal Linux Tokio library unit, whose 22 features
match the lock's Linux selection and omit metadata-only `windows-sys`.
Receipt SHA-256 `6a83706f5289c18d00619ddb9e4df96c0feddb7f0d5304bb3ade2b5502955696`
and independent final review `ACCEPT` preserve this one-unit claim only.
The selected `WP-7-10-m7a-external-unit-feature-accounting-r1` compares all
root-reachable external Cargo compilation units in that saved graph with
generated lock feature lists, separating host and Linux target units. It
runs no new Cargo/Bazel command and cannot prove configured Bazel flags.
The saved-graph comparison found 35 local and 308 external package IDs in
the CLI unit graph; two frozen metadata external IDs have no CLI unit. Of
344 normal external units, 322 feature sets equal the generated lock's
Linux list and 22 are narrower (five Linux target, 17 host). Analysis
SHA-256 is `42c2aeb3e1e0624ef705fcab21e05d57037151913ef25fdc0e65c493194a1f7f`;
independent final review `ACCEPT` recomputed all rows. Configured Bazel
action flags must be inspected before interpreting these differences.
The selected `WP-7-10-m7a-five-target-rustc-aquery-r1` permits one bounded
offline action query from the CLI root, filtered to Rustc actions for the
five differing Linux target crates. It inspects owner/flag evidence only,
with no action execution, build, test or feature edit.
The sole aquery exited 0 in 4.191 seconds and returned five exact non-tool
Rustc owners whose direct feature flags equal the lock's Linux lists and
exceed their saved Cargo units. Receipt SHA-256 is
`040e2e4c49298f445a6be66310f250587c56a476ad05ff360c0173f658eb2606`.
Independent final review `REPLAN`: `ahash`, `num-traits` and `rustix` also
consume generated `_bs.flags` whose contents the action query cannot show.
The full compiler-argument gate remains open; no aquery retry is selected.
The selected `WP-7-10-m7a-three-build-script-feature-cfg-source-r1` audits
the three pinned build scripts and runner to bound whether generated
`_bs.flags` can add named feature cfgs. It requires no action execution or
test and cannot establish full generated flag bytes or compilation.
The source-only audit found no path for `ahash` or `rustix` to add named
feature cfgs, but `num-traits`'s autocfg probe inherits child stdout and
keeps that one path open. Source analysis SHA-256 is
`0befd1d6b4187984859ee3a07769a50ff314f092217d8b1d303f5bc14251bb17`;
independent final review `ACCEPT` confirmed the partial bound. No Cargo/Bazel
command, build or test ran, and full generated arguments are still unproved.
The selected `WP-7-10-m7a-num-traits-build-script-env-aquery-r1` permits one
bounded offline CLI-root action query for the `num-traits` build-script run
environment. It can classify configured wrapper variables only, without
running the script or revealing generated flags.
The sole query exited 0 in 4.154 seconds, found the exact non-tool `_bs`
owner and a separate tool-configuration owner, and executed no actions.
The selected action has no wrapper key in its aquery-visible fixed environment;
inherited/default-shell wrapper values and generated `_bs.flags` remain
unknown. Receipt SHA-256 is
`ffba1990df9f5a6051cf180859f562a949f632d9949851abd0461570e12696dd`;
analysis SHA-256 is
`b3e727f268ad66c7ae9c6ba7cd90c067d5ee041a5d69054bc29f2f3375240ae4`.
Independent result review `ACCEPT` confirmed the limited observation.
Complete compiler arguments, compilation and M7A readiness remain open.
The selected `WP-7-10-m7a-num-traits-build-script-output-r1` allows one
20-second-capped, offline build of the generated `num-traits` build-script
alias and its required dependencies. It records the exact `_bs.flags` bytes
to resolve the inherited probe-output uncertainty only. This is not a CLI
build, feature-parity correction or M7A admission.
The sole build reached its 20-second cap and exited 143 after TERM. It was
still bootstrapping rules_rust tool actions and produced no exact `_bs.flags`
output. Receipt SHA-256 is
`5b998a1de1942c4d54d4d1131be659b07467371729df6e042b7e466ccc3f0d74`.
Independent result review `REPLAN` confirmed clean cleanup and unchanged
tracked/frozen inputs. No retry is selected from this cache state. Continue
with static/source evidence; complete compiler flags and M7A remain open.
The later successful WP-7-18 CLI-root build materialized that output without
rerunning the earlier failed probe. WP-7-19 parsed the saved producer/consumer
action graph and read all five `ahash`, `num-traits` and `rustix` target/exec
`_bs.flags` artifacts. They contain only ten ordered non-feature `--cfg`
lines across the three target values; target/exec copies of `num-traits` and
`rustix` are byte-equal. None adds a named `feature=...` cfg. Analysis SHA-256
is `d57bac183041db61fbdc4718a8d2ca83d05c897034ba8b0df033f551f8d025df`.
This closes those generated-flag byte uncertainties, not broader compiler
arguments, external feature equivalence or M7A.
The selected `WP-7-10-m7a-workspace-feature-scope-reconcile-r1` compares
saved CLI-unit, generated-lock and workspace-metadata feature sets against
pinned crate_universe source. It runs no build, test or new Cargo/Bazel
command; configured compiler arguments and M7A stay open.
The saved-artifact comparison found 343 of 344 normal external unit rows
whose Linux lock features equal workspace metadata; target Tokio alone omits
metadata's `windows-sys` on Linux. All 22 CLI-narrower unit rows have lock
features equal to workspace metadata, consistent with pinned crate_universe's
workspace-wide feature-resolution scope. Analysis SHA-256 is
`2d30fd2b80942d2be57e558dca86730f7d897f05d2aaa481cc1b5c048eedb90e`;
independent final review `ACCEPT` recomputed the mapping. This does not prove
direct metadata-to-lock causality, full configured flags or compilation.
The selected `WP-7-10-m7a-local-generated-input-aquery-r1` permits one
bounded offline CLI-root action query for the first-party LALRPOP and REAPI
proto build-script producer/consumer edges. It can establish configured
generated-input declaration only; no action runs and generated bytes,
compilation and M7A stay open.
The sole generated-input aquery exited 0 in 6.267 seconds with zero build
actions executed. Exact Starlark syntax and REAPI build-script `out_dir` tree
artifact IDs 3506 and 3458 appear in the respective library Rustc input
depset closures. Producer inputs include the grammar, five protos and eight
vendored protoc files; REAPI's environment selects Linux x86_64 protoc.
Receipt and parsed analysis SHA-256 values are
`f30b6ba9450cd26b36fe8bdcfd6e6bc529fb36d8bc6226b5459ac1389c3deb6e`
and `f77396e8ea9f7fdf59d05bdd18425ed6bc42c29559bc1b60e3ea3a2379021836`.
Independent final review `ACCEPT` confirmed only configured input wiring.
Generated bytes, execution, compiler success and M7A remain open.

Generated sources remain declared build outputs: build scripts supply
`rust_nightly` configuration for allocative/starlark/starlark_map; LALRPOP
processes starlark_syntax's grammar; vendored protoc/tonic-build generate Rust
from slug_reapi_v2's five checked-in protos. Do not replace these with ambient
host probes, handwritten generated Rust, or Cargo execution delegation.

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

- Use the Slug repository itself as a Stage 1 oracle workspace.
- Bazel 9 and Slug evaluate the same `MODULE.bazel`/BUILD graph. Compare target
  patterns, configured targets, providers needed by rules_rust, toolchains,
  transitions, and normalized `aquery` output before executing a self-build.
- The comparison must use the same Stage 4/6/8 graphs as ordinary commands;
  bootstrap-specific analysis shortcuts, precomputed action manifests, and
  Cargo delegation are forbidden.

Keep one verdict per required comparison on the same revision, target,
configuration, repository inputs and toolchain. Use the existing
`release_query_topology.py`, `release_cquery_topology.py` and
`installed_production_generated_edges` checks where applicable. Record
graph pairing independently of each field. In `SLUG_GENERATED_EDGE_REPORT`,
require a positive `matched` verdict for each required field, including
`repo_mapping_manifest`, `rustc_crate_root` and `literal_file_write_fields`.
For the protected comparison, use `compare_file_write_fields=true` and the
pinned `bazel_file_write_text` witness to include empty writes. Verify the
`scalar content` scope and paired count against the selected graph. Missing
coverage, comparison errors and unequal values all leave 10.3 open.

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

Use [the existing runner](../../../../tools/v2_oracle/public_bootstrap.py)
with the reviewed stage0 profile, `--typed-graphs`,
`--action-witness-harness PATH`, `--worker-executable-custody` and
`--installed-executable-custody PYTHON_SHA256/SIZE`. Pin the running
Python interpreter used to observe the installed Slug clients and daemon.

Require `receipt_checks_passed=true` alongside the independent 10.3 result
and the remaining acceptance checks. The runner compares two Slug stages
and checks the requested publication roots and prerequisite producers
against ordinary Aquery. Even when `comparison_checks_passed=true`, missing
installed or worker observations leave qualification open.

Use the single-stage `--warm-republish-only` and `--retained-probe` modes
for M7A diagnostics. Require `observed_probe_passed=true` for the
cleared-output control with both observers and the Action witness. They
cannot establish Bazel parity. Inspect
[required sections and omission counts](../../../../tools/v2_oracle/typed_graph_capture.py)
before a full trial. The strict runner stops after an incomplete stage1.

### Ordinary command substitution

Use these same commands and initial states for the [matched performance
comparison](08-ruleset-and-command-conformance.md#matched-command-comparisons)
once ordinary correctness passes. Keep its result separate from the fixed point.

After production activation, test this repository's Linux x86_64 build
separately from the fixed point. The
[protected profile](../../../../tools/v2_oracle/bootstrap_profile.py)
uses an overlay registry and `--lockfile_mode=off`. The
[Build driver](../../../../app/slug_core_v2/src/runtime/action_chain_execution.rs)
selects installed replay for a specific single target. Keep these controls
during qualification. Ordinary use must work without target-specific
dispatch or a wrapper supplying hidden arguments.

Start with a credential-free fixture for the checked-in `.bazelrc`. Compare
`common`, `build`, named config expansion, `--remote_timeout=10m`, remote
strategy and command-line precedence against Bazel 9.2. Include an unknown
config and reject unsupported behavior explicitly. Keep private RC files
out of fixtures and diagnostics.

For the end-to-end check, use the unchanged checkout, normal lockfile
policy and the same approved REAPI environment. Run the following with
`tool` set first to pinned Bazel and then to ordinary Slug in isolated
output roots. Only the executable changes. This example disables BES for
both builds to keep event delivery separate.

```sh
"$tool" build --config=buildbuddy-rbe --@rules_rust//rust/toolchain/channel=nightly \
  --bes_backend= --bes_results_url= //app/slug_cli_v2:slug
```

Verify exit status, executable mode and runfiles. Launch the newly built
Slug with `version`, then use that binary to repeat the build in a fresh
output root. Require zero direct-local Slug actions and no hidden Bazel or
Cargo executor. Add `//starlark-rust/starlark_syntax:starlark_syntax` to
the original request and verify both targets to exercise multi-target
dispatch. For scripts using `bazel-bin`, verify that the same path resolves
to the newly built executable before claiming support for those scripts.
Keep the existing activation, confinement and resource limits throughout.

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
- A negative test proves the bootstrap driver fails if stage1 delegates to
  Cargo/Bazel or emits a direct-local action.

## Acceptance Criteria

- Bazel plus BuildBuddy is a documented, tested fast development path for
  building and testing Slug without repository-stored credentials.
- The Bazel graph covers all source and tests required by the bootstrapped
  binary and stays synchronized with the active Cargo workspace.
- Slug analyzes its own Bazel 9 graph without a bootstrap-only semantic path.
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

Existing checks cover parts of this contract.
Stage 10 compares ordinary Stage 4/6/8 graph results and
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

Cold public Build verifies the bound Action, Command, and complete Merkle
input tree in CAS before Execute, and verifies declared outputs on both
cold execution and retained replay. The two-stage runner independently
reads each reported Action and the selected Rustc parameter from CAS,
then checks the parameter against both typed Aquery projections.
The optional bounded post-Build Directory sample reports its unexplored
frontier. An exhaustive independent audit would verify every reachable
Command, Directory, Tree, and file through the verified Action and
ActionResult tables while each store is live. The sample does not establish
that coverage.

### Required comparator evidence

For each remaining 10.3 comparison, freeze its schema and reuse accepted Bazel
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
producers. Extend the existing checks for each demonstrated gap in a
bounded packet with code and fixture scope, validation and growth estimates.
Resolve remaining schema decisions within its review. A design-only handoff
is needed only for a new shared boundary under the orchestration skill.

## Historical evidence index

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
