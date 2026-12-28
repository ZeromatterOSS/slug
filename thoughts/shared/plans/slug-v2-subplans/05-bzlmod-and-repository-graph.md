# Stage 5: Bzlmod and Repository Graph

## Current state

M1's shared source/session graph is accepted. Stage 5 supplies the repository
capabilities needed by the bootstrap path; complete authentic configured
analysis and extension-process execution remain unproved. The
[canonical plan](../2026-06-26-slug-v2-clean-restart.md) and
[current packet](current-packet.md) own priorities and scheduling.

[AGENTS.md](../../../../AGENTS.md) owns the unconditional ban on ruleset-specific
semantic adapters. Historical archive tuples, GCC command grammars/generated
prefixes, named-extension ingress and selected process roles are
**replacement-required**, including formerly accepted implementations. Their
source and lifecycle evidence may be reused; caller-specific behavior cannot
count as compatibility. Source integrity authenticates bytes and dependencies;
it never authorizes a substitute implementation of those bytes.

## Goal and ownership

Evaluate actual module files, extensions and repository rules through shared
Starlark/Bazel APIs. User-defined rules and upstream rules use the same path.
Each owner produces a small explicit result consumed by the next owner:

| Owner | Produces |
|-------|----------|
| Module evaluation and resolution | Ordered declarations, resolved graph and canonical mappings. |
| Evaluated `.bzl` and extension keys | Real callable results, usages, facts and generated repository specs. |
| Repository invocation keys | Ordered typed effects and exact recorded inputs. |
| Source observation/capture | Authenticated content and current source certificates. |
| Materializer | Immutable roots/manifests, provisional ownership and atomic publication. |
| Lockfile keys | Deterministic replay inputs and mode-dependent updates. |
| Stage 7 cache/CAS clients | Optional physical acceleration, never repository truth. |

Keep parsing, evaluation, source selection and direct-load resolution under the
natural evaluated-module owner. Use narrow projections before adding another
key family. Evaluator heaps, bytecode, native handles and replay scratch have
explicit lifetimes; they do not become independent semantic authorities.
Follow [Stage 2](02-rust-skeleton-and-runtime-substrate.md) and
[the DICE reference](../../../../docs/developers/dice.md) for request acceptance,
shared graph ownership and locking.

## MODULE, resolution and mappings

Evaluate root, registry and nonregistry `MODULE.bazel` with starlark-rust.
A directive recorder or key-shaped record is scaffolding, not an evaluator or
DICE computation. Preserve Bazel validation, dev-dependency handling, include
restrictions and semantic declaration order for dependencies, overrides,
extensions/imports, repository injection and toolchain/platform registration.

Discovery, MVS, registry metadata/hashes, yanked versions, `source.json` and
module keys have explicit tracked dependencies. Support for registry transports,
archive/Git/local overrides and single/multiple-version overrides is classified
by implemented API capability. Cache directory names cannot select semantics.

Root, module and generated repository mappings use unambiguous canonical labels
from [Stage 3](03-bazel-identity-and-layout.md), including multiple-version
naming and root-only override scope. Resolved registration lists preserve order.
Borrow declared module name/version from the actual evaluated definition;
lookup-key version and declaration need not match. Do not synthesize declarations
for routes that have no admitted metadata producer.

## Module extensions and repository APIs

Aggregate usages by extension identity, including isolated usages, tags, module
order and repo mappings. Evaluate the actual implementation and use explicit
per-invocation state for declarations. Track the transitive defining `.bzl`
closure, usages, facts/factsVersions and recorded inputs. A usage change should
invalidate its owning extension through dependencies, not a global registry.

Aggregate extension keys expose an explicit Slug-native `RootUsages` scope.
It selects usages by their declaring graph owner, retains the complete selected
graph and mappings as predecessor, and carries scope through every aggregate
key, result and observed child. Selection, validation and output use the same
ordered iterator. Default `AllSelected` remains unchanged, including refusal of
unsupported nonroot usages; this scope does not establish all-module parity.
Selected per-owner demand and evaluation remain independent of that aggregate.

