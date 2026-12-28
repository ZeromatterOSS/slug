# Stage 8 · Ruleset and command conformance

Use [Live Status](../2026-06-26-slug-v2-clean-restart.md#live-status) for
priority and the [current packet](current-packet.md#next-check) for scope.
M7A covers only the [ordinary bootstrap closure](bootstrap-readiness.md#readiness-matrix).
A protected diagnostic can localize a failure. It cannot qualify a command.

## Qualify one change

1. Choose one command, one requested target and one observable difference.
   Record the revision, features, platform, backend, flags, rules, lock and
   input bytes. Find the existing fixture under
   [tests/v2_oracle/fixtures](../../../../tests/v2_oracle/fixtures/). Check
   its version, provenance, comparison fields and generated expected result.
2. Reproduce with pinned Bazel. Check success and the nearest refusal,
   including exit, diagnostics, ordering and duplicate handling. Use the
   [Stage 1 harness](01-compliance-oracle-harness.md) for missing evidence.
   Compare the same admitted slice through Slug. Keep differing or omitted
   fields visible. Distinguish a missing observation from a wrong result
   and from a resource refusal.
3. Follow the first difference back to its producer using the table below.
   Change a formatter only for a presentation error. Preserve upstream
   Needs, errors and event order. Recheck a warm no-op, a relevant edit,
   restoration and, where applicable, an overlapping or cancelled request.
   Each accepted final revision must agree with fresh evaluation.
4. Record the field, classification, evidence and remaining gap at the
   owner. Run the [focused checks](../../../../.codex/skills/slug-agent-orchestration/references/validation.md)
   and selected downstream wrapper. A placeholder, adapter selected by
   ruleset, or synthetic graph cannot pass an ordinary-command gate.

### Replay a control

From the repository root, select **one** matching row. Set `BAZEL_9_BIN` to
the verified 9.2.0 binary. For a Slug replay set `SLUG_V2_BIN` to the fresh
default CLI. Use a supervised scratch slot and preserve checked-in results.

```sh
case_name=query-loading-thin-vertical
python3 -B -m tools.v2_oracle run --fixture "$case_name" --tool bazel --bazel "${BAZEL_9_BIN:?}" &&
python3 -B -m tools.v2_oracle run --fixture "$case_name" --tool slug --slug "${SLUG_V2_BIN:?}"
```

| Reference fixture | What the result can establish |
|---|---|
| `query-loading-thin-vertical` | Loading graph, aliases, literal and recursive selection, sets, missing inputs and package output. Inspect the manifest for its message-shape rules. |
| `cquery-delegation-topology` | Bazel topology with opaque graph-local configuration IDs. Some rows use implicit edges or a top-level `rdeps` graph outside the public Slug parser. Replay those on Bazel only. Check the admitted slice with Core `cquery_configuration_c0_c1_c0_projection_and_topology` and `cquery_set_starlark_and_error_precedence`. |
| `filewrite-aquery-root-order` | Literal FileWrite ordering and framing, A/B/A restoration and `deps()` owner membership. Cross-owner order in the latter row is unspecified. Preserve declared Slug-native differences. |

The harness runs the full named fixture. Use `--tool slug` for a whole-fixture
claim only when all its rows are admitted. Compare the recorded fields,
including unsupported outcomes, before promoting an individual row.

## Versioned compatibility

Target Bazel 9+ with Bzlmod. [Stage 1](01-compliance-oracle-harness.md)
pins **9.2.0** at `8220c6198837d5c13d53fea211cf3282aa12408a`. Mark each
field **exact** against pinned evidence, **Slug-native** with an explicit
contract or **unsupported/deferred** with a guard or named omission.
Check `native.bazel_version`, feature probes, removed native rules, output
paths and unsupported flag behavior. Never silently accept an unknown flag.

For a later delta review, [Blaze's 9.3.2 pin](https://github.com/liamwarfield/blaze/blob/7a3fb98fc999f7c8b04e4c2addc5486c757a808d/UPSTREAM.json)
is one candidate. Verify source and binary independently. Compare isolated
installs, bundled tools, repositories and output roots with identical small
fixtures for defaults, extension mappings, toolchain selection, deferred Args
and one remote build. Record changed exits, diagnostics, ordering, graphs,
parameter bytes and wire fields. Reduce each delta to an owner and fixture.
If two semantics coexist, track observed version, defaults and content in
the request and DICE. Compare old/new/old in one daemon with fresh results.
Require matching command and input digests for action reuse. Never select
runtime semantics via an installed Bazel. Promote root pin, source, tools,
fixture provenance and classifications together after review.

## Command owners and remaining gates

Command parsing lives in [slug_commands_v2](../../../../app/slug_commands_v2/src/).
Core owns accepted terminals. The same underlying graph serves CLI and daemon.
Results, render buffers and diagnostics are request-local. Keep the accepted
M3/M4 and bounded M5/M6 slices as controls.

| Surface | Owner and preserved behavior | Before widening |
|---|---|---|
| `query` | Stages 4/5 loading graph and `slug_query_v2`. All 16 default functions and admitted text formats. [External rules-only `:all`](wp1205-external-package-query-2026-10-12.json) uses existing routing. | Check parser spans, pattern expansion, set and traversal order, keep-going diagnostics and visibility against `QueryParserTest` and `AbstractQueryTest`. Prove literal targets named `all`, canonical and external recursive patterns separately. Sky Query needs its universe semantics. |
| `cquery` | Stage 6 DICE nodes, configuration/null identity, admitted label, label-kind and Starlark outputs. Public graph output requires top-level `deps()`, `--noimplicit_deps` and `--nograph:factored`. | Compare transitioned nodes, implicit edges, ambiguity and provider identities at the configured owner. Protect bounded Rust formatter behavior below. |
| `aquery` | Stage 6 action and owner closure shared with Build. Ordinary public output is text. | Prove each family's complete requested fields and deliberate omissions before execution. Protect literal versus dependency-set order and owner multiplicity. |
| `build` | Stage 7 receives the resolved semantic action and inputs. REAPI owns execution. | Compare requested roots, output type, bytes, mode, symlink and tree membership. Prove a forced miss and cleared-output hit with the same action digest, verified RPCs and zero direct-local actions. |
| `run` | POSIX executable FileWrite builds remotely. Server and client validate the owner-derived executable path, type and mode. Only the CLI launches the requested program with local args and inherited streams. | Prove additional producers, runfiles and environment changes explicitly. Workspace cwd and inherited environment minus `JAVA_RUNFILES`, `RUNFILES_DIR`, `RUNFILES_MANIFEST_FILE`, `RUNFILES_MANIFEST_ONLY` and `TEST_SRCDIR` are Slug-native. Keep program arguments and environment values off the daemon wire. |
| `test` and BEP | `test.rs` still returns a planned error. Analysis must own TestProvider and TestRunnerAction, executable, tools, runfiles, environment, timeout, shard, run and declared results. | Check `RuleConfiguredTargetBuilder`, `TestActionBuilder`, `TestRunnerAction` and result analysis with real embedded test tools. Compare pass/fail, logs and exits. Verify BEP configured, action-complete, test and build-finished events and stable IDs. Never synthesize status from a Run launch. |

### Query and formatter controls

- The [query engine](../../../../app/slug_query_v2/src/) owns Bazel labels,
  patterns, errors and printers. Reuse [generic machinery](09-v1-extraction-ledger.md#reuse-by-owner).
  `attr`, `filter` and `kind` use Slug-native valid Unicode and Rust `regex`
  1.13.1. Compile once, search function-specific candidates without implicit
  anchoring and bound parser, NFA, DFA and input work. Java-only constructs,
  lone surrogates, UTF-16 offsets and exact Java errors remain unsupported.
- For the admitted Linux HTTPS SHA-256 subset, ordered read-only `--distdir`
  policy belongs to the request. Resolve relative paths at the requesting
  workspace. Preserve URL, integrity and RepoSpec identity for registry
  and generated archives. Only a typed miss falls through. Abort on
  cancellation, capture or resource failure.
- For Rust `cquery`, bare `--noshow_progress` leaves configuration unchanged.
  [Core](../../../../app/slug_core_v2/src/runtime/cquery_starlark.rs) receives
  bounded UTF-8 regular-file source captured by the client at the caller's
  cwd with EOF verification. Revalidate frame and decoded caps. Compile once
  after successful analysis, without a loader. Meter setup, freeze, heap,
  calls, work, diagnostics and output. Use the actual retained providers,
  labels, artifacts and ordered depsets. Keep output outside DICE.
- Compare `StarlarkOutputFormatterCallback` and `configured_query_test.sh`.
  Preserve earlier prints on setup error and exit 1. A per-target error skips
  its row and keeps exit 0. Successful rows use Starlark `str`. Resource
  refusal uses Slug's request-error exit. Check formatter edit and recovery
  through both public routes. Protected Rust comparisons do not establish
  general repository activation, full action coverage or REAPI execution.

### Action comparison

Compare one real configured action against Bazel 9.2 `ActionGraphContainer`
facts. Check declared inputs and their owners, outputs and tree markers,
depset sharing, ordered argv, quoting, environment, mnemonic, aspects,
configuration, exec group, selected platform, merged properties, toolchains,
parameter and file-write bytes. Prove aquery and REAPI projections consume
the same row and owner while preserving their different schemas.

| Existing focused text proof | Preserve when revisiting the family |
|---|---|
| [Executable FileWrite](wp919-executable-file-write-aquery-2026-10-06.json), [external owners](wp920-external-file-write-aquery-2026-10-06.json) | Both executable bits, class spelling, escaping, external canonical prefix and validated dependency closure. |
| [Spawn](wp912-spawn-aquery-2026-10-06.json) | Unspilled Args, fixed env, declared artifacts, Linux escaping and tree markers. Virtual execution params stay separate from declared inputs. |
| [Symlink](wp913-symlink-aquery-2026-10-06.json), [equivalence](wp914-symlink-equivalence-2026-10-06.json) | Artifact and absolute targets, progress, multiplicity and structural sharing proof. Distinguish query records from planned producers. |
| [Runfiles](wp915-runfiles-aquery-2026-10-06.json), [Solib](wp916-solib-aquery-2026-10-06.json) | Four Unix support classes, per-class env and info, generated library roots and independently checked owners. |
| [BuildInfo](wp917-build-info-aquery-2026-10-06.json), [CppCompile](wp918-cpp-compile-aquery-2026-10-06.json), [public compile](wp921-public-compile-query-2026-10-06.json) | Stable/volatile metadata, workspace identity and pre-discovery compile fields including PIC variants, fixed PATH, recipe-last info and own input roots. These controls do not prove discovery or execution. |

Keep structural action identity, configuration and path display, exact
Bazel ActionKey and REAPI Action digest distinct. FileWrite's token is
Slug-native. Preserve every verified exact key byte. For missing producers
name an omission or reject the exact request. Never substitute a display
token, zero or AC digest. Exact keys are a separate inspection gate. They
do not establish cache interoperability or block functional admission.

Later compare `inputs`, `outputs` and `mnemonic` filters, command-line,
artifact, pruned-input, param-file and file-write flags and `skyframe_state`
restrictions. Derive text, commands, summary, textproto, proto, streamed_proto
and jsonproto from the shared action model. Each added format needs an
invalid combination and an observable positive case.

## Public ruleset checks

Reuse the named fixture as a starting point only. Verify modern locked
Bzlmod inputs, original Starlark and the oracle pin before extending any
claim. For example, `rules-rust-basic` still describes **9.1.1** evidence.
A scaffold or legacy result needs fresh 9.2 provenance before acceptance.

| Fixture family | Minimum observable result when selected |
|---|---|
| `rules-cc-basic`, `rules-cc-run-env`, `rules-cc-test-env-inherit` | Configured toolchain, compile and link, binary run, test environment and logs. |
| `rules-rust-basic` | Library, binary and test with pinned toolchain, build-script inputs where used, parameter bytes and runfiles. |
| `rules-python-basic`, `rules-python-runfiles` | Starlark rules, Python version, imports, runfiles discovery and test result. |
| `protobuf-basic`, `bazel-skylib-basic` | Native feature probes, ProtoInfo and protoc action, real macro loading and provider behavior. |
| `rules-oci-basic-no-daemon` | Minimal image or package flow, tree artifacts and runfiles without a background daemon. |

## 8.5 Slug-native explain and watch extensions

In M7B, after the underlying producers are accepted, try one opt-in
read-only explanation. Use [bounded activation evidence](zabel-adoption-roadmap.md#buck2)
to show why one configured target recomputed or refused. Return the first
supported cause, revision and producer or “unknown”. Compare an unused edit,
selected toolchain edit, refusal and restoration with an independent mutation
log. Keep the log outside the implementation. Identify configuration, exec
group, toolchain, platform, source certificate, reuse and digest domains only
where the corresponding producer supplies that fact.

For a watched query, start an ordinary immutable request. Watch the accepted
source dependencies. Notifications only trigger reobservation. On overflow
validate conservatively. Coalesce presentation only, cancel and join stale
work, use new command memory on each revision and publish only after final
validation. Test create/edit/delete/recreate, rename, glob, transitive load,
MODULE, lockfile, mapping and environment changes, concurrent foreground
requests, event loss, failure, recovery and shutdown. Extend to cquery and
then Build only with atomic provisional/accepted outputs and damage repair.

For both experiments require identical ordinary results, dependencies,
invalidation, publication and cache identities. Bound and redact diagnostics,
mark truncation, and retain no trace tasks, buffers or edges when off. Drop
a trial on wrong attribution, leaks or measurable default-path regression.

## 8.6 Real-workspace and measured-performance ratchet

Start with focused public fixtures. A populated LLVM Support/Demangle
checkout can later stress the admitted subset. Reduce each discrepancy to
a repo-owned fixture before enlarging the workspace. A stress run cannot
establish a new compatibility claim.

### Matched command comparisons

Keep two verdicts. The existing bootstrap ceilings are elapsed time
**≤10×** Bazel in each cold and retained lane and completed-command peak
RSS **≤1.25×** Bazel. They are bring-up limits. For a **performance win**
use the following proposed product target, fixed before collecting results.
Report each lane even when it loses.

- Start with a small public fixture, then the default Linux opt/nightly
  `//app/slug_cli_v2:slug` closure. Measure `query`, `cquery` and `aquery`
  over `deps(//app/slug_cli_v2:slug)` with the same output format per pair,
  then `build //app/slug_cli_v2:slug`. For cquery use the same explicit
  `--noimplicit_deps` on both sides where the parser requires it. Label
  that reduced scope. Only compare admitted surfaces. For
  build use [ordinary substitution](10-bazel-build-and-bootstrap.md#ordinary-command-substitution)
  and the same managed NativeLink setup. Refusal, timeout, missing outputs
  or incompatible profiles leave a comparison open.
- Pin revision, CPU allocation, OS, workers, memory, flags, locks, environment,
  filesystem, input bytes and network policy. Use optimized Slug, release
  Bazel, normal daemon startup and no probes. Give both tools isolated but
  equivalent cache states. Separate offline preseeded inputs from network
  fetches, and label OS page-cache state. Restore each trial's initial
  state outside the timer. Never compare a retained server with batch mode.
- Time from client launch through final output and exit. Sample the maximum
  **simultaneous** sum of RSS for client, daemon and their local children,
  with the same sampler and interval. Record shared-page double counting
  and check PSS or cgroup memory separately where possible. Record idle
  post-drain memory. Keep worker and CAS costs separate and equally scoped.
  Report output counts and hashes, actions, RPCs, hits, transferred bytes,
  elapsed time, CPU, instructions and cycles when available. Preserve exact
  result and action comparisons outside timing.
- Run separate trials for fresh server and roots, retained no-op, relevant
  edit, irrelevant edit and restore. For Build separate forced worker
  misses, warm unchanged outputs and cleared-output cache restoration.
  Verify the expected RPC outcome in each case. Keep initialization and
  warm-up commands identical. Follow [Blaze's mutation and retention
  approach](zabel-adoption-roadmap.md#blaze) for a correctness stress test.
- Estimate host noise first with matched same-binary repeats. Use a noise
  band of the larger of 3% and median absolute relative difference between
  matched repeats for each metric. Alternate A/B/B/A and B/A/A/B blocks,
  A = Bazel, B = Slug. Start with two blocks. For a win require at least
  five blocks with both orders represented. Pair runs 1–2 and 3–4 within
  each block and compute Slug/Bazel for each pair. Require median elapsed
  ratio ≤0.90 and improvement greater than noise, at least 80% of pairs
  faster, median peak RSS ratio ≤1.00 and stable retained memory. After
  warm-up, compare the first and last quarter of edit/restore cycles
  at the same drained state. Investigate growth beyond noise. A rising
  count of live obsolete generations blocks a win even if RSS is flat.
  Publish raw pairs and ranges. A noisy or undersampled result stays
  inconclusive. A small sample cannot establish tail latency.
- Claim a win only for the named workload and state. Require wins on both
  cold and retained workloads and no regression beyond noise on the other
  declared workloads before a general performance claim. A speed win on
  one lane cannot offset a correctness failure, memory leak or missing lane.

### Selecting one optimization

For an internal change compare Slug baseline and candidate using the
same controls. State the hot phase, primary metric, predicted saving,
invariants and rejection threshold first. Use a separate diagnostic run
for [DICE and layout attribution](zabel-adoption-roadmap.md#current-donor-leads).
Choose one producer and one variable. Confirm a local gain survives the
complete command, including publication and release. Record the measurements
and keep or revert the candidate as a unit. Do not retune a failed threshold
after measurement. Preserve `starlark-rust` and existing semantic owners.

## Earlier evidence

For the full formatter contract, individual action receipts and pre-compaction
index, inspect lines 180–241 and 550–698 of this file at
`4797eb00cf098471f2690825b6cf4707ee71b863`. The [history index](../plan-history.md)
routes older command evidence.
