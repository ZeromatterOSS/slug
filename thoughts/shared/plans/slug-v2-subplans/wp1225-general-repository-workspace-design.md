# WP425 implementation design v2

Implementation design for `WP-7-425-m7a-general-repository-process`, based on
`d202a77e29b4fda077e69bc17ea4874c4635e22a`. Inactive implementation is selected;
production activation remains gated below. The [backing receipt](wp1225-repository-root-backing-2026-11-07.json)
records the three-launch rolling lease and scaled same-backing quota transition.
It proves fixed page-data/inode behavior, with metadata separate; it proves
neither confinement nor Starlark API/source observation. Detached-anchor cloning
failed with EINVAL and is rejected. Every later mount lease is minted from an
actually attached root before its namespace exits.

## Selected runtime composition

The [write-limit replay](wp1225-frozen-archive-image-2026-11-30.json)
found 205 identical installed Query entries and one additional 120,420-byte
Generate leaf. Qualify a Slug-native read-only union of one retained fully
sealed runtime and one fully sealed sparse delta in the original user
namespace. Use lower-only composition with stable device identity and no
writable overlay layer. Keep each process's scratch root fresh. Mint the
retained lower lease from the attached runtime before scratch attachment.
Keep it within the authenticated replay and the original command clock.

Core compares sorted certified paths, kinds, modes, hashes and link literals.
Require the retained tree to be a subset and verify current source authority
for reused entries. Seed added files and required ancestors, charging every
file write. Place no mutable input in either lower layer. Discard the
candidate and build the full projection when the subset or freshness proof is
unavailable. Bound the retained backing, mount descriptors and delta together.
Keep full-seal checks for both lower layers and unchanged rooted broker checks
for the combined tree. [Installed composition][runtime-layers] verifies both
sealed roots, read-only bytes, mount identity and resource release after reap.

The [authenticated replay][runtime-replay] passed the synthetic fixture.
Use a private PID1 SIGCHLD wakeup for the selected tracer. Block before fork,
reset the payload mask, and open after listener handoff using a freed slot.
Waitpid still owns status and reap. Coalesced or unavailable notifications
keep the finite poll on the original clock. O3 Query, Generate and hub
publication pass. The earlier rare stage 21 EPERM remains unattributed.
[Waking and reaping evidence][selected-status-wakeup]

The [write attribution][runtime-backing] identifies a second materialization
of the same Rust archive under a different repository identity. Reusing the
compressed body alone leaves the first repeated extraction over the command
cap. A complete certified tool projection accounts for 819,839,117 of the first
selected runtime's 845,040,177 written bytes. The original command holds the
read-only view of that same sealed repository. The pinned preparation probe
matched all 172 guest rows, certificate rows and sealed state entries by path,
kind, mode and content. The probe discarded the command before launch.

The installed helper pins mount destinations beneath an authenticated
directory. Selected scratch and nested General read-only views use the same
transition. Preflight rejects symlinks and existing mount crossings. Only the
final reopened component may cross, with exact incoming-mount identity.

The [pinned placement][runtime-placement] checked each tool row against the
sealed source, seeded only its mountpoint, and attested the recursive clone.
Both setup launches charged 44,436,943 bytes for scratch and other runtime
files. The second used the view renewed after the first helper's verified reap.

The [pinned payload][runtime-payload] used the mounted tools for locked Query.
The broker opens canonical members beneath the attested mount with
`NO_XDEV`. An alternate spelling that crosses a mount must match the
certified route, including its first absent child or the returned mount and
inode. Sparse replay retains its lower only for the same tool instance set.
Fresh scratch and complete copy remain available on a layout mismatch.

Qualify changed or missing rows, foreign replay, premature scope closure,
undeclared sibling mounts and last-owner release with actual payloads.
After Query and Generate, cquery's repeated nightly Rust archive reaches the 512 MiB
retained-memory limit at 1,599,509,676 written bytes. The refusal comes from
the complete successor epoch forecast in `RepositoryWorkspaceCommand::publish`
while the old epoch still owns its credit.

The [epoch transition][epoch-credit] keeps the full settled reservation and
admits growth and overlapping allocations before construction. Unchanged
slots share their histories. A replacement shares its prefix only when the
reservation, initial state and record pointers match. Rebuilt history pays
its own overlap. The original semantic retention ceilings still apply.
Pinned replay clears epoch publication and hits XZ allocation with 4,839 bytes
available. Decoded replay also refuses. The [body census][archive-body-sharing]
attributes 508,632,240 unique charged payload bytes, including 508,061,544
across the two Rust repositories that repeat pinned archives. The same command
can share a credited body from a sealed Archive root after verifying the
pinned input, extraction transform, rooted write frame and complete fresh
read. The original per-slot logical sum refused at nightly Archive record 2
with 1,082,116,382 bytes against the 1 GiB ceiling.

[History and distdir evidence][self-distdir] counts 631,739,377 unique logical
bytes at that refusal using a temporary allocation-identity census. The offline
Slug self-query fixture stages both observed rustfmt pins in ordered distdirs.
With those inputs and diagnostic alias accounting, all six nightly Archive
records publish within the 27-second work clock. The [write census][source-write-census]
counts 1,642,802,100 Archive write charges before prefix-accounting correction
and 412,808,680 local capture bytes.
The next Source needs 288,251,773 bytes. Repeated captures account for
169,263,416 bytes and owner resolution writes zero. Separate capture metering
in the probe exposed the crate hub's custom selector message. [Selector evidence][selector-error]

The [bootstrap census][bootstrap-order] found two writable 2 GiB reservations.
After replay eviction the next root was 889,192,448 bytes short. Preflight the
whole frontier, finish ready materializations and advance admitted operations
and Source requests before opening one new writable root. The pinned O3
diagnostic advances to offline acquisition of `anyhow-1.0.104`.
[Configured closure][self-crate-closure] reaches 314 distinct pinned HTTP
archives with one URL basename. Per-archive acquisition and retention exceed
Source64 and 128 roots. Their 241,693,692 payload and 252,284,928 decoded TAR
bytes also exceed the measured prefix's remaining write and decode budgets.
Resolve verified offline input, terminal-root ownership and history admission.

For an admitted sealed XZ replay, verify the current ordered source through its
normal transport, SHA and EOF before extraction. The proof needs no second
compressed file. Reserve decode scratch before committing to the replay and
hold the charged sealed TAR through extraction. Feed it to the same parser and
rooted writer, charging reads, attempts, decoded bytes and actual writes.
Keep the sealed capture on a replay miss or unavailable scratch. This is
Slug-native capture storage. Bazel `DownloadCache.findCacheValue` and Zabel
`persisted_verified_download_cache.zig` are references for verification
boundaries. The current source still determines authorization and freshness.
The [XZ verification receipt][verify-xz-replay] counts five replays with
169,263,416 source bytes read and zero compressed writes. With diagnostic
history accounting and the original Source caps, the self-query now reaches
rooted BCR Source writes before hitting 2 GiB.

For command Archive history, keep the 1 GiB ceiling and count each exact
logical payload once across transcript slots. Compute the existing summed
forecast first. If it crosses the ceiling, reserve temporary borrowed lookup
tables and compare complete logical bytes after hash routing. Check the
original command's cancellation and deadline between blocks. Allocation
identity can skip repeated visits only. Each transcript retains every record
and its own limit. The additive Process64 guard, native body credits and
conservative published storage forecasts keep their existing checks. This is
a Slug-native admission rule. Independently allocated, packed or hash-colliding
bodies obey the same logical test. The [O3 admission replay][content-history]
reaches the BCR write cap with stock history accounting. Five pinned repeated
TARs contain 812,870,696 regular payload bytes before filtering. The host tmpfs
refuses reflinks, so rooted reuse needs a backing design.

Bazel's `CompressedTarFunction` creates outputs after prefix selection.
Both Slug TAR readers consume and validate discarded entries on the decode
budget. Only a selected file destination debits WrittenBytes. The pinned O3
rerun avoided 885,474 bytes of false write charges and still hit WrittenBytes
in BCR Source bootstrap after locked Query and Generate. [Prefix proof][prefix-writes]

In a private namespace, two overlays read one sealed lower through rooted
`openat2` with separate 32 KiB uppers. Opening a 128 KiB lower file writable
before truncation triggered ENOSPC. Staging a fresh upper file and renaming it
over the lower succeeded with one page. A whiteout and replacement stayed
private. A detached clone preserved device and inode with a new mount ID.
The [installed overlay proof][installed-archive-overlay] pairs the view with
its tmpfs upper by filesystem ID and quota. The mount uses `uuid=null`.
Only no-payload compose gets DAC override for the kernel work directory.
The helper renews the sealed lower for peers and seals both superblocks.
A raw upper writer causes EBUSY. Reap and last-owner release retire credits.

[Rooted replacement][rooted-replacement] unifies Source and patch staging.
Generated Archive and File use [the same staging on overlays][layered-writes].
Archive leaf opens reuse the prepared parent descriptor after a cancellation
check. The descriptor retires before payload processing.
The target frame is checked under the rename FD. Native proof covers exact
decode and write charges, permissions, mtime and peer isolation.

Logical reservations publish empty histories and paths without mounts. Validate
the full frontier before work. Source declaration preflight preserves the
checked scope's recorded failure. Bound effects and ready terminals retain
priority over one pending writable root per frontier. Staged graph retries
can serve fresh paths while bound roots wait or read a complete batch from
published workspace generations after writer progress. Staged reservation
grants fill the writer's target, with one additional slot available when
existing work stalls on a repository dependency. Preflight checks each offer
and counts the same bounded batch against live General and Source root slots.
A drained writer can carry a wholly fresh frontier into its successor's
bounded admission. Standard preflight counts the full reservation batch.
The current and published transcript slots determine freshness. An
authenticated empty terminal can bind directly. The
[deferred binding proof][deferred-root] covers this order and malformed demands.
The [installed archive projection proof][archive-lower] seals 388,931,931
selected bytes from the pinned first Rustc Archive. A second view pays for a
complete checksum of its current source. The [mount owner][archive-mount-owner]
binds each view to its reservation, preserves the digest and decoded length,
and holds both backing charges through seal. The [Archive transaction][archive-command]
binds a claimed overlay and samples its complete successor before publishing
the first record. Exact replay performs no acquisition. The [terminal proof][layered-terminal]
seals the original view and upper, adopts the full history, and renews the
read-only view across two Executes. The [Process backing proof][layered-process-quota]
charges the sealed lower first and contracts the same writable upper to the
remaining bytes and inodes. The [rolling Execute proof][layered-rolling-execute]
binds the contraction to full Process64 admission and accepts later effects on
the same root. [Layered compaction][layered-backing-fit] fits two pinned Rustc
views within a 5.25 GiB bank. The sealed lower uses 1 GiB and the small sealed
upper uses 8 MiB. [Configured dispatch][archive-dispatch] selects the route for a
pending pinned first Archive in an established command mount domain. Frontier
preflight and current Source checks still precede effects. The shared
[image authority][layered-image] validates sealed overlay descriptors. An image
source retains one directory descriptor. Each walk, copy and ELF read prepays
its own working descriptors and scratch through completion. The
[descendant executable proof][layered-descendant] checks the reopened mount by
its actual sealed backing kind and exact plan identity before opening the
tool. The pinned O3 route passes locked Query and Generate. [Shared Archive
history][layered-history] ties the lower to its first published producer. A peer
compares fresh rooted bytes against that credited state before sharing leases.
Without trusted write receipts the configured probe reached Archive record 5
of the second Rust toolchain at the deadline. A verified replay trial hit four
inputs and still timed out. [Layered write receipts][layered-write-receipts] use
the paired mount authority and keep the full framed read of untouched bodies.
When a trusted Archive receipt or write footprint permits discarding the
payload, the reader can send the full rooted stream to an admitted Linux null
device. It keeps the 64 KiB cancellation checks, EOF and current frame checks.
The buffered read remains available when the optional drain is unavailable.
Snapshot streams match the discovered frame on the opened file before
consuming bytes and re-resolve its name at EOF. Directory enumeration checks
the discovered frame on the opened directory. Link reads check it at the held
parent. The full snapshot rechecks every discovered name after capture.
All twelve toolchain Archives now complete. [Command-owned replay][command-owned-replay]
uses the existing verified capture cache and retires its registration with the
command. The pinned O3 self-query reaches the first Archive of
`anyhow-1.0.104`. The [read-only cache route][offline-archive-cache] checks
pinned blobs by SHA-256 under the selected Bazel cache. The configured probe
advances to its graph deadline. [Public commands][offline-cache-command] accept
`--repository_cache=<directory>` as a read-only input. After Generate the
configured run adopts three crates across 956 root compute intervals,
including the aborted interval. The [retry census][offline-retry-census] reaches
the same deadline after 965 progress calls. 683 are path-only and 459 of those
carry one observation. Materialized Lstat appears in 533 calls. Path-only
service takes 116 ms. A second O3 run matches all 1,597 materialized Lstat
demands to the anchored resolver. Of 320 materialized Lstat singletons,
224 are final path facts and 96 are parents. The earlier selected helper
stage 21 EPERM did not recur in three runs with failure-site markers.

[File-read continuation][materialized-file-reads] replays the leading file
route after its first missing fact. It covers the [anchored General read][anchored-file-reads]
and the exact current immutable materialization on the legacy route. New facts
stay within that generation and namespace. The window keeps 32 facts and 256
KiB each for resolver scratch and terminal file bytes. DICE consumes each fact
through its existing keys. A staged turn selected for paths can continue the
leading read after whole-frontier preflight. The published generation and
existing read bounds remain authoritative. Escaping links and unavailable
scratch use ordinary progress.

### Cold repository realization across bounded stages

The [archive floor][configured-archive-floor] pins Bazel 9.2 configured
reachability to the same source and Cargo lock. 315 crate repositories require
314 distinct verified archive blobs. The [rooted extraction corpus][pinned-crate-archive-parity]
matches Bazel on all 13,063 extracted file paths, bytes, modes and mtimes.
A fresh Slug command acquires each blob,
and the General driver retains its tickets after adoption. The original
single-scope self-query recipe needs REPLAN. The O3 attempt stops at the graph
deadline with 40 attempts, 62 tickets and four Source roots at its last crate
adoption. Peak backing is 8,306,253,824 bytes under the 8 GiB limit.

Separate staging authority from completed immutable repository ownership.
Bzlmod and Loading still determine the exact request and its recorded inputs.
Core moves a completed generation to a bounded, read-only publication and
retires the write-side reservation, history buffers and descriptors after
quiescence. Later stages replay the publication against current exact inputs
under a new scoped acquisition lease. A request-wide owner bounds cumulative
work and total retained storage, propagates cancellation and keeps the prior
accepted graph until final validation. Every stage keeps its source, root and
native safety limits. The cold command stages its own inputs from a fresh
destination.