`module_ctx` and `repository_ctx` retain their distinct Bazel contracts. Reads,
Label paths, watches, downloads, environment and processes use typed DICE
producers or async bridges; no hidden semantic discovery occurs in a synchronous
callback. Generated Label paths require the completed source-owned certificate,
canonical route and actual immutable materialization. Same-owner/reciprocal/
longer cycles fail without partial effects or events.

Declared OS/architecture dependence controls participation of independently
observed Host factors. Dynamic `getenv` records actual names, raw values and
absence through per-name cells verified against immutable request inputs;
error terminals retain relevant reads too. Redact values in diagnostics.
Keep `getenv`, `os.environ`, explicit process overrides and inherited process
environment distinct according to their APIs. Do not reject particular variable
names to accommodate one ruleset or silently clear environment inputs.

Repository invocation identity includes canonical attrs, defining source
closure, mappings, environment policy, watched file/directory/tree inputs,
downloads and process effects. Ordered effects reflect the real invocation:
`file`, `template`, `symlink`, download/extract and execution cannot be replaced
by expected output tables. Validate each API's arguments, return value,
overwrite/order rules, confinement and failure behavior against Bazel. Shared
host/platform/resource limits are explicit Slug-native capability boundaries;
unsupported cases fail by capability, never caller name/version/hash/location.

General verified archive effects are admitted at `8c37181e1`
([receipt](./wp1212-general-repository-archive-acceptance-2026-10-13.json)).
Loading suspends real repository-rule Starlark at each download/extract call;
Core captures SHA256-verified bytes and extracts into one private invocation root
before recording success. Historical call records never authorize a mutable
prefix tree. Typed terminal realization carries the exact transcript/plan and
live session binding into the existing immutable materializer, without refetch.
Final actual manifests follow all ordered overwrites and capture bytes/type/mode.
Resource limits are general Slug-native bounds, with scoped decoder reservations
separate from I/O buffers. Other formats/options, archive-produced path
observations, symlink mixtures and cross-command archive acceleration remain
explicitly deferred. General repo_metadata and legacy dictionary return values
retain structural suggested attributes/reproducibility; metadata caching and
resolved-event consumers remain deferred. Preserve evaluated URLs/hashes/versions;
no tool override, URL rewrite or caller profile advances compatibility.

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

## Lockfile lifecycle

Implement mode behavior through tracked visible/hidden lockfile producers:
`off` avoids read/write, `update` writes changed data, `refresh` refreshes mutable
registry state, and `error` rejects missing/stale/unsupported entries. Writes
are deterministic and atomic. Replay includes module files, usages, mappings,
attrs, relevant environment/Host factors, watched inputs, registry hashes,
yanked choices, extension facts and serialization policy.

Bazel 9.2 `BazelLockFileValue` is the schema authority; accepted visible evidence
uses `lockFileVersion` 28. Older version-26 fixtures remain historical. A stale
`.bzl`, mapping, usage or recorded input must reject replay rather than silently
reevaluate hidden state. `repo_metadata` requires its actual API/cache semantics;
discarding one rule's fallback dictionary is not an implementation.

## Repository semantic owner, materializer, and remote reuse contract

Repository keys own identity, reproducibility and immutable views. Materializers
own realization, manifests, durable roots, physical projections and recovery.
A path, cache hit, marker, directory or backend availability is not identity.
Every admitted input participates structurally in equality/invalidation;
unmodeled inputs fail closed.

Capture outside the materializer state lock, revalidate the active session and
retain provisional associated roots. Final observation/acceptance is the sole
publication route. Failed publication preserves the prior generation; stale
sessions and discarded commands release provisional ownership. Never use a
remove-then-rename gap or a lock spanning DICE work.

Unchanged requests/digests may reuse a verified still-valid immutable root after
its original input changes/disappears. New URLs/specs/integrity produce a distinct
request. Transport/materialization failure is generation-scoped and a new
generation retries; published immutable roots are never repaired in place.
Source observations and final certificates validate reuse, not path existence.

