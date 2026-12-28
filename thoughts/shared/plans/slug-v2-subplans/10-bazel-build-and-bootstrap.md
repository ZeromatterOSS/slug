# Stage 10: Bazel Build and Bootstrap

## Ordering

Linux x86-64. [Live Status](../2026-06-26-slug-v2-clean-restart.md#live-status)
keeps M7A active. Only the [current check](current-packet.md#next-check)
is dispatched. The developer gates below are accepted within their original
scope. M8 remains blocked until independent review closes every required
[readiness row](bootstrap-readiness.md#readiness-matrix) except the fixed point.
M8 requires 10.3, then 10.4. Neither broader command coverage nor exact M9
configuration tokens and unadmitted ActionKeys block those gates.

### 10.1 Accepted Bazel 9 Rust graph and coverage policy

Use [Bazel 9.2.0](../../../../.bazelversion) at
`8220c6198837d5c13d53fea211cf3282aa12408a`, Bzlmod, [rules_rust
0.73.0](../../../../MODULE.bazel) and the pinned nightly toolchain.
Preserve the BCR archive integrity `sha256-LQyLlnthnVcXvoIQ9SokxapiTjIpo43EBxcS2x3VIvI=`.
Each source has a Bazel owner. Check package visibility, focused test
targets, deterministic build-info inputs, toolchains, proc macros, features
and generated sources when the Cargo or Bazel graph changes. Keep `Cargo.lock`
and `Cargo.Bazel.lock` reconciled with each selected dependency and feature.

#### Accepted production inventory

The first root is [`//app/slug_cli_v2:slug`](../../../../app/slug_cli_v2/BUILD.bazel)
with its declared runtime files. Keep the default `src/main.rs` profile,
`installed_repository_qualification` and `bootstrap_release` distinct. The
last selects `bootstrap_main.rs`, a helper, admission data, a worker and its
pin. Capture these inputs for each profile before comparing any graphs.

Use the [December census](bootstrap-review-2026-12-28.md#fresh-oracle-and-acquisition-floor)
as an offline acquisition floor. The 314 configured crate repositories at
`7f1b090b2` and the original 33 first-party packages measure different
populations. Reconcile the live Cargo tree, Bazel targets, configured units
and generated actions by owner and role. Check actual LALRPOP and
[cache protocol](11-bazel-compatible-cache-library.md#owners-and-dependency-boundary)
outputs and build-script inputs. Record additions or absences in readiness
with their proving graph. Freeze the revision, repository inputs, lock policy,
flags, toolchain and profile for both sides. Counts cannot replace this join.

### 10.2 Accepted Bazel/BuildBuddy developer gate

The [accepted manifest](../../../../tests/v2_oracle/buildbuddy_cache_targets.txt)
has one production label and 43 test labels. The cache proof paired 1,006
prime misses with 1,006 remote hits and the same action digests. The separate
RBE proof observed 1,006 remote spawns, all tests passing and no local fallback.
These exercise Bazel. Routine reruns and CI are outside the current packet.
CI requires an explicit new request.

For a selected developer recheck run [the cache gate](../../../../tools/v2_oracle/buildbuddy_cache_gate.py)
and [the RBE gate](../../../../tools/v2_oracle/buildbuddy_rbe_gate.py)
manually, separately and serially. Preserve `PROVED_CACHE_ONLY` and
`PROVED_RBE`, singleton BEP, complete SpawnExec accounting, profile and
manifest pins, isolated private bounded artifacts and identity-checked cleanup.
Reject missing rows, local RBE, replacement and cleanup failure. Store only
non-secret workspace options. Never inspect, print, copy or commit the user
RC file, credentials, expanded headers or raw authenticated evidence.

### 10.3 Slug-as-Bazel Analysis Gate

After [M7A closure](bootstrap-readiness.md#delivery-order), compare ordinary
Bazel and Slug on the same checkout and root. Stop at the first incomplete
producer. Keep separate verdicts for topology, coverage and equality.

| Check | Evidence required |
|---|---|
| Query and Cquery | Use [Query](../../../../tools/v2_oracle/release_query_topology.py) and [Cquery](../../../../tools/v2_oracle/release_cquery_topology.py) at equal scope. Match patterns, configured nodes and edges, transitions, toolchains and demanded provider fields. Keep multiplicity, order, null, target and exec distinctions. |
| Aquery | Pair each required action family and its fields with pinned Bazel `ActionGraphContainer` or the corresponding source-backed oracle. Compare the original owner, platform, arguments, environment, input/output and generated edges. No inferred fields or bootstrap-only analysis. |
| Coverage control | [`installed_production_generated_edges`](../../../../app/slug_core_v2/src/runtime/runfiles_manifest/aquery_qualification_tests.rs) is a protected discriminator. In `SLUG_GENERATED_EDGE_REPORT` require explicit matches, including `repo_mapping_manifest`, `rustc_crate_root` and `literal_file_write_fields`. Enable `compare_file_write_fields` with the pinned `bazel_file_write_text` witness. Include empty writes and check scalar content scope and paired counts. Carry those checks to the ordinary result. |

A missing witness, refused comparison and unequal value each block acceptance.
A successful protected comparison alone cannot close ordinary coverage.

#### Bazel-versus-Slug graph comparison

Build a one-to-one graph-local correspondence from structural owners,
configurations and artifacts. Reject collisions and ambiguous or missing edges.
Map only typed generated path segments with known producer, encoding and
boundaries in artifacts, argv, environment and parameter files. Prove a
consistent root change passes. Change a near-match literal, suffix, quoting,
order, owner or one parameter byte and require failure. Check actual uploaded
bytes and placement for each spawn, independently of its logical arguments.

Keep relative names, logical writes, mnemonics, failures, platform properties
and other values exact. Preserve [accepted ActionKeys](06-analysis-toolchains-and-actions.md#per-family-actionkey-feasibility-checkpoint).
Report only explicitly classified native or deferred inspection fields.
Verify each side's actual Command, Action and CAS digest derivations without
normalizing hashes or promising cross-tool cache reuse. Comparator mappings
are transient and cannot feed execution, DICE or runtime key generation.

### 10.4 Self-Hosted Fixed Point

1. **Stage0.** Bazel builds the reviewed Slug target and runtime files.
   Record their pinned identities. Keep the managed NativeLink 1.7.1
   worker and separate installed-client, daemon and worker observations.
2. **Stage1.** Run that verified stage0 executable through ordinary commands
   against an empty or independently isolated remote namespace. Record
   every miss, execution, requested root, prerequisite and output. Stop
   before launching stage2 if stage1 is incomplete.
3. **Stage2.** Launch the exact verified stage1 output in an isolated output
   base. Establish independent remote misses again without salting Action
   inputs. Compare both Slug stages under the same identity scheme.
4. **Replay separately.** Remove local outputs, retain remote state and
   require explained hits with exact republication. Use a new isolated empty backend namespace
   to prove re-execution. Leave shared cache state intact. A fresh output base alone cannot
   establish a remote miss. Require zero direct-local Slug actions and no
   hidden Bazel or Cargo executor. Test rejection of either bypass.

#### Stage1-versus-stage2 fixed point

Use the [two-stage runner](../../../../tools/v2_oracle/public_bootstrap.py)
with `--typed-graphs`, `--action-witness-harness PATH`,
`--worker-executable-custody` and `--installed-executable-custody PYTHON_SHA256/SIZE`
for the pinned observing interpreter. Inspect [graph sections and omissions](../../../../tools/v2_oracle/typed_graph_capture.py)
before full trials. Require `receipt_checks_passed=true`, independent 10.3
evidence and all checks here. `comparison_checks_passed` alone omits executable
custody. Single-stage `--retained-probe` and `--warm-republish-only` are
diagnostics. The latter needs both observers, Action witness and
`observed_probe_passed=true` for the observed cleared-output control.

Require matching Query, Cquery and Aquery graphs, action order and identities,
requested publication roots, producer membership and declared output
path/type/mode/link/content/digest manifests. No cross-system path remapping
between Slug stages. Keep raw manifests. Any build-info normalization needs
named fields, a reviewed deterministic rule and positive and negative tests.
Otherwise compare bytes exactly. Stage0 need not be byte-identical to stage1.

Verify every raw CAS digest through the execution path. The runner's separate
readback of Actions and a selected Rustc parameter and its optional bounded
Directory sample do not independently audit the entire store. Report the
unexplored frontier. Regress missing custody, wrong launch identity,
changed output and incomplete stage1 with [workflow tests](../../../../tests/v2_oracle/test_v2_workflow_helpers.py).

### Ordinary command substitution

Track drop-in behavior and [matched performance](08-ruleset-and-command-conformance.md#matched-command-comparisons)
apart from the fixed point. After activation compare a credential-free fixture
for repository RC precedence, `common`, `build`, named configs, unknown config,
`--remote_timeout=10m` and remote strategy. Use the unchanged checkout,
normal lockfile policy, isolated output roots and the same approved REAPI
environment. Only the executable changes between pinned Bazel and ordinary Slug.

```sh
"$tool" build --config=buildbuddy-rbe --@rules_rust//rust/toolchain/channel=nightly \
  --bes_backend= --bes_results_url= //app/slug_cli_v2:slug
```

Check exit status, mode and runfiles. Launch the built Slug with `version`
and repeat the build from a fresh output root. Request
`//starlark-rust/starlark_syntax:starlark_syntax` alongside the CLI and
verify both. No hidden argument wrapper, overlay registry or single-label
dispatch. Verify `bazel-bin` resolution before claiming script compatibility.

### 10.5 Complex-Project Stress

Optional larger projects follow the focused gate. Reduce any failure to a
repository-owned Bazel 9 fixture. The historical inventory, developer gates
and comparator design are in `git show 4797eb00c:thoughts/shared/plans/slug-v2-subplans/10-bazel-build-and-bootstrap.md`.
