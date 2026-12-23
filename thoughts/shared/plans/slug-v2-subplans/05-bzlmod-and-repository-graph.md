# Stage 5: Bzlmod and Repository Graph

## Scoped module-extension aggregates

Aggregate extension keys expose an explicit Slug-native `RootUsages` scope.
It selects usages by their declaring graph owner, retains the complete selected
graph and mappings as predecessor, and carries scope through every aggregate
key, result and observed child. Selection, validation and output use the same
ordered iterator. Default `AllSelected` remains unchanged, including refusal of
unsupported nonroot usages; this scope does not establish all-module parity.
Selected per-owner demand and evaluation remain independent of that aggregate.

## Ordered repository filesystem mutations

Loading replays real repository-rule Starlark through one typed Archive/Delete
stream. Core completes each operation on the same private invocation tree before
returning its verified digest or actual deletion Boolean. Owner, ordinal, combined
call index, full preceding effects and active nonce bind replay structurally.
Any nonempty filesystem transcript, including delete-only output, requires a
terminal realization and final actual manifest before immutable publication.

The shared command cap is 128 operations. Deletion additionally bounds each
invocation to 131072 visited entries, 4MiB cumulative relative path work without
refunds and depth 256, with 4MiB+64KiB scoped frontier credit. Failures and
cancellation discard the taken prefix. Known generated descendants are pruned
without granting unknown archive path observations. Linux writable generated
trees are admitted; root/external deletion, nonnormalized string paths, symlink
mixtures and execute/filesystem composition remain unsupported. Execute currently
owns a separate temporary tree and carries no filesystem output observations.

## Independent generated Label path boundary

WP885 admits module_ctx.path(Label) for an independent generated owner only
through its completed source-owned certificate, guarded canonical load route
and actual immutable materialization. Metadata rejects the same owner before
evaluation; selected seed owner must match. Existing BUILD/package lookup,
path namespace and writer/content contracts remain exact. Reciprocal, three-
owner and generated defining-.bzl cycles fail without partial effects/events.
The accepted manifest records45 focused gates and the default CLI's next
unsupported scratch_path.get_child frontier; no scratch I/O or full bootstrap
is inferred.

## Selected extension scratch/process decision

### Ordinary command checkpoint

