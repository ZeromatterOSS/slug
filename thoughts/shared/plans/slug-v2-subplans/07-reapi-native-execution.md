# Stage 7: REAPI-Native Execution

## Goal

Make REAPI the primary and routine execution boundary for Slug V2.

## Scope

- REAPI `Command`, input tree, CAS upload, `Action`, AC lookup/update,
  `Execute`, output materialization, and evidence logging.
- BuildBuddy for hosted developer checks, managed NativeLink for local
  bootstrap and regression runs, and actiond for local VM conformance.
- isolate any direct-local debugging from the ordinary Build route. Require
  zero direct-local actions for [bootstrap execution and replay](bootstrap-readiness.md#delivery-order).
- remote cache identity as `ActionDigest -> ActionResult`.
- no Slug-local sandbox implementation until the post-aquery execution/cache
  gate is stable.

## Native build-info Source ownership

BuildInfo is a native action with retained original Starlark evaluation. Its pure
DICE input view owns tracked immutable Source content and workspace-status bytes;
the active attempt owns evaluation and physical publication validation. It does
not enter REAPI transport. General Source bytes share builtin catalog or actual
filesystem observations, preserving path/content dependencies and release.
Derived templates await genuine producer-output/receipt/frontier integration;
remote BuildInfo execution remains unsupported. This native capability does not
extend the earlier real NativeLink proof or admit Rust action execution.

## Current priority and handoff

Canonical Live Status and [current-packet.md](./current-packet.md) own scheduling.
Bounded FileWrite M5/M6 are accepted; their NativeLink proofs remain regressions.
WP-7-13 routes that admitted FileWrite transport through the graph-independent
`slug_reapi_cache_v2` leaf. Stage 7 still owns the Action projection, Execute,
result-shape validation and output publication; the leaf owns protocol,
CAS/AC and verified bounded transfers. This does not admit a new action family.
Its direct NativeLink regression passed cold FileWrite execution, same-action
AC hit with no upload, and a forced three-byte ByteStream CAS round trip in
0.29 seconds of test execution. The older `reapi-action-cache-hit` fixture
uses typed Spawn and remains outside this FileWrite-only packet.
Broader Stage 7 work enters M7A only when the
[bootstrap readiness matrix](./bootstrap-readiness.md) identifies a required
family/input-tree/execution capability. Each family first passes its Stage 6/8
semantic and aquery gates; completing every formatter or backend is not a
prerequisite. Remaining breadth stays in M7B or a later product packet.

CppCompile has pure BuildAPI argv/environment (WP770) and supplied-dotd
reconciliation (WP771), not execution admission. The latter preserves mandatory,
spawn and cache-only input roles and final inclusion validation, but its source
resolver is an explicit caller capability, not a filesystem fallback. A future
Core consumer must acquire verified dotd bytes even on remote-cache hits, resolve
source/generated identities through their semantic owners, own discovered-input
replay and invalidation under DICE, and revalidate complete frontiers before
publication. WP772 provides pure pre-execution include-path validation and input
preparation; execution must consume it, not bypass it via raw input_sets. Do not
treat fixed-input Spawn transport or attempt-local results as discovery state.

The CLI rules_rust Rustc and cargo build-script `Args.use_param_file` calls
produce virtual Spawn inputs during execution expansion. Pinned Bazel 9.2
`CommandLines.expand` and `SpawnAction.getSpawn` own replacement argv, paths
and virtual bytes; `ActionGraphDump`'s optional `paramFiles` field covers
artifact-backed `ParameterFileWriteAction`s only. M7A packets WP-7-20/21/22
admit pinned regular-crate-root, four regular-File dirname and the two
nonempty crate-provider `map_each` sites through authentic configured Spawn
proofs. WP-7-23 adds forced virtual parameter-file expansion and atomic
`ReapiInputTree::with_spawn_param_files` composition: preserve base entries and
inline blobs, reject equal paths even with equal digests and both file/directory
prefix conflicts, then publish exact CAS bytes and deterministic Merkle topology.
The authentic Rustc proof asserts replacement argv and multiline bytes.
WP-7-25 adds native-library search and default direct/indirect link recipes,
including their forced parameter bytes through the real Linux argument builder.
WP753 adds the pinned Cargo runfiles mapping closure with structural captures and forced
parameter bytes; it does not activate the full Cargo action/toolchain path.
The configured REAPI routes now use Bazel 9.2's ordered conditional spill rule
with the retained owner's `min_param_file_size`. The public flag is deferred.
Other callback families, full native Cc and resolved Spawn execution staging
remain open. The bounded FileWrite executor and `ValidatedActionClosure` gates
still apply.

Ordinary source/tool inputs have a fixed-memory content observation prerequisite
in WP-7-27: Core streams SHA-256 with a 64 KiB buffer, retaining only a 40-byte
digest/size fact. Workspace's PathFileDigestObservationKey owns the resolved
path frontier plus digest; PathFileDigestKey projects content equality. Need is
transient, size disagreement/read failures are explicit, and request validation
compares content observations. This is not an upload capability: consumers must
validate the complete frontier and transfers must verify bytes against the digest.
WP-7-28 adds configured source-file routing through existing materialized
repository owners and repository-aware execution/short paths; digest-to-artifact
staging, generated/tree inputs, transfer and resolved Spawn activation remain
required. Pinned Bazel input FileNodes use executable=true;
host permissions are not a substitute for that wire policy.

WP-7-29 adds the cache leaf's `upload_reader_verified` for ordinary file content:
bounded AsyncRead chunks, local EOF/size/SHA-256 verification before finish_write,
and exact remote committed-size checking. Producer and RPC cancellation are
coupled without a spawned reader; early remote responses fail closed. Core still
owns observed source opening, request-certificate validation and selecting missing
CAS content. This transfer API alone does not authorize Spawn execution.

Core's WP-7-30 `SourceArtifactInputObservationKey` binds a retained Source artifact
to namespace, requested/physical paths and FileContentDigest through the shared
analysis resolver and Workspace digest observation owner. It preserves the full
route/path/digest frontier for final request validation, rejects Derived artifacts,
and never retains source bytes. Digest/path restoration is distinct from full
observed equality. The key is a staging fact; closure admission, opening a source,
verified transfer, generated/tree inputs and Spawn execution remain consumers to
implement. Built-in catalog sources still need their immutable-source adapter.

WP-7-31 adds opt-in source-only Spawn staging selected by configured owner/action
from the validated requested closure. Its Core root consumes the full observed
build epoch, including singleton rule staging through the existing observed
branch owner, and every selected source fact. It rejects derived/tree artifacts,
runfiles support and undeclared executables. The opaque prepared set lowers to
source FileNodes (executable=true) plus forced virtual parameter files, then
FindMissingBlobs and bounded verified uploads. CAS hits skip source opening;
a fresh request still observes source deletion. A source handle is opened and
checked by Core, never by the graph-independent cache library. Staging issues no
Action/AC/Execute and cannot publish build success; later execution must validate
the complete frontier again after transfer.

WP-7-32 routes the local oracle's public CAS/ByteStream writes through NativeLink
VerifyStore with hash and size verification, referencing a shared CAS_RAW
FastSlowStore. The local worker requires that raw interface; AC keys remain action
digests and are not content-verified. This validates new client-facing content,
not existing storage or the worker's own writes. Public wire negatives require
wrong-hash/size rejection, absence after cleanup and verified valid recovery;
the existing cold FileWrite/AC-hit proof protects worker/public-store sharing.

NativeLink can advertise in-flight writes and retain disconnected streams for
resumption. A VerifyStore does not change that presence behavior. Execution
admission must establish completed verified staging and revalidate the full
source/build frontier; FindMissingBlobs alone proves neither. These are still
open gates before typed Spawn execution. The local test harness uses fresh
storage, one-second disconnected-stream retention and a two-second bounded
cleanup check; no persistent-store repair is claimed.

WP-7-33 adds `SourceSpawnReapiPlan` as an operation-owned projection of that same
prepared closure action. Core lends its retained ConfiguredAction/context; REAPI
uses one forced parameter expansion for both replacement argv and virtual bytes,
fixed environment, sorted regular outputs and the source Merkle root. It rejects
inherited environment, nonempty execution requirements, legacy wrapper properties,
non-file outputs and input/output equality or prefix collisions. Raw typed action
execution remains rejected. No new DICE state or execution authority is created.

Selected raw and effective platform facts remain distinct. With a nonempty
effective map, remote defaults merge only when the raw platform map is empty;
effective properties win. An empty effective map falls back to the raw map, then
defaults if both are empty, following pinned Bazel PlatformUtils. The existing
Slug-native wire profile (both output field sets, present empty platform and empty
salt) remains separate from exact SHA-256 of Slug's protocol bytes; no Bazel Action
digest parity is claimed. Timeout/cache policy requires separate admission.
Execution still needs representative selection, completed verified staging and
renewed full-frontier validation before any successful publication.

WP-7-34 adds an opt-in native operation for one closure-selected source-only Spawn.
A trusted generic transport stages immutable prepared inputs outside DICE; Core
checks the exact execution representative and reobserves the complete certificate
under its existing revision owner before Execute. The owner lock is released before
transport. The original native finalization revalidates after Execute; changed
inputs discard operation-owned results and use the bounded retry. Errors and unwind
restore prior accepted state. A single AcceptedCommand owns result and selected
events. No local output is written and no CLI/daemon build is activated.

The request-local REAPI adapter uploads sources, virtual files, directories, Command
and Action and verifies every required CAS digest through bounded reads, including
hits, before AC/Execute. Presence alone never certifies input contents;
incomplete or corrupt data cannot produce a verified staged capability.
It shares the existing regular-output shape and digest checks. Unsupported headers,
explicit retries/timeouts and a different cache endpoint fail closed. That source-only API retains scalar output bytes in memory. The selected-chain
operation below adds generated input binding without retaining output bytes;
general scheduling remains open; selected-output publication is described below.

Registered original resource callbacks remain metadata on source and generated-
input chains. AC lookup, uploads, Execute and output validation never evaluate
them. Real would-error callback controls and exact zero counters cover cold/hit/
change and incomplete/corrupt CAS failures. Local resource scheduling and
fallback execution remain unsupported; ordinary policy refusals are unchanged.

WP-7-35 admits declared regular-file output trees on that same native source Spawn
operation. Commands sort file/directory lists and their combined output_paths;
results must match exact declared paths and kinds. Verified Tree downloads require
a root, canonical sorted/unique components, resolved child digests and any supplied
root digest. Symlinks, node properties, unmodeled protobuf fields and unrelated
children fail closed. Repeated subtrees and NativeLink's identical root copy
deduplicate while preserving nested/empty directory occurrences.

Per action, wire Tree bytes and expanded path bytes each cap at 16 MiB; expanded
entries and predecode Directory/node/digest records each cap at 100,000; depth caps
at 256. Charges precede download, prost allocation or path expansion as applicable.
Bounded metadata retains Tree/root digests and regular files' paths/digests/raw
executable bits. Tree file contents are verified through discard sinks and remain
in CAS; buffers and manifests are request-owned and never DICE values. Files-only
local inventory cannot prove a tree cache hit. The detached materializer rejects
directory-bearing results before writes. The selected-chain operations below own
generated/tree input binding and validated local publication.

WP-7-36 adds a borrowed BuildCommandEvaluation action_prerequisites projection over
the validated closure. It resolves declared generated File/Directory inputs by full
artifact owner/path/kind before following admitted scalar FileWrite sharing. An
iterative traversal emits each reachable FileWrite/typed Spawn once, before its
consumers, with input-to-producer indices; source leaves remain unobserved. Missing,
ambiguous, cyclic and unsupported prerequisites reject the entire plan. Scratch
maps and artifact leaves are projection-owned, configured actions stay borrowed,
and all semantic inputs remain in the existing DICE-owned closure. A held plan
conveys no execution authority, and source staging still rejects every Derived
input before observing bytes.

WP-7-37 adds a selected-chain native operation over that plan. Its DICE preparation
observes all reachable sources and retains the complete build/source certificate.
Each attempt creates a fresh transport session, stages prerequisites in order,
prechecks the entire frontier before every Execute, and reuses native final
validation/retry. Remote state/results remain attempt-owned. The REAPI session
preflights every action before connecting, binds each generated input by its exact
planned producer/output kind, and retains only verified output metadata. Missing
generated CAS content fails before consumer Execute even if a source or virtual
file has the same digest; no producer rerun or local-output fallback is admitted.
After input uploads, verified CAS readback requires no live native source
reader or open in progress. The gate closes reader admission for readback.
An async reader retains its permit through queued or running blocking work
and releases it after its descriptor and chunk credits retire.
The explicit Action Cache lookup follows full source certification. The
lookup owns the exact bound identity and input descriptions for the current
step. A hit verifies the declared result and its output CAS bytes. A miss
stages missing inputs and verifies the complete input set after draining
native readers on the original deadline. Core checks the source certificate
again before Execute. A typed missing output blob, including a Tree descendant,
uses the same miss path and sets `ExecuteRequest.skip_cache_lookup`. Digest
mismatches fail verification. A recovered result counts as a miss.
Final source certification gates publication. The shared Linux
connector requests a prompt ACK when it must wait after receiving data. Tonic
continues to own the connection, TLS and HTTP/2. See the
[connector receipt](wp1225-reapi-ack-connector-acceptance-2026-11-29.json).

The chain rebuilds input Directory messages from verified producer file children,
marks source/generated/forced-param files executable, preserves empty declared tree
roots, omits nested empty producer directories, and supplies empty declared output
directory roots. These policies follow pinned MerkleTreeComputer source; the
existing Command/Action wire profile and configured identities remain Slug-native.
Producer manifests retain their original modes and empty directories. Shared
source-only lowering and FileWrite semantics are unchanged.

WP-7-38 adds opt-in publication of only the selected action's File/Directory
outputs. WP766 makes the derived artifact root mandatory and validates its full
configuration against the action owner before transport. Wire paths are full
exec paths; Core opens that configured root and stages root-relative coordinates;
REAPI reconciles its session's exact result schema and streams verified CAS bytes
into Core-owned hidden siblings of each destination. Intermediate results stay
CAS-only. Directory reconstruction preserves all verified manifest empty directories;
file/tree modes are 0555 regardless of producer executable bits. These content/mode
rules follow pinned Bazel 9.2; configured paths, preserved empty directories and
per-artifact atomic replacement are Slug-native.

No-follow descriptor traversal confines roots, configuration markers, package
parents, artifact leaves and cleanup. Hidden entries must be direct destination
siblings: Linux cross-parent directory rename needs write permission on the moved
directory, whereas same-parent rename preserves sealed 0555 roots and old modes.
All transfers, modes and destination preflight finish before publication. Under the
existing request-revision owner, Core validates the complete source/build frontier,
commits the selected DICE revision, then replaces each artifact with renameat2.
Existing artifacts use exchange; absent artifacts use no-replace. Tree replacement
removes stale children while preserving unrelated siblings. Empty selected output
sets are valid. Configuration identity remains structural and collision-checked.

Source/version retries discard private transfers and start a fresh session. Transfer,
sealing and preflight failures leave old artifacts intact. A final rename failure
may leave earlier artifacts replaced; later native bookkeeping may also fail after
publication. Both return no AcceptedCommand or success events and retain the
possible-output-change diagnostic, even when abort restoration itself fails.
Retired entries remain at hidden names until attempt cleanup outside the revision
lock; cleanup follows saved retired identities, never the new published handles.

The current publisher requires Linux GNU and one coordinated publisher per workspace.
Concurrent external/legacy namespace mutation, crash recovery, symlink artifacts,
writable-output policy and whole-generation watch publication remain unsupported.
Requested Build scheduling and CLI/daemon activation use the bounded forest below;
broader action-family admission remains open.

Core's `BuildCommandEvaluation::requested_artifacts()` is the ordinary requested
output metadata boundary. It selects sorted hidden, validation, default and temporary
groups; default is the stable union of DefaultInfo.files and OutputGroupInfo.default.
The borrowed command view preserves each requested identity/actual identity and group
membership, with one structurally deduplicated artifact table. It does not filter
unsupported output kinds, resolve producers, read bytes, or authorize execution.
Loading-only/wildcard results fail selection explicitly; analyzed empty and source-only
selections remain distinct valid metadata. Source/generated/alias roots use authoritative
Analysis providers, and source aliases retain tracked content for native final validation.
Certified direct-source, source-alias and regular external-source metadata use the selected dependency frontier;
reported observations still match exact selected demand/value/Arc identities.

Core's `requested_action_prerequisites()` consumes that complete selection through
one shared producer index and iterative traversal over the validated closure. The
borrowed forest retains the selection and an aligned selected-artifact-to-producer
index: sources have no producer, while every derived artifact requires its exact
declared owner/configuration/output kind before admitted scalar FileWrite sharing.
Actions appear once, prerequisite-first; selected cooutputs share a producer without
losing artifact membership. Empty and source-only requests retain their identities.
Missing producers, cycles and unsupported selected/reachable kinds or families reject
the entire forest. Unselected actions remain absent, while closure-wide output-conflict
validation remains authoritative. The single-action plan uses the same engine and
preserves its selected-action-last contract. Neither view grants execution authority.

Requested forests now use the same DICE staging owner and native execution driver as
selected action chains. An explicit Selected/Requested field participates in staging
key and value identity. Prepared plans remain borrowed scratch. Requested staging unions
selected source artifacts with reachable action inputs, so even a source appearing only
in an output group belongs to the complete source certificate. Empty target lists use
the existing observed anchor through private staging dispatch; ordinary wildcard
admission is unchanged.

One fresh transport session executes each nonempty forest attempt in prerequisite order.
The complete frontier is checked before every Execute and again at native finalization;
final source changes discard provisional results and retry the whole forest. Failures
and unwind restore prior accepted state. Zero-action requests still receive native final
validation and invoke no transport callback. Requested results retain their selection and
producer bindings; transport output is absent only for zero steps. REAPI keeps its existing
whole-plan preflight, exact generated input binding and verified result/CAS handling;
requested results have no singular selected action. Portable tests exercise actual
preflight/binding/result projection; unchanged chain wire/CAS evidence is reused, not a
new multi-root backend smoke claim.

REAPI can complete artifact aliases and runfiles metadata provisionally in staging.
Generated aliases still verify CAS in that phase. Every remote-bound step, including
Action Cache lookup, requires the full pre-execution certificate. Final source
certification gates publication for every chain, including a wholly local chain.

Requested preparation also retains source-certified failed build evaluations. Its
read-only evaluation() view returns the original typed error; plan() reports failure
without attempting execution. Completed typed errors retain their readable DICE
closure but never compare equal for cutoff; dependency transience still propagates. Native
acceptance preserves the full error frontier and selected diagnostic events, including
analysis-error transient demand/unavailable-root handling. DICE root completion attests
current value transience with the original node/version/request ordinal. For analysis
errors only, event selection may omit an attested transient root after the persistent
closure rejects that root as Dirty at the same version; engine/liveness checks run first
and dirty descendants or stale completions cannot authorize omission. This also permits
ordinary native builds to recover and fail again in one retained runtime.
Both requested execution
operations return an accepted Result: build errors invoke no transport or publication,
while outer observation, plan/source-input and transport errors remain operation failures.
Both Build adapters consume this terminal boundary before formatting command output.

Execute-mode Build in CLI and daemon now invokes one requested native execution and
publication operation before ordinary build acceptance. The CLI all-action helper is
removed; the server legacy executor and its Alias/GeneratedFile admission guard remain
Run-only. Disabled/CacheOnly and closure inspection APIs retain their existing meaning.
WP744 extends the existing output
transport callback to one complete batch of selected producer subsets. Core groups
selected Derived artifacts by exact producer, deduplicates equivalent shared FileWrite
destinations, and retains producer ordinals in accepted publication metadata. Sources
stay in the validation frontier and are not copied. Configuration collision ownership
and confined staging remain unchanged; private sibling names exclude every selected
path component across the batch.

REAPI reconciles full producer declarations/results before selecting bytes for transfer;
unselected cooutputs remain covered by execution-time schema and CAS verification.
Every selected group is transferred and sealed before native finalization. Core then
preflights every destination before the first rename, retaining all stages until after
the revision owner is released. The existing per-artifact partial-publication and abort
error guarantees apply across groups. Zero-action requested publication invokes no
transport or staging and returns empty published metadata.

WP746 connects both product Build adapters to this operation. A pure shared projection
counts all accepted prerequisite results but reports materialized digests only from
accepted selected producer subsets. Source-only and authored analyzed-empty builds need
no backend connection; loading-only native filegroups remain unsupported. IPC preserves
all immutable remote options, rejects malformed target lists and obsolete unknown fields,
and redacts header values. Existing transport policy rejects unsupported headers, timeouts,
retries and distinct CAS endpoints before execution; bare value-taking flags cannot vanish.
Runfiles families, symlink publication and production Rustc execution remain open.

`RunfilesSupport::layout()` supplies the pure runfiles metadata prerequisite. Its sorted
logical entries preserve exact artifact targets or empty files, pinned overwrite/ancestor
filter ordering and structured conflict diagnostics. A separate constituent view retains
raw targets even when hidden/overridden, plus physical support manifests, excluding the
virtual tree itself. The automatic MANIFEST link targets input_manifest and is distinct
from authored logical MANIFEST entries. Projection leaves are call-scoped clones over the
unchanged shared depset graphs; no new DICE state or effects are introduced.

`PreparedRunfilesManifests` joins one retained configured support owner with native source
observations. The preparation key retains the complete build/source frontier and certificate,
including overridden source constituents. Source targets use observed requested paths;
generated targets require exact owner/output declarations and structural configured roots.
Source and repository mapping bytes are pure call-scoped projections. Source manifests
preserve conditional escaping, empty trailing spaces and UTF-8 bytes/order (Bazel internal
strings carry bytes); repository mappings use raw runfiles presence and retained compact
mapping groups. Preparation is opt-in metadata, with selected-preparation outer errors.
It observes no generated output and publishes nothing. WP749 separates semantic DICE inputs
from the public command-owned prepared result. Native completion checks the exact selected
repository requests/results against the active materializer and retains native generation
owners for Materialization sources; virtual/unowned generations remain rejected. Requested
paths must lie under their owned roots, while observed symlink targets retain existing
external-target semantics. Held prepared results keep their roots alive after runtime drop;
final lease release permits normal TempDir cleanup. Leases grant temporary path lifetime,
not historical-read authority or durable runfiles backing. Generated unresolved symlinks
remain deferred.

Ordinary requested Build now admits the four retained support families within the existing
prerequisite forest. Core certifies every raw source constituent and validates exact support
owner/artifact pairing and physical topology before effects. Source-manifest Warn diagnostics
belong to the staging key's DICE evaluation EventBatch, preserving native warm suppression
and restoration. REAPI keeps typed outcomes at every plan ordinal: actual remote results,
local manifest bytes/digests, physical symlink-tree completion and virtual RunfilesTree
completion. Local metadata never fabricates Execute, ActionResult, Directory or AC evidence.
Ordinary non-runfiles steps reuse the existing borrowed plan without repeated planning.

Publication expands trees (including explicitly requested MANIFEST roots) into all raw
backing producers and support manifests, even when absent from DefaultInfo. The public
MANIFEST and tree share one directory replacement and preserve separate producer metadata.
Core creates only typed layout links/empty entries through confined no-follow descriptors;
late leaf/descendant conflicts are unsupported before execution. Physical MANIFEST replaces
an authored MANIFEST leaf while the source-manifest bytes preserve that authored mapping.
New tree directories use 0755 and empty files 0444 as explicit Slug-native mode normalization.
Arbitrary backend symlink output admission remains unchanged.

Materialization-source targets project to the reserved
bazel-out/.slug-runfiles-sources/v1/<sha256>-<size>-<mode> store. Exact selected native leases
protect copying; digest/length verification and observed execute bits determine sealed
read-only backing. The store is output ownership, never graph identity or source freshness
backup. Installed files survive runtime/result/process exit, remain until explicit output
cleanup, and may leave harmless orphan entries after partial publication. No automatic GC
or extra power-loss guarantee is claimed. Host sources retain observed requested paths.
The complete batch is staged/sealed and preflighted before installing backing then trees
under final native source validation; established partial-publication errors remain explicit.

For repeated Workspace capture, select one local publication projection for
typed runfiles and artifact aliases. When a verified target lies within the
Workspace, derive a contained relative literal from the final link parent.
Use the verified absolute target if projection exceeds Linux's path limit.
Validate and seal that literal through confined output staging. Its `readlink`
spelling is Slug-native. The manifest owner emits absolute paths, and REAPI
derives identity from the logical layout and input digests. External Host
targets use absolute spelling and fall outside Workspace capture. Source
capture applies its normal relative-link verifier. Publication uses existing
source/digest and exact producer authority.

WP750 evidence covers exact pairing, overlay/conflict handling, missing/corrupt backing,
mode preservation, confined cleanup, typed mixed-result provenance, warning restoration,
public binary A/warm-A/B/restored-A plus runtime shutdown, MANIFEST-only selection, and an
actual CLI process-exit binary smoke. Full production closure execution remains unproved.
FilesToRun consumers use the same prerequisite forest: executable/input/tool providers must
match their exact retained tree producer, and malformed support fails before traversal.
Generated Directory artifacts are admitted through the existing runfiles importer; nested
RunfilesTree remains rejected. REAPI projects logical entries beneath the declared tree path
using certified source files and verified same-session generated File/Directory results.
Directory children retain regular-file executable projection and empty roots; nested empty
producer directories are omitted. Authored MANIFEST and _repo_mapping follow the logical map;
the automatic physical MANIFEST and host absolute symlink paths never enter remote inputs.
Empty entries retain local empty bytes without weakening generated CAS provenance. Whole-tree
namespaces and known logical conflicts reject before connection. Tool-only intermediates and
source backing need no local publication. Bindings are request/session scratch, not DICE state.

WP751 real-backend proofs cover executable-attribute and explicit FilesToRun tools, shared
backing, Host/materialized sources, cold/warm/A/B/A cache identity, execution-only completion,
no tool publication and generated CAS eviction/corruption despite equal source bytes. WP750
binary publication/lifetime controls remain valid. Source directories, nested runfiles trees,
unresolved Symlink outputs, Run activation, exact support ActionKeys and Windows remain deferred. Legacy single-selected-action APIs
continue to reject directly selecting support families; ordinary requested Build owns their
coupled publication.

WP752 admits regular-File artifact-target Symlink/ExecutableSymlink actions on Linux GNU.
Each alias retains its exact prerequisite and forwards its digest, effective execute status
and terminal source/CAS/local-byte provenance without a fabricated remote action. Source
owner-execute permission comes from certified observations; remote-only generated files
count executable. Generated CAS content must verify before alias completion, including
nested aliases and equal-source/local-byte collisions. Consumers project resolved aliases
as regular executable FileNodes, including through FilesToRun.

Requested publication follows the transitive alias and runfiles backing closure. Host links
preserve observed requested paths; materialized sources use persistent verified backing.
Core owns confined physical links and safe regular-file/alias replacement. Ordinary groups
retain their selected order, followed by aliases in prerequisite order and coupled trees.
Reachable public MANIFEST producers schedule deferred tree completion roots without adding
dependency cycles. Legacy selected aliases reject a topology needing later completion;
legacy ordinary Spawn MANIFEST consumption is preserved. Publication remains per-artifact,
with explicit partial failure rather than batch atomicity. AbsolutePath, exec-root source
policy, Directory targets, unresolved Symlink outputs and SolibSymlink remain deferred.
The focused proofs cover source chmod/content restoration, generated modefalse, missing or
corrupt CAS, physical replacement, cleanup confinement and post-CLI-exit MANIFEST backing.

[WP913 Symlink query](wp913-symlink-aquery-2026-10-06.json) adds metadata text for
regular Artifact-target ordinary/executable and absolute-target SymlinkAction over
validated owners, without changing any alias execution guard. Absolute metadata
query does not admit physical absolute-link creation. [WP914 ordinary Artifact equivalence](wp914-symlink-equivalence-2026-10-06.json)
shares admitted full structural targets/outputs independently of progress and owner
platform facts. It retains semantic/query records and maps duplicate exact declared
producer lookups to one planned representative, including same-owner coordinates.
Absolute/custom-policy/nonregular/constant metadata sharing stays unsupported.
The six saved query pairs still lack authentic typed-producer activation evidence;
this metadata/planner admission does not prove their production-root execution.

[WP915 support query](wp915-runfiles-aquery-2026-10-06.json) adds class-specific text
from the existing immutable four support specs through borrowed checked views.
Its complete physical-role owner/root/kind guards, raw-artifact input projection,
fixed SymlinkTree env/owner properties and special RunfilesTree header are metadata
only. No layout/materialization/source observation or execution plan is rebuilt.
Existing prerequisite, support sharing refusal and publication gates remain.

Consume the retained Stage 6 action and owner context used by aquery. The
accepted requested-root output-conflict R2 implementation supplies
`ValidatedActionClosure` at the handoff; consume it without reconstructing or
bypassing validation from an individually valid action or cached child.

Before activating a broader family, prove A and B may each succeed but their
conflicting combined root set publishes no successful closure, Execute request,
or materialized result, including when both children are already warm in DICE.
Use Stage 6's configured-action closure integrity contract for ownership and
sharing equivalence; Stage 7 owns projection and execution, not a second
output-conflict checker. Keep one semantic action source and independently
verified query and REAPI projections.

### Reusable cache core and bootstrap scope

[Stage 11](./11-bazel-compatible-cache-library.md) owns the reusable cache
library contract. Establish its boundary while implementing the demanded M7A
transfers and cache operations: protocol types, digest verification, CAS and AC
clients have no dependency on Slug analysis, DICE, CLI or daemon types. Stage 7
retains Slug action lowering, execution scheduling, source-certificate checks
and requested-output publication. The same core serves bootstrap and external
consumers; Slug callers supply resolved, validated semantic inputs.

Use the existing `slug_reapi_v2` code as extraction input. M7A proves the
dependency boundary and the cache operations used by the bootstrap closure.
Generate protocol bindings from pinned upstream sources, and implement bounded
batching/ByteStream transfers when required by toolchain and compiler artifacts.
Transport buffers are bounded; artifact size must not dictate retained graph
memory. Full external cache-only write coverage, direct Bazel disk-cache
interoperability, packaging and bindings belong to Stage 11 release gates after
M8. Backend isolation remains supplied through REAPI.

Exact ActionKey projection is a separate Stage 6/8 inspection admission.
Execution requires exact REAPI/CAS bytes for Slug's actual graph and complete
semantic provenance, regardless of whether that inspection projection exists.

## V1 Extraction Candidates

- Plan 34 design and NativeLink smoke harness in
  `slug-v1-archive:thoughts/shared/plans/slug-bazel-subplans/34-sandboxed-execution-strategy.md`,
  `slug-v1-archive:tests/plan34/test_reapi_local_executor_smoke.py`, and
  `slug-v1-archive:tests/plan34/validate_reapi_evidence.py`.
- Plan 31 persistent action-cache design and tests in
  `slug-v1-archive:thoughts/shared/plans/slug-bazel-subplans/31-bazel-perf-parity.md`
  and `slug-v1-archive:tests/plan31/test_persistent_re_action_cache.py`.
- what-ran and what-uploaded evidence patterns from the archived Plan 34 smoke
  and validator paths above.
- materializer and stale-entry handling from
  `slug-v1-archive:app/slug_execute_impl/src/materializers/deferred/io_handler.rs`
  and the archived Plan 31 test above where they reuse Buck2 RE contracts.
- `slug-v1-archive:app/slug_execute/src/execute/action_digest.rs` and
  `slug-v1-archive:app/slug_execute/src/execute/action_digest_and_blobs.rs` as
  behavior sources for REAPI identity.
- `slug-v1-archive:app/slug_execute_impl/src/executors/re.rs`,
  `slug-v1-archive:app/slug_execute_impl/src/re/download.rs`, and
  `slug-v1-archive:app/slug_execute/src/re/client.rs` as selective rewrite
  sources.

These paths are absent from the active clean root. Inspect them with
`git show slug-v1-archive:<path>` or an external archive worktree; do not search
for or import them from the active root. Use the matching
[Stage 9 extraction-ledger](./09-v1-extraction-ledger.md) row to choose the
import mode, oracle, and validation.

## Bazel Oracle Anchors

- `RemoteActionContextProvider.java` registers the remote strategy and spawn
  cache.
- `RemoteModule.java` owns remote flags, endpoint semantics, cache-only versus
  execution configuration, headers, TLS, and instance names.
- `RemoteOptions.java` owns option names and defaults.
- `RemoteSpawnStrategy.java`, `RemoteSpawnRunner.java`, `RemoteExecutionService.java`,
  `GrpcRemoteExecutor.java`, and `GrpcCacheClient.java` own REAPI execution,
  cache, and materialization behavior.
- Remote shell tests under `src/test/shell/bazel/remote/` are the first oracle
  for tag/no-cache, TLS/header, combined cache, and Action Cache edge cases.

## Implementation Slices

### 7.1 NativeLink REAPI Harness

- Port behavior from
  `slug-v1-archive:tests/plan34/test_reapi_local_executor_smoke.py` into Stage 1
  oracle fixtures: NativeLink config writing, process startup, evidence
  validation, what-ran checks, upload checks, and remote AC-hit assertions.
- NativeLink is the retained baseline for the already-landed CAS, AC,
  Execution, ByteStream, Capabilities, and WorkerApi fixtures. Run actiond
  conformance separately when the VM is available.
- Use
  `slug-v1-archive:.github/actions/setup_plan34_nativelink/action.yml`,
  `slug-v1-archive:.github/actions/run_plan34_reapi/action.yml`,
  `slug-v1-archive:.github/workflows/plan34-reapi.yml`, and
  `slug-v1-archive:tests/plan34/test_ci_gate.py` as shape references, but move
  the V2 proof into `slug-v2-oracle`.
- A lane that declares NativeLink conformance must fail hard if setup or the
  evidence validator is absent; it is not mandatory for unrelated lanes.

### 7.2 Remote Configuration

- Parse `--remote_executor`, `--remote_cache`, remote headers,
  `--remote_instance_name`, TLS options, remote timeout/retry options, and
  default exec properties.
- Bare `--remote_executor` supplies CAS/AC endpoint unless overridden by
  `--remote_cache`, matching Bazel.
- Cache-only configuration must not imply remote execution.
- Pinned Bazel 9.2 `RemoteOptions.getRemoteDefaultExecProperties` and
  `Converters.AssignmentConverter` allow a named property with an empty
  value. Repeated keys use the last assignment. Preserve the distinction
  from absence on both Command and Action and in both digests. As in
  `AssignmentConverterTest.MandatoryAssignmentConverterTest.assignment`,
  commas and additional equals signs belong to the value. Repeat the flag for
  multiple properties. Headers retain separate validation.

### 7.3 Action IR to REAPI

- Convert Stage 6 action IR into REAPI `Command`, input tree, `Action`, and
  Platform properties.
- Environment handling follows Bazel 9 default shell env and `--action_env`.
- Paramfiles and tree artifacts are represented in the uploaded input tree, not
  hidden local files.
- Rebuild V2 equivalents of REAPI action digest/blob assembly around Bazel
  action declarations. Do not carry Buck path spelling into identity.
- Identity is `Command` digest plus input-root digest plus platform and timeout
  fields exactly as REAPI `Action` encodes them.
- Digest serialized REAPI protobuf messages and construct a real `Directory`
  Merkle tree. Rust `Debug` formatting, ad hoc text serialization, a flat input
  list, or a separately invented platform digest are never action identity.
- Selectively port the design from
  `slug-v1-archive:app/slug_execute/src/execute/action_digest_and_blobs.rs`
  behind V2-owned action types; preserve the protobuf and CAS contract while
  rejecting Buck executor configuration and path semantics.

### 7.4 CAS Upload, Execute, and Materialize

- Implement digest-first upload with `FindMissingBlobs`, batched uploads, and
  upload dedupe.
- Materialization verifies digest/size and treats corrupt local blobs as
  missing.
- Generated outputs can be re-uploaded for downstream RE actions if the remote
  CAS reports them missing.
- Required fixtures cover one shell action, bare `--remote_executor` with no
  explicit cache, platform exec properties, nested paramfile input trees, and a
  generated output consumed by a downstream action.

### 7.5 Durable Action Cache

- Cache identity is REAPI `ActionDigest -> ActionResult`.
- AC lookup, stale-entry handling, download, and cache-hit accounting are
  separate testable steps.
- Do not count copied-output bridges or direct-local fallbacks as cache success.
- Extract schema/value semantics and stale-entry behavior from
  `slug-v1-archive:app/slug_execute_impl/src/sqlite/action_cache_db.rs`,
  `slug-v1-archive:app/slug_execute_impl/src/sqlite/tables/action_cache_table.rs`,
  and `slug-v1-archive:tests/plan31/test_persistent_re_action_cache.py`, but let
  Stage 3 own V2 output/cache layout.
- Remote AC replay must survive Slug restart and local persistent AC deletion.
- Local durable AC replay must identify its admitted backend and prove it
  short-circuited remote lookup, without `CacheQuery` or `Re` evidence. A Slug
  private index has no Bazel disk-cache compatibility claim. Stage 11 owns the
  direct Bazel `--disk_cache` layout and interoperability gate after M8.
- Stale local AC and orphaned remote AC entries must re-execute through REAPI
  with zero direct-local fallback.

### 7.5A Action-key mapping firewall

Persisted and remote action-cache identity is strictly the SHA-256 digest of
the deterministic encoded REAPI `Action`: `ActionDigest -> ActionResult`.
The same configured action may also have a Slug structural identity and an
exact Bazel ActionKey projection, but these are separate derivations with
different byte inputs and consumers.

There is no direct or reversible mapping from Bazel ActionKey to REAPI
ActionDigest. Stage 7 derives Command, Directory, Platform, and Action protobuf
blobs from the retained action/owner semantics and keys local or remote memo
records by ActionDigest, instance, and applicable policy -- never by Bazel
ActionKey. Stage 6/8 may use an exact ActionKey for aquery and differential
validation; that does not alter cache lookup or prove Bazel cache
interoperability.

Add a cross-domain FileWrite discriminator: changing the declared output name
changes the REAPI Command/Action digest but leaves Bazel's FileWrite ActionKey
unchanged; changing logical content or admitted platform properties changes
both. A configuration-only edit may leave the REAPI digest unchanged when the
execution inputs are identical even though Slug's structural owner identity
changes. These relations are required evidence that no implementation aliases
the domains.

### 7.6 Ruleset-Shaped REAPI Smoke

- Defer broad ruleset conformance to Stage 8.
- Stage 7 owns REAPI execution proof for C and rules_cc-shaped compile/link
  actions using the archived
  `slug-v1-archive:tests/plan34/fixtures/cc_actions/BUILD.bazel`,
  `slug-v1-archive:tests/plan34/fixtures/cc_actions/defs.bzl`, and
  `slug-v1-archive:tests/plan34/fixtures/rules_cc/BUILD.bazel` fixture themes.
- Stage 8 may depend on these fixtures but must not redefine executor-boundary
  evidence.

### 7.7 BuildBuddy, actiond, and NativeLink Backends

- BuildBuddy is the primary hosted/scaled backend. Repository configuration may
  name endpoints and non-secret options; credentials remain in the user's
  `~/.bazelrc` or injected CI secrets and must never be read, copied into
  evidence, or committed.
- Use the [local shell smoke](../../../../tools/v2_oracle/README.md#local-reapi-smoke)
  for an early Execute, AC and restoration check. Managed NativeLink is the
  default. The bootstrap runner independently pins NativeLink 1.7.1.
- For actiond, select an existing loopback VM explicitly. At sibling
  `8a42c3d481df3a1bf1b80e95a9bb991a207fc035`, `shellRuntimeFromPlatform`
  requires `requires-bash=`. The runtime supplies Bash and an env shim.
  Check tool inputs separately before extending this to commands that need
  `sh`, `cp` or `chmod`. Backend acceptance needs the actiond health check
  and recorded worker identity alongside `remote_service=local_actiond`.
  Keep the generic `remote` label in `VerifiedActionOutputs::finish` where
  both AC hits and executed results acquire evidence. The harness records
  the selected service without guessing from a port.
- Every mandatory backend lane fails hard when its configured service or
  evidence validator is absent; optional lanes report skipped without being
  counted as parity proof.
- Isolation implemented inside actiond or BuildBuddy is backend behavior. Slug
  sandboxing remains explicitly deferred rather than being inferred from a
  successful remote action.

### 7.8 Evidence Surface

Every REAPI execution fixture must record:

- number of REAPI actions;
- number of direct-local actions, expected zero;
- upload records and aggregate uploaded bytes/digests;
- AC query/update/hit/miss counts;
- output materialization paths and digests;
- backend identity (`buildbuddy`, `actiond`, or `nativelink`).
- `executor_boundary: "reapi"` for every execution row.
- nonempty action digests and expected platform properties.
- no `Local`, `LocalWorker`, `Worker`, or `WorkerInit` what-ran entries.

### 7.9 Concurrency, transfer ownership, and operational extensions

This work is part of M7A only for the action kinds, input trees, transfers, and
interoperability exercised by the bootstrap closure. Split Stage 1 evidence by
that selected owner and run each subset immediately before its implementation;
the whole Wave B catalog is not one gate. M8 begins when the bootstrap REAPI
slice is accepted. Remaining backend breadth, progress presentation, and watch
output generations stay in M7B or later product packets unless the bootstrap
closure directly demonstrates a prerequisite. M9
configuration/output-identity bytes remain separate. Per-family Bazel
ActionKey projections belong to Stages 6/8 and remain firewalled from this
Stage 7 cache identity.

After broader Stage 6 actions and input trees are accepted, add a recording
REAPI boundary that proves behavior under concurrency rather than only scalar
requests. Stage 1 owns the fixture manifests; Stage 7 owns the client/runtime
semantics.

Required discriminators are:

- simultaneous Execute operations with independent completion and cancellation;
- content-addressed input upload coalescing without dropping either request's
  interest or diagnostics;
- ByteStream read interoperability, partial/chunked reads, digest/size
  verification, and missing/corrupt blob behavior;
- tree-artifact and generated-output input Merkle topology;
- authenticated operation progress/metadata without inventing queued or
  executing states the backend did not report;
- retry, cancellation, timeout, transport failure, and shutdown release; and
- exact action/cache/upload/materialization evidence counts with zero semantic
  direct-local fallback.

Every detached upload, download, Execute, materialization, and progress task is
transfer-owned async memory under the plan-authoring lifetime taxonomy. The
owning request or service retains explicit cancellation and join authority;
workers may not borrow command memory after cancellation. Cross-request
coalescing shares physical work only when digest, instance, headers/policy,
backend authority, and relevant request projection are compatible.

Remote-only execution remains the semantic rule. A missing remote capability,
`no-remote` action, or backend failure must produce a targeted unsupported or
execution error for the admitted surface; do not silently change semantics by
running locally. A deliberately introduced future local executor requires its
own architecture and compatibility class.

### 7.10 Producer-owned truthful progress

After stable producer observations exist, add a Slug-native progress layer:

- repository, bzlmod, loading, analysis, action preparation, CAS, AC, Execute,
  materialization, and watch producers publish bounded observations at their
  actual ownership transitions;
- one process/command presentation owner aggregates and renders those
  observations on stderr according to TTY and command options;
- stdout, query formats, aquery, BEP, profiles, and REAPI evidence remain
  semantically independent;
- progress never becomes a DICE key, action input/digest, provider, cache
  entry, global current-command pointer, or source of build truth;
- messages and labels are bounded and sanitized so arguments, headers,
  credentials, and private paths do not leak; and
- cancellation joins reporting work before releasing the command observer.

Report only known counts and authenticated states. Do not guess action totals,
queue position, execution stage, transfer completion, or remaining time. A
redirected stream remains quiet by default unless the user explicitly selects
plain progress; diagnostics retain exclusive, synchronized stderr ownership.

### 7.11 Atomic output generations for future watch

A future watched build must not expose outputs from an unvalidated source
revision. Materialize requested outputs into a provisional generation, verify
their digest/type/mode and the request source certificate, then atomically make
the generation current or delete it on retry/failure. Keep complete accepted
and provisional ownership bounded; never remove the accepted generation before
the successor is validated. Detect damaged requested outputs and rebuild or
rematerialize them through the ordinary action graph.

These extensions become eligible only through bounded packets under the
current M7A/M7B order. Require immutable action-owner context and the applicable
Stage 1 evidence immediately before the selected implementation; unrelated
concurrency, progress, and watch features are not a bootstrap prerequisite.

## Exact Test Criteria

- `shell-action-reapi` executes one action through NativeLink with
  `reapi_actions=1`, `direct_local_actions=0`, one upload record, and a
  materialized declared output digest.
- `bare-remote-executor-reapi` omits `--remote_cache` and still uploads
  CAS/AC through the executor endpoint.
- `platform-exec-properties-reapi` compares Platform properties in evidence.
- `remote-cache-only-no-execute` sets only `--remote_cache`, proves AC/CAS are
  used, and proves no remote execution is attempted.
- `reapi-action-cache-hit` primes, kills Slug daemon, deletes local persistent
  AC state, rebuilds, and observes AC hit with `remote=0`, `local=0`.
- `reapi-local-action-cache-hit` proves durable local AC hit without remote
  lookup.
- `reapi-stale-local-ac-reexec` and `reapi-orphaned-remote-ac-reexec` re-execute
  through REAPI with zero direct-local fallback.
- `reapi-generated-output-reupload` runs producer and consumer RE actions,
  clears remote CAS for the produced output where the backend allows, and proves
  Slug re-uploads before consumer execution.
- `reapi-paramfile-input-tree` proves nested paramfiles are part of the uploaded
  input tree.
- REAPI identity tests compare serialized `Command`, `Directory`, and `Action`
  digests against the Bazel oracle or a directly equivalent protobuf fixture;
  text/debug serialization is forbidden by regression coverage.
- `rules-cc-reapi-basic` proves compile/link-shaped actions cross the REAPI
  boundary before Stage 8 ruleset breadth.
- `tag-no-remote-cache` and `tag-no-cache` fixtures match Bazel remote test
  semantics for cache suppression.
- Remote execution phase evidence must show `Commands: N (cached: 0, remote:
  N, local: 0)`.
- Remote AC replay evidence must show `cached: N, remote: 0, local: 0` with
  matching `CacheQuery` and `Cache` digests.

## Acceptance Criteria

- A one-action shell fixture executes through NativeLink REAPI with zero
  direct-local actions.
- Action and input-root digests come from REAPI protobuf/Merkle serialization
  and are accepted by the configured REAPI backend.
- A generated-output fixture uploads inputs, materializes outputs, and can feed
  a downstream action.
- Remote Action Cache hit proof survives Slug daemon restart and local persistent
  cache deletion.
- CI is not currently admitted. If a later user request admits a CI lane, that
  lane must fail closed on its declared mandatory REAPI proofs.
- Keep hosted BuildBuddy, local NativeLink and actiond results separate.
  A working NativeLink lane suffices for local bootstrap. Claim VM conformance
  only after the actiond-specific checks pass.
- Aquery's `ActionGraphContainer` record and REAPI `Command`/`Directory`/`Action`
  are distinct projections of the same retained semantic action and owner
  context. Verify shared semantic provenance and each projection's fields,
  ordering, serialized bytes and digest independently; do not compare the two
  protobuf schemas for equality or substitute a Bazel ActionKey for ActionDigest.
- After output-conflict R2 is accepted and applied, the executor consumes only
  the validated requested-root closure; cold and warm combined-root conflicts
  produce zero Execute requests and no materialization.

## Validation

```bash
slug-v2-oracle run --fixture shell-action-reapi
slug-v2-oracle run --fixture bare-remote-executor-reapi
slug-v2-oracle run --fixture platform-exec-properties-reapi
slug-v2-oracle run --fixture remote-cache-only-no-execute
slug-v2-oracle run --fixture reapi-action-cache-hit
slug-v2-oracle run --fixture reapi-local-action-cache-hit
slug-v2-oracle run --fixture reapi-stale-local-ac-reexec
slug-v2-oracle run --fixture reapi-orphaned-remote-ac-reexec
slug-v2-oracle run --fixture reapi-generated-output-reupload
slug-v2-oracle run --fixture reapi-paramfile-input-tree
slug-v2-oracle run --fixture rules-cc-reapi-basic
slug-v2-oracle run --fixture tag-no-remote-cache
slug-v2-oracle run --fixture tag-no-cache
slug-v2-oracle validate-evidence /path/to/evidence.jsonl
```
## Historical checkpoint evidence (not scheduling authority)

- 2026-06-27 Stage 7.2/7.3 REAPI substrate: added `slug_reapi_v2`
  with remote executor/cache config parsing, Bazel-shaped bare
  `--remote_executor` cache endpoint semantics, cache-only mode distinction,
  remote headers/instance/default exec properties, SHA-256 REAPI digest helper,
  Stage 6 action IR to REAPI command projection, action identity serialization,
  and evidence rows pinning `executor_boundary = "reapi"` with zero
  direct-local actions. Added oracle fixture scaffolds `shell-action-reapi`,
  `bare-remote-executor-reapi`, `platform-exec-properties-reapi`, and
  `remote-cache-only-no-execute`.
  Validation: `cargo test -p slug_reapi_v2`; `py -3 -B tools/v2_oracle list`;
  `rg -n "direct-local|DirectLocal|LocalWorker|buck-out|CellResolver|process-global"
  app/slug_reapi_v2 app/slug_analysis_v2 app/slug_build_api_v2` returned no
  matches. NativeLink startup, CAS upload, Execute, AC, and materialization are
  not implemented yet, so Stage 7 oracle execution remains skipped.
- 2026-06-27 Stage 7.8 evidence validator: added
  `tools/v2_oracle validate-evidence` and `tools/v2_oracle_lib/evidence.py`
  to validate REAPI JSONL rows for `executor_boundary = "reapi"`, positive
  REAPI action counts, zero direct-local actions, backend identity, nonempty
  action/upload/materialized digests, and absence of forbidden local what-ran
  entries. Validation: `py -3 -B tools/v2_oracle validate-evidence
  target/v2_oracle_evidence_smoke.jsonl`; bundled Python `pytest -q -p
  no:cacheprovider tests/v2_oracle/test_v2_oracle.py` passed 11 tests.
- 2026-06-27 Stage 7.3/7.4 input tree and CAS planning substrate: added
  REAPI input tree assembly for action inputs, tools, and paramfiles, digest
  parsing/validation, deterministic input-root digests, digest-first CAS upload
  planning, and generated-output reupload planning. Added oracle fixture
  scaffolds `reapi-paramfile-input-tree` and
  `reapi-generated-output-reupload`. Validation: `cargo test -p
  slug_reapi_v2` passed 8 tests; `py -3 -B tools/v2_oracle list`; `rg -n
  "direct-local|DirectLocal|LocalWorker|buck-out|CellResolver|process-global"
  app/slug_reapi_v2 app/slug_analysis_v2 app/slug_build_api_v2` returned no
  matches. NativeLink-backed `FindMissingBlobs`, upload, Execute,
  materialization, and AC replay remain pending.
- 2026-06-27 Stage 7.5 action-cache substrate: added
  `ActionDigest -> ActionResult` records, action-cache lookup table semantics,
  local materialized-output stale detection, and remote-CAS orphaned-output
  detection. Added fixture scaffolds `reapi-action-cache-hit`,
  `reapi-local-action-cache-hit`, `reapi-stale-local-ac-reexec`, and
  `reapi-orphaned-remote-ac-reexec`. Validation: `cargo test -p
  slug_reapi_v2` passed 11 tests; `py -3 -B tools/v2_oracle list`; `rg -n
  "direct-local|DirectLocal|LocalWorker|buck-out|CellResolver|process-global"
  app/slug_reapi_v2 app/slug_analysis_v2 app/slug_build_api_v2` returned no
  matches. Durable SQLite persistence, remote AC service calls, daemon restart
  replay, and REAPI re-execution still require the Stage 7 backend harness.
- 2026-07-14 Stage 7.3 protobuf/Merkle correction: replaced the provisional
  debug/text command and flat-input identity with a wire-compatible REAPI v2
  subset. `Command` and `Action` are encoded with their protocol field
  numbers; `Action` owns the command, input-root, platform, and timeout fields.
  Input paths now build canonical nested `Directory` messages, ordered by path,
  and retain every directory plus inline-paramfile blob for CAS upload. This
  follows Bazel `third_party/remoteapis/build/bazel/remote/execution/v2/
  remote_execution.proto` (`Action`, `Command`, `Directory`, `Platform`), and
  the blob-assembly boundary in
  `slug-v1-archive:app/slug_execute/src/execute/action_digest_and_blobs.rs`.
  Validation: `CARGO_TARGET_DIR=/tmp/slug-v2-core-runtime-target
  CARGO_BUILD_JOBS=1 cargo test -p slug_reapi_v2 --no-fail-fast` passed 11
  tests, including decoded Action fields and a nested `pkg`/`tools` Directory
  regression; `cargo fmt --check`; `git diff --check`. This is only the
  identity/CAS-object substrate: `FindMissingBlobs`, upload, Execute,
  NativeLink acceptance, materialization, and AC service calls are still open.
- 2026-07-14 Stage 7.3/7.4 first NativeLink execution slice: generated the
  narrow REAPI v2 CAS/Execution client from a checked-in projection of Bazel's
  protocol, then added V2-owned missing-blob discovery, batch upload, Execute
  stream decoding, output download, digest verification, and safe
  `bazel-bin` materialization. Declarative `ctx.actions.write` actions lower
  to an uploaded shell command rather than running locally. The one-shot
  `slug build --remote_executor=...` boundary now executes declared actions
  through this client and reports REAPI evidence. Validation: a real
  `../nativelink/target/release/nativelink` process using its local
  CAS/AC/scheduler/worker configuration passed the ignored focused test
  `native_link_executes_uploaded_write_action_and_materializes_output` with
  one REAPI action, zero direct-local actions, and the materialized output
  bytes. `cargo test -p slug_reapi_v2 --no-fail-fast` passed 13 non-backend
  tests; `cargo check -p slug_cli_v2` passed. Remaining work is Stage 1 oracle
  integration, request headers/TLS/retries, output-directory/tree handling,
  durable AC replay, and same-daemon invalidation.
- 2026-07-14 Stage 7.8 oracle integration (gate clause 4): the
  `simple-rule-action` fixture now drives the full REAPI boundary through the
  Stage 1 oracle harness. Added `tools/v2_oracle_lib/nativelink.py` with
  NativeLink binary discovery (`SLUG_V2_NATIVELINK_BIN` then sibling
  `../nativelink/target/{release,smol,debug}/nativelink`), local CAS/AC/
  scheduler/worker config generation, startup readiness polling, and teardown.
  The fixture parser gained a `[reapi]` section; when `remote_executor = true`
  and the tool is slug, the runner starts NativeLink, appends
  `--remote_executor=<endpoint>` (plus declared `default_exec_properties`) to
  the slug argv, extracts the REAPI evidence JSON from stderr, and tears down
  NativeLink in a `finally` block. The build command now emits valid JSON with
  `action_digests`, `uploaded_digests`, and `materialized_outputs` digest
  lists; the comparison layer validates `reapi_actions >= 1`,
  `direct_local_actions == 0`, and nonempty digest lists for slug+reapi runs.
  Materialized outputs are now written with mode `0o555` to match Bazel's
  read-only action-output policy. The Bazel oracle (generated with Bazel 9.1.1)
  compares the declared output manifest and digest exactly. Validation:
  `python3 -B -m tools.v2_oracle run --fixture simple-rule-action --tool slug
  --slug <slug-v2-bin> --timeout 60` reported `status: ok` with
  `reapi_actions=1`, `direct_local_actions=0`, materialized output digest
  `dc5b456bbed0dafb1a5719d46d4484453b730745b12083e67b240c953e427a49/21`
  matching the checked-in Bazel oracle; `CARGO_BUILD_JOBS=1 cargo test -p
  slug_cli_v2 -p slug_reapi_v2 --no-fail-fast` passed 20 tests (1 ignored);
  `python3.12 -B -m pytest -q -p no:cacheprovider
  tests/v2_oracle/test_v2_oracle.py` passed 17 tests; `cargo fmt --check`;
  forbidden-surface grep unchanged. Remaining Stage 7 work: headers/TLS/
  retries, output-directory/tree handling, durable AC replay, and same-daemon
  invalidation.
- 2026-07-14 Stage 7.9 run_shell execution (gate clause 4, second fixture):
  the `shell-action-reapi` fixture drives `ctx.actions.run_shell` through the
  full REAPI boundary. Added the `ctx.actions.run_shell(outputs, command,
  arguments)` Starlark binding and a `path` property on declared files
  (`get_attr`/`has_attr` on `DeclaredFile`, not a method, because starlark-rust
  0.13 method lookup shadows `get_attr`). Fixed the shell argv pad bug: Bazel's
  `ShellCommand` (StarlarkActionFactory.java:627 "add an empty argument before
  other arguments") inserts an empty `$0` when arguments are present so the
  first user argument is `$1`; `CtxActions::run_shell` now matches this `pad`
  behavior. Citation: `src/main/java/.../analysis/actions/ShellCommand.java:46`
  and `.../starlark/StarlarkActionFactory.java:631`. The `RunShell` action
  lowers through the existing argv path in `ReapiCommand::for_execution` (no
  new lowering needed since `run_shell` sets argv directly). Generated the
  Bazel 9.2.0 oracle with `--remote_executor` against NativeLink 1.4.0 (local
  CAS/AC/scheduler/worker); Bazel also succeeds remotely, confirming the worker
  creates output parent directories from declared `output_files`. Validation:
  `python3 -B -m tools.v2_oracle run --fixture shell-action-reapi --tool slug
  --slug <slug-v2-bin> --timeout 60` reported `status: ok` with
  `reapi_actions=1`, `direct_local_actions=0`, materialized output digest
  `ac0cb855e0243634730f146e7b14a0dbc8ed0c3271e7b6ca4974c116a87f2a28/5`
  matching the checked-in Bazel oracle; `CARGO_BUILD_JOBS=1 cargo test -p
  slug_cli_v2 -p slug_reapi_v2 -p slug_analysis_v2 -p slug_build_api_v2
  --no-fail-fast` passed 49 tests (1 ignored); `python3.12 -B -m pytest -q -p
  no:cacheprovider tests/v2_oracle/test_v2_oracle.py` passed 17 tests; `cargo
  fmt --check`. Remaining Stage 7 work: headers/TLS/retries,
  output-directory/tree handling, durable AC replay, and same-daemon
  invalidation.
- 2026-07-14 Stage 7.10 bare-executor and platform-properties fixtures:
  converted the `bare-remote-executor-reapi` and
  `platform-exec-properties-reapi` placeholder fixtures to live oracle
  fixtures. Both now use the harness `[reapi]` section (no hardcoded ports).
  `bare-remote-executor-reapi` proves that bare `--remote_executor` (no
  `--remote_cache`) supplies CAS/AC; output digest
  `ac0cb855e0243634730f146e7b14a0dbc8ed0c3271e7b6ca4974c116a87f2a28/5`
  matches Bazel 9.2.0. `platform-exec-properties-reapi` exercises Platform
  properties: the fixture declares `default_exec_properties` (sent to slug as
  `--remote_default_exec_properties`) and `worker_platform_properties`
  (injected into the NativeLink scheduler `supported_platform_properties` +
  worker `platform_properties`). NativeLink 1.4.0 config detail: string
  properties need `PropertyType::Exact` (not `Minimum`, which is u64-only), and
  keys with hyphens must be quoted in JSON5 (`"container-image"`). Slug now
  emits `platform_properties` in the REAPI evidence JSON, and the comparison
  layer validates that each declared property appears in the evidence.
  Citation: `nativelink-config/src/schedulers.rs:43` (`PropertyType` enum).
  Validation: both fixtures report `status: ok` through the oracle harness;
  `CARGO_BUILD_JOBS=1 cargo test -p slug_cli_v2 -p slug_reapi_v2 -p
  slug_analysis_v2 -p slug_build_api_v2 --no-fail-fast` passed 49 tests (1
  ignored); `python3.12 -B -m pytest -q -p no:cacheprovider
  tests/v2_oracle/test_v2_oracle.py` passed 20 tests (3 new: platform-property
  parser + reject/accept evidence); `cargo fmt --check`. Four REAPI fixtures
  now pass: `simple-rule-action`, `shell-action-reapi`,
  `bare-remote-executor-reapi`, `platform-exec-properties-reapi`. Remaining
  Stage 7 work: headers/TLS/retries, output-directory/tree handling, durable
  AC replay.
- 2026-07-16 Stage 7.11 same-daemon DICE invalidation (gate clause 5): the
  `load-invalidation` fixture now passes end-to-end through the oracle
  harness. Introduced `slug_server_v2` with a `Daemon` that retains a
  `BzlModuleEvaluator` + file-digest cache across builds. Before each build
  the daemon rescans `.bzl`/`BUILD.bazel` files, compares SHA-256 digests,
  and calls `invalidate_path`/`invalidate_package` for changed paths; the
  DICE graph replays only the affected computations. The CLI gains
  `--output_base` startup-flag parsing and auto-starts the daemon via Unix
  socket when set; `--serve` mode re-execs the binary as the server. The
  harness gains a `daemon` fixture flag that passes `--output_base` to slug
  and shuts down the daemon after all commands. Fixed: stale read-only
  outputs (0o555) blocked same-daemon rebuilds — `materialize_outputs` now
  removes stale files before writing. Regenerated the Bazel 9.2.0 oracle
  (stale `0o444` mode → correct `0o555`). Validation: `python3 -B -m
  tools.v2_oracle run --fixture load-invalidation --tool slug --slug
  <slug-v2-bin> --timeout 60` reported `status: ok`; prime digest
  `2c8b08da.../4`, after_bzl_edit digest `27dd8ed4.../4` (1 file
  invalidated), both mode `0o555`, matching the Bazel oracle;
  `CARGO_BUILD_JOBS=1 cargo test -p slug_server_v2 -p slug_cli_v2 -p
  slug_reapi_v2 -p slug_core_v2 -p slug_analysis_v2 -p slug_build_api_v2
  --no-fail-fast` passed 56 tests (1 ignored); `python3.12 -B -m pytest -q
  -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py` passed 22 tests;
  `cargo fmt --check`. All five gate clauses now have passing fixtures.
  Remaining Stage 7 work: headers/TLS/retries, output-directory/tree
  handling, durable AC replay.
- 2026-07-16 Stage 7.12 action-cache hit (GetActionResult client lookup):
  added the REAPI `ActionCache` service with `GetActionResult` to
  `reapi_v2.proto` (message `GetActionResultRequest` with instance_name,
  action_digest, inline_stdout/stderr/inline_output_files). The executor
  now calls `GetActionResult` before `Execute`: a hit returns the cached
  `ActionResult` and skips the execution server entirely; a miss falls
  through to the existing `Execute` path (extracted into
  `execute_through_server`). Evidence distinguishes the two:
  `ac_hits=1, uploaded=0` on a hit vs `ac_misses=1, uploaded>0` on a miss.
  The `reapi-action-cache-hit` fixture (daemon mode, two builds) passes:
  prime reports `ac_misses=1` with 2 uploads; replay reports `ac_hits=1`
  with 0 uploads. The comparison layer now requires `uploaded_digests`
  only on AC misses (hits legitimately have no uploads). Citation:
  `third_party/remoteapis/build/bazel/remote/execution/v2/
  remote_execution.proto` (`ActionCache.GetActionResult`). Validation:
  `python3 -B -m tools.v2_oracle run --fixture reapi-action-cache-hit
  --tool slug` reported `status: ok`; `CARGO_BUILD_JOBS=1 cargo test -p
  slug_reapi_v2 -p slug_cli_v2 --no-fail-fast` passed 20 tests (1
  ignored); `python3.12 -B -m pytest -q -p no:cacheprovider
  tests/v2_oracle/test_v2_oracle.py` passed 24 tests (2 new AC-evidence
  comparison tests); `cargo fmt --check`.

## 2026-08-11 FileWrite Action IR-to-REAPI handoff design

### Decision and ownership

The bounded M6 handoff does not add another retained action description.
`ConfiguredNodeResult.actions: Arc<[ActionSpec]>` remains the sole DICE-owned
declaration. `ConfiguredActionView` validates and borrows its one-output
FileWrite shape, and `ResolvedFileWriteSemanticView` joins that same action to
the retained configured owner, selected execution-platform key, sorted
platform fact, and constraint topology. Both FileWrite aquery and FileWrite
execution must consume that resolved view; the executor must not accept a raw
FileWrite `ActionSpec` after the migration.

`slug_reapi_v2` may create a request-local `FileWriteReapiPlan` containing the
canonical content blob, Merkle `Directory` blobs, `Command`, and encoded
`Action`. That plan is a serialization/execution projection, not semantic
analysis state. It must be constructed in one checked operation from the
resolved view plus the request's remote defaults. CLI and daemon may format
separate evidence, but may not reconstruct FileWrite commands,
platforms, inputs, or identity.

No new DICE key, retained field, interner, lock, or filesystem read is needed.
`ActionSpec` already carries FileWrite contents, executable state, and the
declared output under structural `Eq`/`Allocative`; the configured result
already retains toolchain topology and sorted platform semantic facts. Remote
defaults are request-local execution-semantic inputs and affect the REAPI
projection/digest, not configured-analysis DICE equality. `--remote_timeout`
is transport/RPC policy only and must not populate or salt the REAPI `Action`;
action-semantic timeout remains unsupported until structurally modeled. The
resolved view remains borrowed and no lock may span its DICE computation.

The Buck2 utility-reuse decision is **no new extraction**. Retain the existing
`Arc<[ActionSpec]>`, compact configured keys/strings, sorted platform facts,
and allocation accounting. Ordinary request-local `Vec`, `BTreeMap`, protobuf
bytes, and `ReapiBlob` are appropriate at the wire boundary. REAPI/CAS uses
SHA-256 of encoded protocol bytes; neither Buck2 `StrongHash` nor the BLAKE3
Slug display projection may enter this identity domain. Stage 9 is unchanged.

### Canonical FileWrite projection

For the admitted one-file FileWrite shape, construction freezes these fields:

- contents are the exact Rust `String::as_bytes()` sequence in one inline CAS
  blob at `__slug_filewrite__/content`; the input-root `Directory` contains
  that non-executable file and all Directory entries use canonical lexical
  ordering;
- a declared output whose first normal segment is `__slug_filewrite__` fails
  closed, reserving the private input namespace without path aliasing;
- the worker command is `sh -c` plus positional input/output arguments and a
  fixed `cp -- "$1" "$2"` recipe, followed by `chmod 0555` for executable
  writes or `chmod 0444` otherwise. Content never appears in an OS argument,
  so quotes, newlines, and embedded NUL remain byte exact;
- working directory is the REAPI input root (the absent/default field), the
  environment is empty, `output_files` and `output_paths` contain the sole
  normalized declared path, and `output_directories` is empty. The worker owns
  creation of output parent directories under the REAPI contract;
- if the resolved selected platform has any `exec_properties`, its sorted
  properties are authoritative and all `--remote_default_exec_properties`
  are ignored. Only an empty selected-platform property map admits the full
  sorted default map. Bazel 9 documents the flag as the default only when the
  execution platform does not already set `exec_properties`; per-key merging
  is not admitted;
- the same sorted property map is encoded in retained `Command.platform` and
  `Action.platform`. Platform constraints select and identify the configured
  platform but are not invented as REAPI properties;
- the input-root digest is the SHA-256 digest of the encoded root `Directory`;
  the command digest is the SHA-256 digest of encoded `Command`; FileWrite has
  no structurally modeled action-semantic timeout, so `Action.timeout` is
  absent; `do_not_cache` is false and `salt` is empty; and the action digest
  is the SHA-256 digest of encoded `Action`. Changing `--remote_timeout` must
  not change these bytes.

Owner/configuration keys and `FileWriteSemanticIdentity` intentionally do not
salt the REAPI `Action`: two configured actions with identical execution-result
inputs may safely share an Action Cache entry. They remain structural Slug
semantic identity and invalidation inputs. Output-root placement, evidence,
instance name, endpoints, headers, and the RPC timeout are execution envelopes
outside the REAPI Action digest.

### Compatibility boundary

- **Exact:** FileWrite content bytes for Rust valid-Unicode strings; declared
  one-file output and executable result on the admitted POSIX worker; canonical
  REAPI `Directory`, `Command`, and `Action` protobuf bytes and SHA-256
  digests for Slug's actual graph; selected-platform/default-property choice;
  absent FileWrite action timeout; and restoration after A/B/A edits.
- **Slug-native:** the reserved input namespace, `sh`/`cp`/`chmod` lowering,
  Slug configuration/action display bytes, request/evidence formatting, and
  already accepted cross-owner traversal order. The worker recipe is admitted
  only on the retained Linux NativeLink lane and is not a Bazel ActionKey or a
  claim about Bazel's internal FileWrite execution mechanism.
- **Unsupported/deferred:** exact Bazel configuration/output/ActionKey bytes,
  Java UTF-16/non-Unicode edge behavior, Spawn/Run/WriteJson migration,
  paramfiles, tree outputs, ordinary source/generated input trees, Windows or
  workers without the admitted POSIX tools, action-semantic timeout, backend
  expansion, cache policy, transport-only `--remote_timeout`, retries/TLS,
  output-directory handling, and materializer breadth. Mixed
  action owners, missing/ambiguous platform closure, malformed topology,
  reserved-path collision, and any unmodeled field fail closed.

The nonempty input root is the sole prerequisite widened from the design
packet's deferred list: it is inseparable from exact arbitrary content because
OS argv cannot carry embedded NUL. It reuses the existing canonical Merkle and
inline-blob machinery rather than introducing a second input representation.

### Implementation proof and stops

The implementation packet must prove serialized protobuf fields/digests
directly; contents containing a quote, newline, and embedded NUL; executable
and non-executable recipes; reserved-path rejection; platform properties
winning as a whole over conflicting defaults; empty platform properties using
all defaults; content/output/executable/platform A/B/A identity; and
`--remote_timeout` changes leaving the Action digest unchanged.
One-shot and stable-PID daemon builds must execute the same resolved object and
retain zero direct-local actions. The existing simple FileWrite NativeLink
slice remains a required regression, and a focused selected-platform fixture
must prove exact output bytes plus REAPI evidence without changing public CLI
or daemon wire shape.

Stop rather than widen if implementation needs a second FileWrite command
model, raw `ActionSpec` execution, a process-global remote configuration,
filesystem content discovery, a new public wire, backend-specific semantic
delegation, or an unmodeled identity input.

- 2026-08-11 M6 FileWrite handoff design: accepted one retained semantic action
  source. `ActionSpec` stays DICE-owned; `ResolvedFileWriteSemanticView` feeds
  both aquery and a request-local REAPI projection. Exact identity is SHA-256 of
  canonical Directory/Command/Action bytes with an inline NUL-safe content blob;
  owner/configuration display identity stays separate. Selected platform
  properties replace remote defaults as a whole when nonempty. The independent
  review required one correction: Bazel `--remote_timeout` is transport/RPC
  policy, so FileWrite `Action.timeout` is absent and the transport flag cannot
  salt Action identity. Review: ACCEPT after correction. No Stage 9 extraction,
  retained field, DICE key, public wire, JVM artifact, or backend semantic
  delegation was selected.

- 2026-08-11 M6 FileWrite REAPI handoff implementation: accepted the
  request-local `FileWriteReapiPlan` constructed only from the resolved
  FileWrite semantic view plus request remote defaults. The raw
  `execute_action(&ActionSpec)` path now rejects FileWrite, CLI and daemon use
  the closure-resolved view, selected platform properties replace defaults as
  a whole, and `--remote_timeout` cannot enter the encoded Action.
  Direct canonical-protobuf tests cover the NUL-safe inline content tree,
  fixed executable/non-executable recipes, reserved namespace, SHA-256 digest
  domains, all identity discriminators, and A/B/A restoration. A focused
  NativeLink test proves the checked-in Bazel content bytes/digest and
  materialized mode; the one-shot selected-platform fixture passes with zero
  local actions and A/B/A Action digests, and the daemon proof observes the same
  restoration on one stable `--serve` PID. Output-root placement remains
  explicitly Slug-native, so shared fixture rows retain Bazel manifests as
  digest/mode evidence without claiming a common `bazel-bin` path.
  Validation: REAPI 5 unit + 14 integration tests pass, the explicit NativeLink
  test passes, the server suite passes 49/49, and pinned Bazel 9.2 plus Slug
  focused fixtures pass. Broad CLI/core and retained REAPI fixture failures are
  classified pre-existing DICE/query/diagnostic or convenience-path baselines
  outside this packet. Independent implementation review: ACCEPT after adding
  the necessary refreshed expectation to the allowlist. No retained action
  state, DICE key, public protocol wire, JVM artifact, raw FileWrite executor,
  or materializer breadth was added.
