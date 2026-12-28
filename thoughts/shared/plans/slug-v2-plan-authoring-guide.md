# Slug V2 Plan Authoring Guide

## Purpose and authority

Use when creating or materially revising a packet, roadmap or donor review.
Keep one owner for each instruction:

| Owner | Responsibility |
|---|---|
| `AGENTS.md` | Project invariants and rules compatibility policy |
| Canonical plan | Milestone priority and current/ready/blocked work |
| Stage plans | Current subsystem contracts and acceptance boundaries |
| Orchestration skill | Execution, delegation, review, recovery and validation |
| Current packet | One implementable change and its command-level outcome |
| Receipts and Git history | Results, provenance and completed chronology |

Link inherited requirements. Do not recopy them into prompts, packets and
review checklists. Historical instructions cannot select work or authorize a
ruleset-specific adapter. A fallback ledger cannot exempt one from the ban.

## Required packet record

Keep these five fields; expand only material risks that change the decision.

1. **Outcome:** the reusable API/behavior and next public bootstrap command it
   advances; compatibility class (`exact`, `Slug-native`, `unsupported/deferred`).
2. **Owner and contract:** producer, inputs, retained result and consumer;
   relevant stage/DICE contracts and pinned Bazel 9.2 source/oracle evidence.
3. **Scope:** concrete implementation/test files or a bounded owner subtree,
   exclusions and applicable growth risks. Workers receive disjoint exact files.
4. **Validation:** discriminating behavior and public integration proof, reused
   evidence, owner/direct-dependent checks and any measurement needed.
5. **Decisions:** unresolved ownership/API choices, prerequisites and genuine
   replan conditions. Ordinary correction stays in this packet.

For changed semantic state, identify structural equality/invalidation, Need/error
behavior and publication. For request/source work, cover immutable inputs,
observations, validation/retry and overlapping requests. For retained or async
memory, identify ownership, cancellation/join and release boundaries. Reference
existing contracts for unchanged behavior; omit inapplicable sections.

A packet delivers a capability, not one source/metadata admission. Group demanded
source preparation, implementation and proof under the same outcome. An
unsupported API case must be defined by its semantics, never a caller identity.
Use a design checkpoint inside implementation unless an unresolved architectural
choice prevents an implementable contract.

## Composable architecture

Each component owns one fact and exposes a typed result. Repository acquisition
produces verified inputs; loading evaluates real modules; analysis produces
providers/actions; execution consumes validated actions; commands project the
same graph. Keep their composition explicit in producer/consumer contracts.
Prefer small leaves with clear lifetime and error behavior over central modules
that dispatch every key family, action, builtin and command.

Actual rule compatibility is the architecture required by `AGENTS.md`. Plans
that touch existing rules-specific dispatch must replace it with the general
Bazel/Starlark API and name a discriminator using another caller or equivalent
relocated rule. Upstream ruleset fixtures prove integration, not permission to
encode their private implementation in Slug. Keep provenance/integrity checks
without using them as semantic implementation selectors.

## Evidence and reuse

Bazel 9.2 source/tests establish exact compatibility. Name relevant DICE tests
for dependency recording, equality cutoff, cycles, transactions, cancellation or
publication when changed. Zabel/Buck2/V1 supply ideas or bounded utility reuse,
not parity authority or replacement runtimes.

Classify donor work as leaf reuse, concept/test only, or avoid. Exact byte
algorithms additionally need ordered inputs, framing/domain rules, semantic
input owners and Bazel discriminators; donor vectors alone are insufficient.
Keep semantic identity, display paths, ActionKey and REAPI/CAS domains separate.

Reuse accepted fixtures. New fixtures follow Stage 1 `fixture.toml` provenance
and name exact, message-shape or structured-semantic comparison. Select relevant
success/failure, ordering, invalidation, restoration and lifecycle cases. Record
why an applicable upstream test was omitted. Include direct consumer/compile
coverage for changed public interfaces and use current materialization writers.

Any permitted temporary fallback names its violated invariant, deletion
condition, future owner and regression. This does not permit ruleset-specific
adapters or hidden Cargo/Bazel execution.

## Complexity and document hygiene

Review a touched production file over 2,000 lines, function over 150 lines,
repeated traversal/registration, or combined semantic/presentation/transport
responsibilities. Split a bounded cohesive leaf or explain why the current owner
is appropriate. Size estimates trigger review, not automatic permission requests.

Keep active plans readable and short: current contracts, gaps and evidence links.
Use normal wrapped prose; giant table cells and compressed abbreviations do not
make a short plan. Archive completed chronology at an immutable commit/path with
a small topic index. Preserve referenced contract anchors. Do not replace an
oversized plan with an endlessly growing evidence companion.

Canonical Live Status has a milestone table, current link and short command
queue. Canonical and manifest each have exactly one `Packet: WP-...` marker;
run `python3 scripts/v2_plan_status.py` after edits. Replace the old manifest on
rollover, retaining at most one compact predecessor summary. Compaction preserves
evidence and acceptance history; explicit user architecture changes supersede
incompatible contracts without claiming their implementation is complete.

## Performance and closure

Apply performance work to a demonstrated hot path or retained-memory change.
Follow the equivalent public-command memory baseline in `AGENTS.md`, separating
compile/preparation, operational safety caps and workload measurements. Failed
or incomplete commands do not establish a memory ratio. Optimization claims need
comparable control/candidate runs (prefer alternating A/B/B/A), a stated threshold,
correct outputs and wall/RSS plus relevant CPU measurements. Keep rejected
hypotheses in compact receipts and do not merely move cost between phases.

Design review checks the contract; final review checks the diff and executed
evidence. Use the orchestration skill's risk-based review and validation rules.
A ready packet can perform useful work; a prerequisite diagnostic cannot replace
portable acceptance. For M7A, the finite bootstrap readiness matrix maps each
capability to demanded targets and exit evidence. Close a row only with that
proof; counts, source hashes and review rounds alone establish no capability.
