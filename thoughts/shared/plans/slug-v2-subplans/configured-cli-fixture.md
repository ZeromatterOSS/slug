# Authentic configured CLI fixture and R2 evidence

## Selected policy

Acceptance uses a portable repository-owned fixture with demanded verbatim
upstream metadata, archives, patches and notices. Record URLs, hashes, sizes,
patch order, strip prefixes, licenses and comparison class in `fixture.toml`
and `NOTICE`. Use ordinary archives, not text/base64 payloads. The 183 demanded
registry metadata objects may be bundled deterministically with a per-entry
inventory; catalog membership alone does not prove archive payload demand.

A supplied personal cache may seed preparation or diagnose demand. Its path is
not committed or read by default tests. Final acceptance owns all required bytes
and assembles offline in a fresh temporary root; missing/mismatched input fails
before Slug starts, without implicit network fallback or success-by-skip.
Acquire missing demanded inputs using ordinary permissions. Keep authentic rule
sources, defaults and declared versions; do not stub unrelated modules or replace
upstream provider/repository behavior to make the fixture pass.

## Provenance and semantic owners

Bazel 9.2 commit `8220c6198837d5c13d53fea211cf3282aa12408a`,
`IndexRegistry`/`RepoSpecFunction` and Stage 1 provenance establish the source
contract. Test-root declarations are fixture code; upstream bodies stay verbatim.
Fixture preparation produces inputs, not a Slug semantic graph. Production uses
the ordinary Bzlmod/source-session observation, immutable capture, repository
materialization and atomic publication owners.

Use typed observed demand to identify missing sources and unsupported APIs;
do not infer causality from truncated diagnostics or fetch an entire catalog.
Batch demanded preparation within a capability packet and existing resource/
permission boundaries. `AGENTS.md` bans rules-specific semantic adapters:
source authentication is provenance, not permission for a private rule recipe.

## Acceptance dependencies

| Gate | Recorded boundary | Remaining obligation |
|---|---|---|
| F1 authentic inputs | Partial demanded payload closure, including rules_java and 183 metadata objects | Complete inputs actually required by the selected configured command |
| F2 portable assembly | Accepted rules_java checkpoint: 28 objects / 8,004,740 source bytes plus bundled metadata | Preserve fresh-root assembly and missing/corrupt/patch negatives; changed closure needs updated inventory |
| F3 configured source closure | Unaccepted; historical one-shot proof exhausted its 30-second limit | No automatic retry; current public-command proof is separately selected in the manifest |
| B1 baseline attribution | Eight atomic-stack candidate failures reproduced at `4824a0861` | Reuse only for the recorded revision/environment; never waive new failures |
| R1 selected requests/groups | Bounded atomic acceptance at `71d9ce4bf` | Preserve computed defaults, aliases, execution groups and ownership |
| R2 conflict consumers | Bounded acceptance at `71d9ce4bf` | Preserve pre-RPC/materialization conflict rejection and independent cquery behavior |
| R3 sharing | Bounded acceptance at `71d9ce4bf` | One execution representative, complete semantic/aquery owners |
| R4 regression/review | Complete for that bounded stack | Broader action families and adapter replacement retain their own gates |

F2 inventory: `4337d0756cefc0971a76e12bbeea54ee40c24beb0ff943a4c3bdc60d88ed764f`.
B1 receipt: `9819e9487d30d089ffa6b59900a26c1ea5f10990c698b6047242162e86ca2eb6`.
These results do not establish current full-root compatibility or memory fit.

## Public command proof

The active packet names the authentic command and required API/behavior, reuses
portable assembly and preserves source/options/platform equivalence with Bazel.
Include an independently authored caller to discriminate general API support
from ruleset identity dispatch. A diagnostic or an easier replacement query
cannot satisfy the original configured command's gate.

Compile separately, then use the actual rebuilt CLI. Record command, revision,
features, source/fixture identity, exit status, output and lifecycle evidence.
Equivalent nonempty successful results precede the AGENTS memory-ratio gate.
Incomplete commands and internal observer caps do not prove relative memory fit.
Historical short operation caps are not general current user limits.

## F3 invocation contract

The closed historical F3 path uses
`tools/v2_oracle/configured_cli_fixture.py prove --harness <lib-test-executable>`
and the ignored `payload_demand_probe::authentic_sentinel_demand` test. It is
opt-in and unavailable in the production binary. Preserve its selector and
supervision regressions; the current packet does not reopen this proof.

For evidence reuse, require the recorded exact executable, selected/executed/
passed counts, raw success, native publication and sentinel success, observer
terminal, null supervisor errors, no overflow/dropped samples, matching PID/reap,
dead process group, no remaining children/pipes and complete cleanup. Missing
source, unsupported APIs, hashes or last activity samples cannot satisfy F3.
The terminal receipt `43038196236b120fdf6c254f39ac6f369c0ec8497f227c3c0665c42171f5f888`
records a clean 30.011537-second supervised deadline with no success.

## Historical evidence

Original input hashes and R2 fixture provenance, F3 launch contract, terminal
results and later path-observation diagnostics remain at immutable commit
`ab2f1c1cb83c7498a47bd0060ec2038c3ba10dea` in this same path:

| Archived lines | Topic |
|---|---|
| 27–80 | Authentic source inventory and producer provenance |
| 81–134 | F3 selector/lifecycle contract and R2 receipts |
| 135–240 | Post-activation and clarified F3 terminal |
| 241–664 | Demand/epoch/path diagnostic observations; no full configured acceptance |

Historical current/next/retry instructions do not select work. The original R2
candidate and its evidence remain indexed in `../plan-history.md`; subsystem
invariants remain in Stages 4/5/6, not in this fixture chronology.
