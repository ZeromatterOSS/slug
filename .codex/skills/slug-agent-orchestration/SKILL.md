---
name: slug-agent-orchestration
description: Follow or revise Slug V2’s implementation plan, select the active work packet, delegate, review and integrate it.
---

# Slug V2 orchestration

Run `python3 scripts/v2_plan_status.py`. The [plan](../../../thoughts/shared/plans/2026-06-26-slug-v2-clean-restart.md#live-status)
sets priority. The [current packet](../../../thoughts/shared/plans/slug-v2-subplans/current-packet.md#next-check)
defines the next check. Only the root reconciles mismatches before dependent work.
Verify the measured revision, overlay, features and profile against the checkout.

- Start with the smallest failing command. Distinguish a wrong result, missing
  observation and resource refusal. Preserve passing evidence while its inputs
  match. A diagnostic prefix cannot establish ordinary command success.
- Prefer three [workers](references/implementation-worker.md) alongside
  the root when work is independent. Respect the selected model. Send the assignment,
  baseline and relevant evidence with `fork_turns="none"` unless context is
  essential. The root owns shared files, integration and broad runs.
- Get [independent review](references/design-reviewer.md) before and after
  changes to public boundaries, semantic ownership, identity, DICE locks or
  lifecycle. Review milestone closure separately.
- Fix invocation and implementation failures within scope. Stop an over-budget
  run. Retry with a new hypothesis. Replan only for a contradicted contract,
  missing prerequisite or new decision. Preserve unfinished candidates.
- For code or oracle work follow [validation](references/validation.md).
  For docs check sources, links and structure. Always run `git diff --check`.
- Keep coupled changes atomic. Commit accepted work in scope with its evidence.
  At acceptance or a blocker update the owning decision and replace the next
  check. Use the [authoring guide](../../../thoughts/shared/plans/slug-v2-plan-authoring-guide.md)
  for packet changes. Rerun the status check after scheduling or routing edits.

Consult [routing history](references/routing-log.md) only for an unresolved
assignment and [Bazel sources](references/parity-source-anchors.md) for rule,
embedded tool or lockfile questions.