Use the [Stage 5 cache contract](05-bzlmod-and-repository-graph.md#56a-repository-semantic-owner-materializer-and-remote-reuse-contract).
Bazel 9.2 `LocalRepoContentsCache` pairs predeclared identity with revalidated
recorded inputs. Zabel `restoreOwnedDurableRoot` and its readable closure
illustrate separating prepared root lifetime from scratch. Both guide
Slug-native storage; DICE remains the semantic owner.

[Finalized workspace slots][finalized-workspace-slots] separate immutable
read views from writable roots after sealing. [Staged archive reads][archive-stage-reads]
keep exact reservations, and [request-bound replay][archive-stage-transcripts]
authenticates replay under a new writer lease on the original deadlines and bank.

[Configured staging][configured-archive-stages] drains the former writer and its
registry and DNS work before a retry. [Staged Source reads][configured-staged-source]
keep captured data under the request lease. [Staged Process replay][configured-staged-process]
preserves read-only backing and exact transcripts, including nonzero Execute output.
A failed successor checksum preserves the prior accepted graph.

[Publication admission][configured-publication-admission] separates per-writer
slots from retained General roots. The native test publishes two archives with
one slot per stage and reads both after rejecting a third reservation before
resource use. The installed configured fixtures retain exact Source reads and
rollback with two slots per writer. Production retains its existing stage policy.

[Layered Archive publication][archive-view-ownership] verifies the upper, the original
data root and the detached read-only mount before closing the verification
handles. The detached mount then supplies both the rooted reader and the
initial Execute token. Reads check its mount identity and frozen filesystem
facts. Execute transfers the token through the existing linear protocol and
retains a separate successor only after a successful transfer.

Pack eligible sealed Archive mounts at writer retirement after DICE and native
jobs drain. The drain admits only the pack job while ordinary admission stays
closed. The installed runner moves untouched tokens into fixed slots on a detached
read-only parent and verifies the original mount identities after helper reap.
The parent holds all backing charges. Streaming readers pin their existing
charged descriptor. New reads cross only their verified slot before ordinary
rooted IO.

[Request work admission][staged-request-work] carries the six unused work
allowances across the exact retiring scope. Each successor must satisfy both
its per-stage limits and the remaining request limits.

[Selected replay][staged-selected-replay] stays on the command after
Query/Generate finish. Preparation holds the original scope, and the final
configured graph can advance through writer scopes with the exact records.

The [staged pinned trial][staged-pinned-cquery] completes Query and Generate
and crosses eleven writer handoffs. The configured graph hits the work
deadline within the native ceilings. [Phase attribution][staged-cold-attribution]
records 6.38 s of root compute and 10 configured-phase adoptions at a one-root
threshold, and 3.14 s and 51 adoptions at sixteen roots. Handoffs take about
19 ms in either run. [Sealed replay][sealed-request-context] depends on the
request and exact published slot, so writer changes preserve the DICE result.
Live work still depends on the current writer. [One-root
reruns][staged-cold-retained-pressure] reach 51 configured-phase adoptions
before a 67,109,520-byte XZ allocation refuses in the nightly toolchain.
The published host-tool root still owns 311,249,016 bytes of file storage.
[Preparation retirement][preparation-retirement-probe] releases 192,520 bytes
before configured evaluation. [Published Archive bodies][published-archive-bodies]
share storage within the active request across writer leases. The successor
verifies the pin and its full rooted writes before sharing. Pinned configured
evaluation completes four Archive extractions at 402,017,033 peak retained
bytes and hits the work deadline. [Verified decoded replay][request-archive-replay]
follows the request through writer handoffs. Each writer verifies its current
pinned input and charges its own work. Replay stays evictable and the request
releases its registration at teardown. The one-root probe completes six
extractions. An earlier sixteen-root probe hit XZ memory admission in projected
Archive work. [Projected Archive bodies][projected-archive-bodies] reuse the
exact request publication after comparing the entire rooted file. The matched
run publishes the nightly Rust toolchain at 397,288,382 peak retained bytes and
reaches `ForeignReservation` in the `rules_cc` configuration repository.
[Staged Source symlinks][staged-source-symlinks] bind the exact sealed Source
to the request across writer handoffs. Native links and routed reads recheck
that data in the current scope. [Staged Execute][staged-source-execute] retains
the detached read-only token in bounded request custody across writer
retirement. The successor checks the exact actor row and current manifest
before helper attachment. The configured fixture verifies original bytes and
the actual exit after handoff. The pinned rerun publishes 25 `rules_cc` Execute
records and adopts the configuration repository. The work deadline falls
in later configured graph computation after a 54-path Lstat Need led by
`rules_rust+/ffi/cc`. Request teardown releases custody.
[Projected XZ replay][projected-xz-replay] publishes the decoded TAR after the
lower mount is sealed and attested. The successor verifies its pin through EOF
and reuses the TAR. The pinned run records the first Tinyjson Archive, then the
next Source bootstrap requests 2 GiB with 7,131,455,488 bytes live under the
8 GiB backing cap, after eviction of all decoded replay. The [backing
census][frozen-archive-capacity] attributes 2 GiB to the two sealed compiler
lowers. The shared read-only seal admits each at 512 MiB using attested tmpfs
usage. The pinned rerun completes the Source bootstrap, starts `anyhow`
adoption, and reaches the next `libc` repository's filesystem work before the
original work deadline. The [crate backing census][small-sealed-archive-tiers]
models 5.04 GiB for 314 projected archives under the earlier quotas and about
565 MiB under the new classes. The model counts archive file pages and
minimum uppers. The pinned run starts `libc` adoption and reaches `tokio`'s
first Archive at the work deadline. The phase split assigns 7.53 seconds to
the prefix before selected-source preparation. Completion capture takes
3.46 seconds for Query and 2.11 seconds for Generate. [Selected digest
evidence][selected-sealed-image-digests] traces 8.36 GB of bounded digest reads
against physical tool archives. The full consuming seal now retains SHA-256
with each admitted packed file frame. Image observations still check the
current scope, mount, name and exact opened file before and after using that
digest. Host files and absent evidence use the full bounded reader.
The pinned run reads 44.7 KB at those digest sites and reaches a TAR mode
refusal in `pathdiff` 0.1.0. [Tagged TAR modes][generated-tar-mode-tags] remove
the redundant file type before applying the permission allowlist. Bazel 9.2
preserves mode and bytes for four pinned archive samples, including regular
files at 0640 and 0664. The mode-only rerun reaches an all-NUL timestamp in
`pathdiff`'s Cargo manifest. The generated TAR parser assigns that encoding
the Unix epoch, as Bazel does for the pinned file. Three locked archives use
it. The [backing census][pinned-archive-backing-census] reproduces the refusal
at `semver` 1.0.25 under the 8 GiB cap. `cargo-util-schemas` and `pathdiff`
each hold a 2 GiB writable upper after a first Archive projected from a sealed
lower. [Projected uppers][projected-archive-upper] start at 256 KiB. Reads and
terminal seals use that capacity. The original first-write transition prepays
the full Archive quota delta. Execute prepays its verified remaining Process
capacity. The view keeps its identity and same-bank custody through reap. The
pinned rerun passes the `semver` backing refusal and reaches `mio` adoption.
The graph reaches the work deadline with 5.89 GiB peak backing and no backing
refusal. The configured phase has 971 root-compute intervals totaling 8.27 s.
Full graph parity gates comparative timing.

The [frontier census][retry-frontier-cost] retires metadata-only continuation
after it adds two facts. Reservation and multi-demand path frontiers account
for 2.21 s and 2.33 s of root computation. Existing File lookahead supplies
242 tail operands. [Reservation batching][reservation-key-census] reduces
reservation-bearing retries and reaches the first `tracing` File record at
7.32 GiB peak backing. The [source digest census][source-digest-cache] finds
835 MB rehashed on the same immutable states. Realizations reuse the exact
v2 digest from the state and still compare full transcripts. The pinned O3
rerun starts `socket2` adoption and reaches a `tokio-macros` File record
before the work deadline. The configured graph comparison is still pending.
The [pinned Git probe][pinned-git-cquery] isolates the locked
`sorted_vector_map` target and reaches the original Git rule.
[Repository progress][repository-progress] accepts Bazel's optional positional
string and returns `None` during replay. Hosted Git remains open under the
no-network Execute policy. With a [pinned local mirror][git-mirror-listing],
the original rule lists its accepted workspace, retains all 553 matching
files and publishes four matching strip-prefix links. The 6,236-byte Semver
`BUILD.bazel` write then refuses the full projected-upper growth under the 8 GiB
bank. [Operation-sized uppers][operation-upper-growth] admit staged File and
Template bytes, one page for a link and inode space for deletion. Growth uses the
seal's size classes and the existing writable inode ceiling. A later Archive
still reserves full capacity. The installed helper preserves the paired view
and backing custody through reap. The pinned rerun publishes the Semver write
and reaches the graph work deadline without a backing or retention refusal.
The [configured frontier census][configured-frontier] records 1,056 completed
attempts before the deadline. Multi-path and workspace-operation frontiers
account for the largest measured intervals. The receipt pins the Bazel 9.2
`CrateInfo` row for the locked Git target. [Projected upper composition][writable-inodes]
sets the writable Archive inode ceiling once. Remounts require a larger byte
class. Process admission and readonly compaction still use measured inode use.
The pinned run publishes the `smallvec` File record before the graph deadline.
[Physical observation selection][physical-demand-roots] snapshots roots by
requested namespace. The stock pinned trace checked 27,221 roots, including
945 requested roots. All 903 checks in the rerun were for requested roots.
Mixed batches keep whole-batch preflight and the post-I/O association check.
[File replay][file-replay] compares path, mode and full bytes before sharing the
recorded body. Request and predecessor checks still run. The pinned query
reuses 1,927 bodies covering 835,763 bytes during configured evaluation and
reaches the work deadline with the optional stage observer disabled. The
[six initial XZ inputs and five replays][query-preparation] are covered by the
[current O3 profiles][critical-profile]. Each initial input has one XZ block.
Sealed comparison and realization account for most attributed SHA-256 samples.
The [packed-body census and proof][packed-seal-digest] find about 1 GB of
repeat seal hashing. Each charged packed owner stores a digest earned by a
complete ordered byte comparison. Current file, scope and frame checks keep
their existing authority. Realization keeps its original hash stream.
[The realization census][distinct-workspace-digest] finds no repeated complete
workspace hash. Two distinct toolchain trees account for 1.64 GB of packed bytes.
Both exact v2 digests match the stream from their existing seal reads.
[Native realization][native-workspace-digest] defers the digest to that read.
One encoder handles native and ordinary derivation, including ordered Source
bindings. Native verification fills the state memo after the complete stream
and final scope checks. The memo remains outside structural equality.
[Post-seal profiles][presorted-path-union] attribute an order scan to path
observation growth. The merge retains stored hashes and commits ascending
unique rows directly. The default baseline spends 6.87 s computing the graph
and 6.35 s progressing native retry demands. In the default candidate run,
28 of the 29 missing crates have yet to offer a workspace operation.

The [exact target closure][configured-dependencies] has 17 Slug crates and
59 rules_rust helper crates. Bazel's `somepath` reaches Smallvec through
`cargo_toml_env_vars`. One O3 Slug run adopts all 17 Slug crates.
Another reaches a Starlark function-owner peak refusal during Kotlin
registration via `@rules_java//java:defs.bzl`. Keep Bazel's registration
expansion and the 64 MiB cap. [Owner admission][function-owner-admission]
charges the actual row graph and full catalog storage. A later pinned control
reproduces the intermittent refusal with a fixed scratch forecast based on
all references. The [bounded catalog memo][catalog-memo] charges lookup work
and grows for distinct allocations. Complete the pinned query on the original
work deadline.

The [remaining closure census][remaining-frontier] adopts 47 of 76 Bazel crate
repositories on the current-thread runtime. A same-retry Lstat trial supplies
97 facts and reaches the same closure. Bounded DICE trials reach 54, 64, 74
and 75 with 4, 8, 12 and 16 workers. The last run offers `synstructure` before
the deadline. [Focused O3 checks][dice-qualification] pass in both runtime
modes, including WorkspaceRuntime cancellation and reopening. Both pinned
runs still reach the deadline. Sampled process-family memory peaks at 761 and
978 MiB over the respective stopped prefixes. Complete exact provider parity
and the matched memory gate before adopting a scheduler change. Native
Archive progress stays serial.

The [O3 phase trace][source-cutoff] adds 56 path facts, including four file
bodies, through the existing continuation in an 894-attempt prefix. Four
Source bootstraps complete. The fourth population reaches the original
deadline while reading the `rules_rust+` TAR payload. The selected helper's
intermittent stage 21 refusal recurs once with the stock image. Subsequent
traced replays pass helper setup.

[Archive decoder offsets][archive-offsets] are private to each BCR or generated
decoder on Unix. The decoder borrows its verified descriptor and reads from
byte zero with positioned reads. Both paths keep scoped decode limits, codec
EOF checks and rooted TAR writes. The interleaved decoder test verifies
complete bytes and the original file position.

[Selected scratch equality][scratch-equality] recognizes shared immutable
owners. Independently owned values still compare the complete request and
bytes. The O3 trace attributes 1.73 seconds of summed comparison time to the
same payloads before configured evaluation. Both traced runs hit the original
deadline before publishing the provider.

[Regular image copies][sealed-image-copy] share a rooted streaming path for
trees and leaves. A digest from the opened sealed Archive member must match
the certificate. Other sources hash the stream. Both copy all bytes through
EOF, recheck the FD and name, and verify the staged size and mode. The pinned
Query hashes 6 MB during copying. Configured evaluation still stops before
`CrateInfo`. The sampled run also reproduces the Kotlin registration refusal
at the function-owner reference payload storage forecast. The bounded
[descriptor memo][descriptor-memo] admits every lookup and each growth before
allocation. The pinned 476-reference owner uses one distinct memo entry.
Both configured reruns admit the owner and reach the original work deadline.

[Reference table scratch][reference-tables] applies the constructor's full
per-descriptor allowance when a distinct descriptor first reaches the tables.
Every occurrence pays for its ordinal and lookup. Both configured reruns
admit Kotlin registration with 2 MB of joint forecast headroom. The sampled
run reaches the graph deadline, with copying, path hashing and table growth
among the leading CPU samples. The pinned provider comparison remains open.

[Native launch admission][launch-deadline] floors the original scope to
whole milliseconds. Below one millisecond it records `WorkDeadline` on that
scope. Both O3 configured runs report the typed refusal during the trusted
operation stage. One millisecond and earlier cancellation pass the boundary
checks.

[Configured detector stacks][detector-profile] place 77 of 85 path-hash and
33 of 34 table-growth samples in its event handler. [Stable slot
retirement][detector-retirement] shares the structural key, releases outgoing
edges on state transitions and keeps placeholders with incoming edges. O3
checks cover ordered diagnostics, replacement, cancellation and installed
replay. The full pinned query still reaches the original graph deadline
before publishing `CrateInfo`.

[Host glob observation accumulation][glob-prefix] preserves first-owner
identity, sorted conflicts and the first terminal prefix. At least 128 of
1,331 baseline configured samples include traversal epoch construction.
The O3 candidate records zero of 1,753. XZ decoding still leads Query
preparation. The 16-worker diagnostic replays adopt all 76 crates and reach
the `serde_core` retained-visit refusal before the original deadline.

[Shared source mapping accounting][source-mapping-facts] clears focused
`serde_core` at the same 131,072 retained-visit limit. Its 18,247 mapping row
occurrences use 2,531 distinct backing rows. Both full replays reach the
graph deadline before the provider.

[Validated epoch merges][validated-epoch-union] reuse whole backing maps when
they retain the original observation owners. Source resolution and package
routes use the left-biased union. Host glob traversal and symlink batches
use the shared accumulator, preserving sorted conflicts and terminal prefixes.
The default and 16-worker graph runs reach the deadline before the provider.
The stock helper's intermittent stage 21 EPERM remains open.

[Configured dependency preparation][dependency-preparation] borrows the
deduplication keys and records replacements only for structural changes.
The O3 exact provider gate still stops at the original deadline. Failure-only
helper markers classify a known descriptor refusal. The genuine intermittent
refusal did not recur under that diagnostic. All four failures in the broader
Analysis sweep reproduce on the baseline under the same harness.

[Analysis failure events][analysis-failure-events] share the target-local batch
between DICE activation and the typed terminal. The four baseline cases pass
in the default-feature O3 sweep. Build prints the failure prefix once.

[Shared package lookups][declared-package-sharing] dispatch one DICE inventory
request per package per dependency batch. Each slot contributes its frontier
once. Once the package frontier resolves, targets borrow the inventories and
preserve dependency order, configuration and source admission. The 16-worker
pinned lane adopts all 76 crates and reaches terminal selection at the deadline.

[Core observation unions][core-observation-unions] share validated command,
certificate and selected-source backings. O3 tests preserve the first owner
and stale-source checks. The terminal markers were unreached in these reruns.

[DICE activation history][dice-activation-history] stores the latest transition
inline. Pruning visits keys with older rows and preserves the predecessor of
the oldest live transaction. O3 lifecycle and installed replay tests pass.
Both pinned configured runs still reach the work deadline before `CrateInfo`.

[Workspace replay][workspace-replay-admission] keeps matched requests on the
stack. Execute reuses the completed Process predecessor and still checks its
current limits, manifest and cumulative history. The default O3 prefix
replays 11,951 records and reuses admission for 3,517 Process predecessors.
Read-view manifests check row disjointness and measure owned metadata at
construction. The checked charge shares the immutable row allocation. Each
replay still validates the views against its current executor.

[Selected syscall entry][selected-entry-defer] retains the stopped task when
its guard is pending. The supervisor processes kernel status and retries the
guard on the original clock. The reduced pinned Query reproduces stage 21
EPERM at this boundary.
The forced pause passes after the fix, along with the installed denial checks.

[Helper control reads][helper-control-receive] classify EOF in the frame
receive. Closure requires an accepted Done, and stream drain and monitor-reap
proof still gate publication. A test-only longer clock exposes the next
configured publication refusal on `proc_macro2` with the native caps intact.

[Archive-to-Process replay][archive-entry-replay] uses the completed Execute
record only when it owns the exact predecessor at the requested index.
New transitions still scan the tree. Every request checks its manifest,
working directory and cumulative history before exact replay comparison.

[runtime-layers]: wp1225-selected-runtime-layers-2026-11-30.json
[runtime-replay]: wp1225-selected-runtime-replay-2026-11-30.json
[selected-status-wakeup]: wp1225-selected-status-wakeup-2026-11-30.json
[runtime-backing]: wp1225-selected-runtime-native-backing-2026-11-30.json
[runtime-placement]: wp1225-selected-native-tool-placement-2026-11-30.json
[runtime-payload]: wp1225-selected-native-tool-payload-2026-11-30.json
[epoch-credit]: wp1225-native-epoch-transition-2026-11-30.json
[archive-body-sharing]: wp1225-pinned-archive-body-sharing-2026-11-30.json
[self-distdir]: wp1225-self-query-archive-distdirs-2026-11-30.json
[source-write-census]: wp1225-self-query-write-census-2026-11-30.json
[selector-error]: wp1225-select-no-match-error-2026-11-30.json
[bootstrap-order]: wp1225-self-query-bootstrap-order-2026-11-30.json
[self-crate-closure]: wp1225-self-query-crate-closure-2026-11-30.json
[verify-xz-replay]: wp1225-verify-xz-replay-2026-11-30.json
[content-history]: wp1225-content-history-2026-11-30.json
[prefix-writes]: wp1225-prefix-write-accounting-2026-11-30.json
[rooted-replacement]: wp1225-rooted-replacement-2026-11-30.json
[deferred-root]: wp1225-deferred-root-2026-11-30.json
[layered-writes]: wp1225-layered-writes-2026-11-30.json
[installed-archive-overlay]: wp1225-installed-archive-overlay-2026-11-30.json
[archive-lower]: wp1225-verified-archive-lower-2026-11-30.json
[archive-mount-owner]: wp1225-archive-mount-owner-2026-11-30.json
[archive-command]: wp1225-archive-command-successor-2026-11-30.json
[layered-terminal]: wp1225-layered-terminal-2026-11-30.json
[layered-process-quota]: wp1225-layered-process-quota-2026-11-30.json
[layered-rolling-execute]: wp1225-layered-rolling-execute-2026-11-30.json
[layered-backing-fit]: wp1225-layered-backing-fit-2026-11-30.json
[archive-dispatch]: wp1225-layered-archive-dispatch-2026-11-30.json
[layered-image]: wp1225-layered-image-authority-2026-11-30.json
[layered-descendant]: wp1225-layered-descendant-executable-2026-11-30.json
[layered-history]: wp1225-layered-archive-history-2026-11-30.json
[layered-write-receipts]: wp1225-layered-write-receipts-2026-11-30.json
[command-owned-replay]: wp1225-command-owned-archive-replay-2026-11-30.json
[offline-archive-cache]: wp1225-offline-archive-cache-2026-11-30.json
[offline-cache-command]: wp1225-offline-cache-command-2026-11-30.json
[offline-retry-census]: wp1225-offline-retry-census-2026-11-30.json
[anchored-file-reads]: wp1225-anchored-file-reads-2026-11-30.json
[materialized-file-reads]: wp1225-materialized-file-reads.json
[configured-archive-floor]: wp1225-configured-archive-floor-2026-11-30.json
[finalized-workspace-slots]: wp1225-finalized-workspace-slots-2026-11-30.json
[archive-stage-reads]: wp1225-archive-stage-reads-2026-11-30.json
[archive-stage-transcripts]: wp1225-archive-stage-transcripts-2026-11-30.json
[configured-archive-stages]: wp1225-configured-archive-stages-2026-11-30.json
[configured-staged-source]: wp1225-configured-staged-source-2026-11-30.json
[configured-staged-process]: wp1225-configured-staged-process-2026-11-30.json
[configured-publication-admission]: wp1225-configured-publication-admission.json
[archive-view-ownership]: wp1225-archive-view-ownership.json
[staged-request-work]: wp1225-staged-request-work.json
[staged-selected-replay]: wp1225-staged-selected-replay.json
[staged-pinned-cquery]: wp1225-staged-pinned-cquery.json
[staged-cold-attribution]: wp1225-staged-cold-attribution.json
[sealed-request-context]: wp1225-sealed-request-context.json
[staged-cold-retained-pressure]: wp1225-staged-cold-retained-pressure.json
[preparation-retirement-probe]: wp1225-preparation-retirement-probe.json
[published-archive-bodies]: wp1225-published-archive-bodies.json
[request-archive-replay]: wp1225-request-archive-replay-probe.json
[projected-xz-replay]: wp1225-projected-xz-replay.json
[frozen-archive-capacity]: wp1225-frozen-archive-capacity.json
[small-sealed-archive-tiers]: wp1225-small-sealed-archive-tiers.json
[selected-sealed-image-digests]: wp1225-selected-sealed-image-digests.json
[generated-tar-mode-tags]: wp1225-generated-tar-mode-tags.json
[pinned-archive-backing-census]: wp1225-pinned-archive-backing-census.json
[projected-archive-upper]: wp1225-projected-archive-upper.json
[retry-frontier-cost]: wp1225-pinned-root-frontier-cost.json
[reservation-key-census]: wp1225-pinned-reservation-batch.json
[source-digest-cache]: wp1225-pinned-source-digest-cache.json
[pinned-crate-archive-parity]: wp1225-pinned-crate-archive-parity.json
[pinned-git-cquery]: wp1225-pinned-git-cquery-frontier.json
[repository-progress]: wp1225-pinned-repository-progress.json
[git-mirror-listing]: wp1225-pinned-git-mirror-listing.json
[operation-upper-growth]: wp1225-pinned-operation-upper-growth.json
[configured-frontier]: wp1225-pinned-configured-frontier.json
[writable-inodes]: wp1225-projected-archive-writable-inodes.json
[physical-demand-roots]: wp1225-physical-demand-root-selection.json
[file-replay]: wp1225-file-replay-body-reuse.json
[query-preparation]: wp1225-pinned-query-preparation.json
[configured-dependencies]: wp1225-pinned-configured-dependencies.json
[function-owner-admission]: wp1225-function-owner-physical-admission.json
[catalog-memo]: wp1225-function-owner-catalog-memo.json
[descriptor-memo]: wp1225-function-owner-descriptor-memo.json
[reference-tables]: wp1225-function-owner-reference-tables.json
[remaining-frontier]: wp1225-configured-remaining-frontier.json
[dice-qualification]: wp1225-bounded-dice-qualification.json
[source-cutoff]: wp1225-source-population-cutoff.json
[archive-offsets]: wp1225-archive-input-offsets.json
[launch-deadline]: wp1225-native-launch-deadline.json
[detector-profile]: wp1225-configured-detector-profile.json
[detector-retirement]: wp1225-configured-detector-retirement.json
[glob-prefix]: wp1225-host-glob-observation-prefix.json
[source-mapping-facts]: wp1225-source-mapping-retained-facts.json
[validated-epoch-union]: wp1225-validated-observation-union.json
[dependency-preparation]: wp1225-configured-dependency-preparation.json
[analysis-failure-events]: wp1225-analysis-failure-events.json
[declared-package-sharing]: wp1225-declared-package-sharing.json
[core-observation-unions]: wp1225-core-observation-unions.json
[dice-activation-history]: wp1225-dice-activation-history-storage.json
[workspace-replay-admission]: wp1225-workspace-replay-admission.json
[selected-entry-defer]: wp1225-selected-entry-defer.json
[helper-control-receive]: wp1225-helper-control-receive.json
[archive-entry-replay]: wp1225-archive-entry-replay.json
[critical-profile]: wp1225-current-critical-profile.json
[packed-seal-digest]: wp1225-packed-seal-digest.json
[distinct-workspace-digest]: wp1225-distinct-workspace-digest.json
[native-workspace-digest]: wp1225-native-workspace-digest.json
[presorted-path-union]: wp1225-presorted-path-union.json
[scratch-equality]: wp1225-selected-scratch-equality.json
[sealed-image-copy]: wp1225-selected-image-copy-digest.json
[projected-archive-bodies]: wp1225-projected-archive-bodies.json
[staged-source-symlinks]: wp1225-staged-source-symlinks.json
[staged-source-execute]: wp1225-staged-source-execute.json

## Compatibility and semantic owner

Evaluate actual originals through one general API; remove GCC ProbeForm/argv/
expected-effect and Homebrew selectors together. No caller/source/tool profile
selects semantics or permission. Exact admitted Bazel 9.2: operation order,
String/Path/Label arguments, env override/removal, cwd/quiet suppression, actual
normal exit code and Latin1 streams, sequential effects including nonzero writes.
Slug-native: display/physical identity, bounded Linux Host sampling and quotas,
completion-batch quiet=False timing/cross-stream order, infrastructure refusals.
Networking, async, arbitrary Host mutation, cross-command process replay and
unadmitted nodes/escaping links are unsupported. Preserve admitted encoding;
do not infer arbitrary Java Unicode/template parity. Pinned API anchors are in
[the API contract](wp1225-repository-api-source-contract.md).

Bzlmod owns immutable full descriptor/reservation, operation, predecessor/next
state, record, transcript, epoch and terminal realization. Core alone owns root,
mutation, children, backing/FDs, quiescent capture, adoption and release. DICE
stores no native Arc/FD/reader/sink/registry/child. On Need, extract request,
drop transaction/drain cancellation workers, perform native work, inject complete
immutable observation and reevaluate. No shared mutex, transaction or Starlark
evaluation spans child work; see [DICE](../../../../docs/developers/dice.md).

Loading may stage up to eight disjoint File writes and 64 KiB of bodies before
an observation or effect result. The evaluator checkpoint limits lookahead.
Only the first File carries a predecessor. Core binds each later operand to the
actual accepted transcript and checks scope, rooted state and admission. Each
write has its own record. [File evidence](wp1225-ordered-file-frontier-trial-2026-11-29.json)

## Physical root, spelling and repeated attachment

Closed Core `Arc<RepositoryPhysicalRoot>` contains display_root, nonzero instance,
checked rootFD/dev/inode/mount identity, backing lifetime and positively admitted
backing/control/FD credits. The rolling detached mount token and setup userns
authority belong exclusively to native mutable progress; sources retain sealed
backing without any mount operation or mutation method.
Reserve before original evaluation exposes Path text. All GENERAL workspace
roots start quota-backed in Archive mode; legacy plain archive realization stays
unchanged. No TempDir process bind, copied root, unsupported archive-mix shortcut,
privileged fallback or keeper process is selected.

Trusted setup attaches incoming detached lease DIRECTLY via move_mount in its
proven owner context, then creates/transfers NEXT detached clone from the ACTUAL
ATTACHED root before cap drop/payload. Current token is consumed, never reused.
Core authenticates/owns next token but cannot launch it until current child and
descendants quiesce, complete snapshot and current record acceptance. Exclusive
progress capability controls token rollover; sources gain no mount authority.
The inactive linear native primitive binds the complete reservation, operation
index, predecessor and original backing. Pending successors expose no usable
lease before a borrowing quiescent-completion receipt. The owned runner alone
joins an opaque exact-request/root-bound reaped capture to actual native progress
and constructs this receipt. Native descriptor/retained credits follow every consuming
transition and retire after their actual descriptors and immutable payloads.

No detached-anchor cloning or mount pool is used. The fixed Rust three-launch
gate exercises owning-namespace attachment, pre-write successor transfer, setup
FD retirement, actual reap, original-root snapshot and accepted record before
the next lease becomes usable. The fixed-write thread clears effective/permitted/
inheritable/ambient capabilities and sets no-new-privileges; trusted libtest
infrastructure may retain other privileged threads. General-runner privilege
retirement and untrusted confinement remain production gates. The fixture does
not prove detached creation from fstat facts alone: trusted setup provenance
remains explicit. The command/quota and owned runner below integrate initial
admission, same-backing shrink, pre-payload handoff, general completion/next-token
return and trusted non-execute advancement. The actual CLI proof covers full
helper-process capability retirement and representative confinement/lifecycle;
the older fixed libtest fixture alone still makes none of those claims.
Adoption transfers the SAME root Arc; sealed roots cannot mutate. Native source
leases/readers retain it until the last user closes; Arc clones duplicate no FD.

Use stable collision-safe normalized absolute spelling from FULL workspace/repo
owner identity; check structural collisions. Fresh command gets fresh backing
and instance at that SAME spelling. Materialization(A)/path and
Materialization(B)/path remain distinct while overlapping. Each child binds its
selected generation there; strings/argv/bodies are never rebased or rewritten.
Core may have no Host path at that name. No path-only lookup, canonicalize,
proc-magiclink alias or global replacement grants authority. Raw Host-path
runfiles consumers refuse inaccessible roots; published runfiles use existing
durable SourceBacking until a real alias has separate access/lifetime/ABA proof.

### Selected repository process views

Cross-repository visibility uses the command's common owning user namespace,
with fresh mount/PID/net/IPC/UTS namespaces on each launch. The exclusive native
command owns an optional credited `NativeMountDomain`: its first successfully
reaped bootstrap seeds a checked CLOEXEC duplicate of the actual owning userns
descriptor; later roots must match its workspace lease, original source scope,
resource bank and namespace. No mutex spans launch. The descriptor-free source
claim domain, backing, sealed data root and source readers never retain this
setup authority. Native process-view controllers may retain sealed data roots;
there is no reverse reference from data to controllers.

`FinalizeArchive`/`FinalizeProcess` are trusted no-payload setup modes. They
consume the current initial/rolling RW token, attach it in its actual owner
context and mint a clone from that actual attachment. `mount_setattr` on the
detached clone sets and attests per-mount RO/NOSUID/NODEV, preserving executable
file modes and existing backing quotas. Finalization creates no Execute record,
advances no operation index and never creates cwd content. A pending RO clone
becomes a usable finalized view only after actual namespace/helper/monitor reap
and the existing full-history, complete-tree, same-root materialization seal.
The runner closes its control endpoints and pidfds after reap and stream EOF,
then returns their descriptor credits before same-root verification. Stack and
temporary-backing credits stay with the worker until disposal.

A later setup consumes each selected RO token, attaches it at its stable display
and mints/attests its RO successor while attached. Transfer is sequential: one
incoming token FD, then two returned attached/token FDs per row; nonce, operation
index and slot authenticate the private exchange. Root and every view successor
must validate before the final payload ACK. Successors stay pending until actual
reap; cancellation retains the entire command, batch and credits until cleanup
establishes death. At most128 views fit the unchanged2MiB plan; the existing
512-inode scaffold and transient descriptor allowances are forecast before any
setup effects. No sealed-FD clone, Host alias, proc reopen, copying or keeper is
an alternative source of mount authority.

The inactive semantic path now requires a pure selected-view manifest on each
Execute: full Spec plus final State (including reservation/instance/display/
lease/policy/mode/tree), without recursively retaining source transcripts.
Canonicalization rejects duplicate/overlapping/self/foreign-command views and
keeps the128-view bound. Full request equality and exact prefix replay include
the manifest. Loading must supply the declaration set at each original prefix;
later discoveries must not rewrite an earlier completed Execute. Its original
integration remains pending.

Core snapshots the COMPLETE supplied selected request/result set and closed
native rows under the existing actor mutex, compares full foreign semantics
outside it, then authenticates every actual source root/controller/domain.
Every member is admitted before setup effects; argv never predicts visibility.
The exclusive command checks out all controllers locally. One covered request
and nonce/root binding is shared by the batch and ordinary runner. All RO
successors validate before payload ACK and actual reap precedes normal complete
snapshot/record acceptance and controller restoration. The actor rechecks the
same-token full associations before exposing the updated command; a refusal
discards private completion after actual death. No actor lock, evaluator or DICE
transaction spans child work.

Pure storage forecasts partition owned operation/Spec/reference metadata from
complete referenced source State allocations; standalone totals remain complete.
Native owned-only accounting requires canonical data-root coverage. Pointer-only
coverage can establish allocation lifetime before input credit, never semantic
authority; uncovered foreign input pays the total before exact comparison and
canonical rehoming. Mutable body/history visitors exclude source State bodies.
Data-only dependency guards follow covered requests, captured bindings, credited
transcripts (including later trusted mutation), terminal receipts and actor rows.
The command epoch drops before its dependency union. Terminal guards keep only
referenced source data, while sealed output data roots retain no history,
controllers or namespace authority. Current-manifest guards and accumulated
history guards remain separate, so changed declarations do not lose old inputs.

Foreign native association, image, selection, acceptance and seal comparisons
memoize exact State/body pairs in prepaid phase-local tables. Strong operands
prevent address reuse; misses compare source bodies in64KiB chunks with original
scope/activity checks, including on memo hits.131072 pairs per table is an
explicit operational bound. Other existing non-Execute/result byte fields keep
ordinary full equality; this is not a universal preemptible equality claim.
Pure/DICE derived equality is unchanged. Host/legacy acquisition/equality policy
and legacy-only selection budgets remain unchanged. Local/legacy process views
without actual post-profile visibility proof are explicitly unsupported.

[Physical view proof](wp1225-native-process-views-acceptance-2026-11-08.json) and
[selected admission proof](wp1225-selected-view-admission-acceptance-2026-11-08.json)
cover the real early CLI helper,65MiB Archive source, normal semantic records,
nonzero writes, exact replay, canonical foreign projections, unused declared
sources, prelaunch refusals, post-reap association changes and last-owner cleanup.
These close no original Loading, full archive envelope, public Rust, physical
CAS/runfiles under that original route or equivalent-command memory gate.

## Archive envelope and irreversible process transition

The inactive physical-root owner consumes a producer-credited FD from trusted
quiescent setup. It independently checks a directory at the actual tmpfs root
(inode 1 and supported statx mount-root/mount-ID facts), 4096-byte pages and
the exact selected quota pair. A mount-root bit alone does not admit a bind
of a tmpfs subdirectory. It never opens a display path or retains mount tokens.
An explicit native resource bank pays syscall scratch, complete retained guards,
FD slots and declared backing-capacity allowances. One closed shared backing
credit binds the full reservation and original physical identity; builder,
sealed root and all bound mount tokens retain it until their last pin closes.
Arc clones reserve no second quota. Trusted bootstrap prepays backing before
creation and keeps its receipt guard through attestation/binding. No FD, IO or
mount capability enters this shared accounting owner. Rooted observation also
keeps its existing source-scope capture credits; no source-bank cap is increased.
Retained-byte reservations reuse the existing descriptor-budget utility. Backing
allowance is a virtual quota reservation, not a kernel/slab or RSS bound.

Consuming seal compares the full reservation and final mode, verifies every
expected node and every actual directory child, compares file chunks directly
with existing immutable bodies, and checks literal links, modes, EOF and identity.
Mount, root identity and quota facts must still match after verification. The
sealed owner keeps only the final state, not the transcript/history. Its shared
read-only surface offers observation and snapshot-member readers; it exposes
neither File/raw FDs, RootIo, mutation nor mount authority. Each reader holds its
exact root lease and positive credits, compares bytes to the sealed snapshot,
and checks current rooted/FD identity. Descriptors and owned payloads close before
their credits can be reused.

The inactive consuming native progress owner begins only with an actual empty
Archive root. It applies File/Template/Read/Exists/Delete through the rooted
kernels and samples the complete actual tree before accepting each new record.
Exact completed prefix requests replay without rewinding the current tree. It
retains invocation-wide deletion and decoded-archive counters; all errors,
cancellation and partial mutations consume the entire mutable generation.
Archive uses the closed verified native capture handoff below. Execute consumes
the whole command through the owned runner below. There is no generic mutation
or immutable process-result injection callback.

Actual capture records directories, modes, bodies, deletions and admitted literal
internal links under the selected Archive/Process envelope. A prior same-path
body is reused only after actual byte/EOF/identity comparison. Changed bodies
receive exact prepaid Arc allocations; bounded rows and transfer arrays stay
credited. Bzlmod forecasts successor transcript storage from the same accounting
used by completion. Native progress keeps old transcript and captured storage
credited while admitting/constructing the successor; credits accompany both
success and failure ownership paths. Only immutable transcripts project to DICE.

Pinned Archive acquisition reuses the existing checksum-verifying Host/HTTP/distdir
producer and transfers its private temporary file without a compressed Arc or
second capture copy. The selected optional-expectation General slice below uses
a distinct fresh acquisition path while preserving actual same-FD verification. The native handoff verifies bounded actual SHA/EOF and
single-link regular identity on that same FD before rooted extraction. Existing
source acquisition policy remains unchanged; it is not newly confined. Workspace
mutation uses only the held root FD and the existing shared decoder with
512MiB/call and 1GiB/invocation decoded limits. The original SourceServiceScope
identity is pinned before every operation, replay and seal; a fresh scope cannot
reset transport/decode budgets. Exact replay performs no acquisition.

Capture reserves separate FD/control/scratch and128MiB compressed-storage
allowances. Decode retains its existing source buffer/codec credits plus native
temporary-FD/path-set admission. Explicit close precedes handoff. If capture
unlink fails, actual FD/control charges retire but the storage-only allowance
stays conservatively charged, matching existing fail-closed source ownership;
there is no orphan retry registry or cleanup-success claim for that path. Trusted
capture creation excludes outstanding writers until retirement. Complete actual
snapshot and prepaid transcript completion still follow every successful decode.

Trusted deterministic setup excludes other writers. Snapshot equality alone
never proves descendant death or absence of write aliases; Execute requires the
owned runner's exact quiescence capability before capture. Registry association and cross-repository read views now have inactive
implementation/proof below; original integration and production activation
remain packet gates.

Legacy plain archive behavior remains 512 MiB/call, 1 GiB cumulative DECODED,
with its existing bounds. Select general-root Archive mode with **tmpfs size=
2 GiB, nr_inodes=262144, actual page size4096 ONLY**. Keep unchanged decoded
cap1 GiB, terminal131072entry/4MiB-path envelope and existing depth256 deletion
semantics; process limits do not apply before transition. Refuse other page sizes
until the bound is adapted/reviewed. This allowance covers allocation slack;
never debit it from admitted payload or claim size= bounds all kernel memory.

Source-derived data bound: [archive decoder](../../../../app/slug_core_v2/src/runtime/repository_generated_archive.rs)
has1024 headers/call and paths<=256bytes/32components; [terminal manifest](../../../../app/slug_core_v2/src/runtime/repository_filesystem_manifest.rs)
limits logical bodies1GiB and entries131072. For data-bearing entries, sum of
page-rounded storage <=1GiB +131072*(4096-1)=1610481664bytes (<1.5GiB).
The selected2GiB leaves >512MiB additional data-block allowance;262144inodes
exceeds the complete-tree131072entry bound, accommodating root/security-related
inode charging. Actual quota proof must check such charging and admitted literal
link/directory storage, not assume they are free. Kernel inode/slab memory and
owned metadata/control allocations need separate positive credits and workload
measurement. The formula bounds admitted complete states, not arbitrary transient
unbounded writer history; trusted archive mutation must stay bounded and close
replaced outputs. Existing extraction truncates in place, not copy-on-replace.
A scaled shrink proves mechanism, not worst-case envelope or whole-memory fit.

Before FIRST execute: quiesce mutation, authenticate exact lease/predecessor,
admit actual current COMPLETE tree and all cumulative retained process-domain
history, check physical allocated blocks/inodes, then trusted same-superblock
remount to size=64 MiB and nr_inodes=8192. RootFD/dev/inode and strings persist;
verify actual post-remount limits before child launch. Failed admission/remount
refuses generation BEFORE child; never copies/restarts/relabels it. No later
expansion from Process to Archive. Later archives retain old per-call/decoded
caps AND must fit process caps; successful mixed sequences use this SAME root.

The inactive [command/quota component](wp1225-quota-command-acceptance-2026-11-07.json)
implements that first admission with one non-Clone native command owner. It
creates its own empty epoch and owns all unfinished roots and never-used initial
mount seeds. Immutable epoch publication accepts exactly the existing complete
transcript prefix plus one record; equal final trees cannot substitute rewritten
history. Before first Execute, the consuming owner compares the full selected
transcript, asks the current epoch for the exact request (including cumulative
body retention across Process roots), and verifies the actual complete tree
under Process RootIo limits without copying existing bodies. Old projected epochs
and individual native roots cannot mint this admission. Epoch/root/control and
transfer allocations are positively credited; no DICE transaction or lock spans
native work. Archive-only completion keeps its larger envelope.

Trusted setup attaches the consumed seed, checks actual allocated bytes and
charged inodes, shrinks the same superblock and mints a bound successor. The
parent independently observes the Process quotas through its original root FD
before ACK; a closed proof permits one atomic shared backing allowance/mode
reduction with no fallible operation after that update. No expansion or rollback
exists. Failure after commit and before ACK reaps the helper before poisoning
and retiring transition authority, retaining the original root in the consumed
command until disposal. The ready value is closed pending first-Execute
ownership, not a generic process result or quiescence constructor. Only the
owned runner below can consume it with an actual bound reaped capture, complete
the snapshot/record and return the command with its accepted next token.

Fixed Rust native checks cover the real2GiB/262144→64MiB/8192 remount,
unchanged root identity, shared-credit release, failure after commit, page
exact/+1 refusal and measured inode charge8192→8193 before shrink. Process
creates reach ENOSPC at actual used8192. Counts of visible filenames are not
inode-capacity units: [tmpfs](https://docs.kernel.org/filesystems/tmpfs.html)
charges this space for extended attributes as well. Logical entry and physical
inode bounds remain separate. A deleted64MiB+1 history is refused before Execute
while its Archive-only tree can still seal. These are bounded mechanism tests,
not full Archive-envelope exhaustion or equivalent-command memory evidence.

The [native Archive decode test](../../../../app/slug_core_v2/src/runtime/repository_process_launch/archive_envelope_tests.rs)
used the fixed bank and 27+3 clock. Verified gzip streams reached exactly
512 MiB/call and 1 GiB cumulative. One extra byte in either case gave the
corresponding materialization refusal and released the unpublished root. The
original FD measured 1/1/2 pages for 4095/4096/4097-byte files and increased inode
use for an admitted literal link. Four trusted File operations also sealed
exactly 4 MiB of complete paths over 2,305 entries. A matched leaf spelling
with one extra byte refused during capture. Both lanes retired to baseline.
Three verified directory archives sealed 81,921 entries with 89,761 charged
inodes and 15,166,862 bytes of history. Reordering those same archives reached
the history refusal after full decoding, then returned the bank to baseline.
At most 32,768 entries can be added per Archive record. A 131,072-entry command
would retain at least 327,680 entry occurrences across four states, exceeding
16 MiB in entry and path storage alone. Two verified dense archives and a File
filled 1 GiB in both the complete tree and history, with a 24,982,778-byte peak
retained charge. A new byte in the complete tree and a distinct retained byte
in a smaller tree each gave its owning refusal and refunded the bank. The same
launcher supplied a standalone sampler root. It accepted 131,072 entries at
143,616 charged inodes and refused 131,073 after the extra directory succeeded.
Separate mounts filled 2 GiB of pages and all 262,144 charged inode units.
One more page or inode gave repeated `ENOSPC` with stable facts. All three
roots closed their FDs and refunded the bank without transcript publication.

Process snapshot bounds: **8192 entries INCLUDING root**, depth<=64 below root,
each logical absolute demand/path<=4096 bytes (including display prefix), and
aggregate root-relative path bytes plus literal link-target bytes<=1 MiB per
state. Body content retained across command history<=64 MiB, cumulatively with
no refund; shared observed-equal immutable bodies charged once, every new
version charged. Metadata/control arrays, state-version count, descriptors and
scratch also need positive checked credits before allocations; never infer their
memory cost from body bytes. Use 8192 total inode capacity as separate physical
cap; regular-file hardlinks remain unsupported, avoiding hidden inode aliases.

These proposed process bounds are intentionally NARROWER than accepted archive
manifest and [delete](../../../../app/slug_core_v2/src/runtime/repository_delete.rs)
131072 entries/4 MiB paths/depth256. Apply them on process admission and later
process state, not to legacy or pretransition archive-only completion. A valid
archive with 8193 entries/depth65 can complete archive-only but cannot execute.
Absolute4096 matches existing manifest interpretation; accepting a relative4096
PLUS display prefix would widen it. Body/history failure after large prior
archive states is a declared Slug-native process admission limit, not a rollback
or archive compatibility failure. Retain admitted exact/+1 archive regressions.

## Trusted mutation below the same root descriptor

For general roots absent from Core's Host namespace, every trusted filesystem
operation is descriptor-relative: generated file/template application, archive
extraction and prefix creation, delete/no-follow traversal, complete snapshot
and terminal manifest. Adapt `repository_io::apply_generated_repository_file`,
`repository_generated_archive.rs`, `repository_delete.rs` and
`repository_filesystem_manifest.rs` to closed rooted mutation/read primitives.
Reuse credited input-image openat/O_NOFOLLOW component handling; apply archive
budgets and regularity before writes. Do not use Host aliases, proc reopening,
ambient display paths or copying to a second root. Legacy plain roots keep their
existing adapter. Test file→archive→execute→delete→template on the same actual
root while its display path is absent or names an unrelated Host tree.

## Sequence, snapshot, API and freshness

One lease/descriptor/owner/ordinal/index/predecessor-bound sequence covers file,
template, read/exists, archive/delete and execute. Full structural equality,
not digest-only equality, authenticates replay. Complete state includes actual
directories/modes, all regular bodies, deletions and admitted literal links.
Loading deterministic effects consume current state; Core applies only exact
new suffixes. No stale file plan overwrites process output. Read/exists observe
process writes/deletes; normal nonzero exits return actual result AND next tree.
Private consuming QuiescedProcessResult requires descendant death/reap before
snapshot. Pipe EOF is insufficient. Unsupported nodes, instability, overflow,
timeout/cancel/setup/signal/delivery failure kill/reap then discard generation.

Keep128 executes, 1 MiB EACH stream, operational30 seconds. Requested timeout
default600 remains structural; validate argv then strict positive signed-i32
timeout then ALL env string keys then String/None values. Every argv position
accepts actual String/Path/Label; retain ordinary tracked path/Label Needs.
Full base env plus overrides/removals/cwd/quiet/options participate in equality.
Create cwd only in allowed writable root. Use immutable nominal exec_result;
normal bytes Latin1, no synthetic256 for infrastructure refusal.
Quiet=True suppresses forwarding only. Quiet=False selected completion event
delivers stdout then stderr through borrowed current stderr sink, between
surrounding original prints. Reconcile delivered selected-event prefix over
Need retries; no duplicates, sink in DICE or global stderr from Core.

Fresh active EMPTY workspace epoch is demanded BEFORE originals/prepared/
materialization reuse. New operation index ALWAYS samples Host, even equal argv;
only exact current completed index/predecessor replays. Never relabel old records
with a new nonce. Terminal realization must match current selected request/result
and SAME current root before adoption. Revoke at command end. Fresh equal
results may cut off semantic projections only AFTER actual sample; old physical
instance authority stays distinct. Untracked Host helper changes before warm
reuse must cause a new sample. Keep source/mapping/env/certificate dependencies.

### Caller-profile retirement boundary

The [retirement receipt](wp1225-profile-retirement-acceptance-2026-11-08.json)
records the deletion, refusal/replay regressions and original environment proof.

Retire the GCC and Homebrew adapters together, independently of enabling the
General policy. Live AGENTS bans existing caller-specific recipes and gives the
prototype no migration obligation. Removing prohibited fallbacks does not close
any General activation gate. Default `Disabled` repository Execute becomes
explicitly **unsupported**; prior adapter-dependent successes remain historical
evidence and do not establish general compatibility or Rust/bootstrap closure.

Loading refuses Disabled Execute before argument processing, legacy Need
creation or completed-record replay. It removes Homebrew owner/name/source
classification and template/environment vetoes. General remains the sole
execution owner, reached only through trusted internal configuration; its normal
environment observation and template APIs apply uniformly to every original.
Core defensively rejects any legacy Execute descriptor as the first complete-
frontier progress check under either policy, before observation, archive or
filesystem staging, workspace reservation or child setup. Do not translate
legacy records into Workspace histories. Unused pure legacy descriptor/epoch
carriers grant no execution authority; removing their schema is not a
compatibility requirement for this deletion boundary.

Discriminate mixed legacy Execute plus path/filesystem/workspace Needs with
untouched observations, transcript/state, resource admission and on-disk data,
including an injected completed legacy record and normal abort/restoration.
Protect Enabled legacy-realization refusal and the accepted general runner,
source-link, selected-view and real CAS/runfiles gates. Extend the unchanged
verified `unix_cc_configure.bzl` `get_env`/template proof with absent Homebrew
and present A/B/A snapshots, undeclared environment changes, quote/percent
escaping and `_`/dotted-key filtering; compare actual wrapper bytes/content
identity. These four original invocations use fresh runtimes on the same
workspace and one persistent bank, with exact complete refunds between cases.
They prove actual outputs, not warm Native-runtime capacity. A separate pure
General File/Read/Template A/B/A test keeps one DICE owner/reservation/lease and
declared cells/frontier unchanged; changing only the full undeclared snapshot
must invalidate completed A, refuse stale replay and restore matching B/A
bodies/identity without a fresh-epoch confound.

The attempted warm authentic sequence refused Resource at bootstrap after
7.7508s within the unchanged 8GiB bank. Its aggregate peak was 6,883,905,536
backing bytes; post-abort live backing was 2,415,919,104 bytes (one 2GiB Source
plus four 64MiB General roots). Retained prior data plus new bootstrap
reservations is the supported explanation, but the aggregate counters do not
identify the exact rejected root. That receipt preserves the refusal; the
Source contract below now closes this narrow repeated-compiler capacity gate.
Profile retirement itself introduced no quota increase, Source contraction or
eviction. Neither the refusal nor the later backing proof establishes
equivalent-command RSS fit. Source authority, complete
environment equality, caps, original clocks and lifecycle remain unchanged. This is retirement plus an inactive
exact API slice, not production execution or equivalent-memory acceptance.
Independent design and final review apply. The root owns the small DICE progress
entry edit; the existing large owner files lose code without adding another
central abstraction. No donor utility, retained representation or new cache is
introduced.

### Original Loading candidate join

The [scoped acceptance receipt](wp1225-original-loading-acceptance-2026-11-08.json)
records the original-to-native fixture and affected owner/CLI regressions. It
does not activate the policy or close public Rust, physical CAS/runfiles, archive
envelope or matching-command memory gates.

The inactive original route observes a workspace-scoped execution policy before
route/prepared reuse under both variants. Its ordinary DICE key computes
Disabled unless Core explicitly injects the trusted policy; attempt, acceptance
and restoration inject the current policy. LinuxReadOnlyHostV1 applies uniformly
to original repository-rule invocations and never falls back to a GCC/Homebrew
runner on refusal. Trusted configuration requires one workspace-retained native
bank. The crate-internal configuration
boundary now also supports ordinary Native construction through the command
scope below; fixed Diagnostic construction remains available. Default activation
remains gated below.

Enabled evaluation demands the fresh workspace observation before loading the
original definition or returning a prepared effect, including zero-Execute
rules. The reservation binds its expected full RepoSpec before exposing absolute
Path text. Stable spelling and conflict-slot identity exclude Spec; full equality
and bounded storage include it. A stale same-slot Spec refuses rather than
creating another reservation. Typed reservation Needs initialize the actual
claimed root outside DICE; operation Needs carry the exact request and an
independent canonical set of current selected request/result associations.
Generic repository path, file-read and directory-listing producers preserve the
materialization anchor. Anchored listing keys include that complete anchor in
identity and reject escapes explicitly; resolution never asks the native reader
to observe ancestors above the selected root. Host and legacy unanchored routes
keep their existing resolution behavior.

One invocation cursor starts at the transcript's initial State and replays each
exact record into that record's next State. File/read/exists/template/delete/
archive/Execute share the cursor; terminal projection rejects unused records and
carries the complete realization into GeneralWorkspace without authored-plan
postapplication. Own Labels resolve through the bound root before terminal
materialization, avoiding a self-cycle. Foreign typed paths retain their real
namespace and producer association. Declared sources start empty on every
retry and enter only when the original actually accesses the typed value;
later prepared values cannot expand an earlier Execute manifest. Unbridged
Local/legacy sources and cross-root symlink operations refuse explicitly. Foreign
Materialization Label get_child/dirname also remain unimplemented; above-anchor
own dirname refuses rather than returning a false missing-parent value.
They remain required integration work before default General activation.

quiet=False contributes a binary completion-output event at its replay position,
sharing captured result Arcs. stdout precedes stderr with no inserted newline or
text conversion. Its command lease and operation index preserve same-command
retry deduplication while equal bytes from a fresh actual command still deliver.
Need attempts discard their provisional batch. A consistent completed
invocation, including a later original Starlark error, retains interleaved
prints/output; source/environment consistency and publication failures suppress
unverified capture. Complete alone is not an output guarantee. quiet=True and file-only
print suppression retain existing selected-event behavior. Events, publication,
daemon responses and CLI stderr use one byte channel; text diagnostics become
UTF8 bytes at their producer boundary. The JSON stderr wire field is a byte array,
with no compatibility shim. The daemon now has a Slug-native 64 MiB serialized
frame limit, including newline, on a previously unbounded protocol. It may also
refuse large ordinary query output with General disabled. Counting precedes
response-sized allocation; exact/+1, byte expansion and bounded error framing
are separate from completed-command memory acceptance.

Native command retirement is independent of immutable data leases. The last
command field, bootstrap mutable builder and seed token, and standalone/renewed
finalized views retain credited retirement guards; a worker guard spans actual
work, oneshot delivery and failed-result disposal.
The driver drops its mutable command before awaiting the original cleanup
deadline, then restores observations/discards/closes the demand lease only after
all mutable worker/result custody retires. Deadline or exceptional quarantine
keeps the session Open/Busy with no restoration, early refund, cleanup-success
claim or late publication. Credits may release after actual later retirement.
No cleanup thread is spawned from Drop, and resource-bank counts are not used
as a substitute for actual worker retirement.

### Command-owned native source scope

The [command scope receipt](wp1225-command-source-scope-acceptance-2026-11-08.json)
records the inactive Native join. It keeps the Host/Registry acquisition owner and its
permanent unscoped services unchanged. An explicitly configured General command
mints one finite scope after Busy admission and binds its exact Arc to the actor
token before preflight. Diagnostic construction retains its original fixed scope
and never refreshes it. Default production policy stays Disabled; no CLI, caller,
source name or environment switch enables this candidate.

The command, General progress, workers and native completion capabilities retain
that same scope across retries. Existing limits remain: at most 27 seconds of
work and three seconds of cleanup, with no renewed clock. Command control and
every live scoped buffer/decoder additionally debit the existing persistent root
bank. Per-scope counters remain distinct and sticky; retained A allocations still
constrain B admission until their actual guards drop. Conservative double charges
are accepted. No resource owner enters DICE or a mutable runtime current-scope
slot. Host/Registry acquisition keeps its existing counters and byte policy;
command future supervision is a separate lifetime bound.

Builders and sealed physical data bind their original scope. Readers, images and
transport retain and check it, so B cannot remint A data under B's later deadline.
Pure metadata or a retained data Arc grants no mount authority or scope renewal.
Success drains computation/native/result custody and consumes the actor token
without cancelling valid data leases; those retain A's original clock. Abort
sticky-cancels the owned scope, drops the attempt and drains with its original
cleanup deadline before restoring the canonical prior snapshot and discarding
the actor session. Failed cleanup leaves Open/Busy. No kernel termination or
whole-command memory guarantee follows from timer supervision.

Proof must join two actual originals on a normal Native runtime, fresh A/B scopes
on the same bank, original-reader lifetime and B-remint refusal, sticky abort
isolation, shared retained-buffer/decoder admission, retries and queued worker/
view retirement. Existing Native acquisition and consumed Diagnostic behavior
remain protected within the recorded passing coverage. Five inherited Diagnostic
full-caller/counter fixtures fail identically on the clean baseline and candidate;
their success is not claimed. Derived Source Path and unsupported archive forms,
full archive, original-route CAS/runfiles, public Rust, equivalent-command memory
and default activation remain open.

### Selected-source snapshot bridge (accepted inactive component)

The [acceptance receipt](wp1225-selected-source-bridge-acceptance-2026-11-08.json)
records the independent review and actual original/native proof. The bridge uses
a distinct Source reservation and closed
digest manifest, never an invented General owner/history. Natural subjects are
Workspace (workspace, mapping and root identity), Local and Immutable (complete
selected provenance, Spec, mapping and admitted source policy), and Builtin
(pinned catalog identity and mapping). Route owners project these facts through
tracked DICE dependencies. Every admitted repository-context source projection
and prepared reuse demands the snapshot before exposing path text. The bridge
admits direct Label/Path text, read/template and Execute. Derived Source Path
attributes/methods, listings and reserved-path string read roundtrips explicitly
refuse; they acquire no Host fallback. Ordinary module and .bzl acquisition retain their existing producers
and final consistency certificates. Exposed paths are never rebased afterward.

The manifest packs the reservation pointer and canonical path, mode, kind,
literal link and FileContentDigest(size, SHA256) rows in one shared allocation.
The state handle is one word. Its packed allocation is prepaid on the command
bank before publication. Native sealing verifies the complete actual tree after
all transforms, including membership and framed same-FD content. General
retains exact body and history semantics. Exact manifest comparisons run outside
actor locks with bounded work and check scope and activity.
Partial Read/Seek is not an independent SHA proof; full-stream digest/EOF checks
are required for future Source CAS/image publication, whose original-route
integration remains open. Data retains original scope, credits and
backing, without namespace/controller authority; command retirement includes
pending acquisition, worker results, source views and queued installation.

The current native Source epoch classifies its exact image-observation namespaces
as command paths. Their complete facts remain in that command's terminal
association, source certificate and DICE publication, and validate under the
originating scope before publication. They are excluded from future-command IO
and repository reuse validation; B must capture again through its fresh epoch.
Original Host/module/.bzl and ordinary materialization certificates retain their
existing validation. No path spelling selects this lifetime class. Partition and
retained native snapshot metadata are prepaid on the same bank, without granting
IO authority or retaining a controller.

Each fresh command creates fresh backing. Immutable archives reacquire through
the existing selected BCR tar.gz producer and extract/overlay/patch/MODULE directly
into that backing, preserving its parser semantics. Legacy LocalTar source
bridging remains unsupported; its ordinary acquisition producer is unchanged.
Completed legacy TempDirs and
A-scoped captures cannot be promoted into B. Builtins stream the complete
validated static catalog verbatim. Local and Workspace use a nofollow whole-tree
capture with framed per-file hashing, then complete membership/content rewalk
and ordinary final Host/source-certificate validation. This Slug-native policy
certifies the closed captured image, not an atomic Host instant or writer
exclusion. Observed instability fails. Fresh B captures Host inputs anew.
Internal relative symlinks retain their literal text; absolute, escaping or
cross-source links, hardlinks and special files refuse. No live Host fallback or
source-name filtering (including .git/target) is permitted.

Native source setup is Linux x86_64/64-bit; other platforms have no source setup
factory or activation path. Pure metadata carries no native permission.
Source-specific per-root admission is 256 MiB final logical bytes, 64 MiB/file,
8192 entries including root/directories, 1 MiB aggregate path/link bytes,
256-byte paths, 255-byte components, depth32 and 8 MiB digest metadata. Native setup reuses the
existing Archive physical envelope of 2 GiB/262144 charged units and prepays its
complete capacity on the existing persistent bank; it does not borrow General
history allowances or shrink/refund the physical quota. The complete selected
set remains bounded by128 views and shared retained-byte/FD/backing admission
before helper launch. Existing 128 MiB compressed capture, BCR256 MiB decode,
source counters and original deadlines remain unchanged. Streaming scratch is
fixed64 KiB and credited; validation hashing is not a second decode charge.
Caps may explicitly refuse genuine Rust archives or large workspaces; this
bridge cannot close full-workload, public activation or matched-memory gates.

Implementation splits pure protocol/provenance in Bzlmod, SourceRoot/sealing and
rooted archive/Local kernels in Core private leaves, and route/Need/replay plus
catalog projection in existing source owners. Reuse Arc/Allocative, compact
strings/maps and RootIo hashing, with no global cache/interner or donor import.
Each Source entry owns its checked relative path and mode. A framed file or
link capture fills its node while preserving those fields. Tree admission
checks the display path and all structural, node and quota bounds. Closed
immutable states recount allocation capacities for each owner.
Proof must cover actual original arbitrary argv using all source families,
fresh A/B ownership, Local mutation/link refusals, complete-set rejection,
cleanup/credits and a greater-than64 MiB source beside the64 MiB writable root.
Existing pinned Bazel9.2 StarlarkBaseExternalContext.getPath/getPathFromLabel,
read and execute Label projections supply exact API source authority; physical
identity, capture consistency and finite admission remain Slug-native.

### Source-backed symlinks (inactive implementation contract)

The inactive slice now covers the two source configuration links in
the unchanged `rules_cc/0.2.17` `unix_cc_configure.bzl:350-372`, before its first
compiler Execute. Pinned Bazel 9.2 `StarlarkRepositoryContext.java:197-240`
converts target and destination through `getPath`, checks the output directory,
creates parents and creates the actual symbolic link to the resulting absolute
target. The admitted exact slice preserves String/Label/Path conversion order,
literal link text, directory/dangling links and subsequent reads/existence.
Cross-root authority, quotas and refusal classes remain Slug-native. No profile
removal or default activation follows from this prerequisite alone.

Admit own-root links and canonical absolute targets under current, already
declared Source snapshots (Workspace, Local, selected BCR and Builtin). Host,
General-to-General and escaping relative external targets remain unsupported.
Source snapshots keep their existing internal-only link policy, so the external
graph is one-way and nonrecursive. No copying to a regular file substitutes for
a link, and no reserved prefix or available-but-undeclared Source grants access.

`RepositoryWorkspaceOperation::Symlink` owns the destination, actual absolute
target and optional typed Source read view. The pure request validates own-root
or exact Source bounds; native admission independently authenticates the full
Source projection against the operation's declared prefix and current Source
epoch/rows, lease, original scope, bank and claim. Full comparison remains
outside actor locks with final same-lock association rechecks. Every operation's
prefix is independent: later Need discovery cannot enlarge an earlier Execute.

General State retains literal Link nodes plus one sorted, unique, Source-only
binding table for roots referenced by actual external links. The complete-tree
sampler uses the same checked classifier as trusted Symlink creation, including
for payload-created links. It retains bindings for directory and missing
targets without traversing them. State binding construction requires a complete
independently admitted prefix; the full Source epoch authenticates that prefix
but never enlarges it. Unsupported/foreign/stale/overlapping targets refuse
before publication. Existing archive link admission is unchanged.

Operation and every predecessor/next/terminal State participate in full
structural equality, exact comparison visitors and source-state coverage.
Literal bytes, reference arrays and operation metadata remain positively owned;
Source allocations occupy the referenced partition only while exact canonical
data guards cover them. Copied Read/template bytes remain owned body history.
Historical guards retain the complete Source union after deletion. Seal filters
only the final DATA root's dependencies according to final State bindings;
terminal request/history guards retain their historical union until they drop.
Data dependencies contain neither controllers nor owning namespace authority.

The existing pure `MaterializationPathAnchor` gains an optional shared array of
at most128 flat terminal Source anchors, with checked canonical order, distinct
namespaces, disjoint roots and no nested contexts. Empty contexts retain current
behavior. Bzlmod's General materialization projection and actual native seal
derive identical contexts from used State bindings. Prepay the leaf array,
conversion peak and retained native context before allocation/cloning. No Spec,
body, scope, descriptor or controller enters this Workspace metadata type.

The common resolver retains the logical General namespace, requested path and
anchor, every exact link hop and mixed-namespace observation, and a distinct
terminal content origin. Only an actual canonical absolute ReadLink may cross
from General to one listed Source anchor; Source traversal remains internal.
Rooted traversal and Host resolution stay unchanged. Digest/read/listing use
the terminal origin while preserving the full General route certificate.
Existing cycle/expansion behavior and finite path/frame/work admission apply.
The synchronous native adapter prepays allocation peaks at machine phases,
including parent-frame construction, route growth, completion slices and joined
parent-route projection. Original scope/activity checks run at those phases and
within projection loops. A retained high-water credit covers modeled results;
direct small Own reads do not reserve a blanket Archive-sized working buffer.
The existing131072 demanded-fact and4MiB demanded-path limits remain demand
limits; internal allocation checkpoints do not consume those counters.

Native artifacts preserve General label/logical ownership and carry terminal
content origin separately. A General lease reconstructs and authenticates its
exact sealed link route and Source binding before accepting terminal origin,
path, regular-file kind or digest. A linked reader retains the General owner,
credited route frames and original scope beside its Source reader, checking
them before/after reads and seeks. All content opens use retained Source FDs.
Mutable-prefix Read/Exists follow the same bounded route; missing targets make
Exists false, reads enforce the existing2MiB limit and full size/SHA/EOF checks.
Their transient mutable facts do not enter an immutable final certificate.
Writes through a Source directory link refuse; Delete unlinks the General link.
General InputImage with external bindings refuses before IO. A selected General
Execute read view with Source bindings additionally requires every bound Source
to appear independently in that operation's exact declared Source manifest.
Available epochs or retained DATA dependencies never synthesize controllers or
enlarge that manifest; missing independent declarations refuse before replay,
quota IO or controller transfer.

Proof must cover the unchanged original's two links followed by normal linked
configuration Loading and general execution, then actual CAS/runfiles use.
Reuse existing original/reader/native fixtures for unrelated authored and
payload-created file/directory/dangling links, internal cycles, undeclared and
available-but-not-prefix targets, prefix replay after later discovery, immutable
route/digest forgery, link deletion with historical ownership, same-display
A/B, cancellation and exact last-drop refunds. Default/profile deletion,
General-target links, derived Source Path APIs, full Archive/public Rust and
matched-command memory remain separate gates. No new donor, cache, interner,
cap increase or whole-workload memory claim is selected.
The [source-link receipt](wp1225-source-links-acceptance-2026-11-08.json) records
the genuine original, declared fixture dependency graph, protected transport and
native ownership/resource discriminators. It closes this inactive prerequisite,
not production profile removal or default activation.

### Read-only General Archive quota contraction (inactive prerequisite)

The unchanged `cc_autoconf` configuration loads genuine `bazel_features`
version/globals repositories and the `rules_cc` compatibility proxy. The
[bounded role diagnostic](wp1225-source-links-acceptance-2026-11-08.json)
identifies a Process proof root, one immutable Source image and two tiny
non-Execute General roots retaining full Archive quotas before the next General
bootstrap. The fixed8GiB bank correctly refuses that next2GiB reservation.
No named-root eviction, synthetic globals, fake Execute, upstream rewrite or
cap increase may bypass this pressure.

Add optional physical quota contraction at the consuming read-only finalization
of every eligible General Archive root. This is a Slug-native lifecycle/resource
operation. Pure State.mode remains Archive, its exact history and logical
Archive envelope remain unchanged, and no Execute/index/result is invented.
That accepted General-only component preserved Source quotas; the Source
contract below extends physical finalization separately. Process finalization
is unchanged.
The eligibility decision uses actual quiescent tmpfs allocated block bytes and
used inode units. Select the smallest fitting byte quota from 256 KiB and
1, 4, 8, 16, 64, 256, 512, 1,024 or 2,048 MiB. Independently select the
8,192 or 262,144 inode ceiling.
The helper remounts the same superblock if either quota changes. Apply by
physical owner and lifecycle facts. This is a Slug-native resource policy.

The private native frozen-quota class is distinct from semantic mutable mode.
Before contraction, authenticate the consuming full finalization request,
original scope/bank, exact root/devino/mount identity and sole current setup
custody. There are no live payload writers. Trusted setup remounts in the
existing owning user namespace, verifies exact new quotas plus unchanged
identity, allocated bytes and used inode units, then makes the successor view
read-only. The parent independently checks its original FD and received
successor/attestation against the same admitted owner and nonce/correlation.
Keep the full old debit through actual helper reap, parent original-FD quota and
identity re-attestation, and acceptance of the exact matching read-only successor.
Only that closed verified proof may atomically shrink the one shared backing
debit before sealed publication; root/token/data clones keep that same debit
until last drop. Physical quota
attestation, source/reader/image checks and read-only controller/domain checks
carry the actual frozen class; none may infer it from State.mode or a path.

Contraction is admitted only by consuming read-only finalization after real
quiescence. There is no path from its frozen class back to a mutable builder,
initial seed or rolling execution token. Every retained root, shared backing
guard and read-only successor carries and checks the same closed quota proof;
measured usage on a later read cannot mint the class. Existing Process64MiB
roots retain their distinct existing class. The quota class freezes before any
immutable namespace/data publication; mutable-prefix facts remain transient and
cannot become an immutable certificate. The existing fresh concrete instance
and exact native association bind that one frozen class for its whole lifetime;
content identity and pure Archive mode do not become quota authority. No data
root gains remount or mutable admission authority. Failure or ambiguous handoff
before the closed proof retains
the conservative old debit until existing kill/reap/drop cleanup settles. After
proof and debit commit, a later view-control allocation or validation failure
disposes the actual compacted owner under its new matching debit. Neither path
publishes a partial owner. Cancellation and deadlines retain their
original clocks. Verify actual quota/identity contraction and shared debit,
non-Execute Archive history preservation, exact/+one byte and inode boundaries, forged or
foreign facts/owners/scopes, failure/cancel/last-drop behavior and an actual
read-only child. Reuse the existing Process transition and finalized-view
fixtures. The final original `cc_autoconf` and linked-artifact gates must then
pass within the unchanged bank before this prerequisite is accepted.

### Read-only Source backing quota contraction

The [Source quota receipt](wp1225-source-quota-acceptance-2026-11-08.json)
records actual native contraction/fallback/retirement proof and the restored
warm original sequence. Four real commands use one runtime and the unchanged
bank; steady accepted backing is320MiB, with observed peak4,803,530,752 bytes.
This is backing-capacity evidence, not an RSS comparison or default activation.

The next inactive delta addresses the recorded warm original-command capacity
refusal in the [profile-retirement receipt](wp1225-profile-retirement-acceptance-2026-11-08.json).
A retained Source at2GiB plus four sealed General roots at64MiB leaves avoidable
backing reservation pressure while the next authentic bootstrap runs. This is a
Slug-native physical-resource operation supporting the same general repository
capability and eventual authentic Rust cquery. Derived Source Path APIs do not
resolve this ledger; no caller identity may choose the quota class.

Every Source still bootstraps and copies under the full 2 GiB/262,144 capacity.
Consuming Source finalization reuses the General same-superblock byte and inode
classes. Source's existing 256 MiB logical manifest envelope,
64MiB/file and all path/entry bounds, complete manifest, semantic Eq/content identity,
source observations and original clocks stay unchanged. Never fabricate a
General reservation/history or an Execute result. Default General remains
Disabled; networking and other unsupported surfaces do not change.

Source owns a distinct pending/verified proof bound to its genuine reservation,
claim, Source backing association, bank and original scope, root/devino/mount,
FinalizeSourceArchive role, attempt nonce and exact readonly successor/domain.
Reuse the physical facts/classifier/remount and generic process lifecycle, not
General's reservation proof. Role6 requires exactly one ordered quota frame.
The parent independently re-attests the original root FD and successor; retain
the old full debit through actual bound helper reap, complete digest-tree seal
and exact readonly acceptance. Only the Source-specific closed verified proof
may atomically lower the one shared debit before publication. After commit,
later controller allocation failure releases the actual frozen owner under the
matching new debit. Before commit, refusal/cancellation keeps the conservative
old debit until kill/reap/drop completes. No IO or DICE compute occurs under
accounting locks.

Carry the closed frozen class through Source builder finalization, sealed data,
backing, readonly renewal, observation and member readers. Reads never infer or
mint a class from current usage. Both full and compact frozen owners refuse
mutable bootstrap/factory/rolling-token admission. Data roots gain no namespace,
remount or controller authority; A-scope data cannot remint under B's scope.
No eviction, interner, donor import, new cache or cap increase is introduced.
Existing Arc/Allocative and last-Drop credits remain the retention owners.

Scope is the Source root/launch/readonly-proof leaves, shared resource backing,
readonly Source view selection, role/helper protocol and focused Source tests;
root integrates docs and original/native/CAS proof. Keep the General proof
unchanged apart from exposing its numeric classifier for the separate Source
proof. Existing large modules receive only bounded ownership wiring; put the
new Source proof and its native discriminators in small owner leaves.

Discriminate actual small contraction and original-FD identity, pre-ACK full
bank debit, large body and measured charged-inode fallback, wrong Source owner/
nonce/facts, post-successor precommit cancellation, full seal failure, readonly
child/renewal, retained-reader original scope and exact final refunds. Preserve
General/Source binding separation, complete SHA/EOF transport and the existing
large Source/Source-link/CAS/runfiles gates. The actual same-runtime
absent/Homebrew A/B/A compiler sequence now passes within the unchanged8GiB
bank, without eviction or scope renewal; cold proof remains protected. This
closes only that specific capacity gap. Full Archive, public Rust and equivalent-
command RSS gates remain. Independent design and final review are required.

### Authentic Rust archive frontier

Use the existing Bazel9.2 `rules-rust-073-toolchain-owner` MODULE/BUILD and
`//pkg:probe` with `@rules_rust//rust/toolchain/channel=nightly`, lockfile off.
The unchanged fixture declares nightly2025-09-14 and ordinary toolchain
registration. No callback/toolchain-proof bodies, inert compilers, module-only
dependency stand-ins, forced extraction effects or source rewrites enter this
probe. Ordinary Native acquisition and private General configuration retain
current policies, banks and27s+3s clocks; default public activation stays Disabled.

The source-only streaming stager reuses the configured fixture's unchanged
bounded assembler and natural BCR corpus. A separate small inventory records
six unchanged workspace files plus26 cached metadata/patch/archive candidates;
64KiB copies check exact declared size/SHA/EOF and held nofollow FD/ancestor
identity. Full rules_rust release/tool payloads remain ordinary distdir inputs,
not semantic replacement outputs. One flat distdir contains verified hardlinks
from fresh owned staging copies; hierarchical mirrors and URLs remain intact.
All base/extra basename associations compare exact size/SHA before assembly.
Held source/flat directory descriptors constrain link creation; fresh checks
verify regular-file identity and complete bytes after the expected ctime change.
Logical pathname bytes and unique inode payload bytes are reported separately;
external cache objects are never linked. No large artifact is added to Git. The
unchanged owner's possible July2026 rustfmt registration does not force an
archive demand; actual Needs govern. Base fixture limits are not raised.

A private test wrapper delegates the genuine Cquery command-root contract and
normal owner. It may record bounded Need/operation/index/format summaries and
original-scope counters at completion, refusal and a default-no-op test-only
before/after progress hook. No lock spans compute/IO. A bounded private exact
content-demand census emits only ordinals and static namespace/owner classes;
overflow is explicitly incomplete. Progress deltas identify the actual returned
progress family, independently of demand-census completeness. Freeform errors
map to static diagnostic codes; input configuration is capped before allocation.
Distinguish typed driver
failure from accepted terminal semantic error and real success; retain exact
retirement/refund evidence. A finite supervised run chooses the next generic
API/archive implementation from its actual outcome, not inferred cap arithmetic.
General's exact-body state/history must not be replaced with digest-only Source
state to make extraction fit. Fixture preparation, input corrections and that
API work stay in this capability. Full Archive, public Rust completion and
equivalent-command RSS remain unproved until their own evidence is complete.

The inactive original completed with one configured result in 1,025 attempts.
The terminal handler completed and native credits returned to baseline. The
pinned edition-2024 Bazel comparison verified the target, ordered actions,
owners, Rustc host platform and selected tool arguments. Full action identity
comparison, the public command and matched latency/RSS remain open.

The same-runtime fixture passed initial CrateInfo and typed action checks.
Fresh trusted snapshots may compare one prior accepted final file at the same
stable workspace key, bank, relative path and length. Prefer the current
predecessor. Charge at most 1 GiB of extra comparison per command and verify
the full fresh bytes, EOF and name/FD frames before sharing the existing body
allocation. Exact replay bypasses selection. Canonical completion keeps only
the body lease. Prior roots and readers remain valid through atomic replacement.

The 8 MiB sealed class uses measured allocation and preserves the 16 MiB
fallback and independent inode ceilings. Native Source checked 8 MiB exact
and one allocated page over. This cleared the 65 MiB warm backing deficit at
Source bootstrap 574 without changing writable quotas. One runtime completed
the four edition cases with exact crate/action comparisons and final refunds.
Public action graph and matched latency/RSS evidence remain open.

The [frontier receipt](wp1225-rust-frontier-acceptance-2026-11-08.json) establishes
a genuine admission conflict:43 initial states plus85 completed records fill
the aggregate128-version policy; the next root needs129 before bootstrap launch.
Existing exact/+1 regressions deliberately count each initial/successor state,
including unchanged trees. Pinned Bazel registers/configures all toolchain
labels, and the natural selected module registers37 remote-JDK configuration
repositories. Filtering these by requested Rust type would change semantics.
Storage sharing cannot reduce this logical count under the predecessor contract.
The reviewed replacement below changes logical admission explicitly; complete
history and the byte/resource limits remain.

### Retention admission dimensions

The genuine frontier contradicts using one aggregate128 count for both roots
and history. The selected **Slug-native** policy separates those dimensions.
`RepositoryWorkspaceRetentionLimits::new(max_roots, metadata_bytes,
archive_body_bytes)` retains the same explicit root capacity128 in Native
configuration. Every native claim domain, root/source slot, dependency union,
ticket forecast and controller uses `max_roots`, never a derived history bound.
The pure epoch also refuses a new root beyond its declared capacity before
initial-state allocation or native bootstrap. No caller identity selects limits.

Each retained genesis and successor still increments `state_versions` exactly.
Use one shared checked minimum metadata charge for State/Arc control and its
mandatory root-entry allocation, both in state validation and history admission:

```
state_versions * minimum_state_metadata <= retained_metadata <= metadata_limit
```

The existing16MiB metadata limit therefore supplies a finite layout-derived
history bound. State and record tables, transfer overlap and operation/result
metadata remain charged. Body canonicalization tables have a Core reservation
through completion and count for the local and command-wide metadata peaks.
Completed history excludes that released scratch. The [pinned cquery replay](wp1225-completion-scratch-2026-11-30.json)
reached File record 208 of the crate hub. [Allocation counts](wp1225-completion-allocation-count-2026-11-30.json)
size the existing tables from distinct retained body allocations and incoming
occurrences. Seeding checks that count before inserting new keys. Residual command budgets
subtract other transcripts' complete metadata/body charges once; they do not
subtract version counts again from a metadata-derived residual ceiling.
Keep every initial state, predecessor, successor and record; sealed, equal and
deleted history receives no refund. This revises the independent logical-version
admission policy; it does not raise byte limits or claim an allocation speedup.

The old count also incidentally constrained aggregate execution. Preserve the
per-transcript128-Execute check and add an explicit command-wide128-Execute
bound. An exact checked retention counter starts at zero and increments only
for a newly completed Execute. New-request admission checks the aggregate before
effects; completion/publication forecasts check it again before allocation or
publication. Authenticating an old record precedes replay without spending a
new execution. A failed forecast leaves the old epoch and native credits intact.
The new scalar participates in existing structural retention equality, not a
separate cache, identity digest or native authority. Fresh epochs/invalidation
and DICE ownership remain unchanged.

Protocol implementation belongs to `repository_workspace.rs`, `state.rs`,
`sequence.rs` and their focused tests. Core migrations are confined to
`repository_io/reservations.rs`, `repository_workspace_command.rs` and
`repository_workspace_driver.rs`, with root-controller boundary tests.
Existing Arc/Allocative and compact containers remain; no donor or new pool.

Discriminate more than128 fully retained versions across fewer than128 roots,
unchanged/no-op counting and replay, metadata exact/+1 and multiplication
overflow, root128/+1 before setup, and aggregate Execute128/+1 across roots.
Reuse protected Source64, Process64MiB, full-history, scope, quota and retirement
evidence, then repeat the unchanged original Rust cquery under the same Native
bank/byte limits. Source/process/backing caps and default Disabled activation
remain. The derived count bounds retained representation and traversal; it does
not establish acceptable latency or the completed-command1.25x Bazel RSS gate.

The [retention acceptance receipt](wp1225-retention-dimensions-acceptance-2026-11-08.json)
records focused protocol/Core/Loading and protected original compiler proof.
Unchanged original Rust crosses the predecessor128-state proxy under the same
byte banks. The following observation-cutoff component owns its measured graph
follow-up; developer-profile diagnostics do not establish production latency or
the completed-command memory ratio.

### Repository observation cutoffs

The bounded V2 phase probe attributes21.349s wall/21.365s parent CPU to root
compute within the unchanged27-second deadline; its final interval is aborted.
Progress consumes4.864s, including the legacy Need subset. A causal observed-key
regression now proves that querying completed original A recomputes it after
unrelated B reservation, completion, materialization and Source publication.
These are measured owners for investigation, not a performance acceptance.

The reviewed cutoff uses existing DICE `compute_opaque`/`ProjectionKey`, without
an accompanying whole-value read. A command-context projection exposes only full
workspace/lease/limits or an explicit error. A full-demand transcript projection
exposes that context and its exact optional transcript, validating complete Spec
and slot binding. Active absence remains tracked; revoked/foreign/conflicting
values remain errors. Every exposed field participates in full equality.

Loading replaces whole-epoch invocation carriers with explicit replay
context/transcript and typed prepared Source or Materialized rows. Resolve rows
only for actual Label/path/source accesses; compare full natural requests and
current context before exposing path text. Source lookup is keyed by context
and the full natural request. Materialization lookup is centrally keyed by
current context and the complete expected natural request; a conflicting row is
an error rather than absence. It validates repository/workspace and a General
row's command lease before use. No unchecked repository-only alternate or
hidden whole epoch
or catalogue may sit behind narrowed equality. Prefix declarations still begin
empty and grow only through original evaluation; prepared-but-unused rows grant
no authority. Missing rows yield the existing Need/error, never a Host fallback.

Pure replay reconstructs requests from the actual transcript; it never creates
a one-row epoch. Such requests are **unadmitted**. Core's actual full command
epoch retains aggregate authority. Existing new Execute/process-history and
root-capacity checks precede child/quota/bootstrap effects. Unknown snapshot
metadata/body forecasts still follow private mutation/capture and gate
publication; failure poisons/disposes the private root under existing staging
semantics. This cutoff adds no universal pre-IO completion gate. Aggregate
Execute/process-history refusal may move from pure invocation to Native
admission, an explicit Slug-native error-stage revision. Local validation and
authenticated historical replay remain. Parent effect Need values stay invalid
for DICE caching; a caller-held earlier Need must still pass current admission.

The [cutoff receipt](wp1225-observation-cutoffs-acceptance-2026-11-08.json)
records causal RED/GREEN, relevant-change/freshness/absence and foreign-request
refusals, held-request aggregate admission,162 ordinary tests, three actual native
guards and four warm original compiler commands. The held-request test is a
no-child protocol counter proof; only B's first operation is original. Existing
Core source and actual history/replay tests establish the pre-launch/quota join.

The same-input ABBA diagnostics retain 51 roots/100 completed records and762
root-compute intervals per run. Candidate wall intervals are19.627/19.650s;
controls21.548/21.561s. Candidates refuse at Source-attempt64 around25s; one
control reaches the unchanged work deadline and the other the same64 refusal
around27s. Profile qualifiers remain explicit, parent CPU excludes helpers, and
legacy Need timing overlaps progress. Every run refunds native FD/backing and
retained credits exactly. This is bounded attribution/cutoff evidence, not
completed-command latency, Rust success or equivalent Bazel RSS proof.

Next, attribute the64 charged source attempts to actual producers and distinguish
required reads from safe generic reuse under current custody/freshness rules.
No clock, Source, root, byte, process or backing expansion is selected. Analysis's
adjacent broad source projections remain a separate measured follow-up if the
public cquery still exposes them.

### Owned-file observation verification

The unchanged SourceAttempts64 refusal is attributed to 53 path captures
(51 General-family increments, two Source), nine successful Workspace
acquisitions and two increments in the final refused Immutable Source capture.
The census is incomplete; these totals prove neither duplicate demands nor
51 eligible regular files. The selected generic change separates verification
of already-owned complete General file bytes from content acquisition. This is
an explicit **Slug-native accounting and drift-error-stage revision**, not a
counter repair or cap increase. Default General activation remains Disabled.

Only `RepositoryPhysicalRoot::observe` may mint a closed borrowed verification
carrier from its actual sealed owner. It binds the exact full State, original
scope and anchor; it cannot be constructed from a body supplied by a generic
caller, a digest certificate, path spelling, repository name or source hash.
The carrier is temporary native call state, never a DICE value or retained
cache. The existing RootIo is borrowed from that same owner after backing,
origin and resource admission. Before any demand-path IO, the existing complete batch,
namespace/path, duplicate and storage preflight runs, and the carrier context
must match. Root descriptor/backing attestation retains its prior position. A direct own `State::File` member with its canonical body selects
verification; links, unknown members and non-file entries select the unchanged
acquisition route. Source snapshots, Host and legacy observers receive no carrier.

For eligible FileBytes or FileDigest, verify current terminal mode and exact
length, open nofollow, stream the actual FD and compare every chunk against the
owned body, check exact EOF and stable FD/name metadata, and revalidate the
original scope/activity and backing. FileBytes returns the same body Arc only
after success. FileDigest uses the current frozen seal's SHA-256 when its frame
matches and computes SHA-256 from the actual chunks otherwise.
Retain the FileBytes1MiB object ceiling and its sticky DecodedBytes refusal,
existing digest/RootIo bounds, the fixed scratch/descriptor credits and full
path/cancellation checks. Do not copy owned `ctx.read`'s separate decoded-byte
exemption: every actual verification chunk charges DecodedBytes **before** byte
comparison. SourceAttempts remains64 for actual acquisitions; this new closed
verification class spends no acquisition attempt. Already-poisoned scopes still
refuse. Failed verification never falls back to uncharged capture. A modeled
file that is missing, wrong-kind or differs in mode/length/bytes refuses as
Unstable/Snapshot instead of publishing a contradictory owned result. Unknown
and ineligible content attempts retain their pre-lstat debit and prior errors.

Native State credit covers the physical owner. A successful returned pure body
Arc independently receives the same monotonic DecodedBytes history charge for
every actual body byte as the prior fresh FileBytes capture; this permits it to
outlive native State destruction without claiming that refunded native credit
still covers that alias. Empty files have zero payload charge, with ordinary
epoch/result metadata admission and no second body allocation. Dropping aliases
never refunds decoded history. These payload counters do not claim permanent
Arc-header or live-bank coverage. This preserves an existing component accounting
class, not a global live-memory or completed Bazel/Slug RSS guarantee. No full body is replaced by a digest, no semantic
history is removed, and no FD/scope/credit/native setup authority enters DICE.

Revision checks can reuse a direct General Archive FileDigest after the original
backing has become read-only at the kernel level. A credited receipt retains the
first verified raw digest and full file frame for the exact sealed owner and
scope. Each repeat checks the current selection, rooted descriptor and name.
The complete post-reap frozen Archive seal can retain a credited frame for a
packed direct member. Its first digest observation verifies the fresh named
frame and reads the complete rooted byte stream with the existing history
charge. The seal supplies SHA-256 for that exact frame on the current backing.
Association rechecks precede digest receipt publication. Missing frames and
mismatched certificates use the complete comparison and SHA-256. A sealed Source
snapshot can also reuse a selected FileDigest
or FileBytes result after matching its raw SHA and size to the post-reap
manifest and checking a freshly rooted descriptor and name against the credited
file frame. An absent or mismatched certificate uses the charged read.
An Archive receipt can replace redundant packed body decoding for a selected
direct native reader. Require the exact digest and rooted file frame on
committed read-only backing. Reads still check the scope, backing and name
and stream the actual file through EOF. REAPI uploads still verify SHA-256.
The [active packet](current-packet.md) tracks the real Build gate.

Implementation scope is Core's physical-root observation seam plus a small
borrowed carrier leaf, the shared rooted observer and a bounded owned-file
verification leaf. Tests use the existing rooted FD fixtures and real claimed
root/registry fixture; no synthetic native-root constructor is added. Prove a
causal native RED/GREEN for canonical Arc identity and exact attempt/decoded
counters, actual SHA and repeated verification; kernel negatives cover drift,
missing/wrong-kind/link/mode, object/decoded/cancellation bounds and atomic batch
refusal. Generic Source/Host/legacy acquisition64/+1 controls remain. Native
proof also holds the result after root/state/registry retirement, verifies
independent native refund and final body destruction without decoded refund.
Actual association-recheck, foreign-scope and warm compiler tests pass; root owns
serialized feature/default CLI builds and supervised native selection.

The [owned-verification receipt](wp1225-owned-observation-acceptance-2026-11-08.json)
records104 ordinary tests, four actual native owner guards and four original
compiler commands. With the same frozen inputs/helper/deadline, Rust General
path verification keeps its exact103265 decoded bytes and spends0 acquisitions
instead of51. Total Paths53→2 and Workspace9 stay exact. The pending Source
capture then decodes25,559,040 additional bytes and stops with IO PermissionDenied13
at14 total attempts and no sticky scope error. Completed51 roots/100records and
762 graph cycles remain unchanged; this advances private preparation within the
same pending request, not completed roots or a General Archive callback.
Exact refunds pass. No Rust completion, latency or completed-command RSS claim.
Next, discriminate the observed Source IO refusal. Static evidence suggests
final MODULE replacement over an extracted read-only regular member; its causal
producer and safe generic replacement require proof before implementation.

### Verified Source placement over read-only members

The original Rust Source refusal is discriminated by the existing original
Immutable archive fixture: changing only its packaged MODULE from0644 to0555
(and requiring the published registry MODULE to remain0644) reproduces raw
PermissionDenied13 with native FD/backing cleanup. This is an independent caller
of the same Source producer. The natural Kotlin tar likewise has0555 regular
members and a patched MODULE before final registry replacement.

Pinned Bazel9.2 `tools/build_defs/repo/http.bzl:203–218` orders extraction,
remote overlays and patching; `utils.bzl:215–242` applies registry patches then
explicitly deletes MODULE and downloads the integrity-checked registry copy.
`utils.bzl:86–115` says remote overlays overwrite existing files and marks them
executable. Exact admitted behavior is verified replacement bytes and that
ordering, independent of the old regular inode's writability. Slug's existing
normalization to0644 MODULE/0755 overlay remains. Same-root private staging,
finite namespace bounds, refusal of unsafe node kinds and unpublished failure
visibility are Slug-native; this is no new general filesystem permission or
arbitrary read-only-tree support. Unwritable parent directories may still refuse.

Repair only `SourceRootInput`'s closed placement helper. Do not change global
RootIo `WriteMode::ReplaceRegular`, process writes, patch semantics, Host policy,
privileges, caps or published Source identity. Population keeps its actual
builder/request/original-scope/resources checks and exclusive quiescent private
generation. Extracted archive, overlay-before-patch and final registry-MODULE
ordering stay unchanged. Whole Source state is still captured and sealed only
after every placement and capture close succeeds; no new DICE key/cache, native
constructor, source-body substitution or caller-specific recipe is introduced.

Before placement, check scope/activity, admit the known verified capture length
against the existing RootIo file bound, and validate the destination without
following it. Missing targets use atomic CreateNew, never an overwrite if a name
appears. Existing targets must be regular with nlink1; reject directories,
links, hardlinks and other kinds before a staging mutation. For an existing
regular target, create a fresh private root-level staging name with CreateNew.
The short root-level basename avoids deep destination path/depth growth while
remaining on the same admitted backing. A fixed8192-candidate search skips the
final destination and every preexisting candidate of any kind; it never removes,
chmods or overwrites a collision. Existing path/name/work checks bound the loop.

Stream the original capture through its unchanged frame/size/EOF validation,
count every actual write on WrittenBytes, and compare SHA-256 to its expected
digest. Set the requested mode on the staged FD only, flush it, and check the
original scope/activity immediately before commit. Recheck the original target
frame and reuse RootIo's existing `replace_regular` staged-FD/name, nofollow,
same-device, regular/nlink1 and post-rename checks. This is not atomic inode-CAS
against external writers; the exclusive private-generation precondition remains.
Close the writer and leave no stage name before full tree capture/seal. Missing
CreateNew placement keeps the same capture verification and publication gate.

The existing2*IO_SCRATCH/eight-FD admission covers placement's source/output and
RootIo scratch/handles; bounded stage-name/control storage stays inside that
fixed allowance. Old+new bytes and one temporary inode coexist under the still
live full Archive backing. No backing contraction/refund precedes final seal and
retirement; real ENOSPC still refuses. Errors may leave private staged or partial
new names, as the existing patch writer does: the whole unpublished generation
must be disposed, with all handle/capture/backing credits retained until actual
retirement. Never clean up a preexisting collision or expose a partial Source
epoch. No SourceAttempts/DecodedBytes reclassification is added by this repair.

Core scope is `repository_source_root/input.rs` plus a cohesive placement leaf
and tests; RootIo replacement is reused unchanged. Strengthen the existing
original archive fixture for native RED/GREEN and existing readonly overlay,
then preserve actual fresh commands and exact cleanup. Ordinary FD tests cover
regular/missing destinations, mode/content/inode results, forbidden kinds,
collisions/exhaustion/deep paths, capture-integrity/cancel/write-limit refusal
before commit and preservation of the old target. Root owns serialized Core
feature/default CLI builds, protected Source/patch/owner/compiler gates and the
same-input original Rust comparison under unchanged27+3/native/source/archive
limits. Pinned source plus the causal original regression establishes the named
slice; no Rust completion, production activation, latency or RSS acceptance is
implied. A new boundary is attributed before another generic change.

The [Source-placement receipt](wp1225-source-placement-acceptance-2026-11-08.json)
records70 ordinary tests, the actual original readonly MODULE/overlay fixture
across two fresh commands, protected large Source lifetime and four warm compiler
commands. The MODULE-only RED and overlay-strengthened GREEN are distinguished.
Same-input Rust now crosses PermissionDenied13, completes806 graph cycles and
retains52 roots/104 records (156 states), then reaches the existing27-second
work deadline. Root-compute intervals total21.255s wall/21.627s parentCPU and
explicitly include one aborted final interval among807 closed intervals.
Source acquisitions are last observed at17; no General Archive callback is
observed. Peak native backing/retained counters stay unchanged and every owner
refunds exactly. This is boundary progress, not a completed command, latency,
archive-envelope or equivalent-RSS proof. Attribute graph cost before the next
generic optimization; Analysis's adjacent broad Source projections are a
candidate to investigate, not an accepted cause or implementation selection.

### Bounded DICE family attribution

The existing bounded Rust frontier spends most of its work scope in RootCompute.
The accepted family attribution proves reachability in a stopped prefix, without
assigning time to any key family. CapturedSourceSnapshotKey remains unobserved
in these prefixes and is deferred as a candidate for this frontier.

Add fixed scalar counters only to the existing `probe_observer::Observer` under
`cfg(test)` in the existing native-probe-observer feature. Its current listener
already receives DICE events; do not add a runtime hook, replace/combine userdata,
change the listener selection, mapping ABI, semantic key/value or scheduler.
The existing install/disable/Arc lifetime and mapped counter/activity behavior
remain. Classify the static short key-type tag into a fixed table of at most24
named families plus `other`, using only scalar atomics and checked saturating
counts with overflow masks. Do not retain or report observed tags, concrete
keys, IDs, paths, source values, environment, addresses or arbitrary frames.
The fixed test-only state follows the existing Observer and its Allocative
self-size; no semantic cache/global store or unbounded collector is added.

Count all six existing DICE event variants: Started/Finished, CheckDepsStarted/
Finished and ComputeStarted/Finished. DICE `api/events.rs` supplies only static
type names; `impls/worker.rs:345–347` closes ComputeFinished by RAII even on
cancellation. Its synchronous projection path emits Started/Finished without a
Compute pair. Counts therefore indicate reachability and dependency/compute
activity, not per-key self-time, CPU, successful evaluations or exclusive spans.
No per-family timing is selected. Preserve imbalance/overflow qualifications;
finish events cannot certify semantic completion. Events beginning after
observer disable do not count; already-entered callback behavior stays aligned
with the existing counter semantics. Disable is not an atomic snapshot barrier
for callbacks already past that gate. Report observed per-cell post-disable
counts and possible imbalance, not transactional completeness or a new drain
guarantee; retirement remains a prerequisite rather than a counter barrier.

Read the fixed snapshot through the already-held profile Observer only after
outcome/runtime retirement, native refunds and guard disable. Emit static family
labels and six count columns with overflow/coverage qualifiers inside the same
512KiB total frontier+cleanup report ceiling. Reserve a fixed larger diagnostic
slice by reducing existing event-trace allowance; do not grow the report ceiling
or dump sampled activity frames. This adds no production result/credit/scope or
claim of complete key identity. Ordinary tests cover all phases, known/other
classification without payload output, concurrency, saturation, disable/last-drop
and preservation of existing mapped counters. The existing ignored original
frontier supplies bounded attribution under unchanged inputs/caps/clocks; a
stopped probe remains no public-command or memory-ratio proof.

The native workspace observer shares the same ceiling. Its 7 KiB plus 512
bytes come from the event allowance. Keep fixed synchronous wall intervals for
Archive acquisition, closed-FD verification, rooted extraction and snapshot completion.
The shared capture, decoder and snapshot owners count both direct and projected
archives. Projection setup overlaps the Archive dispatch interval.
Start filesystem operation and snapshot spans after exact replay. Separate
completed and aborted snapshots for both owners, with prior comparison and
builder append nested in capture and record completion measured separately.
Requested bytes describe the work presented to each owner, including refusals.
Source intervals distinguish capture, bootstrap, archive population, first
manifest, state construction, finalization and adoption. The post-reap worker
interval overlaps the caller's finalization wait. Opaque native Source and
rooted Archive errors recover an already recorded typed scope cause without
evaluating the clock again.
For backing admission refusals on the observer thread, keep a count and the
last live, requested and limit bytes. Copy the live value under the bank lock
and record after release. This evidence belongs to the native backing bank.
On Source bootstrap resource refusal, measure held capture credits and classify
live command slots by mutable or sealed ownership. Sample at most four full
sealed Archive FDs after releasing bank and backing locks. Mark the inventory
incomplete on unassigned debit, missing owners or failed physical attestation.
Keep fixed counts by exact byte and inode pair at successful finalization for
General and Source separately. A closure count precedes repository adoption.
Off-boundary actual comparison callbacks share those outcome buckets.
The runner measures polls after all three streams close, separately for
bootstrap and Execute.

The [result-cutoff receipt](wp1225-materialization-cutoff-acceptance-2026-11-08.json)
joins attribution, the selected causal regression and the semantic cutoff below.
Use observed reachability plus a causal regression before subsequent graph
changes. Preserve full identity/source custody and Need validity; family counts
are neither self-time nor successful-command evidence.

### Per-request materialization result cutoff

Native worksets publish one DICE result input per workspace and canonical
repository. A tracked workspace mode selects this transport even for empty
worksets. Standalone epoch publishers keep the opaque entry projections.
Slots retain the actual selected request Arc and complete result. Every lookup
compares the full request, including General history and Source bindings.
Result equality includes path policy and observation instance.

Ordinary missing or mismatched associations return the existing invalid Need.
Generation-bound transport and materialization errors keep their generation
read. Contextual lookup validates the workspace, command lease and limits and
reports a conflicting association. Both readers select current rows. Retained
generated inventory belongs to native physical custody.

Core stages active rows and exact removals with the complete workset in one
updater. The command's ledger starts with accepted slots and records each staged
slot. Acceptance keeps the selected workset, restoration reinstates the accepted
workset, and committed historical reads keep their revision. This Slug-native
change preserves native admission, clocks, resource caps and Disabled policy.

The [scoped result receipt](wp1225-scoped-materialization-inputs-2026-11-28.json) records
the causal control, native rollback and completed pinned builds. The
[original projection receipt](wp1225-materialization-cutoff-acceptance-2026-11-08.json)
and the earlier contract at `ca0abdb59`, lines 1336–1377, retain the stopped
prefix and the independent registration batching constraints.

### Bounded observation-union attribution

Before selecting another graph change, distinguish the already accepted private
Loading no-op union from adjacent helpers that reconstruct their certificates.
The existing Core native-probe-observer feature may enable a separate Loading
diagnostic feature. A fixed three-owner scalar table observes existing Bzl
union, canonical route union and selected-effect union returns. Record only
calls, input/output row totals, successful no-new-key cases, left/right map
sharing, empty inputs and errors, with checked saturation and overflow masks.
Read lengths and pointer equality in constant time after the unchanged helper;
add no equality scan, retained input, clock, graph edge, listener or userdata.

This explicit measurement exception uses feature-only process-wide counters,
separate from the Observer-owned family table. There is no reset or enable
state. The ignored profile takes initial and post-retirement scalar snapshots;
their per-cell differences are neither atomic nor request-isolated. Preserve
initial/final overflow, preexisting saturation and reversed-delta qualifications.
Returned-helper counts and overlapping classes prove observed reconstruction
opportunities, not allocated bytes, self-time, drain or command completion.
Keep the existing 16 KiB diagnostic reservation and 512 KiB total ceiling.

Use actual original selected-effect certificate/map ownership RED and observed
rebuilding work before choosing pure union migrations. Preserve complete facts,
stable left demand/result owners, first sorted conflicts and current freshness.
Raw constructors, Need validity, default Disabled policy and all resource caps
remain unchanged. Keep diagnostics with the selected semantic proof, with
independent review and root-serialized Cargo/native execution.

### Validated observation union

The original-rule ownership RED preserves full facts and individual result Arcs
but detects a reconstructed certificate map. Bounded attribution observes 45
canonical route and 411 selected-effect unions returning no new keys without
map reuse. The existing private Bzl union already reuses contained inputs, but
also performs actual-growth unions. These are reconstruction opportunities,
not an attribution of RootCompute time or completed-command memory fit.

Provide `PathObservationEpoch::try_union` over two already validated immutable
epochs. Keep raw `new`/`from_shared` validation and error precedence unchanged.
Shared-map or empty-right unions retain the left map; empty-left may retain the
right map. Scan sorted right entries against the full left facts, using pointer
identity only as a shortcut for the same immutable result. Return the first
sorted conflicting demand. If no key is new, retain the left map after checking
all overlaps. Equal foreign results do not replace left canonical owners.

For growth, use checked unique-row capacity and a two-way sorted merge through
the existing OrderedMap/SortedMap utilities. Every duplicate selects the whole
left demand/result pair, including independently charged Image key and result
owners. Retain shared payloads without copying bodies; add no temporary full
sort vector, interner, global cache, retained field or donor dependency. Pure
union does not establish source freshness or grant native authority.

The initial migration selects only three measured Loading helpers, keeping their mode gates,
error wrappers and diagnostic counters. Other wrappers and raw append/capture
paths remain outside that selection; the registration extension below has
separate direct CPU evidence. Workspace tests compare exact results and
errors against the existing constructor, protect two-bank key/result custody
and last-Drop refunds, and reuse per-demand change/revoke/restore controls.
Actual original-rule RED/GREEN, existing Bzl ownership controls, direct-dependent
compilation and protected native/original probes join root-serialized validation.
All configured clocks, caps, Need validity and default Disabled policy remain.

The [union receipt](wp1225-observation-union-acceptance-2026-11-08.json) records
216 ordinary tests, actual original ownership RED/GREEN, native admission and
four original warm compiler commands. In both bounded candidate prefixes,
46 route and 566 effect no-new-key returns retain the left map; both controls
reconstruct them. Every ABBA run retains the same recorded 51 roots/103 records
and reaches WorkDeadline. This closes the local representation/ownership gap,
without demonstrating deeper Rust progress, command latency or RSS fit. Further
work must discriminate prerequisite serialization rather than infer time from
map counts. The following bounded Lstat-only scheduling contract selects the
first discovery class; other Need families retain their own resource decisions.

### Complete framed Body comparison without discarded digest

Status: independent design/source/causal/GREEN/selected-use/retirement/final review ACCEPT.
The [component receipt](wp1225-framed-comparison-acceptance-2026-11-10.json)
records1finalTOTALSHA131085 REDfailure afterall4Raw/Packed semantic cases, then
unchanged GREEN. Selectedhelper actual4,822,504,936read/comparison-argument bytes,
74,277calls/SHA0, clear flags and25pins/source-state exact. This is repeated
cross-invocation work, notone512MiB recoverywindow or CPU/speed/RSS proof.
Temporary observer retires via5exactGREENcopies/1module; RootIO/readwitness and
report/trace budgets return toHEAD. Fresh Core109/native18/six-archive closure
pass (seal10295ms/peaknativecredit335,539,406). Final original observes Rusttools
materialization progress then local_config_ccsymlink work; last recordedepoch
847/55/119 needsSymlink1, followed by workspacesprogress withno later epoch, then
typedSourceWorkDeadline. Observed prefix844/55/118 stopsattools materialization.
Both cleanup to168retained/zeroFD/zero backing. Fullcompletion/latency/RSS and
activation remain open; specifichistoricalLoading/REAPIproof inherits onlynamed scope.
This Slug-native work revision advances authentic original Rust through the one
shared comparator used by ordinary same-path reuse and bounded cross-path recovery.
The current-source profile of main `e3f386de4afc938821b8770d72a309d6ea1da8c9`
reconciles3,319samples/541rows with zero loss/throttling and20immutable pins.
Shared SHA252samples is reached work, not this helper's runtime caller/phase/cost.
Static current ELF confirms observed_equal still invokes real SHAupdate/finalize;
source proves its returned digest is never compared, retained or published.
Detailed design: `/tmp/slug-wp425-validation/framed-comparison-design.json`.

This explicitly replaces the historical SHA-even-after-mismatch requirement in
both the prior framed-stream exclusion and the cross-path recovery contract below.
Full equality is authenticated by every actual chunk's logical Body::range_eq,
complete length/EOF, regular/single-link/device checks, stable opened-FD/current
name, and equality to the supplied snapshot frame. Request existing
RootIo::read_file_contents and consume stat directly; never synthesize a digest.
Keep read_file/digest_file full actual-SHA APIs and all Source/digest observations,
routed readers, compressed actual Archive/SRI, canonical Body/Workspace Eq/Hash/
SHA/StableKey/REAPI/CAS and codec roundtrip unchanged.

Preserve eager comparison of EVERY delivered chunk even after first mismatch:
retain bitwise `&=` with one private inline comparison forwarder, never short-
circuit `&&` or early false. Preserve all reads/callbacks/checks/error positions,
exact offset/frame/EOF and late error precedence over false or original Resource.
The comparator permits same-path body reuse or exact claimed same-origin lease
retention only on full equality. Recovery keeps 128 rows, fixed endpoints and
4 comparisons/512 MiB full-length predebit before IO, exact payload-ResourceLimit-only entry,
control/origin/bank/association/lock/cancel/sticky-scope/retirement discipline.
No lookup, allocation, decoder cache, identity, semantic selection or cap changes.

An Archive writer receipt binds the checked, unused initial mount and exact
live predecessor to actual rooted regular-file opens. Its bounded bitmap uses
the idle replay allowance and retires before record completion. Untouched prior
packed files still stream through EOF with the full FD and name checks. The
receipt supplies byte continuity for same-path reuse. Opened paths, captures
without proof, Process snapshots and the final seal retain full comparison.
The same checked origin covers successful trusted filesystem operations. File,
Template and Symlink exclude their exact destination. A successful Delete
excludes its component-bounded subtree. Read, Exists and a missing Delete
affect no body. The footprint borrows the request through capture. Routed reads,
the full framed reread, history protection and final sealing keep their checks.
Snapshot rows and pinned emission receipts store the compact rooted freshness
frame. Capture uses one index for the prior body and its receipt and checks the
receipt's owner and frame before reading to EOF. Every discovered name still
passes the final rooted frame check before publication.

RED leaves the old hashed caller in place. New real-helper Raw/Packed equal and
first-byte mismatch cases must finish bool/full reads/frames/old-body lifetime/
required-digest/FD/refund checks BEFORE a final TOTAL SHAupdate-bytes==0 gate.
Count either API's delivered bytes; checking only contents_sha0 would falsely
pass the old digest-class caller. Add a scoped cfg(test) comparison-call witness
inside the inline forwarder; argument bytes/calls must cover the full stream
for both equal and false, catching short-circuit source regressions. This is
call-attempt evidence, not CPU instruction counts. After an actual first chunk,
late mutation/grow/truncate/name/mode/cancel errors must not become Ok(false).
Keep executed causal tests byte-exact for GREEN; change only shared helper API,
stat access and obsolete SHA comment.

A temporary operation-local thread-bound guard reuses both test TLS witnesses;
no new temporary TLS/input/Scope/owner is retained. Checked before/after deltas
including errors/unwind feed a fixed40B process-wide atomic collector of read/
SHA/comparison-argument/call counts. Guard sizing <=64B and bounded local control
must fit the existing1024B IO allowance/256KiB stack. Preserve an existing outer
witness rather than clearing it. Partial/nested/callback reads are not unique
request-isolated bytes or successes. Positive selected-helper read/comparison/
call counts and SHA0, clear validity flags, immutable pins and exact cleanup are
required; previous3consumers' global metadata counter is insufficient.
Report2KiB trades from existing512KiB events; phase16KiB/prefix32/events128 stay.
Restore exact GREEN candidate copies, notHEAD, and remove observer before final
Core owner/direct-dependent/default CLI/native18/six-archive/finaloriginal gates.
Full Rust/action/REAPI/Slug, completed-command latency/RSS and activation stay open.

### Framed content streams without discarded RootIo digests

Status: independent design/source/corrected causal/GREEN/actual-use/retirement/final review ACCEPT.
The [component receipt](wp1225-framed-content-stream-acceptance-2026-11-10.json)
records corrected work-only RED and unchanged GREEN, plus actual original
contents820,087,533/SHA0 while digest-returning reads3,957,873,540 bytes/hash match.
All flags clear and28pins unchanged. An initial Raw-only Packed reference was
corrected with independent authored Packed construction, full Transcript Eq,
exact physical-control accounting and cross-representation canonical SHA.
Temporary counters retire through3exactGREENcopies/1newmodule; source/testreport
budgets return to HEAD. Fresh Core102/native18 and required six-archive/File/
Read/seal/lastreader pass. Seal11750ms/nativecredit335,539,406 is bounded closure,
not RSS/speed. Final original reaches843/55/117 with File8 pending afteraccepted
File7, then nested source WorkDeadline; observed prefix842/55/116 hasFile7pending.
Both retain exact168/zeroFD/zero backing cleanup. No fullcompletion/latency/RSS
or activation follows; historical REAPI/Loading proof inherits only named scope.
This Slug-native private IO revision advances authentic original Rust snapshots
and complete sealing while preserving every full-byte/freshness/identity check.
Main `e4fcb753e2bc3e69e59f496abee913bb8815f41b` has3,387 reconciled IP-only
samples/566rows, zero loss/throttling and20immutable pins. Shared SHA335samples
is reached work, not caller/phase/removable cost. The source audit finds3specific
discarded results: fresh raw snapshot capture, fresh packed capture and seal
verification use complete bytes plus authenticated metadata, never the returned
RootIo digest. Static current-ELF callsites still contain SHAupdate/finalize.
Detailed evidence/design is `/tmp/slug-wp425-validation/rootio-framed-content-stream-design.json`.

Add one private `RootIo::read_file_contents` returning authenticated `libc::stat`
after the same complete rooted-FD stream. Preserve existing `read_file` and
`digest_file` full actual SHA-returning API. Share one fixed-scratch IO kernel;
select checksum work only by requested API result, never caller/ruleset/profile.
Never return a synthetic/zero digest. Migrate only fresh raw/packed snapshot
capture and complete seal: exact captured Body bytes and full immutable-Body
comparison own those facts. All offsets, caller checks and frame comparisons
remain. No required SHA, canonical logical identity, codec roundtrip or full
content check was removed by that component. It left recovery on the historical
hashed API; the [complete comparison amendment](#complete-framed-body-comparison-without-discarded-digest)
now explicitly replaces only that helper's discarded SHA. Routed readers,
FileBytes/FileDigest observations, Source manifests,
archive actual compressed SHA/SRI and Source verification stay unchanged.

Preserve every actual read, regular/single-link/device/path/size bound, callback
and failure position, premature and extra EOF, opened-FD/current-name frame,
mode/link/complete-directory and cancellation check. Same64KiB scratch/3FDs,
fixed256KiB worker stack, no new heap/retained field/cache/interner/dependency or
authority. Existing credited Body construction and complete histories remain.
Historical codec scope left capture/SHA untouched; this separate decision may
remove only independently unused output arithmetic. It cannot relax the old
SHA-returning API or a targeted consumer's independently required digest fact.

Require unconditional-hash RED factoring with the new metadata-result API and
all3real migrations. Kernel and actual raw/packed/seal tests must finish their
byte/frame/EOF/mutation/cancel/FD/refund semantics before final zero-hash work
gates. Private thread-bound cfg(test) Copy witnesses retain no inputs/Scope;
keep executed RED tests byte-exact for GREEN, changing only checksum creation.
Existing required actual-SHA controls stay. Fresh Core owner/direct-dependent
checks and default CLI precede bounded original-use proof: positive contents
payload with zero SHA, required-digest bytes still hashed, all checked flags
clear and exact cleanup. Temporary fixed process-wide non-atomic counters/report
trade2KiB from existing512KiB event allowance; no caller/phase/speed/RSS claim.
Preserve and restore exact GREEN candidate copies, notHEAD, before production
validation. Rerun native18, six pinned Archive/File/Read/seal/lastreader and final
original with unchanged inputs/clocks/caps. Full Rust/action/REAPI/Slug,
completed-command latency/RSS and production activation remain open.

### Expectation-gated archive acquisition hashing

Status: independent design/source/causal/actual-use/retirement/final review ACCEPT.
The [component receipt](wp1225-expectation-hash-acceptance-2026-11-10.json)
records unchanged real-capture RED/GREEN and positive original-use bytes.
None payload169,263,416/SHA0, Some payload/SHA125,238,417, mandatory captured-FD
SHA171,737,276; all checked flags clear and23pins unchanged. Instrumented
outer Mutation/Materialization/unclassified has sticky WorkDeadline at840/55/114
with std Archive5 pending. After exact4-copy/1-module temporary retirement,
fresh Core61/native18 and six pinned Archive/File/Read/seal/lastreader pass;
seal12465ms/peaknativecredit335,539,406. Final original reaches841/55/115 with
File6 pending after all6archives, then typed source WorkDeadline. Both clean to
168retained/zeroFD/zero backing. This is bounded work removal, not sampled saving,
command speed, RSS or functional completion. Specific historical REAPI2 and
unchanged Loading baseline qualification inherit; see receipt for exact scope.
This Slug-native work revision targets authentic original Rust acquisition.
The source-free profile of main `537618cf59c0dbe21ca78166d4d5a6896049f19a`
reconciles 2,991 samples/542 flat rows with zero loss/throttling. Shared SHA has
270 samples/9.03%; that is reached work, not this pass's cost or caller proof.
The source audit identifies a narrower discarded pass: Linux file acquisition
and scoped HTTPS compute a payload SHA used only when expectation is `Some`.
All `None` production entries come through command-fresh General acquisition.
The preserved profile is `/tmp/slug-wp425-validation/post-owned-growth-owner-ip-final-validation.json`;
the detailed proposal is `/tmp/slug-wp425-validation/expected-acquisition-hash-design.json`.

One private fixed-stack wrapper around existing `sha2::Sha256` is used by BOTH
actual acquisition payload loops. Initialize/update/finalize the checksum only
for a supplied expectation; keep the complete `Some` comparison and fail closed
if required state is missing. Preserve exact early mismatch/Miss/mirror order
and messages. Keep every pin/open/frame/read/write/Source charge/bound/cancel/
EOF/flush/HTTP status/redirect/disposal operation, the checksumless distdir bypass
and the complete `None` source-frame revalidation. Expected presence is existing
API intent, not a ruleset/caller/source selector. No cache, retained field,
identity, permission or dependency changes. The operation-local checksum state
stays bounded by256 bytes beside the unchanged64KiB buffer and256KiB worker stack.

`VerifiedWorkspaceArchiveCapture::verify_capture` still unconditionally rereads
the entire captured FD, checks EOF and the complete frame, computes actual SHA,
compares any supplied expectation and publishes that actual digest in complete
Archive history and original Starlark sha256/SRI. Its production algorithm must
remain unchanged. Natural Source/BCR/distdir consumers keep mandatory checksums.
This removes only arithmetic whose result is discarded; it skips no bytes or
integrity/freshness/history check and widens no transport or public API.

Require a helper/wiring RED that initially preserves unconditional acquisition
hashing. An actual closed-capture A/B/A file test must establish independent
actual SHA, exact bytes/frame/charges, post-source-mutation rooted extraction,
FD/unlink and complete cleanup BEFORE the final work discriminator: acquisition
SHA bytes must be zero for `None`, while mandatory captured-FD SHA bytes equal
the nonempty payload. Collect witnesses without stopping early and omitting the
B/A semantic checks. Keep causal tests unchanged for GREEN; test multi-chunk/
empty/correct/wrong `Some` behavior and reuse mismatch/mirror/frame/EOF/cancel
controls. A private `cfg(test)` TLS Copy witness retains no input or Scope.

The [loopback TLS fixture](../../../../scripts/v2_optional_archive_https.py)
runs the exact native Core test with a compiled `SLUG_V2_BIN` under a finite
process-tree supervisor. A temporary CA is trusted only in the test process
environment through the ordinary verifier. One URL served A/warm-A/B/restored-A
to actual `download_and_extract`, with exactly one GET per command through
Starlark replay. Actual SHA/SRI and bytes matched, leases stayed distinct and
the bank returned to baseline. File freshness and native digest replay passed.

A temporary fixed Core observer must show positive actual-original `None`
payload, zero acquisition hashing for it, and positive mandatory captured-FD
hashing, with checked overflow/delta qualifications. Counts are process-wide,
non-atomic and not request-isolated; partial attempts are bytes, not successes.
The fixed report trades2KiB from the existing event allowance within512KiB;
phase16KiB/prefix32/events128 remain. Preserve and retire temporary files exactly
before production validation. Rerun six-archive/File/Read/seal/reader closure
because acquisition changes, plus protected18 native cases and final original
with a fresh default CLI. All source/native/clock/stack limits stay unchanged.
Full Rust/action/REAPI/Slug, completed-command latency/RSS, successful HTTPS-None
integration and production activation remain open; no sampled saving is claimed.

### Unique-owner observation growth assignment

Status: independent design/source/final review ACCEPT.
The [component receipt](wp1225-owned-growth-union-acceptance-2026-11-10.json)
records causal Workspace/genuine-DICE RED/GREEN and the required mid-transfer
unwind/refund proof. Full ordinary Map72/Workspace134, Core60/native18 pass;
Loading1194/1200 has the same six baseline failures and matching complete
failure paragraphs after numeric thread-ID normalization only. Its additional
reference-count fixture race reproduces on current main and candidate, then
passes three focused runs and the full sweep after retaining the existing DICE
lifetime guard; no assertion changes.
This Slug-native physical ownership component targets the current original command.
The source-free profile at main `b4306ca4061a21f1288937b503bde5613febd66f`
reconciles 3,464 samples, 572 flat rows and zero loss/throttling. Its current
Core MMAP2/PT_LOAD/DWARF mapping places 76 of 81 `try_union` self samples at
fallback pair cloning/insertion and five at the growth iterator. This is
whole-run reached work, not a caller, phase, unique-owner eligibility or saving.
The preserved attribution is `/tmp/slug-wp425-validation/post-superset-owner-ip-validation.json`;
the detailed proposal is `/tmp/slug-wp425-validation/union-owned-growth-design.json`.

`PathObservationEpoch::try_union_assign(&mut self, &Self)` migrates only
`ExpansionScratch::merge`, retaining its exact Frontier wrapper. A private
stack-only plan shares one complete sorted validation pass with borrowed
`try_union`; preserve full result equality, first conflict, LEFT/no-new priority,
compatible RHS priority and checked capacity. Borrowed behavior remains intact.
For remaining growth, `Arc::get_mut` requires one strong and no Weak observers.
Within that unique borrow, allocate the existing destination capacity before
taking the old map. Existing `SortedMap::into_iter` moves complete LEFT pairs;
keep RIGHT borrowed and clone only selected additions. Preserve sorted merge,
complete left duplicate custody and existing conversion guards, then install
the complete map into the same unique controller. Shared/Weak maps use the old
clone-growth fallback without duplicate validation or a discarded allocation.

Both growth loops use the existing SmallMap unique insertion. Private epoch
construction supplies sorted, unique inputs. The merge emits one entry per
key and keeps the complete left entry on equality. The destination uses the
existing sorted-map guard and exact capacity after full conflict validation.

Returned errors must leave all original facts, owners and map identity unchanged.
The new assigning API proposes basic unwind safety after rows move, not strong
panic rollback: storage remains valid, and unwinding discards private Scratch;
only successfully completed assignments may contribute facts. Semantic-error
certificates may publish completed observations; panic bypasses `finish_driver`,
while Need/Outer discard scratch. Existing borrowed API behavior remains.
Independent design review accepts this boundary with a documented private
test-only injected mid-transfer unwind proving valid storage and exact credit
retirement. Unwound Scratch must never publish. No await, IO, user callback or new
semantic key/cache/retained field/authority is introduced. The owning iterator
adds only a bounded transient row. Image issued/request-anchor credits move
intact; identities, full histories, freshness, clocks and every cap remain.

The initial delegating API fails only the unique-controller discriminator after
full reference facts/custody/Hash assertions in Workspace and genuine DICE
Scratch; unchanged tests become GREEN. Shared/Weak, Image credit/refund,
conflict/error-atomicity and all LEFT/RHS priority controls pass. A private
`cfg(test)` one-shot fault after moved LEFT and cloned RIGHT rows, with another
LEFT row still in the owning iterator, proves valid storage and exact retirement
on unwind. No fault hook exists in dependency production code.

The temporary Loading observer records 20,941 successful nonempty growths into
the old LEFT controller in the original, with exact checked delta and clear
invalidity flags. Local pointers never leave the synchronous call or enter the
report; snapshots remain process-wide and non-atomic. This proves use, not
allocation bytes, removed samples, saving, latency or RSS. Three preinstrument
candidate files are restored byte-exact and the observer module removed before
final production builds/tests. The assigning call and unwind regression remain.
Both observed and final production originals stop at 840computes/55roots/
114records with std Archive5 pending at WorkDeadline, cleaning to168 retained
bytes/zeroFDs/zero backing. Full Rust/action/REAPI/Slug, completed-command
latency/RSS and activation remain open. Next attribute remaining reached work
on the new source under unchanged full-history/freshness/resource contracts.

### Retention-compatible right-superset observation union

Status: independent design/source/final review ACCEPT.
The [component receipt](wp1225-right-superset-union-acceptance-2026-11-10.json)
records causal Workspace and genuine-DICE registration RED/GREEN, full ordinary
Map72/Workspace128, Core60 and18 protected native checks. Loading1193/1199 has
the exact six baseline failures and matching complete failure paragraphs after
only numeric thread-ID normalization. The independent coverage-count control
also retains a left-only fact despite a larger, owner-compatible right map.
This Slug-native physical reuse targets reached growth copying in the existing
closed-epoch union. A validated same-run callback-window/IP capture finds96
samples in `try_union`, with92 statically mapped to growth cloning/insertion.
These samples establish neither callers, reuse eligibility nor removable cost.
The timeline source and binary are preserved, and all four diagnostic files
were retired byte-exact before this trial.

Keep every existing empty/shared branch and the full sorted right-hand conflict
pass. A single normal map lookup returns the actual stored left key/result.
Only a strictly larger right map is a candidate. After complete validation,
no-new-key unions retain the left map first. For genuine growth, right length
minus additions must equal left length, and every overlap must retain the same
whole left key/result owners. Then reuse the complete right map; otherwise keep
the original checked-capacity ordered growth path.

Custody requires exact path and optional UTF-16 Arcs, exact charged blocks for
both the issued Image path and the independently owned InputImage request
anchor, and the outer result Arc. Copy fields remain structural; cached hashes,
equal bytes and a shared bank are insufficient. Exhaustive private helpers
expose no new capability. Raw constructors, Eq/Ord/Hash/SHA, DICE inputs/edges,
Need/error/event behavior, histories, source freshness and all limits remain.
The SortedMap stored-key getter composes existing OrderedMap lookup/index
primitives from pinned Buck2 `088c75c7e36805df99c3de29062baa95db700b8b`.

Map-owner RED fails only after full facts/reference/custody assertions; the
unchanged tests become GREEN. Isolated foreign owners include same-bank,
same-normalized-path distinct charged blocks. Late sorted conflicts remain
authoritative even after custody incompatibility. The genuine DICE registration
fixture supplies the subset/full certificate without injecting a completed key.

A temporary feature-only counter observes690 successful nonempty-left growth
returns sharing the live right map across the four Loading sites, with exact
checked delta and clear invalidity flags. Its process-wide, non-atomic snapshots
retain no input and establish use, not allocation bytes or saving. The temporary
1KiB event-allowance trade, hooks and module were preserved then retired
byte-exact before final production compilation and validation.
The observed original reaches841computes/55roots/115records with File6 pending;
the final production original reaches840/55/114 with std Archive5 pending.
Both stop at WorkDeadline and clean to168 retained bytes/zeroFDs/zero backing.
These stopped prefixes establish no speed or regression, command completion or
RSS comparison. Production remains Disabled. Next attribute remaining original
work under the same complete-history/freshness/27+3 clock and resource contracts;
full Rust/action/REAPI/Slug, completed-command RSS<=1.25xBazel and activation stay open.

### Registration frontier union reuse

Registration scratch accumulates complete observation epochs in Workspace. It
validates each incoming batch in sorted conflict order and retains the first
full key/result owner. An immutable base can be shared and only new entries
enter the scratch map. Terminal results sort growth once and publish the
complete epoch. Need outcomes discard scratch. Registration order, source
dependencies, errors and events keep their existing rules.

The [accumulator receipt](wp1225-registration-observation-accumulator-2026-11-28.json) records exact custody, paired runtime
and RSS. Earlier [two-epoch union evidence](wp1225-registration-union-acceptance-2026-11-10.json)
and its contract are preserved at `67cf2ea0b`, lines 1786–1841 of this file.

### Verified registration dependency batches

The observed MODULE toolchain expansion opts in with canonical load routes and
package inventories. DICE reads up to 128 unique prior dependencies within
one engine, version, live-cache epoch and parent. A normal request may fill a
vacant live-cache slot with the exact verified value and its activation
dependencies. DICE records exact-version provenance on consumption. Ordered
verification, occupied slots, misses and transient outcomes keep ordinary
DICE handling. Graph clear and epoch retirement fence the batch.
The [retained acceptance receipt](wp1225-registration-verified-dependencies-2026-11-28.json) includes lifecycle and exact Rust output checks.

### Ordered metadata prerequisite discovery

Select bounded serial lookahead in module and command registration rows, through
their existing DICE keys. After the first incomplete row, collect only whole
path-only Needs containing Lstat operations. An exhaustive Bzlmod classifier
requires the path channel and excludes all ten other channels; it neither
extracts a path subset from a mixed Need nor grants source authority. Other path
operations, mixed/non-path Needs, semantic/outer errors and oversized groups are
whole barriers. Selected-pattern/root-mapping prerequisites remain immediate.

At most 32 inspected row slots, including the first hole and later Complete
rows, may contribute. Bound the pending frontier to 32 unique full demands,
4096 path bytes per demand and a checked 64 KiB frontier/control construction
peak. The forecast includes actual retained PathBuf spare capacity, both input
arrays, duplicate path owners, union Vec/result Arc overlap and Source Need/map
controls. Check it before merging or cloning a large frontier. An ineligible or
oversized first Need is returned unmodified before any lookahead. A later
barrier or window stop returns only already pending earlier paths, without a
new limit error or truncating a row's Need.

Partial labels, seen sets, ambiguities, routes, packages and observations remain
ephemeral discovery scratch. Never finish or publish a Complete family result
while paths are pending; discard the scratch and restart the original ordered
expansion on retry. Preserve module order, signed command order after toolchain
reversal, full facts, first decisive semantic error and Need invalidity. Child
DICE computations retain their existing values and event custody; command event
publication must use the selected terminal closure rather than all speculative
activations. Do not change event-capture userdata or cache a print-free result.

This is a Slug-native operational scheduling/admission revision. The 64 KiB
forecast bounds frontier construction, not all speculative child DICE values,
recursive-row work or expansion scratch. Extra bounded metadata work can still
encounter an earlier dynamic bank/timeout refusal than serial discovery. Exact
old-Slug admission and Bazel restart/error timing are not claimed. All existing
caps and Core whole-batch authority checks remain; no poisoned reservation is
caught, cleared or retried. Content, digest, directory, image and Windows-path
Needs continue serially outside this first lookahead class. No label pruning,
new native reservation/effect batching or caller-specific policy is selected.

The existing feature-only phase report samples a fixed 40-byte process-wide
collector: eligible windows, inspected window rows, accepted extensions and
new unique demands per extension. Saturation, masks and reversed samples make
deltas unavailable. Samples are neither atomic nor request-isolated; no keys,
paths or epochs are retained, and no allocation/time or distinct-global-demand
measurement is claimed. Keep the existing 16 KiB report reservation and 512 KiB
combined ceiling. Original Rust evidence must show genuine frontier extension
before accepting this candidate as bootstrap progress.

Pinned Bazel 9.2 RegisteredToolchainsFunction and TargetPatternUtil establish
all-pattern expansion, ordered signs and reversed command-toolchain precedence.
The stricter deferred barrier policy is Slug-native. Use actual registration-row
RED/GREEN, complete-input recovery, ordered barrier/error/event tests and exact
first/extension boundary controls, then protected lifecycle/native/original
workloads under unchanged clocks and resources. Root serializes Cargo and native
execution; independent source and final evidence review apply.

The [lookahead receipt](wp1225-metadata-lookahead-acceptance-2026-11-08.json)
records actual row RED/GREEN, 66 ordinary tests, protected native/original
commands and unchanged-input ABBA. Both candidates add 18 demands across frontier
extensions and perform additional speculative child computations. All runs
retain 51 roots/103 records and reach WorkDeadline. This closes the bounded
registration-discovery behavior, without a claim of less total work, deeper progress,
latency or RSS improvement, or command completion.

### Configured toolchain prerequisite attribution

Before selecting another graph change, count the actual parent resolver's
returned Need by thirteen fixed stages: target platform, execution-only/full
registrations, candidate platforms, requested constraints, preferred platform,
initial package closure, required types, declaration targets, actual-declaration
package closure, declaration types, target settings and declaration constraints.
The candidate-platform marker follows the existing outer-error/Need/semantic
fold; three macro-return sites bind the existing outcome once before marking
and preserve the original return. No child evaluation, Need iteration or union
is introduced. Abandoned futures are not recorded as returned Needs.

The feature-only Core report samples seventeen fixed Analysis counters,
one overflow mask and one row counter, totaling 152 bytes. The first fourteen are resolver entry
and the thirteen selected Need stages. Three appended cells record caller-side
candidate preparation entry and its full/execution-only registration Need exits.
That caller-side stage follows the joined resolver outcome fold in the inspected
node block; it is not a universal pre-resolver stage. Its later platform loop
may also return Need and is outside the three-cell extension. Both consumers
of full registrations keep all four reads and outer/Need/semantic precedence.
Candidate preparation merges only execution-platform labels and scans the host
last. The resolver merges both families. Loading shares the original label
slice when one input is empty. The row counter records the validated toolchain
inputs to the candidate path after execution-platform label projection.
No keys, labels, paths, Need values, clocks or callbacks are retained. Counts are
process-wide and sampled without an atomic snapshot; nested resolvers count
independently. Entry minus Need counts is neither success nor cancellation.
Keep null deltas on overflow, MAX or reversal and preserve the 16 KiB report
reservation and 512 KiB combined ceiling. Actual owner tests must distinguish
stages before the original Rust workload chooses the next causal discriminator.
A reached stage establishes provenance, not cost or an optimization decision.
Instrumentation remains coupled to the subsequently selected semantic proof.
The observed Loading module-toolchain driver folds a fixed delta for each
returned Need, tracking whether and how many complete rows preceded the first
gap. Later speculative successes do not extend that contiguous prefix.
Loading builds each attempt in one insertion-ordered label set. Duplicate
insertion keeps its first position. Signed removal preserves survivor order,
and reinsertion appends. Conflict diagnostics copy the original spelling on
emission. Complete child reuse retains its existing DICE owners.

A separate 48-byte feature-only package BUILD-child collector counts entries
and the actual returned whole singleton-Lstat, singleton-FileBytes or other
Need, plus added unique demands per discovery-frontier extension. The added
demand counter is neither globally distinct nor confirmed serviced. It borrows
the exhaustive channel classifier and checks length/first
operation only, with no Need iteration or retained input. Mixed, nonpath and
nonsingleton Needs remain in Other; this does not select content discovery.
Actual inventory A/B withheld facts and original-owner reachability must precede
any sibling-discovery policy change. Parent evaluation/publication is distinct
from legitimate transient child capture.

Select the same bounded Lstat discovery policy for repository package BUILD
imports. One shared crate-private collector/forecast owns the existing 32-row,
32-unique-demand, 4096-path-byte and 64 KiB frontier/control bounds. Its generic
outcome adapter only extracts/rebuilds a whole Need; every non-Need outcome
remains unchanged. Callers supply no admission or eligibility knobs. Optional
feature hooks identify counters only and cannot change scheduling.

Each package import row observes route and child completion once. Retain the
existing immutable observation carrier for the next row when an earlier Need
is pending, and update module/observation scratch only on Complete children.
Finish a pending Need before package evaluation or parent event publication;
retry starts from the original ordered imports. Load-label prevalidation remains
immediate. FileBytes and all other non-Lstat/mixed/nonpath Needs are whole
barriers, as are later semantic/outer/cycle errors. First ineligible Needs are
returned unchanged; later barriers return only prior pending paths. Preserve
current registration behavior while extracting its shared policy. Extra child
DICE work and earlier dynamic bank/time refusal retain the explicit Slug-native
admission qualification; no native cap, poison handling or source authority
changes. Acceptance requires actual inventory RED/GREEN, barrier/closure/cycle/
cancellation/repair proof and nonzero original-workload added demands at this
owner, followed by protected native and warm-original gates.

The report stores identical global sidecar qualifications once in
`scalar_counter_scope`, with explicit references from each sidecar. Observer
callback/lifecycle qualifications remain separate. DICE family labels, six event
counts and overflow masks use three index-aligned arrays, preserving every
scalar without repeated per-row field names. Both long exact deltas and full
MAX/overflow forms must fit the unchanged 16 KiB reservation with the existing
1024-byte test margin. No report ceiling or native admission cap increases.

The [package-child receipt](wp1225-package-child-lookahead-acceptance-2026-11-08.json)
records reached full-registration preparation, actual package-owner Lstat Needs,
A-only/A+B RED→GREEN and one-round returned-facts recovery. All 106 ordinary
checks, four protected native guards and four warm original compiler commands
pass. Each original candidate adds six demands across frontiers; all ABBA runs
stop at WorkDeadline with variable 49/98 versus final control 50/99 epochs. Final
candidate RootCompute totals include an aborted interval. Neither these counts
nor operational peaks establish reduced total work, speed, deeper progress,
completion, activation or equivalent-command memory fit.

### Immutable canonical-route hash reuse

Select bounded hash-work reuse for `HostCanonicalRepositoryRoute` only. An
actual user-IP CPU sample of the original Rust command finds a 4.88% Sip writer
group whose identified direct static callers resolve to route mapping code in
pinned executable inline source locations. No runtime callchain or proof
excluding every indirect/tail reference exists; this selects a hypothesis,
independently tested by the actual-route work regression. Flat samples do not
attribute all hash work to that owner. BUILD synopsis reuse, root-route hash changes and
FileBytes discovery remain unselected.

Every successful builtin, selected and generated route constructor computes the
existing complete structural field writer once into one private weak routing
word. Immutable clones retain that word. Repeated `Hash` calls emit exactly one
u64/eight bytes, independent of mapping or specification size; this is the
primary acceptance threshold declared before measurement. Construction pays the
existing writer once, including its existing sorted mapping hash scratch and
both specification identity traversals. Nested writers stay unchanged.

Equality compares all original workspace, canonical repository and source
fields; the cached word supplies no equality, content, source, persisted or
native authority. Top-level specification attribute membership and generated
mapping membership retain existing unordered equality. Nested specification
dictionary publication order and selected mapping order retain their existing
equality semantics. A forced candidate-hash collision must still distinguish
unequal routes and actual key lookups. No DICE cacheability, source certificate,
current-route freshness, admission cap or production activation changes.

Keep the scalar inline with existing Arc/Allocative ownership and account its
positive layout bytes. No new owner, global interner or cache is introduced.
Require actual DICE-produced route RED/GREEN fixed-work proof, all-constructor
order/collision/full-equality and clone/last-owner checks, relevant direct
consumer and protected native/warm-original gates. Alternating unchanged-input
original commands are secondary stopped-prefix evidence; construction and
repeated-use work must remain distinct. They cannot establish completed-command
latency, RSS, bootstrap completion or the 1.25-times-Bazel memory gate.

The [route-hash receipt](wp1225-canonical-route-hash-acceptance-2026-11-08.json)
records 69 passing focused checks, four native guards and four warm original
compiler commands. Actual registry routes reduce outer-hasher work for 64 calls
from 1,664 writes/20,608 bytes to 64 writes/512 bytes. The original field writer
is byte-identical and the observed inline layout delta is eight bytes. Original
ABBA records 681/889/884/197 cycles, all WorkDeadline; candidate epochs are 53/109,
first control 49/95 and final control 8/15 after a 30.2-second materialization
wait. Keep the outlier and stopped-prefix qualification. Next structural work
requires its own actual owner/discriminator; no source class or cap expands.

### Immutable root-route operational hash reuse

Select repeated operational hashing of `RootRepositoryRoute`, a Slug-native
lookup optimization with unchanged semantic behavior. A frozen original Rust
capture observes 1,152,180 complete route Hash guard drops and 1,824,327,957ns
inclusive synchronous thread CPU; the parallel `BzlModuleIdentity` measurement
observes 226,903 drops and 109,351,732ns. The intervals include per-call clock
overhead, callees and signals. They neither assign the shared mapping IP samples
to a runtime caller nor establish exclusive writer time or removable wall time.
Temporary probes, feature/dependency edges and reports are preserved outside Git
and retired before implementation. No public mutable module-identity cache is
selected.

The root route shares one private immutable `Arc<RootRepositoryRouteData>`
containing all five original fields and one weak operational hash of their
complete existing writer. The inline-word candidate is rejected: its measured
SourceRoute264 exceeds the unchanged256-byte guard. One private constructor initializes all
successful selected Registry, selected Local, Builtin, Generated and DirectLocal
routes, including test factories. Construction runs the unchanged generic writer
once through `DefaultHasher`, including existing specification scratch/sorting,
then publishes one immutable Arc allocation. Clones share that same data owner.
Full `RootRepositoryRoute::hash` continues to emit its workspace, apparent
repository, module name, canonical repository and source writers with identical
methods, bytes and order through the shared data. Every nested writer remains
unchanged. Structural equality compares every original field and ignores the
scalar; equal foreign allocations must remain equal. Debug retains the original
presentation. No public mutable data accessor or Deref escape is added.

Only `HostRepositorySourceRoute::Root` uses the crate-private operational writer
to emit one u64. Its Canonical branch stays byte-exact. This shared wrapper routes
the existing external module/package keys and cycle identities; no DICE graph,
cacheability, source/freshness, cancellation or cycle lifecycle changes. The
separate `HostRepositorySourceFileKey` direct root-route writer remains unchanged
and deferred. A forced weak collision must still compare complete structural
keys. The scalar is neither a source certificate nor a persisted, SHA, REAPI or
canonical identity; all such writers keep their existing inputs and bytes.

The declared primary discriminator is a genuine DICE-produced selected root
route retained through the actual external module key and cycle identity:
64 repeated shared-root wrapper hashes must emit exactly64 u64 writes/512bytes,
independent of mapping/specification size. Baseline must fail that assertion.
Keep ordinary full-route hashing as an unchanged reference and account for the
new one-time construction work separately; repeated-use savings must exceed
that construction in the fixed-work fixture. Require independent method/byte
writer mirrors, all constructor/source variants, full-field changes, foreign
equal construction and forced-collision lookups. Measure actual route, wrapper
and enclosing-key layout deltas. Keep the existing SourceRoute256 and key/cycle320
guards unchanged. Measure a unique route including outer handle, private data
and actual Arc header; report its overhead even when positive. Compare one
simultaneously live actual route/source/eval/observed/two-cycle cluster with old
inline mirrors in one Allocative traversal per whole cluster. Require reduced
cluster retention without counting shared data repeatedly. Unique, one-clone
and many-clone cases, foreign equality, data/mapping/specification Weak custody
and last-owner release remain required.

This adds one shared DICE-retained data allocation per successful producer, no
global pool, lazy cell, native credit or cap. Existing route/key holders and
their derived Allocative visitors must account for the complete data/header and
actual wrapper layouts. Constructor argument/stack-data/Arc overlap and existing
specification scratch are separate from retained footprint; Allocative is not
peak-memory proof or native prepayment. Native service inputs still project the unchanged natural
request metadata. This is not a claim that the native byte bank covers arbitrary
DICE graph storage or that whole-command RSS fits. It applies the existing Buck2 `Hashed` routing/identity distinction using
the already selected standard hasher and existing Arc/Allocative ownership;
donor code is not imported. Production
edits stay in Bzlmod root-route construction/equality and the shared source-route
Hash branch. A focused helper/test leaf bounds additions to the large existing
host module. Loading supplies the actual-owner work regression. Require focused
owner and named direct-dependent/lifecycle checks, protected native/warm commands
and a frozen same-input original comparison before final review. Stopped prefixes
do not prove latency/RSS, Rust completion or activation. General remains Disabled;
the original27+3 clocks and every native/source/archive limit stay unchanged.

The [component receipt](wp1225-root-route-hash-acceptance-2026-11-09.json) now
records actual DICE key/cycle RED→GREEN, unchanged generic method/byte streams,
forced collisions, shared/foreign equality and Data/mapping/spec last release.
SourceRoute is48bytes; actual eval/observed/cycle holders are96bytes, satisfying
the unchanged256/320 guards. A unique route costs32additional retained bytes;
the real six-holder cluster drops92,719→91,446 in one whole-cluster traversal.
All839 Bzlmod checks pass. The Loading sweep is1188/1195, with six failures on
the exact matching-feature baseline and one reference-count test demonstrated
flaky on both pinned binaries. The Core direct-dependent selection is62/79;
all17failed names reproduce on accepted-main Core. No assertions are weakened.
All15 native cases pass, including14 guards and one four-command warm original.

Frozen original A/B/B/A has839 attempts/55roots/113records in every run and exact
cleanup. Three outer refusals are typed WorkDeadline; B2 is unclassified
Materialization mutation with sticky scope WorkDeadline. The unchanged extractor
can wrap a deadline this way, but the inner cause is not proved. Root-compute wall
intervals14.249/12.339/12.309/14.334sec are phase observations, not completed-command
latency/RSS or archive completion. Keep the raw classification distinction and
all unclosed bootstrap/activation gates. Independent final review accepts this
bounded component.

### Immutable observation-demand hash reuse

Select one private weak routing word on immutable `PathObservationDemand`.
The actual Rust CPU sample reaches Demand hashing directly and its static path
to the sampled OS path writer. Other path/hash/comparison callers share those
writers; do not attribute their complete sample groups to Demand. This owner
selection requires an actual inventory-returned Demand work regression.

Compute the original five fields once at each successful constructor: namespace,
normalized path, operation, raw Windows UTF-16 input and charged Image path.
Image eligibility validation remains before construction. Clone/Dupe retain the
scalar. Repeated hashes of each actual returned inventory Demand must write
exactly one u64/eight bytes per call (64 writes/512 bytes for 64 calls),
independent of path length; this is the acceptance threshold declared before
measurement. Construction still pays the original full field writer once.

Full equality and ordering compare all five original fields in their existing
order using platform Path semantics, ignoring the weak word. Keep Debug's
original fields, raw Windows spelling, operation/namespace identity, Image
selector identity and independent budget custody. No weak hash supplies source,
content, state, history, native admission or persisted identity authority.
`NormalizedAbsolutePath` storage and full generic Hash remain unchanged: the
repository workspace spelling candidate's pinned version-one SHA stream depends
on that full writer and must keep its exact bytes. Demand Hash is operational
map/DICE/shard routing only. Both shard injection and lookup retain the same
shared selector, whose bucket assignment is explicitly nonpersistent.

The positive per-value layout bytes flow through existing `size_of<Demand>` and
row-sized Image, Need, native/source and driver scratch forecasts. Measure
actual Demand/key/row deltas and retain Allocative ownership; add no heap owner,
interner, global cache, metadata exemption or cap increase. Existing path-owner
capacity charges remain exact because their representation does not change.
Prove full-field constructor binding, forced collisions/full OS ordering, raw
UTF-16 distinctions, actual DICE current-fact A/B/A/removal/cancellation and Image
left-key/result custody with exact final refunds. Relevant consumer builds,
native guards and warm originals precede acceptance. Original ABBA prefixes
remain secondary diagnostics, with outliers and aborted intervals retained;
completion, latency, RSS and General activation remain separate gates.

The [demand-hash receipt](wp1225-demand-hash-acceptance-2026-11-08.json)
records actual inventory RED→GREEN, 183 ordinary checks, five protected native
guards and four warm original commands. Demand/key layout grows 152→160 bytes
and rows 160→168; the original full path region and workspace identity production
remain byte-identical, and the real Linux v1 candidate golden stays exact.
An intermediate borrowed comparison tuple was found in codegen and removed via
direct original-field Eq/Ord before final builds and measurements. Final static
inspection qualifies remaining spills and makes no timing claim.
ABBA cycles609/832/853/853 retain two WorkDeadline refusals and two accepted
analysis terminal errors in the same bounded category/attempt/recorded epoch.
The full errors are withheld by the existing reason formatter, so identical full
error and successful completion are unproved. Next typed failure classification
must remain bounded/static and coupled to the demanded generic semantic fix;
no freeform data, new report cap or arbitrary error-output escape is selected.

### Bounded homogeneous FileBytes prerequisite discovery

Select a second homogeneous scheduling class for the same shared registration-row
and repository BUILD-import discovery boundary. First eligible whole Need fixes
its window class to Lstat or FileBytes. Keep the accepted synchronous Lstat
algorithm, forecast and four counter meanings unchanged. No caller, source,
repository, rule or function flag chooses the policy.

A whole FileBytes-only Need is eligible only when each new unique full demand's
exact terminal namespace/path Lstat key yields a current tracked Present regular
file with nonnegative size. Query those keys sequentially through DICE; never
inspect whole mutable epochs, Source credits or native IO, and never manufacture
a new metadata Need. Missing/revoked/unknown/error/nonregular/negative hints make
the whole candidate ineligible. Lock the class: mixed/class-mismatched/nonpath
Needs, semantic/outer/cycle errors and resource overflow are barriers. A first
ineligible Need returns unchanged; a later barrier returns only earlier pending
paths. Existing load-label prevalidation and terminal event closure stay exact.

Keep 32 inspected rows from the first hole, 32 unique full demands, 4096 bytes
per path and the unchanged 64 KiB frontier/control construction bound. The
FileBytes class additionally bounds the sum of known sizes for unique demands
to 256 KiB. Its only persistent hint state is that aggregate scalar; same-demand
duplicates already admitted in the same fixed transaction do not spend it again.
Before hint polling and before extension allocation, checked arithmetic includes
the old geometry plus actual wrapper/window/key/result/one-future layouts and
return storage. Synchronous ready/Lstat dispatch constructs no byte future. A
separate byte-only helper may allocate one ephemeral boxed future after checking
twice its actual unboxed frame for stack-to-heap overlap, alignment and box
controls within the same 64 KiB construction bound. Completion, refusal and
cancellation drop that job and its full pending/right owners. Use no future
vector, hint map or retained pool; do not raise or hide bytes in the old Lstat
1024-byte fixed allowance. Prove that ready/Meta dispatch fits that old allowance
for both concrete error adapters and all three production call sites; inspect
bounded final codegen to exclude an unconditional large byte frame in dispatch.
The fixed allowance measures the maximum of live semantic control phases:
incoming/returned error-or-ready plus one window, or consumed Need plus the
in-place window and synchronous candidate/iterator scratch. Those phases do not
sum after their owners retire. Drop rejected incoming Needs and operation-clone
temporaries before constructing a ready error. This object-layout forecast does
not bound compiler ABI stack slots, spills or whole-process RSS.

The 256 KiB total is a declared-hint scheduling envelope, not native permission,
prepaid data credit or a strict actual-capture/peak bound under drift. Every old
family-specific fresh FD/object/EOF/final-name/current-association check remains
authoritative. Generic content still consumes Source attempts before IO, including
failures; exact owned General verification keeps its existing exemption without
fallback while charging actual decoded bytes. Decoded history, live scratch,
body/backing/root/FD/process/stream/time caps and sticky refusal remain unchanged.
Whole batch authority validation precedes IO; quota admission is sequential and
an eventual failure publishes no partial epoch while retaining earlier spent
charges. Extra speculative capture can cause an earlier bank/time refusal than
serial discovery. This is an explicit Slug-native scheduling/admission revision,
not a claim of serial-equivalent memory pressure or Bazel restart timing.

Require actual Inventory and registration A-only/A+B withheld-content RED/GREEN
with truthful size facts, service only returned real facts, and complete in one
round with ordered targets and full source/certificate/event custody. Protect
exact/+1 totals, duplicates/zero-size files, current-fact replacement/removal,
class barriers, later errors/cycles/cancellation and native preflight/Source64/
drift/refund/General-owned verification. Original configured Rust runs must show
an installed unique FileBytes extension before acceptance. One feature-only
monotonic boolean records only a successful union adding a unique demand; first
holes and duplicate-only windows leave it false. Before/after snapshots remain
process-wide and nonisolated; preexisting true is unattributable, and an extension
is not proof of servicing or success. Keep this fixed report outside the unchanged
16 KiB phase reservation and within the existing aggregate/stream ceiling.

The [component receipt](wp1225-file-bytes-lookahead-acceptance-2026-11-09.json)
records the actual owner RED/GREEN, control-layout correction, protected native
proof and installed original-workload extensions. Its static terminal category
retains an opaque Registration wrapper; private leaf/API identity and successful
Rust completion remain unproved. Next use retained typed discriminants without
rendering or parsing payloads. Diagnostic work stays coupled to demanded generic
behavior, with no separate diagnostic-only integration or cap increase.

### Bounded typed Registration failure projection

The current original Rust failure retains an Analysis Registration wrapper.
Classify its borrowed causal variants before selecting the demanded generic
repair. A feature/test-only hidden Loading getter returns one fixed ASCII tag;
it changes no retained error, equality, DICE key, validity, event or source owner.
Use at most 32 inspected cause nodes including the initial Registration envelope.
Each Factored/Child wrapper consumes a step; exhaustion returns a fixed depth tag.
Match existing borrowed Node/diagnostic views without allocation, cloning, IO,
collection scans, labels, messages, plans, predecessors or success data. Never
call the presentation walker, Display/write helpers or recursive frontier lookup.
A private or flattened boundary remains explicitly opaque until a narrow typed
producer view is justified by the actual capture; infer no missing API from text.

Keep each static tag within 64 ASCII bytes and its complete terminal_leaf JSON
field within the existing 96-byte reserve. Core uses the hidden getter only for
native-probe-observer; default projection remains opaque. Keep all aggregate,
phase, native, work/cleanup and stream caps unchanged. Reuse natural wrapper,
privacy/poison, Arc custody and exact 32/33-node depth fixtures, then capture one
actual original command under the existing immutable inputs and supervisor.
Couple this instrumentation to the source-derived demanded generic behavior;
no diagnostic-only main integration or activation is selected.

The private ignored probe may use a strictly parsed terminal-only toggle to omit
only the optional InstalledProfile observer attachment/finish. Default profiling
stays unchanged; the classifier feature, Trace/Census and native progress/credit
counters remain active. Reduced mode is explicitly reported as enabled:false
with a fixed purpose; unavailable observer interval/DICE-family metrics are
absent rather than zero. Preserve the existing phase/aggregate reservations,
request/configuration/environment inputs, 27+3 clocks, admission and cleanup.
This tests instrumentation headroom; a different reached prefix or leaf proves
neither observer causality for an earlier error nor speed/RSS or Rust success.

### Shared immutable path ordering

The current bounded userspace IP profile exposes shared standard-library path
comparison work, not a complete owner attribution. Select only the natural
NormalizedAbsolutePath ordering boundary reached by real observation-demand
sorting/union. Its private Arc<PathBuf> is immutable and only borrowed as Path.
Pinned Arc::Ord always invokes PathBuf::cmp, even for the same allocation.
Use Arc::ptr_eq only as a sufficient Equal witness for that one path slot;
otherwise invoke the exact original PathBuf::cmp. PartialOrd delegates to cmp.
Keep derived Eq, Hash, Debug, Clone/Dupe and Allocative, all storage/constructors,
OS-native ordering, raw UTF-16 and subsequent Demand fields unchanged. Add no
cache, interner, field, native probe, permission or resource-cap change.

Before implementation acceptance, an actual PathObservationKey returned Need
must retain its original path owner. For 64 same-owner path/returned-demand
comparisons, old-equivalent fallback work is RED64→GREEN0. Independently owned
equal/different paths still take the full comparison and agree with std order;
operation/namespace/raw-input/Image distinctions survive shared path identity.
Private cfg(test)-only thread-local accounting measures deep fallback calls,
not components, bytes, time or native request totals. Preserve full Hash streams,
pinned workspace/config SHA bytes, layout and Image last-owner refunds. Validate
named direct dependents and protected native/warm originals before integration.
Balanced stopped prefixes and bounded codegen qualify cost and do not prove
whole-command latency, RSS, successful Rust analysis or activation. Other Path
users and distinct owners retain the original work.
The [component receipt](wp1225-shared-path-order-acceptance-2026-11-09.json)
records the accepted work boundary, preservation audits and native evidence;
it does not close the unreproduced Registration cause or whole-command gates.

For distinct Unix paths, scan the shared byte prefix in little-endian words.
An ordinary first differing byte has the same position in a normal component
on both sides. Compare those bytes directly. For dots, separators and proper
prefixes, compare the absolute suffixes starting at the last shared separator
with `Path::cmp`. The preceding components agree byte for byte. Keeping the
separator preserves interior dot handling for raw aliases. Raw equality also
proves path equality. The generic sorted-map invariant checks still apply.

### Operational configuration-key hashing

The fresh post-path IP-only profile directly samples `SlugConfiguration::hash`
at 13.18% self time. This is evidence of repeated full canonical-byte hashing,
not attribution of shared String/SipHasher samples or a command-speed claim.
Select the actual Analysis `ConfigurationKey` and Loading
`CommandRegistrationExpansionKey` lookup boundaries reached by configured
analysis and command-registration preparation. This is Slug-native operational
routing; all admitted semantic behavior and unsupported boundaries stay fixed.

Reuse the existing immutable 32-byte configuration projection as bucket input.
Analysis preserves the identity discriminant and delegates the Legacy arm to its
original complete writer; Loading preserves workspace/configuration/family order
and changes only the configuration slot. Full derived structural equality,
ordering, Debug, Clone/Allocative, constructors, layout and ownership stay intact.
Projection collisions only increase bucket contention. They cannot establish
configuration, function-owner or artifact equality. Global `SlugConfiguration`
Hash/StrongHash, canonical encoding, projection production, complete configured
identity and artifact/FileWrite writers remain byte-exact. Starlark owner hashing
is also operational bucket routing; its independent complete structural equality
and input-validity owner remain authoritative.

Buck2-derived `starlark_map::Hashed` supplies the concept of separating repeated
routing work from full equality/StrongHash. No donor code, extra cached scalar,
allocation, interner, constructor hash or owner is introduced: `finish_configuration`
already computes this projection once from all canonical fields. Existing positive
layout/accounting and last-owner lifetimes therefore remain unchanged. Keep tests
in separate owner-local modules; the large Loading module gets only a short Hash
implementation and test wiring, with no unrelated extraction.

Configured target keys also compute one 32-bit label routing hash on creation.
The tested 64-bit key layout fits it in padding. Equality, ordering and
artifact construction use the full label.

Loading and Analysis walk borrowed labels from immutable typed attributes.
Loading retains the first occurrence in dependency order. Analysis retains
each resolved edge with its original ordinal within the attribute and its
resolved configuration.

One DICE key reuses the existing native execution projection across candidate
selection, platform normalization and execution groups. The complete source
configuration and canonical platform label determine the immutable result.

Before acceptance, repeated fresh natural-key construction and hashing from the
same immutable configuration must reduce configuration-slot bytes from the full
canonical stream to exactly 32 per call for both families and observation keys.
The primary threshold is this exact fixed byte-work reduction, including fresh
constructors; no wall-time threshold is claimed. Verify Legacy exact writer,
forced bucket collisions with full equality, configuration mutations, workspace,
family, transition/platform distinctions, complete identity/artifact preservation
and actual registration A/B/A reuse. Global configuration tests and named direct
Analysis/Core/CLI dependents, protected native guards and warm originals must
pass. Balanced same-input bounded original captures qualify reached prefixes and
cleanup only. Full Rust cquery, archive/action closure, activation and equivalent
completed-command RSS/latency remain open. Replan only if an operational Hash
consumer actually requires a persisted/strong byte stream or full equality cannot
remain authoritative; routine test/compiler fixes stay within this boundary.

The [component receipt](wp1225-configuration-key-hash-acceptance-2026-11-09.json)
records both causal RED/GREEN owners, full identity/collision and direct-dependent
proof. All414 ordinary checks, five native guards and four warm originals pass.
Both bounded candidate captures reach a reproducible opaque Analysis Message
error at970 cycles; neither is a successful Rust cquery or proof of its cause.

Configuration construction writes nested fields into one buffer. Record each
length slot by byte offset and fill its big-endian payload length after the
append-only writer returns. The complete baseline and candidate encodings and
projections agree across target, environment, overlay restoration and Exec
values. The hand-framed control covers nested, empty and sibling fields.

### Optional expected checksum for General archive acquisition

Frozen actual Rust captures identify `plan_archive_checksum_missing` at970 cycles.
The borrowed Inventory classifier reaches that exact Plan variant before Analysis
formats it; Loading forwards both checksum strings unchanged, and that variant
is produced only when both are empty. This is an intentional checksum-pinned
capability boundary, not lost keyword arguments. Pinned Bazel9.2 revision
`8220c6198837d5c13d53fea211cf3282aa12408a` accepts omission and computes the actual
compressed-file SHA256 (BaseExternalContext494–562,1041–1177). DownloadManager240–315
uses provided-checksum cache/distdir lookup only when an expectation exists.

Select omission for the command-fresh General workspace archive owner. Expected
SHA becomes `Option<[u8;32]>` in the immutable intent; actual SHA remains mandatory
in the completed Archive result/history and Starlark sha256/SRI fields. None is
neither zero SHA nor a caller-derived known digest. Full equality includes this
absence and every original field. Preserve the original Some Hash field stream;
None receives an explicit new routing domain. StableKey spelling and final tree
SHA algorithms remain unchanged. Existing size-of/Allocative metadata forecasts
include positive Option layout bytes; introduce no cache, pool or new owner.

A supplied checksum still must match. None must bypass checksum-based distdir,
cache and expected-hash test-source lookup and perform a fresh ordinary file/HTTPS
acquisition. Plain HTTP must never be fetched for this absence slice; validate the
pinned Bazel filtering/error behavior within the existing transport capability.
Do not infer remote content from a distdir basename, source inventory, URL, caller
or canonical_id. Natural SelectedBCR/Source/overlay/patch producers remain strict.
Legacy generated plans/transcripts/materialization also remain checksum-pinned;
Loading refuses omission outside a command-fresh workspace instead of weakening
those old owners. This declared boundary is independent of repository identity.

The Core Workspace owner binds the request, root, bank and scope. Its shared
[compressed capture](wp1225-native-sealed-capture-acceptance-2026-11-29.json)
verifies actual SHA and EOF on an anonymous FD after all four seals. A supplied
expectation must match. Extraction rechecks frame and scope and publishes only
after physical success and FD closure. Fresh commands recapture the same URL.
[Sealed candidate verification](wp1225-sealed-candidate-sha-2026-11-29.json)
checks the expected digest during the full sealed read for both General Archive
and BCR Source. A mismatch advances the ordered search. Named captures keep
streaming verification. The verifier preflights scope and holds full admission
through every candidate. Paired Build saved 157 ms with matching worker results.
The [backing refund](wp1225-sealed-capture-backing-refund-2026-11-29.json)
keeps full acquisition admission through verification. The sealed owner refunds
credit above the larger of page-rounded length and reported allocated blocks.
It returns acquisition-only FD slots at handoff and retains one slot for the
sealed file. That slot and the occupied backing credit retire after FD closure.
The optional [decoded XZ owner](wp1225-sparse-xz-replay-2026-11-29.json) leaves
zero spans sparse. It prepays the full logical recording, fixes length before
sealing, and refunds unallocated backing after sealing. Logical caps and TAR
validation still count every byte, and replay reads from the same sealed FD.
[Packed Source replay](wp1225-native-packed-source-replay-2026-11-29.json)
uses one optional sealed BCR entry under the same bank and logical caps. A hit
requires the current verified compressed input and runs the full parser and
both Source manifests. Miss recording joins its one encoder before publication.
Pressure invalidates pending publication and evicts packed residency before XZ.
Exact within-command replay uses the accepted digest and tree. Keep full state,
predecessor, body, custody, source observation and Need checks.

Keep128MiB compressed capture,512MiB/call and1GiB/invocation decoded, every Source
attempt/byte/buffer counter and all root/metadata/FD/backing/work/cleanup caps.
No auth/headers/allow_fail/rename/strip-components/output-directory or new archive
format is admitted. Missing optional expectation never becomes native authority.
This admits the exact result-byte/omitted-option slice; command-fresh recapture
and existing platform/resource refusals remain Slug-native, other slices deferred.

Before acceptance, real generic Starlark with omission must be RED→GREEN on an
existing tiny archive, match independently computed actual compressed SHA/SRI and
extracted bytes, and agree with a pinned Bazel oracle/source regression. General
native tests must prove pinned mismatch, unpinned actual hash/EOF/frame, drift,
cancellation/refunds, same-URL A/B/A fresh commands and exact replay without read.
Pure tests distinguish None from Some(zero), preserve every Some Hash byte, keep
legacy rejection and full actual-result/history identity, and count Option layout.
Validate named Bzlmod/Loading/Core/CLI dependents and protected originals. Remove
unneeded temporary Analysis provenance before integration; diagnostic-only push,
caller adapters, invented expected digests and cap increases remain excluded.
Replan only if a closed actual-data producer/freshness owner cannot be preserved.
Keep the already-large Core repository_io module to narrow strict guards and
Some getter migrations; new optional dispatch stays in the workspace capture
leaf. Existing linear file/HTTPS stream kernels remain cohesive across transfer,
counters and cleanup, with thin strict wrappers sharing the same checks. Tests
use separate leaves; no unrelated source/transport extraction is selected.

The [component receipt](wp1225-optional-archive-checksum-acceptance-2026-11-09.json) preserves the original omission-refusal RED,
actual generic native A/B/A result and source-unlinked exact replay evidence.
Temporary Analysis/Loading/resource provenance is removed before integration.
A frozen failure-local capture identifies the next original Rust boundary:
`snapshot_successor_reserve` requests388,958,838 bytes while observed retained
credit is395,655,166, including388,968,290 capture bytes, under536,870,912.
All native cleanup refunds exactly. The existing successor forecast overlaps
already-live producer credits; this is modeled admission evidence, not an RSS
measurement or a proof that all later publication stages fit. Next review native
credit custody across snapshot, transcript, epoch publication and history owners;
preserve full history, construction overlap and fixed limits. No ownership or
credit-transfer change is accepted by this optional-checksum component.

### Compact immutable workspace bodies

Status: independent design/source/final review ACCEPT; executed bounded component
proof is recorded in the [component receipt](wp1225-compact-body-acceptance-2026-11-09.json).
The generic six-archive chain, File/Read, seal and last-reader retirement pass
under the original bank and27+3 clock. One qualified run reaches sealing at
26,661ms, leaving339ms observed work headroom; this proves no repeatability,
causal latency saving or RSS result. This Slug-native representation changes
no caller permissions, limits or production activation.
The separate optimized original reaches LLVM4 and refuses std5 before decoding:
the first typed native ResourceLimit is a67,108,928-byte XZ allocation for a
64MiB payload. Its native-use endpoints are observations, not atomic transaction
state. Cleanup is exact. The decoder's136MiB allowance is not the refused limit.
Six selected archives require631,202,064 candidate-unique whole-file bytes before
controls. An exact miniz block census round-trips every block and measures
332,690,138 stored bytes over all150 selected occurrences, without assuming
deduplication. This selects a representation experiment, not native fit or RSS.

Bzlmod owns a closed immutable `RepositoryWorkspaceBody`: Raw transfers an
existing Arc plus an inline routing word; Packed shares private data owning
independent 64 KiB blocks. Up to four adjacent blocks share an exact byte
allocation, with checked 32-bit end offsets into each payload. Equal stored
and logical lengths identify raw blocks. Only whole-body clones share storage.
No FD, IO, Scope, resource bank, mutable root, global pool or decoded cache enters
pure DICE. Existing Source digest states and Execute output types stay unchanged.

Packed construction knows the complete logical length. Require exact full blocks
and one final short block, strict complete codec input/output validation and
full comparison with original bytes before any immutable block publication.
All count, storage and extent arithmetic is checked; no malformed public factory
or fallible decode appears in pure Eq/Hash. Independent values compare every
logical byte, including across Raw/Packed forms. Same actual allocation may
shortcut; a weak word or storage membership cannot authenticate content.

Ordinary body Hash deliberately becomes one representation-independent writer:
logical usize length, then fixed logical64KiB byte writes, final short write and
no byte write for empty. This is an explicit operational-domain revision to the
prior components' unchanged-Hash wording. The scratch canonicalization pool is
its only identified consumer. Raw construction and Packed input traversal cache
the exact StarlarkHashValue of that writer before returning the value. SmallMap
hashed insertion and lookup use that value consistently, with full Eq on
collisions. There is no raw-slice borrowed lookup with a different hash, nor
historical decoding merely to seed or route the pool. Generic Hash still writes
all logical bytes. Canonical workspace SHA and StableKey owner/reservation streams
retain their exact domains, framing, ordering and bytes; compression is absent
from semantic identity.

Core's covered snapshot producer encodes directly from verified FD chunks; it
never allocates a complete raw file first. Prepay builder tables, final controls
and transfer overlap before construction. The 2 MiB scratch allowance covers
encoder tables, output and validation buffers, and up to three pending blocks.
Admit each validated block's selected bytes before copying them. The finished
payload allocation contains exactly the admitted bytes for its group. Every XZ,
capture, metadata and prior-body credit remains concurrent. Failure/cancel/frame/
EOF refusal drops partial payloads before their credits. The existing uncovered
capture remains fully prepaid Raw; Packed refusal never retries through it.
The owned process worker keeps its existing256KiB stack. Native block assembly
and encoder roundtrip validation use fallible fixed-capacity heap buffers under
the same2MiB encoding credit, never a decoded cache. Pure Eq/Hash stay heap-free;
range comparison decodes into one block buffer without a nested copy buffer.
An actual fixed-stack regression and authentic warm process proof discriminate
this placement; a semantic memory allowance alone proves no ABI stack fit.

Logical archive/history1GiB and Process64MiB totals use full decoded lengths.
Full uncovered forecasts remain logical payload plus complete owner controls.
Covered forecasts still subtract only independently leased logical payload terms;
controls stay conservative in both metadata and full native body leases. The
native ledger covers actual encoded/raw payload, owner header, tables and private
controls using whole-owner identity and held guards. No negative compression
subtraction, bank-total refund, partial-block sharing or logical-to-backing
reclassification is permitted. Existing flat history and filtered final-data
owners retain all origin checks and payload-before-credit release boundaries.
Native completion checks body-free reservation and coverage origin before decode
admission or foreign-state traversal. A foreign bank/scope/reservation therefore
refuses without spending comparison credit; if both coverage origin and a
predecessor are foreign, the coverage-origin refusal takes precedence. This is
an explicit Slug-native refusal-order choice for the new decoding requirement.

File writes, full verification, recovery, sealing, readers and SHA stream logical
chunks while preserving fresh FD/name/frame/EOF/mode and cancellation checks.
Loading reads append directly into the existing bounded evaluator String;
template materialization replaces its existing source Vec copy. Preserve its
actual limit/error order, including external source routes; no invented native
grant covers evaluator allocations. Public FileBytes stays Arc-backed and1MiB
bounded. A Packed body requires a separately prepaid Source decoded target with
the encoded owner live, unchanged cumulative DecodedBytes and owned SourceAttempts.
Raw transfers the original Arc. No permanent decoded copy is retained.

Closed realizations retain their privately derived canonical source identity.
After exact full transcript equality, `canonicalized_for` may clone that identity
while replacing the transcript aliases with the native canonical transcript.
The comparison includes reservation, initial state, every record, retention and
logical body bytes; a mismatch remains `ForeignPredecessor`. No caller-provided
digest, comparison witness or weak routing hash can authorize the rebind. Core
holds decoder credit through the pure comparison and preserves all origin,
coverage, construction and release checks. The command and progress sealing
owners forward this checked realization rather than deriving its SHA twice more.
Direct `realize(consumed)` and `seal(consumed)` keep their unused-record checks.
Fresh physical verification still reads and compares the complete actual tree.
Independent design review accepts this reuse; execution must prove unchanged SHA,
native alias ownership, mismatch refusal and zero additional SHA derivations.
The predecessor's receipt preserves its qualified six-chain and stopped original
evidence. The current private-codec proof below retains the same631,202,064
logical archive body bytes, full820,514,816 decoded tar bytes and eight complete
records. Final scope, reader, full-refund and unchanged input-frame assertions
pass. Native credit is not RSS; explicit pinned effects do not reconstruct
omitted-checksum intent from original Starlark. The original end-to-end outcome
remains unproved; its current stopped prefix and remaining work are below.

Before acceptance, prove cross-form full Eq/arbitrary-Hasher method streams,
cached routing equality, exact canonical SHA and unchanged logical limits.
Repeated transcript completion must not decode history for bucket routing;
forced collisions and equal foreign allocations keep complete comparison.
Prove actual encoded exact/+1 admission, partial-construction/cancel retirement,
changed old/new physical overlap and deleted-history/final-reader release.
Tests whose physical-byte premise equalled logical bytes must retain a real
representation-aware refusal/release discriminator, never lose assertions merely
to pass. Validate named dependents, fresh default CLI and protected originals,
then the actual six-archive chain/File/Read/seal/last-reader closure under512MiB,
FD512, backing8GiB and27+3sec, plus the exact original separately. Whole-command
RSS<=1.25xBazel, public Rust and General activation remain independent open gates.

### Repository glob complete-anchor preservation

Status: validated bounded component; independent acceptance is recorded in the
[component proof](wp1225-repository-glob-anchor-acceptance-2026-11-10.json).
This Slug-native tracked-boundary repair preserves existing admitted glob
semantics and native authority. Repository segment listing first resolves its
actual source path, then retains that result's complete logical anchor beside
the requested logical path. Both Legacy and Observed listing use the existing
checked anchored constructor for `Some`; Host and unbounded `None` keep their
existing constructors. Never substitute the terminal content-origin anchor for
a different logical path: existing anchored resolution selects the correct
terminal Source namespace and directory facts.

Checked construction failure returns existing `EscapesAnchor` with the complete
anchor and empty failed-listing observations. The caller still unions original
resolution observations. No fallback, path-derived authority, prefix relaxation,
new error/API/key field, cache or native owner is introduced. Existing anchor
Arc/Dupe/Allocative storage, full structural Eq/Hash/source context, observations,
raw names, ordering, exclusions, Need/error precedence and confinement remain.

Corrected identical tests fail RED4 and pass GREEN4, including actual observed
General anchors, bounded Legacy, fact-Arc custody, warm reuse and materialization/
Source A/B/A restoration. Fixtures reuse independent fact epochs rather than
inventing new owners for unchanged inputs. Workspace19 passes; ordinary Loading
1191/1197 retains the exact six baseline failure bodies; Core authority2 passes.
Fresh Core/defaultCLI and20 unique native selectors pass across qualified runs.
The new authored four-File BUILD recursive glob/exclude reaches normal cquery
with exact root/sub-directory confinement and complete owner/resource retirement.
Its bounded test-only graph-thread retirement wait preserves every Weak and exact
refund assertion; command clocks and production cleanup remain unchanged.

The frozen original remains incomplete:840computes/55roots/122records, Execute3
recorded then Execute4 plus one path pending at typed SourceWorkDeadline. Cleanup
is exact168/0FD/0backing. This does not attribute the earlier859 refusal to glob,
prove its removal, establish speed/RSS or close Rust/action/REAPI/Slug. All limits
remain unchanged and General production stays Disabled. Next attribute current
reached work under the existing finite observation contract; no blind repeat or
presumed successor API repair.

### Operation-local Body comparison scratch

Status: independent design/source/final review ACCEPT; executed gates pass.
The [bounded component proof](wp1225-range-scratch-acceptance-2026-11-10.json)
preserves causal work, actual use and exact TEMP retirement. This Slug-native
scratch revision preserves the full immutable Body representation and every
exact identity/integrity domain. Current-source IP and static initialization
evidence motivated the work without identifying caller or CPU cost.

Add synchronous `Body::with_range_comparison`, whose callback borrows a mutable
`FnMut(usize, &[u8]) -> bool`. It exposes no decoded bytes, pointer, validity tag
or authority; neither comparator nor scratch may escape the callback. Raw and
empty Packed dispatch delegate ordinary `range_eq` without preparing a block.
For nonempty Packed, a separate private `#[inline(never)]` frame owns one
initialized64KiB stack array. Public dispatch and the shared Packed range kernel
own no array. The comparison closure borrows that array; it must not move/copy
the payload into another closure frame. Concrete fixed-stack testing must prove
compiled nesting, not merely count semantically live buffers.

Every invocation repeats checked offset+length bounds and the same complete
decode of every intersected compressed block, including repeated offsets and
calls after mismatch. Retain the old inside-range short circuit, raw-selected
blocks and exact Boolean outputs. There is no decoded-answer/block-index cache,
pool, dictionary, unsafe uninitialized storage or new dependency. Ordinary
single-range `range_eq` keeps bounds-before-initialization and its valid-empty
Packed behavior. Whole-body traversal and `copy_into` remain unchanged. Body Eq
keeps pointer/length fastpaths and left traversal, preparing the repeated right
comparison once; all full Hash/routing/canonical SHA and stored bytes remain.

Migrate the repeated whole-operation loops in same-path/recovery observation,
seal, ViewComparison, routed Owned read and rooted owned content verification.
Keep observed_equal's eager comparisons after mismatch, every FD read/frame/
EOF/mode/name/cancel check,128row/4comparison/512MiB recovery predebit and leases.
Other loops keep their existing mismatch and error precedence. Both Owned
`read_file` SHA APIs remain mandatory; FileDigest still consumes captured SHA.
Keep actual DecodedBytes charging before comparison, materialized Arc prepay/
fresh-byte filling, pair memo/active checks and all ownership coverage unchanged.

The prepared nonempty Packed helper initializes before its callback, so an
early FD failure, no callbacks or invalid-only callbacks may initialize once
where the old loop did none. This bounded preparation timing is explicit, with
no new heap/fallible admission or error mapping. Existing native IO/decode and
double ViewComparison reservations precede use. Reuse replaces the old callee
block without adding another simultaneous buffer; keep291,344decode scratch,
2MiB construction and actual256KiB workers without refund or cap changes.

Prove causal RED first using a forwarding-only callback helper and real scoped
cfg(test) initialization/range/decode argument counts. Unchanged mixed Eq and
nonaligned/repeated/mismatch-then-later/empty/invalid scripts must complete full
logical/stored-byte, Hash/canonical SHA and lifetime controls before the final
N-to-one initialization gate, with identical required decode calls/bytes. Raw,
empty-helper zero callbacks and old invalid single-range behavior stay distinct.
Extend the actual256KiB/live64KiB test across Raw/empty Packed, every Eq
orientation and direct prepared calls. Require ordinary Bzlmod and affected Core
controls, fresh default CLI, native18/six-archive closure and final original.
Bounded actual-original scalar work proof and exact TEMP retirement precede
final acceptance. Historical REAPI inherits only unchanged logical/storage/
identity/transport domains after equivalence proof. Full Rust/action/REAPI/Slug,
HTTPS-None, completed-command latency/RSS<=1.25xBazel and activation remain open.

The initial forwarding baseline aborted at the unchanged fixed-stack gate.
Static ELF inspection exposed inlined array frames; independent review accepted
outlining the old single-range scratch and callback forwarding before reuse.
The corrected baseline passes the unchanged actual256KiB/live64KiB test and
policy control, failing only the two final initialization tuples (3-to-1 and
7-to-1). Candidate passes all four with identical required range/decode work,
stored bytes, Hash/canonical SHA and Weak lifetime controls. No stack increase
or waived case. Actual original-use counters record967 initializations,
89,708 valid Packed ranges and88,557 full compressed-block decodes; flags clear.
These are source work requests, not measured baseline savings or machine cost.

After exact three-copy TEMP retirement, production Bzlmod860/Core114/native18
and six-archive seal/reader closure pass under unchanged limits. Six-archive
seal closes at10,104ms work with335,544,782 peak native credit, not RSS. Observed
original stops859/55roots/123records at an unclassified native-workspace refusal;
final production stops earlier785/53/109 at source WorkDeadline, with a30.272s
refused callback. Different reached work and finite phase data establish no
cause or comparative performance. Both clean to168retained/0FD/0backing. Keep
both outcomes; a blind repeat is unjustified. Next attribute the refused work
through a reviewed finite stage/typed discriminator on current source, without
presuming an API repair or changing resource limits.

### Construction-local Body encoding workspace

Status: independent design/source/final review ACCEPT; executed gates pass. The bounded
[component proof](wp1225-body-workspace-acceptance-2026-11-10.json) preserves source,
causal work, actual use and retirement evidence. This is Slug-native construction
scratch reuse toward the same
generic repository/Rust closure. The current source-free profile reaches Body
codec work; it assigns no allocation caller, removable CPU cost, speed or RSS.
The separate XZ audit remains evidence, not permission to omit decoder work.

One `RepositoryWorkspaceBodyBuilder` owns two initially empty heap Vecs for
encoder output and roundtrip validation. After the existing append framing
checks, first use fallibly reserves exact output capacity72,109, rejects observed
excess capacity and initializes its full slice. Every block still invokes the
same fresh-table `compress_into`. After successful compression, first validation
use fallibly reserves exact65,536 with the same capacity check. Initialize only
the maximum logical block length seen, so a single short block keeps its old
initialization work. Reuse initialized slices across this construction only.
Every append, including raw-selected blocks and retries, still strictly decodes
the entire encoded block and compares every original byte before admission.
Keep byte-identical encoded streams, raw-if-not-smaller selection, independently
allocated immutable block Arcs and exact admission before retained allocation.

Vec headers belong to `storage_bytes` through `size_of::<Builder>()`; dynamic
buffers and complete assembler/codec/transfer overlap remain under the existing
separately prepaid2MiB scratch allowance. Retire workspace before publication
and before its scratch credit on finish, error, cancellation, unwind and recovery.
First-append allocation/codec/admission order stays unchanged. On later failures,
initialized scratch may remain in this Builder until retry or drop; blocks,
cursor and routing state do not advance on refusal. A changed-byte retry must
repeat the full codec and comparison work. No working slice enters PackedData.
Keep the fresh small/large LZ4 table choice on every call; a persistent table can
change final-short storage and is outside this decision. No cache, pool, unsafe
uninitialized buffer, dictionary, new dependency or DICE/semantic owner is added.

Acceptance requires a real-site scoped work RED/GREEN with unchanged tests:
mixed compressible/noise full blocks and a final short block preserve independent
fresh-compressor block bytes/flags/layout, complete decoded bytes, logical Eq,
full Hash/routing/canonical SHA, exact Arc admission and last-owner retirement
before the bounded-work assertion. Required per-block encode/decode/comparison
calls and bytes stay unchanged; transient reserve requests become two per
nonempty Builder and initialization72,109 plus maximum logical block length.
Empty/invalid framing performs no workspace requests. Refusal/changed retry,
single-short initialization, independent builders, full scratch/control forecasts
and the actual256KiB thread
with a live64KiB caller remain discriminated. These are explicit reserve and
initialization requests, not global allocator calls or machine zeroing counts.

Require positive actual-original repeated append use with bounded temporary
scalar counters, exact diagnostic retirement, ordinary Bzlmod and affected Core
controls, fresh default CLI, native18 protections, six-archive/File/Read/seal/
last-reader closure and a final production original under all unchanged limits.
Historical REAPI proof inherits only unchanged stored/logical identity and
transport domains after independent byte/flag/layout equivalence; it does not
prove new scratch behavior. Full Rust/action/REAPI/Slug completion, successful
HTTPS-None, completed-command latency/RSS<=1.25xBazel and activation remain open.

### Private fast body codec trial

Status: independent design/source/final review ACCEPT; executed bounded component
proof is in the [component receipt](wp1225-fast-body-codec-acceptance-2026-11-10.json).
Production activation remains Disabled. The bounded offline comparison is at
`/tmp/slug-wp425-validation/fast-block-codec-census-assessment.json`
(SHA256 `7a532163df1ff5ad50342d6411661b29f023a97347a0f1727cb7dfe41bb26987`).
The same819,839,043 logical bytes across12,621 blocks require3.075s miniz versus
0.978s LZ4 setup-plus-encode thread CPU, and1.683s versus0.245s validation-decode
CPU. Synchronous measurements include clock overhead; an untimed historical
reference affects cache context. Selected-compressed decode is an extra pass on
different populations. These are helper observations, not native verifier or
completed-command latency claims.
LZ4 stores403,860,109 all-occurrence payload bytes versus332,690,155 for the
production fixed-output miniz path. Candidate-unique body models are311,246,584
versus257,704,200 bytes; fingerprint grouping is not native equality or bank fit.
The separate growing-output historical reference reproduces the old332,690,138
and257,270,806 payload pins. Its35 differing selected block lengths expose47
production-larger and30 reference-larger bytes, with no store-choice changes.
No precise internal cause is inferred from that net17-byte difference.

Scope is the private Bzlmod body codec and its construction tests, workspace
dependency wiring and these contracts. Pin `lz4_flex =0.14.0` with only
`safe-encode`, `safe-decode` and `checked-decode`; resolved `alloc`, `std` and
frame features must remain absent. Use bounded block `compress_into` and
`decompress_into`, no frames, prepended lengths, dictionaries or decoder fork.
Require input at most72,109 bytes and output at most65,536 bytes, exact returned
output length and full original-byte comparison before closed publication.
The safe decoder returns no consumed count: full input exhaustion relies on the
audited pinned decoder's sole successful exit, not an invented runtime counter.
Malformed input must be distinguished from legal equivalent encodings.

Packed owners and blocks remain private and unexported. Rename the private
compression flag without changing its layout. Keep the existing64KiB framing,
raw-if-not-smaller choice, Arc/Dupe/Allocative ownership, full logical Eq/Hash,
cached routing, canonical SHA, histories, native coverage and release ordering.
Keep2MiB construction admission and the admitted Linux64 decode reservation of
291,344 bytes; reclaim no resource headroom in this substitution. The previous
reservation is4*65,536+2*10,504+8,192, measured against the pinned miniz decoder.
Prove the LZ4 table and nested decode workspace fit these reservations; codec
no-allocation does not make body construction allocation-free.

Independent design review precedes code. Reuse the actual256KiB thread test
with its live64KiB caller buffer, extending it across both encoder table regimes.
Run focused body/identity/coverage checks and named direct dependents, fresh
default CLI, protected native pressure/refund/history/metadata/warm cases, the
actual six-archive/File/Read/seal/last-reader gate and the exact original command.
Preserve512MiB native credit, FD512, backing8GiB,27+3 seconds and the fixed worker
stack. Larger encoded storage must pass actual admission; forecasts cannot
replace this gate. Genuine fresh-backend REAPI execution/restoration remains
required. Accept only the evidenced reusable component; full bootstrap,
completed-command RSS<=1.25xBazel and production activation remain open.

Executed proof:854 Bzlmod checks include the actual fixed-stack/table-threshold
regression;60 focused Core and18 protected native cases pass. The actual six
chain reaches sealing at12,405ms with335,539,406 peak native credit and exact
last-reader retirement. Both genuine fresh-backend REAPI transport/restoration
checks pass. Loading1190/1196 retains the exact six independently verified
baseline failures, without omitted assertions. The original reaches840
computes/55roots/114records, accepts LLVM4 and partially decodes std5; it remains
unfinished with sticky WorkDeadline, an unclassified Materialization mutation
and exact168-byte/zero-FD/zero-backing cleanup. The inner mutation cause is
unproved. Root-compute wall remains10.176s and completed workspace progress
12.670s in this stopped run; process CPU, nested wall scopes and event counts
are not self CPU or proof of redundant work. Next attribute these remaining
categories under the same freshness/history/cap contracts before selecting reuse.

### Archive completion canonical body routing

Implementation status: independent design/source/final review ACCEPT;
executed component proof recorded in the component receipt.

Outcome: avoid repeated full body-key hashing for already canonical immutable
allocations during general transcript completion, toward authentic Rust archive
and command closure under the unchanged limits. This is Slug-native physical
work routing. Complete histories, API validation, source binding, Eq/Hash/SHA,
fresh FD verification and production activation retain their current contracts.

Preserve the original byte-key pool construction and full validation/metadata/
scratch admission. Its initial pointer set includes equal foreign allocations
whose attempted insertion did not replace the retained key. Clear and rebuild
that SAME prepaid set from actual pool keys before canonicalizing incoming bodies.
Only exact pointer+length membership may retain the current canonical Arc without
another byte lookup. Every miss follows the original full-byte Hash/Eq,
replacement/new-body admission and process-limit path, then adds only its
resulting canonical pointer. Strong pool-key Arcs prevent address reuse; neither
an insertion attempt nor content equality alone certifies pointer membership.

Both maps keep their existing refs capacity and scratch forecasts. SmallSet.clear
preserves backing; canonical keys are no more numerous than the old distinct
allocations plus incoming references already counted by the forecast. No third
collection, retained field, cache, new hash domain, global interner, body wrapper,
cap or native authority is introduced. Old pool-seeding hash work remains full;
all logical body/history accounting and independent foreign allocation costs stay
unchanged. Native capture, fresh comparison and SHA/identity writers are untouched.

The component's temporary four-stage observer separated capture/verification,
extraction, snapshot and exact pure transcript.complete. Four reached completion
calls totaled430,875,597ns, with clean qualifiers and exact cleanup. This supports
investigating reached work, not attributing that entire time to hashing. The
actual128KiB transcript discriminator is RED→GREEN for redundant lookup bytes;
seed work, foreign canonical replacement and refusal order remain its controls.
A same-input stopped run already recorded113 operations without the fix, so
frontier differences cannot establish a speed change.

Temporary timers, Scope/control layout additions and versioned lossless counter
reporting were fully preserved with frozen source, binary and raw evidence, then
removed before final source validation. They are not shipped by this component;
final Core/Source/report schemas retain the baseline implementation. No standalone
diagnostic milestone or timing comparison across different scaffolding is claimed.

Scope: Bzlmod sequence canonicalization plus two small cfg(test) work/regression
leaves. Validation covers canonical same-Arc Exists/Read completion, equal-distinct
initial/history edges selecting the true first retained key, new equal foreign
Weak retirement, differing same-length bodies and full history, invalid results
before hashing, and explicit counter overflow. Reuse owner/direct-dependent and
protected native/warm checks; freeze the same-input original separately and retain
exact cleanup, limits and all incomplete command/RSS/activation qualifications.

The [component receipt](wp1225-canonical-body-routing-acceptance-2026-11-09.json)
records562 qualified checks, twelve native guards and four warm originals. Final
Rust records113 operations, with LLVM-tools partially decoded before sticky
WorkDeadline and exact cleanup. A temporary unoptimized capture already reached
that epoch; no timing/frontier/RSS improvement or full-command success is claimed.

### Bounded cross-path native body recovery

Status: independent design/source/final review ACCEPT; component proof in receipt.

Outcome: let a native snapshot reuse a live same-root body at another path after
fresh payload admission refuses, toward authentic Rust archive closure under the
unchanged bank. This is Slug-native physical admission. The existing canonical
body coverage, complete semantic histories, exact API validation/identity and
production gate remain authoritative.

A bounded read-only inspection of the five original toolchain archives found
457,699,407 bytes of prior unique size/SHA fingerprints. LLVM-tools adds
194,603,423 selected regular bytes, including a186,887,776-byte candidate matching
prior rustc at a different path; new unique fingerprints total7,162,196 bytes.
These are candidate-selection evidence, never byte equality, native coverage,
whole-command fit or RSS proof. The full original command currently stops at
sticky Source WorkDeadline during LLVM extraction, before its snapshot.

Preserve normal same-path fresh comparison and reserve-before-allocation capture.
Split fresh body admission so only refusal of the exact payload/Pending control
byte-bank reservation is recoverable, specifically the bank's ResourceLimit;
ChargeOverflow stays fatal Resource. Origin/Scope checks, layout arithmetic,
BodyMap growth/actual-capacity validation and arbitrary Resource errors remain
errors. Existing reserve_new callers retain their original Result behavior.
Recovery never clears or bypasses sticky Source refusal. Perform current Scope
and active checks before selecting a recovery candidate.

Search only existing pending candidates and the committed root-local ledger.
Capture their finite row endpoints and visit pending then committed insertion
order, inspecting at most128 rows TOTAL. The maps stay append-only; ignore later
appends. Hold no candidate array, digest/index, third map or global interner.
Prepay the bounded cursor, one cloned lease and comparison control from the same
bank before search; existing snapshot IO scratch remains charged. If this small
admission refuses, preserve Resource. Under a brief ledger mutex, clone at most
one exact-length known lease, then release it before every active/Scope callback,
RootIo read, DICE call or async work. A cursor cannot migrate to another origin.
Inspecting other lengths consumes the row allowance but no comparison allowance.

Permit at most4 complete comparisons and512MiB cumulative comparison bytes per
recovery. Debit the full candidate length with checked arithmetic BEFORE IO;
an exhausted window preserves Resource. These are local recovery-work bounds,
not Source attempt/decoded-byte allowances or changes to existing caps. Reuse
the complete framed stream under the [reviewed comparison amendment](#complete-framed-body-comparison-without-discarded-digest):
RootIo::read_file_contents keeps actual regular FD and named-frame checks, exact
length and true EOF without requesting the independently discarded digest.
This explicitly supersedes the prior SHA-even-after-mismatch algorithm promise;
read_file/digest_file still compute full actual SHA for their consumers. Compare
every byte eagerly even after mismatch, then also match the captured frame to the snapshot frame. Only
full equality permits retain_claimed on the exact live lease in this same
pending/ledger association, followed by returning its existing Arc. No new body
allocation or partial snapshot is published. Mismatch continues within the
window; no match returns the original Resource. Current deadline/cancellation,
IO or frame drift discovered during recovery may outrank that admission refusal;
declare and test this error order rather than masking those failures as Resource.

Scope: private Core body_coverage helper/tests and narrow snapshot capture join;
reuse existing native command/archive fixtures in small test leaves. No Bzlmod
representation, semantic Eq/Hash/SHA writer, Source/RootIo algorithm, public API,
cap, dependency or production activation change. Compare Buck2-derived SmallMap
indexed traversal and existing credited leases; no donor runtime/code import.

Validation: execute an actual native48MiB different-path duplicate under64MiB
retained credit as RED before the fix, then GREEN through capture, completion,
following operations, materialization/seal and final reader with full histories
and exact cleanup. A genuinely different48MiB body must still refuse. Cover
pending and committed discovery, fixed row/compare/byte windows, foreign origin,
sticky Scope, cancellation and FD/frame drift; reuse accepted protected guards.
Then run the five original payloads through the ordinary generic native archive
chain with512MiB and27+3 seconds, separately from full authentic Starlark cquery.
The same-input original Rust command retains its independent closure/latency/RSS
gate; archive-only success cannot close it. Replan if actual unique payload and
mandatory live controls cannot fit, rather than discounting history or raising
limits. Independent design ACCEPT precedes code; final review precedes landing.

The [component receipt](wp1225-cross-path-body-recovery-acceptance-2026-11-09.json)
records224 Core checks, actual scaled RED→GREEN, preserved changed-body refusal,
three new native cases, twelve protected guards and four warm commands. All five
original artifacts complete the generic native archive chain and final-reader
cleanup with464,861,603 unique retained body bytes and526,975,068 peak admitted
credit under the original512MiB/27+3 limits. Direct effects pin expectations;
this is separate from authentic Starlark cquery and from RSS. The same-input full
original records111 accepted operations then Cargo Archive WorkDeadline with
exact cleanup; prior stopped captures reached113. No speed/frontier attribution
or command/RSS/activation closure follows. Next investigate reached end-to-end
work; the archive-only ownership envelope now has actual native proof.

### Pinned single-threaded XZ library revision

Status: independent final ACCEPT for the bounded component. General
production remains Disabled. Pre-revision
whole-run owned userspace IP evidence reaches `lzma_decode`; it assigns no
runtime caller, phase or removable cost. A separately reviewed warm ABBA
comparison of the same low-level reader over the six pinned Rust archives
retains all820,514,816 decoded bytes and full SHA256 values. Old/new mean worker
CPU is6.286/4.390 seconds; CPU0.698387 and wall0.698361 ratios pass the declared
0.95CPU/1.05wall thresholds. This default-allocator read/decode/hash/drop helper
does not prove native admission, command latency/RSS or completed Rust.

Select exact `liblzma` and `liblzma-sys`0.4.9 (vendored XZ5.8.4) through the
existing `xz2`/`lzma-sys` dependency aliases, replacing both linked providers
atomically. Disable defaults and enable only static linkage on both; no
bindgen, runtime parallel decoder, LTO or version-check bypass. Preserve the
pinned toolchain and assertions/overflow checks, including build overrides.
This supersedes only the prior pinned-library-version promise below. The
Source decoder, raw stream/allocator ABI, stable callback owner, exact native
prepayment,136MiB logical/C ceiling and end-before-credit retirement stay with
their existing Rust owners. Actual changed C allocation shapes must satisfy
the same bank; no resource cap, clock, worker stack, full read/decode/hash,
freshness, cancellation, history or authority contract is relaxed.

The version revision is Slug-native. Admitted archive bytes/integrity stay
exact; additional valid ARM64/RISC-V filters and earlier malformed-LZMA2
refusal are genuine version behavior changes, not universal Bazel-format parity
or new process permission. The high-level fallback changes empty-output and
StreamEnd handling. Exercise its actual reader through the ordinary tar
extractor on Linux with authored bytes/mode/mtime/counts, concatenation/padding,
late footer/truncation/junk and repeated EOF/empty reads. Keep every existing
oversized-dictionary magic/filter/property/CRC assertion unchanged.

Acceptance requires current decoder/allocator/format/cancel/deadline/partial-init
and refund controls, owner/direct-dependent builds, fresh CLI, protected native
cases, actual six-archive/File/Read/seal/last-reader closure and one frozen
original under unchanged27+3/512MiB/FD512/backing8GiB/256KiB limits. Inspect
actual static library versions, C profiles/assertions and Rust build profiles.
Cargo-only evidence is insufficient: regenerate and reconcile the current
Cargo/Bazel catalog, including earlier missing LZ4 and the new aliases,
features, build scripts and source checksums; do not invent generated entries.
The root must review a finite pinned generator invocation before execution.
Independent final review, compact evidence and source/plan checks precede
commit/push. Full Rust/action/REAPI/Slug, scoped HTTPS-None, matching completed
latency/RSS<=1.25xBazel and production activation remain open.

The [component proof](wp1225-xz-library-revision-acceptance-2026-11-10.json)
records Core/default-CLI builds,35 ordinary checks,20 native passes and all
six original archives through File/Read,realization,seal and last-reader release.
Full820,514,816 decoded bytes remain checked. Actual Cargo/Bazel regeneration
reconciles all503 packages, aliases, static/manual bindings, build scripts and
earlier LZ4; independent delta review and fresh no-repin/error-lock check pass.
The generator uses a private fixed readonly ambient-config view and Shared-target
scratch; original configuration bytes/modes and declared Cargo cache remain
unchanged. This preparation environment does not alter Slug process permission.
All6,774 pins were exact at every capture postcheck. One original records898/55/131,
Execute12 accepted then Execute13 pending at typed SourceWorkDeadline; exact168/0FD/0backing
cleanup. Prefix progress is not causal speed or completed-command RSS. Attribute
current reached work next; no blind repeat or presumed API repair.

### Charged gzip decoding

BCR and generated archives share `flate2` framing and the Rust `zlib-rs`
inflater. Reserve 256 KiB for headers and input and 64 KiB for codec state
before construction. The owned decoder drops before both charges release.
Preserve complete trailer validation, streaming byte limits, rooted writes
and both Source manifests. The
[gzip backend receipt](wp1225-rust-gzip-backend-acceptance-2026-11-29.json) pins the lock and validation evidence.

### Closed Source manifest digest window

The writable and post-reap frozen Source captures can hash two already-framed
regulars of at least 4 MiB alongside the current file. Prepay each 256 KiB
stack, controls and three temporary FDs from the native bank without eviction.
Join before advancing the walk and recheck the named frame at its original
slot. Both manifests keep complete rooted reads, SHA-256, EOF and discovery
frames. Host/copy captures use the serial walk. Admission or spawn refusal
keeps serial service. [Protected receipt](wp1225-source-digest-window-acceptance-2026-11-29.json).

[Compact Source frames](wp1225-compact-source-frames-2026-11-29.json) keep each
path with its rooted metadata through one sort. The walk projects exact-length
columns under existing admission and builds names directly into CompactString.
Source and Archive certificates share the same nine-field metadata predicate.
Both manifests fully verify rooted frames and file digests.

### Bounded actual XZ decoder allocations

Implementation status: independent design/source/final review ACCEPT;
executed component proof recorded below and in the component receipt.

Outcome: advance the next authentic Rust TarXz archive through decoder admission
without changing API semantics or any limit. This is Slug-native physical
accounting. The preceding body-coverage receipt establishes the current failure;
completed-command Rust, RSS and production gates remain open. Both natural
PathDestination and inactive General RootIo extraction use the same generated
archive branch; the owner applies there uniformly, including unscoped calls.
Actual native accounting follows the existing Linux/x86_64/64-bit bank platform
gate. Other platforms keep their existing xz2 reader and full decoder reservation;
no new platform allocator ABI or unsupported-target capability is claimed.

Use a private Rust Read owner over the already locked lzma-sys0.1.20, adding only
an explicit dependency edge. Pinned xz2::Stream.raw is private and has no allocator
setter: never transmute it or fork a codec. Keep the existing xz2 encoder/test
uses. A prepaid, fallibly allocated context holds the fixed lzma_allocator,
callback state and a 64 KiB compressed-input window at disjoint addresses. The
window is initialized in place and reused across refills. The raw stream stays
separate, with no mutable Rust context borrow spanning lzma_stream_decoder/code/end.
Allocator and opaque addresses stay stable through partial initialization and lzma_end.
The stream is single-threaded; no unsafe Send/Sync or multithreaded decoder.

Keep the full136MiB logical Source decoder allowance and liblzma memory ceiling.
A private acquisition seam used only by this closed owner reserves that logical
allowance but charges the native bank only for actual owner/guard/context/input
storage. Existing reserve_decoder(bytes) retains its full-debit contract and
tests. No public logical-only token or caller-selected accounting mode is added.
Local allowance refusal remains DecoderLimit before counters advance; failures
and last-owner drop preserve the original live/peak allowance counters. A bound
scope lends only its existing command bank. Unscoped or ordinary unbound scopes
keep the same codec/callback cap without inventing a new bank or authority.

Each allocator callback checks multiplication, positive size, header/payload
layout and isize bounds, and the live payload total<=136MiB before allocation.
Use platform C maximum alignment together with the actual Rust header alignment;
checked Layout extension/padding places an inline header before the returned
payload. The header owns the exact Layout, requested payload length and optional
same-bank credit for the entire allocation including header and padding. Prepay
that credit before fallible uninitialized allocation; allocation failure releases
the credit and records Allocation. No post-allocation memusage estimate, registry,
global pool, dictionary guess, flat ceiling debit or cap increase is permitted.
Free(null) is harmless. For a real allocation, recover the header, deallocate the
exact allocation first, then retire its credit and live payload count. All codec
allocations must be freed by lzma_end before context/control/allowance retirement.

Callbacks record a fixed sticky failure without formatting, unwinding, active-Fn
calls, Source state/watch access, async work or DICE computation. Synchronized
local callback state permits safe allocation/free bookkeeping; command-bank
admission uses its existing finite synchronization. No local/Source lock spans
lzma calls. Check the existing Source scope outside C before and after init/code;
publish a callback failure through scope.poison only after C returns. Existing
sticky cancellation/deadline errors remain authoritative. Callback cap refusal
is DecoderLimit; bank/layout/overflow/allocator failure is Allocation. Liblzma
MEM_ERROR without a callback denial remains a codec error, as do its distinct
format/options/data/check/memlimit statuses. Do not infer a Source cause from
strings or copy Zabel's collapsed error mapping. Free remains unconditional after
cancellation. An FFI no-unwind boundary and its cleanup behavior require review.

Preserve xz2's streaming contract: bounded input buffering, RUN until actual
compressed EOF then FINISH, consumed/produced progress and premature EOF/no-progress
rejection. Clear next_in/out and avail fields immediately after every lzma_code
before returning or reborrowing buffers. Finished and empty-output reads remain
well-defined. Keep CONCATENATED alone, all stream checksums/footer/trailing-junk
validation, tar zero-padding drain, decoded/aggregate counters, FD capture,
strip/path policy, cancellation and root publication unchanged.

Implementation scope: Source decoder reservation plus small private codec and
allocator leaves/tests; thin Source reexports and generated-archive constructor
join; Cargo dependency edges. Root owns plan/evidence and integration. No DICE,
semantic identity/history, Source acquisition, gzip, activation or native cap
changes. Zabel xz_decompress.zig/liblzma_bounded.c and bounded_c_allocator are
concept/test references only; no C shim, fixed16-byte alignment, default512MiB
limit, allocator/runtime or copied status mapping is adopted.

Validation: first demonstrate a genuine tiny-dictionary XZ stream with retained
same-bank occupancy where the old136MiB debit refuses, then success under the
same cap with exact cleanup. Pair actual larger-dictionary/bank refusal and local
logical-window refusal; exercise checked overflow/layout/zero sizes, simultaneous
allocation bookkeeping, fallible allocation, partial init, repeated EOF/empty
read, concatenation, late checksum/footer corruption, truncation/trailing junk,
cancel/deadline and complete refunds. Reuse existing generated archive, generic
decoder, shared-command bank and protected native guards; compile direct CLI and
run warm originals. Freeze source/binaries/inputs before an identical original
Rust capture. A deeper prefix is evidence only for that boundary, never completed
Rust/action/RSS/activation proof. Revise this design if pinned allocator contracts,
closed allowance custody or before-allocation admission cannot be met.

The [component receipt](wp1225-xz-allocation-acceptance-2026-11-09.json) records33
focused and216 qualified broader checks, twelve native guards and four warm
commands. Five local scratch-tool diagnostic failures in the initial221 checks
reproduce exactly on both preserved baseline builds; they remain explicit
preexisting gaps, without changed assertions. Same-input Rust now accepts clippy
and cargo (55roots/112records versus110), then reaches WorkDeadline while rustfmt
has decoded7,398,400 bytes. Native peak484,668,126, FD422 and exact cleanup prove
this bounded admission advance, not full archive/command fit, speed or RSS.

### Native canonical body allocation coverage

Implementation status: source review ACCEPT; final evidence review recorded in the component receipt.

Observable outcome: advance the authentic Rust archive through the recorded
snapshot successor refusal, including epoch publication, following operations,
materialization/finalization and final-data/history custody under the unchanged
native bank. This is Slug-native physical admission; all existing exact API,
Bzlmod retention/identity, Source and activation contracts remain authoritative.
The optional-checksum receipt pins the failure:388,958,838 successor bytes were
requested with395,655,166 observed credits, including388,968,290 capture bytes,
under536,870,912. This identifies overlap, not an erroneous accounting proof.

Select native-only leases for actual canonical body allocations. Reuse the
existing Workspace `BudgetedImageBlock<Arc<[u8]>>` lifetime utility: reserve the
full actual body Arc layout before a fresh allocation, then freeze its exact
body owner with positively prepaid shared-control/header storage. Failure drops
the unpublished payload before its reservation. Existing borrowed bodies need
positive admission before native retention unless an exact live same-bank lease
already covers that allocation. No credit split/refund, cap increase, global
registry, semantic cache, body wrapper in Bzlmod/DICE or native authority is added.
Body leases contain immutable data and byte-bank coverage only; no FD, controller,
mount/domain or root/request mutation authority. Native aliases hold leases;
pure DICE aliases remain resource-free under the existing independent logical
retention contract. This does not claim last-arbitrary-DICE-Arc native charging.

One flat root-local native ledger may append accepted canonical body leases,
with scope/reservation/bank association and a prepaid compact allocation index.
An allocation key is actual pointer+length while the held Arc prevents address
reuse; it proves storage membership only. Full request/spec/state equality,
predecessor/current association, source custody, FD/frame/EOF/byte validation and
scope/revocation checks still authenticate every operation. A pointer or digest
match cannot replace any semantic or physical check. An equal foreign allocation
is separately charged until complete comparison/canonical replacement, or the
operation refuses under the real overlap. A foreign bank/scope/reservation
coverage witness fails closed; valid inputs retain full-admission/validation fallback.
No lock spans DICE computation, async work, child execution or filesystem capture.
Use an existing compact bounded map and prepay growth/old-new table overlap before
allocation; validate actual capacity/storage against that bound. Avoid recursive
history chains or copying a body-owner table for every semantic version.

Snapshot fresh-body producers retain temporary leases; unchanged prior bodies
first undergo full bounded actual FD comparison while their old canonical lease
stays live, then reuse that allocation without another payload reservation.
Mismatch still prepays a genuinely new allocation with old history live. Pending
incoming/capture allocations remain in temporary positively credited collections;
only allocations surviving exact canonical completion enter the retained ledger.
Unused/equal-foreign candidates retire promptly with payload-before-credit order.
Every metadata, state/record array, reference table, path, Vec-to-Arc transfer,
canonicalization pool and construction scratch retains positive prior admission.
No blanket subtraction of old/global bank usage is permitted.

Bzlmod supplies additive borrowed/fallible body-allocation visitors and matching
body-covered control forecasts. They exclude only the exact payload terms that
are independently leased; conservative Arc headers/padding remain charged. Existing
full-storage forecasts remain the unmodified foreign/uncovered fallback. Visitors
cover owned File/Template inputs, Read results, initial/predecessor/next/current
historical states and their request/transcript/epoch/realization projections.
Execute stdout/stderr remain fully charged in the existing metadata partition;
no output payload term is discounted. External read-view/source partitions and
NativeReadViewDependencies remain separate. Pure Meta16MiB/history1GiB/Process64MiB,
full-byte canonicalization, Execute counts, Eq/Hash/content encodings and complete
history are unchanged. New forecast/visitor APIs grant no coverage or IO authority.

Core joins this coverage at snapshot completion, epoch reserve/publication,
frontier and incoming/expected request validation, covered Execute/process-view
requests, finalization, materialization and seal. Each new native wrapper prepays
its control forecast before allocation while retaining the exact body leases.
Full history guards keep every historical lease; final DataRoot/reader coverage
is filtered to final-state bodies so deleted/overwritten history need not remain
when only final data survives. Source dependencies retain their original owners.
Cancellation, refusal, queued workers, readers, history and retirement keep their
existing last-native-owner cleanup and payload-before-credit order.

The [component receipt](wp1225-body-coverage-acceptance-2026-11-09.json)
records460 ordinary checks, twelve native guards and four warm commands. Its
scaled original48MiB/64MiB native test is RED→GREEN through four actual operations
and final materialization; peak64,037,235 is admitted credit, not RSS. Native
AA-then-changed-B proves real overlap refusal; deletion/history/final-reader and
interleaved append-only/memo/foreign-witness regressions retain exact cleanup.
The actual Rust capture now records the prior389MB Archive at55roots/110records,
then stops at Source Allocation before decoding the next TarXz archive. Native
peak396,202,045 and exact cleanup establish no completed-command memory ratio.

Next owner: `repository_generated_archive.rs198` prepays136MiB through
`source_service/decoder_reservation.rs32–43` against the same command bank before
creating the XZ stream. Decoder counters advance only after successful admission;
local decoder-limit refusal is a distinct typed error. The prior successful
136MiB decoder has dropped before snapshot; retained canonical archive bodies
now overlap a new allowance. Investigate actual bounded allocator custody rather
than lowering the ceiling or assuming two live decoders. Zabel's bounded liblzma
allocator is concept input for a separately reviewed owner change, not permission
to import its runtime or default cap. Keep Source/native ceilings and full history.

Implementation owners: Bzlmod body visitors/control forecasts in small workspace
leaves with thin method wires in state/operation/sequence and materialization
identity; Core private body_coverage leaf/tests plus narrow resource utility seams;
root integrates snapshot/progress/command/seal/finalization/process-view/read-data
joins. New test leaves reuse existing rooted fixtures and authored tiny archives;
no copied ruleset corpus, caller selector or semantic adapter. The large command
and source files above2,000 lines receive only thin joins, not new algorithms.

Before acceptance, an actual archive body above half a scaled bank but within it
must pass capture/completion/publication, a following unchanged operation, final
materialization/seal and native history/root/reader retention (baseline RED).
Prove full current/history/actual digest identities and exact refunds. A genuine
changed/foreign allocation whose real coexistence exceeds the bank must refuse;
wrong predecessor/bank/scope/reservation, FD drift and cancellation remain closed.
Delete/history/final-data tests distinguish last history release from live final
reader data. Repeated tiny updates retain allocation-index metadata by unique
bodies, without recursive/per-version ownership growth. Pure tests join forecasts
and visitor occurrences, preserving original full forecasts/limits/byte identity.
Root serializes Cargo/native gates and freezes source/input/artifacts for the
original Rust comparison. Passing the old refusal proves only that boundary;
full completed-command latency/RSS<=1.25xBazel and activation remain open until
measured. Replan on an unmodeled ownership/coverage boundary; never raise limits
or drop semantic history to fit the probe. Independent design and final review
precede integration of this coupled ownership revision.

### Current captured Source transport (accepted inactive component)

The [captured-source transport receipt](wp1225-captured-source-transport-acceptance-2026-11-08.json)
records the original-to-Analysis/native join and the discriminators below.

Analysis uses one tracked metadata projection per canonical repository. With the
inactive General policy enabled, it observes the fresh workspace and Source
snapshot epochs even when no Source is selected. It derives the full natural
request through the ordinary observed route/root mapping. An exact captured
state selects its anchored path for filesystem source existence, content and
staging; conflicting, foreign or revoked state refuses. An uncaptured subject
keeps its ordinary producer. A later real repository-context capture invalidates
that earlier empty selection and recomputes the complete action preparation
before effects. No exposed path is rebased. CatalogOnly remains an explicit
byte-owner API; module and .bzl acquisition keep their existing producers.
This is mixed acquisition for already required captures, not automatic capture
of every Analysis input or a fully closed workspace policy.

Native completion extends only the selected data lease with a Snapshot variant;
materialization requests/rows and General exact-body histories are unchanged.
The independent current Source epoch must match all actor Source rows and the
exact workspace/lease/scope/bank. Full request/state comparisons happen outside
actor locks; complete row/count and original-scope checks join the existing
materialization recheck before leases return. Selected Source members require
exact repository, namespace, anchor, containment, regular-file kind and digest.
Any other namespace for a captured repository refuses, including Host and an
older legacy materialization, even on a CAS hit. Local/BCR Source requests also
compare against any current ordinary request for that repository; genuine
absence is allowed, but a changed kind or full request refuses. Workspace and
Builtin captures refuse any same-repository ordinary request. The final joint
lock rechecks both request presence/absence and exact retained request Arcs.
Foreign current requests prepay their complete retained metadata before cloning;
shared requests reuse their Source root guard and retire before that guard.
Opaque Source readers use the existing original-scope framed FD kernel,
shared reader bank and whole blocking-job custody. CAS and durable runfiles
backing still independently verify complete length/SHA/EOF and modes.

Active Source rows and pure epochs retire as before. Already issued data leases
retain their exact Source root and original scope without controller authority;
fresh B cannot remint A. No accepted Source map, body Arc, source cache, resource
cap increase or ambient reopen is added. Source InputImage remains unsupported
before ambient IO and is not used by these action/runfiles consumers.

Proof must discriminate None-to-Some invalidation, full natural conflicts,
forged Host/anchor/digest/scope metadata and source/reader last-drop custody,
plus actual original-to-Analysis-to-NativeLink transport for Workspace, Local,
selected BCR and Builtin captures. First Workspace publication and fresh A/B
for the other producers passed. The shared contained-link projection in
[Stage 7](07-reapi-native-execution.md) resolved the second-publication refusal.
NativeLink completed A/warm-A/B/restored-A with full Workspace capture and fresh
Source instances. The readonly child verified prior runfiles, a produced alias
and an authored sentinel. An A reader survived runtime drop, with exact bank
refund on last release. An authored absolute link refused before transport.

Ordinary selected BCR archive acquisition keeps its existing producer and bytes.
Its successful realizer establishes a resource-free GenerationRoot path policy
in the success and current native row. The path resolver projects that property
fallibly into the exact generation root and observation instance, using the
existing pure MaterializationPathAnchor. This Slug-native
observation-frontier correction retains every root/child fact while excluding
irrelevant ancestors such as the shared temporary directory. It is sound only
for that acquired producer guarantee: archive admission already rejects
absolute/escaping links and admits links only to extracted regular files.
Legacy native leases and images authenticate the exact current success/row
policy and bound, without changing their named legacy IO dispatch. Legacy Git,
local tar and generated file/filesystem producers keep LegacyUnbounded/None
and their existing link semantics; generated repositories retain their
transitive cross-root symlink DAG. General keeps its own physical-root contract.
Neither the policy nor an anchor carries physical IO or lifetime authority.

### Original General output transport (accepted inactive component)

The [transport receipt](wp1225-original-transport-acceptance-2026-11-08.json)
follows authored repository Starlark through ordinary analysis,
anchored digest observation and the existing checked Native completion wrappers
into real NativeLink CAS/action transport and durable runfiles publication.
General output source metadata must come from SourceArtifactInputObservationKey;
a metadata fixture constructor cannot satisfy this gate. The same adopted root
must supply opaque reader bytes even though its virtual display is absent.

A narrowly opt-in `repository-workspace-test-support` Core feature supplies only
fixed finite trusted test configuration on an ordinary Native runtime and rejects
Diagnostic ownership before allocating a bank. It uses the existing shared-bank/
configuration owner and compiled-CLI test selector;
REAPI enables it through its dev dependency. It exposes primitive bank metrics,
never roots, descriptors, scope renewal, native wrapper constructors or injected
semantic results. Default builds keep Disabled and their existing executable
selection. The feature is test harness wiring, not production activation.

Proof covers cold upload, verified CAS bodies, all-hit reuse, changed/restored
Host definitions, actual remote consumer bytes, and digest/mode-verified durable
runfiles after runtime/root retirement. A real CAS failure must suppress new
publication and preserve prior visible outputs; restoring the original inputs
must succeed through the original certificate/retry owners. Existing source
scope/RPC/reader cancellation and full-certificate validation stay mandatory.
The distinct digest-only SourceRoot join has its own evidence above; this
General output proof does not independently authorize it or close production,
full archive, authentic Rust or matched-command memory gates.

## Anchored source IO and native transport

Add immutable selected MaterializationPathAnchor and anchored ResolvedPath key:
stop ancestor recursion at anchor, observe REAL fstat(rootFD), resolve children
and record ordinary symlink route/epochs/cycle checks. Above-anchor/foreign/
revoked/escaped demands refuse; Host resolver unchanged. Internal relative or
absolute-under-same-display links may resolve within instance; no automatic Host
conversion. Common Bzlmod source route supplies anchor; Analysis follows it.

The existing materializer registry holds the exact root Arc plus FULL current
selected request/result/instance association. Accepted rows replace/prune old
rows; issued immutable data leases independently retain their old generation.
Legacy generated symlinks retain only their exact referenced legacy data owners
transitively in an acyclic owner graph, bound from current namespace/path
membership before effects. These pins preserve live selected symlink targets;
they retain neither old requests/history nor unrelated roots. Source readers,
image pins and observation snapshots carry the same owner graph. Legacy links
to physical virtual roots explicitly refuse until supported views exist.
Use checked process-wide non-reusing IDs for materializer sessions, observation
instances and empty workspace leases, with no global root map. Stable display
v1 derives from full workspace/selected-owner/repository/ordinal structural
identity; full-key equality guards candidate collisions in the native selection
domain. Claims survive through the actual shared backing, including cancelled
bootstrap, and weak claim control blocks remain credited until pruning.
Native retirement drops provisional tickets after worker quiescence. Acceptance
and discard release retired owners outside the actor mutex before pruning dead
claim rows. Live readers and actual table capacity keep their exact credits.
Reservation tickets bind the expected RepoSpec independently of spelling.
Only a closed command seal matching the full current native transcript and epoch
can adopt the same actual root; generic metadata-only success refuses General.
Cache source identity once at immutable realization production after admission;
never hash complete retained bodies under the actor mutex.

Snapshot current owners under lock, compare foreign full requests unlocked,
prevalidate/prepay the COMPLETE demand batch before any Host/legacy/physical IO,
then recheck the same relevant request/result/generation/native-owner association
after IO. Token/scope alone cannot authenticate a replaced entry. Lstat/readlink/dir/bytes/digest/image all use checked
FD-relative fstatat/readlinkat/openat O_NOFOLLOW component walks; final resolved
open must not bypass recorded symlink route. Reuse input_image Linux primitives.
Split credited regular-file capture into FD kernel plus Host adapter; materialized
reads never call read_host_file or proc reopen. Initial/preflight/final checks
use SAME rooted registry, demand/result Arc, full epochs and source budgets.
Image variant retains root owner/FD and validates instance/sealed generation,
not an ambient reopened anchor. GeneralSource retains exact FileBytes Arc only.

The inactive rooted observation leaf borrows RootIo plus the already selected
anchor and scope. It validates the complete demand batch before IO: supported
operations, matching nonzero instance, component-contained absolute paths of at
most 4096 bytes, duplicates, at most 131072 demands and at most 4 MiB of retained
path capacity. Scoped credits cover batch construction and hold link/directory
result storage through epoch publication. These are Slug-native operational
bounds, not a change to the Host resolver or a proof of native root selection.
Directory collection counts borrowed names first, then admits allocation and
conversion/sort peaks before retaining them in a second checked pass.

Regular-file capture shares one credited FD read kernel. The Host/Registry
adapter retains its existing pin/reopen/name checks and diagnostics. The rooted
adapter consumes an already-readable descriptor with positional reads from zero;
it checks FD identity and rechecks the rooted name before publishing any result.
The observer debits the unchanged64 SourceAttempts only for FileBytes/FileDigest
content captures, before any IO and including missing/wrong-kind failures. This
reviewed operation classification supersedes the initial charge for every rooted
metadata operation: genuine original action transport otherwise exhausted capture
admission during repeated full-certificate checks. Lstat/ReadLink/DirectoryEntries
retain the existing complete batch/path/result, live-bank, native-FD and original
deadline bounds; no certificate revalidation is skipped or cached. FileBytes
calls the private already-charged entry point and keeps its
existing 1 MiB object cap. Digest streams through RootIo's existing SHA kernel,
with fixed scratch and cumulative byte charges up to the selected RootIo file
bound; it does not allocate a FileBytes object or inherit that object's cap.
Temporary handle/scratch credits do not establish physical FD or kernel-memory
admission. Sealed/exclusive-quiescent ownership, exact root/anchor association,
registry validation and final source/transport integration remain separate gates.

PreparedSourceActionInputs/PreparedActionChainInputs stay resource-free and have
no ambient open/upload method. Explicit physical anchors propagate from Bzlmod
through ResolvedPath, SourceArtifactInput and anchored digest resolution; namespace
or path-prefix guessing never substitutes for an anchor. At native completion,
mint NativeSourceActionInputs/NativeActionChainInputs from immutable metadata and
closed selected-root leases after FULL current request/result and complete source
namespace/anchor/digest membership checks. A source in a selected immutable repo
cannot fall back to Host; local external repositories keep their Host policy.
Readers retain the sealed root/minimal membership rather than terminal history.

The workspace-shared reader work bank admits 16 MiB retained storage and 128 FDs;
its unused backing allowance grants no mount/backing authority. Action/CAS reads
do not debit acquisition SourceAttempts or decoder DecodedBytes and do not inherit
the 1 MiB FileBytes cap. NativeSourceReader exposes Read/Seek without File/AsFd or
raw-FD conversion. Consuming into_async moves a pre-armed reader/buffer/credit
owner into each blocking job, so dropping its adapter or network future cannot
release resources while IO continues. InputImage uses a fixed physical-root
bridge retaining the actual root and credited duplicate descriptor, validates
that descriptor, and bypasses ambient anchor opens. No source receives setup or
mount authority.

SourceActionTransport::stage/ActionChainTransport::start and REAPI from_native
plans own wrappers through CAS hits, upload, execute and final source validation.
Every pending RPC checks the ORIGINAL scope before/after and while pending;
expiration drops the network future without detaching blocking reader ownership.
CAS and durable SourceBacking independently verify exact length/SHA/EOF from
opaque reader bytes. Published runfiles never symlink an inaccessible display
path. On supported Linux the Host/legacy acquisition policy is preserved.
Non-Linux native source reading/upload is explicitly Unsupported; portable pure
metadata/query and zero-source native preparation remain available. This is an
explicit support boundary for the migrated transports, not cross-platform parity.

Cross-repository PROCESS read views use the inactive manifest/admission contract
above: one exclusive-command-owned userns mount domain and separately typed read-only
view tokens minted from actually attached roots before sealing. The complete
declared selected set validates before effects, including full spelling identity/
current generation; overlapping generations and unbridged domains refuse.
Original Loading must supply that complete declaration set before activation.
Source-data leases never gain these capabilities.

## Confinement and implementation split

Before untrusted execute, uniform LinuxReadOnlyHostV1 requires recursive RO/
nosuid/nodev Host mounts/private propagation, private proc/minimal devices and
bounded tmp, isolated PID/net/IPC/UTS, root as only persistent writable storage,
no_new_privs, cap drop and architecture/ABI-checked DEFAULT-DENY seccomp.
Explicitly refuse socket/connect/device ioctl/io_uring/ptrace/process_vm/
pidfd_getfd/keyring/BPF/perf/fanotify/file-handle/mount/setns/unshare escapes;
constrain clone flags, initially refuse clone3/socketpair. Unknown ABI/x32 and
syscalls refuse. Trusted setup consumes root/userns/mount/filter/status/control
FDs; payload inherits ONLY0/1/2. Reuse closefrom/reaper tests, prove detached
writers closing stdio dead before capture. Exact allowlist/setup binding and
actual socket/device/FD/nested-mount evidence must stay paired with the installed
profile. The owned-runner receipt supplies its current discriminators; later
registry/read-view changes require their corresponding boundary tests.

The inactive `repository_process_policy` leaf now emits one static
LinuxReadOnlyHostV1 cBPF artifact for64-bit Linux x86_64, with strict architecture,
x32 and argument-width checks, default EPERM, restricted process/signal/control
operations and clone3 ENOSYS fallback. Thirteen independent literal-UAPI
interpreter/verifier tests cover emitted decisions and control flow. The closed
helper below installs it for every payload, with no caller-selectable profile.
Uniform setsid is admitted; PID1/group signals remain denied and namespace
cleanup is independent of sessions.

### Owned general runner contract

The inactive [owned runner](wp1225-owned-runner-acceptance-2026-11-07.json) uses
the actual Rust CLI image's exact internal helper
entry before ordinary CLI/Tokio/DICE initialization. A private native platform
owner chooses the current trusted Slug image and trusted bwrap installation;
payload argv cannot select either. Alternate compiled CLI/launcher paths are
test-only and require artifact provenance. Pinned Host/image descriptors may
select those setup mounts/images through proc FD paths; this grants no proc
reopen/alias route for workspace roots or source data. Trusted installation
excludes external image writers; descriptor pinning prevents path replacement,
not in-place modification of an otherwise writable image.

One prepaid owning Rust worker thread starts before any native child. It owns
the complete command, root/backing/lease, plan, captures and control credits until
actual cleanup. Async cancellation only sets its cancellation flag; dropping a
caller cannot drop native authority. Thread creation failure precedes launch.
The helper is actual PID1 (`bwrap --as-pid-1`), checks single-thread entry, and
sends its own pidfd over an anonymous Unix seqpacket channel. Parent stores that
exact kernel handle and ACKs HELLO before any root creation/transfer is allowed.
The PID1 witness always originates inside the helper. Selected repository root
authority waits for this ACK. Trusted Host/image/plan/control/status descriptors
and setup-userns authority may already be inherited. Without a close proof,
their credits survive until exact helper death or trusted terminal monitor
status plus owned monitor reap.
Monitor termination alone never proves namespace death.
The validated plan prepays separate helper and monitor FDs for Host bind
mounts. Host symlinks carry bracketed literal targets in the sealed plan. The
capture FD closes after validation, and the helper checks the recreated type
and target bytes. Spawn orders descriptor moves after pending reads of each
target. Cycles rotate through prepaid child stdin, which is set to `/dev/null`
before exec. Parent bind pins retire when spawn returns. Authenticated READY
proves the helper closed its mirror FDs. The monitor credit survives through proven
namespace death and reap. The fixed control credit covers both inherited image
copies.

Archive successor attestation checks the incoming user namespace, the
predecessor's pinned namespace and the shared resource bank before sharing a
pin. The runner closes the incoming duplicate. The last setup lease holding
the shared pin closes its descriptor and releases its FD credit.

After authenticated Done and all three EOFs, a pending proof may open one
pidfd for the runner's still-unreaped launcher within the existing FD credit.
The descriptor wakes the unchanged proof loop and retires on readiness or
before cleanup. Preserve the 10 ms poll cadence when the FD is unavailable.

New general roots occupy component-bounded descendants of the declared virtual
`/__slug_repositories__` prefix, reserved before Starlark sees path text. The
namespace explicitly masks that Host prefix. A fresh bounded tmpfs root mirrors
at most128 pinned Host top-level entries/64KiB names and literal targets, with
actual identity checks before READY. Every Host binding is recursively
RO/nosuid/nodev/private. Fresh private proc is identified by actual mount identity;
bounded escaped mountinfo parsing finds and masks all other Host procfs directory
views, including `/run/host/proc`. Uncovered proc-file binds refuse setup. The
private proc stays RO/nosuid/nodev/noexec. Minimal devices are exactly null, zero,
random and urandom, checked by type/device number; nodev is cleared only there.
Root and reserved scaffold each have1MiB/512 charged-unit quotas, and temporary
storage has16MiB/4096. Device tmpfs has4KiB capacity and exactly four readonly
device mounts; no separate16-inode quota is claimed. A prepaid28MiB+4KiB virtual
allowance covers plan/root/scaffold/tmp/dev plus up to2048 tiny4KiB proc masks. Final scaffold is RO while the selected same-backing root
and temporary mount remain the declared writable storage. No Host mkdir occurs.

A sealed immutable2MiB plan on FD4 contains actual argv, complete effective env,
cwd, setup role, nonce/index and pinned mirror facts. Parent forecasts the plan
from borrowed semantic data before CString allocation, prepays8MiB encoded/
decoded/table overlap plus separate2MiB memfd storage and FD peaks. Control uses
FD3. The parent prepays two independent 1MiB anonymous backing streams. After EOF and
verified reap, retired plan credit covers readback and immutable stream allocation.
Typed fixed frames carry exact ancillary counts and correlation. Initialized Archive setup has no fabricated Execute request/result.
First Execute uses the current quota admission; later Execute consumes the
accepted rolling token. After successor+quota verification/ACK, rooted cwd
creation precedes payload and enters the actual next snapshot.

Trusted setup temporarily retains SYS_ADMIN and SETPCAP, then retires every
bounding/effective/permitted/inheritable/ambient capability and sets no-new-privs
before fork. Hard and soft limits become min(inherited soft and hard,512MiB AS,
64 processes,64 FDs,64MiB file size,8MiB stack,remaining<=27s CPU), with core size0. Shared UID
pressure/E2BIG/EAGAIN are infrastructure refusals; caps never widen automatically.
These per-process/virtual limits and native allowances do not prove aggregate
RSS or equivalent-command fit. The actual native profile gate proves fork
exhaustion below64 children after capability retirement, without a root exemption.

Payload alone installs LinuxReadOnlyHostV1. A trusted CLOEXEC exec-error pipe
closes atomically before successful payload code, leaving only0/1/2; it separates
failed exec from a real exit127. PID1 remains nondumpable, closes capture writers,
and installs a distinct minimal cleanup policy. It retains main raw status,
kills every remaining namespace member, and waits with __WALL to ECHILD before
DONE. An optional SIGCHLD descriptor reuses the retired exec-error writer slot
to wake the reaper. The 10 ms deadline poll remains available. Parent also
requires PID1 death, owned monitor reap and stream EOF.
Fatal/cancel paths signal the pinned PID1 and await actual namespace teardown;
no cleanup deadline permits refund of a possibly live root. Caller cancellation
or the original scope/30s deadline returns an error while the already-owned worker
retains every field through cleanup or exceptional quarantine. No new cleanup
thread or runtime is created. The opaque reaped
capture binds the full executed request and original physical root. Completion
then verifies/captures the actual tree, accepts the immutable record and next
mount token, and republishes the original command epoch. Deterministic mutations
advance a Process token only through their actual accepted native progress.
Registry/cross-repository read views now have inactive proof above. Original
Loading integration and production activation remain later gates.

| Owner | Files under app/ (new leaves explicitly named) |
| --- | --- |
| Bzlmod protocol | `slug_bzlmod_v2/src/repository_{execute,filesystem}.rs`; new `repository_workspace.rs`; exports. |
| Loading API/events | `slug_loading_v2/src/repository_rule_context.rs`, its `{filesystem,deletion,archive}.rs`; `module_extension_repository_file_effect.rs`. |
| Anchor/shared route | `slug_workspace_v2/src/path_resolution.rs`; Bzlmod `source_preparation/repository_source_observation.rs`; root integrates `source_preparation.rs`. |
| Core physical/snapshot | `slug_core_v2/src/runtime/repository_filesystem_progress.rs`; new `repository_{physical_root,workspace_snapshot,process_policy}.rs`; `repository_generated_archive.rs`, `repository_delete.rs`, `repository_filesystem_manifest.rs` and rooted generated-file application in `repository_io.rs`. |
| Core rooted observers | `runtime/path_observation.rs`, its `{file_digest,scoped_directory}.rs`; `source_service/regular_file.rs`; `input_image.rs`, `input_image/linux/fs.rs`. |
| Native reader/REAPI | Core `repository_io/source_generations.rs`, `{source,action_chain}_{staging,execution}.rs`, `runfiles_manifest.rs`, `action_chain_staging/runfiles.rs`; new `native_source_access.rs`; REAPI `{source_staging,action_chain}.rs`. |
| Root integration | Core `runtime/{repository_io,dice,mod}.rs`, Bzlmod `source_preparation.rs`, exports/acceptance/current epoch; atomic activation and scheduling. |

Pinned API/source anchors are retained in the linked source contract. Reviewed protocol,
anchored resolver and rooted observer candidates can be authored inactive before
complete syscall proof once root accepts design; no unconfined execution follows.
The [native source registry receipt](wp1225-native-source-registry-acceptance-2026-11-08.json)
records accepted closed adoption, selected leases, actual A/B anchored digest/
reader/image seams and protected Host/legacy NativeLink transport. Physical
SourceArtifact metadata in the native fixture still uses a resource-free test
constructor after actual DICE anchor/digest production; it grants no root or
transport authority and does not prove original Loading activation.
Original General outputs now have the inactive original-to-analysis, real
NativeLink CAS/runfiles and corruption/restoration proof linked above. The
separate digest-only SourceRoot snapshot now has its own bounded ordinary
Analysis/native proof above. Remaining activation gates include derived Source
paths, repeated Workspace publication, full Archive envelope/inode workload,
all demanded freshness/event surfaces beyond the admitted slices, authentic
public Rust and equivalent-command memory. The bounded unrelated-original and
compiler/Homebrew proofs do not establish the complete activation envelope.
Independent final review and owner/direct-dependent checks apply to each accepted
implementation chunk.
Root alone schedules Cargo/native proof, atomic integration, fresh CLI/cquery
and equivalent whole-command memory checks; internal probes close none of those.