The [installed O3 diagnostic](current-packet.md#current-result-and-next-checks)
authorizes locked Query and Generate and captures 903 entries. Separate
owner admission permits replay through the terminal certificate on the
same offline writer. Check the hub and 454 locked spokes, selected inputs,
watch digests and ordered warning batch before discard. The configured
check stops at the certified hub reservation. The hub permit allows
ordered File progress, provisional issuance and the CLI's direct
`defs.bzl` load. The registry permit also allows the pinned `platforms`
archive. Verify the root's fresh read in that generation. The host
permit continues through the selected host reservation, two ordered
writes and the automatic empty boundary. Require the configured root's
direct load and ordered constraints from the issued files. The toolchain
permit continues through the Rust hub's ordered files and the root's
wildcard registration. Check the same generation's BUILD and inventory.
The base registry permit adds the patched `rules_shell` archive. Verify
all three fresh shell rule reads and stop at the sole WinSDK reservation.
The WinSDK permit authenticates that built-in rule, advances only its
missing declared names and verifies two non-executable writes. Require
a fresh BUILD read and zero wildcard targets before discard. The C++
permit adds only the first `cc_configure_extension` repository. Verify
its declared switch, leased archive snapshot, single Template and
both registered targets. The shell permit checks the command's first
executable lookup before the BUILD write. Bind the fresh module load
and all five registration pairs to the issued files. The Apple permit
adds `apple_support` and its first extension repository. Verify the
source-bound BUILD copy and 36 macOS execution registrations. The
Protobuf and Java permit checks each archive separately. Verify both
Protobuf BUILD reads before admitting Java, then require Java's
toolchain BUILD in its own generation. The proxy permit continues through
the Java compatibility repository. Check both executable writes and
trace the generated module back to the original toolchain package.
The local JDK permit checks the 81 ordered calls and grants only ordinal
six. Require absent `JAVA_HOME`, both missing `javac` leaves and a nonmutating
negative `Exists` between the two writes. Bind the diagnostic to the
reserved root and check both registrations without analyzing `:jdk`.
The next test-only permit checks the 37 configuration packages in MODULE
order. Match each original BUILD read to the issued repository and check
the target and execution platforms separately. No permit covers a JDK
archive. Slug reads these declarations in Rust and must never embed or
launch a JVM to implement Bazel semantics.
Compiler discovery and toolchain selection remain open.

For `rules_python` 1.7.0, verify the [patched archive](../../../../tests/v2_oracle/fixtures/configured-cli-authentic/fixture.toml#L279-L307)
and both extension reads before advancing the declared environment name
and each dynamic name separately. Match the mapped wildcard, rule source
and complete owner request to the sole fresh Python hub reservation.
This permit ends before creating the workspace.
A separate test-only permit checks all hub arguments, three ordered
0644 writes and the automatic marker. Match the original BUILD read
and both direct loads. Compare the 30 declarations in source order,
keeping execution constraints distinct from target constraints. Stop
before acquiring any interpreter or granting the next repository.
The UV permit checks the separate `rules_python++uv` owner. Require
only defaults, one 0755 BUILD and the automatic marker. Match the
original package's single incompatible registration. No interpreter,
UV binary or compiler is needed.

For Kotlin, verify the patched 1.9.6 archive and the original package
reads. Match the default toolchain registration, four imports and five
ordered calls. Only the capabilities request at ordinal one may be
pending. The archive permit stops before granting any writer.
The capabilities permit checks WORKSPACE before one source snapshot
and three ordered templates. Require fresh reads of the issued module
and its importers. Verify the default toolchain without acquiring the
compiler or any sibling repository.

Verify the patched Swift 3.1.2 archive and its five extension sources.
Check the mapped local wildcard, all 11 imports and 15 calls. Keep
the selected and generated `rules_shell` aliases distinct. Stop at the
empty local configuration request before granting a writer.
The local Swift permit requires the installed environment, four missing
compiler paths and one executable BUILD. Check the three direct modules,
the Xcode implementation and 18 Apple registrations without running a
compiler or granting the next request.

The platforms BUILD needs the selected package_metadata archive
alongside path observations. Admit that exact combination only for this
profile. Verify both direct files and stop at the Python configuration
reservation with the three provider files still pending. The provider
permit checks the unused reservation, advances exactly five fresh paths
and verifies the three reads against that archive. Require the same
unissued reservation on recomputation.

The Python config permit authenticates the entire mixed request on
replay. Reserve only ordinal zero, then issue the selected rules_license
archive when the root asks again. Require both settings to be absent before
writing. Verify the five files and the automatic marker, then check the
original reads of the generated config and all nine platform modules.
Leave all 15 wheel archives untouched.

The path permit resumes with one fresh observation. Only complete,
fresh path requests may advance. Recheck the Python and platforms
reads before stopping. Authenticate the two unused implementation
reservations in the same transaction, including the Rust proxy and
hub and the C++ toolchain declaration. Grant neither workspace.

The pair permit uses a single ordinary dispatch and pins both fresh
reservations and their empty states. Require the earlier missing Host
parent for the guest HOME and no NETRC override. Reject any observations
below that parent. Match the complete request for archive operation zero
on the original Rust transcript and all 29 missing compiler names.
Stop before either advances.

The Rustc permit advances only operation zero on that mixed request.
Verify the full compressed input even on reuse. Match the initial state
structurally when the writer binds its physical root, then pin the new
record and its exact predecessor. Check the Clippy request against that
record. Keep the C++ transcript empty and the environment unchanged.

Only the installed diagnostic may retain up to three named inputs of
at most 8 KiB each during the final read-only scan. Require the exact
snapshot request, original scope and live sealed frame. Rehash before
use. Missing credit or evidence takes the ordinary charged path. An
explicit certificate takes precedence.

The six-archive permit repeats the mixed request check and recomputes
the root after each archive. Pin the source size and digest, operation
and preceding record at every step. At operation six check the exact
ordered file batch, including modes, the BUILD digest and absence of
`BAZEL_RUST_STDLIB_LINKFLAGS`. Stop before applying the files.

The file permit submits the complete request once. Require three
consecutive File records on the six pinned archive records, with the
offered bytes and modes and no new source attempts or transfers.
Recompute the root. Verify the exact nine-record realization, including
the final state and authored boundary, alongside the 29 pending C++
names. Stop before materialization or environment discovery.

The generation permit issues only that realization. Verify the original
request and all nine records, then check the provisional result against
the command's live native root. Require the exact generation path,
observation instance and source identity. Recompute and stop at the
first anchored `REPO.bazel` lookup with the same 29 C++ names pending.

The package permit verifies the generation root, the absence of
`REPO.bazel` and `.bazelignore`, and the generated BUILD mode and bytes.
Check each fresh singleton and its continuation against the generation.
Pass the full mixed request to the path observer. Recompute after each
observation. Stop before the first glob reads `bin`. Keep all 29 C++
names pending.

The glob permit resolves `bin` and both BUILD markers with metadata
continuations, then observes the bare directory listing. Compare all
ten regular files to the sealed state. Require the original transaction
to confirm `NoPackage` and the same listing without additional input.
Stop at the fresh `lib` lookup with the C++ environment unchanged.

The library permit checks the remaining `rustc_lib` patterns. Require
the same transaction to confirm each package boundary, the missing
`codegen-backends` directory and both listings. Reuse the target
listing for `*.so*` and `*.rmeta`. Independently verify all six paths
with Loading's matcher. Stop before the first `rust-lld` lookup.

The targets permit finishes the Rust tools package. Verify the linker
boundary and data, literal objcopy metadata and empty recursive listing.
Require all 37 observations in the original package inventory. Compare
the five ordered glob calls, expanded paths, toolchain links and 16
loaded declarations. Stop before serving the next request.

The compiler inputs permit verifies the 29 missing names and resolves
all nine Unix configuration labels against the original `rules_cc` archive.
Use the existing source snapshot for both ordered symlinks. Verify the
executable probe file, both workspace histories and the Rust package.
Stop at the first complete compiler request without starting a process.

The first compiler probe permit pins the full environment before
discovery. Only index 3 may run. Require one successful GCC result,
unchanged entries and source bindings on the Process successor, and
the same two toolchain histories. Verify the second request against
that successor and stop before dispatch. The two calls come from
`unix_cc_configure.bzl` lines 333 and 377 of `rules_cc` 0.2.17.

The compiler tools permit adds a fresh result at index 4. Preserve
both probes and their distinct predecessors. Check the 12 tool searches
in order against the original Host observations. Verify executable
targets through symlinks and require actual misses before fallback.
Stop at the first anchored stat of `validate_static_library.sh.tpl`.

Locked archive acquisition checks the live offline command scope before
and after I/O. The daemon retains its separate lifetime checks.

The protected 54 s run reaches `WorkDeadline` after two writer handoffs and
24 source attempts. The graph starts 784 computations with 399 singleton path
Needs and 148 batched path Needs. Fresh replay keeps its source observations
and events. The isolated 8 MiB memo records 663 exact certificate hits and
5,332,511 peak charged bytes. The two-owner Bazel 9.2 comparisons and late Host
rollback pass. Full graph acceptance remains open.
The opt-in O3 correctness image uses a fixed 1,200 s work clock. The fixture
verifies 565 objects including the bundled Cargo lock and Bazel canonical IDs.
Offline Bazel returns the exact label. Slug reaches terminal effect selection
at about 623 s. The repeat identifies the underlying published-value visit
limit on `ConfiguredNodeAnalysisObservationKey`. Its unretained transient
value prevents strict closure selection. The narrower `starlark_syntax`
query reproduces it in Args 1 of action 0 for the libc build script.
[Earlier receipt][ordinary-checkpoint]

Evaluate the demanded extension with its observed inputs and emit a typed
Need at the first unfinished scratch operation. Bzlmod binds the full extension
identity, request and writer lease, operation index and exact predecessor.
Core serves the Need on a confined command-owned scratch root after draining
the DICE attempt. Exact replay completes ordinary repository declarations and
events. Retire scratch on completion, refusal or cancellation.

Loading retains exact per-owner replay under a tracked stage and command
origin. Core drains each claim and resumes the original query on its writer.
The writer owns and retires retained native bases.
The O3 handoff fixture revokes the old scope, rebinds the exact predecessor,
reads two certified archive leaves, and publishes `81:71` in configured query.
The protected O3 two-owner query and cquery replay three native launches
and match Bazel 9.2 labels, generated values and once-only prints. Both
refuse an equal-length watched input edit and retain the accepted snapshot.
Configured terminal and Execute preparation selection verify ordered live and
persistent root completions in the same DICE context.
The selected terminal source certificate rejects a same-length watched Host
edit after configured labels are computed and preserves the accepted snapshot.

Pinned Bazel 9.2 defines exact operation order, Path and file behavior, and
observable process results. Scratch spelling, quotas and lease identity are
Slug-native. Networking, repin and cross-command process replay stay deferred.
The [private handoff][ordinary-handoff] and [terminal replay][ordinary-terminal]
proofs cover private callers. The installed self-cquery gate requires both
locked launches and the full configured closure in one command.

The setup helper transfers its attached root and detached clone, then exits
before rooted File and Download replay. The setup-only tmpfs is noexec and
enforces 128 MiB and 4096 inode units. The workspace bank allows two live
volumes and holds backing and FD credit through release.

[Pinned extension downloads](wp1225-selected-download-distdir-2026-11-30.json)
use the command's ordered distdirs before transport. The authentic Linux root
uses the musl generator and GNU nightly-2025-09-14 Cargo and rustc. Both GNU
binaries name `/lib64/ld-linux-x86-64.so.2` and `$ORIGIN/../lib`. The locked
query needs their certified loader and runtime files, including the Host
`/lib64` alias. [Verified downloads][download-owner] reserve workspace scratch
payload bytes before allocation and hold credit through the final epoch or
scratch reference. Core uses the command Source scope for acquisition. Its
16 MiB temporary bank fits the pinned 19,234,336-byte generator.

[Exact runtime files][runtime-file] cover the installed loader through the
normal profile and retained view. The host's `/usr/lib64` tree has 3,973,063,981
regular-file bytes, above the 2 GiB image limit. Exact Host declarations bind
one nofollow file and its parent descriptor. Sparse guest parents own no
sibling or listing facts. [Exact runtime aliases][runtime-alias] retain the
literal link and its nofollow frontier. The bounded resolver follows declared
runtime paths and applies parent components after link expansion. This
certifies `/lib64/ld-linux-x86-64.so.2` through the original Host alias.
The [startup asset check][runtime-assets] binds the loaded Host libraries,
the loader cache bytes and the exact missing preload path. A missing leaf
retains the parent and nofollow observation without creating staging storage.
New preparation rechecks absence. Retained views use their captured outcome.
The [runtime volume][runtime-volume] joins the exact scratch invocation's
user namespace and streams certified readonly files, including the generator,
into a separate tmpfs. A no-payload helper remounts the superblock readonly,
attests both old and new descriptors, and reaps before export. A second
setup-only helper mounts writable scratch beneath the sealed runtime, overlays
the certified executables at their original paths and pivots off the scaffold.
The recursive lease retains both backings after reap. Native O3 checks cover
the real loader alias, writable scratch, generator EROFS and refusal of another
scratch namespace. [Paired workspace][selected-workspace].

Ordinary production activation remains open.

[ordinary-checkpoint]: wp1225-generated-route-diagnostic-2026-11-30.json
[ordinary-handoff]: wp1225-selected-command-handoff-2026-11-30.json
[ordinary-terminal]: wp1225-selected-terminal-publication-2026-11-30.json
[download-owner]: wp1225-selected-download-retention-2026-11-30.json
[scratch-volume]: wp1225-selected-scratch-volume-2026-11-30.json
[runtime-file]: wp1225-runtime-file-leaf-2026-11-30.json
[runtime-alias]: wp1225-runtime-alias-2026-11-30.json
[runtime-assets]: wp1225-runtime-startup-assets-2026-11-30.json
[runtime-volume]: wp1225-selected-runtime-volume-2026-11-30.json
[selected-workspace]: wp1225-selected-workspace-2026-11-30.json
[selected-trace]: wp1225-selected-trace-admission-2026-11-30.json
[selected-trace-guard]: wp1225-selected-trace-guard-2026-11-30.json
[kernel-writers]: wp1225-selected-kernel-writers-2026-11-30.json
[robust-futex]: wp1225-selected-robust-futex-2026-11-30.json
[parked-robust]: wp1225-selected-parked-robust-2026-11-30.json
[broker-open]: wp1225-selected-interpreters-2026-11-30.json
[selected-execute]: wp1225-selected-execute-2026-11-30.json
[scratch-capture]: wp1225-selected-scratch-capture-2026-11-30.json
[scratch-namespace]: wp1225-scratch-namespace-2026-11-30.json
[selected-dynamic]: wp1225-selected-dynamic-2026-11-30.json
[selected-path-stat]: wp1225-selected-path-stat-2026-11-30.json
[selected-executable-link]: wp1225-selected-executable-link-2026-11-30.json
[selected-proc-maps]: wp1225-selected-proc-maps-2026-11-30.json
[selected-label-cargo]: wp1225-selected-label-cargo-2026-11-30.json
[selected-descendant]: wp1225-selected-descendant-2026-11-30.json
[selected-pipe-drain]: wp1225-selected-pipe-drain-2026-11-30.json
[selected-generator-io]: wp1225-selected-generator-io-2026-11-30.json
[selected-readlink]: wp1225-selected-readlink-2026-11-30.json
[selected-kernel-leaves]: wp1225-selected-kernel-leaves-2026-11-30.json
[selected-pthread]: wp1225-selected-pthread-2026-11-30.json
[selected-generator-stat]: wp1225-selected-generator-stat-2026-11-30.json

WP886 audits the next consumer rather than admitting only its lexical method.
Rules_rust0.73.0 release SHA256
`2d0c8b967b619d5717be8210f52a24c5aa624e3229a38dc4071712db1dd522f2`
matches the requested descriptor retained by WP885. An exact existing cached
archive was streamed/verified after the single16MiB network acquisition hit
its cap; no retry or cap increase. Selected51 MODULE/.bzl files697959bytes
and49 Rust source files757305bytes were hashed independently. These are
authenticated static branches, not execution beyond the observed get_child.

The demanded closure in extensions.bzl576–766 is scratch config/splicing
writes, branch selection, query/generate execution, sidecar reads/string watches,
hub/subpackage/per-crate reads and repository declarations. Root MODULE.bazel
provides both lockfiles, but environment can force repin. generate_utils.bzl
363–436 queries a present lock unless repin was requested; a nonzero query
errors rather than implicitly repinning. query.rs39–91/lockfile.rs60–110 read
lock/config/manifest bytes and run cargo/rustc --version. lockfile.rs174–205
forwards HOME/HOMEDRIVE/PATHEXT/NIX_LD/NIX_LD_LIBRARY_PATH to those children.
generate.rs133–167 renders directly from a present lock when repin is false;
its generated files and three JSON sidecars are real process outputs. Repin
adds Cargo resolution/network and possible workspace lockfile writes. The
actual root branch/query result remains unproved.

The authenticated executable must own compiled package-version, serialization
and bundled template bytes. Authenticating Rust control flow alone does not
prove that downloaded binary's build identity; a native algorithm/rendering
port would need those version/template/serialization inputs pinned separately.

Bazel9.2 at8220c6198837d5c13d53fea211cf3282aa12408a is the authority:
StarlarkPath.java139–155 joins multiple child strings before normalization;
BaseExternalContext.file1443–1501 overwrites scratch files with explicit bytes
and executable mode; read's auto-watch skips self-watch while explicit yes
rejects it (1580–1644); execute1938–2077 merges
inherited environment with set/remove overrides and captures code/streams.
ModuleExtensionContext99–103 deletes scratch on completion/restart/error after
BaseExternalContext226–245 drains async work. Public PathTest49–55 and
RepositoryContextTest259–308/354–361 supply lexical/file/read themes; the named
module-extension tests do not establish process/output-capture lifecycle.

Current ScratchPath relative spelling plus opaque Arc validates invocation
ownership only. Selected download owns verified shared bytes, not a staged
scratch file. Label paths own observed namespace/location, not implicit file
content. The separate repository execute owner includes a repository ordinal,
admits only confined GCC probes and returns no generated output tree; a module
invocation must never impersonate that owner. Duplicate-path rejection in a
repository file plan must not replace scratch overwrite semantics.

Ordinary Pure(Observation)Key remains the completed invocation owner. A separate
guarded HostSelectedExtensionScratchPrefixKey shares its actual lower preparation
and owns the first-process source checkpoint without computing a waiting outer
PureOwner. Later process checkpoints still require genuine prior results.
A distinct SelectedExtensionProcess epoch/verifier/used-footprint family binds
full extension definition/usage, contiguous outer call index, ordered prior
scratch ops/tree, typed source/tool/runtime certificates, exact argv/cwd and
immutable inherited environment plus set/remove/absence. Source-order file and
verified-download writes overwrite; restart reconstructs from empty scratch.
Normal Need drops heap/transaction, native fulfillment injects an authorized
immutable record and replay matches the complete descriptor. Ordinary nonzero
captures its real code/streams/full post-tree; missing/error reads are facts of
that tree. Timeout/cancel/capture/oversize failures yield no reusable record.
Initial finite timeout policy admits only the default requested600s; reject
nondefault/env-derived timeout overrides before launch. A separate30s native
safety stop yields an invalid operational resource/profile failure, no code256
or reusable after-tree. Requested-timeout ABI remains deferred; cleanup proof
for the safety stop cannot prove Bazel timeout-result parity.
No lock spans compute, fake repo ordinal, command cache or global semantic store.

The closed sandbox uses owned stable /__slug_module scratch/cwd as an explicit
Slug-native profile fact. All observable config/argv/env/path strings bind that
spelling structurally; source Label absolute spellings retain their namespace.
Private staging roots cannot become identity. Complete post-tree covers dynamic
files, empty dirs, mode changes/deletions; descriptor-relative no-follow capture
occurs only after children/writers drain. Dynamic source string watches use
normal namespace-aware resolution/digest Needs. Progress/quiet messages remain
request-local with retry suppression; no failed attempt publishes repos/events.

Two native prerequisites remain before this profile can execute:

1. Streamed closed input/runtime image certificate with exact producer/observed
   content/modes, source/tool trees, ELF interpreter/dependency/search metadata,
   explicit loader/asset catalog and fail-closed unknown-access attribution.
   Materialization source identity/root alone is insufficient; ELF DT_NEEDED
   cannot certify dlopen/constructor/HOME/loader assets. No untracked /usr bind,
   silent env clearing or empty HOME substitute. A bounded certified runtime-only
   alias graph needs all link/ancestor/target facts and containment; it does not
   admit general Starlark source/output symlink methods. Full inherited env identity
   does not itself certify env-selected files. External HOME/NIX/nonisolated
   CARGO_HOME paths need certificates or explicit refusal. Any CARGO_BAZEL_DEBUG
   presence enables clocked logging (authenticated cli.rs68/87/97); initial
   finite profile refuses it rather than caching nondeterministic logs.
2. Consume the initialized scratch lease in confined execution and retain
   its mount/root-directory capability through child join, complete capture
   and release. The setup proof covers allocation, seeding and quotas. Payload
   attachment, writable output capture and cleanup still need proof.

These prerequisites have separate native ownership from semantic certificates;
no executable profile/root branch/bootstrap success is accepted by the design.
Query + locked generate remains the required cohesive consumer. Query mismatch
is real failure; repin/splice/network/resolution/workspace writes and later
imported repository materialization stay deferred. General scratch/source symlink methods and
non-ASCII byte parity stay deferred; one normalized child is not full get_child.

The selected proposed policy is keyed and Slug-native:4 outer calls,8192
semantic ops,4096 tree entries,depth32,path4096bytes,32MiB/file,1MiB/stream and
4MiB cumulative ordered descriptor-string bytes per owner. Deterministic128MiB
owner byte admission sums every write/download occurrence, complete post-tree
and stream, even identical/shared bytes. This supersedes64MiB before acceptance:
three possible32MiB generator occurrences alone need96MiB. It is not a user
ceiling increase or measured root-fit claim. Warm reuse cannot alter admission.
Input/runtime image ceilings are32768 entries,depth32,2GiB streamed data,
512MiB/file,4MiB descriptor/path data; env1024 entries/256KiB and argv4096
entries/256KiB. Separate preparation60s/native30s/owned cleanup3s budgets are
proposed policy limits, not measured runtime readiness or user ceilings.

Separately, workspace process-owned live payloads have256MiB credit and owned
shared descriptors/strings/fixed records/header/capacity/zero-length-blob overhead
have64MiB credit. RAII reservations survive with actual shared allocations,
including historical DICE values, previous accepted/restore and provisional
states. Lease/epoch drop never proves retirement. Held history may refuse new
admission; physical ResourceLimit propagates through invalid/incomplete state,
never a cached Complete semantic error. No raw payload/descriptor escape can
return credit early. Borrowed download pins are conservatively charged for
process lifetime; raw existing download/tool/other DICE-engine storage is outside
this claim. Neither these credits nor scratch quotas prove total daemon RSS.

Use Arc/Dupe/Allocative and compact deterministic utilities; share unchanged
payloads/tree blocks, retain no evaluator heap and introduce no donor runtime.
Tool/runtime images use streamed disk capture with64KiB buffers and bounded
manifest descriptors, not full toolchain bytes in RAM. Equality compares full
semantic bytes/modes/order; credit/lease/allocation identity never replaces it.
[Stage9](./09-v1-extraction-ledger.md) owns this proposed reuse disposition.

Implementation must use cohesive new Bzlmod selected-extension scratch/process
and input-certificate modules, Loading module_extension scratch context/driver,
Core runtime input-image/scratch-lease/process/capture modules and focused owner
+ lifecycle tests; large existing module_extension.rs/runtime/dice.rs/
source_preparation.rs receive only registration/Need/dispatch/injection deltas.
The next bounded prerequisite outcome is an actual certified input-image/native
lease capability, with independent design review inside implementation; never
activate get_child/file/execute without the complete consumer/lifecycle gates.

Required proof before actual-root replay: genuine input-consuming execution and
dynamic output reads, A/B/A source/tool/runtime/env/mode/order/cwd/spelling,
foreign owner/epoch/prefix refusal, real query mismatch/unsupported repin,
complete overwrite/delete/missing/nonzero/error tree, watched source transitions,
Need/timeout/cancel/restore/concurrent isolation and atomic publication. Native
prerequisites need unknown-access attribution, hard many-file quota, retained-FD
capture after join and streamed large-input bounded RAM gates. Payload history
and empty-payload/large-descriptor history must hold credit until actual Drop;
sharing affects physical cost but never semantic occurrence caps. Normal portable
pinned-source oracle provenance and direct Bzlmod/Loading/Core/CLI checks are
future implementation gates. WP887 design/source review activates none of them.

## Observed source-image prerequisite

WP888 implements the declared source-tree part of prerequisite1 above. An
ordinary Workspace DICE key produces a namespace/anchor/subtree/policy-bound
certificate from charged scoped Needs; Core authorizes the actual workspace or
exact current immutable request/result/root/session before first observation.
The private normal-compute bridge selects current reachable evidence, drops and
drains transactions, streams64KiB buffers into a private image, revalidates the
complete source frontier, then restores/discards its transient command. It
publishes no process state and admits no get_child/file/execute methods.

Workspace-owned64MiB descriptor credit survives paths, Needs, results and old
DICE history until actual last Drop. Separate2GiB live-image credit covers staged
regular-file logical bytes through last image Drop, not physical disk allocation
or total RSS. Exact content/mode/path/namespace equality excludes credit and
private staging identity; wrapper equality conservatively includes freshness.
Linux descriptor-relative nofollow access bounds allocation before directory/
link reads, and bounded same-root aliases refuse literal parent components.
Sequential POSIX parent-after-link expansion remains unsupported.

The60s deadline bounds DICE attempts and image callbacks; materialization progress,
blocking syscalls, idle drain and restore cleanup retain their existing owners.
Complete ELF/loader/assets catalog and unknown-access attribution, quota-backed
scratch and cohesive query/locked-generate activation remain required. This
declared source image is not complete ToolRuntimeClosure or bootstrap/RSS proof.
Independent FINAL ACCEPT:36 Workspace and22 Core image gates pass, plus39
protected controls. Two unchanged socket-fixture controls are EPERM-blocked;
affected-owner all-target/default CLI compile passes. Optional CLI integration
compilation retains an unchanged baseline type mismatch. Packet receipt owns
exact selectors and measured preparation/runtime evidence.

## Conditional native backend and runtime fact ownership

WP889 accepts source-design only: a Rust-native namespace keeper, private tmpfs
and retained root FD, closed certified RO images, and parent ptrace mediation
of a finite Linux x86_64 ABI. Runtime execution remains unsupported here.
Both actual TRACEME and own-child SEIZE return EPERM. NEWUSER/NEWNS, private
propagation and a64KiB/32-inode tmpfs mount succeed; cross-process SCM_RIGHTS
retains its root FD after helper exit. Seed creation returns EOVERFLOW without
identity mappings, so neither quota loop runs and retained file data is unproved.
Upstream v6.12 credential checks support a mapping-related inference, not exact
vendor7.2.7 attribution. No mapping writes or privilege retries occurred.

The mapped native host now supports TRACEME after capability retirement.
A bounded task table pairs each kernel birth with its initial stop and decodes
native syscall entry and exit records. The O3 fixture observes fork, clone
and vfork before file creation, verifies exec and drains the denied group.
[Native trace receipt][selected-trace].

The guarded tracer owns the stopped entry and holds one resume slot through
the kernel stop. A narrowly typed private futex wait can overlap. The shared-VM
fixture proves that a sibling stays stopped while openat uses the inspected
pathname, then sees the sibling's mutation on the next guarded access.
[Trace guard receipt][selected-trace-guard].

The trace guard attributes clear-TID and rseq ranges to address spaces through
raw fork, matched clone and exec. It refuses overlapping pathname bytes,
untraced clone flags, shared mappings and known asynchronous writer entry
points. A sibling robust-list registration requires proof of its indirect
targets. Native checks cover overlapping clone and set_tid_address ranges,
a disjoint range and sticky refusal. [Kernel writer receipt][kernel-writers].

For openat, stopped robust-list owners are re-attested before walking native
links and the pending operation. Aligned owner-death stores cannot forge the
metadata that survives the checks. Direct writes and robust targets must be
disjoint from list metadata and pathname bytes. Native empty and nonempty lists
pass. Overlaps and cycles refuse. [Robust futex receipt][robust-futex].

An untimed private futex waiter can coexist with guarded openat. PID 1 reads
the exact inactive syscall and exit flag from one pinned proc task directory
before checking robust targets. A single wake completes the original wait.
An overlapping pending target and an exited waiter refuse.
[Parked futex receipt][parked-robust].

The installed worker retains both mounts and brokers only the distinct
PT_INTERP paths from verified selected ELF metadata. After pivot and
privilege retirement, PID 1 compares each returned executable's identity with
its rooted lookup. Acceptance requires all replies, channel EOF and actual
reap. An undeclared alias fails even when the canonical loader exists. The
private sequenced channel also passed separate native seccomp delivery checks.
[Interpreter receipt][broker-open].

The installed selected runner projects the observed scratch call. PID 1 enters
the guest cwd and verifies the sealed generator overlay's identity, then permits
one descriptor-bound exec. Its finite syscall policy brokers immutable reads.
Normal nonzero status and both streams are retained after namespace reap.
Unowned reads and a second exec refuse and reap the attempt.
[Selected execute receipt][selected-execute].

PID 1 brokers regular-file opens beneath pinned scratch and cwd directories.
The injected file alone grants write authority. Mount crossings refuse sealed
overlay writes. The owner captures all scratch names, modes and regular bytes
after reap and rechecks metadata. Streaming comparison with certified content
and mode lets the capture retain the shared sealed bytes. The installed
fixture covers overwrite, creation, mode change and exact EEXIST.
[Scratch capture receipt][scratch-capture].

PID 1 brokers mkdir, unlink, rmdir and rename through pinned scratch parents.
Both rename operands are checked before lookup can return an ordinary errno.
The sealed overlay paths, cwd and their ancestors are protected from deletion
and movement. The tracer correlates the pending notification before applying an
operation and checks the actual syscall exit. Reaped capture preserves new
directories, renamed bytes and absence of deleted names.
[Scratch namespace receipt][scratch-namespace].

The installed runner starts a GNU-loaded program. PID 1 checks access on a
certified descriptor or returns the certified absence errno. An undeclared
`/etc/ld.so.preload` refuses startup. Pathname `newfstatat` with flags zero uses
the same certificate and copies one native stat through a live, correlated
notification. A writer conflict or short copy invalidates the run.
[GNU startup][selected-dynamic] and [pathname metadata][selected-path-stat].

The tracer uses its private proc pin to confirm the launched task's executable
link against the sealed guest path. Only the matching `readlink` or `readlinkat`
text is returned. Cargo's Rust stack guard also reads `/proc/self/maps` via
glibc `pthread_getattr_np`. [Executable link receipt][selected-executable-link].

The selected broker opens the traced task's read-only `maps` entry on the
private proc pin. The runtime catalogue reserves `/proc` for process facts.
Finite zero-time poll, self affinity and alternate-stack calls let GNU Rust
reach `main`. Foreign and writable map opens refuse.
[Rust startup receipt][selected-proc-maps].

The sealed Label program retains its source-tree spelling through descriptor
launch. Pinned `cargo --version` consumes marker-owned `$ORIGIN` search and
command-owned config. A `bin`-only Label or uncertified root config search
refuses. Descriptor `statx` and bounded process-local calls cover startup.
Native droppable mappings retain writer exclusions through birth, unmap and
fixed replacement. [Cargo startup receipt][selected-label-cargo].

Exact vfork-style clone admits one certified Label child on inherited streams.
The guarded exec binds its role and sealed inode, then confirms the kernel
executable link. The parent awaits child exit and consumes the exact wait4 PID
before another birth. The upstream generator uses pipes and blocking poll for
its versions. [Cargo descendant receipt][selected-descendant].

The runner tracks actual CLOEXEC pipe ends, child stdio duplication and wait
status. Owned pipe waits overlap only across isolated address spaces. The
installed check captures pinned Cargo and drains 256 KiB per stream.
[Pipe drain receipt][selected-pipe-drain].

Both open ABIs resolve the stopped pathname. Null stdin borrows only the
launcher's read-only device. FIONBIO changes owned read pipes. Bounded
getrandom and kernel-placed remapping cover the generator's allocator calls.
Tracked writer pages refuse remapping. The installed generator reaches child
readlink. Host rustc probes `/etc/malloc.conf` and starts a thread.
[Generator I/O receipt][selected-generator-io].

The broker checks sealed final symlink identity and literal text. The tracer
returns the bounded literal or a certified errno. The same writer guard for
remap covers discard, free and guard page advice. With certified
`/etc/malloc.conf` absence the pinned generator reaches Rustc's overcommit
setting. Kernel setting reads need byte bounds independent of inode size.
[Link and memory advice receipt][selected-readlink].

The private proc pin opens task statm and the overcommit setting. The broker
attests the sysfs root and opens one hugepage setting. Both issue read-only
leaf FDs. Kernel reads supply bytes independently of inode size.
`F_SETFL` changes only `O_NONBLOCK` on owned pipe ends. The pinned query
reaches `clone3`. Thread birth needs argument and writer checks, a shared FD
table, and retirement before the parent can publish.
[Kernel reads receipt][selected-kernel-leaves].

The tracer checks the pinned pthread `clone3` arguments and confirms new TIDs
from the event and syscall result. Threads share one descriptor table. Parked
pipe reads retain their writer ranges through syscall exit. Kernel group exit
retires the workers before the leader can complete. The installed locked query
passes. Two host generation runs produced the same 679 files.
[Locked generator query receipt][selected-pthread].

Legacy `stat` shares the guarded `newfstatat` metadata path. Installed locked
generation exits zero and matches every expected host file byte for byte.
[Locked generation receipt][selected-generator-stat].

The reaped workspace charges the exact exit status, streams and full tree to
an immutable command record. Linked scratch segments preserve Path lineage,
cumulative quotas, modes and deletions. Loading re-observes each preceding
checkpoint before replay. Staging preserves captured permissions and restores
cleanup access on retirement.
[Capture](wp1225-selected-process-result-2026-11-30.json),
[reconstruction](wp1225-selected-sequential-scratch-2026-11-30.json),
[Loading replay](wp1225-selected-loading-replay-2026-11-30.json).

Completed replay returns the ordinary Pure owner receipt through the existing
repository certificate, query and materializer. The installed probe publishes
one immutable generated file and one completion print after two real processes.
An incomplete, revoked or cancelled replay cannot publish.
[Terminal publication receipt](wp1225-selected-terminal-publication-2026-11-30.json).

An explicitly scoped private query can request the first process through the
ordinary Pure owner. Loading shares the bounded prefix with Bzlmod's transient
Need. Core checks scope, owner, policy, ordinal and resource bank, drains the
DICE attempt, then restores accepted inputs before returning the handoff.
[Command handoff receipt](wp1225-selected-command-handoff-2026-11-30.json).

The private checkpoint carries its original request and command Source scope.
Native preparation re-observes the full Loading checkpoint before capture.
The original scope covers download and registry acquisition across provisional
restores. The budgeted image retains that scope and installation verifies its
identity. A changed watch invalidates the handoff even when the scratch
transcript matches. General execution remains Disabled.
[Command preparation receipt](wp1225-selected-command-preparation-2026-11-30.json).

The pinned Slug workspace reaches the 12-argument locked Query. Its Cargo and
rustc spellings bind the provisional tool repository, so Query and preparation
share one repository session. They release the DICE attempt before capture and
refresh observations after repository mutations. Issued Label paths retain
derivation lineage and qualify as file inputs when passed to execute or
rendered as Starlark text. The pinned Query prepares the lockfile, manifest
and Cargo config while retaining the lexical host-tools marker.
[Pinned Query inputs receipt](wp1225-pinned-query-inputs-2026-11-30.json).

Combined source observation preflights one partition and retains its
descriptor credit through the final comparison or merge. The genuine Query
prepares the GNU runtime and reaches confinement within the existing bank.
An explicit scratch `HOME` moves the version probe past `getuid`.
[Runtime receipt](wp1225-pinned-query-runtime-2026-11-30.json).

Pathname metadata calls with a null pathname return `EFAULT` through the
existing matched notification. Named paths still require authorization.
The original pinned Query exits zero with separate owner discovery. The
run including discovery initially reached the 27-second work deadline.
[Null metadata receipt](wp1225-pinned-query-null-stat-2026-11-30.json).

Before capture, the complete data or runtime epoch can serve the included
tool and runtime observations after equality and coverage checks. Each
authority and post-capture freshness check still runs. The genuine Query
exits zero on its original clock and yields an authorized replay record.
[Original clock receipt](wp1225-pinned-query-original-clock-2026-11-30.json).

The next private process retains the repository session and original clock.
It revokes the prior tool proofs, shares a private staging parent and merges
issued Label observations once. Speculative `report_progress` returns None.
The pinned replay reaches Generate namespace preparation, which still refuses.
[Replay receipt](wp1225-pinned-query-replay-session-2026-11-30.json).

Each retained tool, runtime and issued-Label frontier merges once. A derived
Label parent can use the sparse directory already formed by same-origin inputs.
The pinned Generate input namespace composes and passes native freshness checks.
Capture reaches the original work deadline.
[Generate inputs receipt](wp1225-pinned-generate-inputs-2026-11-30.json).

One covering frontier verifies all captured families. Tool ELF reads share
the same current image proof, and an unchanged sealed tool image survives
replay after fresh verification. Generate launches on the original clock.
[Preparation receipt](wp1225-pinned-generate-preparation-2026-11-30.json).

Terminal replay retains the source session. The generated path watch reuses
its issued Label, and the lockfile read matches the prior certified digest.
The wakeup candidate publishes the pinned hub with 222 byte-identical files.
[Publication receipt](wp1225-pinned-publication-2026-11-30.json).
Query retains the canonical route for a literal foreign alias actual.
The pinned hub lists 219 aliases on the original clock.
[Alias query receipt](wp1225-generated-alias-query-2026-11-30.json).
Image descriptors verify the retained archive quota after contraction.
The General diagnostic proceeds through Query and stops at the write cap
during Generate setup. [Archive image receipt](wp1225-frozen-archive-image-2026-11-30.json).

External writers, other wait/syscall shapes, finite FD/ABI coverage and
irreversible denial attribution remain required. Kernel restarts refuse.
Preown PT_INTERP loader facts. Declared missing observations retain their
real errno. Unowned access invalidates the attempt even if a child handles
denial. Seccomp inspect+CONTINUE cannot authorize mutable pathnames.

Select max2 workspace128MiB scratch leases with4096 inodes including root. Retain
keeper/root capability and slot through all writer/descendant drain, complete
capture, teardown and actual reap. Failed3s cleanup retains a runtime-owned
quarantined lease; it cannot release authority early or promise a D-state reap.
Tmpfs data pages/inodes are separate resources, not total RSS or descriptor credit.
Select a certified sealed RO generator overlay at its original scratch spelling
and ordered prefix, immutable throughout the full child/descendant run with no
writable aliases/FDs/maps. This supersedes admission-only writable execution.
Overlay/prefix consistency and visible post-tree capture remain mandatory gates.

### Bounded observed ELF metadata prerequisite

WP890 adds normal Workspace ObservedElfMetadataKey over a directory image key,
charged exact regular-file member and semantic ELF policy. It derives digest
from the normal image producer, emits a scoped metadata Need and validates raw
facts in normal DICE. Core's actual workspace/immutable request/result/root/
session factory and separately image-derived exact allowance authorize I/O.
Generic image/source capability cannot authorize ELF metadata. Full current
reachable image+ELF frontier and repository request are checked; transactions
are dropped/drained before final source verification and transient discard/restore.

The Slug-native finite syntax is ELF64 little-endian x86_64 ET_EXEC/ET_DYN,
SystemV0/Linux3 OSABI version0/current ELF versions. Checked program headers,
PT_INTERP/PT_DYNAMIC and ordered raw dynamic controls plus exact NEEDED/SONAME/
RPATH/RUNPATH literals are facts, not loader/closure admission. Ambiguous load
mapping, including partial overlap, is refused. Limits are 1024 program headers,
8192 dynamic entries/proof spans, 4096 bytes/string including NUL, 1MiB original
proof occurrences and 1MiB deterministic decoded fact/record bytes. Physical
allocation capacities/headers/replacement peaks use existing 64MiB workspace
image descriptor credit, independent of semantic admission.

Every parser read saves bounded proof bytes, including read-ahead and NUL.
Overlap-consistent normalized union is compared during the same opened file's
complete 64KiB-stream SHA256 pass; wrong proof fails even if final digest matches.
Expected size/digest and full source frontier must authenticate success and
malformed/unsupported/keyed-limit refusals alike. Race, foreign authority,
I/O/EINTR, cancel and workspace exhaustion produce no reusable facts. Shared
Arc/Dupe/Allocative facts/Need/current-demand guards and DICE history retain
credits through actual last Drop; authenticated rejection retires discarded
partial-fact scratch and retains only the small enum block. No tool payload is
retained or staged by metadata observation. No lock spans compute/new dependency.

### Normal selected Label source producer

WP892 implements the Label-source part of the source-authority contract below.
SelectedLabelSourceKey consumes a credited immutable origin (actual normal Root/
External route and full CanonicalLabel including mapping identity), semantic
image/selection policy and ordered Parent/Child transcript. The original Label
parent fixes the image tree; lexical display may leave it, but source consumption
refuses escape. Limits are 64 transforms, 4096 UTF8 path bytes and 4MiB deterministic
occurrences, independently of physical sharing. The normal Label/package and
current materialization dependencies own selection and its complete frontier;
this producer creates selectors, never file-content or native IO authority.

Loading prepares lineage only from its genuine normal Label path producer. Shared
ready handles retain origins through lexical operations and replay; swallowed
budget/operation errors remain sticky and invalid through both PureOwner families.
New graph nodes preserve full structural identities in the exact live context.
Canonical Label clone capacity (including mapping IDs), child/transform/ready
buffers, path normalization peaks and new shared headers retain actual workspace
64MiB descriptor credit through last Drop and DICE history. Existing ordinary
Label-key/route/request allocations keep their established owners; no payload is
copied and no global cache/interner or compute-spanning lock is introduced.

The private native bridge recomputes the guarded normal source key and declares
its exact image/ELF member before Needs. A borrowed allocation-free source-kind
preflight refuses all External Local/builtin native access. Workspace or exact
current immutable request/result/root/session factories still authorize every
read. Label reachability includes only unscoped paths or validation paths for the
exact selected repository request. A credited opaque empty capture stage is
created before source observations and retained through Needs, avoiding mutation
of observed host ancestors after computation. Reachable Label+image+ELF frontiers
and the repository request are checked;
transactions drop and workers drain before provisional capture/full final source
reobservation. Stale Label metadata outside the captured subtree rejects promotion,
releases provisional disk credit and discards/restores through the existing owner.
Generic paths, completed facts and foreign budgets cannot authorize source access.

Acceptance:14 Bzlmod,40 Loading and84 Core exact selected gates pass (including
39 prior image/ELF and39 protected controls); owner all-target/default CLI compile,
format/plan/archive/diff and independent FINAL ACCEPT pass. Actual stale BUILD
outside the image rejects promotion; foreign empty stage refuses before callback
and drops its4352 credit/storage. The current manifest retains compact receipts.

Actual selected host-tools/runtime roots, raw runtime-policy integration,
complete namespace facets and finite mediator/quota
remain prerequisites for cohesive process activation. This source producer does
not activate a Starlark process method or establish full bootstrap/total RSS.

### Normal first-process scratch source producer

WP893 implements bounded normal definition/usage/Host/getenv/Label/download
evaluation through a private context until the first execute boundary. Ordered
writes/downloads/overwrites, bytes/modes, typed external path events and exact
argv/cwd/environment bind the prefix; literals grant no source IO authority.
The boundary always stops evaluation without a fake process result. Ordinary
Pure method visibility remains unchanged; prints are discarded and repositories
cannot publish. Reads before this authenticated initial query remain unsupported.

Keyed occurrence limits are independent of sharing. Workspace256MiB payload and
existing64MiB descriptor services precharge headers/capacities/pins/merge peaks;
prefixes and verified download pins retain credit through actual last Drop and
DICE history. Existing evaluator/download/Core observation storage retains its
baseline owners outside these service claims.

The private key-only native factory recomputes normal Needs, authenticates the
whole current prefix/request/frontier/session/resources, drops transactions and
drains workers, then streams64KiB into a precreated private stage. Exact immutable
Label source pins survive discard and runtime shutdown. Normal mutating Need
fulfillment refreshes the complete existing raw observation workset before the
next guarded compute; it never patches a completed prefix or skips ancestors.
Final pre/post-copy freshness, discard/restoration before export and immediate
stage removal at actual lease last Drop remain required. Logical storage credit
survives cloned lease last Drop; unproved
removal retains credit fail-closed. This source stage establishes no process
namespace, backend, executable scratch quota, full query/generate or total RSS.

### Selected tool and runtime source authority

WP894 implements a Slug-native normal selected tool-source producer and one
private retained native source lease, preserving admitted exact Label/download
and ordinary Pure behavior. Independent DESIGN and FINAL ACCEPT, default owner
all-target and CLI compilation pass. Focused/protected gates pass Shared31/31,
Loading75/75 and Core100/100; these establish source preparation,
not runtime execution, actual-root fit or total RSS/performance.

WP895 adds configured TreeOnly runtime source preparation. An ordered credited
policy is an actual immutable command input, with valid raw None before any lower
tool dependency. Its compact raw key shares the existing normalized workspace;
Some policy and current transaction remain credited. Normal RuntimeRequests
resolves explicit Host directories component-disjoint from the workspace,
workspace-relative directories, or a selected role's genuine Label origin parent
plus strict children. Guest prefixes cannot shadow selected tool spellings.
Normal RuntimeProfile depends on the FULL tool certificate and each exact runtime
image, retaining ordered mappings/provenance, bytes/modes and complete frontier.
Guarded cold/warm consumers require exact current policy, scratch authorization
and resource services. Both families join the full mixed live-context graph.

One factored native Tools/Runtime command owns both source families. A new private
current-policy/session factory admits honest outside-Host anchors without widening
the materializer's workspace-only factory. Whole mixed batches are admitted before
proof or root IO; subtree ancestors permit only Lstat. Retained nofollow FD and
named-root identity checks surround capture. Fixed64 runtime stages are created
before lower ancestor facts; unused stages survive actual lease lastDrop.
The SAME snapshot updater revokes scratch cells and restores prior full Some/None
policy before combined lease export. Runtime aggregate occurrence caps are checked
serially after each bounded image; one image may reveal overflow, then no next tree
is discovered. Shared64MiB descriptor/2GiB logical services and256MiB scratch
payload retain physical/history credit independently of semantic limits.

Shared40/40, Loading84/84 and Core107/107 focused/protected gates pass, including
real external Host/workspace/independent generated Label writer captures, current
spelling shadows, full prior Some restoration, aggregate boundaries, cancellation,
mutation/refusal/recovery, mixed cycle and lastDrop. Default owner all-target and
CLI check pass; independent FINAL ACCEPT passes. This proves source-tree
preparation only, with no runtime/namespace/root-fit/bootstrap/RSS claim.

WP896 implements the Slug-native AliasDeny initial guest-facts producer and one
private retained-FD view. Raw optional GuestNamespacePolicy owns UniformLinuxV1
credentials/device/epoch/scaffold modes and independent occurrence limits;
ordinary None computes stable missing before lower work and adds no new TX.
Normal SelectedGuestNamespaceFacts depends on the FULL RuntimeProfile, retains
all origins/frontiers/current services, and joins the exact live-context mixed
graph. Sorted credited nodes/edges project explicit virtual metadata and original
source mappings. Every source and scaffold occurrence counts before dedup;
only identical full tool images at the same original root share physical rows.
Source overlap, privileged bits, links and unowned facets refuse.

Sequential raw lookup preserves dot/parent/trailing slash and search-before-missing.
Final backed metadata validation precedes certified permission/type/readonly
errors; membership precedes owned ENOENT, scaffold gaps remain Unowned. Each
lookup reserves4352 before its fixed buffer; native directory verification uses
precharged caller-owned8KiB getdents64 enumeration, and regular reads verify
same-source kind/mode/length plus streamed64KiB SHA256. Operational/stale/unowned
or unsupported outcomes poison all view clones; certified errno leaves validity.
One existing Tools/Runtime/Namespace lifecycle captures, restores prior full
Some/None raw policies and drains before export. Actual capture owners and normal
history retain existing payload/logical/descriptor credits through last Drop;
there is no second tool tree, writable FD authority or semantic native stat.

WP896 Shared46/46, Loading94/94 and Core116/116 focused gates pass, including
all231 protected selectors; default owner all-target/CLI checks pass. Independent
DESIGN and FINAL ACCEPT; target/wp896/acceptance.json. This view does not
prove actual runtime-root fit, POSIX aliases, loader/search/assets, complete
process facets, kernel sealing/mediation/quota/backend, query+locked-generate,
bootstrap or total RSS.

WP897 (75621a809ce0724a6432c28ce9ac6df841b63fc8) adds opt-in
GuestLabelDataPolicy::IssuedFileLeaves, with Disabled as the existing default.
Normal DataRequests enumerates every ordered issued Label occurrence and
guarded-recomputes its full selected recipe/current materialization; DataSources
retains the full RuntimeProfile and either an exact certified covered member or
a normal regular-root input image. Regular-root shape is structural identity;
nonregular roots refuse from scoped Lstat before Directory/ReadLink or descendants.
No parent image, arbitrary rendered-string authority or completed data injection
is admitted. Equal captures may share only after full source equality; every
witness/member/ancestor and regular-byte occurrence counts before sharing, with
the first ordered equal witness binding retained deterministically.

Sparse DataScaffold ancestors own explicit virtual metadata, while unknown
siblings and directory listing remain Unowned. The sole existing private driver
precreates exact-file storage, admits the whole mixed batch before any source
anchor open or proof read, and streams64KiB through the actual current source FD.
Exact private leaf leases bind regular-root certificates to the retained directory
FD/internal filename. Covered tool directories and relocated runtime regular files
reuse actual captures. Full normal frontier/current authority surrounds capture;
the same updater restores complete prior Some/None state and drains before export.
Stages retire before descriptor credit on early failure; shared view clones/history
retain physical/logical/descriptor credits through actual last Drop.

Shared47, Loading105, Core129 and Workspace81 pass (362 total, all256 protected
WP896 selectors and25 new packet gates), plus default owner/CLI all-target checks.
Independent DESIGN/FINAL ACCEPT; [compact receipt](wp897-acceptance.json) records
normal Root and genuine immutable writer reads beside an unrelated8GiB sibling,
current/freshness and occurrence limits, real FD reuse, zero-open mixed rejection,
stream cancellation/tamper, pressure/history and full Some restoration. This
accepts a bounded source/view prerequisite; actual runtime roots/fit, later data
discovery, union aliases, loader/search/assets/platform/kernel, sealing/mediation/
quota/backend, query+locked generate/bootstrap and total RSS remain unproved.

### Request-selected source configuration decision

WP898 selects a bounded borrowed Core-private request containing an apparent
imported generated-repository name, complete caller Bzlmod command/environment/
lockfile/registry/repository-environment inputs, explicit scratch/tool policies and
optional runtime/guest configuration. The current private driver still seeds
normalized defaults; replacing that substitution is required implementation,
not proved by this decision. A compact normal owner-selector key must compute
guarded root mapping and selected demand, retaining their full frontier/current
identity and joining the existing mixed graph. Resolve and revalidate that owner
in the SAME existing precreated-stage command through Need/progress and final
capture, full prior-input/raw Some-None restoration and worker drain. A preliminary
owner command, forged owner/catalog or published private getter cannot substitute.

Runtime None remains missing configuration. Explicit Some(empty) will authorize
zero EXTRA roots, preserving full policy/service identity without dummy stages or
implicit loader/HOME/PATH access; it does not prove a complete actual runtime.
Raw OriginalSource versus ExplicitPrefix mapping will remain structural input.
Normal Requests resolves OriginalSource from the genuine current namespace/anchor/
source root before whole mapping/overlap admission, never from a guessed physical
materialization path. Already-complete tool images own their captured library
regions. Additional covered-original runtime declarations may reuse only exact
current role-origin/request/result/provenance and every certified member kind/
mode/digest, retaining their full normal image/additional Label frontier and FULL
semantic occurrences before physical sharing. Reuse actual FD/member bindings;
same bytes, foreign Host claims, relocated/differing origins or unrelated overlaps
stay refused. Equal complete cargo/rustc images may share physical capture without
erasing either role occurrence. No new payload copy/cache/interner/dependency.

Seven further named sources77,916bytes from the existing exact authenticated
rules_rust archive prove default independent host-tools Rust1.97.1 with Linux GNU,
rustfmt nightly2026-07-16 and component URL/layout recipes. Generator default
remains musl; root nightly build settings do not select those host tools. The
4,749,878byte component hash table exceeded1MiB copy admission and was not copied.
Actual normal materialization requests/results must establish component integrity,
current binaries/aliases/ELF. Recipe membership is not runtime-root fit evidence.

The next implementation requires genuine normal root owner/query checkpoint and
selected-source/admission evidence alongside vertical full-caller request-to-view
reads. Original/equal-spelling Explicit and None/Some(empty), source/mapping/caller
knobs/current-service A/B/A, zero-open foreign batch, full restore, cancellation,
history/credit/FD lastDrop and covered reuse must discriminate the contract.
A rewritten fixture cannot replace the real-source gate. Source-required aliases,
loader/child-env assets or unavailable actual artifacts stay explicit prerequisites;
AliasDeny/TreeOnly does not silently flatten them. Preserve actual opaque-loader
strategy, existing budgets and full query+locked-generate/backend/bootstrap gates.
No CLI/wire decoder or process activation is selected; new source authority and
complete runtime fit still require implementation and executed proof.

Authenticated rules_rust0.73.0 _crate_impl selects Linux musl for its default
generator; override/bootstrap/table branches run in actual Starlark. A GNU URL
or musl name cannot prove the selected bytes/interpreter. Host-tools come from the
independent generated marker Label's dirname/bin/{cargo,rustc}, never ambient
PATH or Slug's compilation toolchain. The actual query has12 operands with typed
tools at0/9/11. A finite keyed policy selects at most3 unique roles/indices,
including program index0; code does not interpret flags, basenames, URLs or env
strings, or duplicate rules_rust selection.

PreparedSelectedLabelPath retains CanonicalLabel, normal Root/External source
route and bounded literal Parent/Child transformations. Ready maps and evaluator
path/string-origin records preserve this lineage; generic public normalized-path
values and CARGO/RUSTC string env grant no authority. The guarded normal
SelectedExtensionToolSourceRequestsKey consumes the genuine lower scratch
checkpoint and derives typed operands from its final overwrite tree and complete
ordered definition/usage/Host/env/Label/download origin. The guarded normal
SelectedExtensionToolSourcesKey depends on that plan, normal Label selection,
image/ELF facts and dedicated scratch ELF observations. New families join the
full structural live-context mixed graph; neither key computes its waiting outer
PureOwner. Literal, missing, data-only, non-executable and rejected ELF sources
fail closed. No caller blob, completed prefix, physical reverse lookup or fake
Host/materialization namespace can authorize native access.

Scratch ELF readiness retains full request/prefix/bytes/download-lineage equality.
Its normal raw EpochKey and provided demand identity retain only a compact full
selector/role-policy cell, never a Blob-bearing request or catalogue marker.
Lookup occurs inside the normal Loading consumer; full current allowed request,
Ready value and actual resource identity are checked independently of the compact
reachability ID. Raw Unauthorized is valid absence data for same-updater
revocation; consumption returns a transient invalid source error. Cold and warm
consumer authorization checks the complete selector/profile even for all-Label
plans with no scratch cells. Full structural equality is never replaced by digest
or compact-cell equality.

One NativeDemand command computes the lower normal plan and final consumer,
fulfills only whole-batch-authorized current Needs and restores before lease
export. Fresh attempt trackers, transaction drop/drain and explicit unpublished
terminal reset separate the phases. Mutating progress refreshes the complete raw
workset before normal recomputation. Precreated scratch/image stages precede Label
ancestor facts. Label event recipes feed normal selected source/image/ELF keys;
finite command-local declarations retain exact current source/session/root and
member identity. The existing ProofReader/parser authenticates whole-file SHA256
and saved metadata ranges over borrowed scratch Blob ReadAt or a retained opened
Label source handle. Scope/source authority is retained once rather than reopened
for proof parsing; no full tool byte copy or injected completed certificate is
needed. Complete source/frontier/env/platform/request/resource freshness is checked
before and after staging/capture and after drop/drain. Scratch raw cells revoke in
the same restoration updater on success, error, cancellation and deselection.
The private opaque lease retains the normal certificate, exact scratch bytes/modes
and selected Label images, without exposing process authority.

Fixed at-most3 role/declaration storage, new headers/capacities and merge/replacement
peaks are precharged against existing256MiB payload/64MiB descriptor services;
2GiB logical image storage uses existing leases. Cheap shared prefix/blob/recipe/
ELF handles retain credits through Need/Ready/certificate and DICE history until
actual last Drop. Compact interned keys/demand IDs do not pin Blob payloads;
remaining raw values and certificates do, with observable engine-retirement gates.
Borrowed proof reads and64KiB transfers avoid duplicate retained executable bytes.
Existing evaluator/download/raw-observation/DICE bookkeeping remain baseline
owners outside this bounded-service claim. These limits do not establish full
workspace RSS or performance.

RuntimeSourceDeclarationPolicyKey is a bounded immutable raw request configuration
input: explicit source scopes/original spellings/alias/outcome/platform policy,
never observed bytes/manifests/digests/FDs or completed catalog. Normal
RuntimeSourceProfileKey depends on that policy and actual selected source request,
emits scoped Needs and computes observed namespace/catalog facts. Native factory
matches current request-selected policy/source/whole batch before access. Absence
is a source prerequisite; no implicit /usr, root '/', empty HOME or env clearing.
Initial proposed 64 scopes/4MiB descriptor bytes inherit 32768 entries/depth32/
2GiB aggregate/512MiB file ceilings. No actual configured roots or fit are proved.

Select execution of the actual sealed opaque loader in a source-certified
preserved namespace rather than Rust glibc search emulation. This replaces the
WP889 proposed known-loader-search-model prerequisite; it preserves complete
source/access ownership. Actual ELF controls, loader/tool bytes, cache/preload/
assets/aliases/ancestors, effective parent/derived child env and platform/auxv/
hardware inputs are owned or explicitly refused. Every exposed successful or
missing lookup/stat/access/listing/readlink/open/mmap/exec outcome must match
certified namespace facts. WP888 bytes/modes/tree alone cannot certify UID/GID,
ACL/xattr/capabilities, dev/ino/times or synthetic mount-parent outcomes. Preserve/
emulate source facts or select an explicit keyed guest metadata policy; staging
identity/ENOENT is not source evidence. Bounded sequential runtime-only alias
traversal includes every link/ancestor/target across declared roots, including
parent-after-link; general Starlark symlink methods stay deferred.

All unowned access invalidates even if swallowed. Restart may request only
policy-authorized facts, never widen roots or certify live inputs after startup.
Normal source facts precede installation; current reachable frontier is rechecked
after transaction drop/drain. Tool images stream 64KiB; shared credited origins/
Needs/recipes/facts/history survive actual last Drop. Complete namespace facets,
finite all-writer/descendant mediation, hard quota/retained capture and actual
source-consuming query plus locked generate remain required. No smaller method
endpoint activates early. Configured TreeOnly source policy, normal profile and
private source catalogue are implemented by WP895; the COMPLETE runtime namespace
catalogue remains required. Actual selected runtime roots/fit, full namespace facts,
process/backend activation, source-consuming query plus locked generate, bootstrap
and new RSS remain unproved.

## Goal

Implement bzlmod as DICE-owned semantic state: module parsing, resolution,
repo mappings, repository specs, module extensions, lockfile policy, and
materialization manifests.

## Scope

- `MODULE.bazel` parsing and validation.
- MVS resolution and yanked-version policy.
- Bazel Central Registry and override handling.
- repository mappings for root, module repos, and extension-generated repos.
- module extension usages, aggregation, execution, facts, and generated repos.
- `MODULE.bazel.lock` read/write/update/error modes.
- repository-rule execution and materialization.

## V1 Extraction Candidates

Review and selectively extract from:

- `slug-v1-archive:app/slug_bzlmod/src/parser.rs`
- `slug-v1-archive:app/slug_bzlmod/src/dice_graph.rs`
- `slug-v1-archive:app/slug_bzlmod/src/extension_execution_dice.rs`
- `slug-v1-archive:app/slug_bzlmod/src/lockfile.rs`
- `slug-v1-archive:app/slug_bzlmod/src/repo_mapping.rs`
- `slug-v1-archive:app/slug_bzlmod/src/repo_spec.rs`
- `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`

Each extraction needs an oracle fixture or direct Bazel source citation.
These paths are absent from the active clean root: inspect them with
`git show slug-v1-archive:<path>` or an external archive worktree, not by
searching or importing from the active root. The matching
[Stage 9 extraction-ledger](./09-v1-extraction-ledger.md) row owns the import
mode, oracle, validation, and residual-risk decision.

## Bazel Oracle Anchors

- `ModuleFileFunction.java` and `ModuleFileGlobals.java` own module-file
  parsing/evaluation and directive validation.
- `BazelModuleResolutionFunction.java` owns MVS resolution.
- `IndexRegistry.java`, `RepoSpecFunction.java`, and `YankedVersionsFunction.java`
  own registry metadata, repo specs, and yanked-version policy.
- `ModuleKey.java`, `BazelDepGraphFunction.java`, and `BazelDepGraphValue.java`
  own module keys, canonical repo names, and repo mappings.
- `BazelLockFileFunction.java` and `BazelLockFileModule.java` own lockfile
  read/update behavior.
- `SingleExtensionEvalFunction.java`, `SingleExtensionFunction.java`, and
  `ModuleExtensionRepoMappingEntriesFunction.java` own extension execution and
  repo-mapping behavior.
- `BazelLockFileValue.java` is the schema source; accepted Bazel 9.2 visible-lockfile
  evidence records `lockFileVersion` 28. Older 9.1.1/version-26 fixtures are
  historical and cannot establish current acceptance.
- Bazel lockfile tests under `src/test/py/bazel/bzlmod/` are the first oracle
  source for replay/error-mode behavior.

## Current state

M1's shared source/session graph is accepted; the old pre-aquery integration
freeze is historical. Stage 5 now supplies only M7A's demanded repository
prerequisites. The current fixture preparation contract and R2 dependency ledger
are in [configured-cli-fixture.md](./configured-cli-fixture.md).

Accepted September 10 corrections: nodep pruning after discovery fixed point
(`97dffd5d4`), regular 0640/directory 0750 archive admission (`0f45fab28`),
verified local-file capture (`f68091b8b`), typed registration error ownership
(`a06f3ddfc`), bounded observer (`64c7d2475`), source diagnostic (`ac6140f41`)
and run registry propagation (`47163df7b`). None proves complete authentic
configured CLI closure. That remains the first source-acceptance gap.

Natural owners remain immutable Bzlmod/module/repository facts and tracked
Host/source observations. Preserve canonical route identity, lazy source demand,
request/generation isolation, final reobservation and atomic publication. An
error renderer is a borrowed projection of the retained typed error; bounded
text never substitutes for equality or canonical source identity.
Selected mapping owners share one lazily built ordered array across root,
canonical and builtin route views. Equality uses the complete mapping context,
entries and order. The projection is released with its last owning guard.

The accepted WP828 built-in source catalog now includes the complete 13-file
Bazel 9.2 runtime `tools/jdk` subtree, with `BUILD.tools` mapped verbatim to
runtime `BUILD` and all executable bits false. Stage 5 owns the pinned bytes,
sorted catalog-derived listings and Slug-native manifest route identity;
`tools/jdk/BUILD.bazel` is only Slug's Bazel compile-data sidecar. The source
route does not admit JDK BUILD Loading, configured Java toolchains or the full
embedded-tools archive. The next authentic Loading stop belongs to Stage 4's
Java `launcher` configuration-field semantics, not source materialization.

WP833 extends that same immutable source owner with the selected seven-file
Bazel 9.2 runtime `tools/python` package closure: upstream `BUILD.tools`
becomes catalog `BUILD`, accompanied verbatim by its one local `.bzl` load
and six exported files. Exact bytes, SHA-256, nonexecutable modes, sorted
listings, parent-package exports and eight Loading target kinds are accepted;
the catalog-derived route manifest remains Slug-native and changes with the
new bytes. No new source key, filesystem observation, cache or DICE owner is
introduced. Fourteen focused/protected tests and a direct rebuilt Slug Query
pass. The broader embedded Python directory, separate runfiles package,
configured Python semantics and complete root build remain deferred. The
authentic `//:probe` first reports missing `module_version()` in
`@@platforms//:BUILD:21`; parallel loading does not prove all rules_python
paths completed. That next semantic stop belongs to Stage 4 Loading, not
Stage 5 source ingress.

## Implementation Slices

### 5.1 MODULE.bazel Evaluation

- Implement root, registry, and non-registry `MODULE.bazel` evaluation through
  starlark-rust with V2-owned Bazel module globals.
- A handwritten directive recorder may support fixture scaffolding only. It is
  not the production evaluator or acceptance evidence, because Bazel compiles
  and executes module files and includes as Starlark.
- Capture module name, version, compatibility level, bazel compatibility,
  `bazel_dep`, overrides, `include`, `use_extension`, `use_repo`,
  `override_repo`, `inject_repo`, `use_repo_rule`, `register_toolchains`,
  `register_execution_platforms`, and ignored directives.
- Preserve declaration order where Bazel order is semantically relevant.
- Root and non-root dev-dependency behavior, include restrictions, override
  validation, and registered toolchain/platform labels must match Bazel.

### 5.2 Resolution, Registries, and Overrides

- Define registry client traits for BCR, local registries, file URL, HTTP
  registry, archive override, git override, local path override, and single or
  multiple version overrides.
- Add actual DICE `Key` implementations for discovery, MVS resolution, yanked
  versions, registry file hashes, and `source.json` repo specs. Plain
  hash/equality input records are useful key inputs, but are not DICE keys until
  a `DiceComputations` implementation owns their dependencies and invalidation.
- All fetched content must produce content digests and watched inputs.
- Cache directory paths are not semantic identity; content and policy are.
- Registry hash reuse/enforcement, yanked policy, and repo specs must match the
  Bazel oracle.

### 5.3 Canonical Repos and Repo Mappings

Create DICE keys for:

- root module file;
- non-root module file by module key;
- registry metadata by module/version;
- resolved dependency graph;
- canonical repository names;
- root and module repo mappings;
- generated repo specs.

The resolved graph preserves Bazel MVS ordering and feeds toolchain/platform
registration in the same order Bazel observes.

Implement `ModuleKey`, canonical repo names, full repo mappings,
apparent-to-canonical lookup, well-known modules, multiple-version naming,
extension-generated repo mappings, and root-only override scoping. Replace V1's
single-`@` storage with unambiguous canonical label rules from Stage 3.

### 5.4 Module Extensions

- Aggregate extension usages by extension id.
- Track unique extension names, isolated usages, generated repos, repo
  overrides, lockfile replay entries, facts, factsVersions, `.bzl` transitive
  digest, usages digest, and recorded-input validation.
- Execute extension implementation with prepared module data and repo mapping.
- Rewrite the V1 thread-local repo-spec registry in
  `slug-v1-archive:app/slug_bzlmod/src/repo_spec.rs` into explicit
  per-evaluation state.
- `repository_ctx` and `module_ctx` methods must not perform hidden semantic
  discovery; label paths, reads, downloads, and env lookups route through named
  async bridges or DICE keys.
- One extension usage change should invalidate only the owning extension.
- Stale `.bzl`, usage, recorded-input, and facts lockfile entries must fail in
  error mode.

### 5.5 Repository Rules and Materialization

- Convert `RepoSpec` to repository-rule invocation through DICE-owned semantic
  state.
- Track `repository_ctx` and `module_ctx` file, directory, tree, env,
  repository mapping, and download inputs as recorded inputs.
- Publish materialized repositories atomically with output digests and
  generation markers.
- Do not port V1 blocking locks across awaits, remove-then-rename publish gaps,
  direct-local bridges, or WORKSPACE scaffolding unless a Bazel oracle requires
  them.
- Failed publish preserves the previous generation, and same-daemon
  external-tree edits invalidate.

### 5.6 Lockfile Lifecycle

- Implement read, update, refresh, and error modes.
- Implement visible and hidden lockfile keys, version handling, registry hashes,
  selected yanked versions, module extension entries, facts, factsVersions, and
  `AttributeValues` serialization.
- Lockfile writes must be atomic and deterministic.
- Lockfile replay inputs include module files, extension usages, repo mappings,
  repository rule attrs, environment policy, OS/arch where relevant, and
  watched file digests.
- Error mode must reject stale or missing data instead of silently
  re-evaluating hidden state.
- `off` does not read/write, `update` writes changed visible lockfile data,
  `refresh` refreshes mutable registry state, and `error` rejects stale or
  unsupported entries.

### 5.6A Repository semantic owner, materializer, and remote reuse contract

Preserve a strict boundary between repository semantics and physical
realization as Stage 5 broadens:

- bzlmod and repository-rule producers own module/repository identities,
  canonical mappings, semantic descriptors, recorded inputs, reproducibility,
  immutable repository views, and lockfile participation;
- repository materializers own archive/Git/local/rule realization, durable
  roots, manifests, atomic publication, sparse physical projections, and
  recovery; and
- Stage 7 cache/CAS clients may accelerate physical realization but never own
  semantic repository truth.

A filesystem path, cache hit, marker file, materialized directory, or cache
availability is not repository identity. Repository-rule keys structurally
include the producing `.bzl` closure, canonical attrs, mapping, declared
environment policy, watched file/directory/tree observations, process effects,
downloads, and every other admitted semantic input. Unmodeled inputs fail
closed.

The evaluated `.bzl` producer should remain the natural owner of source
selection, canonical identity, containing package, direct load resolution,
child demands, evaluation, exports, and compact semantic facts. Parse trees,
bytecode, evaluator heaps, and callable values are scratch or lifetime state,
not independent semantic authorities. Before adding another bzl source/load
key family, audit whether the existing evaluated-module key and narrow
projection can own the fact without merging Host and external compatibility
classes incorrectly.

The existing materialization-result input may retain a bounded inventory of
actual immutable file-generated incarnations, including retired roots. Its
default constructor keeps that inventory empty. Complete request, result,
source identity, root and instance fields participate structurally in equality;
current active lookup still requires the full current request. Retired records
prove physical output ownership only and cannot satisfy a request or replace
current source preparation. Native declarations retain their existing trust
boundary; paths, markers and instance spelling alone confer no authority.

Source-preparation fixtures compose current explicit declarations and prior
actual inputs in one initial commit. Explicit canonical entries and supplied
Missing observations win; absent Host observations are never filled from old
state. Automatic source views exclude only exact validated active/retired output
roots and their direct parent entries, while explicit views remain unfiltered
and retain the supplied observation epoch. One cumulative fixture budget prepays
full foreign comparison, retained history, discovery, output and transfer peaks
before copies or writer I/O; historical instances reserve their identifiers.
Unchanged ancestors are reused through their actual closed directory set, and
explicit mode does not construct an unused Host epoch. Prior transactions drop
before consumer tracking. This Slug-native input composition adds no global
cache, consumer retry or change to repository-rule Starlark semantics.

#### Deferred sparse remote repository-output cache

After generated-repository execution, exact recorded inputs, manifests, and
atomic physical publication are accepted, design a cross-process/workspace
repository-output cache using REAPI ActionCache and CAS where practical.

The cache contract must:

- be a physical accelerator, never a DICE key or semantic authority;
- authenticate a reproducible repository invocation and its ordered typed
  recorded inputs;
- revalidate current observations before accepting a hit;
- bound lookup traversal, marker bytes, tree entries, demanded control bytes,
  and alternatives;
- retain metadata and fetch `MODULE.bazel`, included module files, `.bzl`,
  `.scl`, `REPO.bazel`, and BUILD files only as their semantic producers demand
  them, leaving ordinary source bytes in CAS until physical demand;
- treat cache miss, missing CAS data, transport failure, malformed records,
  mutation/reversion, and stale observations as explicit miss/rejection paths
  with no semantic corruption;
- publish a complete physical root atomically while preserving the prior
  accepted generation on failure; and
- prove cancellation, retry, cutoff, eviction, and shutdown release of sparse
  and complete retained owners.

Bazel has an experimental remote repository contents cache. Claim **exact**
interoperability only after Slug reproduces the pinned Bazel 9.2 initial
identity, ordered observation hashing, Action/ActionResult shape, marker, and
Tree validation. Until then, any implementation and cache namespace are
explicitly **Slug-native** while repository semantics, content digests, and
recorded-input validation remain exact for Slug's admitted graph.

The required mutation/reversion, alternative-input, missing-CAS, retry,
dependent-materialization, sparse-control-file, and symlink fixture themes are
owned by Stage 1's Zabel-derived Wave B backlog. This section is a future
design constraint and does not widen the active module-extension packet.

### 5.7 V1 Guardrail Fixture Migration

Mine `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py` for fixture
themes only: root, local, registry invalidation, included module files,
lockfile writer modes, extension replay, repo mapping, recorded inputs,
materialization markers, and same-daemon generation tests. Do not port exact
V1 counters as truth.

Every imported fixture must name its Bazel source/test oracle and have a V2
regression before code extraction, matching the Stage 9 extraction rule.

### 5.8 Same-Daemon Replay Matrix

Add oracle fixtures for:

- create/edit/delete root `MODULE.bazel`;
- registry metadata change under refresh mode;
- local override target file edit;
- extension tag change;
- extension-generated repo mapping change;
- `use_repo` add/remove;
- yanked version with and without allowlist;
- lockfile deleted, stale, and error-mode stale.

## Exact Test Criteria

- Unit tests cover evaluator results and diagnostics for every directive above,
  including order-sensitive registration lists. Parser round-trips alone are
  scaffold evidence only.
- `module-resolution-basic` fixture resolves at least root plus two transitive
  modules and matches Bazel's selected versions and canonical repos.
- `module-file-directives` fixture covers `include`, `override_repo`,
  `inject_repo`, `use_repo_rule`, dev dependencies, and registration order.
- `repo-mapping-canonical-names` fixture compares root, dep, generated, and
  multiple-version repo mappings byte-for-byte after normalization.
- `registry-hash-yanked-policy` fixture covers registry hash reuse/enforcement
  and yanked-version allowlist behavior.
- `module-local-override` fixture changes an overridden module file and observes
  same-daemon invalidation.
- `module-extension-lockfile-replay` fixture performs prime/replay with no
  extension re-execution, then edits an extension tag and rejects replay.
- Lockfile JSON output is deterministic across two clean runs in separate temp
  directories.
- Lockfile mode fixture proves `off`, `update`, `refresh`, and `error`
  behavior against the Bazel oracle.
- Repository materialization fixture proves failed publish preserves the
  previous generation and external-tree edits invalidate in the same daemon.
- `rg -n "process-global|fallback scanner|marker trust|std::fs::read" <v2-bzlmod-crates>`
  has no production matches unless explicitly documented with a DICE tracking
  edge.
- No V1 bzlmod extraction lands unless it names the owner slice, V1 source
  path, Bazel oracle source/test reference, rejected V1 assumptions, and exact
  V2 fixture or command that proves parity.

## Acceptance Criteria

- No process-global semantic registry is required for bzlmod correctness.
- `MODULE.bazel` behavior is produced by starlark-rust evaluation and real DICE
  keys, not a directive recorder or key-shaped value structs.
- Same-daemon create/edit/delete transitions replay for clear DICE reasons.
- Lockfile replay rejects stale repo mappings, stale extension facts, and
  changed watched inputs.
- Generated repositories materialize through auditable DICE-owned state.

## Validation

```bash
cargo test -p slug_bzlmod_v2
slug-v2-oracle run --fixture module-file-directives
slug-v2-oracle run --fixture module-resolution-basic
slug-v2-oracle run --fixture repo-mapping-canonical-names
slug-v2-oracle run --fixture registry-hash-yanked-policy
slug-v2-oracle run --fixture module-local-override
slug-v2-oracle run --fixture module-extension-lockfile-replay
slug-v2-oracle run --fixture lockfile-error-mode-stale
slug-v2-oracle run --fixture yanked-version-policy
slug-v2-oracle run --fixture repository-materialization-atomicity
```
## Accepted local-file capture contract

Design WP-5-7A-selected-bcr-file-capture-design-r1 and implementation
WP-5-7A-selected-bcr-file-capture-impl-r1 are accepted at `f68091b8b`.
The following source, safety and ownership invariants remain regression gates;
they do not schedule another implementation.
This closes the source and ownership invariants below, not the real CLI source closure.

**Compatibility and grammar.** The pinned IndexRegistry/HttpConnector sources
and tests above establish explicit local payloads, ordered file mirrors and SRI.
These are exact only for the admitted subset; the parser, errors, safety limits
and Rust filesystem observations are Slug-native. File queries present in
IndexRegistryTest's mirror projection remain deferred in capture, not silently
claimed as parity. HTTP-to-file redirects, other schemes and other OS support
remain unsupported. Existing HTTPS auth/redirect semantics do not widen.

One private runtime/repository_archive_file.rs owns file grammar and capture.
Admit case-insensitive file:/// followed by a nonempty absolute Linux path,
valid Unicode, with at most16384 URL bytes and4095 decoded path bytes. Reject
authority (including localhost/UNC), credentials/port, raw query/fragment,
raw whitespace/control/backslash, malformed percent escapes, decoded NUL/ASCII
controls/backslash/non-UTF8, percent-encoded separators, empty first/trailing
path segments, standalone raw/decoded dot or dot-dot segments and first segments
starting with an ASCII letter plus colon or vertical bar. Interior repeated
slashes are admitted: pinned IndexRegistry.constructUrl:134-142 and mirrored_url
produce them for authority-free file primaries plus mirrors; Linux resolves them
as ordinary separators. Extra leading slash/root-only stays rejected.
Percent-encoded ordinary filename bytes (space, %, #, ?) and
literal Unicode are admitted. Validate raw segments before url2.5.8 normalizes
them; decode exactly once with the existing url crate. No path canonicalization
or cache lookup. Both plan parsing and transport use this same file validator;
the existing HTTPS plan guard and stricter transport validator stay distinct.
Bzlmod archive_repo_spec only relaxes its has_host absoluteness predicate for
parsed file scheme, retaining raw URLs/order/SRI; core remains the filesystem
grammar owner. No new public URL type or core dependency in Bzlmod.

**Linux descriptor safety.** Use existing libc constants through safe std
OpenOptionsExt: first pin the path with O_PATH|O_CLOEXEC and require fstat regular
file, then open the held /proc/self/fd/N read-only with CLOEXEC|NONBLOCK; require
regular type and matching dev/ino before reading. Hold the pin through reopening.
Never reopen the mutable original pathname. Ordinary symlinks may resolve to a
regular file; replacement/unlink after pin cannot retarget the data descriptor.
Directories, FIFOs, sockets and devices fail before data-open, including through
symlinks. Inaccessible/missing procfs fails closed, without a pathname fallback.
This procfd path reopens an owned descriptor, not a source/cache locator.
Linux man-pages6.7 open(2), O_PATH/fstat and proc_pid_fd(5) own this mechanism:
uncompressed SHA-256 respectively
83938a9f95bfbc18b4c8fcb8d42c92b124db421d4e6a750e4ad8ef3448307b11 and
1c8d7e1212b9ea55df406a5c6569a7c00f98f66bbfa61502420791d16711c3ed.
The url crate's to_file_path is decoding machinery, not admission authority.

**Bounded capture.** Preflight descriptor length against the existing role cap;
read at most64KiB per step into existing NamedTempFile, SHA-256 the actual stream,
check actual cumulative bytes without overflow, require EOF/SRI, flush and check
activity before success. Caps remain archive128MiB/MODULE1MiB/patch8MiB/overlay64MiB.
Check cancellation before pin, after reopen, between reads and around finalization;
every error/cancellation drops descriptors and temporary capture. No body-sized
allocation, mmap, worker/task, persistent cache or shared lock across capture.
Symlink/path mutation selects one inode; concurrent byte mutation is acceptable
only if the completed captured stream equals declared SRI. Metadata is not a
digest substitute or historical snapshot. Syscall latency assumes responsive
local regular-file storage; remote/FUSE/pseudo-filesystem latency and forcibly
interruptible kernel calls are deferred. NONBLOCK does not bound regular-file I/O.

**Transport and lifetime.** repository_archive_http remains the common ordered
capture_urls owner; capture_one dispatches explicit file input to the new helper.
All four wrappers preserve their caps and existing transform order. A failed
file may try only the next explicitly supplied URL; first verified success stops.
NativeEnvironment becomes I/O-free to construct, with phase-local
OnceCell<Result<Arc<ClientConfig>, String>> initialized only by prepare_https
after URL/activity validation and before DNS. A default Environment hook preserves
the existing test seam. TLS success/failure lives only for that payload's ordered
capture call; file-only attempts never load certificates, resolve or connect.
No service/DICE-retained representation change: Stage9/donor work and performance
claims do not apply. The existing URL/spec request remains immutable.

**Publication and revisions.** Bzlmod source_preparation.rs:5201-5343 owns exact
RepositoryMaterializationResultKey request equality, immutable roots/observation
instances, and generation-key dependencies for transport/materialization errors.
Unchanged URL/spec/digests may reuse an already verified, still-valid immutable
root after original inputs disappear/change; a new URL/spec/SRI is a distinct
request. Missing/mismatching bytes are generation-scoped transport failure;
newer generation demands retry, not in-place repair of a published root.
repository_io materialize_native_with_runtime captures outside the state lock,
revalidates the session and retains provisional AssociatedImmutable roots;
observe_native/accept and final source certificates remain the only publication
route. Stale session/discard drops provisional ownership. Successful reuse still
requires existing root/source observations, never mere original-path existence.
Relevant DICE guidance is docs/developers/dice.md and vendored
dice/dice/docs/{writing_computations,transients}.md (concept only, no donor code).
No DICE key/lock/equality, injected-input protocol or cross-request cache changes.

**Regression boundary.** Preserve real native file capture, all-role size
limits, rejection and race/cancellation cleanup, mirror/no-TLS behavior,
immutable A/B/A/reuse and native session generation/repair/stale-token
publication tests. Reuse existing DICE request/generation regressions; fake
Materialized values do not prove the native path. Upstream HTTP/JVM details
outside the admitted source subset remain deferred.

The original implementation's file/line caps and timeout60 proof envelope are
historical evidence at `c5e7414d7:thoughts/shared/plans/slug-v2-subplans/05-bzlmod-and-repository-graph.md`,
lines 5229–5365. Current validation uses the orchestration skill's separate
compile/preparation and 12-second/15-second absolute runtime limits. This
accepted capture contract does not prove the complete CLI source closure or
combined R2 sharing gates.

### Selected generated archive effects (WP796)

The authenticated `rust_toolchain_tools_repository` definition in pinned
rules_rust 0.73.0 may publish the six audited Linux x86_64 host-tools
`download_and_extract` intents only in their exact URL/SHA/stripPrefix order,
followed by final file effects. The selected DICE owner validates that ordered
shape before publishing its structural plan. Core captures each archive into
SHA-verified bounded scratch, streams XZ/TAR into one provisional root,
applies Bazel-compatible regular-file overwrite and executable mode, then
publishes only after every effect succeeds. Archive URL/order/SHA/prefix and
final file bytes/modes belong to structural source identity; captured bytes and
temporary roots do not enter DICE. Unknown generated-path observations,
unaudited entries, auth and changed source tuples fail closed. The selected
rule's 18-key fallback reproducibility dictionary is validated and discarded
as a Slug-native metadata branch; Bazel 9.2 `repo_metadata` and its cache
semantics are not admitted. An innate `use_repo_rule` source-authentic smoke
reaches materialization; WP797 also admits the original module-extension
route. Both stop later at generated BUILD `iso_date=None` Loading.

### Selected module-extension Host factors (WP797)

For a DICE-owned selected extension, declared `os_dependent` and
`arch_dependent` flags select independent structural Rust Host observations.
Only the declared components enter the retained pure result and post-host
Complete errors, including outer observation terminals. The selected owner
keeps its existing `RepositoryPlatformKey` dependency and canonical
generated-repository name; Need remains transient. The global pure-extension
aggregate, nonzero `facts_version`, nonempty facts and exact Bazel lockfile
factor replay remain unsupported. Bazel 9.2's conditional flag participation
and stable repository naming are exact; raw JVM architecture factor bytes are
not. A source-authentic rules_rust 0.73 smoke reaches WP796's archive
materializer before the independent generated BUILD Loading stop.

### Selected module-extension dynamic environment (WP800)

Selected `module_ctx.getenv` observes an ordinary string name through the
per-name `RepositoryEnvironmentCellKey`, including names absent from the
extension's declared `environ`. An unprepared read yields a transient Need;
the owner verifies the cell against the immutable request snapshot before
replaying the Starlark invocation. Interrupted passes publish no repository
calls or evaluator events, including when host verification fails. Complete
success and post-host error terminals structurally retain declared inputs
plus actual dynamic name/raw-value reads, including observed absence; their
Debug representation redacts values. This keeps equality/invalidation sound
even when generated calls or error text are unchanged. Only 16 distinct
`getenv` names per selected evaluation are admitted (Slug-native), while
`module_ctx.os.environ` remains declaration-restricted. Nonselected
execution, lockfile recorded-input replay and Bazel Host/identity bytes stay
deferred. The authentic rules_python 1.7.0 smoke advances from undeclared
`RULES_PYTHON_REPO_DEBUG` to a separate generated hub LoadLabel stop.

### Selected-BCR regular `0555` mode accepted (WP803)

The selected Core tar extractor admits ordinary regular entries at `0555` in
addition to its prior finite mode set. The existing writer preserves payload
bytes, `mode | 0400` and header mtime, matching pinned Bazel 9.2 for this
mode. The rules_kotlin 1.9.6 BCR archive's first `BUILD.bazel` header and all
other regular entries use `0555`; `REPO.bazel` was only the request that
triggered extraction. Capture integrity, tar path/type/size and special-bit
rejection, immutable source association, generation errors and provisional
publication remain with their existing owners. The authentic build now passes
this materialization stop and reaches protobuf's distinct `proto`
configuration-fragment Loading boundary. Other archive modes/types and full
repository/Loading closure remain deferred; M7A is partial.

### Associated module declaration projection accepted (WP834, 2026-09-24)

The root Loading anchor and selected canonical/selected-registry routes
expose borrowed evaluated declared name/version to caller BUILD Loading.
The selected nonregistry declaration may differ from its empty lookup-key
version; route equality retains the whole definition and hash projections
include the declaration. Same-DICE selected nonregistry A/B/A and
selected-registry apparent/canonical tests pass. Generated, direct-local and
builtin routes project no admitted metadata; no new key, source read or
retained owner is introduced. Public nonregistry package-loading parity is
not claimed by this route proof.

### Ordered generated symlink effect accepted (WP837, 2026-09-24)

The selected repository-rule plan retains a distinct ordered Symlink effect:
safe relative destination, immutable external Label path/namespace and
DICE-observed source bytes. Structural equality and a separate
domain-separated Slug source association include all three; File/Archive
domains and prior exact slices remain unchanged. The builder rejects
cross-kind duplicate/ancestor destinations and symlink/archive mixtures.
Core's provisional writer creates a real Unix link without pre-deleting a
destination, rejects symlinked ancestors, and publishes only accepted roots.
Accepted source roots remain live across reselection; discard and runtime
teardown release provisional and retained roots. Focused builder, Core
lifecycle, and fresh Bazel/Slug linked-BUILD evidence pass. Full C++/root
bootstrap remains open.

### Guarded GCC repository execute accepted (WP839, 2026-09-24)

The selected repository-rule owner stages prior generated files and records
source-ordered GCC `repository_ctx.execute` requests and results in a
lease-scoped DICE transcript. Repeated argv remains distinct by call index;
changed environment/compiler inputs invalidate the owner, and Need/abort
publishes neither a successful transcript nor a partial repository. Core
admits only the pinned rules_cc Linux GCC probe grammar, executing in a
read-only, network-isolated bwrap sandbox with bounded output and time. The
Linux/GNU launcher uses direct low-commit `posix_spawn`, runtime-gated
close-from actions, isolated status FD 3, and cancellation-safe group
kill/reap. These process limits and Rust Host observations are Slug-native;
no arbitrary repository command, general path text, compiler flags or full
toolchain is admitted. The Bazel/Slug offline fixture passes, and authentic
Rust-toolchain cquery advances through two GCC `-v` probes before the
pre-existing WP838 `which` candidate cap. Later probes and M7A closure remain
open.

### Selected repository which aggregate budget accepted (WP840, 2026-09-24)

Selected Loading now distinguishes a repeated prepared candidate from an
exhausted aggregate budget without printing host paths. It permits at most
832 distinct ordered candidates across one repository-rule invocation,
derived from the pinned Linux rules_cc phase's 13 possible tool names and
WP838's existing 64-candidate per-call bound. The larger aggregate budget
is Slug-native; exact first-hit/None lookup behavior within the admitted
Unix slice, raw PATH-cell and observed Host-path DICE dependencies remain
unchanged. The existing normalized-path fixture gained one independent
65-miss-plus-`sh` row; Bazel generation/verification and rebuilt Slug replay
pass. Authentic cquery passes the prior limit and reaches Core's separate
generated GCC-prefix policy, without establishing the next probe's argv or
full toolchain. No new DICE key, cache or path owner is introduced.

### Selected generated GCC template prefix accepted (WP841, 2026-09-24)

The selected rules_cc `cc_autoconf` owner now rejects a present declared
`HOMEBREW_RUBY_PATH` before its first template can render raw environment
values; the two earlier GCC `-v` requests remain replayable. Core admits
only the source-ordered two links, exact executable `empty.cc`, and three
named executable rendered files before its existing guarded GCC argv, with
64-KiB-per-file and 128-KiB-total Slug-native caps. Loading owns rendered
bytes and source/environment DICE observations; Core attests only ordered
shape, not template provenance. The original offline GCC row and a fresh
six-effect Bazel/Slug row pass. Authentic cquery clears the former prefix
rejection and next stops at unsupported `path.dirname` in pinned
`unix_cc_configure.bzl:500`; full toolchain and M7A remain open.

### Selected repository path dirname accepted (WP842, 2026-09-24)

For selected `repository_ctx.which` executables and already observed-
present absolute Host paths, `dirname` now yields a lexical Host parent;
root yields `None`. Host path string text is plain valid Unicode rather
than the prior debug-quoted Rust `Path` Display. The observed child proves
parent existence, so no new Host probe or DICE key is introduced. Missing
Host, Label-source and Generated path dirname remain unsupported; derived
parents cannot become Which executables or Label sources. A fresh third
normalized-`which` Bazel/Slug row passes alongside the unchanged two
rows. Authentic cquery clears `path.dirname` and reaches a separate Core
prefix stop after the source-authored `builtin_include_directory_paths`
effect; full toolchain and M7A remain open.

### Selected GCC include-path prefix accepted (WP843, 2026-09-24)

After the six-effect rules_cc prefix, Core now admits only one executable
regular file named `builtin_include_directory_paths`, capped at 64 KiB;
wrong kind, order, mode, destination, eighth effect and overflow fail before
staging. Existing 128-KiB wrapper aggregate, Homebrew gate and finite GCC
argv grammar remain unchanged. Loading's selected repository-rule owner
retains the file's exact bytes/mode in its ordered DICE transcript; Core
attests only shape, with a Slug-native cap and confined read-only staging.
A fresh independent seven-effect Bazel/Slug row and adversarial inert-file
test pass. Authentic cquery clears the GCC probes and reaches generated
rules_cc `BUILD` loading, where `native.cc_toolchain_suite` is unsupported;
call-14 argv was not separately captured and full toolchain/M7A remain open.

### Built-in C++ whitelist package accepted (WP845, 2026-09-25)

Slug's immutable `@bazel_tools` catalog now includes the single exact
Bazel 9.2 `tools/build_defs/cc/whitelists/parse_headers_and_layering_check/BUILD`
file: 241 non-executable bytes with an empty package group and a `:srcs`
filegroup. A local `BUILD.bazel` sidecar supplies compile data but is not
runtime content. Existing source/listing DICE owners expose the file and
its ancestor directories; the ordered Slug-native catalog manifest identity
changes without a new key or hash scheme. Fresh four-row Bazel/Slug queries
and byte/mode tests pass. Authentic Rust-toolchain cquery clears the former
missing-package stop and reaches the configured native-filegroup
nondefault-`licenses` guard. Both this runtime BUILD and rules_cc's
generated `BUILD.tpl` declare `licenses(["notice"])`; the diagnostic omits
the target label, so the exact triggering filegroup and C++ closure remain
open.

### Built-in Xcode extension definition ingress accepted (WP848, 2026-09-25)

The selected-extension owner admits only the pinned built-in
`@@bazel_tools//tools/osx:xcode_configure.bzl%xcode_configure_extension`
definition for the `local_config_xcode` demand. It copies the selected
graph's built-in route identity into the existing Root source route and
retains the complete definition-host mapping in the request. Other built-in
extensions remain typed unsupported, and the public canonical selected-
definition key still returns `BuiltinDeferred`; there is no generic built-in
Bzl-load mapping admission. Direct pinned-source Loading, actual built-in
MODULE demand/warm DICE, route-error and A/B/A mapping tests pass. Authentic
cquery clears the former built-in-route panic and next stops at
`@@apple_support+//xcode:xcode_config.bzl:34` on `ctx.fragments.apple`.
Extension invocation effects, generated repository bytes, Apple providers,
and M7A closure remain deferred.

## Historical evidence

Full checkpoint chronology and exact source/validation receipts remain at
`c5e7414d7`, indexed in [plan-history.md](../plan-history.md). The three
checkpoint companion files are historical indexes, not append destinations.
Update this owner only for changed invariants or gates; ordinary acceptance
belongs in its implementation commit.

### Built-in def_parser package accepted (WP854, 2026-09-29)

The immutable Bazel 9.2 source catalog now owns the complete two-file Linux
installed tools/def_parser package: BUILD.tools renamed verbatim to BUILD
(971 bytes) and no_op.bat (710 bytes), both release-archive mode 100644.
The compile-data BUILD.bazel sidecar is excluded from runtime bytes. Existing
source/listing and manifest route owners expose this package without new DICE
keys, materialization or caches. Exact byte/mode/manifest/directory/package
inventories and real configured source forwarding pass. The installed selector
is preserved; default Linux target/exec returns no_op.bat, while Windows parser
source/prebuilt execution remains deferred. The rebuilt unchanged authentic
cquery clears the missing package and reaches cpp.grte_top in rules_cc.

### Selected BCR relative leaf-file symlinks accepted (WP878, 2026-09-30)

The existing bounded tar extractor now preserves relative symlink text and
installs links after ordinary files, matching pinned Bazel 9.2 source behavior
for the demanded rules_jvm_external 6.7 archive. Symlink mode0777/zero payload,
normalized paths, leading dot/parent components contained within the stripped
root, and a final extracted ordinary-file target are Slug-native admission
guards. Namespace collisions in either archive order, interior dot cancellation,
absolute/escaping/dangling/chained/directory targets and linked transforms fail
closed. Session cancellation and provisional-root disposal remain authoritative;
existing archive/transform hashes own the link bytes without a new DICE key or
source-association domain. Windows retains the unsupported stub.

Independent DESIGN/FINAL accepted the implementation and evidence:16 exact
focused/protective tests, an explicitly selected full559-entry hash-verified
archive probe, and the direct CLI build pass. This fixes an authentic callback
replay's extraction prerequisite; callback activation and full bootstrap remain
unadmitted until their separate gates pass.