Archive path/type/mode/size and link containment remain shared extraction
capabilities. Preserve exact payload/mode/link bytes in manifests. Existing
relative leaf-file link support requires a contained extracted ordinary-file
target; unsafe paths, collisions and unsupported link shapes fail before
publication. Broader shapes require general extraction semantics, not an
exception for an archive. Ordered repository effects must follow the real API;
historical duplicate/mixture prohibitions are not blanket semantic authority.

Builtin `@bazel_tools` content is pinned verbatim upstream content. Catalog
listings, byte digests and executable modes derive from that content; compile-data
sidecars are excluded from runtime files. Installed `BUILD.tools` -> `BUILD`
projection follows the upstream layout. Admitting source bytes does not admit
configured Java/Python/C++/Apple semantics or a special extension route.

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

### Deferred sparse remote repository-output cache

Remote repository caching follows acceptance of generated execution, exact
recorded inputs, manifests and atomic publication. Authenticate the invocation,
revalidate current observations, and bound metadata/tree traversal. Fetch control
files only when demanded; ordinary bytes may remain in CAS until physical demand.
Missing CAS, malformed records, stale observations and transport failure are
explicit misses/rejections without semantic corruption. Prove retry, cancellation,
eviction, dependent materialization and shutdown release.

Use REAPI/CAS as a physical accelerator. Exact Bazel interoperability requires
its pinned initial identity, ordered input hashing, Action/ActionResult, marker
and Tree validation; otherwise the namespace/protocol is explicitly Slug-native.
This deferred cache is not a bootstrap prerequisite by itself.

## Accepted local-file capture contract

Verified Linux local-file capture was accepted at `f68091b8b`. Its transport,
source integrity and lifetime invariants remain reusable across repository APIs.
The current finite grammar is Slug-native; unsupported URL cases must be reported
as such rather than described as exact Bazel behavior.

- Accept case-insensitive authority-free `file:///` with nonempty absolute
  Unicode path, at most 16,384 URL bytes and 4,095 decoded path bytes.
- Reject authority/credentials/port, raw query/fragment, whitespace/control/
  backslash, malformed escapes, decoded controls/backslash/non-UTF8, encoded
  separators, leading/trailing empty segments, dot/dot-dot and drive prefixes.
  Interior repeated slashes and encoded ordinary filename bytes are admitted.
- Validate raw segments before URL normalization and decode exactly once. Do
  not canonicalize paths or infer a cache source. HTTP-to-file redirects, file
  queries and other operating systems remain outside this capture slice.
- Pin with `O_PATH|O_CLOEXEC`, require a regular file, reopen only the held
  `/proc/self/fd/N` with `CLOEXEC|NONBLOCK`, and verify regular type/dev/inode.
  Never reopen the mutable original pathname. Symlinks may resolve to regular
  files; devices/FIFOs/sockets/directories fail before data-open. Missing procfs
  fails closed without a pathname fallback.
- Stream at most 64 KiB per step to temporary storage, checking length, overflow,
  EOF, actual SHA/SRI and cancellation. Existing role caps are archive 128 MiB,
  MODULE 1 MiB, patch 8 MiB and overlay 64 MiB. No body-sized buffer or mmap.
- On failure, try only the next explicitly supplied URL; first verified success
  wins. File-only attempts perform no TLS/DNS/network setup. HTTPS configuration
  is lazy and scoped to that ordered capture call.
- Cancellation/error drops all descriptors and temporary captures. Concurrent
  content mutation is acceptable only when the captured stream matches integrity.
  Metadata is not a digest; `NONBLOCK` does not bound regular-file syscall
  latency. Responsive local storage is the admitted operational assumption.

Plan and transport share the file validator; existing HTTPS validation remains
separate. Keep real native race/cancel, all-role bounds, mirror/no-TLS,
immutable A/B/A, stale-session and generation-retry tests. Fake materialization
results do not prove native capture.

## Source-image and native access contracts

