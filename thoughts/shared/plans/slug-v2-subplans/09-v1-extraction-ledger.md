# Stage 9: V1 Extraction Ledger

## December 2026 donor disposition

[Zabel, Buck2 and Blaze](zabel-adoption-roadmap.md#current-donor-leads) supply
measurement methods, test designs and producer boundaries. No new code
extraction is selected. Keep the existing Buck2 DICE and utility owners.
The [layout screen](bootstrap-review-2026-12-28.md#memory-screens) rules
out a new packed archive index for the measured table. Reopen only on a
different measured workload. Record any future extraction under the
[existing rule](#extraction-rule) with its specific source and license.

## WP425 rooted repository consumers

Path demand rows reuse `Arc`, `Dupe` and `Allocative`. The payload layout follows
Zabel `0795445f3`'s `fs/observations.zig` `PathMetadata` and Bazel 9.2
`FileStateValue`. The 144-byte row preserves the original hash, ordering and
lease identity, saving 16 bytes per demand without another allocation.

Execute manifests reuse the Source snapshot's `ThinArc` to hold checked metadata
and immutable views together. An empty manifest has no row allocation.

The selected [root-route operational hash reuse](wp1225-general-repository-workspace-design.md#immutable-root-route-operational-hash-reuse)
applies the existing Buck2 `Hashed` distinction between weak lookup routing and
complete identity. One private immutable Arc data owner retains every original
route field and a scalar computed once from the old full writer; generic route
Hash, canonical/source identities and complete collision equality remain
unchanged. No donor code, global collection or pool is imported. The inline-word
candidate failed the unchanged256-byte compactness guard. The shared version
passes it at48bytes, with32bytes positive unique-owner overhead and actual
six-holder retention92,719→91,446. The [component receipt](wp1225-root-route-hash-acceptance-2026-11-09.json)
records complete writer/collision/custody and last-owner tests, actual DICE
key/cycle RED→GREEN and native/warm proof. Independent final review accepts the
component; native-bank,
completed-command RSS, Rust closure and activation claims remain open.

The selected [cross-path native recovery](wp1225-general-repository-workspace-design.md#bounded-cross-path-native-body-recovery)
uses indexed traversal of the existing Buck2-derived SmallMap and the existing
same-bank body leases. A prepaid bounded cursor routes only candidate discovery
after exact payload admission refusal; full fresh RootIo FD/frame/EOF/byte
comparison and exact same-origin membership remain necessary. No donor code,
new collection, retained content index, digest authority or cap change is selected.
The offline size/SHA envelope identifies a large different-path candidate, not
native equality or completed-command RSS. Design/source review is accepted. The
[component receipt](wp1225-cross-path-body-recovery-acceptance-2026-11-09.json) now
records actual scaled RED→GREEN and five-original generic archive closure under
512MiB, including full fresh comparisons and exact cleanup. Independent final
review accepts this scope; full original cquery still reaches WorkDeadline.

The selected [canonical body routing](wp1225-general-repository-workspace-design.md#archive-completion-canonical-body-routing)
reuses existing Buck2-derived SmallMap/SmallSet backing and capacity. The pointer
set is rebuilt from actual retained pool keys after full admission; discarded
insertion candidates never certify reuse. Unknown allocations retain complete
byte-key comparison/replacement and retention checks. No donor code, third
collection, retained cache, cap, forecast or identity change appears. Temporary
stage instrumentation served selection and is preserved in evidence, with no
Core/Source/report layout change in the final component.

The [XZ library revision](wp1225-general-repository-workspace-design.md#pinned-single-threaded-xz-library-revision)
selects maintained, source-static liblzma/liblzma-sys0.4.9 through ordinary
dependency aliases. This is external codec leaf reuse, not a new allocator,
utility collection, semantic cache or donor runtime. Keep the existing Rust
callback owner/credits,136MiB ceiling and all native/stack/clock contracts.
Its [component proof](wp1225-xz-library-revision-acceptance-2026-11-10.json)
separates the warm standalone ABBA from current allocator/native/six-archive
and generated-catalog checks. Those gates and independent final review pass.
Cross-platform runtime parity, full command completion and matching latency/RSS
remain unproved. No new C shim or Zabel source is imported.

The accepted XZ allocation design uses Zabel
`0795445f3ab60f4e49070bdd0b94425c5610f73a`'s
`src/compress/{xz_decompress.zig,liblzma_bounded.c}` and
`src/compress/bounded_c_allocator.zig` as concept/test input only: stable callback
context, checked allocation headers, partial-init cleanup and full concatenated
EOF. Slug's existing native bank remains the only bound command owner. Rust
Layout/C alignment, exact allocation credits and original typed error handling
are independently implemented over the already pinned lzma-sys; no Zabel code,
default cap, fixed alignment, bridge/runtime, pool or status mapping is imported.
The [selected owner](wp1225-general-repository-workspace-design.md#bounded-actual-xz-decoder-allocations)
keeps full logical136MiB Source allowance while separately charging actual native
allocations before allocation. The
[component receipt](wp1225-xz-allocation-acceptance-2026-11-09.json) records genuine
small-dictionary RED/GREEN, larger-dictionary pressure and partial-init cleanup,
with exact refunds and unchanged allowance counters. Original Rust advances
110→112 records before WorkDeadline; completed-command RSS remains unproved.

Native body coverage reuses V2 Workspace
`BudgetedImageBlock<Arc<[u8]>>` for exact allocation/header credits and
payload-before-credit last-native-owner cleanup. The byte bank and public pure
body representation stay unchanged; no transfer/split/refund API is added.
Root-local credited `SmallMap` indices route only actual allocation membership,
with separately prepaid old/new capacity and wrapper metadata. No global pool,
semantic cache, DICE resource or digest authority appears. Complete semantic
history and logical metadata/body caps remain unchanged. Borrowed body-covered
control forecasts retain all construction, headers, Execute-output metadata and
external dependency accounting. Native data/history filtering keeps their
existing distinct retention boundaries; arbitrary DICE alias RSS is unproved.
The [coverage contract](wp1225-general-repository-workspace-design.md#native-canonical-body-allocation-coverage)
and [component receipt](wp1225-body-coverage-acceptance-2026-11-09.json)
record actual full-pipeline RED/GREEN, preserved true overlap refusal and the
original Rust archive record advancing109→110. The next decoder allocation
remains open under unchanged limits; this is no completed-command RSS claim.
Zabel `src/memory/retained.zig419–463,826–873` is concept/test input only:
publication transfers one retained owner's lifetime rather than recharging an
alias. Its arenas/runtime/publication registry are not imported. Existing V2
freeze and Buck2-derived compact maps supply the implementation primitives.

General archive intents distinguish an optional expected checksum from the
mandatory actual digest returned by the existing closed capture owner. Full
structural identity retains absence and every original field; pinned ordinary
Hash streams keep the original field writers, while None has a distinct domain.
The existing size-of/Allocative forecasts count the actual Option layout (padding
may absorb its tag; no fixed size delta is assumed). Source/native ownership,
positive backing/FD/control credits and last-owner retirement stay unchanged.
Fresh unpinned acquisition bypasses checksum-keyed hints and uses the existing
bounded streaming kernels; one address-classification credit retires before the
normal address phase. No new cache, interner, compressed Arc, donor code or
expected-hash authority appears. Legacy/natural Source paths remain pinned.
The [selected contract](wp1225-general-repository-workspace-design.md#optional-expected-checksum-for-general-archive-acquisition)
and [component receipt](wp1225-optional-archive-checksum-acceptance-2026-11-09.json)
record actual FD/digest/history and fresh-command/replay proof, not an RSS claim.
Frozen failure-local scalars next identify overlapping capture and successor
credits at refused native successor admission. Any future credit custody change must retain
all old semantic states/bodies and separately admit actual construction overlap;
this component changes no transfer, ownership or retained-byte credit rule.

Operational configuration-key hashing reuses an already-owned immutable
32-byte projection at two lookup boundaries. This applies the Buck2-derived
`starlark_map::Hashed` distinction between routing and full identity without
adding a wrapper, scalar, allocation, constructor hash or donor code. Full typed
Eq/Ord and global canonical/StrongHash writers remain authoritative. Existing
Arc/Allocative storage and positive accounting, publication and last-owner
lifetimes stay unchanged. Forced bucket collisions must retain complete keys;
fixed fresh-key byte-work evidence is separate from command latency/RSS.
The [configuration-key receipt](wp1225-configuration-key-hash-acceptance-2026-11-09.json)
records complete identity/collision controls, unchanged layout and native proof.
Configured target label routing reuses Buck2-derived `StarlarkHashValue`.
The 32-bit scalar fits the existing 64-bit key layout. Full label equality,
ordering and the artifact label owner govern identity.
Package-validated configured dependencies and rule transitions reuse the
existing label Arc and routing hash when rebuilding the key.
Configured attribute selection shares the loaded value with dependency
preparation and the retained function owner. Concatenation creates a combined
value. The owner audit covers the Arc header and full value payload.
Loaded scalar and list dependencies share individual label owners with first
configured and null keys. List siblings retire independently. Forecasts charge
the Arc headers, label payloads and list rows.
Execution projection follows Zabel's `session_exec_transition_configuration.zig`
ownership pattern. Slug's DICE key retains the complete existing configuration
and canonical platform. The native projector returns the shared typed Arc.
Command event lineage stores the first version in the existing Buck2-derived
SmallMap row. Later distinct versions promote that row to an ordered vector.
Version cutoffs preserve silent activations and accepted event owners.
Repository materialization projects borrowed catalog rows into the existing
SmallMap. Following Zabel's retained payload ownership, successive catalogs
share a row only with the same request owner and exact result spelling.
The active repository actor supplies the full row set and owns root admission.

Shared immutable path ordering reuses the existing Arc<PathBuf> owner and
constant-time pointer comparison as a sufficient equality witness for one path
slot. The exact old PathBuf ordering remains the fallback; no donor import,
retained field, pool, interner or cached hash is introduced. Full Eq/Hash streams,
semantic identities, positive existing path/row charges and last-owner lifetimes
remain unchanged. Test-only closed-thread fallback accounting establishes a
narrow work discriminator, separately from IP self samples and command/RSS gates.
The [shared-path receipt](wp1225-shared-path-order-acceptance-2026-11-09.json)
records actual producer-returned path ownership, exact independent-owner/OS/
Image controls, no layout or Hash/SHA change and protected native proof.
Buck2 `AbsNormPath` raw-component validation guides Unix path construction.
Canonical inputs transfer compact storage. Resolver joins pre-size the path
buffer for a known basename. Prepaid Image paths still charge actual capacity.

Homogeneous FileBytes discovery reuses the existing full-demand Arc union and
Buck2-derived compact maps for a bounded attempt-local frontier. Sequential
tracked metadata lookups retain only an aggregate known-byte scalar. Synchronous
Lstat/ready dispatch retains the old fixed control ceiling; one byte-only boxed
job counts its actual frame, stack-to-heap overlap and key/result/window controls
within the existing frontier bound before allocation. Completion, refusal and
cancellation retire this attempt-local scratch. No hint table, future vector,
retained pool, semantic cache, interner, native grant or donor import appears.
Known-byte hints are not captured-body credits; native fresh-frame and cumulative
limits remain authoritative under drift. A feature-only monotonic extension bit
retains no inputs, counter or reset. Complete source values, equality and native
ownership remain with their existing producers and terminal owners.

Observation demands apply the same Buck2-derived weak-hash reuse pattern to an
existing immutable value, with one inline scalar and no new allocation or owner.
The full five-field identity remains authoritative for Eq/Ord and source facts;
original normalized-path storage/Hash and workspace spelling SHA bytes stay
unchanged. Existing size-of-value/row forecasts and Allocative include positive
cache layout bytes, including Image and Need scratch. No donor import, global
interner, digest authority or resource exemption appears. Constructor work and
fixed repeated hashing remain distinct from command latency and memory gates.
The [demand-hash receipt](wp1225-demand-hash-acceptance-2026-11-08.json) records
152→160-byte Demand and 160→168-byte row layout, actual inventory RED/GREEN,
full SHA/identity/custody proof and removal of the intermediate comparison tuple.

Canonical repository routes reuse the existing Buck2-derived weak-hash pattern
from `starlark_map::Hashed` and Loading environment inputs, adapted to one inline
u64 because the route already owns private immutable fields. Existing full
structural field writers run once at construction; all original structural
fields remain authoritative in equality. The nested writers and sorted scratch
stay unchanged. Existing Clone/Arc/Allocative ownership includes positive scalar
layout bytes; no new owner, pool, interner, donor import or digest authority is
introduced. Source snapshot requests project route fields without retaining the
route scalar, so their native storage forecasts remain unchanged. Fixed repeated
hash work is separate from command latency and equivalent-memory acceptance.
The [route-hash receipt](wp1225-canonical-route-hash-acceptance-2026-11-08.json)
records the observed eight-byte layout delta, exact full-writer preservation,
actual DICE work RED/GREEN and collision/retirement/native proof.

The inactive descriptor-relative delete and terminal-manifest consumers reuse
Core's existing RootIo primitives, manifest Frontier and raw-body hash kernel.
Deletion keeps a command-local compact row array and one UTF-8 path byte arena;
neither enters DICE or a global cache. The complete discovery plan prepays
old/new growth peaks and native scratch within the existing source-service
buffer bank, then removes children before parents. Manifest keeps the existing
cumulative frontier and streaming buffer credits. No donor import, interner,
semantic identity change or memory-performance claim is introduced. Component
evidence and residual production ownership gates are recorded in the
[acceptance receipt](wp1225-rooted-consumers-acceptance-2026-11-07.json).

The inactive workspace protocol reuses Arc/Allocative immutable owners and
Buck2-derived SmallMap/SmallSet for ordered substitutions and temporary body
canonicalization. Template identity uses the existing ordered map comparison;
environment overrides retain unordered key semantics. Structural reservation,
predecessor and operation facts remain distinct from physical authority. Equal
foreign bodies are compared then replaced by already retained owners; history
charges each new body version without refunds. Conservative metadata bounds
include actual string/map spare capacity, nested module-version guards, Arc
layout, snapshot/record arrays and temporary canonicalization storage. No new
interner, global cache or donor import is introduced. These component bounds
and tests do not establish public-command memory fit; see the
[protocol receipt](wp1225-workspace-protocol-acceptance-2026-11-07.json).

History admission separates retained root cardinality from exact state history.
The existing State/Arc/root-entry layout charge now supplies a shared checked
minimum: every initial/successor version remains counted and its positive
metadata is admitted within the unchanged aggregate byte budget. Root domains,
controller slots and read-view dependency capacities retain their explicit root
bound. An exact scalar Execute count independently enforces the command envelope
before effects and publication. Existing Arc/Allocative owners, full structural
comparison, body sharing and construction-overlap charges remain; no new pool,
collection, donor import or digest-only history representation is introduced.
This is a Slug-native admission-policy revision, not a completed-command memory
or latency claim; the selected owner contract defines the discriminators and
the [retention receipt](wp1225-retention-dimensions-acceptance-2026-11-08.json)
records their execution.

Repository observation cutoffs reuse existing opaque DICE projections rather
than adding a second graph or semantic cache. Full command context, exact own
transcript and natural-request-bound optional Source/materialization rows retain
Arc/Allocative owners and structural equality; coarse slot hashes only route
lookups. Loading prepares typed rows in the existing bounded SmallMap from
actual accesses, with empty prefix declarations on every replay. Full history
and source bodies stay with their existing owners, and Core retains aggregate
admission authority. No FD, native credit, scope or deep body copy enters a
projection. The feature-only phase probe reuses the existing bounded scalar
observer and adds fixed progress counters, without a production hook or donor
import. This component does not establish completed-command memory fit; its
validation belongs to the selected observation-cutoff acceptance receipt.

The ordinary materialization result producer uses the same opaque projection
mechanism for its full-request-bound optional current entry. Existing Arc and
Allocative ownership retain the actual selected request/result, without the
whole epoch or retained generated inventory. Complete request/history/source
and result equality remain authoritative; no new collection, interner, global
cache, donor import or native admission appears. The existing probe observer
adds a fixed 1400-byte test-only atomic family counter array; the production
observer layout and total report ceiling remain unchanged. This is dependency
cutoff and bounded attribution evidence, not completed-command memory fit; see
the [result-cutoff receipt](wp1225-materialization-cutoff-acceptance-2026-11-08.json).

Complete framed comparison reuses existing stat+fullstream RootIo, logical Body
range_eq and exact same-origin leases. Explicitly reviewed owner amendment removes
only discarded per-file SHA from the shared same-path/recovery helper while
retaining EVERY read/eager call/frame/EOF/predebit/error/lease check and allactual
SHA/identity domains. No retainedstorage/cache/interner/donor/dependency change.
Scoped cfg(test) argument counts prove eager attempts, notCPU instructions.
Actualselectedhelper4,822,504,936bytes/74,277calls/SHA0 is qualified aggregatework;
exact TEMPretirement precedes Core109/native18/six-archive proof. The
[component proof](wp1225-framed-comparison-acceptance-2026-11-10.json) has final
acceptance; no fullcompletion/latency/RSS/activation claim. See the
[owner](wp1225-general-repository-workspace-design.md#complete-framed-body-comparison-without-discarded-digest).

Framed content streams keep the old RootIo SHA-returning API and one fixed
64KiB/3FD kernel while adding a stat-only result for full fresh Raw/Packed Body
capture and full-byte seal comparison. No retained storage/cache/interner/donor/
dependency/identity change. Corrected independent control-accounting RED and
unchanged GREEN preserve full transcript/canonicalSHA/freshness proof. Actual
original820,087,533contents bytes/SHA0 has checked flags; exact temporary retirement
precedes Core102/native18/six-archive closure. The
[component proof](wp1225-framed-content-stream-acceptance-2026-11-10.json) has final
acceptance. Full bytes/roundtrip/required SHA domains and limits remain; no command
completion/latency/RSS or activation claim follows. See the
[owner contract](wp1225-general-repository-workspace-design.md#framed-content-streams-without-discarded-rootio-digests).

Expectation-gated acquisition hashing changes only operation-local
checksum work. A private fixed-stack wrapper uses existing `sha2::Sha256` for
supplied expectations; mandatory actual captured-FD SHA remains unchanged.
No stored hash, semantic identity/domain, retained representation, container,
interner, cache, dependency or donor algorithm is introduced. Source-free shared
SHA samples do not identify this pass's cost. Actual-capture RED/GREEN and
qualified original work show169,263,416 checksumless bytes/SHA0 while mandatory
FD SHA remains. Exact temporary retirement precedes fresh Core61/native18 and
six-archive seal/reader proof. The
[component receipt](wp1225-expectation-hash-acceptance-2026-11-10.json) has final
acceptance; no speed/RSS/completion/activation claim follows. See the
[owner contract](wp1225-general-repository-workspace-design.md#expectation-gated-archive-acquisition-hashing).

Unique-owner growth assignment uses existing `SortedMap::into_iter` through
`OrderedMap` and owned `VecMap` rows from pinned Buck2 donor
`088c75c7e36805df99c3de29062baa95db700b8b`. Complete LEFT rows move only behind
`Arc::get_mut`, after full validation and destination allocation; RIGHT stays
borrowed. Shared/Weak storage keeps clone growth. No new container, retained
field, dependency, identity or credit domain appears. A bounded transient owned
iterator row replaces borrowed references. Causal RED/GREEN, exact custody,
returned-error atomicity and basic-unwind valid-storage/credit-retirement checks
pass; the original records20,941 exact transfers. All temporary instrumentation
is retired before production checks. The [component proof](wp1225-owned-growth-union-acceptance-2026-11-10.json)
has independent final acceptance; command completion/latency/RSS and activation remain open.

Retention-compatible RHS-superset union reuses an existing
complete immutable map only after full conflicts and exact left key/result
custody. Private owner predicates add no retained state or authority. Its thin
`SortedMap::get_key_value` composes the pinned Buck2 OrderedMap
`get_index_of`/`get_index` primitives (donor `088c75c7e36805df99c3de29062baa95db700b8b`),
not a copied upstream getter. Storage/layout/hash domains and raw constructors
remain unchanged. Causal map-owner RED/GREEN, independent charged-owner and
missing-left coverage controls pass. The original observes690 exact new reuses;
all temporary instrumentation is retired. Full ordinary Map72/Workspace128,
Core60/native18 and baseline-qualified Loading1193/1199 pass their stated gates.
Independent final review accepts this bounded component. No speed/RSS or full original completion claim is
accepted; see the [component receipt](wp1225-right-superset-union-acceptance-2026-11-10.json)
and [owner contract](wp1225-general-repository-workspace-design.md#retention-compatible-right-superset-observation-union).

Validated observation unions lift the accepted private Loading no-op policy
into the Workspace epoch owner. Full left demand/result representatives retain
Arc/Dupe and charged Image custody; exact overlap comparison precedes allocation.
Growth uses existing Buck2-derived OrderedMap/SortedMap in sorted order, avoiding
a temporary full sort vector without a donor import or new container. The raw
constructors, semantic facts, per-demand freshness and native admission stay
unchanged. The initial three measured Loading helpers migrate. A separate feature-only
264-byte process scalar collector qualifies observed helper returns; it is no
semantic cache or request-isolated allocation/time meter. The
[union receipt](wp1225-observation-union-acceptance-2026-11-08.json) owns causal
map-identity, full equality/key/result custody and bounded original-command proof;
completed-command latency/RSS remain independent gates.

The [registration frontier extension](wp1225-general-repository-workspace-design.md#registration-frontier-union-reuse)
reuses that same validated union in private expansion scratch. Direct synchronous
CPU evidence selects the merge, and all temporary instrumentation is retired.
It introduces no container, cache, retained field or donor import. Whole left
key/result custody, full certificates, conflict precedence and all registration
rows/Need/event rules remain authoritative. The
[component receipt](wp1225-registration-union-acceptance-2026-11-10.json)
records actual-DICE map ownership RED/GREEN,39 registration/three Workspace/60
Core/18 native checks and qualified Loading1192/1198. The original acquires all
six Rust archives and reaches File6 before WorkDeadline; full closure,
completed-command latency/RSS and activation remain open.

Ordered Lstat prerequisite discovery keeps one attempt-local pending Source
Need and reuses existing immutable Arc-backed demands and sorted union. A checked
64 KiB frontier/control construction forecast precedes union allocation, including
actual path spare capacity and duplicate owners; this is not a bound on all
speculative child DICE values or recursive expansion scratch. Need discards the
family scratch, while ordinary child DICE ownership and terminal event closure
remain authoritative. No new cache, interner, donor import or native reservation
authority is introduced. A feature-only fixed 40-byte process scalar collector
measures reachability and frontier extensions without retaining paths or keys;
its samples are not atomic or request-isolated. The selected owner contract keeps
this Slug-native scheduling/admission policy separate from unchanged native
caps and completed-command memory acceptance; the
[lookahead receipt](wp1225-metadata-lookahead-acceptance-2026-11-08.json) records
actual row/owner and bounded original-command evidence.

Package BUILD-import discovery shares the existing ordered Lstat collector and
checked forecast with registration rows. A crate-private outcome adapter moves
whole Needs and preserves other outcomes; it supplies no admission knobs.
Existing observation Arcs and frozen child modules stay attempt scratch, with
pending Need returned before parent evaluation/publication and fresh ordered
retry. No new semantic key/cache/interner, donor or mutable authority appears.
Feature-only fixed 144-byte stage and 48-byte package counters record returned
Needs and per-frontier additions without retaining input values. Report scope
qualifications are shared once and family data uses aligned columns, keeping
all values within the existing report ceiling. Extra speculative child work and
possible earlier resource/time refusal are Slug-native scheduling behavior, not
completed-command latency/RSS acceptance; see the
[package-child receipt](wp1225-package-child-lookahead-acceptance-2026-11-08.json)
for actual owner/closure, bounded resource and original-workload evidence.

Owned-file observation verification borrows a closed carrier from the actual
sealed native owner and reuses RootIo's nofollow stream, byte comparison and
actual SHA-256. Only complete direct File bodies may select this class; Source
digests and unowned content remain acquisitions. Successful FileBytes clones
the existing canonical Arc after complete fresh verification, with full actual
DecodedBytes history accounting and unchanged metadata/scratch/FD bounds.
The borrowed carrier and verifier add no retained container, interner, cache,
donor import or semantic hash shortcut. A pure body may outlive native-owner
credit under the existing decoded-history class; this is no claim of permanent
live-bank/RSS coverage. SourceAttempts64 remains the acquisition limit; the new
verification classification and contradictory-State refusal are explicit
Slug-native policy changes under the selected owner contract. Native ownership,
body-alias lifetime and bounded original-command evidence are recorded in the
[acceptance receipt](wp1225-owned-observation-acceptance-2026-11-08.json).

Verified Source placement reuses the existing patch writer's bounded staging
pattern and RootIo's nofollow regular-file replacement, with original verified
capture streaming/SHA and counted writes. A short private root-level stage
avoids deep destination path growth; existing targets stay intact until commit.
No global process-write policy, caller dispatch, source identity, collection,
cache, interner or donor import changes. Temporary old/new filesystem overlap
retains full Source backing credit through seal/retirement; fixed descriptor and
scratch admission covers the one staged writer. Missing destinations use
CreateNew and unsafe nodes still refuse. This is bounded private staging, not
arbitrary readonly-tree permission or completed-command memory acceptance.
The [Source-placement receipt](wp1225-source-placement-acceptance-2026-11-08.json)
records causal readonly inputs, refusal boundaries, native lifetime and bounded
original-command advancement; full RSS and archive gates remain open.

The inactive rooted source observer reuses RootIo and ordinary immutable path
epochs. The credited regular-file reader now shares one FD capture kernel with
the unchanged Host/Registry adapters; rooted bytes retain the same exact Arc
allocation, while digests stream through the existing RootIo SHA kernel.
Borrowed demand indexes, result vectors, Buck2-derived SortedMap construction
and link/directory conversion peaks are paid before allocation. Result storage
credits stay live through epoch publication and follow payload destruction on
failure; no resource guard or native root enters DICE. This adds no donor import,
interner or global cache. The source bank is an operational component bound,
not a physical-FD, kernel-memory or completed-command RSS claim. See the
[rooted source-IO receipt](wp1225-rooted-source-io-acceptance-2026-11-07.json).

The inactive physical-root owner wraps the existing ImageDescriptorBudget for
complete retained-state/control credits, with separate finite native-FD and
virtual backing-capacity counters. Producer-owned conservative bounds include
full nested reservation guards and every final body Arc header/padding/payload;
sharing may overcharge. Consuming seal retains only the final state, not prior
transcript history, and compares actual file chunks without another body copy.
Root Arc clones duplicate no descriptor. Read-only readers keep their exact root
and FD credits until last release; failure destruction closes handles and drops
owned payloads before retiring credits. No new interner, cache or donor import
is introduced. The [physical-root receipt](wp1225-physical-root-acceptance-2026-11-07.json)
records actual tmpfs fixture proof; virtual quota reservations do not establish
kernel-memory or completed-command RSS bounds.

Selected process views reuse Arc/Allocative pure Spec/final-State projections and
native data-only dependency guards. Explicit owned/source-State storage parts
keep complete standalone bounds while covered native owners share existing
source data through request/capture/transcript/receipt/row destruction. Reference
and Spec metadata stay positively counted; sources never enter mutable Process
body history. Foreign State/body comparisons use phase-local standard HashMap
with the existing Buck-derived StarlarkHasherBuilder: UnorderedMap lacks the
required fallible reserve and actual-capacity APIs. Lazy conservative growth
prepays old/new table peaks; strong pair operands prevent ABA and exact64KiB
comparisons check original scope/activity. No donor import, dependency, global
pool/cache, semantic hash shortcut or cap increase is introduced. Derived DICE
equality is unchanged; component proof does not establish completed-command fit.
See [selected-view admission evidence](wp1225-selected-view-admission-acceptance-2026-11-08.json).

Original Loading integration shares full expected Spec Arcs in reservations,
uses Arc-backed typed Need maps and resource-free original replay state, and
retains one native bank across command lifetimes. Selected declaration arrays
are transient Need data; source histories do not become transcript fields.
Result/output events share existing captured Arcs, while current publication
owns its binary output buffer. Credited retirement observers outlive command
control where necessary and grant no root access. No donor import, global cache,
new interner or dependency is introduced. These ownership checks do not prove
whole-workload memory reduction or fit. Anchored listing keys retain the full
semantic anchor without a descriptor or mutable owner; unanchored keys retain
None. See the [original Loading join evidence](wp1225-original-loading-acceptance-2026-11-08.json).

Fresh Native command scopes reuse that persistent root bank. Scope control and
live source-buffer/decoder guards additionally debit the same bank; old retained
allocations constrain later commands without resetting counters or refunding
live payloads. Conservative double charges remain. Builders and sealed data
retain the original scope Arc, whose control credit follows strong ownership;
no new weak scope registry, cache, interner or donor import is introduced. DICE
retains no scope or native authority. This is bounded component ownership, not a
completed-command RSS claim; see the [scope evidence](wp1225-command-source-scope-acceptance-2026-11-08.json).

Selected-source snapshots use a separate Arc/Allocative digest tree and natural
route/Spec/mapping projection, without retaining the upstream selected-route
graph or file-body Arcs. Source sizes constrain backing admission independently
of retained metadata; General raw-body history stays exact. RootIo's existing
64 KiB hashing/copy kernels and the existing BCR parser feed the eventual
backing directly. Local capture keeps temporary canonical stat frames for a
complete metadata/content rewalk; rooted patches stream their targets with
prepaid parser-reference and staging peaks. Native byte/FD/backing guards follow
actual data, controllers and queued completion custody, including never-polled
setup futures. No donor import, global cache, interner or resource-cap increase
is introduced.

Typed Workspace/Source comparison reuses the existing prepaid strong-operand
memo, outside actor locks. Producer namespaces partition Source image facts
into command paths: current certificates and publication retain their full
facts, while later commands revalidate original Host inputs and recapture their
own images. Partition/accepted-snapshot metadata guards debit the persistent
bank without carrying IO authority. Component admission and retained-byte
counters do not establish completed-command RSS or the Bazel memory ratio. See
the [selected-source bridge evidence](wp1225-selected-source-bridge-acceptance-2026-11-08.json).

Original General transport reuses existing anchored source metadata, checked
native lease wrappers, opaque readers, CAS verification and durable runfiles
SourceBacking. The test-only feature retains the existing fixed bank through an
opaque scalar-metrics handle; it creates no new semantic store or production
activation path. Rooted metadata revalidation keeps its complete batch/path/
result/credit/deadline bounds, while only content captures debit the unchanged64
SourceAttempts. Full certificate IO remains. No cache, donor import, interner,
cap increase or completed-workload memory claim is introduced; see the
[original transport evidence](wp1225-original-transport-acceptance-2026-11-08.json).

Current captured-source transport reuses the same checked lease/reader kernels,
adding only a data-owner Snapshot variant and one tracked pure projection per
canonical repository. Complete current Source epochs and structural requests
compare outside actor locks; the final joint lock checks exact associations.
Temporary selection vectors prepay reader-bank storage. Foreign ordinary
requests prepay their complete retained metadata before cloning; shared exact
request Arcs retire before the Source rows whose guards cover them. No Source
owner enters a materialization row, accepted-source registry or mutable history.
The acquired BCR generation bound is one resource-free result/row policy value;
existing layout-based accounting includes it. Legacy Git, local tar and
generated producers retain their unbounded acquisition/link semantics. No donor,
interner, cache, cap increase or completed-command memory claim is introduced.
See [captured-source transport evidence](wp1225-captured-source-transport-acceptance-2026-11-08.json).

Source-backed General links reuse the common anchored resolution machine,
Arc/Allocative semantic owners and data-only native dependency guards. The
Source-only used-binding array and flat terminal-anchor context carry complete
structural identity, while content-v2 hashes actual tree/image content and
literal root association independently of scope/incarnation provenance. History
retains its full Source union; the sealed DATA root filters only final used
bindings. Exact-prefix admission and complete-current-epoch provenance remain
separate, with comparisons outside actor locks and joint final association
checks. Modeled and actual routes retain prepaid phase/route high-water credits
and original scopes; copied Read bytes remain owned history. No donor, interner,
cache, cap increase or completed-command memory claim is introduced.

Read-only General Archive quota contraction reuses the trusted owning-namespace
remount, physical quota facts and shared backing credit from the Process
transition without its semantic Execute/history admission. A distinct private
frozen quota class follows the exact concrete data root and read-only successor;
it freezes before immutable publication. Actual quota lowering, parent
re-attestation, full seal and real helper reap precede the shared debit change.
Small eligibility uses charged block/inode units, with large/inode fallback to
the full Archive quota. The accepted General-only component kept pure
State.mode/history and Source quotas unchanged. The current Source extension
reuses only its numeric physical facts/classifier and same-root remount leaf;
a distinct genuine Source reservation/claim/nonce proof precedes its own
shared backing debit commit. Logical Source limits/identity remain unchanged;
only consuming read-only physical finalization freezes its measured class.
The [Source quota receipt](wp1225-source-quota-acceptance-2026-11-08.json) records
native same-FD/old-debit/fallback/refusal/lifetime proof and repeated original
compiler commands within one fixed bank, without claiming equivalent RSS fit.
This introduces no donor, cache, interner, cap increase or whole-workload memory
claim; physical quota capacity remains covered throughout handoff.

Owner construction separately certifies full retained facts as original native
bodies plus the actual-unique owner/shared/arena body union and an explicit
positive declaration-reference count. Both root parts, every completed prior
owner's original parts and every completed shared node contribute their complete
immutable declaration lengths; all aliases and equal foreign guards remain.
Full canonical arena facts retain their own stored references. Every constructor
recounts the guarded union; original owner intrinsic shapes stay unchanged.
This constructor-only Slug-native policy replaces the previous history-bearing
final predicate. Strict raw C0 audits, actual work and early cached/body/resource
checks remain. Capacity scans, length reads and stack/control storage are prepaid
on the original ledgers. Existing Fx/Arc/Allocative storage is reused without a
new map, retained proof, donor, cache, semantic identity or cap change. Error
reports distinguish the positive retained total from legacy audit history.
Component proof remains separate from completed-command memory acceptance.

General publication sealing borrows the exact builder rows, copied edge backing
and immutable import domains. The sole edge writer validates before copying;
monotone domains preserve validity through consuming seal. A private temporary
view removes only the repeated backing-index validation. Full stored-edge facts
remain positively counted, including unused and duplicate entries; the raw
validator and all row, metadata, slot, source/native and final validators remain.
Existing append validation is performed work, not a paid certificate or refund.
New view, control and length operations are prepaid on the same work/byte
ledgers, with temporary storage classified as producer scratch. Closed scalar
failure phases add no success allocation, retained field or semantic selection.
No donor import, collection, cache, global pool, cap or lifetime change is
introduced. Component proof does not establish completed-command memory fit.

Private consuming seal counts the full immutable root-slot array with a
positively paid length read and retains every slot fact. It omits only the
duplicate local-certification range scan; the final range/missing-slot validator
stays unchanged at its existing location before projection and publication.
Raw arbitrary drafts keep their full per-slot validation and error order. Local
facts and source guards are private temporaries, not a detached validity proof.
An invalid consuming slot may now encounter resource refusal or the existing
precharged row conversion before final rejection. This explicit error-order
change adds no cap, success credit, caller profile or invented prior work payment.


Native row/key physical composition reuses a private stack-borrowed coverage
carrier and the existing positive reference-table certificate. The same admitted
rows/base cover exact descriptor-local bodies; a positive table/whole-payload
complement is used through physical pre-copy and final transfer, while complete
standalone caches/caps and full logical checks remain. No new collection, donor
import, pool, global cache, retained state, guard clone or semantic identity is
introduced. Added carrier/strategy/read costs are prepaid on the original work
ledger. Whole foreign proof/catalog bodies, opaque intrinsic groups and all
record/byte/depth/strict-publication gates stay complete; no refund or cap change.


Immutable input accounting supports bounded native DAGs through exact owned
child guards and positive intrinsic shapes. Existing leaves retain their full
shape by default. A composite's independent full conservative shape bounds
containment depth on every occurrence, including memo hits; intrinsic bodies
and the actually admitted guard union retain the existing resource caps.
Raw and strict audits traverse the same children. Prepaid active and completed
actual-guard memos reject cycles, prevent address reuse and admit completed
bodies only after descendants succeed. Certified authority flows solely from
the existing completed owner witness, with recursive strict C0 and no raw-work
refund. Row/key/environment/proof sharing reuses Arc/Dupe/Allocative and Fx
utilities. New arrays, headers, reads, clones and transfer peaks are admitted on
the original producer ledgers before copying; expanded conservative shapes do
not replace semantic or physical forecasts. Own catalog and foreign proof
catalog guards remain independent even when equal. No donor import, global
pool or semantic identity change is introduced. Component proof remains
separate from completed-command memory acceptance.


Loading source publication preserves a private complete table and its exact
immutable raw source rows. Typed table and shared declaration handles clone the
same root allocation; that root owns its raw backing, unique sealed mapping-pair
bank and ordered per-row child declarations. Pure mapping leaves retain only the
exact ordered mapping Arc and a complete capacity/header/body certificate.
Parent producers borrow completed child/environment pairs, reuse only exact raw
allocation matches and retain only selected leaves. Equal foreign allocations
and independent raw factories remain complete independent guards. First-seen
selection never merges already retained wrappers. Source equality, fingerprints
and field comparisons remain complete and allocation-independent.

A privately completed exact mapping pair may lend a positive COPY-volume cache:
full entry count and original pair/name bytes, accumulated during its first full
preparation. Only an inherited pair for that actual raw Arc omits the redundant
COPY forecast scan. New, incomplete and unmatched mappings retain the full scan;
equal contents never authorize a hit. Fixed lookup/read/control work is prepaid
on the same cumulative producer, all cached bytes remain charged to work, and
full cached records and bytes remain admitted to the retained ledger. Aggregate
refusal reports that actual ledger and checked partial state, without a fictitious
former entry ordinal. Added pair facts, bytes, scratch and transfer costs stay
positive. Every native/capacity pass and fingerprint preflight/hash stream stays
complete; no cap, audit, source dependency or semantic behavior is weakened.

Table intrinsic and full shapes are positive typed folds. Intrinsic covers all
own nonmapping fields, handles, caches, arrays and declaration cells; expanded
full shape includes every mapping containment and new metadata. Complete depth
includes mapping edges even on repeated memo hits; empty tables use the same
conservative bound. Full/nested metadata remains whole and complete. Mandatory
Analysis raw admission supplies its explicit root depth; a charge-only metadata
consumer must admit complete depth independently. New context/iterator/pair/index,
capacity/growth/control and clone/transfer work is prepaid on the actual cumulative
producer ledger before reads, allocation or copying. No source-count shortcut
covers empty contexts. Existing raw strict C0, full foreign closure and all caps
remain. Arc/Allocative and bounded SmallMap/Fx reuse introduce no donor import,
semantic cache, global pool, owner/context backedge or memory-fit claim.

Immutable name arrays lend their authoritative lengths to canonical retained
accounting. Four counting-only loops become positively paid scalar operations;
full name facts and all semantic validation remain. No new cache, donor import,
retained certificate or global pool is introduced. A bounded seal-failure box
owns scalars only and cannot extend source, owner or evaluator lifetime. Changed
work admission is separate from workload performance or memory-fit acceptance.


Bzl validity's direct shared-input array retains its ordered actual row guards.
The complete row/key/environment/proof/catalog DAG recursively retains every
original foreign body, including an own catalog distinct from an equal proof
catalog. Redundant direct payload/nested/environment/own-catalog handles are
physically absent; semantic rows, reference plans and environment owners remain.
For L rows, K payload/nested handles, E environment occurrences and C own-catalog
occurrences, the direct array changes from L+K+E+C to L. Positive intrinsic omits
only the removed E+C handle component; canonical declaration-reference count R
omits the actual K+E+C cells. The old K bulk allowance stays one conservative
fact with its bytes, edges and depth, rather than K facts. Complete guarded body
union, raw/strict C0 audits and deepest-path bounds remain unchanged. Original
key/row, standalone planner physical/logical/comparison and full pre-copy forecasts
remain conservative; all old construction work and positive new controls stay
paid on the same ledgers before reads or copies. The prepaid temporary SmallSet
still admits full own-catalog storage by actual guarded identity. No body refund,
cap change, caller profile, new pool or semantic cache is introduced. Component
proof remains separate from completed-command memory acceptance.


## Executable environment retained representation

V2-owned RunEnvironmentInfo reuses SmallMap, CompactString and Arc/Dupe/Allocative
for one immutable raw payload. Field equality/hash and ordered publication are
separate; canonical launch channels reuse RetainedActionEnvironment without
normalizing or copying in its channel constructor. No donor import, global pool,
cache, evaluator retention or DICE key is introduced. Getter copies and launch
canonicalization have phase-local owners; component checks imply no workload
memory or performance claim.

## General Args retained representation

V2-owned Args publication extends the existing Arc/native-value and starlark-rust
owners at `51d574019765709c6cfdf8f13b928fc786700864`; no new donor revision,
semantic side cache, global interner or DICE key is adopted. Borrowed Engine views
and actual defining-module manifests feed bounded native graphs. Each executable
payload owns the original frozen heap references. Container memo keys retain
native storage only during materialization, preventing address reuse; pointers
serve transient matching/alias bookkeeping and never persistent semantic bytes.
The frozen immutable-list allocator preserves list occurrences, including empty
lists, while existing empty-tuple normalization remains qualified. Joint
provider/action equality preserves alias partitions and complete callable source
facts. Resource caps and release tests are component evidence, not whole-workload
memory acceptance. The WP1219 receipt owns the source projection and validation.

## General original-value publication (WP1221)

The [scoped acceptance](wp1221-general-provider-callables-acceptance-2026-10-14.json)
records original-value publication, adapter-family retirement and the completed
diagnostic public query. Remaining adapters prevent authentic bootstrap closure.

General function-valued provider publication extends these same V2-owned native
arena and original frozen-heap owners. Dense checked rows, guarded prior imports
and complete typed native frontiers replace the Rust/C++ callable/auth/helper
models. Actual immutable owner/source-row sharing uses bounded owning scratch
memos; full source/key/mapping/load-mode equality stays independent of physical
deduplication. Original client-data manifests still have complete byte/edge
forecasts, including unvisited modules. Local and complete containment-depth
certificates remain separate and independent of node numbering.

Publication-local source proofs reuse guarded CodeMap/authority/client-data
identities. Engine inspection uses one borrowed last-source slot, charges every
encounter and coalesces only duplicate source-certificate dispatch. Existing
Arc/Dupe, compact strings, UnorderedMap/Fx maps, CodeMapId and Allocative owners
are reused; no donor revision, global pool or semantic side cache is introduced.
One private DICE semantic module-evaluation owner is the reviewed exception:
existing attempts retain observations while exact flat source/load/mapping/mode
facts own canonical evaluation and bounded events. Source/child Arcs are shared;
all new key/row/edge/event storage and transfer peaks are forecast before copying.
Deterministic logical input/event quotas remain separate from physical sharing.
Historical-key retention and release require evidence. Metadata/work limits are
cooperative component bounds; equivalent completed-command memory and bootstrap
acceptance remain separate gates.

Immutable source-owner keys retain one candidate-index hash after a complete
pre-construction charge; semantic hashing and collision equality still inspect
full facts. Package membership capture reuses SmallMap/SmallSet with a borrowed
storage bound over actual entry capacity and retained index allocation. The
existing optional boxed index gains one high-water usize; outer map layout and
semantic Eq/hash stay unchanged. This V2-owned extension of the existing utility
uses pinned hashbrown 0.14.5 allocation behavior, without a donor import or pool.
Empty clones, tombstones, growth, overflow and native pre-copy quota tests bound
the certificate; it is conservative storage forecasting, not allocator-exact
accounting or a completed-command memory claim.

Source-owner identity forecasts reuse PublicationShape for one complete fixed
prefix and each complete mapping-pair record. Full bytes, edges, depth, optional
mapping IDs and paths remain; semantic Eq/hash and its field writer do not
change. This changes the bounded work unit without adding retained state or
raising quotas. Exact storage/depth forecasts and pre-copy refusal remain gates.

Arena import accounting separates canonical retained facts from producer work.
Opaque pure-native wrappers cache only the complete successful strict audit count;
a bounded seal pass accounts for actual local descriptors, arrays and source
facts. Existing guarded owner/import traversal and structural equality remain.
This uses the same native owners and Fx scratch utilities, adds no independent
semantic cache, and makes no workload fit claim.

Completed immutable FunctionEvaluationOwner constructors also lend private
borrowed shared-audit witnesses for their exact declared guards. The witness
adds no retained allocation, table or guard array; OwnerData headers and semantic
Eq/hash remain unchanged. Strict construction still pays full shared-body work,
including recursive owners/imports. Consumers omit only that certified empty
replay, retaining full shared facts and all storage/canonical limits. Raw-first
work stays paid; equal foreign allocations need independent admission. Existing
Arc/Allocative owners, actual encounter checks and last-guard release remain;
no donor import, public proof factory, global pool or semantic cache is added.

A private native stable-owner part reuses the existing root-row Arc and shared
publication guard. Its inline declaration adds no array allocation; header, both
handle fields and Arc/transfer peaks are forecast before copies. The unchanged
row certificate retains full key, child and source data. Stable identity writes
the complete key; actual guard sharing never selects semantics. No donor, table,
cache, global pool or source/retained-fact policy change is introduced.

Environment-descriptor collision comparison meters each visited typed field on
the same cumulative constructor-work ledger before comparison. Full label,
source-origin and ordered defining-mapping semantics remain independent of
retained wrapper/facade forecasts; foreign payloads and original owner guards
keep their complete retention admission. The private borrowed walk adds no
retained field, cache, allocation or donor dependency. Resource caps, complete
semantic writers and release boundaries remain; component work bounds do not
establish whole-workload memory fit.

Same-builder source preparation reuses bounded Fx maps and borrowed actual Arc
guards. An explicit identity-count bound prepays the complete constructor-local
memo before output clones; native validation pays real operations and preserves
the full fact-before-byte checks. Complete mapping volumes contribute to every
identity, while the immutable authority caches full validated bytes including its
actual private header. Only its exact same-builder completed-work/payment proof
omits duplicate payload payment and empty fact replay. Ordinary and foreign
allocations retain full fallback admission; source facts/equality, sealed counts
and all limits remain. Proof/memo tables and consumed output-array backings are
fully paid producer scratch and end before publication. No donor import, global
cache or new semantic identity is introduced.

## Operation-local Body comparison scratch

Independent design revision2 accepts existing fixed64KiB decoder storage reused
within one synchronous Body comparison callback. A separate Packed-only frame
and array-free dispatcher/kernel preserve actual stack nesting. Reuse pinned
safe decoder/slice APIs and immutable Arc Body ownership; retain every decode,
full comparison and actual FD/SHA/freshness/history check. No generic Alloca
arena, donor import, decoded cache, pool, dependency or semantic owner is added.
Existing291,344decode and2MiB construction reservations remain; no new allocation
or resource refund. The [owner contract](wp1225-general-repository-workspace-design.md#operation-local-body-comparison-scratch)
is validated by corrected causal RED/GREEN, actual256KiB/live64KiB frame tests,
positive original use (967initializations/89,708valid Packed ranges), exact TEMP
retirement and production Bzlmod860/Core114/native18/six closure. The
[component proof](wp1225-range-scratch-acceptance-2026-11-10.json) has independent
final acceptance and retains the initial stack failure/correction. Observed859
unclassified and final785SourceWorkDeadline prefixes both clean exactly; neither
establishes cause, CPU/speed/RSS or full completion.

## Construction-local Body encoding workspace

Independent design review accepts reuse of two bounded heap Vecs within one
Body Builder. This reuses pinned safe LZ4 slice APIs and existing native scratch
prepay, with no donor import, persistent compression table, cache, pool or new
semantic owner. Full fresh-table compression, strict decode, byte comparison,
independent Arc blocks, structural identity and canonical SHA remain required.
Headers are covered by Builder control forecasts; all dynamic overlap stays
under unchanged2MiB construction credit and the actual256KiB stack. The
[owner contract](wp1225-general-repository-workspace-design.md#construction-local-body-encoding-workspace)
requires causal real-site request-work proof, positive original use, exact
diagnostic retirement and protected native closure before acceptance.
Production Bzlmod857/Core109/native18 and six-archive closure pass; actual
original use records12,730 full codec/check calls with259 requests per buffer.
The [component proof](wp1225-body-workspace-acceptance-2026-11-10.json) records exact
TEMP retirement and positive48-byte header forecasting, with final acceptance.
Full completion, CPU/speed, RSS and activation remain unproved.

## Compact workspace body representation

Design/source/final review accepted; executed bounded component proof is in the
[compact-body receipt](wp1225-compact-body-acceptance-2026-11-09.json). The WP425 body owner reuses
existing Arc/Dupe/Allocative and SmallMap hashed lookup. Its private codec now
uses pinned safe `lz4_flex0.14.0` block APIs, superseding the predecessor's miniz
storage as recorded in the [fast-codec receipt](wp1225-fast-body-codec-acceptance-2026-11-10.json).
This is dependency/API reuse, with no copied donor code,
global pool, native authority in DICE or decoded cache. Raw Arc ownership remains
available. Packed owners group four independent 64 KiB blocks per payload.
The dense offsets follow Zabel `0795445f3`'s `core/packed_storage.zig` and
`analysis/nested_set.zig` layout principles, with Rust-owned payload groups.
Logical Eq, canonical SHA and decoded history limits stay authoritative. The
ordinary body Hash writer changes explicitly and consistently across forms;
its private construction-time Starlark value routes only the canonical pool.
Native leases cover complete encoded allocation/control storage and construction
overlap, separately from logical body facts. The
[owner contract](wp1225-general-repository-workspace-design.md#compact-immutable-workspace-bodies)
requires the actual six-archive gate and qualified original command. Offline
codec payload sums and modeled credits establish no whole-command RSS result.
Closed-realization reuse carries the privately derived canonical identity only
after full transcript equality, replacing aliases with native canonical owners.
It adds no cache or digest authority and preserves fresh FD verification; the
actual six-archive seal/reader gate passes once at12,405ms with335,539,406 peak
native credit under the original limits. Construction/decode credits and the
actual256KiB worker stack remain unchanged. The bounded corpus shows lower helper
CPU and larger storage; actual native closure, protected cases and fresh-backend
REAPI pass. The original advances through LLVM4 into partial std5 decoding but
still stops with sticky WorkDeadline and exact cleanup; completed-command
latency/RSS, full original closure and production activation remain unproved.

## Goal

Track every deliberate extraction from Slug V1 or Buck2-derived infrastructure
into V2 so useful work is preserved without importing V1 architectural debt or
Buck user semantics blindly.

## Extraction Rule

An extraction is acceptable only when it has:

- a named V2 owner stage;
- a source class, source path or test path, and exact immutable source commit;
- the Bazel source/test oracle or oracle fixture that justifies it;
- a clear import mode: copy, port, rewrite from behavior, reference-only, or
  reject;
- exact reachable V2 commit ids for landed or partially landed work;
- validation evidence after landing.

The current mixed-root `codex/slugv2` branch is treated as an extraction source
too. Importing code or fixtures from that branch into a clean-root V2 line must
record whether the import is a direct cherry-pick, a port, a rewrite from
behavior, or reference-only. Do not treat mixed-root commits as already accepted
V2 trunk work merely because they compile in the old workspace.

Buck2-derived infrastructure follows the same rule. Reuse its DICE,
starlark-rust, REAPI, interning, hashing, compact-collection, allocation, and
strong-hash primitives behind V2-owned Bazel abstractions; do not expose Buck
cells, labels, target patterns, executor configuration, or output semantics.

The clean-root remediation branch keeps the already-landed V2-only stage
artifacts from `codex/slugv2` only where the owner subplan records the oracle
fixture or Bazel source citation. V1-only source/test trees and the unwrapped
`remote_execution` source candidate are reference material through archive refs,
not active-root content.

## Immutable Source Baselines

Record a new row before consuming a later revision. Sibling checkout `HEAD`s are
convenience locations, not semantic versions.

| Source | Required baseline | Use |
|--------|-------------------|-----|
| Bazel | tag `9.2.0`, commit `8220c6198837d5c13d53fea211cf3282aa12408a` in `../bazel` | Sole parity oracle for new/acceptance fixtures. |
| Buck2 | commit `088c75c7e36805df99c3de29062baa95db700b8b` in `../buck2` | Rust architecture and selective infrastructure/query/analysis utility reuse. |
| Slug V1 | commit `e218054d4c796655939b968d90208b185decb352` via `slug-v1-archive` | Test themes, useful implementation lessons, and explicitly approved ports. |
| actiond | commit `ca39423bbd78916457f3225dcab826283c18f412` in `../actiond` | Local REAPI backend reference/testbed; no direct Slug-core integration. |
| llvm-project | no valid `HEAD` during the 2026-07-22 review | Optional future stress corpus only after the checkout is populated. |

## Workflow

1. Open the V2 owner plan and identify the exact behavior needed.
2. Inspect V1 or Buck2 source and tests, plus the Bazel oracle source/test.
3. Choose an import mode:
   - `copy`: code is infrastructure with no V1 semantic leak;
   - `port`: code is useful but names/types/path assumptions must change;
   - `rewrite from behavior`: keep tests/lessons, not implementation shape;
   - `reference-only`: external implementation or backend contract only;
   - `reject`: document why the V1 surface should not enter V2.
4. Add or update an oracle fixture before landing the extraction.
5. Record the exact source commit and the exact V2 commit or commit list. A
   branch name or prose such as "the checkpoint containing this entry" is not
   recoverable evidence.
6. Update this ledger and the owner plan with validation evidence.

## Review Checklist

Before moving an entry out of `Proposed`, answer:

- Does it contain Buck cell identity, `buck-out`, `BUCK`, `.buckconfig`, or
  direct-local assumptions?
- Does it rely on process-global state or fallback scanners?
- Which DICE key owns the semantic value in V2?
- Is a retained Buck2 utility or V1 shared-DAG primitive preferable to a new
  owned `String`, collection, recursive copy, or text-derived digest?
- Which Bazel source/test proves the behavior?
- Which command proves the extraction after landing?
- Can every source and V2 commit be recovered with `git show`, without relying
  on a movable branch name?

## Ledger

Source-path convention: `slug-v1-archive:path` explicitly names archived V1
content at `e218054d4c796655939b968d90208b185decb352`; both
`slug-v1-archive^{commit}` and `v1-archive` were verified at that commit for
this ledger baseline. Every archived V1 source, test, fixture tree, and plan
path in this ledger must carry the `slug-v1-archive:` qualifier; an unqualified
path denotes retained active-root or V2 content, never an implicit V1 fallback.
A later source revision must record its own exact commit rather than inheriting
this baseline implicitly.

| Status | V2 Stage | Source Surface | Import Mode | Oracle / Validation |
|--------|----------|------------|-------------|---------------------|
| Adopted, general build-info callbacks | Stages 4/6/7 | Existing traced collector, original Publisher slots/equality, Arc/OwnedFrozenValue, observed Source owners and cumulative ledgers | Prepay typed retained/header/runtime storage; box and consume private phases. One attempt-owned shared grant; borrowed current print/cancel/mnemonic; pure input DICE never retains evaluation. No new donor, cache, interner or replacement graph | Pinned Bazel 9.2 slices, 163 focused per view, broader 432 and default CLI/check; [receipt](wp1224-general-build-info-transform-acceptance-2026-10-18.json). Native Source A/B/A, physical revalidation, aliases, quotas and last-Weak release; Derived producer bridge, remote execution and whole-command fit remain open |
| Adopted, bounded resource callbacks | Stages 4/6/7 | Existing traced Args collector, Publisher graph/original slots, Arc/OwnedFrozenValue and cumulative ledgers | Share the existing collector/equality state; prepay typed descriptor/runtime/boxed phase storage before copying. Transfer once; consuming Cc finalization moves pending rows. No new donor, interner, cache, semantic key or scheduler | Pinned Bazel 9.2 source, 80 focused per view, broader 394, default CLI/check and three real NativeLink gates; [receipt](wp1223-general-resource-set-acceptance-2026-10-18.json). Cooperative limits and preserved layouts establish this component, not whole-command memory fit or selfhosting |
| Adopted, Slug-native bounded Host source capture | Stages2/4/5 / Core source observation | Existing SourceServiceScope/credited registry capture, Arc/Dupe and original path epoch/materializer at9294cd83fb02a125e7418c549ea5592a7a19507d | Extract one private regular reader; Registry64KiB/poll/error/counters preserved. Host reserves pinned-length Vec/header,64KiB scratch and Arc overlap, uses existing attempt/cumulative decoded caps; original epoch/IO refinement and both initial/validation scope/session ownership retained. Exact11-root ignore role shares diagnostic guard. No donor import/cache/global pool/new interner/semantic key | Independent DESIGN/prelaunch/actual FINAL,39ordinary+4synthetic+1native diagnostic, direct Core/CLI checks; [receipt](wp960-bounded-host-file-readiness-2026-10-07.json). Genuine public0.374s/conservative76880KiB advances to rules_rust_root/rust metadata. Cumulative history is not per-Arc live credit; native body Weak/freshness/private MODULE coverage/fullproducer/wholefit remain unproved. Existing scoped interning and borrowed/transferred/shared allocation policy staymandatory |
| Accepted, Slug-native Host final storage | Stages2/4/5 / Core scoped regular reader | Existing Arc/MaybeUninit initialized-prefix pattern from repository_archive_http/scoped.rs SHAc349008b at preservation baseline f850b8478; concept reuse, no donor import | WP1137 removes only Host/KnownShas intermediate Vec and final copy. Pinned-length final Arc and64KiB scratch credits precede earlier infallible allocation; charge-before-write/full-prefix/EOF/inode/current-name/scope checks precede publication. Registry original Capture/counters unchanged; returned Arc independent of temporary bank and cumulative history unchanged. Physical OOM can abort earlier; no fallible-Arc claim, allocator API, pool, interner, dependency or key | [Receipt](./wp1137-host-final-buffer-2026-10-11.json): DESIGN/SOURCE/PRE/FINAL ACCEPT; fresh59 and helper13/default production, protected36/fixture31 strictly qualified. ONE20.765s/source391/phase255.4296875MiB within256,270stable pins/361FD brackets; FIRST once passed. Current copy traffic104/104/235521B, not retained memory/savings/cause; next rustfmt Lstat only. Partial/error/cancel/Weak/exact-bank controls pass; future/whole fit and bootstrap remain open |
| Adopted | Stage 2 / Core native path transport | Retained DICE InjectedKey/worker/history, Arc/Dupe/Allocative and SmallSet at Slug baseline c151cec23f5f4628ca647c18b891546641c2975c | Reuse existing utilities; exact per-demand optional inputs, explicit mode projection and command-owned staged-demand revocation ledger. Unset injected keys reject before never-compute callback; ordinary keys/history remain intact. Equal-payload follow-up reuses only the existing penultimate DiceValidValue Arc on full same-key equality while retaining independent new version/range and unchanged invalidation; one extra equality comparison, no history search. No donor, cache/interner, GC, reset or dependency | Accepted source 3afc49f95b15a698a78bc8a84047302864ba4816; independent FINAL and DICE 17/Workspace 81/Core 140 gates plus default owner libraries/production CLI compile. Real DICE 2,048-input A/B/B/A RSS aggregate 378860/378952 KiB versus per-demand 10392/10348 KiB; control excludes shards/full-build. Actual repeated equal-byte history now has115 DICE/83 Workspace gates, default dependent/CLI compilation and isolated32x1MiB A/B/B/A mean41150 to10616KiB (74.2% lower);32 to1 payload owners after live transactions drain, zero after engine Drop, [receipt](memory-payload-reuse-2026-10-03.json). Unique payload/version history, generic reads, reported40GB attribution and linked runtime remain unbounded/unproved. Original aggregate-input evidence remains in [receipt](memory-repair-2026-10-02.json). This memory acceptance did not accept WP897 |
| Adopted | Stages 2/4/5 | Retained SmallMap/SmallSet, Arc/Weak/OnceLock, Allocative concrete keys and existing DICE cycle callbacks | WP885 uses full structural concrete-key variants and active-attempt adjacency with parent-owned pending targets; weak registry scopes only nonsemantic coordinators to accepted WP884 live-context IDs. Exact IDs protect replacement guards, existing actors compact finished history, and cycle formatting streams bounded diagnostics. No new interner, semantic cache, donor import, dependency or engine scheduler change | Pinned Bazel9.2 ModuleExtensionResolutionTest independent/self/reciprocal/mixed behavior and existing repository path/materialization source. Focused graph/callback/history/CheckingDeps/source-cycle and native immutable-path/request lifecycle gates:45 PASS, direct four-crate check, default CLI and real-root replay; independent FINAL ACCEPT. No performance or full-bootstrap claim |
| Adopted | Stage 2 | Retained DICE VersionTracker/SharedLiveTransactionCtx/CoreStateHandle and POD Copy/Dupe/Allocative | WP884 exposes existing engine/version/cache-epoch identity as an opaque copied token; small getters and private epoch Hash derive only. No new cache, registry, interner, allocation, semantic identity or scheduler change. Token retention cannot retain live computations; detector/graph activation remains coupled future work | Slug-native process-local plumbing; public sharing/version/foreign-engine/token-liveness and gated cancellation/revival tests plus protected transaction/cancellation controls and direct Loading/Analysis/Core/CLI compile. No performance, memory or bootstrap claim |
| Adopted | Stage 2 | Existing private daemon metrics BTreeMap and typed semantic DICE/source-certificate owners | WP880 replaces only service-retained reporting payloads with scalar file metadata/path records and iterator-stack scan scratch. Memory follow-up drains predecessor rows and transfers overlapping path buffers during warm scans. BTreeMap retained without new dependencies; ordering never emits semantics, no interner/global cache/hash shortcut/DICE representation change. Core explicit legacy snapshots are not reused for daemon reporting | Slug-native advisory count; metadata-only sparse payload and cold/warm real-checkout RSS gates plus genuine configured content A/B/A with forced advisory miss. Follow-up six scanner controls and direct server/CLI compile pass; scanner-only A/B/B/A mean peak262672 to133204KiB (49.3% lower), [receipt](memory-scan-followup-2026-10-02.json). No full-root, reported40GB or graph-memory claim without separately supervised evidence |
| Adopted | Stage 5 | Retained DICE, Arc/Dupe/Allocative and SmallMap utilities; existing Core bounded SHA-256 archive capture | WP790's selected-extension download request and injected owner epoch retain exact verified `Arc<[u8]>` content in DICE, with one at-most-32 MiB request per owner and selected-closure pruning/revocation. Transfer Vec and tempfile are bounded scratch; no new interner, cache, weak hash, physical path side store, or donor import. Structural request/byte equality, not a checksum-only shortcut, owns semantic identity | Pinned Bazel 9.2 path/download source and rules_rust 0.73.0 selected call; Bzlmod identity/integrity tests 5/5, Loading selected-owner tests 2/2, Core transport 4/4 and Need/accept/warm/A→B→A/deselect/abort lifecycle 1/1 passed. Fresh CLI passed path/download and stopped later at `extensions.bzl:1129` list addition. Independent design and final reviews ACCEPT; no memory-reduction or performance claim |
| Adopted | Stage 5 / Core native transport | Existing Arc/Dupe/Allocative, normal DICE/path observations, bounded content digests and last-Drop lease ownership | WP888 produces charged scoped source-tree certificates and streams64KiB into private images through actual source/materialization/session authority. Workspace64MiB descriptor reservations survive Need/result/history ownership;2GiB live regular logical disk-byte credit retires with last image Drop. Full structural content/modes/path/namespace, conservative frontier equality; no donor/cache/dependency or retained tool payload | Workspace36/36, Core22/22 including actual normal-compute/materialized writer, parallel isolation, race/cancel/last-Drop and8MiB streaming gates;39 protected pass and2 extra socket controls EPERM-blocked. Owner all-target/default CLI compile and independent FINAL ACCEPT. Complete tool runtime catalog/access attribution, quota scratch and process activation remain prerequisites; no total RSS/root-fit/bootstrap claim |
| Accepted, Slug-native Linux-test cohort | Stage 5 / Core offline immutable transport | Existing Arc/Dupe/last-Drop transport ownership and borrowed descriptor/path identity; bounded fixture held-file streaming | WP1117 extends fixed optional cohort3→4, exact per-descriptor patch selection and full Kotlin request/current-epoch admission. No donor/dependency/cache/global pool or new owned policy strings. Portable archives retain metadata rather than full Python byte buffers; exact fullSHA/identity validation and staged streamed assembly preserve original provenance. Reviewed logical I/O limits are separate from unchanged live-memory/RSS ceilings | DESIGN/original-source prerequisite/PRELAUNCH/FINAL ACCEPT; current76 Rust+31 fixture and production checks; ONE18.712s/source357/phase242.547MiB under256 crosses Kotlin immutable boundary into generated capabilities repository. Original failed preparation and parser correction preserved. No whole-producer/fit/speed claim |
| Accepted, Slug-native Linux-test exact request | Stage 5 / Core tracked repository environment | Borrowed static canonical names/descriptor4 and existing complete immutable snapshot/Arc/Dupe/interned paths | WP1120 complete CC/Path/ProgramData tuple uses qualified Swift binding; no retained field or policy String/Vec/value copy/pool/cache/key/lock/API; actual tuple48B/literal17B, Bodies304/Scope488 unchanged | [Receipt](./wp1120-observed-environment-request-2026-10-11.json): DESIGN/PRELAUNCH/FINAL ACCEPT; freshCore43+production, protected33/fixture31 strictly qualified reuse. SuppliedSome originalArc/declaredunsetNone/frontier/cutoff/retry/restoration and whole mixed rejection; first fixture42pass/1fail preserved/corrected. ONE19.734s/source366/phase245.41015625MiB under256,359brackets/195pins/18env stable; current Swift generated local-config identity captured. Request-controlled empty input is no ambient claim; original plan/body, producer/whole-fit unproved |
| Accepted, Slug-native bounded metadata | Stage 5 / Core original generated-plan diagnostic | Existing borrowed original request/ordered plan/CompactString/Arcbytes and bounded writer | WP1121 exact Swift tuple/descriptor4/definitions roles select existing diagnostic; no retained field, policy owned string, request clone or interner/cache; compiled owner80/Bodies304/Scope488 | [Receipt](./wp1121-swift-generated-plan-capture-2026-10-11.json): DESIGN/PRELAUNCH/FINAL ACCEPT; currentCore43+separate2 projection controls/production, protected33/fixture31 qualified. ONE19.739s/source366/phase245.296875MiB under256,359brackets/233pins/18env stable. Original1File BUILD5B/content1094/executabletrue/mappingNone/attrs0 metadata captured; literal/fullSpec unavailable, materialization/namespace/producer/whole fit unproved. Evidence-helper corrections preserved; no native replay |
| Accepted, Slug-native private owner | Stage 5 / Core original Swift File-only transport | Existing borrowed request/ordered plan/CompactString/Arcbytes/stack8 validator/current epoch | WP1122 exact tuple/emptyattrs/full descriptor4 and role guard uses unchanged bounded validator; no retained field, policy string/content clone/cache/interner/key/lock/API. Compiled owner80/Bodies304/Scope488 | [Receipt](./wp1122-swift-file-plan-2026-10-11.json): DESIGN/PRELAUNCH/FINAL ACCEPT; freshCore45 includes both projection controls+production, protected33/fixture31 qualified. ONE20.098s/source366/phase247.05078125MiB under256,359source brackets/217pins/18env stable; Swift File boundary crossed, next BUILD.bazel Lstat refused. No body/fullSpec/wholefit/producer completion claim; finalizer first main passed, no native replay |
| Accepted, Slug-native private metadata | Stage 5 / Core Swift current generated namespace | Existing borrowed full request/plan/current epoch and static package_marker | WP1123 only exact full-qualified root BUILD.bazel Lstat; declared-file and legitimate ancestor precedence retained. No fields/owned strings/content copies/interner/cache/API; Bodies304/Scope488 unchanged | [Receipt](./wp1123-swift-package-metadata-2026-10-11.json): DESIGN/PRELAUNCH/FINAL ACCEPT; fresh45+production, protected33/fixture31 qualified. ONE20.579s/source377/phase246.8671875MiB under256,359brackets/217pins/18env stable; prior namespace boundary crossed, genuine work20 deadline captures8 immutableSwift path-only demands. No body/CPUcause/producer/wholefit inference or native replay |
| Accepted, Slug-native private timing | Stage 5 / Core qualified source work deadline | Existing command SourceServiceScope absolute deadlines and complete borrowed backing predicate | WP1124 scalar20→26/cleanup29/native32; production constructor27/tail3/default5/8/ordinary10 and all memory/byte/source caps unchanged. No retained allocation, Bodies304/Scope488 | [Receipt](./wp1124-qualified-work-time-2026-10-11.json): DESIGN/PRELAUNCH/FINAL ACCEPT; fresh45+production, protected33/fixture31 qualified. ONE20.323s/source383/phase246.9453125MiB under256 crosses earlier work20 boundary; original Skylib collections Lstat refused. No producer/full-fit/speed inference or native replay |
| Accepted, Slug-native private source | Stage 5 / Core original Skylib collections | Existing borrowed static source table and original Host input/Arc ownership | WP1125 adds one16B static descriptor/19literalbytes:15sources/13metadata/41Needs, Bodies304/Scope488 unchanged; no owned policy strings, fields/cache/pool/interner/key/lock/API | [Receipt](./wp1125-skylib-collections-closure-2026-10-11.json): DESIGN/cohort/PRELAUNCH/FINAL ACCEPT; fresh45+production, protected33/fixture31 qualified. ONE20.802s/source390/phase254.15625MiB under256,360brackets/226pins/18env stable; collections admitted, rust/BUILD.bazel Lstat refused. Allocation readiness selected before expansion; no memory-cause/wholefit claim or replay |
| Accepted, Slug-native Linux-test traffic | Stage 5 / Core original Capture owner | Existing scope mutex/credited Capture and Arc ownership; fixed Copy POD, no donor import | WP1127 default-unarmed scalar materialized/returned counts and slice-length/capacity maxima; state48/snapshot48, Scope488→536, streamed maxreport251B. Original conversion/errors/credit/drop and production state unchanged; no retained payload/path/Arc/report String, pool or interner | [Receipt](./wp1127-capture-copy-traffic-2026-10-11.json): DESIGN/source/PRELAUNCH/FINAL ACCEPT; fresh47+production, protected33/fixture31 qualified. ONE20.652s/source390/phase254.31640625MiB under256,360brackets/233pins/18env stable;481/481copies/8120409bytes. Traffic only, retained bytes/cause/whole-fit unavailable; select root-origin scoped Arc reuse before expansion |
| Accepted, Slug-native scoped sharing | Stage 5 / Loading original root-package origin | Existing Arc/Dupe and independently owned typed root/external error carriers; leaf reuse, no donor import | WP1128 lazy invocation-local origin allocated after successful label resolution and before dispatch; exact byte-to-char spelling, one strong cache handle through driver awaits, independent errors survive its Drop. No key/value/API/global pool/interner/source grant | [Receipt](./wp1128-root-origin-sharing-2026-10-11.json): DESIGN/source/PRELAUNCH/FINAL ACCEPT; freshLoading29/Core47+qualifiedBzlmod7/fixture31, production passed. ONE20.803s/source390/phase254.77734375MiB under256,360brackets/231pins/18env stable. Actual first receipt failure preserved/corrected, no native replay. Reuse proven; frequency/savings/retained cause/whole-fit unmeasured; continue exact metadata under same caps |
| Accepted, Slug-native private metadata | Stage 5 / Core original rules-rust package marker | Existing exact-root/role predicate and borrowed static metadata table; no donor import | WP1129 adds rust/BUILD.bazel and rust/BUILD Lstat only, metadata3→5/source33 unchanged/Need69→71. Existing five-row data feeds40 mixed negatives into original both-order pointer/zero-progress/Arc/Weak controls. No owned policy String/Vec, fields/pool/interner/key/API | [Receipt](./wp1129-rust-package-marker-metadata-2026-10-11.json): DESIGN/source/PRELAUNCH/FINAL ACCEPT; fresh48+production, currentLoading29/Bzlmod7/fixture31 strictly qualified. ONE20.713s/source390/phase255.2265625MiB under256,360brackets/243pins/18env stable; originalrustBUILD.bazelLstat→FileBytes boundary. Same traffic481/481/8120409bytes; no body/whole-fit/savings claim or replay; authenticate requested original leaf before activation |
| Accepted, Slug-native private source | Stage 5 / Core original rules-rust BUILD | Existing borrowed static table/exact role plus accepted anchored Host capture/held-FD owner; no donor import | WP1130 authenticates sole564B BUILD source and appends one borrowed16B descriptor: source33→34/meta5/Need71→72. Normal Host/DICE/source/parser/error owners retained; no policy String/Vec/cache/interner/field/key/API | [Receipt](./wp1130-rust-build-source-2026-10-11.json): revised DESIGN/source/cohort/PRELAUNCH/FINAL ACCEPT; corrected fresh48+production, qualifiedLoading29/Bzlmod7/fixture31. Actual first compile E0373 preserved before Copy &str move correction. ONE20.614s/source391/phase253.94140625MiB under256,361brackets/278pins/18env; originalrust DirectoryEntries remains unadmitted. Conversion482/482/8120973B is not retained memory; no whole-fit/savings claim or replay |
| Accepted, Slug-native private directory | Stage 5 / Core original rules-rust root | Existing exact-root/role predicate and bounded scoped directory owner; no donor import | WP1131 grants only root1/rust DirectoryEntries under existing defs-import flag: source34/meta5 unchanged, Need72→73. Bounded independent names move into existing observation Arc/epoch/DICE owners; no field/String/pool/interner/key/API | [Receipt](./wp1131-rust-root-directory-2026-10-11.json): DESIGN/source/PRELAUNCH/FINAL ACCEPT; fresh52+production, qualifiedLoading29/Bzlmod7/fixture31. ONE20.692s/source391/phase255.64453125MiB under256,361brackets/314pins/18env; next originalrust/platform/BUILD.bazelLstat. First finalizer passed; no replay or whole-fit/savings/cause claim; source361/caps unchanged |
| Accepted, Slug-native private metadata | Stage 5 / Core original rules-rust platform markers | Existing borrowed metadata table/exact role and normal Host package owner; no donor import | WP1132 appends only two exact Lstat marker rows: source34/order unchanged, metadata5→7/Need73→75. No owned policy String/Vec/field/key/API/interner or new body/directory grant | [Receipt](./wp1132-rust-platform-marker-metadata-2026-10-11.json): DESIGN/source/PRE/FINAL ACCEPT, fresh52/production and qualifiedLoading29/Bzlmod7/fixture31. ONE20.753s/source391/phase255.10546875MiB under256/361brackets340pins; next originalrust/private/BUILD.bazel Lstat212B. ActualFIRST finalizer passed; source361/caps unchanged, no whole-fit/savings/cause/replay. Helperauthor327.598s/source-review225.250s and map143→169 growth examined; bounded workflow reuse selected next |
| Accepted, Slug-native Linux validation reuse | Stage 5 / fixed local probe tooling | Accepted supervisor/FD/parser leaf mechanisms and local config/checkpoint metadata; semantic string/Arc/interner owners unchanged | WP1133 shares one fullSHA-pinned supervisor with explicit current root and finite Q/L/S/H/O/E/I103 + immediate16 inputs; no predecessor union, old Core credit, global pool or Rust/production/cap change | [Receipt](./wp1133-probe-evidence-reuse-2026-10-11.json): DESIGN/source/FINAL ACCEPT; actual10 helper controls, fresh52 and strict protected36/fixture31 qualification. Unchanged54/full artifact support compile/production reuse; no native replay. First migration/long work examined; qualification2.360s/helpers0.619s/body0.346s are measurements, not workflow speedup or whole-fit claims. Future changed-Rust role/source transition remains reviewed work |
| Accepted, Slug-native private owner | Stage 5 / Core generated File-only transport | Existing borrowed complete ordered plan, interned paths and scoped Arc/current-epoch namespace | WP1118 exact Kotlin capabilities tuple and independent original descriptor3 patched binding share existing complete File-only validator. No retained field, owned policy string, request clone, cache/interner or donor addition; normal template output remains independently owned by the producer | DESIGN/PRELAUNCH/FINAL ACCEPT; current43 fresh/protected33 and fixture31 qualified reuse, unchanged compiled layout, mixed/identity/binding/namespace/Weak. ONE18.979s/source358/phase243.8125MiB under256 passes Kotlin capabilities and reaches Swift immutable boundary. Original source4259B/.079s; full producer/fit and SourceWeak lifecycle remain unproved |
| Accepted, Slug-native Linux-test cohort | Stage 5 / Core offline immutable transport | Existing fixed optional Arc/Dupe/lastDrop ownership and borrowed interned paths | WP1119 fifth exact Swift backing uses complete original typed9/patched binding and atomic present-context profile; actual Scope488/Bodies304/table680/slots40/backing56, fixed bounded increases only; unchanged source streaming/caps | [Receipt](./wp1119-swift-immutable-cohort-2026-10-11.json): original326090B archive+358B patch verified, narrow original ./MODULE fixture lookup ambiguity controls; current76Rust/31fixture+production and ONE19.711s/source366/supervisor244.640625MiB/phase245.88671875MiB under256 accepted.359full source brackets/175pins/18env stable; names-only CC/Path/ProgramData frontier captured. SourceWeakunseen vacuous; scoped retirement/live0 narrow, aborted-partial observer/census identity incomplete; producer/whole-fit unproved |
| Adopted | Stage 5 / Core native transport | Existing normal DICE, Arc/Dupe/Allocative and Workspace descriptor reservations | WP890 adds bounded source-derived ELF metadata Needs, immutable raw facts and same-open-FD streamed SHA256/proof verification. Exact regular-file selection and separate image-derived allowance retain actual workspace/materialization/session authority. Semantic record limits are independent of physical capacity/header/history credit; rejected partial fact buffers retire before publication. No new cache/interner/dependency or retained tool payload | Workspace48/48, Core image/ELF39/39 and protected39/39 pass; owner all-target/default CLI compile pass; independent FINAL ACCEPT. Full selected loader/runtime catalog, search/assets/env/access attribution and query/locked-generate remain open; no process/bootstrap/RSS claim |
| Adopted | Stage 5 / Core selected Label source | Existing normal DICE, Arc/Dupe/Allocative and Workspace descriptor reservations | WP892 shares one credited full Label origin and ordered transforms, transferring existing route ownership; normal Label/current materialization selectors feed current private image/ELF factories. New headers/capacities/normalization peaks/history retain 64MiB descriptor credit through last Drop. Semantic occurrences remain independent of physical sharing; no payload/cache/interner/dependency import | Bzlmod14/14, Loading40/40, Core84/84 and owner all-target/default CLI compile pass; independent FINAL ACCEPT covers retained credit/history, precreated capture stage, exact-request scoped reachability and full freshness. Scratch/runtime namespace/process activation remain deferred |
| Adopted | Stage 5 / Core first-process scratch source | Existing DICE, Arc/Dupe/Allocative, descriptor reservations and normal observation/materialization owners | WP893 owns ordered bounded prefix blobs/events with shared256MiB payload and64MiB descriptor credits through actual last Drop/history. Private normal lower-key evaluation and key-only native streaming retain exact Label/download provenance; mutating Need progress refreshes complete raw Core inputs before normal recomputation. No donor, cache, interner or dependency import; raw Core inputs and existing evaluator/download storage keep baseline owners | Shared23/23, Loading69/69 and Core92/92 focused/protected gates pass, including genuine immutable/download lineage, stale full frontier, cleanup, history pins and exhaustion/repair. Owner all-target/default CLI checks and independent FINAL ACCEPT pass; process/runtime namespace/quota/query-generate activation and total RSS remain deferred |
| Adopted | Stage 5 / Core selected tool sources | Existing normal DICE, Arc/Dupe/Allocative, fixed inline role arrays, credited prefix/ELF handles and shared borrowed ProofReader/parser | WP894 derives at-most3 typed roles from the genuine normal scratch checkpoint and normal Label/image/ELF producers, then retains one private key-only native source lease. Compact normal raw EpochKey/demand IDs contain no Blob-bearing request; full request/Ready/prefix equality and cold/warm current profile/service authorization remain mandatory. Existing opened Label source authority is retained once; scratch proof reads borrow Blob bytes without copying tools. New headers/capacities/merge peaks and payload/history pins retain existing256MiB/64MiB credits through actual last Drop;2GiB logical image leases remain separate. No cache/interner/dependency/donor import or fake Host/materialization authority | Root-run Shared31/31, Loading75/75 and corrected fresh Core100/100 pass, including genuine normal producers, full binding/current-writer/frontier, whole-batch pre-IO refusal, compact-key no-Blob retention, proof parser reuse and history/retirement. Default owner all-target/CLI compile and independent DESIGN/FINAL ACCEPT pass. Runtime request-root policy/catalog/namespace/backend/quota/process and actual query plus locked-generate remain deferred; no total RSS/performance/root-fit claim |
| Adopted | Stage 5 / Core configured runtime sources | Existing normal DICE, Arc/Dupe/Allocative, credited full origins/policies/frontiers and bounded source/capture services | WP895 raw policy VALUE and normal Requests/Profile preserve full ordered configuration, exact normal tool/Label/materialization identity, modes/content/frontier and current services. The compact raw key shares the existing normalized workspace Arc, allocating no new charged None path/TX. New private outside-Host factory is honest current-policy/session authority, with no baseline Host predicate widening. One factored Tools/Runtime command retains fixed64 precreated stages and one combined restored lease. Ancestors permit only Lstat; semantic occurrence caps stay distinct from shared64MiB descriptor/2GiB logical and256MiB scratch credit through actual lastDrop. No new cache/interner/dependency/donor import or tool payload copy | Shared40/40, Loading84/84, Core107/107, default owner all-target/CLI check and independent FINAL ACCEPT pass. Genuine Host/workspace/independent Label writer, same-session tool shadow, whole mixed pre-IO refusal, exact None/Some restoration, normal mixed cycle, aggregate byte/descriptor/entry boundaries and cancellation/pressure/history/lastDrop are discriminated. Full namespace/loader/access/negative facts, actual selected roots/fit, mediation/quota/backend/query+locked-generate/bootstrap and total RSS remain unproved |
| Adopted | Stage 5 / Core initial guest namespace | Existing normal DICE, Arc/Dupe/Allocative, credited sorted vectors, descriptor reservations and retained capture FDs | WP896 full RuntimeProfile-derived facts own explicit UniformLinuxV1 metadata and raw optional policy, original source mappings and full frontier/provenance. All source/scaffold occurrences count before duplicate image sharing. New lookup4352, fixed-scope/table/edge/path capacities, view owner and native8KiB directory/64KiB reader scratch reserve before allocation; lastDrop/history retain actual credits. Trusted getdents64 replaces opaque libc DIR allocation. No payload copy, cache/interner/dependency/donor or process/backend activation | DESIGN/narrow correction ACCEPT; Shared46/46, Loading94/94, Core116/116 (231 protected plus25 new) and default owner all-target/CLI checks pass. Actual source reads, restored FD lifetime, modeled errors versus sticky stale/unowned, cancellation, duplicate occurrence limits and history/lastDrop are discriminated. Independent FINAL ACCEPT; full runtime roots/loader/aliases/process/quota/backend/query-generate/bootstrap and total RSS remain unproved |
| Adopted | Stage 5 / Core issued Label data sources | Existing normal DICE, Arc/Dupe/Allocative, credited sorted vectors/fixed slots, source FDs and capture services | WP897 normal ordered Requests/Sources retain full current Label/materialization/frontier authority. Explicit regular-root image shape and private streamed leaf capture avoid parent trees; exact covered members reuse existing FDs. Occurrence limits precede physical sharing; sparse parents remain Unowned. Existing64MiB descriptor/2GiB logical/256MiB scratch services retain credits through history/clone/lastDrop. No donor/dependency/cache/interner/payload-heavy key | Accepted source75621a809ce0724a6432c28ce9ac6df841b63fc8; DESIGN/FINAL ACCEPT, Shared47/Loading105/Core129/Workspace81 (362) and default owner/CLI all-target checks pass. Normal Root/genuine immutable data read through one restored view, no sibling scan, full current identity, zero-open mixed rejection, exact reuse/caps, cancellation/tamper/Some restoration/history/pressure discriminated. [Receipt](wp897-acceptance.json); complete runtime/bootstrap and whole-build/40GB RSS attribution remain unproved |
| Adopted, Slug-native | Stage 5 / Core optional native observer | Existing Arc/Allocative owner and fixed64-word/512B atomic mapping; scalar phase scratch | Version2 fills unused tail with four checked cumulative count/wall/processCPU triples and sticky finite validity/overflow/abort/suppression flags. Transient entry tuple shares existing frame clocks; no string/history/cache/interner/lock/sourceIO. Normal driver adds only idle-drain bracket; existing keys and ownership remain | WP1091 independent DESIGN/FINAL,11 focused controls and default+feature CoreCLI checks pass. Retained Observer8/Arc24 and mapping512 unchanged; PhaseGuard48 vs explicit16B oldshape is transient scratch. One206.277MiB native shows root6.623s/321attempts,95% of measured windows; all-thread CPU, unbracketed residual and fullproducer/time/wholefit remain qualified. [Receipt](wp1091-cumulative-producer-intervals-2026-10-10.json) |
| Adopted, Slug-native | Stage5 / Loading external syntax | Existing local compact parse synopsis, DICE, Arc and Allocative owners at22fd34ebc; concept reuse, no external donor import | Private full-module/mode key shares existing bytes and moved immutable load names; retries borrow names, settled evaluator owns copies; no AST/sourceString/global pool/lock retained. Source-first current observations and exact parser/errors/evaluation remain authoritative | WP1092 DESIGN/FINAL,18 focused and production/native-profile compile gates pass. Actual metadata520B/key312B plus storage/history retention; Weak release proven. One extra cold settled parse; CPU/speed unproved. Native observed225–226MiB/256 prefix, environment Need/source252; fullproducer/wholefit open. [Receipt](wp1092-external-syntax-synopsis-2026-10-10.json) |
| Adopted, Slug-native | Stage5 / Loading root BUILD syntax | Existing external compact synopsis, Arc/Dupe/Allocative and DICE owners at3b52ddec2; concept reuse, no donor import | WP1098 private full root/mode key shares original source bytes/path and ordered load slice; parent source-first current observations remain authoritative; borrow names through child/runfiles frontier and defer evaluator Strings, no retained AST/global pool | 33 fresh focused, production and ONE native/FINAL accepted. Actual syntax832B/key40B plus shared storage/history; full-body invalidation and real graph/held-body last-drop proof. Cold success still2parses; native226.44/227.53MiB under256 observed prefix, source252/WorkDeadline remains. No speed/savings/full-fit claim. [Receipt](wp1098-root-package-syntax-reuse-2026-10-10.json) |
| Validated candidate | Stage 5 / Core progress dispatch diagnostics | Fixed request-local five-u64 recorder and Copy origin codes; no donor/import/cache/interner | Test-only initial-owner/owner-refresh/plan/data/source dispatch observations preserve normal progress and legacy hooks; no retained source text or semantic owner. Checked sticky overflow marks counts invalid | Eight baseline and ten candidate exact gates; normal caller exercises initial-owner/plan/source routes with restoration and changed-owner refusal, other routes source/unit-only. Recorder layout <=48B; no performance, timeout-cause or actual-source-fit claim. [Receipt](wp899-progress-origins-2026-10-06.json) |
| Validated candidate | Stage 5 / Core diagnostic accounting | Existing Arc/Dupe/Allocative, same-bank AtomicUsize and normal DICE/error owners | WP899 adds one lifetime admitted-reservation maximum and finite inline selected refusal facts (cause<=64B, ordered16-tag summary<=128B). Full failed RegistryFile Eq includes cause; owner failures remain transient. Existing Debug/messages, success/Need/keys/dependencies, primary/generation/Scope postcheck precedence remain. No donor/dependency/key/cache/side trace, payload copy or extra IO | Independent component FINAL ACCEPT; Workspace87/Shared70/Loading117 and226 unique Core gates pass (preserved224 plus corrected2, not a single226-pass batch); default5crate all-target check passes. Natural local ELOOP→owner→Core and fresh changed-policy repair/restoration/actual clone read/engine/scope/credit lastDrop prove association. [Checkpoint](wp899-typed-accounting-checkpoint-2026-10-03.json). Metric is settled reservation credit, not heap/RSS. Optional Linux cfgtest registry association uses precharged fixed256-row metadata and allowance-sized slab (Default128/2MiB, explicit actual-root256/4MiB), with harness Arc and Scope OnceLock Weak; storage drops before credit, exact URL/route/Local OS bytes, no semantic cache/donor/normalization. Independent FINAL and34 unique gates (33 preserved+1 strengthened), default Core+CLI check, [checkpoint](wp899-registry-association-checkpoint-2026-10-03.json). Global6 proves101 distinct/0repeat in that refused run; selected leaf identity remains unknown. Optional Linux cfgtest timeout provenance retains one fixed Scope POD under the original first-poison mutex, charged alongside enlarged association headers in the same16MiB bank. WP1090 adds optional8B caller owner/line from transient borrowed compiler metadata, with no retained Location/String/path; test origin20/state24/snapshot24 bytes, production layout unchanged. Forty relevant controls and one207.941MiB native identify diagnostic validate_source_progress:296 as first detector; preceding CPU/time/wholefit remain open and two unchanged socket fixtures are unproved. [Receipt](wp1090-first-deadline-caller-2026-10-10.json). Exact installed Weak-pointer lastDrop clears/disarms before credit release; no new trace/cache/donor or semantic timeout change. Current43 unique controls are42 preserved+1 real15s TLS Step normal-owner gate; direct Common controls stay separate from the coincident outer-clock failure. Default Core+CLI check and independent FINAL are recorded in [checkpoint](wp899-timeout-provenance-checkpoint-2026-10-03.json). The bounded profile amendment preserves all other ceilings, same16MiB bank and first-poison/lifetime ownership; fresh44/44 controls, default Core+CLI check and independent FINAL are recorded in [receipt](wp899-bounded-registry-profile-2026-10-03.json). Scoped selected-download transfer now precharges one stdArc payload+header and64KiB scratch, safely initializes exact slots and verifies EOF/length/SHA before publication; old unscoped bytes and verified-download/DICE owners stay unchanged. Operation-local credit retires at transfer return; this does not account all retained download memory. Separate fallible Vec stage is removed; native Arc remains infallible. Baseline10MiB BufferLimit and candidate success,55 unique controls/defaultcheck/three FINALs in [receipt](wp899-single-payload-transfer-2026-10-03.json). Optional Linux cfgtest buffer provenance adds one fixed charged POD under the original Scope first-poison mutex; finite named reservation/explicit-bound facts snapshot atomically with counters/timeout and clear on exact Weak lastDrop before credit release. Existing errors/limits/default behavior stay; no cache/donor/payload retention or selected-leaf claim. Fresh62/62, default Core+CLI and three FINALs in [receipt](wp899-buffer-provenance-2026-10-03.json). Following proved actual SelectedPayload credit refusal, explicit Linux-test actual profile uses40MiB to admit existing32MiB payload plus recorder/scratch; Default16 and production/non-Linux maximum16 stay. No storage/owner/allocator/donor change. Fresh63/63 includes normal32MiB capture/transfer with exactcredit/deletion/clone/lastDrop, while old10MiB duplicate-copy fixture stays16MiB; default Core+CLI/three FINALs in [receipt](wp899-payload-bank-profile-2026-10-04.json). No new actualRoot replay/fit, linkedCLI, fullWP899 or historical40GB claim |
| Proposed | Stage 5 / Core native transport | Existing Arc/Dupe/Allocative, compact deterministic maps/slices, observed content digests and lease/cancel mechanics | WP887 semantic process certificates and last-Drop payload/descriptor history credits remain proposed. WP889 conditionally selects native keeper/private tmpfs, max2 retained128MiB leases/4096 inodes including root, finite ptrace mediator and sealed RO code at original spelling through the full run. Keeper/root/slot survive drain/capture/reap; failed cleanup quarantines authority. WP890 bounded ELF facts are a prerequisite. WP891 proposes typed Label lineage and ordered scratch/tool checkpoints, raw request runtime scope policy and normal observed namespace source facts; sealed actual opaque loader performs search, with every exposed outcome owned and unowned access sticky-invalid. No donor runtime/cache/interner/dependency | Independent WP889/WP891 source-design FINAL ACCEPT only. WP891 source/structure checks pass; actual roots/profile/facets remain required. Actual namespace/mount/root-FD diagnostics succeed, both tracing routes EPERM, seed EOVERFLOW skips quota/data gates. Mapped identity, permitted complete all-writer tracing, actual selected runtime policy/source roots and complete namespace facets/catalog, overlay-visible capture, hard quota/history/lifecycle and genuine query/locked-generate gates remain required; tmpfs pages are not total RSS. No activation/root-fit/bootstrap claim |
| Adopted | Stage 5 | Existing Arc/Dupe/Allocative repository-environment snapshot, normalized host paths, SmallMap invocation scratch and DICE path observations | WP795 adds one workspace-scoped injected full-snapshot key with structural equality and redacted Debug for eager `ctx.os.environ`; selected path.exists uses observed path resolution and merged epoch. The key shares the immutable request Arc, and bounded prepared path entries release with the invocation. No new interner, cache, physical path side store or donor import | Pinned Bazel 9.2 path/exists source; Bzlmod 1/1, Core host-input 4/4, Loading selected-owner 59/59 and direct path 1/1 pass, including A→B→A and unsupported symlink terminals. Fresh root smoke stops earlier at generated `slug_crates` Label or rules_shell `which`; archive reachability deferred. Independent design and final reviews ACCEPT; no performance or memory-reduction claim |
| Historical, superseded by general build-info callbacks above | Stage 6 | Existing Arc/Dupe/Allocative action handles, structural artifact/root owners, SmallMap declarations and configured-node publication | WP778 retained finite authenticated C++ build-info recipes with status/template roles and rooted outputs in one shared immutable spec. Orthogonal Ordinary/Constant metadata participates in output Eq/Hash/Ord and full declaration retention. Authentication/path/return-normalization buffers are phase scratch; no callback Value, heap, new DICE key, cache, interner or donor import is retained | Pinned construction source and unchanged installed rule/helper proof; ordered actions/groups and deduplicated inputs, metadata and full structural identity, atomic conflicts, bare genuine Info lowering and pre-execution/raw-projection refusals. 120 focused tests, CLI check and independent review pass. No rendering, status-byte production, full-toolchain or performance claim |
| Adopted | Stages 3/6 | Existing normalized Arc-backed workspace path, Arc/Dupe/Allocative and DICE ownership | WP777 retains two workspace/role status descriptors under one pure workspace-only DICE key. BuildAPI adds an acyclic workspace dependency to preserve validated OS-native identity; ctx and published File/root handles share immutable ownership. No IO, runtime bytes, new lock/cache/interner or donor import | Pinned File metadata/projections; actual DICE sharing and normalized/non-Unicode workspace discrimination; main/external target/exec publication, A/B/A, teardown/freeze/GC, and pre-execution/materialization refusals. No performance or memory-reduction claim; runtime status production remains deferred |
| Proposed | Stage 2 | Retained Buck2-derived DICE runtime: `dice/dice/src/transaction.rs`, `dice/dice/src/api/computations.rs`, `dice/dice/src/api/key.rs` | Adopt behind the V2 runtime wrapper; expose no Buck cells or labels | Generate and check in the `simple-rule-action` and `load-invalidation` Bazel expectations first; then prove a real transaction and same-daemon recomputation |
| Proposed | Stage 2 | Retained Buck2-derived Starlark runtime: `starlark-rust/starlark/src/eval.rs`, `starlark-rust/starlark/src/eval/runtime/evaluator.rs`, `starlark-rust/starlark/src/eval/runtime/file_loader.rs` | Adopt the evaluator/compiler runtime only; Stages 4 and 5 own Bazel loading and globals | Generate the `simple-rule-action` Bazel expectation first; then prove the V2 runtime invokes `Evaluator::eval_module` |
| Adopted, Slug-native | Stage 5 / Core archive extraction | Existing phase-local selected BCR namespace | Replace incremental HashMap descendant scans with one BTreeMap and exact slash-prefix first-key range using257B stack scratch. Same declared keys/kinds/error precedence and symlink vector; no secondary index, new retained path identity or donor. Mutable sorted lookup is required; immutable SortedMap/SortedVec insertion and SmallMap scans retain quadratic work, while implicit-parent hashing adds up to31 owned prefixes per entry | Fresh20 ordinary+2 audited ignored controls, exact4493-row Bazel manifest, Core/CLI compile and three FINALs; matched4096-sibling A/B/B/A yielded keys8386560/0/0/8386560 excludes internal tree comparisons. Receipt `wp899-archive-namespace-2026-10-05.json`; tree overhead/infallible allocation remain, no timing/memory/global17cause/source-fit claim |
| Adopted, Slug-native | Stages 2 / 4 / 6 | Existing vendored Starlark `allocator/alloc/{allocator,per_thread,chain}.rs` | Adapt preferred fresh chunk growth from cached chain depth to safely saturated trimmed filled bytes, power-of-two rounding and existing preferred2GiB maximum. Preserve cache-first selection, immediate-size minimum, alignment, refcounts, freeze/clone/drop/TLS lifetime and public accounting. No donor import, new retained state or cache | Fresh17 owner controls including overflow arithmetic and retained donor heaps; matched-profile fixed A/B/B/A final requests16MiB/8192B/8192B/16MiB and normal0; same31strings/sealed4608B/worker retirement, Core/library/defaultCLI compilation and three FINALs. Compact receipt `wp899-starlark-byte-growth-2026-10-04.json`; no physical ratio, timing, historical owner or actual-source-fit claim |
| Adopted, Slug-native split/rsplit input reuse | Stages 2 / 4 | Existing vendored Starlark StringValue, borrowed split helpers/iterators, Vec and list allocator | Equal-length source substring returns whole input through method-local final allocation mapping; partial strings allocate independently. Splitting choices/Vec capacity/order/reversal/byte count/UTF-8/maxsplit/parameters/errors remain; Vec and AllocList share allocation machinery. No extra search/global helper/API/interner/cache/key/unsafe/dependency/retained representation or donor import | Three DESIGNs/FINALs accept exact owner/archived-method proof and 366-line sibling; identical baseline two semantic/lifecycle passes/one sharing failure, candidate 14/14, 77,750 comparisons per variant, six equal errors, 42 candidate sharing probes, GC/frozen/module-drop/list mutation/speculative/protected controls and default Loading/Core/CLI/hygiene pass. [Receipt](wp899-split-input-reuse-2026-10-05.json). Two 131,072-byte measured pointers false to true, public arena [270272,540608] to zero. Lists/scratch/partial copies remain; fixture accounting only, no exact allocator/general capacity/aggregate/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native ASCII capitalize/title input reuse | Stages 2 / 4 | Existing vendored Starlark StringValue, native case loops and heap allocation | Extend lower/upper reuse with exact ASCII absolute-first-position capitalize and alphabetic-word-boundary title guards. Changed ASCII and every non-ASCII input retain original character loops and final allocation; types/arity/errors/speculative/GC/freeze/interner stay. No helper/API/interner/cache/key/unsafe/dependency/retained representation or donor import | Three DESIGNs/FINALs, exact owner/archived loop proof, same extended sibling baseline two semantic passes/one new sharing failure, candidate 11/11, 74,898 comparisons per variant, eight equal errors, retained mutable/frozen/functions and splitlines protected controls; default Loading/Core/CLI and hygiene pass. Existing sibling 188 to 295 lines, reviewed. [Receipt](wp899-ascii-title-case-reuse-2026-10-05.json). Both new 98,304-byte fixtures share, lower/upper unchanged; public growth [0,0,409536,0] to [0,0,0,0] includes baseline title copy in existing arena. Only unchanged ASCII skips String construction; fixture accounting, no exact allocator/capacity/aggregate/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native splitlines input reuse | Stages 2 / 4 | Existing vendored Starlark StringValue, list return and heap allocation | Reuse complete nonempty input only when no CR/LF delimiter has pushed a line; empty input, delimiter/CRLF/keepends, errors, list type/order, every split-line allocation and result Vec/list remain. No added scan/helper/API/interner/cache/key/unsafe/dependency/retained representation or donor import; archive loop baseline-identical | Three DESIGNs/FINALs accept exact source proof and reviewed 252-line sibling; same-test baseline two semantic passes/one sharing failure, candidate 11/11, 5,602 character comparisons per variant, four byte-identical errors, list mutation/type, explicit GC/frozen/module-drop/speculative and protected controls, default Loading/Core/CLI checks and hygiene pass. [Receipt](wp899-splitlines-input-reuse-2026-10-05.json). Four ASCII 102,400-byte/Unicode 86,016-byte cases share; public heap growth [212928,425920,0,851904] to [0,0,0,0], including baseline zero despite copy. List allocation remains; fixture arena accounting only, no exact allocator/capacity/aggregate/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native ASCII case input reuse | Stages 2 / 4 | Existing vendored Starlark StringValue, native case methods and heap allocation | Return existing typed value only for unchanged ASCII lower()/upper(); every changed ASCII/non-ASCII input keeps original conversion and allocation. Public type/arity, annotations, interning, tracing/freezing and final ownership unchanged. No helper/API/interner/cache/key/unsafe/dependency/retained representation or donor import | Three DESIGNs/FINALs; identical corrected baseline two semantic passes/one intended sharing failure, candidate 8/8, 32,768 ASCII comparisons, Unicode and four equal error records, explicit GC/frozen/module-drop and protected controls, default Loading/Core/CLI checks. Preserved test-only E0597/escaped-repr corrections, fresh artifacts/preflights and hygiene pass. [Receipt](wp899-ascii-case-reuse-2026-10-05.json). Both 98,304-byte fixtures share inputs; observed public heap growth 204,736/409,536 to 0/0. Fixed arena accounting only; no allocator/capacity/aggregate/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native manifest scratch | Stages 4 / 5 | Existing canonical-label owners, Buck2-derived SmallSets and frozen loading modules | Seven temporary set inserts borrow existing full labels across manifest construction, package fingerprint/direct roots/call sources and lifetime closure. Explicit scratch drop ends root borrow before transfer. Derived Eq/Hash/mapping ID, first-seen order, set capacities, all final clones/frozen handles and fingerprint implementation unchanged. No new helper/API/interner/cache/key/unsafe/dependency/retained representation or donor import | Three DESIGNs/FINALs; entire source proof plus identical new baseline 3/3 and candidate 8/8 as 6 lib + 2 BUILD, protected injected DICE recursive/A/B/A and lexical/defining Label owners; default Loading/Core/CLI checks pass. Diamonds/independent equal owners/conflicting metadata/root/empty/mapping-ID identity/fingerprint projection/owned output and retained heap after drop controls pass. Initial E0505 compile preserved, fresh corrected build/exact preflight proves explicit drop. [Receipt](wp899-manifest-label-borrow-2026-10-05.json). Seven scratch clone-site removal only; final clones/set metadata remain, no allocator/quantified memory/capacity/aggregate/peak/RSS/speed/source-fit claim. WP1145 also borrows Host temporary raw load spellings and retains an independently owned frozen closure before dropping scratch; no key escapes or new pool. Fresh Loading30/Core59, qualified Q7/fixture31, default production and13 controls pass; ONE captured prefix peaks255.238MiB/256MiB. Source graph final-owner retirement, quantified savings and future fit remain unproved. [Receipt](wp1145-host-load-key-borrowing-2026-10-11.json) |
| Adopted, Slug-native loading Label scratch | Stages 4 / 5 | Existing canonical Label owners, collectors and Buck2-derived Heap::alloc_str_concat | Both canonical collectors write Display directly; external workspace_root concatenates into final heap storage. Root empty constant, separate str/repr framing and all other parsing/mapping/hash/equality code unchanged. Leaf reuse of existing helper; no donor import/new API/helper/interner/cache/key/unsafe/dependency/retained representation | Three DESIGNs/FINALs; exact source comparison removes two to_string temporary sites and one format temporary site. Same new controls baseline 2/2/candidate 2/2; candidate 7/7 including ABI/mapping/frozen/pass-through, default Loading/Core/CLI alltargets pass. Long/Unicode/root/empty package/prefixed output and Label/repository/module drop/freeze ownership controls pass. [Receipt](wp899-starlark-label-render-2026-10-05.json). Collector growth/final owned strings remain; no allocator-count, quantified memory/capacity/aggregate/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native compiler list element ownership | Stages 2 / 4 | Existing ExprCompiled/IrSpanned/ExprShortList, fixed boxed Symbol text and frozen list constants | Private add preserves both exact short-list guards/1000 limits, then local conversion moves owned List elements or uses unchanged constant conversion. Original chain/collect, element/generated-constant spans, frozen handles, rejected operands and prior bin_op constant folding remain. No new helper/API/interner/cache/key/unsafe/dependency/representation or donor | Three DESIGNs/FINALs; corrected same-test baseline 2 semantic passes/1 pointer failure, candidate 12/12 and default Loading/Core/CLI alltargets. Fifteen buffers transfer across four routes, four 1000-boundary combinations/eight rejection cases, exact IR/spans/frozen/effects/mutation/GC/source-drop and four equal diagnostics pass. Existing golden failure independently baseline-reproduced; five stale call-site spans manually corrected, bytecode otherwise unchanged. [Receipt](wp899-list-add-arg-move-2026-10-06.json). One deep-clone conversion bypassed; output collect/constants/final owners remain. Output/nested Vec capacity caveat; no allocator/aggregate/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native compiler type equality argument ownership | Stages 2 / 4 | Existing ExprCompiled/CallCompiled/ArgsCompiledValue, fixed boxed Symbol text and frozen type-name handle | Private try_eval_type_is consumes the guarded owned Call and pops its proven sole expression into unchanged type_is; exact guards/evaluation order/span merge and rejected operands remain. equals constant/original/reversed/ordered fallback stays. No new helper/public API/interner/cache/key/unsafe/dependency/representation or donor | Three DESIGNs/FINALs; identical baseline 2 semantic passes/1 pointer failure, candidate 19/19 and default Loading/Core/CLI alltargets. Three Symbol buffers transfer per orientation (15,384 content bytes each), ten helper/full-caller rejection cases, exact IR/spans/frozen-name/effects/GC/source-drop and five equal diagnostics pass. [Receipt](wp899-type-equality-arg-move-2026-10-05.json). One scratch clone removed; helper/final owners remain and generic IR Vec spare capacity may survive. No unchanged capacity, reduced total retained/aggregate memory, allocator/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native compiler terminal argument ownership | Stages 2 / 4 | Existing CallCompiled/ArgsCompiledValue/ExprCompiled, fixed boxed Symbol text, frozen metadata and interner | Private type-is/format helpers pop the sole owned expression only after all existing admission checks; Some immediately returns, None preserves all args/pointers. Optimizer order/helpers/spans/prefix-suffix interning/foreign frozen references/fallback remain. No new helper/public API/interner/cache/key/unsafe/dependency/representation or donor | Three DESIGNs/FINALs; identical baseline 2 semantic passes/1 pointer failure, candidate 16/16 and default Loading/Core/CLI alltargets. Three Symbol buffers transfer per route (15,384 content bytes each), seventeen helper rejection checks, exact IR/spans/interner/frozen/effects/GC/source-drop and five equal diagnostics pass. [Receipt](wp899-terminal-call-arg-move-2026-10-05.json). Two scratch clones removed; helper/final allocations remain and generic IR Vec spare capacity may survive. No unchanged capacity, reduced total retained/aggregate memory, allocator/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native compiler builtin argument ownership | Stages 2 / 4 | Existing CallCompiled/ArgsCompiledValue/ExprCompiled, fixed boxed Symbol text and frozen owners | Existing len/type guards admit a sole positional argument then consume it instead of deep-cloning. Optimizer order, unchanged helpers/folding/spans/fallback and final ownership stay. No helper/API/interner/cache/key/unsafe/dependency/retained representation or donor | Three DESIGNs/FINALs; corrected same-test baseline 2 semantic passes/1 pointer failure, candidate 15/15 and default Loading/Core/CLI alltargets. Three Symbol buffers transfer per route (15,384 content bytes each), twelve negative shapes, exact IR/spans/effects/GC/frozen/source-drop and seven equal diagnostics pass. Initial message expectation correction preserved with original hash proof. [Receipt](wp899-builtin-arg-move-2026-10-05.json). Two scratch deep-clone sites removed; helper allocations remain and generic IR Vec spare capacity may survive. No unchanged capacity, reduced total retained/aggregate memory, allocator/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native compiler double-not ownership | Stages 2 / 4 | Existing ExprCompiled/IrSpanned, fixed boxed Symbol text and frozen owners | Guarded double-not branch consumes its already-owned inner expression instead of deep-cloning then dropping it. Existing boolean guard, tree/spans, constant truthiness/fallback and frozen ownership stay. No helper/API/interner/cache/key/unsafe/dependency/retained representation or donor | Three DESIGNs/FINALs; identical baseline 2 semantic passes/1 pointer failure, candidate 13/13 and default Loading/Core/CLI alltargets. Three Symbol buffers transfer (15,384 content bytes), exact guard/spans/effects/order/GC/frozen/source-drop and two equal diagnostics pass. [Receipt](wp899-double-not-move-2026-10-05.json). One scratch deep-clone removed; generic IR Vec spare capacity may remain where clone discarded it. No unchanged capacity, reduced total retained/aggregate memory, allocator/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native compiler receiver ownership | Stages 2 / 4 | Existing CallCompiled/IrSpanned/ExprCompiled, fixed boxed Symbol text and frozen owners | Method branch consumes already-owned receiver into unchanged new_method instead of deep-cloning then dropping original. All preceding optimizer probes, spans/arguments/fallback and frozen ownership stay; outer field clones remain. No helper/API/interner/cache/key/unsafe/dependency/retained representation or donor | Three DESIGNs/FINALs; same-test baseline 2 semantic passes/1 pointer failure; candidate 3 nested Symbol buffers transferred (15,384 content bytes), exact IR/span/args/order/errors/frozen/GC/fallback pass. Fifteen unique controls as 14 preserved + 1 reviewed stale method-golden span correction reproduced on fresh source-matched baseline; restored artifact hash identical, default Loading/Core/CLI alltargets pass. [Receipt](wp899-method-receiver-move-2026-10-05.json). Receiver clone removal only; generic IR Vec spare capacity may remain where clone discarded it. No unchanged general capacity, reduced total retained/aggregate memory, allocator/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native label formatting scratch | Stage 3 | Existing ApparentLabel/ApparentRepoName String owners and fmt::Display | Nonroot repo writes directly from its owner; root omits @ before unchanged package/target formatting. No helper/API/interner/cache/key/unsafe/dependency/retained representation or donor; identity/parse/mapping/hash/order/serialize untouched | Three DESIGNs/FINALs; identical baseline 2 semantic passes/1 pointer failure, candidate 10 controls as 3+4+3 and default Loading/Core/CLI alltargets pass. Long 20,491-byte repo sink span shares original owner; root/nonroot/Unicode target/flags, retained final output and every ASCII byte-budget error/no-later-write control pass. [Receipt](wp899-apparent-label-display-borrow-2026-10-05.json). One temporary nonroot repository String removed; input/parser/final storage remain. No aggregate capacity/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native File scratch borrowing | Stage 7 | Existing CanonicalLabel target, Arc-owned ActionOutput path, static WorkspaceStatus path and final Starlark string owners | Private path preserves AnalysisArtifact Cow; basename reads owner suffix directly. Source prefix/target projection, original Owned full paths, synchronous Display/heap copying, all neighboring fields/type/identity/frozen owners remain. No public API/new interner/cache/key/DICE/unsafe/dependency/donor or path admission/layout change | Three DESIGNs/FINALs and narrow coverage FINALs; identical 171-line tests, corrected baseline five semantic/protected passes/one intended pointer failure, candidate 6/6. Thirteen artifacts, paths 0→9/basenames 0→13 source pointers, 78 retained fields/type/hash and six equal full errors; four existing root/status controls/default Core/CLI. [Receipt](wp899-file-path-borrow-2026-10-06.json). Initial E0432 import and coverage qualification preserved. File/Directory/Symlink runtime fixtures; RunfilesTree source proof only. Temporary copying/formatting bypass/fixed pointers only; final heap copies remain, allocation-failure sequencing excluded, no allocator/count/quantified memory/aggregate/peak/RSS/speed/source-fit/widened parity claim |
| Adopted, Slug-native module metadata scratch bypass | Stage 7 | Existing PackageRecorder CompactString fields and Starlark heap/frozen owners; WP834 metadata producers/routes unchanged | Four private BUILD/native getters allocate existing borrowed name/version bytes directly into heap StringValue. Lookup/caller/metadata priority, string type/argument binding/exposure and independent final bytes remain. No producer/admission/route/invalidation/key/DICE/identity/unsafe/dependency/donor or new API/helper/cache/interner | Three DESIGNs/FINALs; identical 170-line tests, baseline/candidate 5/5, thirty fields across five raw fixtures/three exposures with exact bytes/type/hash and retained values after recorder/evaluator/frozen module/source drops, twenty-eight equal full errors, three existing synthetic calling-BUILD/apparent/canonical/root/A/B/A/context controls, default Core/CLI. [Receipt](wp899-module-metadata-direct-2026-10-06.json). Failed selector namespace invocation and correction preserved; same baseline artifact reused, no source/test changes. Four source temporary-String construction sites only; final heap copies remain, allocation-failure sequencing excluded, no allocator/count/quantified memory/aggregate/peak/RSS/speed/source-fit/widened parity/admission claim |
| Adopted, Slug-native C++ mode scratch bypass | Stage 7 | Existing retained Cpp projection and Starlark heap/frozen string owners | Private getter calls existing heap.alloc_str directly over the same enum member, returning StringValue through its pass-through adapter; caller check/projection error and public string type/arity/final owned bytes remain. No interner/helper/API/cache/key/DICE/identity/unsafe/dependency/donor | Three DESIGNs/FINALs; identical baseline/candidate 4/4, single 86-line actual-call test for all three modes/nine equal complete errors and results held after source bindings/evaluator/context/frozen module drops; default Core/CLI. [Receipt](wp899-cpp-mode-direct-2026-10-06.json). Initial module-level fixture failure and function-wrapper correction preserved. One tiny source temporary-String bypass only; final heap copy remains, allocation-failure/OOM sequencing excluded, no allocator/count/quantified memory/aggregate/peak/RSS/speed/source-fit/widened parity claim |
| Adopted, Slug-native glob copy scheduling | Stage 7 | Existing PackageListing/GlobSpec owners and String results | Existing exclusions filter original bytes before candidate copy; original include flags and include/exclude/final error order, escaping/UTF16 sort/dedup and independent result owners stay. No helper/API/interner/cache/key/DICE/identity/unsafe/dependency/donor or observed-host/matcher change | Three DESIGNs/FINALs; identical corrected 217-line baseline one semantic pass/one capacity failure and candidate 12/12, 432 full Results/180 equal errors, fixed128-path empty Vec capacity128→0, unchanged source buffers/retained mixed output/default Query/Core/CLI. [Receipt](wp899-glob-exclude-before-copy-2026-10-06.json). Original E0433/r2 UTF8-length fixture failures/narrow corrections preserved. Vec storage/capacity may shrink; earlier matcher work can increase on error routes. Allocation-machinery failure/panic sequencing including earlier matcher capacity overflow excluded beyond OOM; no arbitrary-size/platform order or allocator/count/quantified payload/aggregate/peak/RSS/speed/source-fit/widened parity claim |
| Adopted, Slug-native direct repetition | Stage 7 | Existing StarlarkStr mul/rmul and heap.alloc_str_concat | Name original capacity after unchanged i32 unpack; l==2 and capacity<=isizeMAX copies twice directly into final owned heap. Original other-count/capacity-overflow fallback, bytecount/hash/empty constant/u32 check/tracing/freezing remain. No helper/API/interner/cache/key/DICE/identity/unsafe/dependency/retained representation/donor | Three DESIGNs/FINALs; identical 180-line baseline 2/2 and candidate 8/8, 5,460 compiled left/right bytes/type/hash comparisons, fourteen equal raw errors, four large owned outputs, explicit GC/frozen constants/functions after source drops, default Loading/Core/CLI. [Receipt](wp899-string-repeat-two-direct-2026-10-06.json). No corrections/assets/goldens. Source scratch construction/copy bypass only; final heap copies remain, no allocator/count/quantified payload/aggregate/peak/RSS/speed/source-fit or widened parity claim; allocation/OOM sequencing excluded |
| Adopted, Slug-native suite-tag scratch | Stage 4 | Existing TestTargetInfo Arc tag owners and ordered SmallSet | Private split_test_tags borrows ordinary/prefix suffix str instead of three alternative copies; include_test projects exact bytes. Hash/dedup/first order, prefix/manual/empty/conflict/tag/size rules and excluded-first short circuit stay. Unchanged boxed Send caller retains immutable suite Arc across awaits; references never escape, nested/final owners stay. No helper/API/interner/cache/key/DICE/identity/unsafe/dependency/retained representation/donor | Three DESIGNs/FINALs; identical 167-line baseline one semantic pass/one pointer failure plus three integrations, candidate 5/5; 123 exact first-source pointers on linear/indexed sets with unchanged source buffers, 6,669 filtering comparisons/fourteen explicit edges, twenty-one existing oracle rows/strict policy/suite-edge controls, default Core/CLI. [Receipt](wp899-query-suite-tag-borrow-2026-10-06.json). Protected fixture provenance unchanged, no corrections/assets/goldens. Async suspension/cancel safety is source/type proof only. Three alternative scratch copy sites bypass; set metadata/storage/capacity may change, no allocator/count/quantified payload/retained/aggregate/peak/RSS/speed/source-fit or widened parity claim |
| Adopted, Slug-native equal replacement reuse | Stage 7 | Existing Rust Starlark immutable StringValue and heap/tracing/freezing | Three-line old==new whole-input guard strictly after count validation; generated decoding/error priority and every different-text fallback byte stay. No helper/API/interner/cache/key/DICE/identity/unsafe/dependency/retained representation/donor | Three DESIGNs/FINALs; identical corrected 261-line baseline two semantic passes/one sharing failure and candidate 10/10, 16,374 Rust replacen comparisons, ten equal full diagnostics, four large independent-pattern sharing/zero arena fixtures, GC/frozen outputs/functions after source drops, default Loading/Core/CLI. [Receipt](wp899-replace-equal-input-reuse-2026-10-06.json). Original E0597/r2 None and arena isolation fixture corrections/failures preserved. Fixed public arena observations/source bypass proof only; no allocator/count/padded payload/aggregate/peak/RSS/speed/source-fit or widened parity claim; OOM sequencing excluded |
| Adopted, Slug-native cquery lexical scratch | Stage 4 | Existing QueryExpression AST name owners and SmallSet/SmallMap | Private validator lifetime borrows immutable root AST names into existing temporary set; str/CompactString byte Hash/Eq/Equivalent and occupied first-key retention preserve scope identity. Value-before-binding, shadow detection, body result, conditional removal/error cleanup, recursion and public early guards remain. No helper/API/interner/cache/key/DICE/identity/unsafe/dependency/retained representation/donor | Three DESIGNs/FINALs; same corrected 193-line baseline 2/2 and candidate 7/7, twenty-six cases with one/forty seeds covering indexed lookup, exact seed order/membership/heap pointers and unchanged AST names, fourteen direct/two compact public equal errors, long exact spans/retained 5,154-byte clone, Core/CLI checks. [Receipt](wp899-query-binding-name-borrow-2026-10-06.json). Original baseline inline seed pointer/Unicode quote fixture failures and narrow corrections preserved. One per-Let scratch clone site bypass; set metadata/storage/capacity may change, no allocator/count/quantified memory/aggregate/peak/RSS/speed/source-fit or widened parity claim |
| Adopted, Slug-native query integer scratch | Stage 4 | Existing QueryExpression u64/CompactString AST and owned diagnostic values | Private java_integer_literal converts u64 via same-range i32 TryFrom with original decimal error constructor only on failure; original TargetLiteral str parse borrows and clones only failure. Signed/range/raw error capacities, fallback Display/compact/parse including numeric displays, AST owners, normal validators/configured specs/generic depth/count/deps order/spans remain. No helper/API/interner/cache/key/DICE/identity/unsafe/dependency/retained representation/donor | Three DESIGNs/FINALs; extended same200-line baseline 2/2 and candidate 8/8 with six protected wrapper/integer/validator controls; 2,054 numeric/21 literal/four fallback/two numeric displays, nineteen raw/seventeen public equal errors/capacities/spans and two47,104-byte tight/spare retained clones, Core/CLI checks. [Receipt](wp899-query-integer-scratch-2026-10-06.json). Original191-line baseline/hash and additive nine-line preimplementation fallback extension preserved. Source-proof bypass of two successful scratch sites only; invalid/fallback/final/AST storage stays, no pointer/allocator/count/quantified memory/aggregate/peak/RSS/speed/source-fit or widened parity claim |
| Adopted, Slug-native query diagnostic scratch | Stage 4 | Existing borrowed-span query parser, source str and final String/CompactString owners | Nested negative-context scan_token returns exact source slices instead of four alternative token copies; original scanning/UTF8/quote/whitespace/@@+/negative/three-token/cursor rules remain. Existing local Vec and generic Borrow<str> join own final String before unchanged public error formatting/CompactString/byte spans; AST/parser/identity/DICE unchanged. No helper/API/interner/cache/key/unsafe/dependency/retained representation or donor | Three DESIGNs/FINALs; identical 148-line tests baseline 2/2 and candidate 6/6 with four parser/integer/span/priority integration controls; thirty exact contexts/twelve None, eleven equal errors and two 40,982-byte retained Unicode message clones, default Core/CLI checks. [Receipt](wp899-query-error-token-borrow-2026-10-06.json). Source proof of four alternative copy-site bypasses only; Vec/join/format/compact storage remain. No pointer/allocator/count/quantified memory/aggregate/peak/RSS/speed/source-fit or widened parity claim |
| Adopted, Slug-native compiler type statement ownership | Stages 2 / 4 | Existing StmtsCompiled/ExprCompiled/CallCompiled, fixed Symbol payload and frozen owners | Final StmtsCompiled::expr type branch retains exact as_type guard position, consumes proved owned Call and pops sole argument into same recursion instead of deep-cloning. Earlier purity/list/tuple/not/type-is/logical branches, rejected full IR/pointers/outer spans and accepted inner tree/spans/frozen handles remain; borrowed optimize clones legitimate and unchanged. No helper/API/cache/interner/key/unsafe/dependency/representation/donor import | Three DESIGNs/FINALs accept corrected baseline two semantic passes/one pointer failure, candidate 10/10, three Symbol buffers per compiled/owned freeze-optimized route (15,384 content bytes each), nine rejects and seven equal errors, effects/shadowing/GC/retained functions/default Loading/Core/CLI. [Receipt](wp899-type-statement-arg-move-2026-10-06.json). Original fixture static-check rejection and two independently baseline-proved stale golden spans preserved; manual single-span correction each only. One consuming clone-site removal; generic IR Vec spare capacity can survive, so no unchanged general capacity/reduced retained/aggregate/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native native join scratch ownership | Stages 2 / 4 | Existing StringValue/Heap alloc_str_concat3, StarlarkIterator and native join | Exactly-two branch skips temporary String only after unchanged first-two steps/validation/hint/guess and guess<=isize::MAX; drops exhausted iterator before direct final heap concat3. Larger guesses keep capacity-overflow before third next; prefetched Some passes once through Option.into_iter().chain(it) original loop. Zero/singleton/larger buffer/bytes/errors/stop/constants/GC/frozen owners unchanged; no helper/API/cache/interner/key/production unsafe/dependency/donor import | Initial source DESIGN REVISE caught capacity panic order before implementation; three R2 DESIGNs/FINALs accept corrected baseline 3/3 and candidate 11/11, 2,053 comparisons, 31 identical traces, 33 identical raw errors, lazy oversized-hint panic and retained GC/frozen outputs. Default Loading/Core/CLI checks. [Receipt](wp899-join-two-direct-2026-10-06.json). Source/helper proof bypasses exactly-two scratch construction/appends; final heap copy and larger scratch remain. Allocator OOM sequencing excluded; no runtime allocator witness, quantified memory/aggregate/peak/RSS/speed/source-fit or new Bazel parity claim |
| Adopted, exact query attribute-label scratch ownership | Stage 4 | Existing QueryLabel, CanonicalLabel, ApparentRepoName and CompactString | Private formatter borrows canonical/apparent owners; output_attribute_label preserves full canonical repo equality and then/flatten alias projection, exact root/canonical/apparent bytes and final CompactString::new capacity. One temporary canonical deep-clone/Arc::new and optional Arc handle clone removed. Public Display/identity/mapping/Arc owners/graph/DICE state unchanged; no new public API/interner/cache/key/unsafe/dependency/representation or donor | Three DESIGNs/FINALs accept identical corrected baseline 2/2 and candidate 13/13, twenty actual attribute cases, long retained outputs after all source owners drop, eleven existing graph/DOT controls and default Core/CLI alltargets. [Receipt](wp899-query-attribute-label-borrow-2026-10-06.json). Source proof only; formatting String and final compact copying remain. No pointer/allocator measurement, quantified memory/aggregate/peak/RSS/speed/source-fit claim |
| Adopted, exact query DOT scratch ownership | Stage 4 | Existing SelectedQueryGraph, String and pinned CompactString 0.8.2 owned conversion | Private class_label consumes its completed String only if cap==len and len>=size_of<String>+size_of<usize> pinned heap floor; short/inline/below-floor/spare original copying remains. Assembly/numeric scratch/truncation/member order/factoring/dedup/traversal/stdout/graph identity/release stay. No new helper/API/interner/cache/key/unsafe/dependency/representation or donor | Initial three DESIGN REVISEs caught heap-floor mismatch before implementation; revised three DESIGNs/FINALs accept baseline 2/2, candidate 7/7, fourteen exact capacity/byte cases (24/25/31/32 included), eight equal public DOT outputs, five existing graph regressions and default Core/CLI alltargets. [Receipt](wp899-dot-class-label-move-2026-10-06.json). Source/library proof bypasses one qualifying text-copy site; no runtime pointer/allocator measurement. Short/spare/large 32-bit encoding-fallback copies, assembly and final stdout remain. No quantified memory/aggregate/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native query candidate scratch | Stage 4 | Existing typed AttrCandidateValue/Atom, CompactString and borrowed canonical labels | Private atom rendering consumes temporary values and transfers strings iff capacity==len; spare buffers retain original clone. List atoms consumed in order; callback order/count, bytes/errors, final ownership and all expansion/selector/cross-product/concat/dict replacement stay. No public API/interner/cache/key/unsafe/dependency/retained representation or donor | Unconditional movement rejected for retained spare-capacity growth; three revised DESIGNs/FINALs accept12/12 and default Core/CLI checks. Same-test baseline3 semantic passes/1 tight-pointer failure. Fixed tight9219B pointers transfer with equal finalcap; spare27657B still clones to9219B. Natural concat8193B tempcap12288B finalcap8193B unchanged. [Receipt](wp899-attr-candidate-render-move-2026-10-05.json). Tight heap clone removal only; full-inline/static moves save no heap payload. Expansion/spare copies, metadata and final list/dict formatting remain; no aggregate/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native output-template scratch | Stages 4 / 6 | Existing coerced attribute CompactStrings, canonical-label target owners and temporary SmallSet | Private projection/single-placeholder helpers and dedup set borrow existing bytes through synchronous append; final keys/output names/labels/errors remain owned. Full content dedup, extension slicing, first-seen order/cardinality/error precedence unchanged. No new API/interner/cache/key/unsafe/dependency/retained representation or donor | Three DESIGNs/FINALs; same-test baseline 1 semantic pass/2 pointer failures, candidate 9 controls as5+3+1 and default Core/CLI checks. All six shapes/four placeholders share owners, equal projected labels retain first owner. Reviewed one-site stale DICE assertion correction preserves exact changed source identity and equivalent output facts; complete restoration passes. [Receipt](wp899-output-template-borrow-2026-10-05.json). Scratch copies only, vectors/set metadata/final/error/coerced owners remain; no aggregate capacity/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native diagnostic scratch | Stages 2 / 4 | Existing frozen ScopeNames/module/Globals strings and borrowed Vec entries | Both private suggestion helpers borrow name bytes rather than per-name Strings; synchronous did_you_mean keeps reversed-local/module/global order, duplicates, first ties and unknown Globals behavior. Selected error text and codemap remain owned. No new public API/interner/cache/key/unsafe/dependency/retained representation or donor | Three DESIGNs/FINALs, same-test baseline 1 semantic pass/2 pointer failures; candidate 22/22 includes frozen-owner pointer/order/retained diagnostic/capture/comprehension/carrier controls and default Loading/Core/CLI checks. [Receipt](wp899-scope-name-borrow-2026-10-05.json). Fixed32x1024B global names now borrowed, pointer matches0→32; nested visible0→14. Cold per-name scratch only; vectors, matching and final/source ownership remain. No aggregate capacity/peak/RSS/speed/source-fit claim |
| Adopted, Slug-native formatter scratch | Stages 2 / 4 | Existing collect_str scratch, Heap concat and compiler-owned frozen interner | Private format_one reserves prefix plus rendering slack and copies untouched suffix directly into final heap string. Prefix/context and one callback preserved; string guards, percent tuple/errors, parser/generic formatter and compiler interning unchanged. No helper/interner/cache/key/API/unsafe/dependency/retained representation or donor | Three DESIGNs/FINALs, same-test baseline 2 semantic passes/1 capacity failure; candidate 30/30 including custom str-vs-repr/prefix/count, exact output, retained frozen/GC/drop, errors/carriers and protected controls; default Loading/Core/CLI checks. [Receipt](wp899-format-suffix-direct-2026-10-05.json). Fixed 1MiB suffix initial scratch capacity 1,048,589B→13B. Render growth, final storage, peak/arena/RSS/speed/source fit excluded |
| Adopted, Slug-native string ownership | Stages 2 / 4 | Existing StringValue/Heap and compiler-owned frozen interner | Private format_one and percent_s_one return the existing StringValue for empty surrounding segments; one-tuple percent delegates normally. Other conversion/nonempty/parser/error paths and compiler own frozen interning unchanged. No helper/interner/cache/key/API/unsafe/dependency or retained representation change | Three DESIGNs/FINALs, baseline 2 semantic passes/2 ownership failures; candidate 23/23 including pointer/arena, foreign compiler owner, imported/frozen/GC/drop, tuple/errors and actual carrier controls; default Loading/Core/CLI checks. [Receipt](wp899-empty-format-reuse-2026-10-05.json). Fixed 64KiB inputs share pointers with zero added arena bytes; accounting includes chunks/padding, not exact payload/RSS/speed/source fit. Retained input/frozen/interner and other buffers remain |
| Adopted, Slug-native scratch ownership | Stage 4 / repository BUILD child preparation | Existing raw load-name String/Vec, child variants, compact route/label and normal DICE owners | Private helper consumes sole caller vector, borrows names synchronously for root resolution and moves them into existing child variants; canonical pass-through, order/duplicates/first error/observations and async ownership unchanged. No new key/cache/interner/API/representation or donor | Three DESIGNs/FINALs, actual Root/Canonical baseline pointer failures and semantic pass; candidate 8/8 including prevalidation/lifecycle/events/projections/source A/B/A and default Core/CLI compile pass. [Receipt](wp899-repository-child-load-move-2026-10-05.json). Raw buffers and spare capacities preserved; one copy per child removed. Vectors/AST/parser/retained storage remain, no RSS/speed/source-fit claim |
| Adopted, Slug-native compiler scratch | Stages 2 / 4 | Existing vendored AST string literals, borrowed slice Vec and frozen heap | Private CompilerExprUtil::reduces_to_string collects borrowed AST fragments instead of per-fragment Strings; traversal, rejection, reverse/concat and owned result/frozen allocation unchanged. No helper/interner/cache/key/dependency/retained representation or donor import | Three DESIGNs/FINALs, corrected baseline 3/3, candidate 15/15 exact helper/compiled-lifetime/fallback/carrier/protected controls and default Loading/Core/CLI checks pass. [Receipt](wp899-literal-concat-borrow-2026-10-05.json). Exactly two owned-copy sites removed by source/type; vector/final String/frozen allocations remain, no measured capacity/RSS/speed/source-fit claim |
| Adopted, Slug-native compiler scratch | Stages 2 / 4 | Existing percent parser, std Cow and frozen string interner | Private parse_percent_s_one borrows unescaped character-boundary segments, copies fragments only for validated percent escapes; compiler immediately uses unchanged alloc_str_intern. No new interner/cache/API/key/dependency/retained representation or runtime/dot-format change | Baseline semantic/rejection/frozen-function/actual BazelInternal carrier pass3 and pointer fail1; candidate27/27 exact controls, 58,824 exact-helper comparisons, default Loading/Core/CLI checks and three DESIGNs/FINALs. [Receipt](wp899-percent-s-borrow-2026-10-05.json). Fixed512KiB prefix+suffix returned temporary capacity1,572,868B→0. Input/final frozen/escaped transient storage, allocator/RSS/timing/source fit excluded |
| Adopted, Slug-native compiler scratch | Stages 2 / 4 | Existing FormatParser Text borrows, std Cow and frozen string interner | Private parse_format_one borrows unescaped prefix/suffix, owns escape accumulation only; compiler immediately uses unchanged alloc_str_intern. No new cache/interner/API/retained representation, percent-s/runtime formatter or donor change | Baseline semantic/rejection/lifetime pass2 and pointer fail1; candidate19 unique as16 initial plus3 fixture-path corrected goldens. Exact parser/helper112347 comparisons; default Loading/Core/CLI check and three DESIGNs/FINALs. [Receipt](wp899-dot-format-borrow-2026-10-05.json). Fixed512KiB prefix+suffix returned temporary capacity1572868B→0. Input/final frozen storage, escape transient peaks, allocator/RSS/timing/source fit excluded |
| Adopted, Slug-native scratch ownership | Stages 2 / 4 | Existing string replacement prefix builder, StringValue and normal heap concat/GC/freeze owners | Limited replacement shares match_indices prefix builder with take(limit) after original count validation; untouched suffix enters final heap directly. Zero/no-match returns existing input. No interner/cache/API/retained representation change or donor import | Baseline semantic/lifetime pass and pointer fail; candidate 19/19, actual native dispatch/GC/freeze and 200,655 differential comparisons. Default Loading/Core/CLI compile, three DESIGNs/FINALs. [Receipt](wp899-replace-prefix-2026-10-05.json). Fixed 1 MiB untouched suffix: initialized temporary 1,048,577B to 1B prefix, same 1,048,577B final output. Capacity/RSS/speed/source fit unmeasured |
| Adopted, Slug-native scratch ownership | Stage 4 / local `.bzl` loader | Existing owned load-name String and DICE LoadLabelResolutionKey | Move the local String into the unchanged resolution key instead of copying an unused local. No new storage, helper, interner, cache, key or dependency | Four offline controls, two directly through the affected wrapper, plus default Core/CLI compile and independent FINAL. [Receipt](wp899-local-load-move-2026-10-05.json). One scratch clone removed; retained strings remain, no measured RSS/speed/source-fit benefit |
| Adopted, Slug-native scratch ownership | Stage 4 / Host source and root BUILD loading | Existing immutable source byte Arc, normal parser CodeMap String and owned package-attempt source | Borrow decoded Host source without a second String/Arc; preserve owned parser and late digest. Root BUILD keeps its owned source and drops its initial load-discovery AST after the load loop, before mapping/attempts. No interner/cache/API/key/dependency or retained representation change | Actual DICE pointer baseline fails; encoding/path control passes. Candidate 16 unique controls are 15 preserved plus one fresh observed Host A/B/A/event/retained-source gate. Default Core/CLI all-target check and three DESIGNs/FINALs pass. [Receipt](wp899-host-source-borrow-2026-10-05.json). Parser/raw/attempt storage remain; no quantified AST capacity, RSS, timing or source-fit claim |
| Adopted, Slug-native scratch storage | Stages 2 / 4 | Existing private string whitespace helpers, Vec/AllocList and normal heap-owned strings | Borrow character-boundary input slices instead of building per-part Strings/reversed text. Existing synchronous consumers still allocate final owned strings; limits/whitespace/remainders/UTF-8 unchanged. No interner/cache/API/DICE/identity change | Baseline sharing fails while semantic/GC controls pass; candidate17/17 with frozen retention and plain/intern/carrier controls. Exact old/new196080 comparisons and default Loading/Core/CLI compile pass; three DESIGNs/FINALs. Fixed4096-part returned payload capacity524288→0 per direction and forward vector98304→65536B. [Receipt](wp899-whitespace-split-2026-10-05.json). Final heap/input/metadata remain; excludes reverse transient buffers, no RSS/speed/source-fit claim |
| Adopted, Slug-native scratch storage | Stage 4 / external `.bzl` loading | Existing source `Arc<[u8]>`, parser-owned CodeMap String and DICE authority | Decode a borrowed UTF-8 view; keep one owned parser String and hash original bytes at the same late evaluation point. Existing byte owner remains across awaits. No new helper, retained value, interner/cache/key/dependency or credit policy | Exact extracted-source controls7 valid/5 invalid per variant; fixed1MiB distinct decoded buffer1,048,576→0 while parser bytes/lifetime remain. Fresh11 protected injected DICE controls and default Core/CLI check pass; three DESIGNs/FINALs. [Receipt](wp899-bzl-source-borrow-2026-10-05.json). Parser/raw storage and infallible parser allocation remain; no RSS/speed/source-fit claim |
| Adopted, Slug-native storage | Stages 2 / 4 | Existing workspace `Arc<String>`, DICE source dependency and Allocative | `ParsedBzl` retains the observed immutable workspace source Arc; clones share source storage while both AST parse boundaries keep required owned Strings. Loads remain owned and content equality stays structural. No donor, new interner/cache/key or dependency | Actual-DICE baseline pointer assertion fails; candidate sharing/clone/lifetime/independent-content equality regression and12 protected loading controls pass. Matched local test compilation and default Core/CLI all-target check pass; three DESIGNs/FINALs. [Receipt](wp899-bzl-source-sharing-2026-10-05.json). Parser/load copies remain; no whole-process memory, speed or source-fit claim |
| Adopted, Slug-native capacity policy | Stages 2 / 4 / 5 | Existing `starlark_syntax::Lexer::string_bazel`, owned Token::String and AST String | Grow from decoded literal bytes instead of reserving the entire source suffix per token. Keep existing byte carrier, escape/error/span and Unicode algorithms, transfer/drop ownership and normal DICE source authority. No donor, new container, cache or interner | Baseline capacity regressions fail; 24 unique lexer and five semantic/freeze controls pass, with dependent/default compilation. Matched A/B/B/A original AST literal capacity 16,775,168 / 16,384 / 16,384 / 16,775,168 bytes; exact 2,048 values/spans, authenticated parse-only source and five child joins/cleanup. Three FINALs; [receipt](wp899-lexer-string-growth-2026-10-05.json). Infallible growth, actual owner, VAS/RSS, timing and full-source admission remain unproved |
| Proposed | Stage 4 | Retained evaluator `starlark-rust/starlark/src/eval.rs`; V1 loading lessons in `slug-v1-archive:app/slug_interpreter_for_build/src/interpreter/calculation.rs`, `slug-v1-archive:app/slug_interpreter_for_build/src/interpreter/dice_calculation_delegate.rs`, `slug-v1-archive:app/slug_interpreter_for_build/src/interpreter/interpreter_for_dir.rs` | Rewrite the `BUILD.bazel`/`.bzl` load boundary around Stage 3 labels and Stage 4 DICE keys; reject Buck file/cell semantics | Generate and check in `build-file-loading` and `load-invalidation` with Bazel first; then compare the Slug package/load results |
| Proposed | Stage 5 | Retained evaluator `starlark-rust/starlark/src/eval.rs`; V1 module-evaluation lessons in `slug-v1-archive:app/slug_bzlmod/src/parser.rs`, `slug-v1-archive:app/slug_bzlmod/src/globals.rs` | Rewrite `MODULE.bazel` evaluation with V2-owned globals and Stage 5 DICE keys; retain directive recording only as scaffold | Generate and check in `module-file-directives` and `simple-rule-action` with Bazel first; then compare Slug module evaluation and invalidation |
| Proposed | Stages 3 / 6 | V1 utility wrappers `slug-v1-archive:app/slug_core/src/target/label/interner.rs`, `slug-v1-archive:app/slug_util/src/arc_str.rs`, `slug-v1-archive:app/slug_util/src/hash.rs`; retained Buck2-derived utilities `starlark-rust/starlark_map/src/small_map.rs`, `starlark-rust/starlark_map/src/small_set.rs`, `shed/static_interner/src/lib.rs`, `gazebo/dupe/src/lib.rs`, `allocative/allocative/src/lib.rs`, `gazebo/strong_hash/src/lib.rs` | Selective port or retained dependency by measured hot-path need; keep wrappers V2-owned | Generate `labels-and-output-paths`, `custom-rule-analysis-basic`, or `depset-orders-and-rejections` first as appropriate; then add focused allocation and determinism tests |
| Adopted | Stage 6 | Retained `gazebo/strong_hash/src/lib.rs` trait plus workspace `blake3`; reviewed against V1 `slug-v1-archive:app/slug_util/src/strong_hasher.rs` and live Buck2 `/run/media/system/Colossus/dev/buck2/app/buck2_util/src/strong_hasher.rs` | Keep `StrongHash` only as an adapter that writes Slug's frozen canonical byte stream; use domain-separated BLAKE3 directly for the full 32-byte projection. Do not import V1/Buck2 native-endian primitive hashing or treat the projection as structural/DICE/REAPI identity | `slug_configuration_v2` golden projection, all-341 construction, enum/domain discrimination, and semantic-regex tests; `slug_core_v2` C0-C1-C0 plus in-memory/durable collision tests. Residual: this intentionally does not match Bazel's configuration checksum or `bazel-out` spelling; later M9 may analyze and reproduce those bytes in Rust only |
| Adopted | Stages 3/6/7 | Existing structural SlugConfiguration, Arc/Dupe, CompactString, Allocative, typed publication, action registry and confined staging owners | WP766 retains immutable root/output handles with shared full configuration and one full output path plus a borrowed relative suffix. Existing registry path lookup only selects candidates; structural root/output equality establishes ownership. DICE provider/action lifetimes own retention; root-claim sets and transport maps are attempt scratch. No donor code, interner, cache, DICE key or evaluator borrow | Root/owner/configuration/unused-payload equality and A/B/A, cheap clones, source/external/Solib relationships, collision rejection, protected publication and three fresh verifying NativeLink gates. No memory-reduction or performance claim; configuration/output tokens remain Slug-native |
| Adopted | Stages 4/6 | Existing Arc-backed SlugConfiguration, Allocative and Analysis declaration/root/provider owners | WP767's immutable phase-local configuration facade shares full configuration rather than retaining a Boolean approximation. Borrowed synchronous ctx capability uses the existing declaration registry; normalized path buffers are scratch and resulting Files retain existing DICE-owned root/owner handles. No donor implementation, interner, cache or new DICE key | Genuine main/external target/exec File publication and A/B/A, full foreign-configuration rejection before mutation, immutable coverage getter, lifecycle and Host/argument guards; configuration-value publication remains unsupported. No performance or memory-reduction claim |
| Adopted | Stage 6 | Retained ListGen/ListLike and DictGen/DictLike, Box slices, SmallMap/SmallSet, Trace/Freeze/Allocative; existing Arc/Dupe occurrence and publication-bijection pattern | WP726 adds evaluator-local read-only collections without enlarging normal mutable values. WP762 extends HeaderInfo to complete immutable Arc-owned artifact/dependency DAGs, ordered SmallSet normalization and iterative visited-pair publication scratch. WP763 reuses traced dict/tuple module roots, SmallMap scratch and Arc/Dupe/Allocative callable/Cpp owners; generic runtime OnceLock identity slot is16 bytes per Def, with token allocation only on explicit issuance. WP765 preserves one native schema-classification boolean in the existing provider owner and compact materialization storage; no schema-list copy, new identity or cache. Its traced ctx registration holds the original phase-local Value and existing token only. WP877 adds a distinct immutable RustToolchainCallable with four owned AnalysisValues, complete source authority and original occurrence; traced registration and publication bijections preserve captures and cross-field aliases. No new global cache, donor import or counter | Pinned collection/header/callable semantics, GC/freeze, symmetric original/native equality and stable dict hashes, complete payload/owner/alias/configuration discrimination, shared-diamond/deep-chain comparison and authentic configured producer/consumer restoration; native schema gate and publication cutoff discrimination without expanding mixed-schema equality parity; no performance, memory-reduction or stack-bounded deep teardown claim |
| Adopted | Stage 6 | Existing Arc/Dupe occurrence handles, boxed immutable slices, CompactString, SmallMap/SmallSet and Allocative | WP758 native C++ feature models retain all parsed metadata behind shared handles. CcSet wraps SmallSet with ordered full-entry Eq/Hash for publication; predicate normalization separately deduplicates unordered native-equivalent predicates. WP776 retains TemplateVariableInfo in one Arc-owned ordered SmallMap: allocation identity for native Eq/hash, ordered full-map plus existing two-way occurrence pairing for publication. Returned mutable dictionaries are evaluator scratch; no retained heap borrow. Scratch indexes/selection edges remain phase-local. Reuse, not new donor code/cache/interner/lock | Pinned constructor/selection regressions, unexpanded metadata and Artifact-owner discrimination, requested-order and alias-bijection publication, supported GC modes and unhashable nested-provider barriers; template snapshots, mutable-copy isolation, native/direct/nested aliases and same-DICE restoration; no performance claim |
| Adopted | Stages 4/6 | Existing Arc/Dupe slices, CompactString, SmallMap, Allocative and observed package/configuration/platform owners | WP759 retains separate repository and optional package feature scopes in package-source/evaluation equality. Feature parsing/merge maps are scratch; sorted outputs and ctx views share owned immutable facts. Default execution context and SlugConfiguration are cheap shared handles; no new DICE key, lock, cache, interner, dependency or donor code | Root/local-external/canonical feature-only edit/missing/error/restoration, retry retention, scope precedence/UTF16 ordering, both exec mappings, native context boundaries and unchanged creator/legacy/public-wrapper invocation; no performance claim |
| Adopted | Stage 6 | Existing Arc/Dupe handles, CompactString, SmallMap, boxed slices, Trace/Freeze and Allocative | WP760 retains Variables parent/bindings/cache seeds through AnalysisValue; evaluator-local traced mutex guards only cache clone/insert, freeze consumes it into immutable state. Expansion stacks and frozen lookup additions are per-call scratch. Fixed empty-variable identity is not a semantic interner; no new DICE key, cache service, dependency or donor code | Map/Single equality/raw hashing, parent aliases, lazy conversion/order, live mutation versus dotted snapshots, frozen GC/publication and unchanged compile-variable builder with real File; unused payload and same-DICE restoration; no performance claim |
| Adopted | Stage 6 | Existing Arc/Dupe, CompactString, boxed slices, Allocative, ArtifactInputs/depset DAGs and PublicationEqState | WP769 retains immutable CppCompile recipes in existing configured-node DICE values. Evaluator-local pending tuple stacks trace live Variables/context/role depsets; eager construction snapshots and lowering scratch release with evaluation. Completed depset memo entries are reused across provider/action roots instead of rebuilding their stores. No donor import, interner, semantic side cache, new DICE key or discovery state | Full unused recipe/configuration payload, live mutation, real GC, cross-root alias bijection, eager snapshots, ordered atomic conflicts and explicit execution refusal. No memory-reduction or performance claim |
| Adopted | Stage 6 | Existing Arc/Dupe published handles, CompactString and SmallMap | WP770 borrows retained Variables for pure CppCompile command/environment projection. Rc/RefCell lookup scopes, SmallMap caches and Arc sequence views are call-local scratch released on success/error; returned argv/environment belong to callers. No retained layout change, donor import, DICE key, interner or global cache | Fresh argv versus seeded environment scopes, longest-prefix/None shadowing, lazy container conversion, immutable repeated/error projections and configured command restoration. No memory-reduction or performance claim |
| Adopted | Stage 6 | Existing Artifact handles, CompactString, SmallMap/SmallSet and POSIX normalization | WP771 uses call-local byte/token buffers and artifact/path indexes for input-role projection and supplied-dotd reconciliation. Returned vectors are caller-owned; no retained layout change, donor import, DICE key, cache or interner. Strict policy reads the existing full action configuration | Stable role/order/identity preservation, parser quirks, source callback boundary, inclusion policy and same-DICE recipe restoration; Core acquisition/discovery replay remains deferred. No performance or memory-reduction claim |
| Adopted | Stages 7/11 | Existing Tokio bounded mpsc, futures, SHA-256 and pinned ByteStream types | WP-7-29 uses one-slot reserve-before-read flow control and cancellation-aware producer/RPC selection for verified reader uploads. Vec payloads, SHA-256 state and resource strings are transfer scratch; no new retained graph, cache, lock, dependency or donor code | Tiny chunks/empty/short/interrupted reads, corrupt/short/extra/error sources, early/failed RPC, cancellation/drop and bounded demand; public NativeLink round trip; no throughput claim |

| Adopted | Stage 7 | Existing SmallSet, Arc retained closure/facts, Allocative and shared PathObservationEpoch union; existing sorted REAPI Directory maps and bounded CacheClient reader | WP-7-31 uses structural source-artifact deduplication and retains validated producer state with a full epoch; no cache/interner or lock across compute. Source handles and upload maps are operation scratch; Directory order remains canonical and file bytes stream without graph retention. No donor code | Native closure selection/content restoration/conflict and invalid-shape rejection; full-frontier association; source FileNode executable policy, protected inline bytes, public verified CAS staging/hit/mutation proof. No performance improvement claim; WP1089 shared-epoch construction compacts the original stable-sorted Vec in place, preserving first Arc and exact row errors; no second fullcapacity Vec/new pool.22 focused/current direct/FINAL and8192-row160B pointer-capacity proof remove1.25MiB temporary capacity only. ONE207.918MiB native stops at WorkDeadline/source246; no wholeheap/time claim. [Receipt](wp1089-shared-path-epoch-coalescing-2026-10-10.json). WP1094 reuses the original immutable map for no-op private Loading unions, borrowing exact demands and full result Eq while preserving first left Arc/credit ownership; unchanged fallback/error ordering, no new pool or retained fields. 20 focused/current production/FINAL pass and genuine two-bank last-owner retirement. One 226.40 MiB/256 MiB native prefix reaches local JDK generated-kind refusal; native frequency/speed/wholefit unproved. [Receipt](wp1094-no-op-observation-union-2026-10-10.json) |

| Adopted | Stage 7 | Existing Arc/Dupe, prehashed SmallMap lookup and Allocative | WP1096 shares original Bzlmod Need request maps for exact no-op unions, preserving full values, left owners/order and typed fallback/error priority. No new retained fields, string copies, interner, cache or donor import | 25 fresh focused tests, pointer/count/Weak release and unchanged Needs80/maps32/Arc8-byte layout; production check and one native prefix226.69MiB under256MiB. Same WorkDeadline/source252; native frequency, speed and whole-workload fit remain unproved. [Receipt](wp1096-no-op-request-map-union-2026-10-10.json) |
| Adopted | Stage 7 | Existing Arc/Dupe, FrozenModule closure and Allocative | WP1097 moves original successful child result carriers into private attempt scratch, deferring owned path/load strings until every sibling and parent parse settle; existing settled evaluator ownership remains. No donor import, new field/cache/interner/key | 26 fresh focused tests; actual normal-parent strict carrier/buffer/Weak retirement proof, compiled old344/new24-byte slot, production and ONE native supervisor225.63/phase226.84MiB under256. WorkDeadline/source252 persists; no speed, native savings or whole-fit claim. [Receipt](wp1097-external-child-copy-deferral-2026-10-10.json) |

| Adopted | Stages 6/7 | Existing canonical labels, NormalizedAbsolutePath, Arc observation epochs, Allocative/Dupe and fixed FileContentDigest | WP-7-30 retains source label, namespace, requested/physical path and digest with a full shared-result frontier under one Core key. ResolvedPath remains the existing producer's value and transient join input; no source bytes, new string/path spelling, interner, lock or secondary digest cache | Source-typed rejection, Need/error invalidity, namespace selection, metadata versus digest equality and native request-driver content/path restoration/final validation; no throughput or retained-size improvement claim |

| Adopted | Stages 2/7 | Existing DICE keys, immutable Arc observation epochs, Allocative/Dupe and workspace SHA-256 dependency | WP-7-27 adds a 40-byte digest/size fact and semantic/observed path projection; Core uses fixed 64 KiB synchronous scratch, no file-sized retained allocation or digest cache. Reuse path resolution, read-error classification and validation owners; no donor code | Standard vectors, interrupted/short/failing bounded reads, native file/link/missing/directory/FIFO observations, complete frontier and same-DICE content cutoff/edit/restoration; no throughput claim |
| Adopted | Stage 6 | Existing ArtifactInputs/shared depset DAG, CompactString, Allocative, Trace and shared PublicationEqState | WP753 retains Cargo runfiles input identity plus exact fake artifact/workspace captures; evaluator captures are traced then lowered, rendered mappings remain scratch. No new cache, interner, DICE key or donor implementation | Exact artifact filtering and shared DAG/capture equality, unchanged pinned helper/source authentication, explicit GC, public context and forced parameter-byte proofs; derived paths stay Slug-native, no performance claim |
| Adopted | Stages 6/7 | Existing AnalysisArtifact/configured-owner sharing, ActionOutput, structural Eq, Allocative and workspace SHA-256 | WP756 adds a distinct two-field native Solib spec to existing action publication, reuses registry lookup and closure sharing; naming/hash buffers are construction scratch. No donor code, new interner/cache, DICE key or borrowed evaluator state | Pinned False/False construction, Unicode escape/hash thresholds, full configured-input collision checks, typed binder/sink proofs and explicit runtime/REAPI rejection; 15 focused tests and CLI dependency compilation pass. Paths remain Slug-native, no performance claim |
| Adopted | Stage 6 | Existing Arc<[AnalysisValue]>, Allocative, shared AnalysisValueLowerer/PublicationEqState and SmallSet | WP-7-25 retains complete native-link input tuples in a dedicated recipe; transient directory dedup and rendered flags stay scratch. No duplicated semantic cache, flattened retained strings or donor implementation | Pinned rustc/utils algorithms; regular-file/type rejection; unused-field and cross-Spawn depset alias discrimination; real Linux builder direct/indirect/include-flags and imported-source A/B/A; no performance claim |
| Adopted | Stages 4/6 | Existing immutable Arc slices, CompactString, SmallSet and Allocative in Bzl loading | WP-7-24 replaces flat lexical reachability rows with identity plus observed SHA-256 and carries the same row through the existing filename table. No extra per-rule index, interner, cache or donor code; +32 bytes per provenance row, shared context clones | Observed diamond exact digests/order, imported-helper A/B/A, caller mismatch and authentic configured Rustc tests; no performance claim |
| Adopted | Stage 6 | Retained `compact_str::CompactString`, immutable `Arc` slices, and `allocative::Allocative` | Retain canonical key-ordered Platform `exec_properties` directly on the analyzed node; scan the existing action closure for borrowed resolution, with no second index or graph | Focused loading retention, analysis reorder/value/restoration, and core resolved-view/absent-platform tests |
| Adopted | Stage 6 | Existing V2 configuration canonical-byte framing and immutable `Arc<[u8]>` ownership; Buck2 `strong_hash` reviewed but not used as identity | Encode the admitted resolved FileWrite structure into versioned tagged bytes; exact bytes are identity, with no digest, projection, retained graph pointer, or new cache | Focused framing, legacy rejection, field discrimination, normalized property-order, and constraint A/B/A restoration tests |
| Adopted | Stage 6 | Existing workspace BLAKE3 derive-key and lowercase-hex projection pattern; Buck2 `strong_hash` remains unnecessary over already frozen canonical bytes | Derive the full 32-byte `slugact-display-v1:` formatter projection from complete FileWrite semantic identity with context `slug.v2.filewrite.aquery-display.v1`; allocate only request-local display/final strings and retain no token, cache, equality, or graph state | Exact formatter golden plus C0/C1/C0, P0/P1/P0, content/output/property/constraint token relations and fail-closed formatter tests. Residual: the projection deliberately does not match or substitute for Bazel ActionKey, DICE/cache identity, configured paths, or REAPI/CAS digests |
| Proposed | Stages 6 / 8 | Zabel `c7298478e2e56262a2f438e9c065325744c9f0fc` fingerprint/internal-string/FileWrite/common-tail leaves; retained workspace SHA-256 implementation | Reimplement a small V2-owned `BazelFingerprint` and per-family projection from Bazel 9.2 source; compute from the immutable action row in request/phase scratch; do not reuse Buck2 fast hashes, `StrongHash`, Slug canonical bytes, Zabel's monolithic dispatcher, or the REAPI Action digest | Fresh Bazel 9.2 source anchors plus exact FileWrite regular/compressed vectors, conditional-field mutations, platform/property ordering discriminators, and an output-name cross-domain test proving Bazel ActionKey and REAPI ActionDigest are not aliases |
| Proposed | Stage 6 | Buck2 `../buck2/app/buck2_analysis/src/analysis/calculation.rs`, `analysis/env.rs`, `../buck2/app/buck2_build_api/src/analysis/registry.rs`, and attribute coercion/interning under `../buck2/app/buck2_interpreter_for_build/`; V1 counterparts `slug-v1-archive:app/slug_analysis/src/analysis/calculation.rs`, `slug-v1-archive:app/slug_analysis/src/analysis/env.rs`, `slug-v1-archive:app/slug_build_api/src/actions/registry.rs`, and `slug-v1-archive:app/slug_interpreter_for_build/src/attrs/coerce/` | Port the DICE analysis-key, recursive dependency, prepared environment, registry, and compact attribute patterns behind V2 Bazel types; reject Buck cells/labels/configurations/output paths | Bazel 9.2.0 `RuleConfiguredTargetTest`, Starlark rule-context/implementation tests, plus multi-target provider/action and same-daemon invalidation fixtures |
| Adopted | Stage 6 | Existing V2 scalar `AttributeSchema` storage and retained `allocative::Allocative`; reviewed against Buck2 attribute coercion/interning, archived V1 attribute coercion, and Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a` captured-declaration policy | Add one V2-owned `AttributeFlags(u32)` value covering the pinned 25-name bit capacity. Retain normalized bits only; import no map, set, string slice, interner, cache, V1/Buck2 schema, or Zabel representation | Pinned Bazel 9.2 constructor/`EnumSet` sources; five-constructor binding matrix; duplicate/reorder retained-schema equality; exact-source A/B/A restoration without a cross-source DICE-cutoff claim; `Allocative`/size and final package-lowering proofs; real rules_rust replay. Residual: only `DIRECT_COMPILE_TIME_INPUT` is admitted initially and its unsupported `compile_one_dependency` consumer remains deferred |
| Adopted | Stage 6 | Existing V2 `CompactString`, immutable `Arc<[T]>`, `Allocative`, structural `SlugConfiguration::configured_action_path_flavor()`, configured-dependency validation, and `ActionOutputKind::Directory`; reviewed against Buck2 parse fixtures and Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a` ordered `allow_single_file` capture | Replaced the split Boolean/optional schema and old public carrier with one V2-owned typed file-admissibility value: no/any/exact ordered suffixes plus independent single-artifact state. Shared immutable suffix storage and only selected structural Host flavor drive suffix matching; Boolean any/no-file paths observe no Host state. No ambient OS read, raw evaluator value, second collection, interner, cache, DICE key, or imported schema | Pinned Bazel 9.2 API/conversion/Attribute/FileType/RuleContext sources; complete five-constructor and scalar-only binding matrix; retained order/duplicate/empty/single-bit and same-DICE configured result/error A/B/A; Unix/Windows/missing-Host, source/generated/directory/singleton, dictionary-orientation and conversion-control proofs; 552 loading plus 117 analysis tests; real rules_rust replay to the later coverage configuration field; independent terminal `ACCEPT` |
| Adopted | Stage 6 | Existing one-byte typed configuration-field identity, structural native option vector, command overlay, ordinary/lifted configured-dependency resolver, frozen evaluator values, and root/subrule fragment lifecycle; reviewed against Bazel 9.2 coverage sources, starlark-rust/Buck2 compact enum patterns, and Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a` declaration/materialization split | Generalize the C++-only field newtype into one closed typed multi-fragment enum with `Coverage(OutputGenerator)`. Project the already-retained coverage Boolean/label through the sole resolver and an unrestricted public coverage facade. Add no caller manifest, BuiltinRestriction, raw string fallback, second label parser/store/resolver, DICE key, cache, lock, aspect execution, instrumentation/action behavior, parser, ruleset, or C++ branch | Pinned one-field CoverageConfiguration/API/global/test sources; field/layout/tools-repository A/B/A; false/true/false and mapped override; exact command forms; ordinary/lifted target/exec validation; non-allowlisted root/subrule public facade; conversion controls; 63 configuration, 28 command, 553 loading, and 119 analysis tests; authentic replay to `cpp.custom_malloc`; independent terminal implementation `ACCEPT` |
| Adopted | Stage 6 | The adopted one-byte closed configuration-field enum, structural CppOptions vector, mapping-aware command overlay, ordinary/lifted resolver, and shared root/subrule C++ fragment value; reviewed against Bazel 9.2's complete eleven-field C++ inventory and Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a` typed declaration/projection split | Add sole missing `CustomMalloc` discriminants and project the already-retained nullable label through existing owners. Give only the public `custom_malloc` facade field unrestricted access while preserving every private C++ method check. Reject known non-Boolean native `--no` forms generically. Add no string fallback, second option/label/resolver/fragment owner, DICE state, ruleset, parser, provider-constrained target invocation, or C++ rule semantics | Pinned CppConfiguration/API/Options/integration/parser sources; exact eleven-member inventory; default/label/default mapping and DICE restoration on admitted schemas; non-allowlisted public root/subrule facade plus private-method denial; exact command/no-prefix matrix; 64 configuration, 29 command, 553 loading, and 120 analysis tests; authentic replay advances to imported attribute-descriptor identity; R1 architecture, focused R2 correction, and terminal implementation `ACCEPT` |
| Adopted | Stage 6 | Existing `AttributeDefinitionGen<Value/FrozenValue>`, frozen rule schema, starlark-rust referenced-heap retention, and Slug frozen-module lifetime closure; reviewed against Bazel 9.2 immutable descriptors, Buck2's owned semantic attribute wrapper, and Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a` declaration-owner/dictionary-union pattern | Replaced the partial frozen-descriptor conversion with one complete consumer-neutral transient projection. Clone only existing compact/`Arc` facts and project embedded aspect/transition `FrozenValue` pointers; keep the original frozen schema, module heaps, consumer validation, and DICE owners. WP877 reuses that frozen-module lifetime for phase-owned authenticated original-helper bindings; source preparation precedes both Analysis materializers and only immutable authority/captures enter BuildAPI, never code or heap pointers. Added no dynamic registry, repr/source fallback, interner, cache, second schema, raw pointer, parser, rule semantics, or provider/aspect/transition execution | Pinned Bazel Descriptor/rule-consumer/tests; fresh two-hop dictionary-union oracle with producer-relative default, provider, aspect, and transition; local/frozen field and pointer identity; six-consumer acceptance/rejection matrix; invalid errors; source A/B/A; 556 loading passes plus one ignored and 120 analysis passes; authentic rules_rust replay advances to nonempty transition inputs; independent architecture and terminal implementation `ACCEPT` |
| Adopted | Stage 6 | Existing V2 `CanonicalLabel`, `CompactString`, immutable `Arc` slices, frozen transition value, package load fingerprint, schema equality, and typed root build-setting execution; reviewed against Bazel 9.2 regular-transition canonical maps/internal-string ordering, Buck2 `088c75c7e36805df99c3de29062baa95db700b8b` frozen transition ownership, and Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a` typed input/output capture | Replaced the scalar root-only output with one V2-owned typed setting record and canonical-sorted immutable input/output slices. Retain original spelling beside canonical definition-repository identity; apply native-name policy only to the exact raw prefix; preserve Bazel's two-phase error order and all admitted typed root execution; reject native/external/new shapes before DICE lookup or invocation. Use construction scratch only and add no retained map, second schema, repository-mapping copy, interner, cache, evaluator borrow, new DICE key, input/native/split execution, rule-level transition, parser, or ruleset branch | Pinned Bazel API/implementation/internal-string sources and tests plus fresh empty/multi/sorted/external-owner, raw-native alias, BMP/supplementary order, disabled-option, dual-invalid precedence, and raw/canonical input/output duplicate oracle; focused binding/policy/mapping/import/equality/A-B-A/pre-DICE fail-closed/typed execution proofs; 559 loading passes plus one ignored and 121 analysis passes; rebuilt rules_rust replay to generic `rule(cfg = transition)` binding; independent architecture and terminal implementation `ACCEPT` after one diagnostic-order correction |
| Adopted | Stage 6 | Existing V2 live/frozen/final regular-transition object, immutable `Arc<[TransitionSetting]>` slices, `Allocative` rule/package identity and load fingerprint; reviewed against Bazel 9.2 rule `cfg` conversion/allowlist sources, Buck2 `088c75c7e36805df99c3de29062baa95db700b8b` frozen transition lifetime, and Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a` producer-owned shared rule/attribute consumer pattern | Reuse the sole transition projection for named-only regular `rule(cfg = transition)` attachment through live/frozen/imported rule definitions and final targets. Include it in structural equality and generate the existing hidden allowlist for either rule or attribute consumers. Clone only the frozen callable and existing immutable slices; add no second transition schema, registry, ordinal, interner, cache, source/mapping reconstruction, DICE key, configuration placeholder, native/composed/parent transition, or execution semantics | Commit `6cb5ab55b`; pinned Bazel API/implementation/provider tests; focused binding/diagnostic, import/re-export, callable/setting identity, either/both/neither allowlist, equality and A/B/A proofs; pre-selector/dependency/toolchain/implementation analysis rejection; 560 loading tests plus one ignored and 122 analysis tests; rebuilt rules_rust replay; independent architecture and terminal implementation `ACCEPT` after a focused dual-invalid precedence correction |
| Adopted | Stages 4 / 6 | Existing V2 `CompactString`, immutable `Arc` slices, `Allocative`, canonical labels, generated-file package targets and frozen-module lifetime; reviewed against Bazel 9.2 `rule(outputs=...)`, `StarlarkCallbackHelper`, implicit-output, Rule and RuleContext sources, Buck2 `088c75c7e36805df99c3de29062baa95db700b8b` compact retained utilities, and Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a` separate generated-output package facts and analysis projection | Add one V2-owned ordered static-or-callback rule-output definition and one compact resolved key/label slice. Resolve complete ordinary/keyword-only/residual callback parameter names and templates synchronously during package loading; retain only final output identity plus `output_to_genfiles`; keep implicit outputs separate from attributes and borrow the same slice for generated targets, `ctx.outputs` and omitted/absent default providers. Reserve executable/test key `executable`. Add no second registry, synthetic schema, source text, mapping copy, interner, cache, DICE key, output scan or analysis fallback; import no V1/Buck2/Zabel semantics or representation. Admit only default merged genfiles; split-root option construction and bytes remain deferred | Pinned Bazel API/implementation/template/package/context sources and tests; complete binding/template/callback including a mixed ordinary/keyword-only/`*args`/`**kwargs` proof, order/direct-collision/visibility/identity/A-B-A, absent-provider/reserved-key and generated-target query-owner proofs; 360/472 production and 416/452 proof lines; complete loading, 123 analysis and 123 query tests; rebuilt rules_rust replay; R2 terminal `REPLAN`, focused R3 architecture and terminal correction implementation `ACCEPT` |
| Proposed | Stage 8 | Buck2 generic query parser/evaluator/graph machinery in `../buck2/app/buck2_query_parser`, `../buck2/app/buck2_query`, and `../buck2/app/buck2_query_impls`; matching V1 crates `slug-v1-archive:app/slug_query_parser`, `slug-v1-archive:app/slug_query`, `slug-v1-archive:app/slug_query_impls`, and `slug-v1-archive:app/slug_cmd_query_server` | Port parser spans, generic evaluator, traversal, compact deterministic sets, and uquery/cquery/aquery environment separation; replace every Buck literal, cell, pattern, function registry, configured node, action, diagnostic, and printer with Bazel 9 behavior | Bazel 9.2.0 `QueryParserTest`, `AbstractQueryTest`, `ConfiguredTargetQuerySemanticsTest`, `ProtoOutputFormatterCallbackTest`, `ActionGraphQueryTest`, and exact `ActionGraphContainer` fixtures |
| Rejected | Stage 8 | `java_regex` 0.1.0; published SHA-256 `1f3b3ff81a66205722b636dae12fc5cb2e77147569e8968f38a1d73b2b05fbe6`; packaged/upstream commit `ed518dc23dacbe1a88d7cb3f26f0cfe31cc91393` | Reject the published API/source as a production substrate; reference only, with no dependency or port. Any future V2-owned UTF-16 engine requires a new reviewed row | `java-pattern-utf16` proves Java `\uD800` finds an unpaired surrogate but not NUL; the crate lowers the escape to NUL and finds NUL, while `&str` cannot represent the Java subject. Supply-chain pin, `MIT OR Apache-2.0`, Rust 1.78, four normal Unicode dependencies, 7/14 measured find allocations, and ordinary-false 5,000,000-step/500-depth limits are retained rejection evidence |
| Proposed | Stage 8 | V1 `slug-v1-archive:tests/core/query/test_bazel_compat_query.py` plus focused `tests/core/query/{uquery,cquery,aquery}` themes | Migrate useful graph/function/set/format scenarios, rewriting fixture metadata and expected results against Bazel 9.2.0; V1 golden output is not the oracle | Stage 1 `query-parser-and-sets`, `query-functions-and-patterns`, `cquery-provider-starlark`, and expanded `aquery-action-shape` fixtures |
| Reference only | Stage 10 | V1 root `MODULE.bazel`, `BUILD.bazel`, and Buck-generated build metadata | Reject as the bootstrap graph because it encodes V1/Buck-shaped ownership; inspect only for source inventory | Fresh Bazel 9.2.0 bzlmod/rules_rust graph; Bazel/BuildBuddy build and stage0→stage1→stage2 fixed-point proof |
| Proposed | Stage 6 | V1 shared-DAG sources `slug-v1-archive:app/slug_build_api/src/interpreter/rule_defs/nested_set.rs`, `slug-v1-archive:app/slug_build_api/src/interpreter/rule_defs/transitive_set/traversal.rs`; archived design record `slug-v1-archive:thoughts/shared/plans/slug-bazel-subplans/54-depset-transitive-set-shared-core.md` | Port shared node/traversal concepts; keep the Bazel depset facade V2-owned and reject implicit `transitive_set` coercion | Generate `depset-orders-and-rejections` first; then prove shared child identity and no implicit flattening |
| Reference only | Stage 6 | Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a`: `src/analysis/{nested_set,depset,generic_depset_traversal,file_depset_traversal,generic_depset_fingerprint,file_depset_fingerprint,file_depset_action_importer}.zig`, `src/starlark_host/engine/generic_depset.zig`, and depset oracle scenarios | Use its Bazel-specialized packed rows/bit layout, dense indexes, construction/traversal algorithms, generic/File specialization, external producer references, late materialization/action import, and invocation-local caching as the starting design for an independently implemented V2 Rust core; copy no Zabel production code. Test scenarios may be rewritten with provenance, but every expected result is regenerated from Bazel 9.2. Buck2 ideas are optional later measured refinements | Stage 6 Zabel-informed retained depset core gate; all orders plus alias/equal-leaf/diamond/depth/error-precedence fixtures; measured retained bytes, allocations, cold/warm flattening, and direct action consumption |
| Proposed | Stage 7 | V1 input-tree source `slug-v1-archive:app/slug_execute/src/execute/inputs_directory.rs`; V1 protocol source `slug-v1-archive:remote_execution/oss/re_grpc_proto/proto/build/bazel/remote/execution/v2/remote_execution.proto` | Port the protobuf/Merkle contract behind V2 action types; reject Buck paths and executor configuration | Generate serialized `Command`/`Directory`/`Action` expectations first; then run `shell-action-reapi` and `reapi-paramfile-input-tree` through NativeLink |
| Proposed | Stage 5 | `slug-v1-archive:app/slug_bzlmod/src/parser.rs` | Rewrite through starlark-rust; retain directive recording only as scaffold | `MODULE.bazel` evaluation fixtures against Bazel |
| Proposed | Stage 5 | `slug-v1-archive:app/slug_bzlmod/src/extension_execution_dice.rs` | Rewrite from behavior plus selective port | module extension replay fixtures |
| Proposed | Stage 5 | `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py` | Port tests after fixture cleanup | bzlmod same-daemon replay fixtures |
| Proposed | Stage 7 | `slug-v1-archive:tests/plan34/test_reapi_local_executor_smoke.py`; paramfile fixture tree `slug-v1-archive:tests/plan34/fixtures/paramfile` | Port the harness and fixture inputs after Stage 6 can declare the matching action graphs | `shell-action-reapi`, `reapi-paramfile-input-tree`, and `reapi-generated-output-reupload` |
| Proposed | Stage 7 | `slug-v1-archive:tests/plan34/validate_reapi_evidence.py`, `slug-v1-archive:tests/plan34/test_ci_gate.py`, `slug-v1-archive:.github/actions/setup_plan34_nativelink/action.yml`, `slug-v1-archive:.github/actions/run_plan34_reapi/action.yml`, `slug-v1-archive:.github/workflows/plan34-reapi.yml` | Rewrite behavior into V2 oracle harness; copy only small validator schema ideas | `shell-action-reapi` plus evidence validator |
| Proposed | Stage 7 | `slug-v1-archive:app/slug_execute/src/execute/action_digest.rs`, `slug-v1-archive:app/slug_execute/src/execute/action_digest_and_blobs.rs` | Selective port of protobuf/blob assembly; rewrite only the V2 action boundary | REAPI action identity fixtures |
| Proposed | Stage 7 | `slug-v1-archive:app/slug_execute_impl/src/executors/re.rs`, `slug-v1-archive:app/slug_execute/src/re/client.rs`, `slug-v1-archive:app/slug_execute/src/re/remote_action_result.rs`, `slug-v1-archive:app/slug_execute_impl/src/re/download.rs` | Selective rewrite; reject Buck executor/config assumptions | upload/execute/download REAPI fixtures |
| Proposed | Stage 7 | `slug-v1-archive:app/slug_execute_impl/src/sqlite/action_cache_db.rs`, `slug-v1-archive:app/slug_execute_impl/src/sqlite/tables/action_cache_table.rs`, `slug-v1-archive:app/slug_execute_impl/src/executors/action_cache.rs`, `slug-v1-archive:app/slug_execute_impl/src/executors/caching.rs`, `slug-v1-archive:app/slug_server/src/daemon/state.rs`, `slug-v1-archive:tests/plan31/test_persistent_re_action_cache.py`, `slug-v1-archive:thoughts/shared/plans/slug-bazel-subplans/31-bazel-perf-parity.md` | Port schema/value semantics, normal materializer-path reuse, and stale-entry behavior; Stage 3 owns output/cache layout | durable RE `ActionDigest -> ActionResult` hit/stale-entry fixtures |
| Proposed | Stage 7 / Stage 8 | archived fixture trees `slug-v1-archive:tests/plan34/fixtures/cc_actions` and `slug-v1-archive:tests/plan34/fixtures/rules_cc`; evidence owner `slug-v1-archive:thoughts/shared/plans/slug-bazel-subplans/34-sandboxed-execution-strategy.md` | Stage 7 owns execution evidence; Stage 8 owns ruleset conformance breadth | `rules-cc-reapi-basic` plus Stage 8 rules_cc fixtures |
| Reference only | Stage 7 | NativeLink 1.7.1 | Managed local bootstrap and regression worker | [Local smoke](../../../../tools/v2_oracle/README.md#local-reapi-smoke) records `remote_service=local_nativelink`. Keep independent bootstrap worker observations |
| Reference only | Stage 7 | actiond at `ca39423bbd78916457f3225dcab826283c18f412` and `8a42c3d481df3a1bf1b80e95a9bb991a207fc035` | Explicit local VM conformance behind REAPI | `remote_service=local_actiond` plus focused actiond health/e2e validation |
| Concept/test only | Stages 1/4/6/7/8 | [Blaze at b80e3980 and Zabel provider freezing](zabel-adoption-roadmap.md#current-donor-leads) | Parameter ownership, depset visits and execution properties. No code imported | Pinned Bazel 9.2 evidence and Slug owner tests |
| Partially landed | Stage 6 | `slug-v1-archive:app/slug_build_api_tests/src/interpreter/rule_defs/depset.rs`; `slug-v1-archive:app/slug_build_api_tests/src/interpreter/rule_defs/provider/collection.rs` | Rewrite behavior only; shared-DAG extraction remains proposed | V2 commits `9e519f97`, `ed636308`, `aa9b820f`; fixtures `depset-orders-and-rejections`, `custom-rule-analysis-basic`, `ctx-attrs-files-executable`, `default-info-runfiles-executable`, `provider-output-group-basic`; validation in Stage 6 plan |
| Proposed | Stage 3 | `slug-v1-archive:app/slug_core/src/target/label/interner.rs`, `slug-v1-archive:app/slug_bzlmod/src/repo_mapping.rs`, and `slug-v1-archive:thoughts/shared/plans/slug-bazel-subplans/26-string-interning.md` | Rewrite label/repository semantics; selectively reuse typed interning utilities | Bazel label/output path oracle fixtures plus allocation/determinism tests |
| Proposed | Stage 4 | `slug-v1-archive:app/slug_interpreter_for_build/src/interpreter/globals.rs`, `slug-v1-archive:app/slug_interpreter_for_build_tests/src/interpreter.rs`, `slug-v1-archive:app/slug_interpreter_for_build_tests/src/functions/load_symbols.rs` | Port focused tests and rewrite the loading boundary | Bazel `PackageFunction`/`BzlLoadFunction` fixtures |
| Proposed | Stage 6 | `slug-v1-archive:app/slug_build_api/src/interpreter/rule_defs/cc_common/feature_config.rs`, `slug-v1-archive:app/slug_build_api/src/interpreter/rule_defs/cc_common/providers.rs`, `slug-v1-archive:app/slug_build_api_tests/src/interpreter/rule_defs/cc_common.rs` | Port selectively | rules_cc public fixture plus Bazel analysis oracle |
| Proposed | Reject by default | Direct-local executor success, copied-output bridge hits, Buck output-root spelling, and old compiled NativeLink/actiond adapter artifacts | Reject | Does not prove V2 Bazel REAPI parity |
| Proposed | Reject by default | V1 Buck cell graph and fallback cell machinery | Reject unless Stage 5 proves a Bazel equivalent | Stage 3/5 identity and bzlmod tests |
| Proposed | Reject by default | V1 BXL user surface | Defer as Slug extension | Not part of Bazel compliance |
| Proposed | Stages 4 / 6 | Existing Starlark simple-value equality/hash plus V2 `allocative::Allocative`, closed compact enums, `SmallSet`, `SmallMap` and immutable `Arc` provider-schema storage | Add one V2-owned one-byte two-variant declaration-only Apple provider-key kind. Lower it to the existing `ProviderIdentity` only for loading schemas; reject the sibling before configured-target membership/index lookup. Import no Buck2/V1 code and add no string, map, set, interner, cache, second provider identity or graph representation | Compile-time one-byte assertion; variant/name/equality/hash and ordinary-key separation; loading schema order/dedup/freeze; configured membership/index rejection even against coincidentally named retained providers; unchanged normal-provider behavior; authenticated rules_rust replay |
| Reference only | Stage 0 | Mixed-root `codex/slugv2` V1 source/test paths, old docs/plans, root Bazel/Buck metadata, shims, wrappers, and `remote_execution/` | Reject from active root; inspect through archive refs or prototype branch only | `scripts/v2_archive_status.sh`; clean-root tracked-file grep in Stage 0 |
| Landed | Stage 1 | `codex/slugv2` Stage 1 oracle harness and fixtures introduced by `5181fabb` | Retain as V2-only scaffold | Owner plan `01-compliance-oracle-harness.md`; `python3 -B -m tools.v2_oracle list`; `python3 -m pytest -q tests/v2_oracle/test_v2_oracle.py` |
| Landed | Stage 2 | `codex/slugv2` Stage 2 CLI/core V2 crates introduced by `75d8147a` | Retain as V2-only scaffold | Owner plan `02-rust-skeleton-and-runtime-substrate.md`; `cargo check -p slug_cli_v2 -p slug_core_v2`; `cargo test -p slug_cli_v2` |
| Partially landed | Stages 3-8 | `codex/slugv2` V2 crate and fixture checkpoints under `app/slug_*_v2` and `tests/v2_oracle/`; recoverable mixed-root source snapshot `70c5e924`, beginning with Stage 3 commit `fa4af489` | Retain only as scaffolding or where the owner records fixture/citation evidence; exact accepted commits are recorded in the stage owners and detailed entries below | Owner plans `03` through `08`; focused cargo tests and oracle fixture commands recorded per stage |

## Evidence Template

Use this when updating a ledger row after landing. `Landed` and
`Partially landed` entries must name a full commit id or a repository-unambiguous
abbreviation verified with `git cat-file -e <id>^{commit}`. An inclusive range
is allowed only when every commit in that range belongs to the entry. A branch
name is useful orientation but does not replace either commit field. For a
multi-commit entry, map each commit to its fixture or implementation slice and
point to the exact companion evidence entry instead of copying its full detail.

```text
Status:
Source ref/commit(s):
V2 commit(s):
Source class:
Source inspected:
Reusable primitive or lesson:
V2 wrapper/boundary:
Bazel oracle:
V2 fixture:
Expected evidence artifact:
Implementation summary:
Validation:
Residual risk:
```

## Current Analysis/Query Integration Reuse Order

For a new analysis/query vertical, reuse the accepted M1–M5 coverage and
apply the relevant steps below to the missing behavior.

1. Stage 1 adds or strengthens the narrow fixture and its comparison fields.
2. Run the fixture with Bazel 9, generate and check in the expected oracle,
   verify `expected/oracle.json` records `generated: true`, then rerun Bazel
   without `--update-expected`. Do not start implementation while the expected
   result is still a placeholder.
3. Stage 2 connects the packet to actual DICE and starlark-rust runtime paths.
4. Stage 4 evaluates the packet's `BUILD.bazel` and loaded `.bzl` files through
   Bazel-shaped loading keys and globals.
5. Stage 5 evaluates its `MODULE.bazel` through starlark-rust and actual
   bzlmod DICE keys; a directive recorder is not this integration.
6. Stage 6 carries the evaluated rule through providers, shared-DAG depsets,
   and the declared action IR.
7. Stage 8 exposes the loaded/configured/action graph through `query`,
   `cquery`, or `aquery` as appropriate, using the generic query extraction
   decisions recorded above.
8. Stage 1 runs the same fixture with Slug, compares it with the checked-in
   Bazel graph result, and records the accepted analysis/query evidence.
9. Only after exact `aquery`, Stage 7 serializes the same real action to REAPI,
   constructs the input Merkle tree, and executes through BuildBuddy or
   actiond, with NativeLink retained for regression coverage.
10. Stage 1 compares execution/materialization/cache results with the checked-in
   Bazel result, validates REAPI and same-daemon evidence where applicable,
   and only then records landed evidence here and in each owner plan.

Do not call a `*DiceKey` structure, a parser record, a text digest, or an
evidence validator an implementation of its corresponding runtime boundary
until this chain exercises it. A later packet must repeat the Bazel-first step;
it cannot inherit an unrelated fixture's generated oracle as implementation
permission.

### Stage 5 MODULE.bazel parser directive records

Status: Partially landed
V2 commit(s): `9a5faa1d`, `2f6049e4`, `b6add7d7`, `3252e8b1`, `42b10f93`, `c484d9bf`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entries "Stage 5 repo directive parser checkpoint", "Stage 5 module extension tag parser checkpoint", "Stage 5 registration dev-dependency parser checkpoint", "Stage 5 use_repo_rule dev-dependency checkpoint", "Stage 5 multiline MODULE directive parser checkpoint", and "Stage 5 single-quoted MODULE string parser checkpoint", respectively
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/parser.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 oracle fixtures for MODULE directive shape
V2 fixture: `module-repo-directives`, `module-extension-tags`, `module-registration-dev-dependency`, `module-use-repo-rule-dev-dependency`, `module-multiline-directives`, `module-single-quoted-directives`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected` for each fixture
Implementation summary: Ported behavior selectively by rewriting directive capture in the independent V2 parser: repository-rule proxies, extension repo overrides/injections, extension tags, registration `dev_dependency` flags, `use_repo_rule` invocation-vs-factory `dev_dependency` validation, multiline logical statement collection, and Starlark single-quoted string handling; no V1 Starlark evaluator, Buck cell, or process-global machinery was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle runs for each listed fixture; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: parser remains a lightweight directive recorder; full Starlark MODULE evaluation, extension execution, repo mapping replay, and lockfile lifecycle are still later Stage 5 DICE slices

### Stage 5 local module graph substrate

Status: Partially landed
V2 commit(s): `9499cfaa`, `e8a815d4`, `3e9669b5`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entries "Stage 5 local module graph substrate checkpoint", "Stage 5 local override declared-version checkpoint", and "Stage 5 local override request-order checkpoint", respectively
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/resolution.rs`
Bazel oracle: Bazel 9.1.1 `module-resolution-basic` fixture with build plus cquery evidence
V2 fixture: `module-resolution-basic`, `module-local-override-version-selection`, `module-local-override-request-order`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only the local-override graph behavior into a small V2 substrate: typed module keys, root/local sources, Bazel-shaped `<module>+` canonical repo names, deterministic apparent-to-canonical repo mappings, local override declared-version selection, and order-independent repeated local override requests; registry MVS, yanked policy, lockfiles, DICE keys, and repository materialization remain later Stage 5 work
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle runs for `module-resolution-basic`, `module-local-override-version-selection`, and `module-local-override-request-order`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: local graph substrate still does not implement multiple_version_override, registry-backed modules, yanked policy, or lockfile replay; those remain owned by Stage 5.2, 5.3, and 5.6

### Stage 5 registry MVS substrate

Status: Partially landed
V2 commit(s): `242568cb`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 registry MVS substrate checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/registry.rs`, `slug-v1-archive:app/slug_bzlmod/src/resolution.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 `module-registry-mvs-basic` fixture using a workspace-local registry and `bazel mod graph`
V2 fixture: `module-registry-mvs-basic`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only the first registry-backed MVS behavior into V2: typed registry module records, max requested-version selection, registry-backed module sources, and repo mapping through the existing `ResolvedGraph`; no V1 registry client, cache, lockfile, or fetch/materialization implementation was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `module-registry-mvs-basic`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: registry file hashes, source.json repo spec materialization, multiple-version overrides, lockfile replay, and DICE keys remain later Stage 5.2/5.6 work

### Stage 5 yanked-version policy substrate

Status: Partially landed
V2 commit(s): `bbefd325`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 yanked-version policy checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/registry.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 `yanked-version-policy` fixture using a workspace-local registry and `bazel mod graph`
V2 fixture: `yanked-version-policy`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only the yanked selected-version policy into V2: selected yanked versions are rejected by default and accepted through an explicit allowlist or allow-all policy over the resolved graph; no V1 registry client, lockfile writer, environment policy, or DICE key was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `yanked-version-policy`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: registry file hashes, lockfile selected-yanked-version recording, `BZLMOD_ALLOW_YANKED_VERSIONS`, multiple-version overrides, source.json repo specs, and DICE keys remain later Stage 5.2/5.6 work

### Stage 5 registry source.json policy substrate

Status: Partially landed
V2 commit(s): `7a459f21`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 registry source.json policy checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/registry.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 `registry-source-json-policy` fixture using a workspace-local registry and `bazel mod graph`
V2 fixture: `registry-source-json-policy`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only archive `source.json` metadata validation into V2: structured JSON parsing for `url`/`urls`, `integrity`, `type`, `strip_prefix`, `patches`, and `patch_strip`, with Bazel-shaped diagnostics for missing source URL, missing integrity, and malformed JSON; no V1 registry client, downloader, repository materializer, lockfile writer, or DICE key was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `registry-source-json-policy`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: archive download/extraction, patch application, registry hash enforcement, repository materialization, lockfile replay, and DICE-owned registry metadata keys remain later Stage 5.2/5.5/5.6 work

### Stage 5 registry metadata parser substrate

Status: Partially landed
V2 commit(s): `665403bf`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 registry metadata parser checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/registry.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 `yanked-version-policy` fixture using a workspace-local registry and `bazel mod graph`
V2 fixture: `yanked-version-policy`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only registry `metadata.json` parsing into V2: required `versions`, optional `homepage`, optional `repository`, and `yanked_versions`, with conversion from version-string yanked entries into the existing `ModuleKey -> reason` validation input; no V1 registry client, fetch cache, lockfile writer, environment policy, or DICE key was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `yanked-version-policy`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: registry clients, registry file hashes, lockfile selected-yanked-version recording, `BZLMOD_ALLOW_YANKED_VERSIONS`, multiple-version overrides, and DICE-owned metadata keys remain later Stage 5.2/5.6 work

### Stage 5 multiple-version override resolver substrate

Status: Partially landed
V2 commit(s): `f92de49f`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 multiple-version override resolver checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/registry.rs`, `slug-v1-archive:app/slug_bzlmod/src/resolution.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 `module-registry-multiple-version-override` fixture using a workspace-local registry, `bazel mod graph`, and `bazel mod dump_repo_mapping`
V2 fixture: `module-registry-multiple-version-override`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only selected registry graph behavior for root `multiple_version_override`: allowed requested versions remain selected side by side, ordinary modules still use MVS highest-version selection, and canonical repos for multiple selected versions use Bazel-shaped `<name>+<version>` names; no V1 registry client, lockfile writer, DICE graph, or materializer was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `module-registry-multiple-version-override`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: multiple-version override lockfile data, exact full repo-mapping fixture coverage, registry client fallback, DICE-owned graph keys, and materialization remain later Stage 5.2/5.3/5.6 work

### Stage 5 single-version override resolver substrate

Status: Partially landed
V2 commit(s): `8f0c5d94`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 single-version override resolver checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/registry.rs`, `slug-v1-archive:app/slug_bzlmod/src/resolution.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 `module-registry-single-version-override` fixture using a workspace-local registry, `bazel mod graph`, and `bazel mod dump_repo_mapping`
V2 fixture: `module-registry-single-version-override`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only selected registry graph behavior for root `single_version_override`: override-provided versions replace requested versions before registry module lookup, normal canonical repo names are preserved, and ordinary MVS plus multiple-version override behavior remains intact; no V1 registry client, patch application, lockfile writer, DICE graph, or materializer was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `module-registry-single-version-override`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: single-version override patches, alternate registry selection, lockfile data, registry client fallback, DICE-owned graph keys, and materialization remain later Stage 5.2/5.3/5.6 work

### Stage 5 ordered registry fallback substrate

Status: Partially landed
V2 commit(s): `1ec4bb16`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 ordered registry fallback checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/registry.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 `registry-fallback-order` fixture using two workspace-local registries and `bazel mod graph`
V2 fixture: `registry-fallback-order`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only ordered registry module selection into V2: earlier registries win per module key and later registries fill misses before the existing registry resolver consumes the selected module set; no V1 HTTP client, cache, lockfile writer, DICE graph, or materializer was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `registry-fallback-order`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: HTTP/file registry clients, registry file hashes, refresh/error lockfile modes, same-daemon registry mutation replay, DICE-owned registry metadata keys, and materialization remain later Stage 5.2/5.6 work

### Stage 5 selected-yanked visible lockfile substrate

Status: Partially landed
V2 commit(s): `159df871`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 selected-yanked lockfile checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/lockfile.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 `lockfile-selected-yanked-version` fixture using a workspace-local yanked registry, `--allow_yanked_versions=yyy@1.0.0`, and generated lockfile-line printing
V2 fixture: `lockfile-selected-yanked-version`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only visible lockfile subset parsing into V2: `lockFileVersion`, `registryFileHashes`, and `selectedYankedVersions` are parsed from JSON and selected yanked keys become `ModuleKey` values; no V1 writer, hidden lockfile, replay/error-mode state machine, extension cache, DICE key, or materializer was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `lockfile-selected-yanked-version`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: lockfile write/update/refresh/error modes, hidden lockfiles, extension replay entries, facts/factsVersions, environment-sourced allowlists, registry hash enforcement, DICE ownership, and same-daemon stale-data rejection remain later Stage 5.6 work

### Stage 5 registry-hash lockfile error substrate

Status: Partially landed
V2 commit(s): `2688c70f`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 registry-hash lockfile error checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/lockfile.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 `lockfile-error-mode-registry-hash` fixture using a stale BCR `registryFileHashes` entry and `bazel mod graph --lockfile_mode=error`
V2 fixture: `lockfile-error-mode-registry-hash`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only registry-hash comparison over parsed visible lockfile data into V2: expected hashes from `MODULE.bazel.lock` are compared with an explicit observed digest map and mismatches produce Bazel-shaped checksum diagnostics; no V1 registry client, hasher, writer, hidden lockfile, replay/error-mode state machine, DICE key, or materializer was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `lockfile-error-mode-registry-hash`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: computing registry file hashes, HTTP/file registry clients, lockfile write/update/refresh modes, hidden lockfiles, same-daemon stale-registry replay, DICE-owned registry inputs, and materialization remain later Stage 5.2/5.6 work

### Stage 5 yanked-version environment allowlist substrate

Status: Partially landed
V2 commit(s): `5a5a69a9`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 yanked-version environment allowlist checkpoint"
Source inspected: `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py` and `slug-v1-archive:app/slug_bzlmod/src/registry.rs`; no env-specific allowlist implementation or fixture was imported
Bazel oracle: Bazel 9.1.1 `yanked-version-env-allowlist` fixture using `BZLMOD_ALLOW_YANKED_VERSIONS=yyy@1.0.0`
V2 fixture: `yanked-version-env-allowlist`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only env value parsing into V2: absent/empty rejects, `all` allows all, and comma-separated `module@version` entries become a `YankedVersionPolicy::AllowList`; no V1 process environment plumbing, DICE key, lockfile writer, command-line precedence logic, or same-daemon replay logic was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `yanked-version-env-allowlist`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: process env wiring into DICE-owned bzlmod keys, env-change invalidation, command-line/env precedence, selected-yanked lockfile writing, and same-daemon replay remain later Stage 5.2/5.6 work

### Stage 5 bzlmod DICE environment key substrate

Status: Partially landed
V2 commit(s): `6f5099b9`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 bzlmod DICE environment key checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/dice_graph.rs`, `slug-v1-archive:tests/core/bzlmod/test_plan61_guardrails.py`
Bazel oracle: Bazel 9.1.1 `yanked-version-env-change` fixture proving command env changes alter yanked-version policy behavior
V2 fixture: `yanked-version-env-change`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Added only key-shaped bzlmod semantic input structs into V2: lockfile mode and parsed environment policy participate in equality, hash, and stable serialization for resolved graph keys; no V1 DICE compute implementation, async locking, registry client, lockfile replay, extension execution, or materializer was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `yanked-version-env-change`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: actual DICE `Key` wiring, digest producers for files/env/registries, registry clients, lockfile replay modes, module extension keys, and same-daemon materialization replay remain later Stage 5.2/5.4/5.6 work

### Stage 5 bzlmod command/environment policy key substrate

Status: Partially landed
V2 commit(s): `1621bf26`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 yanked command/environment policy checkpoint"
Source inspected: No V1 compute code imported for this slice; it extends the prior Stage 5 yanked-policy/DICE substrate from Bazel-observed behavior
Bazel oracle: Bazel 9.1.1 `yanked-version-command-env-union` fixture proving `--allow_yanked_versions` and `BZLMOD_ALLOW_YANKED_VERSIONS` combine as a union
V2 fixture: `yanked-version-command-env-union`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Added a command-policy key alongside the environment-policy key, made resolved bzlmod DICE inputs include both policies in equality/hash/stable serialization, and modeled the effective yanked-version policy as their union; no V1 DICE compute, CLI execution path, lockfile writer, registry client, or same-daemon replay logic was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `yanked-version-command-env-union`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-and-repository-graph.md`
Residual risk: actual DICE `Key` wiring, command flag plumbing into evaluation, selected-yanked lockfile writes, and same-daemon command/env replay remain later Stage 5.2/5.6 work

### Stage 5 module-extension recorded-input lockfile substrate

Status: Partially landed
V2 commit(s): `2f4664fa`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 module-extension recorded file lockfile error checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/lockfile.rs`
Bazel oracle: Bazel 9.1.1 `module-extension-lockfile-error-recorded-file` fixture proving `--lockfile_mode=error` rejects stale module extension FILE recorded inputs
V2 fixture: `module-extension-lockfile-error-recorded-file`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only the visible recorded-input behavior into V2: `FILE:<label> <digest>` lockfile entries parse into typed recorded-file inputs, unknown recorded input values are preserved as raw JSON, and explicit observed digest maps produce the Bazel-shaped stale recorded-file diagnostic; no V1 lockfile writer, hidden lockfile replay, file hashing, module extension execution, DICE key, or materializer was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `module-extension-lockfile-error-recorded-file`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-checkpoint-evidence.md`
Residual risk: real recorded-input digest production, hidden lockfile replay, lockfile update/refresh/error lifecycle, module extension execution, and same-daemon invalidation remain later Stage 5.6 work

### Stage 5 module-extension recorded-environment lockfile substrate

Status: Partially landed
V2 commit(s): `5357e84e`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 module-extension recorded environment lockfile error checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/lockfile.rs` for recorded-input orientation only
Bazel oracle: Bazel 9.1.1 `module-extension-lockfile-error-recorded-env` fixture proving `--lockfile_mode=error` rejects stale module extension ENV recorded inputs
V2 fixture: `module-extension-lockfile-error-recorded-env`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only the visible recorded-environment behavior into V2: `ENV:<name> <value>` lockfile entries parse into typed recorded-env inputs, unknown recorded input values remain raw JSON, and explicit observed environment maps produce the Bazel-shaped stale-env diagnostic; no V1 process environment plumbing, lockfile writer, hidden lockfile replay, module extension execution, DICE key, or materializer was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `module-extension-lockfile-error-recorded-env`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-checkpoint-evidence.md`
Residual risk: real process-environment capture into DICE keys, hidden lockfile replay, lockfile update/refresh/error lifecycle, module extension execution, and same-daemon invalidation remain later Stage 5.6 work

### Stage 5 visible lockfile version substrate

Status: Accepted for the DICE read boundary
V2 commit(s): `64b43202`, `6d354e10`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 lockfile version error checkpoint"; [Stage 5 evidence shard 2](./05-bzlmod-checkpoint-evidence-2.md), entry "Stage 5 visible-lockfile v28 DICE read"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/lockfile.rs` for early surface orientation only; implementation is grounded directly in Bazel 9.2.0 commit `8220c6198837d5c13d53fea211cf3282aa12408a` `BazelLockFileFunction.java` and `BazelLockFileValue.java`
Bazel oracle: Bazel 9.2.0 `lockfile-version-error` fixture proving `--lockfile_mode=error` rejects unsupported visible lockfile versions with query exit code 48; the read packet does not claim the external exit transport
V2 fixture: `lockfile-version-error`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: The earlier V2 validator is now corrected to visible lockfile version 28 and consumed by a real workspace-scoped DICE key. The key mirrors Bazel's first Java-ASCII marker and signed-32-bit scan before JSON parsing, preserves semantic EMPTY/equality, and recovers across retained create/edit/delete/recreate transitions; no V1 reader/writer, hidden replay, registry client, or materializer was imported.
Validation: full `slug_bzlmod_v2`, `slug_loading_v2`, and `slug_core_v2` suites; focused scan/equality/lifecycle activation tests; formatting, diff, archive checks; independent final review `ACCEPT`
Residual risk: Registry/yanked hash enforcement and production, command-owned writes, exact external exit 48, hidden lockfiles, and later replay/materialization remain serial Stage 5 work.

### Stage 5 registry/yanked owner design

Status: Accepted as an oracle-first replan
V2 commit(s): N/A (documentation-only design checkpoint)
Companion evidence: [Stage 5 evidence shard 2](./05-bzlmod-checkpoint-evidence-2.md), entry "Stage 5 registry/yanked resolution owner design"
Source inspected: no V1 registry client was selected; ownership is grounded directly in pinned Bazel 9.2 registry, module-discovery, resolution, yanked, RepoSpec, and lockfile-update source
Bazel oracle: accepted pinned update/refresh and command/environment-union fixtures are insufficient; older version-26/local-registry fixtures remain non-acceptance corroboration
Expected evidence artifact: one controlled loopback HTTP registry fixture pinning version-28 update replay, refresh refetch, recorded absence, checksum enforcement, error precedence, and no write after failure
Design summary: Final selected-yanked and registry-hash products are post-MVS in Bazel, so the superseded pre-MVS unified packet is rejected. The serial replacement is controlled oracle, DICE-owned policy/IO, request transport, per-module discovery, MVS, selected-yanked/RepoSpec aggregation, then command-owned writing.
Validation: pinned-source/live-substrate/fixture audits and independent corrected-design review `ACCEPT`
Residual risk: The controlled remote oracle, DICE-owned registry policy/IO,
and primitive command/daemon transport are accepted through `2777b6f8`.
Per-module discovery, MVS, selected-yanked/RepoSpec aggregation, semantic
writing, extensions, and materialization remain pending; no V1 cache, pure
MVS helper, raw writer, or process-global semantic state is authorized.

### Stage 5 registry checksum lockfile error substrate

Status: Partially landed
V2 commit(s): `5ba0180d`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 missing registry checksum lockfile error checkpoint"
Source inspected: `slug-v1-archive:app/slug_bzlmod/src/lockfile.rs` for lockfile-surface orientation only
Bazel oracle: Bazel 9.1.1 `lockfile-error-missing-registry-hash` fixture proving `--lockfile_mode=error` rejects missing registry checksum entries with query exit code 48
V2 fixture: `lockfile-error-missing-registry-hash`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools.v2_oracle --update-expected`
Implementation summary: Rewrote only the visible lockfile missing-registry-checksum behavior into V2: callers pass required registry file URLs and the parsed `registryFileHashes` map must contain them, otherwise V2 emits the Bazel-shaped missing checksum diagnostic; no V1 registry client, lockfile writer, refresh/update state machine, DICE key, or materializer was imported
Validation: `cargo test -p slug_bzlmod_v2`; Bazel oracle run for `lockfile-error-missing-registry-hash`; bundled `pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py`; Stage 5 guardrail grep recorded in `05-bzlmod-checkpoint-evidence.md`
Residual risk: real required-URL discovery, registry fetching/hash production, lockfile update/refresh/error lifecycle, hidden lockfiles, and same-daemon registry invalidation remain later Stage 5.6 work

### Stage 5 lockfile mode policy substrate

Status: Partially landed; read side accepted
V2 commit(s): `f065e5df`, `6d354e10`
Companion evidence: [Stage 5 evidence shard 1](./05-bzlmod-checkpoint-evidence.md), entry "Stage 5 lockfile mode off policy checkpoint"; [Stage 5 evidence shard 2](./05-bzlmod-checkpoint-evidence-2.md), entry "Stage 5 visible-lockfile v28 DICE read"
Source inspected: V1 only for early mode-policy orientation; the live read owner is grounded directly in pinned Bazel 9.2.0 lockfile source
Bazel oracle: Bazel 9.2.0 `lockfile-mode-update-refresh` and `lockfile-version-error`
V2 fixture: owner-local retained DICE mode/equality/recovery tests; accepted Bazel fixtures remain evidence for later registry/write packets
Expected evidence artifact: `off` has no visible workspace-file dependency; update/refresh/error use the observed file with pinned read precedence and retained mode restoration
Implementation summary: Existing pure `LockfileMode` helpers now drive the bzlmod-owned visible read key. `off` returns before file observation; update/refresh/error read through the neutral workspace key, and update→off→update is request-local and recoverable in retained loading/runtime graphs. No writer, refresh registry policy, hidden replay, or materializer was imported.
Validation: full bzlmod/loading/core suites; focused activation dependency and A→B→A regressions; formatting, diff, archive checks; independent final review `ACCEPT`
Residual risk: Registry cache/refetch semantics, produced hashes and selected-yanked replay, exact update/refresh/error enforcement, command-owned semantic writes, and hidden lockfiles remain later serial packets.

## Rejection Template

Use this when a V1 surface should not be imported:

```text
Surface:
Reason rejected:
Replacement V2 owner:
Bazel oracle:
Cleanup needed in V1 archive docs:
```

## Validation

The ledger is documentation, but any entry moved out of `Proposed` must cite the
landed validation command in the owning stage plan. A first-real-build segment
also needs its generated Bazel oracle and an integration result, not only a
unit test of a standalone data model.

Doc-only validation:

```bash
git diff --check -- thoughts/shared/plans/slug-v2-subplans/09-v1-extraction-ledger.md
```

## Landed Evidence

### Stage 2 DICE and starlark-rust root-evaluation packet

Status: Partially landed
Source ref/commit(s): retained active-tree
`dice/dice/src/{api/dice.rs,api/key.rs,api/computations.rs}` and
`starlark-rust/starlark/src/{eval.rs,eval/runtime/evaluator.rs}`; Buck2
`088c75c7e36805df99c3de29062baa95db700b8b`
`app/buck2_common/src/file_ops/{dice.rs,metadata.rs}`; inspected V1
`e218054d4c796655939b968d90208b185decb352` interpreter delegate, globspec,
and watcher only as rejection/reference material
V2 commit(s): `3659b0f9`, `35612655`
Source class: retained Buck2-derived DICE/Starlark runtime and compact utility
shapes behind V2-owned inputs; V1 reference-only behavior
Reusable primitive or lesson: retain one DICE owner and transaction, injected
immutable snapshots, per-value equality, compact names, and sorted shared
directory entries; reject V1 Buck cells, labels, file-ops, global interpreter
state, globspec, and watcher policy
V2 wrapper/boundary: `slug_core_v2::runtime::WorkspaceRuntime` owns one
workspace DICE instance; file and directory snapshots enter one updater/commit;
root and package loading share its transaction; `WorkspaceDirectoryKey` is
demand-driven and reads no filesystem state
Bazel oracle: Bazel 9.2.0 generated
`glob-directory-invalidation` create/rename/delete expectations at Bazel commit
`8220c6198837d5c13d53fea211cf3282aa12408a`; earlier `simple-rule-action`
remains the first root/action reference
V2 fixture: `glob-directory-invalidation` is generated and independently
verified; this first half establishes inputs only and does not claim Slug query
parity
Validation:
`CARGO_TARGET_DIR=/tmp/slug-m1-directory-target CARGO_BUILD_JOBS=1 cargo test
-p slug_core_v2 -p slug_loading_v2 -p slug_server_v2 -p slug_analysis_v2
-p slug_cli_v2`; `cargo fmt --all -- --check`; `git diff --check`; Sol-low
post-review `ACCEPT`
Decision: adopt the retained DICE/Starlark primitives and Buck2's compact,
sorted directory-value lesson behind V2 identities. The first eager
all-directory evidence API was rejected in review; production now computes no
directory key until a semantic consumer requests it.
Residual risk: the migration observer still scans the full workspace. The
Stage 4 package-listing consumer and activation evidence landed separately in
`de835cdc`; fine-grained watcher input remains open. Bazel-shaped configured
target/action coverage and REAPI execution remain incomplete beyond their
owning partial packets.

### Stage 4 DICE-prepared package listing and Starlark glob packet

Status: Partially landed
Source ref/commit(s): retained active-tree DICE and starlark-rust; Buck2
`088c75c7e36805df99c3de29062baa95db700b8b`
`app/buck2_common/src/package_listing/{dice.rs,interpreter.rs,listing.rs}` and
`app/buck2_interpreter_for_build/src/interpreter/{module_internals.rs,globspec.rs,functions/path.rs}`;
V1 `e218054d4c796655939b968d90208b185decb352` globspec, calculation delegate,
and watcher inspected only as rejection/reference material
V2 commit(s): oracle `19451b23`; implementation `de835cdc`
Source class: selectively ported Buck2 prepared-listing architecture and
compact immutable utility shapes behind V2-owned Bazel package identities;
V1 behavior reference only
Reusable primitive or lesson: gather a package listing asynchronously through
DICE, then synchronously filter it during Starlark evaluation; retain
`CompactString`, immutable `Arc` slices, `Dupe`, `Allocative`, sorted values,
and key-specific `ActivationTracker` evidence
V2 wrapper/boundary: `PackageListingKey` recursively consumes only
`WorkspaceDirectoryKey`, prunes nested BUILD package boundaries, and feeds one
prepared listing to `PackageLoadKey`; global and native glob calls never read
the filesystem or suspend the evaluator
Bazel oracle: Bazel 9.2.0 generated `glob-callable-contract` and
`glob-directory-invalidation` fixtures at Bazel commit
`8220c6198837d5c13d53fea211cf3282aa12408a`; semantic source anchors are
recorded in the Stage 4 owner plan
V2 fixture: exact callable defaults, list/tuple inputs, explicit excludes,
directory inclusion, macro context, empty-match/type errors, and retained-DICE
create/rename/delete plus package-boundary transitions
Implementation summary: replaced the unused data-only glob key and direct
filesystem glob traversal with a compact sorted package listing. Implemented
global `glob()` and `native.glob()`, recorded used specs in loaded packages,
rejected unreviewed syntax and participating symlinks explicitly, and proved
that package loads consume the listing through one async DICE boundary.
Validation:
`CARGO_TARGET_DIR=/tmp/slug-m1-glob-target CARGO_BUILD_JOBS=1 cargo test
-p slug_loading_v2 -p slug_core_v2 -p slug_server_v2 -p slug_analysis_v2
-p slug_cli_v2`; `cargo fmt --all -- --check`; ownership and forbidden-surface
greps; `git diff --check`; Sol-low post-review `ACCEPT`
Decision: adopt Buck2's prepared-listing architecture and retained compact
utilities, but keep Bazel callable semantics and V2 key identity authoritative.
Activation evidence distinguishes no activation for an untouched cached key
from `Reused` after dependency validation.
Residual risk: the observer is still a full-workspace migration scanner;
symlink resolution, full Bazel glob syntax, ignored-path policy,
repository-aware identity, query exposure, and configured analysis remain
owned by later packets.

### Stage 4 private Host glob segment-candidate owner

Status: Landed, private and dormant
Source ref/commit(s): Bazel
`8220c6198837d5c13d53fea211cf3282aa12408a`
`PatternWithoutWildcardProducer`, `PatternWithWildcardProducer`,
`DirectoryListingFunction`, `GlobsFunction`, `GlobValue`, `GlobsValue`, and
`UnixGlob`; Buck2 baseline
`088c75c7e36805df99c3de29062baa95db700b8b` only for the already-approved
shared immutable, `Dupe`, `Allocative`, and compact value patterns; V1
`e218054d4c796655939b968d90208b185decb352` glob/loading code rejected and
retained as reference only
V2 commit(s): matcher oracle `9f42c3e5`; implementation/evidence `bd12c015`
Source class: V2-owned Bazel-parity rewrite using retained DICE/path
observation APIs; no Buck or V1 glob semantics, traversal, key ownership, or
consumer code imported
Reusable primitive or lesson: one shared raw-name-sorted candidate slice,
temporary work vectors, complete-only equality, and a batched matched-symlink
frontier; no retained standard map/set/string/vector or matcher dependency
V2 wrapper/boundary: private Unix-dormant
`HostGlobSegmentCandidatesKey` consumes one Host typed directory listing plus
only reached base/literal/matched path resolutions. It owns one validated raw
literal/simple-`*` segment and semantic candidate/error projection, but no
package boundaries, recursive traversal, include/exclude composition, parser,
evaluator retry, events, or callers.
Bazel oracle: pinned Bazel 9.2 callable, POSIX dirent, and Linux raw-name glob
evidence proves exact question-mark rejection, leading-dot behavior,
non-adjacent stars, raw-byte identity/order, symlink/special classification,
and warm restoration
Validation: focused 19, full loading 73, workspace 36, and bzlmod 387 tests;
all doctests; 20 GNU-Windows no-run executables; exact +1,605/-0 scope/caps;
format, diff, archive, credential, forbidden-surface, event, caller, and
process guards; three terminal corrected latest-diff reviews
Decision: retain only the approved compact value/worklist utility patterns
from the Buck baseline. Reject V1 glob behavior and ownership. The private
owner remains dormant until a separately reviewed Host package-boundary
projection and later recursive composition exist.
Residual risk: selected-root/no-package/deleted/ignored/subpackage states are
not yet represented. Pinned Bazel 9.2 treats a nested `MODULE.bazel` without a
BUILD marker as ordinary traversal; its retained incorrect-repository branch
is unreachable, so no nested-repository state is required. Multi-segment and
`**` traversal, native-Windows byte ordering, regular-or-special
BUILD/`.bzl` acquisition, parser/evaluator retry, and consumer publication
remain later packets.

WP1088 operational routing correction (2026-10-10): external segments now share
original route/raw relative-directory storage and reuse current repository path
resolution, including an explicit repository-root target, before namespace-aware
listing. Exact child observation Arcs/full Needs and raw OS names are preserved;
Root Host/catalog and semantic source-byte cutoff remain distinct. No new donor,
interner/cache or global owner. Necessary inherited route/path/request copies remain
accounted; ignored absolute-child and raw diagnostic String allocations were removed.
Inline segment key24→40B/path key280B unchanged; Arc heap cost is separate. Focused
58/direct Core-CLI/independent FINAL accept this ownership fix. ONE original-profile
native used207.211MiB/256, then WorkDeadline/source243 before prior245; no actual/tmp
advance or full producer/wholeheap fit claim. [Receipt](wp1088-external-glob-source-owner-2026-10-10.json).

### Stage 4 public Host root-package boundary projection

Status: Landed, public and dormant
Source ref/commit(s): Bazel
`8220c6198837d5c13d53fea211cf3282aa12408a`
`DirectoryDirentProducer`, `PackageLookupFunction`, `PackageLookupValue`,
`IgnoredSubdirectoriesFunction`, and `LocalRepositoryLookupFunction`; Buck2
baseline `088c75c7e36805df99c3de29062baa95db700b8b` only for the already
approved shared immutable, `Dupe`, `Allocative`, and complete-only DICE
patterns; V1 `e218054d4c796655939b968d90208b185decb352` loading/glob code
rejected and retained as reference only
V2 commit(s): boundary oracle `85ba4975`; implementation/evidence `ad6751ef`
Source class: V2-owned Bazel-parity projection over retained private Host
ignore and package-lookup owners; no Buck or V1 lookup, traversal, identity,
consumer, or representation code imported
Reusable primitive or lesson: one semantic workspace/package key,
`PathOutcome<Arc<Result<...>>>`, opaque complete values, cheap shared clones,
and key-specific activation/dependency evidence
V2 wrapper/boundary: public dormant `HostRootPackageBoundaryKey` computes
repository ignore first and exposes only ordinary/deleted continue,
ignored/package stop, selected package-path root, and typed error/Need
propagation. Marker basename, ignore match, invalid-name details, physical
path, and private state remain opaque.
Bazel oracle: exact pinned Bazel 9.2 six-state `glob-package-boundaries`
fixture proves ordinary, deleted-BUILD, and nested-MODULE continuation plus
actual-subpackage, ignored, and ignored-plus-deleted stops
Validation: focused 7 twice; full bzlmod 210 units plus integrations, loading
73, workspace 36, and all doctests; 20 GNU-Windows no-run executables; exact
three-file +1,133/-0 scope/caps; formatting, archive, public-surface,
dependency/caller, event, credential, process, and forbidden-surface guards;
independent correction rereview `ACCEPT`
Decision: retain only the approved compact value and DICE utility patterns
from the Buck baseline. Reject V1 behavior/ownership. Keep the projection
dormant until a separately reviewed private Host traversal composes it.
Residual risk: multi-segment and standalone-`**` traversal, operation
filtering, final deduplication, native-Windows byte ordering,
regular-or-special BUILD/`.bzl` acquisition, parser/evaluator retry, and
consumer publication remain later packets. Nested `MODULE.bazel` without
BUILD continues and no incorrect-repository detector is authorized.

### Stage 4 private Host glob traversal owner

Status: Landed, private and dormant
Source ref/commit(s): Bazel
`8220c6198837d5c13d53fea211cf3282aa12408a`
`GlobComputationProducer`, `FragmentProducer`, `DirectoryDirentProducer`, and
`GlobTestBase`; Buck2 baseline
`088c75c7e36805df99c3de29062baa95db700b8b` only for approved immutable,
`Dupe`, `Allocative`, and compact-worklist patterns; V1 glob/loading retained
as rejected reference only
V2 commit(s): traversal oracle `5abff72e`; implementation/evidence in this
commit
Source class: V2-owned Bazel-parity traversal over retained Host observations;
no Buck/V1 glob semantics, traversal, ownership, consumer, or JVM machinery
imported
Reusable primitive or lesson: shared `Arc` slices, temporary `VecDeque`, and
the existing `SmallSet` only for multi-`**` visitation; no dependency, cache,
interner, retained standard collection, or global registry
V2 wrapper/boundary: private Unix-dormant `HostGlobTraversalKey` owns one
checked full pattern and operation, composes segment candidates with
root-package boundaries, and returns sorted/deduplicated raw matches or exact
complete-error-before-Need state. It has zero production callers.
Bazel oracle: exact nine-label Bazel 9.2 traversal row plus the protected
six-state boundary row in `glob-package-boundaries`
Validation: focused traversal 13, direct boundary 7, full loading 86,
workspace 36, bzlmod 394, doctests, GNU-Windows no-run linkage, formatting,
diff/scope/caller/dependency/IO/lock/event guards, and independent final
`ACCEPT`
Decision: retain only the approved compact utility patterns. Reject V1
behavior and all JVM/Bazel production delegation. Keep the traversal dormant
until a separate private loading adapter consumes one full pattern/operation.
Residual risk: consumer/callable transactions, include/exclude/`allow_empty`,
BUILD/`.bzl` acquisition, external repositories, SUBPACKAGES, native-Windows
byte ordering, and lone-surrogate parity remain later packets.

### Stage 6 depset/provider/rule context tests

Status: Partially landed
V2 commit(s): `9e519f97`, `ed636308`, `aa9b820f`
Source inspected: `slug-v1-archive:app/slug_build_api_tests/src/interpreter/rule_defs/depset.rs`, `slug-v1-archive:app/slug_build_api_tests/src/interpreter/rule_defs/provider/collection.rs`
Bazel oracle: Bazel 9.1 depset/provider probe expectations captured in the V1 tests plus V2 oracle fixture scaffolds
V2 fixture: `depset-orders-and-rejections`, `custom-rule-analysis-basic`, `ctx-attrs-files-executable`, `default-info-runfiles-executable`, `provider-output-group-basic`
Expected evidence artifact: Stage 1 oracle expected output remains placeholder until V2 configured-target analysis can execute fixtures
Implementation summary: Rewrote behavior into V2 depset/provider/context substrates without importing V1 Buck labels, `transitive_set` coercions, or direct-local assumptions. On 2026-07-14, replaced recursive by-value depset storage with immutable shared `Arc` nodes and child slices; composition preserves child identity and flattening is explicit. Retained Buck2 `FxHashSet` is used only for flattening deduplication. The V1 nested-set sources remain behavior/reference inputs, not imported Buck-facing code.
Validation: `CARGO_TARGET_DIR=/tmp/slug-v2-core-runtime-target CARGO_BUILD_JOBS=1 cargo test -p slug_build_api_v2 depset --no-fail-fast`; the focused structural regression proves shared child identity; `cargo test -p slug_analysis_v2`; `py -3 -B tools/v2_oracle list`; Stage 6 shortcut grep recorded in `06-analysis-toolchains-and-actions.md`
Residual risk: Starlark evaluator integration and Slug-side Bazel oracle execution remain pending

### Stage 6 Zabel-informed retained depset core design

Status: Architecture accepted in
`WP-6-7A-dense-retained-depset-action-import-r1`; implementation and proof
terminally accepted in
`WP-6-7A-dense-retained-depset-action-import-implementation-r1`
Primary design reference: Zabel
`0795445f3ab60f4e49070bdd0b94425c5610f73a` generic/File depset, retained
nested-set, traversal, fingerprint, action-import, and architecture sources;
Buck2 `088c75c7e36805df99c3de29062baa95db700b8b` transitive-set nodes and
traversals remain optional sources for later measured refinements
Bazel oracle: pinned Bazel 9.2 `DepsetTest`, `NestedSetTest`,
`NestedSetTopologyTest`, `NestedSetFingerprintCacheTest`, and freshly generated
fixture results; Zabel fixtures are scenario inputs, never semantic authority
V2 fixture: extend `depset-orders-and-rejections` with topological aliases,
distinct equal leaves, diamonds, empty incompatible children, multi-child
depth, validation precedence, and supported-limit stack safety; add direct
Args/action-input consumption and cross-owner provider fixtures
Implementation summary: independently implement a Rust dense retained store
starting from Zabel's packed rows and Bazel-specific construction/traversal
algorithms, specialized File storage, external producer references, late
materialization, direct action import, and invocation-local caches. Copy no
Zabel production code. Treat the current `Arc` DAG as migration scaffolding.
Retain the declared Bazel order and exact construction-time validation, while
permitting internal traversal selection and work at consumption time when every
observable result and error boundary remains exact. Consider Buck2 ideas only
after this baseline works and measurements identify a concrete improvement; do
not expose Buck2 tset orders, projections, reductions, BFS/DFS, or coercion.
Validation: exact Bazel 9.2 outputs and diagnostics plus retained-byte,
allocation, composition, cold/warm flatten, direct-consumption, and realistic
rules_cc/rules_rust fan-in measurements; `Allocative`, release, DICE-identity,
action-projection, and stack-safety tests
Decision: select the Zabel-informed packed/dense Bazel-specialized design as
the starting point; Buck2-inspired changes require later focused measurements
Residual risk: Starlark value identity/equality, cross-owner topology lifetime,
cache bounds, exact topological alias behavior, action/Aquery topology, and
Bazel ActionKey projections remain part of the gate

### Stage 6 generic Args/spawn/artifact-symlink category

Status: Architecture accepted in
`WP-6-7A-generic-args-spawn-symlink-category-architecture-r2`; configured-
action-environment prerequisite implementation terminally accepted in
`WP-6-7A-configured-action-environment-owner-implementation-r1`
Primary design reference: Bazel 9.2 `Args`, `StarlarkCustomCommandLine`,
`StarlarkActionFactory`, public Args/action APIs and symlink implementations;
Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a` is peer architecture and
optimization guidance only
Authenticated consumer: rules_cc 0.2.17
`cc/private/rules_impl/fdo/fdo_context.bzl` SHA-256
`91b7b46c515b4773d5a241e699027212f679ab93160cc79218bd687eac51d5b7`
and `cc/private/cc_common.bzl` SHA-256
`5e6ab737945b487759c9f039c77a066dc65bbe15cf590b566fe86029cc610762`
Implementation summary: the bounded prerequisite now derives the canonical
fixed-map/inherited-name environment from the sole structural option vector
and one process-latched Host fact, preserves it through structural
configuration and Exec conversion, and composes it with action-fixed values.
It retains sorted compact `Arc` slices with `CompactString`, `Dupe`, and
`Allocative`; it imports no V1/Buck2/Zabel semantic owner, retained mutable map,
interner, cache, DICE key, parser, action, or ruleset branch. Planned successors
remain one evaluator-local Args recipe finalized into typed immutable segments,
one dense-topology-aware input/tool owner, one common run/run_shell SpawnSpec,
canonical execution-requirement maps, Host-flavored normalized executable
paths, and tagged artifact/unresolved/authenticated-absolute symlink targets.
`cc_common` and `cc_internal` remain ordinary Starlark consumers/bridges, not
Rust rule or parser owners.
Decision: review the whole non-callback category architecture before the
bounded environment and scalar/FDO implementation successors; generated
artifact path bytes are Slug-native until M9, map equality ignores insertion
order, and callbacks, directory expansion, runtime paramfile decisions,
inherited client-value resolution and new execution/REAPI behavior remain
deferred
Residual risk: exact snapshot/freeze timing, repository-mapped label rendering,
FilesToRun/runfiles topology, action-owner execution context, client-
environment execution invalidation, unresolved symlink configuration and
migration from raw action vectors require the frozen successor proofs

Validation: exact pinned Bazel option/default/Exec/composition regressions;
all modeled Host OS classes; Windows path and 8.3 rejection; configuration and
environment A/B/A; concurrent one-read Host latching; public dependent tests;
and 597 production / 489 proof / 1,086 total Rust-line caps. Independent
terminal review returned `ACCEPT`.

WP863's immutable link Args adds only a traced/freezable evaluator adapter over
the existing shared feature model and original variable owner. Current-heap
expansion enters the accepted scalar recipe/parameter policy pipeline; it adds
no retained action representation, utility import, identity owner, interner or
cache. Module freeze preserves original variable/cache seeds. Registration
snapshot timing remains Slug-native; nested identity hashing and execution-time
expansion stay deferred. WP864 appends Gcc to the same retained format enum and
uses existing phase scratch allocation/serializer/publication boundaries; no
container or owner changes. No performance claim or new donor disposition.

The finite link resource registration slice adds a one-byte optional kind to
existing SpawnSpec equality, with static pinned identity metadata and no retained
Value/closure/float/label/digest duplication. Existing source manifests retain
authority; failed authority and execution remain closed. No donor/container/
cache/key/locking change or measured allocation/performance improvement.

The active bounded basic Args/run/symlink successor's first pre-review returned
`REPLAN` while accepting the environment dependency and borrowed sink. Its
focused correction binds mutable Args to the starlark-rust evaluator heap,
rejects Windows short-path candidates without a filesystem observation, reuses
the existing depset publication comparator for manual Spawn/ActionSpec equality,
and admits the generic custom tuple allowlist plus Starlark-function depth check
that authentic rules_cc invokes before its absolute symlink. No parser, set,
FDO, C++ action, second graph walk, or Zabel semantic owner is introduced. The
focused correction rereview returned `ACCEPT` and authorized the now-frozen R1
implementation only within that contract.

R1 implementation terminal review subsequently returned `REPLAN`: the action
owners themselves pass, but unchanged authentic rules_cc demonstrates that the
older string-backed `DefaultInfo.files` target projection bypasses typed
artifact identity, configured evaluation lacks its loaded recursive source
manifest, and equality-only A/B/A evidence does not prove DICE cutoff.

The active R2 correction reuses the already accepted dense `AnalysisDepset`,
`AnalysisArtifact`, iterative materializer, shared publication-equality state,
compact immutable source manifest and parent-key DICE test patterns. It imports
no V1/Buck2/Zabel provider, graph, interner, parser, action, scheduler, cache or
identity. Bazel 9.2 `FileConfiguredTarget`, `DefaultInfo`, `FileProvider` and
the existing Args/action sources remain authority; Zabel remains peer
architecture/optimization guidance only. Independent architecture acceptance
returned `ACCEPT`; correct the frozen R1 Rust candidate only within that
contract.

R2 terminal status: `ACCEPT`. The implementation publishes typed
source/generated/declared `DefaultInfo.files`, hands the recursive source
manifest into configured evaluation, proves parent-key DICE cutoff, and owns
scalar Args/run/artifact/absolute-symlink state in one generic retained action
model. The authenticated direct-source rules_cc FDO configured-analysis route
passes without a C++/FDO/parser branch; typed-action aquery/execution/ActionKey/
REAPI projection remains explicitly deferred. Validation passed at 1,849
production, 1,050 proof, and 2,899 total added Rust lines; four core failures
and three archive-path findings were independently reproduced or identified as
unchanged frozen-base state. The active
`WP-6-7A-noncallback-vector-args-paramfiles-implementation-r1` draft fills the
accepted retained recipe with sequence/depset vector calls, non-callback
transforms, param-file policy, and typed Args-backed write. Its terminal review
accepts the compact recipe and shared publication design but returns `REPLAN`:
Bazel typed binding validates a supplied sequence/depset source before callback
handling, and the one-line no-op sink test adapter was outside the proof
allowlist. Active R2 corrects only that evaluator validation seam and formally
admits the frozen adapter; it imports no donor utility or semantic owner and
leaves all retained representation, hashing, clone-cost, and memory-accounting
decisions unchanged. Focused correction and terminal rereview returned
`ACCEPT`; all owner/direct-dependent suites and hygiene gates pass within the
packet caps. Commit `a01a23fe7` freezes the implementation. The first
default-context Spawn-envelope design returned `REPLAN` for treating
`resource_set` as a direct dictionary and for failing to detect
executable-attribute-backed FilesToRun association. R2 corrected those owners
but returned `REPLAN` because top-level and sequence-nested tools depsets take
different Bazel association branches. Active R3 extends only the one retained
action owner, accepts omitted/`None` resource callbacks, forwards
scope-separated executable-Artifact provenance, validates top-level depset
leaves without flattening, and leaves nested depsets uninferred. Associated
Files fail closed instead of losing runfiles. It reuses the same compact Rust
utilities and imports no V1, Buck2, or Zabel action representation. Callback,
provider/runfiles expansion, named-exec-group, directory, and execution breadth
remains deferred.
Independent focused R3 correction review returned `ACCEPT`; no V1 extraction
decision or peer semantic ownership changes.

Commit `bfe6f2690` terminally accepts the complete default-context
non-callback Spawn envelope. The corrected evaluator binding pass, one typed
run/run-shell owner, scoped executable provenance, compact retained values and
publication proofs require no V1 extraction and import no Buck2/Zabel semantic
owner. Typed FilesToRun/runfiles expansion is now the next standard-provider
category; callbacks, named exec groups and execution remain separate.

The zero-Rust category architecture is independently `ACCEPT`. It reuses the
existing dense depset/artifact utilities and one provider/action owner; no V1,
Buck2, or Zabel representation is extracted. Four bounded successors cover
typed provider core, runfiles values/DefaultInfo, support actions, and Spawn
expansion without future schema replacement.

The typed provider-core successor is terminally `ACCEPT`. It uses existing
Rust-native Artifact, dense depset, compact map, Arc, and publication-equality
owners; no V1, Buck2, or Zabel representation is extracted. The terminal
schema correction reserves the final typed RetainedRunfiles and
RunfilesSupport fields now, so the runfiles-value successor adds behavior
rather than replacing the provider or support layout.

### Stage 6 recursive configured custom-rule analysis

Status: Partially landed
Source ref/commit(s): Buck2
`088c75c7e36805df99c3de29062baa95db700b8b`
`app/buck2_analysis/src/analysis/{calculation.rs,env.rs}` and
`app/buck2_build_api/src/analysis/registry.rs`; V1
`slug-v1-archive:app/slug_analysis/src/analysis/calculation.rs` at
`e218054d4c796655939b968d90208b185decb352` inspected as reference only
V2 commit(s): oracle `9e6a4450`; implementation `4f4599e0`
Source class: selectively translated Buck2 recursive DICE calculation,
prepared dependency environment, target-local action-registry ownership, and
compact utility shapes behind V2-owned Bazel identities; V1 freeze/evaluation
lessons only
Reusable primitive or lesson: one semantic configured-target key recursively
computes unique dependencies in parallel, restores declared order before
evaluation, and returns owned provider/action facts; structural provider
identity must survive Starlark export and freeze
V2 wrapper/boundary: `ConfiguredTargetAnalysisKey` consumes `PackageLoadKey`
and root-repository `attr.label_list` dependencies in the retained workspace
transaction. `ProviderId` is `.bzl` source label plus exported name;
`AnalysisResult` owns ordered direct dependency keys, returned providers,
`DefaultInfo.files`, target-local actions, and diagnostics.
Bazel oracle: Bazel 9.2.0 at immutable commit
`8220c6198837d5c13d53fea211cf3282aa12408a`
V2 fixture: `recursive-custom-rule-providers-actions`
Expected evidence artifact: generated cquery/aquery oracle at `9e6a4450`;
focused Slug structural and exact activation regressions at `4f4599e0`
Implementation summary: removed the parallel digest-only analysis identity and
direct production helper; retained rule schemas and invocation dependency
values; added frozen string-field provider constructors and owned decoding;
made returned providers/`DefaultInfo.files` authoritative; kept actions
target-local; and wired recursive analysis through the daemon's retained DICE
transaction. Graph values reuse `CompactString`, `SmallMap`, `SmallSet`,
immutable `Arc` slices, `Dupe`, and `Allocative`.
Validation: seven-crate serial Cargo suite; exact per-key ActivationTracker
multisets for initial/identical/unrelated/edit/delete/recreate revisions;
focused external-label and structural-provider lookup tests; format/diff and
ownership greps; Sol-low post-review `ACCEPT`
Decision: adopt Buck2's computation/environment/registry ownership and compact
utility patterns, but retain V2 Bazel labels, configuration keys, provider
semantics, output paths, and oracle as authoritative. Do not import Buck cells,
V1 global registries, digest scaffolds, command-owned graphs, or action
aggregation.
Residual risk: root repository and one exact label-list/string-provider subset
only; repository mapping, transitions, general attrs/providers, query
consumers, execution, and materialization remain open. The migration observer
still scans before injecting immutable inputs.

2026-08-09 single-owner follow-up: the parallel legacy analysis key was removed
and the existing Need-aware recursive key renamed `ConfiguredNodeAnalysisKey`.
No representation or utility import changed: the retained owner still uses
structural `ConfiguredTargetKey`, immutable `Arc` results/slices,
`CompactString`, `SmallMap`/`SmallSet`, `Dupe`, and `Allocative`. Full analysis,
server, focused downstream lifecycle, archive, formatting, and independent
review accepted the migration; the two known unrelated full-suite failures are
unchanged. Root-setting request mode remains the named M2b residual before
structural/null configured-node identity.

2026-08-09 M2b follow-up: root-setting requests were removed from the DICE key.
One analysis-owned preparation path now resolves command roots and recursive
children to structural configurations, using the existing loading keys and
compact configured-target/result storage. No V1/Buck2 code or representation
was newly imported; structural/null node and classified-edge/result substrate
remain the next Stage 6 packet.

### Stage 6 first-rule analysis handoff

Status: Pending reviewer decision; current worktree only
Source inspected: `slug-v1-archive:app/slug_interpreter_for_build/src/rule.rs`
for the frozen rule-callable lifecycle; retained
`starlark-rust/starlark/src/eval.rs` for `Evaluator::eval_function`; retained
Buck2 `starlark_map` and DICE primitives remain the only runtime imports
V2 wrapper/boundary: `slug_loading_v2::StarlarkRuleImplementation` retains a
frozen implementation with the loaded package; `slug_analysis_v2::analyze_loaded_rule`
owns the prepared-context evaluation and produces the existing V2
`AnalysisResult`/`DefaultInfo`/`ActionSpec` values
Validation: focused analysis regression; clean rebuilt CLI smoke from
`tests/v2_oracle/fixtures/simple-rule-action/workspace` emitted
`dice_starlark_rule_analysis` with one analyzed target and one declared action
Decision: retain V1's freeze-before-call lesson only. Do not import V1 rule
IDs, Buck labels, global interpreter context, or action registry.
Residual risk: Starlark `DefaultInfo`/`depset` return values are placeholders
while the first vertical derives `DefaultInfo.files` from declared outputs;
full provider return decoding, attrs, DICE-owned configured-target keys, and
Stage 7 execution remain open.

### Stage 7 protobuf/Merkle identity correction

Status: Pending reviewer decision; current worktree only
Source inspected: Bazel `third_party/remoteapis/build/bazel/remote/execution/v2/remote_execution.proto` at local `3579084382`, specifically the `Action`, `Command`, `Platform`, and canonical `Directory` contracts; `slug-v1-archive:app/slug_execute/src/execute/action_digest_and_blobs.rs`
V2 wrapper/boundary: `slug_reapi_v2::{command,input_tree,proto,executor}` owns a narrow wire-compatible REAPI v2 subset. It serializes `Command`/`Action`, builds child-first `Directory` blobs from normal path segments, drives CAS discovery/upload and Execution, verifies/downloads returned outputs, and exposes the V2-owned materializer to `slug_cli_v2` for `bazel-bin` output paths.
Reusable primitive or lesson: retain V1's protobuf-blob assembly boundary and Bazel's canonical ordering rules; do not retain V1 Buck executor settings, path vocabulary, or the provisional V2 debug/text digest.
Validation: a real local NativeLink CAS/AC/Execution/worker process passed the focused ignored write-action smoke through V2 `FindMissingBlobs`, `BatchUpdateBlobs`, `Execute`, output download, digest verification, and materialization; `cargo test -p slug_reapi_v2 --no-fail-fast` passed 13 non-backend tests; `cargo check -p slug_cli_v2`; `cargo fmt --check`; `git diff --check`.
Residual risk: Stage 1 has not yet driven this path through its checked-in oracle fixture. Headers/TLS/retries, directory outputs, durable remote/local AC replay, generated-output reupload, and same-daemon invalidation remain open.

### Stage 7 NativeLink oracle harness integration

Status: Pending reviewer decision; current worktree only
Source inspected: `slug-v1-archive:tests/plan34/test_reapi_local_executor_smoke.py` (NativeLink config shape, binary discovery, startup readiness, teardown); `slug-v1-archive:.github/actions/setup_plan34_nativelink/action.yml` (binary build path)
V2 wrapper/boundary: `tools/v2_oracle_lib/nativelink.py` owns NativeLink lifecycle for the V2 oracle harness; `tools/v2_oracle_lib/runner.py` starts/stops it and injects `--remote_executor`; `tools/v2_oracle_lib/fixture.py` parses the `[reapi]` section; `tools/v2_oracle_lib/compare.py` validates REAPI evidence
Reusable primitive or lesson: retain V1's local CAS/AC/scheduler/worker config shape and readiness signal ("Worker registered with scheduler"); reject V1 Buck executor settings, `buck-out` paths, `--isolation-dir`, and Plan 34 evidence schema
Bazel oracle: Bazel 9.1.1 checked-in `simple-rule-action` expected manifest with declared output digest `dc5b456bbed0dafb1a5719d46d4484453b730745b12083e67b240c953e427a49`
V2 fixture: `simple-rule-action` with `[reapi] remote_executor = true`
Expected evidence artifact: Stage 1 oracle `expected/oracle.json` (generated, unchanged); slug run evidence captured in run JSON `reapi_evidence` field
Implementation summary: Rewrote the NativeLink lifecycle for the V2 oracle boundary. Binary discovery checks `SLUG_V2_NATIVELINK_BIN` then sibling `../nativelink/target/{release,smol,debug}/nativelink`. The runner starts NativeLink with a local filesystem CAS/AC store, simple scheduler, and one local worker; polls for port readiness plus the worker-registered log line; injects `--remote_executor=<endpoint>` and declared `default_exec_properties` into the slug argv; extracts the REAPI evidence JSON from stderr; and tears down NativeLink in a `finally` block. The build command emits valid JSON with `action_digests`, `uploaded_digests`, and `materialized_outputs` lists. Materialized outputs use mode `0o555` to match Bazel. No V1 Buck executor settings, `buck-out` paths, or Plan 34 evidence schema were imported.
Validation: `python3 -B -m tools.v2_oracle run --fixture simple-rule-action --tool slug --slug <slug-v2-bin> --timeout 60` reported `status: ok` with `reapi_actions=1`, `direct_local_actions=0`, materialized output digest matching the Bazel oracle; `CARGO_BUILD_JOBS=1 cargo test -p slug_cli_v2 -p slug_reapi_v2 --no-fail-fast` passed 20 tests (1 ignored); `python3.12 -B -m pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py` passed 17 tests; `cargo fmt --check`; forbidden-surface grep unchanged
Decision: retain V1's NativeLink config shape and readiness signal only. Do not import V1 Plan 34 evidence schema, Buck executor settings, or `buck-out` paths.
Residual risk: `shell-action-reapi` Bazel oracle is still a placeholder; headers/TLS/retries, output-directory/tree handling, durable AC replay, generated-output reupload, and same-daemon invalidation remain open

### Stage 7 run_shell shell-argv pad parity

Status: Pending reviewer decision; current worktree only
Source inspected: Bazel `src/main/java/com/google/devtools/build/lib/analysis/actions/ShellCommand.java:43-48` (`pad` branch: `ImmutableList.of(shExecutable, "-c", command, "")`); `src/main/java/com/google/devtools/build/lib/analysis/starlark/StarlarkActionFactory.java:627-631` (`boolean pad = !arguments.isEmpty()`); starlark-rust 0.13 `starlark-rust/starlark/src/values/layout/value.rs:968-979` (`get_attr` method-lookup shadows `get_attr` trait method)
V2 wrapper/boundary: `slug_build_api_v2::CtxActions::run_shell` (argv construction with pad); `slug_analysis_v2::starlark_rule` (`DeclaredFile` `get_attr`/`has_attr` for the `path` property; `run_shell` Starlark binding)
Reusable primitive or lesson: Bazel's `ShellCommand` pads an empty `$0` before user arguments so the first argument is `$1` (`sh -c 'script' '' arg1`); V2 must match this exactly or `$1`-style scripts fail. starlark-rust 0.13 resolves `obj.attr` via method table first, so a `path` property must be `get_attr`, not a `#[starlark_module]` method named `path`.
Bazel oracle: Bazel 9.2.0 `shell-action-reapi` expected manifest with declared output digest `ac0cb855e0243634730f146e7b14a0dbc8ed0c3271e7b6ca4974c116a87f2a28` (content "reapi", 5 bytes), generated with `--remote_executor` against NativeLink 1.4.0
V2 fixture: `shell-action-reapi` with `[reapi] remote_executor = true`, exercising `ctx.actions.run_shell(outputs=[out], command="printf reapi > $1", arguments=[out.path])`
Expected evidence artifact: Stage 1 oracle `expected/oracle.json` (generated); slug run `reapi_evidence` with `reapi_actions=1`, `direct_local_actions=0`
Implementation summary: Added `ctx.actions.run_shell` Starlark binding and `DeclaredFile.path` property (`get_attr`/`has_attr`, not a method). Fixed the argv pad bug in `CtxActions::run_shell`: when `args` is non-empty, an empty `$0` is inserted (`argv = [sh, -c, command, "", args...]`), matching Bazel's `ShellCommand` pad branch. No V1 code imported; the fix is a direct port of the cited Bazel source behavior.
Validation: `python3 -B -m tools.v2_oracle run --fixture shell-action-reapi --tool slug --slug <slug-v2-bin> --timeout 60` reported `status: ok` with `reapi_actions=1`, `direct_local_actions=0`, materialized output digest matching the Bazel oracle; `CARGO_BUILD_JOBS=1 cargo test -p slug_cli_v2 -p slug_reapi_v2 -p slug_analysis_v2 -p slug_build_api_v2 --no-fail-fast` passed 49 tests (1 ignored); `python3.12 -B -m pytest -q -p no:cacheprovider tests/v2_oracle/test_v2_oracle.py` passed 17 tests; `cargo fmt --check`; 2 new focused tests (`run_shell_pads_empty_dollar_zero_when_arguments_are_present`, `run_shell_omits_pad_when_no_arguments`)
Decision: adopt Bazel's pad behavior verbatim. No V1 candidate existed for this; the V1 `run_shell` (if any) was not inspected because the Bazel source citation is the parity oracle.
Residual risk: `output_files` paths with nested directories rely on the NativeLink worker creating parent dirs (confirmed for 1.4.0); output-directory/tree handling, durable AC replay, and same-daemon invalidation remain open

### Stage 8 public ruleset fixtures

Status: Partially landed
V2 commit(s): `86e1c5d5` (`rules-cc-basic`, `bazel-skylib-basic`, `rules-python-basic`), `70c5e924` (`rules-cc-run-env`, `rules-cc-test-env-inherit`), `2645e432` (`rules-python-runfiles`), `26b05ac1` (`protobuf-basic`), `39f5b4be` (`rules-rust-basic`), `43617d18` (`rules-oci-basic-no-daemon`)
Companion evidence: fixture-introduction commits above, verified with `git log --diff-filter=A -- tests/v2_oracle/fixtures/<fixture>`; validation and residual scope are recorded under [Stage 8: Public Ruleset Fixture Start](./08-ruleset-and-command-conformance.md#public-ruleset-fixture-start)
Source inspected: `slug-v1-archive:tests/plan34/fixtures/rules_cc/MODULE.bazel`, `slug-v1-archive:tests/plan34/fixtures/rules_cc/BUILD.bazel`, `slug-v1-archive:tests/plan34/fixtures/rules_cc/hello.c`
Bazel oracle: Bazel 9.1.1 with BCR metadata for current public ruleset module versions
V2 fixture: `rules-cc-basic`, `rules-cc-run-env`, `rules-cc-test-env-inherit`, `bazel-skylib-basic`, `rules-python-basic`, `rules-python-runfiles`, `protobuf-basic`, `rules-rust-basic`, `rules-oci-basic-no-daemon`
Expected evidence artifact: Stage 1 oracle expected output generated by `tools/v2_oracle --update-expected` for each fixture
Implementation summary: Rewrote behavior from `slug-v1-archive:tests/plan34/fixtures/rules_cc` into Bazel 9 bzlmod fixtures and added fresh skylib/python/protobuf/rules_rust/rules_oci public ruleset fixtures, including C++ run/test environment and Python runfiles coverage, without importing V1 execution or output-root assumptions
Validation: `python3 -B -m tools.v2_oracle run --fixture rules-cc-basic --tool bazel --bazel <Bazel-9.1.1-binary>`; same command for `rules-cc-run-env`, `rules-cc-test-env-inherit`, `bazel-skylib-basic`, `rules-python-basic`, `rules-python-runfiles`, `protobuf-basic`, `rules-rust-basic`, and `rules-oci-basic-no-daemon`
Residual risk: rules_oci full no-daemon image/package build still needs a Linux-backed oracle or upstream Windows wrapper fix; output/runfiles comparisons need platform-aware oracle manifests before upgrading beyond message-shape checks

### Stage 8 loading-query thin vertical — approved extraction plan

Status: Thin vertical landed; full loading query remains open
Source ref/commit(s): Buck2
`088c75c7e36805df99c3de29062baa95db700b8b`
`app/buck2_query_parser`,
`app/buck2_query/src/query/{environment.rs,graph.rs,traversal.rs,syntax/simple}`,
and `app/buck2_query_impls/src/uquery`; V1
`e218054d4c796655939b968d90208b185decb352`
`app/{slug_query_parser,slug_query,slug_query_impls,slug_cmd_query_server}` and
`tests/core/query/test_bazel_compat_query.py`
V2 commit(s): oracle `7e8993b2`; implementation `61ca25db`
Source class: port Buck2's Bazel-neutral parser spans, generic evaluator,
traversal, and compact deterministic-set machinery; adapt environment/DICE
separation; use V1 only as same-lineage reference and scenario inventory
Reusable primitive or lesson: parse generic calls before registry validation;
keep one generic evaluator/traversal substrate with command-specific
environments; compute literal/package inputs through the retained DICE
transaction; keep structural compact nodes and sets
V2 wrapper/boundary: V2 owns Bazel labels/patterns, the complete Bazel 9.2
loading-query registry, diagnostics, demand-driven
`UnconfiguredPackageGraphKey`, recursive-only `RootPackageSetKey`, structural
rule/source nodes, normalized alias/filegroup/custom-rule edges, ordering, and
text rendering. The existing daemon wire boundary may gain only tagged
Build/Query requests and a common response so query uses the retained
`WorkspaceRuntime`; it must not become a general command bus.
Bazel oracle: generated with Bazel 9.2.0 at
`8220c6198837d5c13d53fea211cf3282aa12408a`
V2 fixture: `query-parser-and-sets` and `query-loading-thin-vertical`; stale
Bazel 9.1.1 Windows `query-basic` is superseded for this text-query slice and
is not acceptance evidence
Expected evidence artifact: `7e8993b2` generated CLI results/errors for the
implemented expression, graph, target-pattern, and ordering matrix;
source-cited Rust unit tests remain required for AST/span facts Bazel CLI
cannot expose
Decision: port parser/spans/generic evaluator/traversal/compact sets; adapt
uquery environment separation; reject Buck cells, labels, patterns,
registries, attributes, diagnostics, printers, configured/action graphs, and
V1 process/server context. Keep known-but-deferred functions and formats as
explicit errors, not parity claims.
Implementation summary: Ported Buck2's borrowed-span `nom` parser,
non-recursive binary sequence, generic callable registry with typed optional
arguments, compact target sets, and depth-limited traversal. Adapted the
environment to V2 canonical labels and demand-driven DICE package/directory
keys. V1 remained same-lineage reference material; no V1 server/process
context, cells, labels, configured nodes, action nodes, diagnostics, or
printers were imported. Added only tagged Build/Query daemon requests so raw
loading queries execute in the retained `WorkspaceRuntime`.
Validation: both fixtures generated and independently reran no-update with
`/usr/bin/bazel` 9.2.0; discovery/provenance/generated/assertion/whitespace and
candidate credential checks passed. Both fixtures then passed through the
rebuilt Slug V2 CLI. The serial six-crate suite passed 67 tests; exact DICE
events cover identical/unrelated/affected revisions and recursive package
create/delete/recreate; build protocol and same-daemon query regressions pass.
Root reran the suite and Slug oracles after final fixes; Sol-low final review
`ACCEPT`.
Residual risk: this is the first integrated M3 vertical, not full query.
External repositories, the remaining function registry, Sky Query,
configuration/action environments, and non-text formatters remain open.

### Stage 8 reverse-deps/subtree-pattern packet — approved extraction plan

Status: Packet landed; full loading query remains open

Source ref/commit(s): Buck2
`088c75c7e36805df99c3de29062baa95db700b8b`
`app/buck2_query/src/query/graph/graph.rs`,
`query/environment.rs`, and
`query/syntax/simple/functions/deps.rs`; V1
`e218054d4c796655939b968d90208b185decb352`
`tests/core/query/test_bazel_compat_query.py`

Source class: directly port Buck2's stable graph construction, reversal,
depth-bound traversal, and generic `rdeps` invocation; use V1 only as scenario
inventory

Reusable primitive or lesson: derive reverse traversal request-locally from
the forward universe closure; keep semantic graph ownership in demand-driven
DICE package keys; specialize package-local direct reverse lookup without
enumerating the workspace

V2 wrapper/boundary: V2 owns Bazel root-repository subtree patterns,
`SubtreePackageSetKey { workspace, prefix }`, universe-closure semantics,
same-package edge qualification, Bazel diagnostics, depth/order rendering, and
the retained mutable-DICE serial lookup adaptation. Root `//...` is the
empty-prefix specialization. No persistent reverse graph, Buck labels/cells,
external repositories, configured/action nodes, printers, or `siblings`
surface is imported.

Bazel oracle: commit `5b7806d7`, generated and independently verified with
`/usr/bin/bazel` 9.2.0 at Bazel commit
`8220c6198837d5c13d53fea211cf3282aa12408a`

V2 fixture: `query-rdeps-and-subtree-patterns`

V2 commit(s): oracle `5b7806d7`; implementation `cdc5af41`

Expected evidence artifact: `5b7806d7` exact root-subtree expansion/failure,
`rdeps` universe/depth/cycle/seed/order behavior, package-local/criss-cross
direct reverse-dependency behavior, and arity/expression-operand diagnostics

Decision: port the named Buck2 graph/reverse traversal machinery; adapt its
lookup to the existing retained DICE transaction and compact V2 labels; reject
V1 implementation/output and all Buck/Bazel semantics outside the reviewed
Stage 8 packet

Implementation summary: Ported Buck2's request-local integer graph, stable DFS
remap, reversal, bounded retention, postorder, universe filtering, and generic
invoke around V2 structural labels and serial mutable-DICE lookup. Added
prefix-local `SubtreePackageSetKey` and operand-package-local direct reverse
lookup. No V1 graph/server/output implementation, persistent reverse cache,
whole-workspace subtree filter, Buck cell/label semantics, or `siblings`
surface was imported.

Validation: generation plus worker and root independent Bazel no-update reruns
passed; fixture provenance/generated/assertion/whitespace and credential checks
passed. The serial six-crate implementation suite passed 71 tests; the rebuilt
V2 CLI passed the complete 26-command fixture and both preceding query
fixtures. Exact DICE events cover prefix-local outside/inside
create/delete/recreate, universe edge closure loss/regain, and operand-local
same-package reverse lookup. Ownership/reuse, formatting/diff, daemon, and
scope checks passed. Sol-low oracle, early reuse, and final implementation
reviews returned `ACCEPT`.

Residual risk: external repositories, Sky Query, the other 13 loading
functions, non-text formatters, remaining ordering modes, `cquery`, and
`aquery` remain open.

### Stage 8 path-topology packet — approved extraction plan

Status: Packet landed; full loading query remains open

Source ref/commit(s): Buck2
`088c75c7e36805df99c3de29062baa95db700b8b`
`app/buck2_query/src/query/graph/async_bfs.rs`,
`query/environment.rs`, and
`query/syntax/simple/functions/deps.rs`; V1
`e218054d4c796655939b968d90208b185decb352`
`tests/core/query/test_bazel_compat_query.py`

Source class: reuse the landed Buck2-derived unbounded reverse traversal
directly for `allpaths`; directly port Buck2's compact BFS parent-map path
reconstruction into the landed `ResolvedGraph`; use V1 only as scenario
inventory

Reusable primitive or lesson: one request-local forward closure supports both
all-path reverse projection and one shortest-path reconstruction without a
second semantic graph or dependency walk

V2 wrapper/boundary: V2 owns Bazel argument evaluation, root-repository
structural labels, arbitrary multi-root/endpoint choice, exact
default/auto/full rendering where stable, bounded diamond alternatives,
diagnostics, serial mutable-DICE lookup, and only the
`QueryCommand`/`QueryExpression` top-level-`somepath` AUTO-sorting exception in
`evaluate_loading_query`. Nested set/binary/`let` expressions keep ordinary
AUTO sorting. No generated/output nodes,
persistent cache, new DICE key, Buck label/cell/general environment,
configured/action state, filter, or printer is imported.

Bazel oracle: must be generated and independently verified with
`/usr/bin/bazel` 9.2.0 at commit
`8220c6198837d5c13d53fea211cf3282aa12408a`; output-policy anchors are
`runtime/commands/QueryCommand.java:112-118` and
`query2/engine/QueryExpression.java:110-114`

V2 fixture: `query-path-topology`

V2 commit(s): oracle `2b73c08d`; implementation `7d851ce9`

Expected evidence artifact: exact all-path sets; unique shortest paths; bounded
complete diamond/multi-pair alternatives; zero/no-path, cycle, source
direction, multiple/duplicate/empty operands; stable order modes; arity and
integer-literal diagnostics; direct top-level forward ordering and nested
set-operation lexical AUTO ordering

Decision: call the landed unbounded reverse-dependency helper for `allpaths`;
port only Buck2's integer BFS/parent reconstruction for `somepath`; adapt both
to the existing compact V2 graph and retained DICE transaction. Add the
top-level AST ordering exception only in `evaluate_loading_query`; reject
function-local, graph-local, CLI/protocol, or broader sorting policy. Reject
V1 implementation/output and all semantics outside the reviewed Stage 8
packet.

Validation: oracle generation plus two independent sequential no-update Bazel
runs passed all 43 commands and anchored patterns. Worker and root independent
implementation validation each passed the serial 76-test six-crate suite,
rebuilt the V2 CLI, and passed all four query fixtures. Exact activation
multisets, retained-daemon transitions, ownership/reuse, formatting/diff,
scope, and daemon-cleanup checks passed. Sol-low returned `ACCEPT` at the
architecture, oracle, early implementation, and final evidence gates.

Residual risk: Bazel's arbitrary diamond/multi-pair choice must be expressible
as bounded complete alternatives. Generated/output-file reverse edges, the
other 11 loading functions after this packet, repositories, patterns, order
modes, non-text formatters, `cquery`, and `aquery` remain open.

### Stage 8 arbitrary-selection packet — approved extraction plan

Status: Landed and validated

Source ref/commit(s): Bazel
`8220c6198837d5c13d53fea211cf3282aa12408a`
`SomeFunction.java`, ordinary/Sky `EvaluateExpression` implementations,
`QueryEnvironmentFactory.java`, `QueryParser.java`, and `Lexer.java`; Buck2
`088c75c7e36805df99c3de29062baa95db700b8b`
`query/syntax/simple/eval/set.rs`; V1
`e218054d4c796655939b968d90208b185decb352`

Source class: implement Bazel ordinary-query `some` semantics over V2's landed
compact ordered target set; reuse only Buck2's ordered compact-set lesson;
reject V1 and Sky Query semantics

Reusable primitive or lesson: arbitrary bounded selection needs no semantic
graph beyond the already evaluated unique `SmallSet`; ordinary Blaze query
does not cancel remaining operand evaluation

V2 wrapper/boundary: V2 owns signed Java-`int` argument conversion,
expression-position integer preservation, arbitrary-result alternatives,
empty-selection diagnostics, AUTO/FULL rendering, root-repository DICE
demand, and retained-daemon transitions. No streaming/cancellation surface,
graph, target representation, DICE key, cache, runtime, protocol, filesystem,
or order exception is added.

Bazel oracle: must be generated and independently verified with
`/usr/bin/bazel` 9.2.0 at commit
`8220c6198837d5c13d53fea211cf3282aa12408a`; cancellation and signed-integer
source anchors are the files named above

V2 fixture: `query-some-selection`

V2 commit(s): oracle `e8e1d9ef`; implementation `b25c8aff`

Expected evidence artifact: singleton and arbitrary bounded selections;
omitted/zero/negative/equal/excess counts; duplicate/nested/empty/cycle/
recursive operands; normal-query later-error precedence; signed `i32`
boundaries; retained expression-position integers; `deps`/`rdeps` shared
signed-depth behavior; arity/type diagnostics; AUTO/FULL ordering; and
candidate create/rename/delete/recreate transitions

Decision: activate only `some`; select from the existing unique insertion
order; add the minimum typed signed-integer seam shared with `deps`/`rdeps`;
keep generic expression integers and all graph/DICE/protocol ownership
unchanged. Selection order is not FULL output order: the shared selected-graph
deterministic topological renderer follows Bazel
`AbstractUnorderedFormatter`/`Digraph` and, as of `d19a9b29`, is backed by
request-local recorded evaluation edges. The failed `equal_count_full` gate
exposed the topological rather than insertion-order boundary. The UTF-8-safe
three-token bare-negative diagnostic is part of that landed parser boundary.
Defer `filter` until an exact Java `Pattern` substrate exists.

Validation: final Bazel generation plus worker/root independent sequential
no-update reruns passed all 42 commands and anchored patterns. Normal-query
later-error probes emitted empty stdout; provenance, generated metadata,
diff/whitespace, and fixture-only credential checks passed; Sol-low returned
`ACCEPT`. Implementation `b25c8aff` then passed worker and root independent
serial six-crate suites (82/82) and all five Slug fixtures (133/133 rows):
worker run ends `030821/030825/030829/030833/030837`; root parser/loading/rdeps/
path/some runs are `031045-559795`, `-559816`, `-559841`, `-559894`, and
`-559794`. Exact activation/retained transitions, signed `i32` depth behavior,
scope/reuse, formatting/diff, and daemon cleanup passed. No key, cache,
protocol, filesystem, or lock was added; Buck2 `SmallMap`/`SmallSet` and `u32`
indices remain the hot-path representation.

Residual risk: the accepted ordinary-query stop probes show no masked later
failure or partial stdout, and signed-depth behavior is now covered. Sky
Query, Java regex, BUILD pseudo-nodes, generated nodes,
metadata, attrs, loads, visibility, tests, executables, external repositories,
the other ten loading functions, non-text formatters, `cquery`, and `aquery`
remain open.

### Stage 8 siblings BUILD-file-node packet — landed extraction

Status: Landed

Source ref/commit(s): Bazel `8220c6198837d5c13d53fea211cf3282aa12408a`,
`src/main/java/com/google/devtools/build/lib/query2/engine/SiblingsFunction.java`,
`src/main/java/com/google/devtools/build/lib/query2/engine/QueryEnvironment.java`,
`src/main/java/com/google/devtools/build/lib/pkgcache/PackageProvider.java`
lines 147-153, `src/main/java/com/google/devtools/build/lib/packages/Package.java`
lines 858-862, 1036, and 1462-1474,
`src/test/java/com/google/devtools/build/lib/packages/PackageFactoryTest.java`
line 943, and the named `AbstractQueryTest` sibling and exported-BUILD themes;
Buck2
`088c75c7e36805df99c3de29062baa95db700b8b` compact ordered collections; V1
`e218054d4c796655939b968d90208b185decb352` rejected for no siblings support.

V2 fixture: `query-siblings-build-file-node`

V2 commit(s): fixture base `8c28877b`; attribute correction `20f88c05`;
FULL-provenance oracle `1a3dec16`; implementation `d19a9b29`

Decision implemented: port no Buck2/V1 function semantics. The V2-owned
`BuildFile` package-graph node uses its actual loaded basename and zero edges;
generic `siblings` projects packages with compact package
deduplication. Do not normalize `BUILD` to `BUILD.bazel`; an absent basename
is the normal target-missing path. Coalesce a matching `ExportedFile` for the
active BUILD basename into the one `BuildFile` node; any rule/alias/custom
collision remains an invariant error. Keep it non-rule and zero-edge so it
does not alter `:all`, recursive, or traversal behavior. Defer transitive
loads/fake `.bzl` nodes, regex/kind, attributes/labels, visibility, tests,
executables, generated/external/configured/action state.

Expected evidence: exact actual/wrong BUILD labels including root and matching
`exports_files` coalescing; complete same/multiple-package sibling sets;
rule/source/alias/custom/BUILD operands; implemented compositions and FULL
ordering; empty/error behavior; and exact retained-DICE lifecycle,
BUILD-content, basename-priority/rename, and package delete/recreate
transitions.

Validation: the attribute-corrected update/no-update/root Bazel runs
`034446-589899`, `034516-592708`, and `034623-595736` passed. The
43-row FULL-provenance discovery/anchored-update/no-update/root runs
`035638-609525`, `035734-612675`, `035759-615627`, and `035853-619234` passed
and prove direct and graphless-wrapped `siblings` retain the same FULL order,
while `siblings(deps(...))` retains evaluation provenance. Rebuilt Slug passed
91/91 and the six-fixture 176/176 gate at worker runs `040407-626548`,
`040411-626572`, `040414-626601`, `040418-626692`, `040423-626782`,
`040427-626870` and root runs `040534-628098`, `040540-628123`,
`040546-628189`, `040549-628247`, `040554-628339`, `040558-628428`. The
implementation uses the exact BuildFile basename/coalescing/zero-edge/nonrule
representation, evaluates siblings once with package deduplication, and keeps
the `u32`/`Vec`/`SmallMap` evaluation graph request-local; FULL has no
render-time DICE read. No key/cache/protocol/filesystem/lock/global boundary
entered the packet. External RC could be consumed only by Bazel invocation,
and no credentials were accessed.

Residual risk: `buildfiles`/`loadfiles` require a separate transitive loading
representation; do not treat their source tests or `kind` interactions as
accepted Slug semantics in this packet.

### Stage 4/8 load-provenance and fake-target packet — reviewed extraction plan

Status: Gate A and Gate B are accepted. Gate A, B1 query-core activation, and
B1.5 landed in `791e26b2`, `ba457999`, and `d25bc8c0`; diagnostics and cycle
recovery landed in `4428df22` and `237e7cac`. B2 landed in `cb514747`,
accepting its seven graph rows and the complete 64-row fixture.

Parent: `WP-4-8-m3-build-load-files`. Gate A is a V2-owned
`load-provenance-fake-target-substrate`; Gate B activates only `buildfiles`
and `loadfiles` after A acceptance. One combined Bazel 9.2 oracle fixture is
required before either gate. B now leaves seven deferred ordinary functions;
exact Java regex and missing target metadata keep the
others deferred.

| Candidate | Source / mode | Decision |
| --- | --- | --- |
| Bazel transitive loading | Bazel `8220c6198837d5c13d53fea211cf3282aa12408a:src/main/java/com/google/devtools/build/lib/query2/{engine/BuildFilesFunction.java,engine/LoadFilesFunction.java,common/AbstractBlazeQueryEnvironment.java,compat/FakeLoadTarget.java,query/BlazeQueryEnvironment.java,query/BlazeTargetAccessor.java}`; specifically `transitiveLoadFiles`, `getTransitiveLoadFilesHelper`, `getPackage`, and `TargetKeyExtractor` | Semantic authority. Port no Java implementation; fixture must prove full transitive load behavior, fake printed-label versus consuming-package behavior, label-keyed uniqueness across compositions, broken companion basename, and failure cycles. |
| V1 traversal | `slug-v1-archive:app/slug_query_impls/src/uquery/environment.rs` (`allbuildfiles`, `get_transitive_loads`) | Reference-only extraction candidate. Its DICE traversal/lifetime lesson may inform a V2 adapter, but reject Buck paths, cells, identities, query filesets, and direct import. |
| Buck2 query utilities | `../buck2/app/buck2_query/src/query/{environment.rs,graph.rs,traversal.rs}` and `syntax/simple/` | Selectively reuse compact request-local graph/collection and environment-separation patterns only. Reject Buck function names, labels, cells, and file semantics. |
| Existing V2 loading | `app/slug_loading_v2/src/{keys.rs,bzl_module.rs,load_label.rs,package.rs}` | Adopt. Build on `BzlParseKey`, `BzlModuleEvalKey`, load-label resolution, `PackageLoadKey`, package listings, and injected workspace observations. |

Required V2 boundary: immutable compact provenance manifests contain canonical
root label/path, direct children, and transitive fingerprint in `Arc` slices;
`LoadedPackage` exposes its BUILD roots/reachable closure and retains
`FrozenModule` lifetimes separately. `LoadedPackage` semantic equality includes
the direct roots and transitive manifest identity/fingerprint, not frozen
pointer identity. Request-local fake-node state preserves `(printed label,
consuming package, real/fake)` provenance until the oracle establishes the
winner through function/set compositions; do not assume request-global
first-owner behavior. This is not a global identity change: fake `.bzl` and
companion BUILD targets never belong in package graphs, `:all`, recursive
patterns, or dependency edges, while `deps(fake)` returns only the
function-produced target. Companion BUILD basename discovery is DICE-tracked
but parse-independent and does not require the companion package to load. FULL
preserves only real operand-evaluation edges and adds no synthetic fake-load
edges.

Stop/replan instead of importing or widening on external repository mapping,
silent `.scl` loss, direct filesystem scans, whole-workspace discovery,
unreviewed DICE keys, global query-label rewrites, dropped frozen-module
lifetimes, or a `.bzl` cycle represented as success. Any new DICE key needs
Sol approval before implementation.

Validation must prove manifest equality invalidates the owning package/query
for direct-root, transitive-edge, and leaf-content changes while excluding
retained `FrozenModule` pointer identity from equality.

#### Oracle evidence landed (2026-07-23)

`8f6f02b3` (`test: add build and load files oracles`) established 58 Bazel 9.2
records; `e8014b25` (`test: isolate fake target set algebra`) corrects
`query-build-load-files-provenance` to 64 with a singleton fake-target
topology. Update `051423-694832`, Terra clean `051521-700085`, and root clean
`051644-705470` passed; Sol-low final review was `ACCEPT`. The source anchors
are `BuildFilesFunction`, `LoadFilesFunction`,
`AbstractBlazeQueryEnvironment#transitiveLoadFiles`, `FakeLoadTarget`,
`BlazeQueryEnvironment#getTransitiveLoadFilesHelper`,
`BlazeTargetAccessor#getPackage`, `TargetKeyExtractor`,
`BinaryOperatorExpression#evalPlus/#evalMinus/#evalIntersect`, `QueryUtil`'s
label-key set, and `SiblingsFunction`.

No V1/Buck semantics were imported. The observed V2 boundary is stricter:
request-local state retains `(printed label, consuming package, real/fake)`
through set composition. `seenBzlLabels` deduplicates per invocation, but
separate invocations can project the same printed label to different consumers;
do not replace that with global `QueryLabel` identity or a request-global
winner. Intersection retains the left representative, equal-label `except`
removes in both directions, and union sends distinct callback batches to
`siblings`; the older fake-left survivor is unmatched transitive `two.bzl`, not
an asymmetric real/fake operation. Factored FULL
(`--output=graph --graph:factored`) confirms zero fake edges and forbids
synthetic projection edges. Gate A and the B1 query core now implement this
boundary. Exactly `buildfiles` and `loadfiles` are active, seven ordinary
functions remain deferred, and Gate B acceptance now awaits only B2 graph
output.

#### Stage 4 Gate A half landed (2026-07-23)

Commit `b0670e33` is a V2-owned implementation, not a V1/Buck import. It
adds compact public `BzlLoadManifest`/`BzlModuleIdentity` and aligned
`FrozenBzlLifetimeEntry`: canonical label/path, source-order label-first direct
IDs, first-seen transitive closure, `[u8; 32]` SHA-256, semantic package
equality, and separately retained opaque frozen modules. It also reuses the
existing `WorkspaceDirectoryKey` for parse-independent primary/fallback
companion discovery, including symlinks and explicit missing/read-error paths.

Stage 4 plus Stage 8 are accepted as Gate A: `791e26b2` supplies the
fake-target algebra. There is still no function activation; Gate B and nine
ordinary functions remain deferred. Root validation
passed 27 loading, 11 analysis, and 22 query integrations; Sol-low `ACCEPT`
followed corrections for shared validation, alignment truncation, direct/
transitive edge lifecycle plus BUILD non-over-invalidation, and memory
accounting.

#### Stage 8 Gate A fake-target provenance algebra landed (2026-07-23)

Commit `791e26b2` is V2-owned, crate-private query substrate rather than a V1
or Buck semantic import: it adds `app/slug_query_v2/src/provenance.rs` and one
module declaration. A checked-`u32` `Vec`/`SmallMap` arena avoids an `Arc` per
candidate while retaining full symmetric real/fake identity. A callback delivery
is one nonempty `Arc`-ID batch with label-first representation; union preserves
batches, `eval_all`/intersection/`except` materialize labels, intersection
retains the LHS representative, and equal-label `except` is symmetric.
`siblings` scans every batch for consuming-package ownership and delayed output
deduplicates labels. Fake `evaluation_graph_label` is `None`, while fake labels
remain printable and zero-edge for future activation.

At the Gate A checkpoint no V1/Buck evaluator, graph, registry, DICE, or
function surface was imported or activated: this module was deliberately
disconnected. Worker and root independently passed
`CARGO_BUILD_JOBS=1 cargo test -p slug_query_v2` with 32 tests (10 provenance,
16 loading-query, 6 parser/registry); Sol-low final review was `ACCEPT` with no
rework.

#### Stage 8 Gate B B1 query-core activation landed (2026-07-23)

Commit `ba457999` is a V2-owned integration of the Gate A algebra, not an
import of V1/Buck query semantics. A crate-private associated `E::Set` makes
the generic evaluator preserve request-local candidate-ID batches end to end;
the loading environment owns the arena and binds only `buildfiles` and
`loadfiles`. The implementation removed unused public evaluator reexports and
added no DICE key, global label identity, filesystem/protocol boundary, other
crate, or additional ordinary function.

The Bazel-derived split is explicit: `seenPackages` keys on the printed
candidate package, while `PackageLoad` and transitive load visitation use the
candidate owner. `.bzl` uniqueness and output uniqueness remain separate;
companion discovery uses the absolute package path through the existing
DICE-only helper. Fake candidates have zero dependencies, `siblings` scans all
preserved deliveries, and FULL rendering takes the first printed-label
representative before retaining only recorded real edges.

Worker and root independently passed
`CARGO_BUILD_JOBS=1 cargo test -p slug_query_v2` with 34 tests (10 unit,
18 loading, 6 registry/parser). Root also passed the serial command/server/CLI
suite: 11, 12, and 14 tests respectively, with zero doc tests. Sol-low final
review returned `ACCEPT`; the dedicated `eval_set_arg` seam and the
printed-package/owner/separate-set/absolute-companion corrections were made
live before final review, with no post-final-review rework. Root also removed
one transient candidate-package `String` allocation before the final tests.

#### B1.5 diagnostic and cycle extraction landed (2026-07-23)

Commit `4428df22` ports Bazel-observed diagnostic shape, not Java loading
machinery: missing loads name the canonical load label and malformed `.bzl`
files retain the parse error plus Bazel's module-compilation summary.

Commit `237e7cac` selectively adapts Buck2's
`buck2_util::cycle_detector::LazyCycleDetector` pattern. The result is a
request-scoped DICE user detector, installed per loading transaction, that
tracks only `BzlModuleEvalKey` start/finish/edge events in compact
`SmallMap`/`SmallSet` state. Its typed `BzlLoadCycle` separates the acyclic
path from the cycle so the Bazel BUILD-origin, multi-node, and self-edge
diagrams can be rendered exactly. A deliberately invalid poison dependency
keeps the detected cycle from surviving an input repair.

This is a utility-pattern extraction, not Buck identity, cell, label, or file
semantics. Focused tests prove bounded release of recursive DICE waits,
two-node/self-edge diagrams, preservation of the path into a cycle, a
non-cycle diamond, and recovery after repair in the same DICE instance.
Sol-low caught the blocking loss of the path-to-cycle segment; Terra-high
corrected the typed result and final review returned `ACCEPT`.

#### B1.5 downstream evidence landed (2026-07-23)

Commit `d25bc8c0` accepts the exact 57-row non-graph CLI set, including raw
success output and failure exit/stdout/stderr behavior. The full CLI suite
passed 14 integration plus 1 unit test. Retained-daemon regressions cover leaf
edits, direct/transitive edge switch-delete-recreate, companion BUILD priority,
and `buildfiles` versus unaffected `loadfiles` invalidation with exact counts;
the server suite passed 14 tests. Sol-low returned final `ACCEPT`.

#### Stage 8 Gate B B2 graph presentation landed (2026-07-23)

Commit `cb514747` completes Gate B without importing V1 query evaluation,
graph identity, or serialization code. The V2 evaluator retains a compact
request-local structural selected graph in `QueryOutput`; the CLI and daemon
format it without reevaluation or DICE access. The implementation selectively
uses Buck2-derived checked-`u32`, compact-map/set, deterministic-graph, and
presentation-separation lessons while keeping Bazel 9's semantics
authoritative.

Both factored and unfactored modes are implemented. Factoring requires equal
predecessor and successor sets and deduplicates quotient edges. Ordering
matches Bazel's lexicographical member-label sequence comparator and reverse
DFS postorder; a regression proves that a factored `//a:a\\n//z:z` class is
not ordered by its joined DOT spelling against `//a:a0`. Serialization remains
Bazel's narrow always-quoted spelling, not a general DOT escaper.

All seven graph rows now pass exactly, so the shared 64-row fixture is
accepted. Root also passed four focused formatter tests, explicit unfactored
coverage, and the serialized four-crate suite: 12 command, 14 query unit, 18
loading-query, 6 parser/registry, 15 server, 14 existing CLI integration, 2
graph integration, and 1 CLI unit tests. Sol-low returned final `ACCEPT`.
Seven ordinary query functions remain deferred; B2 adds no new function,
DICE key, filesystem boundary, or global state.

### WP-4-8-m3-labels-metadata-foundation — reviewed extraction decision

Authoritative next packet; pending. Sol-low rejected Terra's initial `filter`
recommendation: Java `Pattern.compile`/`Matcher.find` has no exact reusable
path; finite oracle, fancy-regex, and Rust regex are not parity.

Port no V1 labels code: `slug-v1-archive:app/slug_query/src/query/syntax/simple/
functions.rs#labels` is unimplemented. Buck2
`buck2_node/src/attrs/{attr,attr_type,coerced_attr,traversal,spec}.rs` and
`app/buck2_query/src/query/syntax/simple/eval/set.rs` provide compact
map/set/shared-slice/string and traversal shapes only. Reject Buck
cells/labels, attribute kinds, provider labels, select/configured-dependency,
visibility/plugin, and regex/query semantics. Stage 4 owns ordered immutable
schema, structured coerced values/provenance/selectors, and canonical labels;
Stage 4 also owns the exact output/output-list generated-target representation
required by upstream `labels(outs, ...)`. Stage 8 owns only the separate
reachable-label projection and `labels` function. `LoadedPackage`,
`QueryNode`, and `UnconfiguredPackageGraph` equality include their semantic
structures, never frozen lifetimes.
Authority:
`LabelsFunction`, `BlazeTargetAccessor#getPrerequisites`,
`AggregatingAttributeMapper#getReachableLabels`, and
`AbstractQueryTest#testLabelsOperator` at `8220c619…`. Add formal ledger entry
after implementation with source/mode, oracle, validation, and residual risk.

`8dfae99c` is accepted immutable 31-row Bazel evidence: seven public default
label-bearing constructors, dormant exclusion, selector-key false, valid dedup,
distinct output generators, generated kind, and fail-fast errors. All 31 rows
now have Slug CLI evidence: the final two `label_kind` rows are activated by
`WP-8-m3-query-label-kind-output`. No extraction decision changes.

Gate A `1b7c179c` is accepted and V2-owned: ordered immutable `Allocative`
seven-label-kind-plus-String schemas/values, defaults/configurability,
provenance/select structure, canonical generated owner, outputs outside deps,
equality, same-DICE tracker, and preactivation guard. No V1/Buck semantics
entered. Root passed fmt/diff, loading 35/query 39/analysis 11; Sol corrected
six blockers then `ACCEPT`. Its later Stage 8 29-row function gate and two
generated-kind formatter rows are now accepted.

`f3e8ad48` is accepted V2-owned prerequisite evidence: sorted compact native
`config_setting` values, zero-edge rule kind, semantic reorder/change tests,
load-only behavior, and fail-closed unsupported attrs. No configuration
evaluation or V1/Buck semantics entered; Sol `ACCEPT`. Define/flag/constraint/
common attrs and matching remain deferred; Stage 8 remains 29+2.

`8fec2696` is accepted V2-owned labels-only activation: immutable Allocative
query attrs separate from deps, selectors exclude keys, generated files only
output→own-generator edges, and exact 29 function rows. The two formerly
formatter-deferred label-kind rows are now accepted separately through
`WP-8-m3-query-label-kind-output`. Sol `ACCEPT` after graph/order corrections;
no V1/Buck import.

### WP-4-8-m3-executables-rule-capability — landed Gate A/B extraction decision

Oracle `c8e469f5` and Stage 4 implementation `c86fc656` are landed and
Sol-accepted. Stage 8 activation `69565a29` is also landed and Sol-accepted.
Its 32 semantic rows and eight representation-only `label_kind` rows establish
the current-loadable rule-capability boundary without importing V1 behavior.
Stage 4 owns a V2 `RuleCapability {
rule_class: CompactString, executable: bool }`, exported-name capture through
starlark-rust `StarlarkValue::export_as`, and equality/invalidation. Stage 8
owns only `executables(EXPR)` projection/filtering. Use the bounded Buck2 rule
export/capture shape and existing V2 provider `OnceCell`/freeze pattern as
reference mechanisms; do not port Buck rule classification, cells, query
semantics, or `fancy-regex`. V1 query target capability hooks are
reference-only, not a Bazel source of truth. Bazel 9.2
`ExecutablesFunction`, `BlazeTargetAccessor`, and `TargetUtils` at
`8220c619…` are the oracle: per-target executable capability plus rule class
not ending `_test`. Pinned `StarlarkRuleClassFunctions#createRule`,
`getTestBaseRule`, and `StarlarkRuleFunction.export` establish exported class
identity and test-implies-executable even when `executable=False` is explicit.
Gate A used the bounded Buck2/provider export-and-freeze shape, V2-owned
`CompactString`/`Arc`/`Allocative`, static native capability values, and a
borrowed public projection; no V1 code or Buck query semantics were imported.
Native genrule behavior remains a separate oracle gate.

Gate B reused the current V2 generic evaluator/candidate algebra and compact
capability projection rather than importing V1 evaluation or Buck2 rule
classification. It filters retained delivery IDs in place, adds no edges or
DICE key, and passes all 32 semantic oracle rows plus same-DICE and
same-daemon lifecycle evidence. The eight representation-only `label_kind`
rows are now activated separately; five ordinary query functions and M3
remain open.

M4 reuses that same V2-owned compact capability without a new representation:
`AnalysisResult` retains the complete `Option<RuleCapability>` in derived
equality/Allocative state, and configured `executables` borrows it through the
shared evaluator. Its adjacent `DefaultInfo(executable)` decoder reuses
existing depset, runfiles, and files-to-run values rather than adding query
metadata. No V1 semantics, Buck query machinery, interner, or duplicate
retained rule-class value entered the configured activation.

### WP-8-m3-query-label-kind-output — landed formatter activation

V2 owns the implementation; no V1/Buck query formatter was imported.
Bazel 9.2 `LabelOutputFormatter`, `AbstractUnorderedFormatter`, and target-kind
methods are the source, while accepted oracles `c8e469f5` and `8dfae99c`
supply eight rule-class and two generated-file rows. A compact request-local
`SmallMap` and optional selected-node kind retain loaded identities.
`LabelKind` alone completes missing cross-package selected kinds through the
existing package-graph key; Standard wrappers preserve text/graph dependency
and ordering behavior.

Focused validation passed 17 query units, 39 loading-query integrations, six
parser tests, the exact one-shot and retained-daemon 8+2 rows, 13 core-runtime
tests, cross-package failure/edit/recovery, Rust formatting, archive status,
and diff checks. Independent correction review returned `ACCEPT`. No query
function, new DICE key, traversal, regex engine, fixture, or new utility was
added. External repositories and other output formats remain deferred.

### Stage 8 `tests` / `visible` feasibility ranking

Status: 29-command tests oracle and 39-command labels metadata oracle accepted
through `57192df9`; exact identity, package-context loading, structural
comparison, and direct duplicate rejection accepted through `5bbc4604`; third
Gate A attempt closed `REPLAN` with no code retained; Gate A retry next

Source ref/commit(s): Bazel
`8220c6198837d5c13d53fea211cf3282aa12408a`
`TestsFunction`, `VisibleFunction`, `TargetUtils`,
`TestSuiteImplicitTestsAccumulator`, `QueryVisibility`, `RuleVisibility`,
`PackageSpecification`, and the named `AbstractQueryTest` themes; Buck2
`088c75c7e36805df99c3de29062baa95db700b8b` generic query environment,
target-set, and simple-function shapes; V1
`e218054d4c796655939b968d90208b185decb352` query test accessors, native
`test_suite` storage, and visibility registry.

Decision: Reuse V2 `RuleCapability.rule_class`, typed Starlark values, DICE
package graph, and Buck2 compact request-local evaluator patterns. Reference
only V1's accessor/storage shapes. Reject Buck2/V1 test semantics as incomplete
for Bazel suite expansion, and reject V1 visibility semantics and global
package-group registry. Commit `8212afd6` checks in the oracle-only
`tests-query-expansion` fixture with 16 passing Bazel commands and no query
activation or representation change.

Required later boundary: immutable loading/query metadata for native
`test_suite`, explicit and implicit members, scalar tags/size/manual state, and
semantic equality with same-daemon invalidation. Plumb strict mode separately
as request/query-environment policy. `visible` follows only after a separate
design covers explicit/default visibility, package-group
packages/includes/excludes, same-package access, and the `javatests`/`java`
asymmetry. The first broader design correctly retained the existing DICE path
but exhausted its correction budget: Sol required order-independent natural
sorting with duplicate preservation, common `tags` on all Starlark rules, and
one invariant-safe explicit-or-implicit membership source with derived
`manual`. It closed `REPLAN` without implementation. The replacement review is
loading-metadata-only; strict plumbing and activation remain later packets.
That narrower review also closed `REPLAN`: omitted and explicit-empty `tests`
produce the same implicit membership but Bazel retains their different
attribute explicitness for formatter output. The next oracle-only packet pins
that distinction before another representation proposal. Commit `fd4c5da0`
now proves the same membership and distinct `--output=build` provenance. The
next design must retain an explicitness bit orthogonally within one exclusive
membership representation; no V1/Buck extraction decision changes.

The accepted third design does so: nonempty explicit membership is one variant;
implicit membership carries the omitted-versus-explicit-empty bit. Typed
inherited attrs remain the only Starlark test metadata source, and graph
capability, scalar metadata, attributes, provenance, and edges derive from
finished target state. Existing DICE keys and compact utilities are sufficient.
Sol-low returned `ACCEPT`; implementation Gate A imports no V1/Buck test
semantics and leaves strict policy/function activation later.

The first implementation attempt exposed an adjacent V2-owned representation
gap and retained no code. After root corrected generated `$implicit_tests`
explicitness, Sol-low found that a general query-attribute explicitness boolean
would falsely mark omitted native `filegroup.srcs` explicit because loading
currently stores only the normalized list. This was the packet's second
material correction, so it closed `REPLAN`. No V1/Buck extraction decision
changes. A design-only replacement must close provenance for every current
native and Starlark query-attribute producer before suite metadata is retried.

The replacement design is now Sol-accepted. `QueryAttribute.explicit` has one
total Bazel meaning. Loading retains the missing native filegroup input bit;
mandatory alias and retained Starlark provenance project exact values; suite
`tests` and generated `$implicit_tests` keep the already accepted semantics.
No V1/Buck implementation is imported and no new DICE owner is introduced.
The next packet is oracle-only: add exact filegroup omitted/explicit-empty
build-output rows before retrying Gate A.

Commit `e1d3f910` now supplies that missing native discriminator by extending
`query-labels-attribute-metadata` to 33 passing Bazel commands. Omitted
filegroup `srcs` is absent from build output while explicit empty is printed.
The result changes no reuse decision: Gate A remains V2-owned loading/query
metadata with compact values and existing DICE ownership.

The second Gate A implementation attempt also retained no code. After one
downstream enum-pattern correction, Sol-low found that routing native suite
members through V2's existing dependency-label helper rejects Bazel's accepted
bare source spelling (`tests = ["a.txt"]`). The same restriction exists for
Starlark label-bearing attrs. This second material correction closed the packet
`REPLAN`. No V1/Buck decision changes; the next design must choose the exact
shared loading label-coercion boundary and oracle before metadata work resumes.

The replacement foundation design is Sol-accepted and remains V2-owned. One
package-context converter serves native and Starlark dependency labels;
explicit values use the target package, while label defaults are canonicalized
against the defining `.bzl` package. Native filegroup/alias storage becomes
canonical, and output ownership remains a wrapper. No Buck/V1 grammar,
repository mapping, or DICE owner is imported. Two focused oracle extensions
are next before this foundation is implemented.

Commit `3621b3e7` accepts those two oracle extensions at 37 labels commands and
25 tests commands. Bare/slash labels become canonical implicit source nodes,
cross-package rule use preserves the defining `.bzl` default package, invalid
relative package syntax is pinned, and native suite source members remain
ordinary edges. The implementation packet is now the V2-owned shared converter
and canonical loading storage only; Gate A remains deferred.

The loading foundation then stopped cleanly before implementation because the
V2 `TargetName` type permits extra colons. A loading-local workaround is
rejected; Stage 3 must first make the central target-name validator Bazel-shaped.
No V1/Buck extraction decision changes and no code was retained.

The Stage 3 design is now accepted: implement the pinned Bazel target-name
matrix and trailing `/.` normalization centrally, without importing V1/Buck
identity code. `PackagePath` and package-context raw-label classification stay
outside this packet; loading resumes after the identity boundary is accepted.

Commit `22313daa` accepts that central identity boundary after source-derived
diagnostic and normalization tests. No V1/Buck decision changes. The next
packet resumes the V2-owned package-context loading converter.

Commit `40ac1cd2` accepts that converter and canonical loading storage after
full loading/query validation, including retained-DICE transitions and exact
triple-dot package rejection. No V1/Buck semantics were imported. Gate A may
now retry the accepted suite/test metadata and total explicitness design;
strict policy and function activation remain separate.

That third Gate A attempt retained no code. After one suite-tag correction,
Sol found Rust ordering diverges from Java UTF-16 natural order for
supplementary Unicode, affecting both string tags and labels. The next packet
must design and oracle the V2 comparator boundary; no V1/Buck ordering
semantics are authorized by this replan.

The follow-up source/executable audit disproved that UTF-16 premise for valid
BUILD literals: Bazel's default internal byte-string path and Rust strings
both compare UTF-8 bytes. It instead found generic post-conversion duplicate
label-list rejection, contradicting retained native filegroup and Starlark
duplicate behavior. Sol accepted the structural comparator design but
required oracle coverage for filegroup, direct Starlark label-list, and suite
errors before implementation. No V1/Buck duplicate or ordering behavior is
authorized; configurable selector duplicates and malformed bytes remain
separate.

Commit `57192df9` accepts the corrected append-only oracle at 39 labels and 29
tests commands. Native filegroup, direct Starlark, and native suite duplicate
diagnostics plus string/structural-label ordering are pinned without importing
V1/Buck behavior. The next V2-owned prerequisite corrects direct-list
validation and adds the borrowed identity comparator; selector permutations
and malformed byte strings remain outside it.

Commit `5bbc4604` accepts the V2-owned borrowed structural comparator and
direct native/Starlark duplicate rejection after 70 focused tests and Sol
review. No V1/Buck test model or selector behavior was imported. Native suite
metadata may now reuse these foundations in the next Gate A retry; strict
policy and function activation remain separate.

Commit `7abcbdce` accepts the V2-owned tests loading/query metadata Gate A.
Native suite membership, typed Starlark test metadata, exact capability,
implicit filtering, query provenance, and ordinary graph edges use the
existing V2 package/query DICE owners plus compact `Arc`/`SmallSet` storage.
Full owning-crate tests and independent Sol review passed. No V1/Buck test
evaluator, registry, graph, DICE key, or policy semantics were imported.
Request-local strict-suite plumbing and `tests()` activation remain a separate
design and implementation boundary.

The first post-Gate-A activation design retained that V2-owned boundary:
request-local policy, the current generic evaluator/candidate algebra, and
accessor-shaped loading methods only. Sol required three additional Bazel
oracle discriminators before implementation—nested filter isolation,
filter-before-uniqueness, and literal `-+tag`. No V1/Buck test evaluator or
error taxonomy is authorized by this `REPLAN`; the next packet changes only
the Bazel fixture.

Commit `1edb2775` accepts the three source-critical Bazel rows without changing
the extraction decision. The future activation remains V2 generic evaluator
and request-local policy work; Buck2 contributes only compact set/worklist
shapes, and V1 test-suite evaluation remains rejected.

The corrected activation design is Sol-accepted with the same decision:
implement the Bazel algorithm in V2's generic evaluator and request-local
loading accessor, reuse only compact set/worklist shapes, and import no
V1/Buck test semantics or DICE ownership.

Commit `3a8ae78a` accepts that V2-owned activation. The implementation uses the
existing generic evaluator, candidate arena, loading accessor, retained runtime,
and DICE package graph; Buck2 contributes only compact `SmallSet` uniqueness
and the ordinary iterative worklist shape. No V1 test evaluator, suite model,
strict-policy semantics, registry, diagnostic taxonomy, or DICE ownership was
ported. Exact one-shot/daemon oracle gates, request-local invalidation and graph
reuse, full affected tests, and Sol-low review passed.

The next `visible()` packet remains source/representation audit only. Inspect
V1/Buck visibility code as reference only after the pinned Bazel 9 rule,
package-group, and accessor semantics are fixed; no extraction decision or Rust
reuse is authorized in advance.

The visibility audit rejects V1's implementation semantics. In particular,
`app/slug_node/src/visibility.rs` uses a process-global locked string registry,
target-pattern matching, permissive parse/unknown-repository fallback, and
recursive group lookup without Bazel's DICE ownership, target inheritance,
Java asymmetry, dependency edges, or exact diagnostics. V1 coercion can
silently skip or broaden invalid values. None of that may be ported.

Compact immutable enum/list shapes and the already V2-owned generic filtering
and set patterns remain reference material only. The accepted next packet is a
new Bazel oracle fixture; only after it lands may a reviewed Stage 4 design
choose V2-native compact storage. No V1/Buck visibility code or global
registry is authorized.

Commit `3ecfbfce` lands that fixture with 32 future Slug rows and two
Bazel-only structural rows. The executable evidence corrected the earlier
`labels(visibility)` interpretation: raw explicit loadable group labels
project, omitted/default visibility is empty, and raw direct
`__pkg__`/`__subpackages__` values fail non-loadable lookup; effective
loadable group labels remain ordinary `deps` edges. Independent clean Bazel
runs and final Sol review accepted the corrected 34-command matrix.

The next extraction decision remains design-only and V2-native. Audit current
Stage 4 target/package/default/provenance/equality/edge ownership and specify
typed visibility and package-group storage before implementation. V1/Buck may
inform compact immutable collection shapes only; no registry, string-pattern
semantics, fallback, DICE ownership, or query behavior is authorized.

The first Stage 4 design review returned `REPLAN` for uncovered Bazel 9
`config_setting` default-public behavior and for unordered edge buckets. The
next packet adds only two oracle rows; the corrected design will use one
ordered tagged immutable edge slice. Neither correction authorizes V1/Buck
visibility semantics. Buck-derived compact sets/slices remain utility shapes
only.

Commit `a11b43da` accepts the two `config_setting` discriminators and preserves
all earlier normalized evidence. The corrected Stage 4 design is now
Sol-accepted: implement V2-owned typed visibility, direct package contents,
unresolved group/include labels, explicit provenance, and one ordered tagged
edge slice using compact Buck-derived utility shapes only.

The accepted ownership deliberately rejects eager recursive resolution in
package or unconfigured-graph DICE computes. Missing/wrong-kind references and
include cycles remain graph data; Stage 8's future request-local accessor owns
iterative cross-package resolution, diagnostics, and per-walk cycle state. No
V1 registry, string-pattern semantics, fallback, group evaluator, DICE owner,
or query-command implementation is imported.

Commit `f9ae7337` accepts the V2-owned representation with compact immutable
sets/slices and the existing package/query DICE owners. No V1 visibility
registry, target-pattern parser, permissive fallback, recursive evaluator,
global lock, or command implementation was imported. The only extracted shape
remains the already approved Buck-derived compact collection pattern.

Stage 8's first design audit retained the V2-only ownership and rejected any V1
import, but found three missing Bazel discriminators before activation:
cross-package group/include lookup, real-first real/fake same-label input
identity, and label-keyed materialization of two same-label fake callers while
retaining the first representative's consuming package. The fixture must grow
from 22 to 25 `visible()` rows first.

The corrected design uses the existing candidate arena, compact request-local
sets, typed visibility graph, and package-graph DICE keys. It passes predicate
callers through the existing printed-label `eval_all`, leaves streamed input
batches unmaterialized, performs no query-topology recording during visibility
lookup, and imports no V1 registry, pattern parser, fallback, evaluator, lock,
or cache.

Oracle commit `a376e30e` accepts the three missing discriminators and imports
no production or V1 code. It also corrects the source audit: ordinary Bazel
query uses label-keyed predicate materialization, not `FakeLoadTarget` object
equality. The future implementation can reuse V2's existing label-materialized
`TargetSet`, streamed candidate batches, compact cycle sets, and package-graph
DICE keys without changing provenance representation or extracting V1.

The corrected Stage 8 design is accepted for implementation with no V1 reuse
beyond already approved compact worklist/set shapes. It uses existing V2
candidate IDs, label materialization, typed graph nodes, and package-graph DICE
ownership. No V1 visibility parser, registry, evaluator, global state, or
fallback enters the bounded activation.

Commit `76025ede` lands that activation without importing V1 code or adding a
DICE key, cache, lock, provenance representation, formatter, or fallback.
Existing V2 candidate IDs, label materialization, streamed batches, typed
visibility nodes, compact `SmallSet` cycle state, and package-graph DICE
ownership were sufficient. The exact 25-row one-shot/daemon gate, ordered
singleton-delivery regression, no-topology assertion, and cross-package
format/restrict/delete/recreate lifecycle passed; independent final review
returned `ACCEPT` after one evidence-only test strengthening.
WP775 reuses that sole PackageGroupContents model below Loading in BuildAPI,
retaining the parser adapter and Query reexport. SmallSet exact members keep
unordered Eq/hash, subtree Arc slices keep ordered payload equality; the new
PackageSpecificationInfo shares existing dense Depset storage and Arc/Dupe/
Allocative lifetimes. Constant native Starlark equality never replaces complete
publication equality, including nested containers. Configured-node tracked
include/cycle ownership supplies native providers; no duplicate matcher, global
visibility registry, interner, donor semantic code, new DICE key or cache.
Membership/repository/local-negative, structural cutoff, sharing and same-DICE
restoration regressions cover reuse. No performance or memory-reduction claim.

### Stage 8 TestRunner semantic prerequisite decision (2026-08-11)

Source inspected: Bazel 9.2 `RuleConfiguredTargetBuilder`,
`TestActionBuilder`, and `TestRunnerAction`; V1 commit
`e218054d4c796655939b968d90208b185decb352` test provider, external runner,
orchestrator, client, event, and exit-code paths; current V2
`ActionSpec`/`ConfiguredNodeResult`/DefaultInfo/runfiles/Run view/REAPI
boundaries.

Decision: reject V1's Buck-specific external test-runner protocol, provider
shape, orchestration graph, event stream, and client exit machinery. Retain
only the already adopted V2 action-registry, immutable `Arc<[T]>`,
`CompactString`, deterministic small collection, `Dupe`, and
`Allocative` patterns for a future Bazel-owned TestRunner semantic action.
Do not add an interner, cache, weak identity hash, parallel action graph, or
command-owned reconstruction.

The future action is blocked on the real embedded `@bazel_tools//tools/test`
repository/content closure and generated-input/multi-output REAPI breadth.
Design that prerequisite first. Any later import must cite exact Bazel 9.2
verbatim files and preserve structural DICE equality plus separated
configured/action/REAPI/result identity domains.

### Stage 6 contextual command-configuration preparation utility decision (2026-08-28)

Source inspected: retained V2 configuration/DICE/Starlark/loading owners;
Buck2 immutable `Arc` slice, `Dupe`, `Allocative`, compact string and small
deterministic-map patterns; clean Zabel `0795445f…` request-session occurrence
and typed-final-option ownership as concept guidance only.

Decision: implement a V2-owned `Arc<[CommandConfigurationOccurrence]>`, one
analysis DICE preparation key and one batch update over the existing native
vector/Starlark map. Reuse retained compact utilities only. Do not import a V1
or Zabel parser, option table, scheduler, cache, identity, diagnostic or rule
engine; do not add an interner or retained standard map/set. Exact behavior is
anchored in pinned Bazel 9.2 `StarlarkOptionsParser`, `PlatformOptions` and
their tests. Retained-size, Arc-clone, equal-allocation, structural identity,
invalidation and lifecycle tests are the acceptance evidence.

### Stage 6 command-registration overlay utility decision (2026-08-28)

Source inspected: the accepted V2 contextual registration expander and typed
configuration projection; Buck2 immutable `Arc` slice, `Dupe`, `Allocative`
and compact `SmallMap`/`SmallSet` patterns; clean Zabel `0795445f…` separate
final-option/MODULE ownership as concept guidance only.

Decision: reuse the existing immutable registration result and phase-scratch
compact maps/sets for a configuration-keyed signed command expansion. Add no
V1/Buck2/Zabel import, retained standard collection, parallel registration
store, cache or interner. Exact sign, ordering and command-before-MODULE
behavior is anchored in pinned Bazel 9.2 `RegisteredToolchainsFunction`,
`RegisteredExecutionPlatformsFunction`, `SignedTargetPattern` and
`TargetPatternUtil`; focused ordering, structural equality, observation and
lifecycle tests are the acceptance evidence.

### Stage 6 configured platform/toolchain utility decision (2026-08-28)

Source inspected: current V2 structural configuration, configured node,
platform, condition, registration and marker owners; Buck2 execution-platform
immutable values and ordered scratch maps; V1 toolchain resolution; clean
Zabel `0795445f…` target-platform and requested/actual type separation.

Decision: retain configured platforms and resolution rows in immutable
`Arc` slices with canonical configured keys, `Dupe` and `Allocative`; use
compact ordered maps/sets only as compute scratch. Reject V1 string labels,
host-as-target fallback, standard hash collections and selector ownership;
reject Buck2/Zabel semantic ownership, IDs, stores and schedulers. Add no
cache, interner, retained standard collection or provider-shaped placeholder.
Pinned Bazel 9.2 alone fixes selection behavior; retained-size, unchanged-Arc,
invalidation, cancellation and repair checks are required implementation proof.

### Stage 4/5/7A configured-fragment utility decision (2026-08-30)

Source inspected: pinned Bazel 9.2 `FragmentCollection`, `RuleContext`,
`StarlarkSubrule`, `CppConfiguration`, `BuiltinRestriction`, and Exec-transition
sources; authenticated rules_cc 0.2.17 `fdo_context.bzl`; the retained
starlark-rust evaluator/method-dispatch and Buck2-derived compact collection
owners; and Zabel's evaluator-local fragment projection as peer guidance only.

Decision: implement one V2-owned evaluator-local `CppFragmentProjection` over
the sole structural `SlugConfiguration`, one shared frozen `cpp` value, and
separate cached rule/subrule collection facades with their own declaration
authorization. Reuse `Arc`, `Dupe`, `CompactString`, and `SmallSet`; import no
V1, Bazel Java, Buck2 semantic owner, or Zabel code/layout. Add no parser,
interner, DICE key, cache, lock, parallel C++ options store, rules_cc branch, or
`cc_common`/`cc_internal` special case. Bazel 9.2 alone fixes the 12-name active
inventory, complete default private-API allowlist, six admitted FDO-facing
methods, and bounded host-compilation-to-Exec projection. Absolute-path profile
producers, other fragments, other Exec rewrites, and action builtins remain
explicit successors. Hash/ledger, caller provenance, target/Exec separation,
stable-daemon C0/C1/C0, retained-size, cap, and staged-only review are the
acceptance evidence.

Implementation status: complete and terminally accepted at 665 production and
648 proof additions. The retained utility use remains bounded to the reviewed
compact/shared ownership shapes; no V1 or peer-implementation semantics entered
the production path.

### Stage 6 typed runfiles/DefaultInfo utility decision (2026-08-31)

Source inspected: the accepted V2 Artifact, dense depset, provider and action
owners; pinned Bazel 9.2 Runfiles, SymlinkEntry, DefaultInfo and configured-
target construction sources; Buck2-derived retained compact utilities; and
clean Zabel `0795445f…` runfiles phase ownership as peer guidance only.

Decision: reuse V2 `AnalysisArtifact`, dense `Depset`/`AnalysisDepset`, `Arc`,
`CompactString`, `Dupe`, `Allocative`, and phase-scratch Fx maps for a typed
immutable runfiles category. Import no V1/Buck2/Zabel semantic owner, parser,
rule implementation, scheduler, cache, interner, layout or compatibility
claim. The private SymlinkEntry occurrence token preserves Bazel identity-
sensitive leaf behavior; iterative topology conversion and bidirectional alias
maps preserve structural publication identity without a parallel retained
graph. Exact behavior remains pinned to Bazel 9.2, while Rust Unicode/layout
and DICE identity stay Slug-native.

Implementation status: terminally accepted at 837 net / 1,001 gross production
and 255 net / 286 gross proof lines. No V1 extraction was required. The next
support-action successor must continue to reuse the accepted typed owners and
must not add a parser, global cache, rule-family branch or second runfiles
representation.

### Stage 6 runfiles support-action utility decision draft (2026-08-31)

Proposed reuse is one shared `Arc<RunfilesSupport>` across the complete provider
and four typed recipes, with dense runfiles/package depsets retained once and stable
Artifact deduplication kept as iterative phase scratch. A narrow private typed
FilesToRun carrier corrects nested/subrule transport without a generic payload,
second graph, interner, cache, task, or path-based association. Atomic registry
preflight owns publication; no lock crosses evaluation or computation.

The former three-action proposal is rejected because Bazel 9 Bzlmod registers
`RepoMappingManifest` first. Commits `80a6bfd3a` and `2483dd7e2`
terminally accept its complete package-metadata/collector prerequisite. The
corrected four-action proposal also adds one private source-manifest Artifact,
one typed action-family enum and a special RunfilesTree output discriminator;
it imports no V1/Buck2/Zabel semantic owner, representation or layout.

Independent retained-representation review returned `ACCEPT` for R2. R3 adds
only the pinned-source-required unresolved-symlink Artifact admission to the
existing runfiles importer; focused correction rereview returned `ACCEPT`.
Bazel 9.2 fixes behavior; Zabel is peer ownership/optimization guidance only.
Existing `Arc`, `Dupe`,
`Allocative`, compact maps, retained Artifact, action registry, and dense
depset utilities are sufficient; add no interner, cache, global state, task,
lock, flattened repository list, full-child retention or second runfiles
graph.

### Stage 4/6 transitive runfiles package-mapping correction (2026-08-31)

Independent review rejects the three-action/no-mapping draft. Under Bzlmod,
Bazel's external-repository server setting makes transitive package tracking
mandatory and produces `RepoMappingManifest` first. A caller-created absence
token is not semantic evidence.

The corrected prerequisite proposes one dense configured-result package closure
whose leaves retain canonical package identity, selected mapping entries, and
generated-owner cohort identity. This follows Zabel's useful separation between
configured package closure and later manifest derivation while deliberately not
copying its digest/store representation. No action, mapping bytes, cache,
interner, new DICE key, or V1 owner is admitted before independent review.

### Stage 4/6 transitive package collector utility correction (2026-08-31)

Source inspected: the complete Legacy/Observed root mapping keys and views,
root/external PackageRecorder paths, configured condition/platform/toolchain
preparation, all configured edge producers, pinned Bazel 9.2
`TransitiveDependencyState`, `TargetProducer`,
`ConfiguredTargetAndDataProducer`, dependency/config-condition/native-
toolchain rules, and Zabel `0795445f…` configured/nonconfigured transitive
package owners as peer guidance.

Decision: reuse Slug's existing root-mapping DICE owner, immutable `Arc` values,
compact scratch maps/sets and Buck2-derived dense depset. Add one neutral
package/mapping leaf and one phase-local collector with separate direct-package
and configured-child inputs; publish only the dense closure on existing
loading/analysis results. Selector conditions are configured rows, selected
toolchain implementations contribute, and requested types/candidate platforms
remain noncontributing resolution topology. Do not import Zabel's repository
IDs, stores, physical-fingerprint digests, registration family, layout or
scheduler, and do not add a V1 owner, flattened repository set, cache,
interner, task, lock or new DICE key. Bazel 9.2 alone fixes package contribution
and mapping behavior; Zabel informs only phase ownership and compact
representation.

Implementation status: independent R3 correction rereview returned `ACCEPT`.
The loading/metadata implementation candidate reuses the existing immutable
mapping slices, `Arc` ownership, `CompactString`, `Allocative`, and accepted
dense depset alias. It adds no flat set, cache, interner, global owner, lock, or
new DICE key. The configured collector remains the separate reviewed successor;
neither implementation may create an action or complete FilesToRun.

R4 correction: terminal implementation review found that the older
`PackageLoadKey` could still construct an empty-mapping `LoadedPackage` for
legacy query/runtime adapters. Extract the existing immutable evaluation
fields into one `Allocative` core and use distinct complete and legacy wrappers;
only the complete wrapper retains `Arc<RunfilesPackageMetadata>`. This is a
bounded type-isolation refactor, not a second retained graph or mapping owner.
It preserves Arc-owned frozen-module lifetimes, adds no collection, interner,
cache, task, lock, key, or deep clone, and prevents the legacy result from
entering configured package-closure consumers at compile time.
Independent R4 design correction review returned `ACCEPT`; implementation may
now apply only this type isolation and the missing innate-owner proof before
terminal correction review.

Implementation candidate: the common evaluation core preserves the prior
structural equality cutoff and frozen-module lifetime, the complete wrapper
adds one `Arc<RunfilesPackageMetadata>`, and the legacy wrapper adds no bytes.
The existing 28-test bzl-invalidation suite and full loading/query dependents
pass; no retained collection, clone, cache, interner, task, lock, or key was
added. Independent terminal correction review returned `ACCEPT`. The
configured collector landed in `2483dd7e2` with one dense closure per result,
typed prepared carriers, iterative composition, and no second graph. The
corrected four-action support design is now the active successor.
Its implementation candidate uses only the accepted Rust-native typed owners,
passes the required serial validation and cap/hygiene gates, and introduces no
V1 extraction or semantic owner. R3 terminal review nevertheless returned
`REPLAN`: the analysis seam discarded `HostPathFlavor`, permitting the
non-Windows graph for Windows. R4 retains the existing typed
flavor/environment pair and fails closed before provider/registry publication.
The flavor is an eligibility gate, not a new retained recipe field; no new
collection, clone, cache, interner, task, lock, key, graph, or memory owner is
added. Focused R4 review returned `ACCEPT`; the corrected candidate passes the
full serial gates within the unchanged caps. Terminal implementation review
also returned `ACCEPT`; no V1, Buck2, or Zabel semantic owner was introduced.

### Native filegroup provider utility decision

Native filegroup forwarding adds no extraction or retained representation. Its
private native builder composes existing dense AnalysisDepset/Depset roots,
RetainedRunfiles, DefaultInfo, FilesToRunProvider and ProviderOccurrence; Arc/Dupe
and Allocative lifetimes remain configured-node owned. Selector/child joins and
neutral-attribute/visibility checks are phase scratch, using existing tracked
package owners. Runfiles preserves compile-order files, stable auxiliary DAGs,
empty-child conflict policy and nonempty prefix checks without flattening into a
second retained union. Empty InstrumentedFilesInfo's facade owns only frozen
evaluator fields and lowers into the existing occurrence; no heap crosses DICE
publication. No cache/interner/key/lock or performance claim is introduced.

### Stage 6 FilesToRun Spawn expansion utility decision (2026-08-31)

Status: implementation terminally `ACCEPTED` in commit `21db5d7b8`; the
initial design review's sole `REPLAN` was a mistyped pinned
`SpawnAction.java` digest, which focused correction rereview accepted.

Decision: reuse the existing Rust-native `FilesToRunProvider`,
`AnalysisArtifact`, dense `AnalysisDepset`/`RetainedArtifactInputs`,
`SmallMap`, `Arc<RunfilesSupport>`, `Allocative`, and one shared
`PublicationEqState`. Add no V1 extraction, Buck2 import, second graph,
flattened File vector, interner, cache, task, lock, DICE key, or deep clone.
The provider clone retained by one action is a bounded shallow clone of dense
handles, Artifacts, and an `Arc`; changing provider occurrence identity to add
another `Arc` is deferred until a measured need exists.

Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a`
`ARCHITECTURE.md`, `providers.zig`, `starlark_action_registration.zig`, and
`logical_actions.zig` are reference-only peer guidance for keeping provider
authentication through action lowering and sharing one invocation-scoped
depset import context. Copy no Zig code, row layout, IDs, errors, action
representation, scheduler, cache, digest, or compatibility claim. Bazel 9.2
`FilesToRunProvider`, `RuleConfiguredTargetBuilder`, `SpawnAction`, and
`StarlarkActionFactory` remain the sole exact behavior authority.

Implementation preserves the frozen utility decision: one dense provider root,
one shared `PublicationEqState`, shallow provider clones and no flattened File
vector or second graph. Final growth is 152 net / 604 gross production and 254
net / 304 gross proof Rust lines. Full serial owner/downstream and terminal
review pass. The next Bzlmod declaration-signature packet changes only generated
call binding and has no retained utility, hashing, collection, interning, clone,
memory-accounting or V1 extraction decision.

### Stage 6 assigned-global Starlark module utility decision (2026-08-31)

Status: implementation terminally `ACCEPTED` after a focused design correction
requiring assigned origin and public visibility together for `use_repo_rule`,
in `WP-6-7A-bzlmod-declaration-selection-identity-parity-r1`; commit pending.

Source inspected: Buck2 `088c75c7e36805df99c3de29062baa95db700b8b`
starlark-rust `environment/{names,modules}.rs`, evaluator module stores, and
load evaluation; pinned Bazel 9.2 net.starlark `Module.getGlobals`,
`BzlLoadFunction.execAndExport`, `RegularRunnableExtension`,
`InnateRunnableExtension`, `StarlarkRepoRule`, and the named runfiles/Bzlmod
tests. V1 supplies no applicable owner.

Decision: retain Buck2's `SmallMap` name/slot table and slot-indexed assignment
stores. Add one evaluation-scratch packed assignment bit per slot and fold it
into the existing frozen name entry, with a layout assertion that the retained
tuple does not grow. Public/private visibility remains unchanged and distinct
from assigned/load origin. One hidden `FrozenModule::get_assigned` returns an
assigned binding together with its unchanged visibility. Module-extension
selectors accept either visibility; `use_repo_rule` requires `Public` from the
same origin-aware lookup so public-named raw loads remain excluded. No
parser/source scan, second map/set, interner, cache, global state, DICE key, or
producer-side table is admitted.

Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a`
`module_extension_declaration_host.zig` and
`module_extension_execution_capture.zig` are concept/test-only guidance for
first producer label/name retention through repository-rule aliases. Copy no
Zig code, layout, allocator, evaluator, scheduler, cache, error, or behavior.
Bazel 9.2 alone fixes assigned-global selection and alias semantics.

Memory class: the packed mutable bits are evaluator scratch and die at freeze;
the folded bit is DICE-retained frozen-module semantic metadata with no new
allocation and no evaluator borrow. Existing source/manifests own invalidation,
existing frozen heaps own values, and existing DICE publication/cutoff,
cancellation, eviction and shutdown lifetimes remain unchanged.

### Stage 6 configured exec dependency utility decision (2026-09-01)

Status: implementation terminally `ACCEPTED` in commit `20bbe8661` for
`WP-6-7A-default-exec-configured-label-dependency-implementation-r2`.

Decision: reuse existing Buck2-derived `CompactString`, `Arc` slices,
`Allocative`, structural configuration values and provider owners. Add one
small shared `ConfiguredExecGroup::{Default, Named}` value and one typed
attribute-edge relation carrying target, exec or complete canonical Starlark
transition outputs. The evaluator-only `ctx.executable` slice shallowly
projects the already-prepared FilesToRun provider and does not enter a DICE
result. Add no V1 extraction, second graph, interner, cache, task, lock, DICE
key, provider owner or reconstructed configuration token.

Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a`
`exec_group_resolution.zig`, `session_configured_exec_group_relation.zig` and
`session_configured_owner_value.zig` are peer guidance for typed group/relation
ownership only. No Zig representation, IDs, selection semantics, scheduler,
cache, limits or behavior is imported. Bazel 9.2 remains sole authority, and
BCR Starlark continues to own rule bodies including `cc_internal`; rules_rust
and `cc_common` are downstream consumers.

### Stage 4/6 recursive BUILD-glob utility decision (2026-09-01)

Status: architecture independently `ACCEPTED` after the bounded
`exclude_directories` and symlink-cycle correction in
`WP-6-7A-recursive-build-glob-category-design-r1`. Implementation R1 ended
`REPLAN` only because removing both superseded Host parsers produced 987 gross
production lines against an underestimated 720-line production cap. R2 changes
that cap to 1,000 while preserving the 1,720 total cap and every architecture,
allowlist and proof boundary. Independent cap-correction review recomputed the
987 production/624 proof/1,611 total gross candidate and returned `ACCEPT`;
the mandatory full suite then exposed one protected assertion that still
requires the forbidden exclude traversal. R3 permits only that proof
expectation to retain the two include keys instead of three include/exclude
keys, producing 987/626/1,613 gross under unchanged caps. Independent R3 review
returned `ACCEPT`; terminal implementation acceptance remains pending.

The authentic replay then cleared recursive parsing and exposed the existing
external-package `GlobUnsupported` adapter at `@@platforms//host`, so R3 ended
`REPLAN`. R4 proposes no V1 extraction: retain a Root/materialized-External
scope on the existing Host traversal, reuse authenticated external boundary
keys, derive the materialized root from the selected Host BUILD source, and
reuse the package-attempt retry driver. Zabel's analogous source-root split is
peer guidance only. New DICE keys, copied listings/trees, caches, locks and
built-in catalog glob claims remain forbidden; independent review is pending.
Independent R4 review returned `ACCEPT` on complete source identity, acyclic
existing-key ownership and unchanged segment-key equality. The bounded
1,272/833/2,105 implementation then passed the full loading suite, dependent
checks and authentic replay through `@@platforms//host`; independent terminal
review returned `ACCEPT`. The replay now stops at the separate generic
module-extension `StringDict` schema category. No V1 extraction occurred.

Decision: replace the split raw flat-pattern validator and separately retained
Host pattern with one V2-owned immutable `GlobPattern`: one `Arc<str>` raw
spelling, one `Arc` fragment slice, range-based ordinary fragments and unit
recursive fragments. A cheap pattern-plus-index segment view preserves the
current segment key's byte/discriminator equality and sharing. Retain
`Allocative` and `Dupe`; use phase-local linear-space matching scratch. Add no
V1 extraction, owned `String`/`Vec` graph field, interner, regex cache, second
parser, DICE key, lock, evaluator borrow or semantic side store. Bazel 9.2
`UnixGlob`, globber and package-loading sources/tests remain the exact semantic
authority.

Buck2/starlark-rust contributes only the already-retained `Arc`, `Dupe`,
compact immutable slice and `Allocative` utilities. No new utility is imported.
Zabel `0795445f3ab60f4e49070bdd0b94425c5610f73a`
`build_glob_pattern.zig`, `session_package_glob_computation.zig` and recursive
package-source tests are concept/test-only guidance for explicit recursive
states and route pruning. Copy no Zig representation, key, policy, allocator,
scheduler, cache, error, order or limit.

Memory class: parsed include and successful exclude patterns replace existing
retained raw `GlobSpec` rows and the Host traversal's separately parsed pattern;
their immutable arcs live only with the existing package/Host DICE values and
release on ordinary invalidation/eviction/shutdown. Deferred invalid-exclude
diagnostics exist only in a failing evaluation. Match state is evaluator/phase
scratch. No service-retained cache or asynchronous transfer memory is added.

### Stage 6 module-extension tag schema utility decision (2026-09-01)

Status: R1 architecture review returned `REPLAN` before Rust; independent R2
architecture review accepted the semantic architecture; proof-only R3 is
independently accepted for
`WP-6-7A-module-extension-tag-attribute-schema-category-implementation-r5`.

Decision: no V1 extraction and no second tag-only value family. Extend the
existing V2 `AttributeKind`/`CoercedAttributeValue` once with compact
`IntegerList(Arc<[i32]>)`, retain schema policy beside the existing descriptor,
and reuse those values through rule, macro, repository-rule and tag paths.
Invocation-only immutable Starlark collections belong to the already-live
starlark-rust `FrozenHeap`; DICE values remain heap-independent.

R1's exact non-visible-label failure-order claim could not fit the shared
canonical-label value without a prohibited second representation, so R2 keeps
complete exact valid/visible conversion and fail-closed invisible labels while
deferring only their precise diagnostic precedence. R2 also corrects tag
semantics to ignore rule-policy `allow_empty` and keeps `_private` as the
public supplied/default/runtime/`dir` field name. These corrections do not
change the no-extraction decision, value owner, lifetime, allowlist or caps.
Independent R2 review accepts that utility and lifetime decision; Rust is
authorized, with only precise non-visible-label diagnostic precedence
remaining explicitly deferred.

Implementation validation selected R3 only because an existing prepared-input
test outside R2's proof allowlist asserted that an unused `attr.string_list()`
tag schema was unsupported. Permit changing that one assertion to successful
preparation. No production ownership, extraction decision, compatibility
surface, representation, lifetime or cap changes; independent review was
required before terminal validation resumed. Independent R3 review returns
`ACCEPT`; the named expectation is necessarily stale and the update does not
mask an implementation error.

The dependent analysis check selected R4 without changing the no-extraction
decision: project the shared `IntegerList` through existing rule and transition
Starlark allocators, and consult the retained `allow_empty` bit for ordinary
configured rules. Independent review returns `REPLAN` only on phase order:
Bazel validates completed prerequisites before the nonempty check. R5 moves
the check after existing dependency validation and before rule implementation,
with a dual-invalid precedence proof. Only the three named analysis source
files join ownership; tags still ignore the bit, other consumers remain
unchanged, and no representation, graph, lifetime or cap is added. Independent
R5 review is pending.
Independent R5 review returns `ACCEPT`; the corrected phase, proof boundary,
shared representation and no-extraction decision are coherent.

R5 implementation is terminally `ACCEPTED` at 592 production/777 proof/1,369
total gross Rust lines. Independent terminal review confirms that the one
shared compact `IntegerList` and invocation-local starlark-rust `FrozenHeap`
need no V1 extraction or second tag representation. The authentic rules_rust
configured-query replay clears the schema category and selects
`module_ctx.extension_metadata(...)` as the next generic docs-first audit.

### Stage 6 module-extension metadata utility decision (2026-09-01)

Candidate packet
`WP-6-7B-module-extension-metadata-construction-and-capture-implementation-r2` requires
no V1 extraction. Promote the existing V2 lockfile-v28 sorted facts model
behind a narrow public Bzlmod API and add one compact metadata selection value
beside it. Reuse `CompactString`, `SmallSet`, `SortedMap`, immutable `Arc`
slices and `Allocative`; do not create a loading-only facts tree, serde value
graph, evaluator-retained value, cache or interner.

The selected-owner and legacy aggregate inputs retain already-owned matching
root proxies, and the existing invocation receipt owns detached metadata on
both paths. This prepares later facts hydration, lockfile persistence and
warning/fixup consumers without claiming them now. Bazel 9.2 remains semantic
authority; Zabel's typed transient value and evaluator-release capture are
peer guidance only. Independent architecture review is required before Rust.

R1 review returned `REPLAN` on constructor/default/root-presence semantics, not
on ownership or extraction. R2 requires an empty list beside `"all"`, one
default-normalized receipt value for `None` and explicit default metadata, and
root-presence-conditioned fixup/validation. The no-extraction decision and
shared compact owner remain unchanged; focused R2 rereview is required.

Focused R2 rereview returns `ACCEPT`; the no-extraction decision is final for
this implementation packet.

Terminal implementation review and focused correction rereview return
`ACCEPT`. The packet closes at 584 production/356 proof/940 total gross Rust
lines with the existing lockfile-v28 `Facts` owner and Buck2-derived compact
sets/maps; no V1 utility extraction, second facts graph, cache or interner was
introduced. The next generic attribute-flag category remains a fresh
docs-first audit rather than an extraction continuation.

### Stage 6 attribute-property flag utility decision (2026-09-01)

`WP-6-7C-attribute-property-flag-category-implementation-r4` requires no V1
extraction. Generalize the existing V2 `AttributeFlags(u32)` owner in place to
the complete Bazel 9.2 property set and retain it through existing immutable
schema/macro/subrule projections. Add no strings in frozen schemas, per-flag
booleans, cache, interner or DICE key. Zabel's parallel complete-name table is
peer optimization guidance only. Independent corrected architecture review
returns `ACCEPT`.

Zabel `0795445f...` schema-ordered tag slots, compact typed tag values and
invocation freezing are peer optimization guidance only. Copy no Zig type,
allocator, evaluator, scheduler, cache, diagnostic or behavior. Bazel 9.2 is
the sole authority for the fourteen ordinary kinds, conversion/default/error
order and label semantics.

R3 terminal review changed only failure-order and publication boundaries; R4
keeps the same one-word V2 owner and adds no predicate representation,
provenance state, cache, interner or DICE key. Focused design and terminal
implementation rereviews return `ACCEPT`. The implementation closes at 537
production/371 proof/908 total gross Rust lines with no V1 extraction.

### Stage 6 rule-class restriction utility decision (2026-09-01)

`WP-6-7D-rule-class-restriction-category-implementation-r2` requires no V1
extraction. Use one canonical sorted `Arc<[CompactString]>` behind an
unrestricted/only enum in the existing loading schema owner. This keeps clones
cheap and equality set-like without retaining evaluator values, insertion
order or duplicate count. The effective alias actual class belongs on the
existing alias child edge; no registry, cache, interner or new DICE key is
introduced.

Buck2 compact collections and Zabel's declaration/target-kind separation are
concept and test guidance only. Existing V2 `CompactString`, immutable Arc
slices and `Allocative` are sufficient. Independent architecture review must
accept the retained representation before Rust.

R1 review narrowed only runtime boundaries for alias-to-file and configured
aspects; it did not change the representation or no-extraction decision. R2
keeps the same sorted Arc predicate and alias-edge class projection for
configured actual targets.

Focused R2 architecture rereview returns `ACCEPT`; the no-extraction decision
is final for this packet.

### Stage 4/5/6 root repository load-route utility decision (2026-09-01)

`WP-4-5-6-7A-root-repository-load-route-publication-replan-r1` requires no V1
or Buck2 extraction. Reuse existing V2 `Arc<Result<...>>`, `Dupe`,
`Allocative`, typed workspace/apparent/canonical identities,
`HostRepositorySourceRoute` and `PathObservationEpoch`. The new retained key
adds only workspace, apparent name and one admission word; its success retains
one existing immutable source route and copies no mapping, RepoSpec, generated
effect plan, source tree or evaluator heap.

Add no `String`, `Vec`, map/set, hasher, interner, cache, lock or global owner.
Zabel's composed repository-source family and selected materialized package
source are concept/test guidance only; copy no Zig representation, allocator,
store, scheduler or behavior. The existing compact utility set is sufficient,
Independent public-DICE architecture review returns `ACCEPT`; the
no-extraction decision is final for this packet.

The recursive sibling-load replan does not alter that decision. Selected
mappings already retain each graph-derived extension unique name, and the
owner certificate already retains the complete validated repository-call
result. Authenticate the canonical namespace in the existing demand helper;
do not add an index, map, cache, interner or copied generated-definition set.
Zabel's complete generated-repository projection remains concept/test guidance
only, while Bazel 9.2 owns the exact namespace and sibling visibility behavior.

### Stage 4/5 repository-rule file-admissibility utility decision (2026-09-01)

`WP-4-5-7A-repository-rule-file-admissibility-category-implementation-r2`
requires no V1 or Buck2 extraction. Reuse the already adopted V2
`FileAdmissibility` value: a small enum containing NoFiles, AnyFile or one
immutable ordered `Arc<[CompactString]>` suffix slice plus an independent
single-artifact bit. Add it directly to the existing Allocative frozen
repository attribute schema so projection and DICE equality remain structural.

Add no `String`, `Vec`, second collection, map/set, hasher, interner or cache;
do not copy suffix storage per invocation. Zabel's generic repository
declaration host is concept/test guidance for retaining ordinary schemas apart
from explicit invocation values. Copy no Zig representation or behavior.
Independent retained-representation review must accept this no-extraction
decision before Rust.

Independent review returns `ACCEPT`; the no-extraction decision is final for
this packet. Preserve Arc sharing within one frozen definition/call cohort, but
do not assert pointer identity across separately evaluated declarations.

R2 adds one existing cross-surface proof module solely to update two stale
repository-rule `allow_files` rejection expectations. It adds no retained
state, utility, extraction candidate or production owner; focused correction
rereview returns `ACCEPT` before Rust begins.

Implementation and terminal review return `ACCEPT`. The existing
`FileAdmissibility`, `Arc<[RepositoryRuleAttribute]>`, `CompactString` and
`Allocative` owners are sufficient; no V1/Buck2 extraction, copied suffix
storage, collection, cache or interner was added.

### Stage 4/5 package-context label parser utility decision (2026-09-01)

`WP-4-5-7A-package-context-label-string-category-design-r2` requires no V1 or
Buck2 extraction. Refactor the existing V2 `ResolvedOptionLabel` lexical
grammar into a private borrowed spelling owner and add a package-context
projection to the existing `CanonicalLabel`. Reuse `PackagePath`, `TargetName`
and `CanonicalRepoName`; add no retained syntax/raw-label type, second label
identity, mapping copy, collection, cache, interner, registry, DICE key or I/O.

starlark-rust's Bazel binary example independently demonstrates the complete
shorthand grammar but is not a production utility owner. Clean Zabel
`0795445f...` supplies peer guidance for separating borrowed syntax from active
module mapping. Copy neither implementation's retained type, allocator,
evaluator host, cache, diagnostic nor behavior claim. Independent architecture
review must accept this no-extraction decision before Rust.

R1 review changes no utility decision. R2 adds only caller selection among
already-retained mappings and construction-time duplicate detection after
canonical label-key conversion. It retains no conversion context, raw key,
collision index or mapping copy; request-local vectors/`SmallMap` probes are
sufficient. Focused R2 rereview must accept the corrected category before Rust.
Focused R2 rereview returns `ACCEPT`; duplicate checks compare canonical
repository/package/target projection rather than optional Slug mapping
provenance and retain no collision index.

Terminal R2 implementation review's ordinary-base, deferred-output and proof-
allowlist corrections do not change the utility decision. R3 still reuses the
same borrowed parser and existing `CanonicalLabel`; it adds no extraction,
retained context, mapping copy, collection, cache, interner, registry, DICE key
or I/O. Focused R3 rereview must accept the corrected call-site ownership and
non-widening boundary before Rust resumes.
Focused R3 architecture rereview returns `ACCEPT`; the no-extraction decision
remains final for this packet.

Terminal R3 implementation review's repository-output correction does not
change the utility decision. R4 selects an existing definition label at the
call site and preserves the old private output parser; it adds no utility,
retained context, mapping copy, collection, cache, interner, registry, DICE key
or I/O. Focused R4 architecture rereview must accept that bounded call-site
correction before Rust resumes.

Focused R4 architecture and terminal implementation rereviews return `ACCEPT`.
The borrowed parser, existing `CanonicalLabel`, request-local collision probes
and caller-owned mappings are sufficient; no V1/Buck2 extraction, copied donor
type, mapping copy, retained syntax, collection, cache or interner was added.

### Stage 4/5 repository-source glob routing utility decision (2026-09-01)

`WP-4-5-7A-repository-source-glob-routing-category-implementation-r2`
requires no V1 or Buck2 extraction. Extend only the existing traversal scope
with the already-retained `HostRepositorySourceRoute`; consume the existing
catalog directory-listing and external package-boundary keys directly. Keep
the accepted `Arc` slices, `Dupe`, `Allocative`, compact `SmallSet`, parsed
`GlobPattern` and complete-only DICE equality. Add no retained collection,
owned graph `String`/`Vec`, copied tree, interner, cache, key, lock or task.

Catalog candidate rows are traversal scratch and disappear after the existing
compact sorted match slice is published. Clean Zabel `0795445f...`
`session_package_glob_computation.zig` and
`session_source_directory_key.zig` are concept-only guidance for one glob
producer over source-owned directory facts. Copy no Zig representation,
allocator, matcher, scheduler, cache, error, order, limit or behavior claim.
Independent DICE/retained-identity review is required before Rust.

Initial review changes no utility decision. The correction requires one
integrated catalog-boundary dependency test and pure negative projection tests;
all candidate rows remain traversal scratch, and no retained utility, key,
collection or donor extraction is added. Focused rereview is required.
Focused rereview returns `ACCEPT`; the no-extraction and scratch-lifetime
decision is final for this packet.

R1's proof-only `REPLAN` changes no utility decision. R2 replaces an
unobservable successfully published `tools/res` package assertion with exact
raw request-adapter match slices and a later typed declaration-error stop. It
adds no retained type, collection, cache, key, lock, donor code or extraction.

The implemented R2 route retains that decision: 228 gross production and 302
gross proof Rust lines reuse the existing compact traversal state, catalog
listing and external-boundary owners. Complete serial validation and authentic
replay pass to the next generic declaration-schema boundary. No V1, Buck2 or
Zabel code extraction is required for the next audit; Zabel remains peer
architecture guidance only.

The 2026-11-10 [complete-anchor correction](wp1225-general-repository-workspace-design.md#repository-glob-complete-anchor-preservation)
reuses the existing listing-key anchor field and immutable Arc/Dupe/Allocative
source context. It adds no retained field/type, collection, cache, descriptor,
credit exemption or donor import. Logical anchors remain complete DICE inputs;
existing anchored listing resolves terminal Source facts without path inference.
The linked component proof carries causal, ownership and genuine native gates.

### Repository Label-path owner utility decision (2026-09-02)

`WP-2-4-5-7A-repository-label-path-owner-design-r1` requires no V1 or Buck2
extraction. Reuse the retained Buck2-derived `SmallMap`, `Dupe` and `Allocative`
patterns and existing `Arc`, `CompactString`, `NormalizedAbsolutePath`,
`PathObservationNamespace`, source-route and canonical package/target types.
The retained key holds one source and address; the retained value holds one
path and namespace. The prepared map is invocation scratch capped at 256 and
is never published or cached separately.

Add no interner, arena, global cache, registry, path parser or large clone.
This is Slug-owned composition of existing semantic owners, so no extraction-
ledger row is added. Address/key/value size assertions and the active packet's
384/128-byte key/value ceilings are mandatory. Independent retained-
representation review returns `ACCEPT`.

Terminal correction rereview preserves that decision. The accepted owner and
retry bridge reuse only the named compact identity/path values, `SmallMap`,
`Dupe` and `Allocative`; the 256-entry map remains invocation scratch and warm
reuse belongs to the natural DICE values. Size assertions pass. No V1, Buck2
or Zabel code is extracted, and no ledger row, interner, cache, registry,
global state or alternate path representation is added.

### Rule-initializer declaration-retention utility decision (2026-09-03)

`WP-4-7A-rule-initializer-declaration-retention-implementation-r1` requires no
V1 or Buck2 extraction. Reuse starlark-rust's existing `Value`/`FrozenValue`,
Slug's `RuleDefinitionGen`, `Freeze`, `FrozenBzlModule`, flattened
`FrozenBzlLifetimeEntry` closure and `Allocative`. Add exactly one optional
callable pointer to the transient/frozen rule definition; no owned heap, raw
pointer, collection, string, map, set, interner, registry or cache is needed.

The callable is frozen once with its defining module and remains valid because
the existing lifetime-only module closure already accompanies imported rule
values through BUILD evaluation. Compile-time/test assertions must keep the
optional transient and frozen slots pointer-sized; pointer freeze/clone is
constant-time. Every initializer-bearing target call fails before package
lowering, so the pointer
does not enter `StarlarkRuleImplementation`, `PackageEvaluation` equality,
configured analysis or any DICE value beyond the already-owned frozen module.
Existing source digest and recursive load-manifest fingerprint remain the sole
semantic invalidation owners.

The pointer is temporary declaration state. A future complete initializer-
runtime packet may remove the invocation guard, consume the callable into
ordinary package values and then let the pointer die with the loading module;
it must not retain a second configured identity without a new utility review.
No benchmark is required. Independent retained-representation review returns
`ACCEPT`; any new retained graph, copied callable or lifetime owner returns
`REPLAN`.

### Rule `attr.label` computed-default retention utility decision (2026-09-03)

Adopted packet
`WP-4-7A-rule-label-computed-default-declaration-retention-implementation-r1`
requires no V1 or Buck2 extraction. Reuse starlark-rust `Value`/`FrozenValue`,
the existing frozen-module lifetime closure, transient `Vec` construction,
immutable `Arc<[T]>`, `u32` schema indexes and `Allocative`.

Replace the descriptor's boolean marker with `Option<V>`, one pointer only when
a callback exists. Keep actual rule uses in a sparse schema-ordered slice of
`{ schema_index: u32, callback: V }`; do not add a pointer to every attribute
schema. Freeze/import/re-export clones pointers or the Arc in constant time.
Add no string, map/set, interner, cache, registry, raw pointer or heap owner.

Every consuming target call stops before package lowering, so this carrier
does not enter final package/configured state, semantic equality or another
DICE value. Existing source digests and recursive manifest fingerprints own
invalidation; overlapping requests share only immutable frozen modules. Proof
must report exact owner sizes, keep `Option<Value>`/`Option<FrozenValue>`
pointer-sized, bound the sparse entry to two machine words and confirm
`Allocative` includes the slice. No benchmark is required for this cold,
sparsely populated declaration boundary.

The carrier's deletion condition is a separately reviewed complete computed-
default runtime that owns callback arguments/results, label context,
configurable combinations, package mutation and configured/query identity.
Independent retained-representation review returns `ACCEPT`; this sparse
no-extraction decision is final for the active packet. A per-schema pointer,
copied callable, new owner/cache/interner or configured retention returns
`REPLAN`.

### Execution-group declaration-closure utility decision (2026-09-03)

Adopted packet
`WP-4-6-7A-exec-group-declaration-closure-fail-closed-implementation-r1`
requires no
V1/Buck2 extraction. Reuse `ToolchainTypeRequirement`, `CanonicalLabel`,
starlark-rust simple values, `CompactString`, immutable `Arc<[T]>`, schema
`u32` indexes, the existing frozen-module lifetime and `Allocative`.

Represent one detached group by one Arc slice of toolchain requirements;
validate and discard the unadmitted empty constraint input. Retain rule groups
in one source-ordered Arc slice of compact name/value pairs. A named
`config.exec` descriptor carries one compact
name; only actual rule uses enter a schema-indexed sparse Arc slice. The
existing boolean continues to represent default exec. Do not add a map, a
string to every final attribute schema, an interner, cache, registry, raw
pointer, callable or new heap owner. No-group/no-named-transition rules retain
empty shared slices and their existing final representation.

The optional descriptor marker is consumed only by `rule()`. Every aspect,
subrule, symbolic-macro explicit/inherited, repository-rule and tag-class
projection must inspect it first and reject; reusing their existing boolean
projection without that check would erase retained identity and is forbidden.

The pre-recorder invocation guard prevents both slices from entering final
package/configured equality, actions or DICE. Existing source digests and
recursive manifest fingerprints remain the only invalidation owners;
overlapping requests share immutable frozen modules and no lock crosses a DICE
compute. Proof must report exact owner sizes/Allocative accounting, insertion
order, structural equality, constant-time Arc clone and zero second-map cost.
No benchmark is required for this cold declaration boundary.

Deletion requires a separately reviewed full configured execution-group
packet. It must own named transition identity, per-group resolution,
`ctx.exec_groups`, action routing and failure order before moving any carrier
into configured state. Independent retained-state review returns `ACCEPT`; any
second map, final-schema name, new key/cache or configured retention is
`REPLAN`; so is any non-rule projection that accepts or drops the marker.

`WP-4-6-7A-java-configuration-field-declaration-fail-closed-audit-r3` reuses
the adopted Stage 6 configuration-field representation; no V1/Buck2 code is
imported. Add exactly two private/`pub(super)` Java discriminants to the
existing flattened `#[repr(u8)] ConfigurationField`. The public field remains
one byte, and the existing `ConfigurationFieldIdentity` continues to own only
that field plus `CanonicalRepoName`; existing frozen rule-definition ownership
and immutable late-bound slices remain the sole declaration owners. The next
replay stop is outside this representation: an imported `.bzl` helper records
a transient filegroup before Label caller-provenance rejection, while atomic
package failure prevents publication. Its later initializer-bearing target is
not reached.

Do not add a public sibling-enum export, per-field string, map, interner,
registry, cache, extra Arc, evaluator borrow, DICE value or configured
placeholder. Clone/equality/hash/Allocative and source-fingerprint invalidation
remain structural and unchanged; ordinary no-field rules allocate nothing new.
Proof must pin the one-byte enum and unchanged identity/late-bound carrier
sizes. The configured error is scratch, not retained state. Any layout growth,
second owner or default-`None` carrier is `REPLAN`; deletion requires a complete
reviewed Java option producer and configured-resolution packet. Commit
`4d59d7451` terminally accepts this no-extraction representation.

`WP-7-104-m7a-proto-configuration-field-declarations-r1` also reuses that
representation without V1/Buck2 extraction. Append only three source-selected
`proto` discriminants to the flattened one-byte `ConfigurationField`; keep
`ConfigurationFieldIdentity` as field plus `CanonicalRepoName`, frozen rule
slices as the sole declaration carrier, and existing source-fingerprint
invalidation. The configured error is scratch and explicitly unsupported;
the native proto option registry remains a separate deferred owner. No new
map, interner, cache, string payload, Arc, DICE key, placeholder label or
ordinary-rule allocation is admitted. Focused proof pins field/identity
layout, structural equality/hash, mapping A/B/A, freeze/package retention
and fail-closed configured behavior. This no-extraction slice is accepted;
the next authentic stop is Kotlin provider-callable hashability, not a change
to retained configuration-field representation.

WP821 extends the same adopted no-extraction representation with one appended
`ProtoCompiler` discriminant. The one-byte enum, 32-byte field-plus-tools
repository identity, frozen late-bound slices and structural equality/hash
remain unchanged in shape; no Buck2/V1 code, string payload, map, interner,
cache or DICE key is added. Configured proto resolution remains explicitly
unsupported, and `proto_toolchain_for_j2objc` remains outside the admitted
declaration set. Focused Core, Loading and Analysis proofs cover layout,
source/mapping restoration and fail-before-dependency behavior; authentic
protobuf Loading advances to a separate missing-`genrule` stop. This cold
enum extension makes no memory or performance improvement claim.

WP829 appends `JavaLauncher` to the same one-byte Java and flattened field
enums for the embedded JDK's selected declaration. It preserves the 32-byte
field-plus-tools-repository identity and frozen private-label late-bound
carrier, with no new allocation, interner, DICE key or Buck2/V1 extraction.
Configured launcher resolution remains fail-closed; the authentic replay
advances to a distinct missing `java_plugins_flag_alias` Loading stop. The
independent retained-representation review accepts this no-extraction reuse.

`WP-7-105-m7a-exported-provider-constructor-dict-keys-r1` reuses the
existing `ProviderId` `Arc`/`Dupe` structural source-label/export-name
identity, `CompactString`, Starlark hashing and Allocative coverage for both
ordinary and initialized user-provider constructors across live/frozen
forms. It imports no V1/Buck2 code and adds no second identity, string,
collection, interner, cache, DICE key, lock or allocation. Unexported
constructors and the initialized raw constructor remain unhashable;
provider-instance structural hashing is unchanged. The authenticated
Kotlin-shaped import/dictionary lookup, same-ID/different-schema hash,
source/name distinction and protected instance barriers prove this bounded
reuse. Rust hash bytes and special Bzl load-key contexts stay Slug-native or
deferred as classified; the next authentic stop is a generated Kotlin
repository-rule attribute schema, outside this retained owner.

`WP-4-7A-build-imported-bzl-label-caller-provenance-audit-r1` also requires no
V1/Buck2 extraction. Reuse `CompactString`, `BzlModuleIdentity`, immutable
`Arc<[T]>`, constant-time Arc clone and the identity's existing `Allocative`
coverage. `PackageRecorder` gains one attempt-only
`Option<Arc<[(CompactString, BzlModuleIdentity)]>>`: `None`
for no loaded Bzl sources performs no allocation, while `Some` is nonempty and
shares the already loaded first-seen recursive manifest projection.

Do not add a map, interner, cache, global context, raw pointer, DICE owner or
second retained copy. The slice never enters package results or semantic
equality. Under that original packet it drops on success, failure, retry or
cancellation; the bounded WP1099 lifetime amendment below now applies. Existing
source/manifest fingerprints own invalidation. Proof must pin the None/nonempty
Some invariant, source order, attempt isolation and same-DICE loaded-source
A/B/A restoration; the external lexical mapping discriminator owns repository-
mapping correctness without a second mapping A/B/A test.
`PackageRecorder` remains attempt scratch rather than a new retained
Allocative owner. No benchmark is needed for this cold loading seam. Any
no-load allocation, post-attempt retention, source inference, new owner or
nonconstant clone returned `REPLAN` under that original contract.

`WP-7-311-m7a-package-attempt-provenance-sharing-r1` (WP1099) explicitly
amends only the slice lifetime: one private lazy slot shares the existing
optional full-provenance Arc table across glob retries in a single normal
package-driver invocation with immutable loaded-module input. Parse and direct
visibility checks still precede construction. Each recorder remains attempt
scratch; standalone attempts get a fresh slot. The finite table survives glob
awaits until the invocation ends, including Need, error and cancellation, and
never enters package/DICE results or a global pool. This retention has no
live-bank credit. Existing first-label order, full provenance and fail-closed
ambiguity lookup remain exact. String-to-CompactString already moves/reuses
storage; avoided work is repeated derivation/collection, not a second buffer
copy. Current40 exact controls prove genuine two-glob table reuse, new scoped
identity, precedence and table-only Weak release while modules/DICE remain live.
Compiled inline slot24B/Arc16B/provenance-row192B are not total heap bounds.
ONE unchanged-cap native prefix peaks at supervisor225.953125MiB and exact
phase226.92578125MiB under256, with source252 and the same WorkDeadline7:296;
frequency, savings, speed, full producer and whole-workload fit remain unproved.
No donor import, new interner/cache/key, AST retention or semantic admission.
The [WP1099 receipt](wp1099-package-attempt-provenance-sharing-2026-10-10.json)
records DESIGN/source/prelaunch/FINAL and current gates.

`WP-4-5-8-7A-native-genrule-imported-declaration-audit-r1` requires no V1 or
Buck2 extraction. Reuse `CanonicalLabel`, `CompactString`, immutable Arc
slices, `PackageTargetKind`, `PackageRecorder`, generated-file ownership,
`RuleCapability` and existing `Allocative` coverage.

Retain only one compact selected-shape declaration: optional Arc slices for
explicit `srcs`, `toolchains`, and normalized tags, a nonempty Arc output
slice, one compact command, and an optional compact generator
name/function/location triple. Prevalidate the rule and all outputs before
attempt-scratch insertion. It enters the existing `PackageEvaluation`
structural equality and package-load DICE value; source and recursive-manifest
observations remain the sole invalidation owners. Overlapping requests share
only those immutable facts, while recorders remain attempt-local and failed or
cancelled attempts publish no package. Constant-time Arc clones and the
existing package lifecycle need no benchmark for this cold boundary.

Add no native-attribute duplicate, map, interner, registry, cache, global
state, DICE key/input/edge, filesystem/process observation or configured/action
carrier. Query and configured consumers reject the new target kind before
projection or child/action work. Any second retained representation or new
incremental owner returns `REPLAN`. Independent utility and imported-packet
reviews accepted this representation.

WP822 extends the same single `GenruleDeclaration` with one-byte
`Option<bool>` staging for inherited or explicit `testonly`; package
finalization replaces every None with the effective package default before
the DICE-retained package is published. Existing `Arc` slices,
`CompactString`, canonical labels and `Allocative` remain; no donor import,
sidecar, new DICE key, cache or interner. The cold BUILD-global/recorder seam
does not merit a performance benchmark. Same-DICE explicit/default A/B/A and
protected Query/Analysis rejection prove the retained boundary; configured
genrule work remains separate.

WP830 appends a static Java plugins flag alias `NativeRuleClass` and a unit
`PackageTargetKind`, reusing the single existing Arc-backed native attribute
slice, `CompactString`, package recorder, structural equality and source-owned
DICE invalidation. The implicit empty `:java_plugins` list is a schema
default, not an allocated plugin carrier. No V1/Buck2 utility extraction,
interner, retained map, new DICE key, lock, cache, evaluator borrow or action
representation is introduced. Its cold declaration seam does not warrant a
new benchmark. Focused same-DICE source A/B/A, root/external Query and
configured Build failure tests prove the retained boundary; configured Java
behavior is deferred.

WP831 reuses the existing `BuiltinProviderKey` and
`ProviderIdentity::Builtin` path for the fixed `FeatureFlagInfo` singleton,
plus existing `CompactString`, immutable Arc provider-policy slices and
Allocative coverage. The key is retained through ordinary declaration
equality/invalidation, not in a second identity or provider-instance store.
No V1/Buck2 import, new map, cache, interner, DICE key, lock or ownership
carrier is added. The cold Loading field seam does not warrant a benchmark.
Same-DICE imported-policy A/B/A and configured membership/indexing rejection
prove the retained boundary; construction/value analysis remains deferred.

WP832 replaces WP831's declaration-only FeatureFlagInfo with a retained
pointer-sized `Arc<CompactString>` occurrence, `Dupe` and `Allocative`, and a
typed provider variant. Starlark instance equality/hash preserve occurrence
identity; DICE publication compares the immutable value structurally across
reevaluation. The singleton key, provider identity, collection and configured
child edge remain existing owners. Provider-first `config_setting` matching
reads the tracked child; native label-typed classification reads requested
flag/alias package inputs through DICE. No V1/Buck2 import, new interner,
retained map/cache, DICE key, lock, evaluator borrow or action representation
is introduced. This cold constructor/provider boundary does not warrant a
new benchmark. Focused direct Build, typed-forwarding and same-DICE source/
configuration A/B/A tests exercise the retained/publication boundary; nested
provider transport remains deferred.

WP833 adds seven pinned `@bazel_tools//tools/python` static byte slices to
the existing sorted built-in CATALOG, with no V1/Buck2 import, new retained
collection, interner, cache, DICE key, lock, evaluator borrow or action
representation. Existing source-key values retain exact SHA-256 and mode;
the Slug-native route manifest hash intentionally changes with the catalog
but remains structurally owned by the same immutable snapshot. `include_bytes!`
storage is process-lifetime, while source/package DICE values keep their
existing Arc/Dupe/Allocative ownership and equality. The cold source-catalog
ingress does not warrant a benchmark. Byte/mode, listing, route identity,
parent-package Loading and direct Query regressions cover the boundary;
broader embedded Python files remain deferred.

WP834 reuses retained root-anchor and selected-route Arc/Dupe/Allocative
owners and existing compact strings. The route Hash projections now include
borrowed declared module metadata already covered by structural Eq; no new
retained collection, interner, cache, DICE key, lock, digest or V1/Buck2
import is needed. Stage 4 makes only evaluator-scoped compact-string copies
and ordinary returned strings. This cold Loading projection does not warrant
a benchmark; focused A/B/A, caller-context and fail-closed tests cover it.

WP837 stores each generated symlink once in the existing ordered effect
plan, reusing CompactString destination, the Arc-backed Label path value,
one shared Arc byte slice, SmallSet destination de-duplication and Allocative.
Structural path/namespace/bytes identity and DICE observation remain with
the selected repository-rule owner; Core retains accepted immutable roots
through its existing materializer lifetime. No V1/Buck2 import, new
interner, map, cache, DICE key, lock, evaluator borrow or additional lease
is introduced. The cold generated-repository boundary does not warrant a
new benchmark. Builder order/identity tests, observed source A→B→A and route
mutation, real-link and retained-root lifecycle tests cover the boundary.

WP838 reuses the existing `NormalizedAbsolutePath` lexical constructor for
Unix repository-`which` PATH candidates and the selected owner's tracked raw
environment and Host-path observation keys. It changes no retained shape,
interner, hashing, compact collection, DICE key, lock, cache, async memory or
V1/Buck2 import. The cold normalization helper needs no performance gate;
same-candidate raw-PATH A→B→A and the offline Bazel/Slug fixture cover its
identity and observable behavior.

WP839 reuses the selected repository-rule owner, Arc/Dupe/Allocative request
and result values, compact strings, ordered effect plan and DICE observation
keys for a bounded execute transcript. Call index and structural request/
environment identity prevent duplicate-argv aliasing; Need and abort remain
transient. Core's staged root, descriptor table, pipe buffers and process
handle are command/async scratch, not retained DICE state. No new interner,
hash shortcut, global process cache, lock, V1/Buck2 import or hot-path
benchmark claim is made. The cold boundary is covered by 18 focused runner
tests, offline Bazel/Slug fixture evidence and authentic advancement through
two GCC `-v` calls; later tool lookups and full toolchain remain deferred.

WP840 enlarges only the selected invocation's existing `SmallMap` of
prepared normalized Host candidates from 64 to a source-bounded 832-entry
budget. This map is evaluation scratch, rebuilt/released with each selected
invocation rather than DICE-retained state; the raw PATH cell and individual
resolved-path observations still own semantic invalidation. No new retained
collection, interner, hash shortcut, cache, lock, V1/Buck2 import or memory
accounting shape is introduced. The larger replay clone/evaluator cost is
recorded as a residual, not a speedup claim. The 65th, 832nd and 833rd
boundaries, beyond-old-cap A→B→A and fresh two-row Bazel/Slug fixture
discriminate the change; authentic cquery reaches a later guarded prefix
stop. No hot-path benchmark claim is made from these unequal smoke runs.

WP841 retains three rendered template files in the existing Arc-backed
ordered effect plan, capped at 128 KiB aggregate per plan, while Core's
materialized prefix remains request scratch. The selected Homebrew-presence
gate uses the existing declared-environment observation and input equality;
no DICE key, interner, collection, hash identity, global cache, lock or
memory-accounting shape changes. Focused Core/Loading tests, same-DICE
absent→present→absent replay, fresh two-row Bazel/Slug evidence and authentic
progression to the separate `path.dirname` boundary discriminate the change.
The bound is a Slug-native limit, not a hot-path benchmark or exact Bazel
template-byte claim.

WP842 reuses the existing scratch `RepositoryStarlarkPath::Host` variant
for lexical parents of observed-present paths and corrects only its Host
text projection. Which/Host path observation and raw PATH cells remain
the DICE owners; `exists=true` on the parent follows from the observed
child, not a new stat or retained snapshot. Hash/equality, Arc/Dupe/
Allocative shape and retained collections are unchanged. The direct
path-provenance controls, protected Loading tests and independent fresh
Bazel/Slug dirname row discriminate the change. No memory or performance
gain is claimed; missing-path and other-origin dirname stay deferred.

WP843 retains one additional source-authored include-path file in the
existing Arc-backed ordered effect plan, with a 64-KiB seventh-file cap
and unchanged 128-KiB three-wrapper aggregate cap. Core's staged file is
private request scratch and inert under the finite GCC grammar. Structural
path/bytes/mode equality, selected environment and execute transcript
remain the DICE owners; no new key, collection, interner, hash shortcut,
global cache, lock or memory-accounting shape is introduced. The extra
bounded staging/retention cost is not a speedup claim. Focused Core tests,
an independent fresh Bazel/Slug row and authentic progression to generated
rules_cc `BUILD` loading discriminate the change; toolchain closure and
an exact call-14 argv transcript remain open.

WP844 reuses the existing native Filegroup target, attribute schema,
package visibility and configured filegroup owner for Bazel 9's
builtins-injected `.bzl` suite shim. The source-evaluated but ignored
`**kwargs` map is evaluator scratch; it is neither retained as a target
attribute nor followed as a dependency. Package-source DICE observation
already invalidates a changed call, while target equality correctly
preserves the same empty filegroup when only ignored arguments change.
No new key, retained variant/collection, interner, hash shortcut, global
cache, lock or memory-accounting shape is introduced. Two Loading tests,
four fresh Bazel/Slug rows and authentic progression to the missing
`@bazel_tools` whitelist package discriminate the change; no speedup,
legacy selection or C++ provider claim is made.

WP845 adds one pinned 241-byte non-executable source file to the existing
sorted built-in `@bazel_tools` catalog. Its path/bytes/mode participate in
the existing ordered manifest hash, yielding a changed Slug-native route
identity; source-file and directory-listing DICE keys derive directly from
the catalog. The local compile-data sidecar is excluded from runtime
identity. No new key, retained representation, interner, hash scheme,
Host observation, lock or memory-accounting shape is introduced. Focused
catalog tests, four fresh Bazel/Slug query rows and authentic progression
to a later nondefault-`licenses` Analysis guard discriminate the addition.
The guard does not name the triggering filegroup, and no configured C++
closure or memory/performance gain is claimed.

WP846 uses Loading's existing Default-versus-Explicit provenance and
retained native license StringList to admit only package-inherited
`["notice"]` in configured filegroup analysis. The resolved attribute
remains a phase-local borrow in the existing guard; source/provider/action
representations, configured keys, package equality, DICE ownership,
invalidation and restoration are unchanged. No new collection, interner,
hash scheme, lock, global cache or memory-accounting shape is introduced.
Root/external and same-DICE tests plus fresh Bazel/Slug configured queries
discriminate the admission; authentic cquery reaches the separate Apple
configuration-field stop. No speedup or broad license-checking claim is made.

WP847 uses the existing native option vector and `native_label` projection
for one configured Apple field; the default canonical cpp `host_xcodes`
Label is already retained and structurally included in configuration
equality. Target/exec projection and Loading-fallback distinction are
covered without adding a DICE key, retained representation, collection,
interner, hash scheme, Host observation, lock or memory-accounting form.
The full configuration library passes 93/93 and authentic cquery reaches
a separate Bzlmod built-in selected-extension route panic. Its caller
does not identify the demanded target or prove Xcode repository/provider
analysis; no speedup or broad Apple parity is claimed.

WP848 adds one DICE-retained selected-definition source variant holding only
the existing copyable `BuiltinBazelToolsRouteIdentity`. The selected graph
owns the route identity; the existing Arc-backed request retains the full
definition-host mapping and participates in structural equality. The Root
route reuses its built-in source/capability; no new key, collection, interner,
hash shortcut, global cache, lock, Host observation, V1/Buck2 import or
memory-accounting form is introduced. Synthetic A/B/A mapping equality,
actual built-in MODULE demand/warm DICE and pinned-source Loading tests
discriminate the admission. Authentic cquery reaches a later
`apple_support` fragment error; no performance gain, generated-repository
effect or Apple-provider claim is made.

WP849 adds an evaluator-local Apple fragment projection holding one cheap
clone of the existing Arc-backed structural `SlugConfiguration`; it adds no
second option store or DICE-retained representation. The configured rule key
already includes every native Apple option, while constructor validation
rejects non-null dotted/text values that cannot be represented exactly on
this default path. The Loading facade reuses the existing root-rule
declaration/active-call token; subrules remain deferred. No new DICE key,
collection, interner, hash shortcut, global cache, Host observation, lock,
V1/Buck2 import or memory-accounting form is introduced. Target/exec,
negative and whole-config A/B/A tests plus authentic progression to the
separate `apple_common.dotted_version` stop discriminate this ingress;
no speedup, Xcode provider or generated-repository claim is made.

WP850 adds one small evaluator-local, immutable `Allocative` value for the
five pinned Apple SDK defaults. It stores static original spelling plus
two numeric components, with no general parser or duplicate native
configuration-option state. The value may freeze into an existing loaded
module; source invalidation remains with that module's certificate.
No DICE key, cache, interner, Host observation, lock, V1/Buck2 import or
new memory-accounting shape is added. Four focused Loading tests and the
authentic progression to the separate `XcodeVersionConfig` provider-call
stop discriminate this slice; no speedup or provider claim is made.

WP851 retains the authenticated empty-Xcode result as one compact,
immutable `Allocative` provider variant in the existing provider collection;
the evaluator-local five-method facade is rebuilt on dependent lookup. The
14-keyword gate carries all admitted semantic input, while the configured
rule key and loaded-source certificates already own option/source
invalidation. A generic occurrence cannot impersonate this typed builtin.
No evaluator closure, second provider store, new DICE key, interner, hash
shortcut, cache, Host observation, lock, V1/Buck2 import or new memory-
accounting form is added. Focused identity, frozen-facade, configured
producer/consumer and source A/B/A tests plus authentic progression to the
separate `rules_cc` Apple `single_arch_platform` stop discriminate this
slice; no speedup or broad Xcode/configured-C++ claim is made.

WP852 reuses the existing Arc-backed structural Apple configuration
projection. The new selector reads three option values only on attribute
access and allocates a zero-state, evaluator-local `Allocative` MACOS
`apple_platform` value. Its fixed Starlark hash and same-type equality do
not enter graph identity; the full configured rule key still owns option
equality and invalidation. There is no second option store, new retained
representation, DICE key, global interner/cache, Host read, lock or
Buck2/V1 import. Focused selector/type/hash/fragment-lifetime tests and an
isolated authentic generated rules_cc query discriminate this default
projection. No performance claim, nondefault Apple selection or configured
C++ closure is inferred.

WP853 adds one structural eligibility Boolean to the existing Allocative
configured-condition DICE key, preserving requested-label identity and observed
package/constraint/target-platform dependencies. Selector kind and normalized
config_setting flags are attempt-local scratch using existing Arc/SmallMap/
SmallSet patterns. Direct constraint matching reuses the existing effective
platform/default comparison; no second platform store, new key family, cache,
interner, Host read, lock or donor import is added. Fourteen focused tests and
unchanged authentic progression to missing `bazel_tools//tools/def_parser`
discriminate eligibility, defaults, peer semantics, Need/cycles and restoration.
No performance claim or full Rust-toolchain/C++ closure is inferred.

WP854 reuses the same ConfiguredConditionKey eligibility Boolean for native
alias and native filegroup: requested label/configuration and observed
constraint/target-platform/package dependencies completely own shared truth.
Only the private constructor name and filegroup caller gate change. The two
pinned def_parser files join the immutable service-owned catalog; directory
listing and framed manifest identity remain with existing DICE owners.
Selector declarations stay attempt-local Arc/SmallMap/SmallSet scratch.
No new retained representation, collection, cache, interner, Host observation,
lock or donor utility is added. Twenty-nine focused tests and unchanged
bootstrap progression to cpp.grte_top discriminate this slice. No performance,
Windows execution or full toolchain/C++ claim is made.

## Default link-action phase facade reuse (WP858, 2026-09-30)

Reuse the existing Arc-backed/Allocative AnalysisActions sink/token/scope through
one private evaluator-phase wrapper. Constant-time cloning shares those owners;
ordinary methods use the existing binding table and publication rejects wrapped
handles. No retained heap borrow, graph key, cache, collection, interner or donor
import; static method metadata is input-independent. Seventeen focused checks
and independent reviews protect nesting, scope, lifecycle, shared declarations
and source/configuration restoration. No performance or memory-reduction claim.
