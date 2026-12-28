# Stage 9 · Extraction and reuse

Use this lookup when changing a representation or borrowing infrastructure.
The [current packet](current-packet.md#next-check) sets scope. No new donor
import is selected. Use the [experiment guide](zabel-adoption-roadmap.md#current-donor-leads)
for measured gaps and the [historical ledger](#find-an-earlier-decision)
for the rationale behind an existing choice.

## Extraction rule

1. Identify the missing behavior, its V2 producer and the smallest failing
   fixture. Check the table below and search the existing implementation.
   For compatibility use pinned Bazel source or a discriminating Stage 1
   fixture. For DICE behavior use the [local contract](../../../../docs/developers/dice.md)
   and affected dependency, invalidation and cancellation tests.
2. Prefer an existing V2 owner or utility. For external code or tests, pin
   the source **before** importing. Choose copy, port, rewrite from behavior,
   reference only or reject. Check license, transitive origins, notices and
   modifications. Explain why adaptation and validation cost less than
   extending V2 directly. An old proposal or passing donor test grants no
   compatibility claim.
3. Reproduce the observable result through the actual producer and consumer.
   Check collision equality, deterministic order, invalidation and restoration,
   cancellation and last release as applicable. For retained data follow the
   [layout screen](zabel-adoption-roadmap.md#select-a-layout-from-live-data).
   Compare exact outputs before measuring speed or memory.
4. Under [new decisions](#new-decisions) record only a new import, rejection
   worth preserving or changed disposition. Link the owner plan and evidence.
   Record the reachable V2 commit after landing, including partial ports.
   Run `sh scripts/v2_archive_status.sh` and `git diff --check`. Preserve
   archive refs. Report a missing or mismatched pin before relying on it.

## Reuse by owner

| Need | Start here in V2 | Boundary to preserve |
|---|---|---|
| Shared semantic state, Stages 2–6 | Vendored `dice/dice`, request overlays and the producer's tracked inputs and projections | Keep discovery, reuse and invalidation in DICE. Validate current Source observations before publication. No parallel graph, fallback scan or process-global semantic cache. |
| Strings, keys and collections, all stages | `CompactString`, scoped interners, immutable `Arc` slices, `SmallMap`/`SmallSet` for ordered data, `FxHashMap`/`FxHashSet` for internal scratch | Measure clone and spare capacity. Use `Dupe` only for cheap handles. Keep `Allocative` coverage. A cached `Hashed` value routes lookup. Full typed equality decides collisions. |
| Paths, repository views and archive bodies, Stages 4/5 | Core `runtime/repository_physical_root`, `repository_io.rs`, Source leases, immutable routes, existing `ThinArc` snapshots | Rooted IO, exact observation and original ownership survive deduplication. Charge temporary overlap, retained backing and history separately. Keep lease authority out of sealed values. |
| Starlark loading and publication, Stages 4/6 | `starlark-rust`, Loading `function_owner`, Analysis `analysis_value/published.rs`, Build API `published_value/{regions,edge_backing,file_depset_witness}.rs` | Borrow evaluation scratch only during the operation. Preserve frozen owners, alias identity, occurrences, graph order, resource refusals and rollback. Avoid recursive copies and new global interners. |
| Configuration, tools, Args and actions, Stage 6 | Configuration's structural values, Analysis registration projections and retained action owners, Build API `actions/spec.rs` | Preserve declaration and error order, platform, exec group, toolchain and mapped inputs. Keep semantic identity, display, Bazel fingerprints and REAPI bytes distinct. |
| Query and presentation, Stage 8 | `app/slug_query_v2/src/{generic,parser,graph,output}`, Core command terminals | Reuse generic parser spans, traversal and ordered sets. Bazel owns pattern, function, diagnostic and output behavior. Keep result sets request-local. Exclude Buck cells, BXL, Buck patterns and Java-regex emulation. |
| Execution and cache, Stages 7/11 | `slug_reapi_v2` and `slug_reapi_cache_v2`, the configured action and its input owners | Verify canonical protobuf, Merkle, CAS and AC behavior. No copied-output hit, direct-local build action, V1 executor, Buck output layout or backend-specific semantic path. |

## Immutable source baselines

A sibling directory or branch may move. Resolve the exact revision and path.
Use `slug-v1-archive:path` for archived V1 files. An unqualified local path
means the V2 checkout.

| Source | Pin and permitted use |
|---|---|
| Bazel | `9.2.0` at `8220c6198837d5c13d53fea211cf3282aa12408a`. Current parity oracle. |
| Buck2 | `088c75c7e36805df99c3de29062baa95db700b8b`. DICE, query and Rust utility references. Review each new leaf separately. |
| Slug V1 | `e218054d4c796655939b968d90208b185decb352`. Both archive refs and the [archive record](../../../../V1_ARCHIVE.md) must agree. Test themes and explicitly reviewed ports only. |
| Mixed-root Slug | Historical `codex/slugv2` inventory at lines 1119–1122 below. Pin each actual source commit. Existing scaffold alone proves no V2 behavior. |
| Zabel and Blaze | [Pinned files, revisions and license limits](zabel-adoption-roadmap.md#current-donor-leads). Concept and test ideas only. The local Zabel drop has no verified Git revision or top-level license. |
| REAPI backends | NativeLink 1.7.1 for managed local checks. actiond `ca39423bbd78916457f3225dcab826283c18f412` and `8a42c3d481df3a1bf1b80e95a9bb991a207fc035` are reference revisions. Verify the actual VM and worker separately. [Smoke procedure](../../../../tools/v2_oracle/README.md#local-reapi-smoke). |

## Find an earlier decision

The full ledger, including original source paths, downstream commit IDs,
rejected experiments and validation receipts, is pinned at
`4797eb00cf098471f2690825b6cf4707ee71b863`. From the repository root,
search by symbol, fixture, path or packet number, then print the relevant
range. An old “next” or “proposed” entry is historical.

```sh
ledger=4797eb00cf098471f2690825b6cf4707ee71b863:thoughts/shared/plans/slug-v2-subplans/09-v1-extraction-ledger.md
git show "$ledger" | grep -inE 'RootIo|ThinArc|registration frontier' | cut -c1-160
git show "$ledger" | sed -n '311,361p'
git show slug-v1-archive:app/slug_bzlmod/src/parser.rs | head -60
```

| Topic | Lines in that revision |
|---|---|
| Rooted routes, archive hashing and XZ, history, physical storage | 13–310, 804–870 |
| Source unions, registrations, path demands, leases and transport | 311–556 |
| Owner accounting, mapping tables, Args, environment, original values and callables | 557–803 |
| Donor rules, older status table and exact source paths by stage | 871–1184. In particular 963–1004 for Source/daemon, 1005–1054 for Starlark/strings/query, 1055–1091 for identity/actions, 1092–1122 for donor dispositions |
| MODULE, MVS, registries, overrides, yanks, extension inputs and lockfiles | 1185–1447 |
| DICE, Starlark, package listing and Host glob traversal | 1473–1696 |
| Provider and depset DAGs, Args, Spawn, symlinks, configured analysis | 1697–1978 |
| Merkle, NativeLink, shell argv and ruleset fixtures | 1979–2028 |
| Query parser, sets, paths, siblings, load provenance, metadata and formatters | 2029–2665 |
| Tests, visibility and TestRunner ownership | 2666–2975 |
| Toolchains, fragments, runfiles, mapping and execution dependencies | 2976–3281 |
| Globs, tags, extensions, labels, rule attributes and execution groups | 3282–3736 |
| Java, proto, provider keys, package provenance, genrule, Apple and link actions | 3737–4149 |

## New decisions

Use one compact row per changed disposition. Include the V2 owner and gap,
source revision and paths, mode and reason, license and notices for copies,
oracle or invariant, validation result, remaining limits and landing commit.
Link longer evidence from the owning plan. Ordinary use of an unchanged
utility needs no new entry.