Implemented source preparation is a prerequisite, not process execution.
Normal Workspace keys produce namespace/anchor/subtree/policy-bound image
certificates from scoped Needs. Core authorizes actual workspace or exact current
immutable request/result/root/session before I/O. Validate a whole mixed batch
before opening source anchors. Paths, completed facts, caller blobs and generic
capabilities cannot grant additional native access.

Preserve genuine CanonicalLabel and mapping/route lineage through lexical path
operations. A rendered string is not source authority. Label parent fixes the
source image boundary; lexical display may leave it, while consumption refuses
escape. Independent generated owners require genuine materialization, and every
reached Label/image/ELF frontier must remain current.

Precreate private staging before observing ancestor facts. Drop transactions and
drain workers before streamed capture/final reobservation; restore complete prior
raw `Some`/`None` policy and revoke transient cells in the same updater before
export. Capture uses retained nofollow descriptors and verifies named-root and
source identity around transfer. Failed/cancelled capture releases provisional
storage or retains its charge if removal is unproved.

Source images stream 64 KiB blocks. Existing bounded services retain descriptor
credit (64 MiB), process payload credit (256 MiB) and logical live-image credit
(2 GiB) until actual allocation/lease last Drop, including old DICE history.
Semantic occurrence limits count repeated declarations before physical sharing.
Equal images may share only after full source/provenance/content/mode equality;
credit/lease identity never replaces semantic equality. These service budgets
exclude baseline engine/evaluator storage and do not establish total RSS.

Observed ELF metadata derives from the normal image digest and exact member.
A separate allowance authorizes metadata I/O. The finite parser supports
ELF64 little-endian x86_64 ET_EXEC/ET_DYN, SystemV/Linux OSABI and checked
program/dynamic headers. Reject ambiguous mappings. Preserve bounded proof bytes
for every parser read and compare their normalized overlap-consistent union
while hashing the same opened complete file. Authenticate successful and
unsupported/malformed facts alike; race, foreign authority, I/O/cancel or physical
exhaustion produces no reusable fact. ELF literals are facts, not a loader closure.

Explicit runtime-source policy owns source scopes, guest spelling, alias and
platform decisions; it contains no precomputed manifests, bytes or native FDs.
Normal producers resolve current sources and certify namespace facts. Missing
policy grants no implicit `/usr`, PATH, HOME or root access; explicit empty policy
authorizes zero extra roots. Issued regular-file Label leaves may be captured
without unrelated siblings; sparse ancestors own explicit metadata while unknown
siblings/listings remain unowned. Native views poison on stale/unowned/unsupported
access even when a child swallows it; certified errno remains an observed fact.

## Extension-process lifecycle and remaining gaps

Implement shared `execute`, scratch/path/read/watch APIs from real context calls.
Source order, contiguous call index, prior scratch operations/tree, argv, cwd,
relevant inherited environment and set/remove overrides bind a process request.
Repository and module invocation identities remain distinct. Do not impersonate
a repository ordinal or recognize a generator/GCC command as its implementation.
A process boundary may suspend with Need, drop the evaluator and replay against
an authorized immutable result; it may never supply a synthetic success.

Scratch writes overwrite according to the API. Restart reconstructs the ordered
state; only a terminal invocation publishes repositories/events. An ordinary
nonzero process result retains actual code/stdout/stderr and complete post-tree.
Capture dynamic files, empty directories, modes and deletions after all children
and writers drain, using descriptor-relative nofollow access. Missing/error reads
are facts of that tree. Cancellation/capture/oversize/operational failures produce
no reusable result. Requested Bazel timeout behavior and an operational safety
stop are distinct; a safety stop cannot fabricate a timeout result.

Complete execution still requires certified tool/runtime/source inputs, namespace
facets and a usable native backend. Run the actual sealed loader; do not emulate
one ruleset's compiler or generator algorithm. Own loader/assets/aliases/ancestors,
environment-selected child files, platform/auxv/hardware and exposed metadata
facets, or refuse an unsupported capability. Preserve actual access policy;
staging metadata/ENOENT, silent environment clearing and empty HOME substitutes
are not source observations. Authorized retry may add only policy-allowed facts.

The Linux backend design requires finite syscall/FD/ABI coverage, descendant and
all-writer mediation through kernel argument consumption, immutable executable
images and a quota-backed retained scratch root. Seccomp inspect+CONTINUE alone
cannot authorize mutable paths. Existing host probes found tracing denied and
incomplete identity-map/quota proof; namespace availability is not execution proof.
A lease stays owned through child drain, capture, teardown and reap. Failed cleanup
quarantines ownership instead of releasing quota early or promising a forced reap.

Historical proposed two 128-MiB scratch volumes, inode/entry/path/stream limits
and preparation/runtime/cleanup budgets are resource-design evidence, not current
process acceptance. Select general keyed limits and prove their lifecycle before
activation; changing a limit cannot hide an unimplemented API or unknown access.
No first-method-only acceptance proves the cohesive consumer: source-consuming
query and locked generation, including genuine nonzero/error/output behavior,
remain an authentic extension workload gate. Repin/network/workspace-write
semantics require their own API coverage, not source-specific branches.

## Validation and acceptance

For each shared capability, compare a portable user-defined repository/extension
with the authentic upstream consumer through the same implementation. Vary names,
source placement, valid inputs and effect order without production tables.
Require equivalent behavior and dependency-based invalidation; renamed labels
need not have identical semantic identity.

Preserve module resolution/directive/mapping/registry/lockfile evidence and
same-daemon create/edit/delete/recreate, usage/mapping/environment changes,
yanked policy and A/B/A. Test ordered effects, failed atomic publication, source
integrity, cancellation, restore and exact retained lifetimes. Process acceptance
also needs genuine source consumption, complete post-tree capture, unknown-access
refusal, hard quota and writer cleanup. Report API limits separately from exact
public behavior and Slug-native identities/resources.

Use pinned Bazel 9.2 source/tests: `ModuleFileFunction`, `ModuleFileGlobals`,
resolution/registry/RepoSpec/mapping functions, lockfile functions/value,
`SingleExtensionEvalFunction`, `StarlarkBaseExternalContext` and
`StarlarkRepositoryContext`. Extension process behavior requires execution/lifecycle
evidence beyond lexical path tests. [Stage 1](01-compliance-oracle-harness.md)
owns oracle structure; [Stage 9](09-v1-extraction-ledger.md) owns any V1 extraction.
[Stage 10](10-bazel-build-and-bootstrap.md) and
[configured-cli-fixture.md](configured-cli-fixture.md) own bootstrap closure.

## Historical evidence

The full pre-compaction owner is preserved at
`ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea`, at this same path. Historical
acceptances record their measured scope, not adapter-policy exemptions or current
scheduling. Earlier checkpoint chronology remains indexed in
[plan-history.md](../plan-history.md); do not append to those companion archives.

| Topic | Pinned record |
|-------|---------------|
| Generated Label boundary; extension process design and source prerequisites | [Lines 3–263][history-process] |
| Label/prefix/tool/runtime/namespace/data source ownership | [Lines 264–589][history-sources] |
| Resolution/mappings/lockfile/materializer and remote-cache contracts | [Lines 590–931][history-core] |
| Verified local-file capture | [Lines 932–1037][history-file] |
| Archive/environment/GCC/builtin history; replacement-required profiles | [Lines 1038–1275][history-profiles] |

[history-process]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/05-bzlmod-and-repository-graph.md#L3-L263
[history-sources]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/05-bzlmod-and-repository-graph.md#L264-L589
[history-core]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/05-bzlmod-and-repository-graph.md#L590-L931
[history-file]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/05-bzlmod-and-repository-graph.md#L932-L1037
[history-profiles]: https://github.com/ZeromatterOSS/slug/blob/ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea/thoughts/shared/plans/slug-v2-subplans/05-bzlmod-and-repository-graph.md#L1038-L1275
