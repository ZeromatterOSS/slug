---
name: slug-buck2-utility-reuse
description: Choose and measure Buck2-derived utilities when changing Slug V2 hot-path storage, hashing, interning, clone costs or memory accounting.
---

# Retained data in Slug

Check the owning producer and matching [Stage 9 entry](../../../thoughts/shared/plans/slug-v2-subplans/09-v1-extraction-ledger.md#extraction-rule).
Prefer existing Slug utilities. Pin and record any extraction from Buck2 or
`slug-v1-archive` there. Skip this workflow for unchanged representations.

- Match ordering and key semantics first. Consider `SmallMap`/`SmallSet` for
  compact ordered data and `FxHashMap`/`FxHashSet` for internal traversal.
  `Hashed` accelerates lookup. Check full equality on collisions.
- Borrow or move scratch. Share immutable strings and slices only within
  their owner’s lifetime. Bound interning and test last drop. Reserve `Dupe`
  for cheap clones and preserve `Allocative` coverage.
- [Measure](../../../thoughts/shared/plans/slug-v2-subplans/zabel-adoption-roadmap.md#select-a-layout-from-live-data)
  live bytes, spare capacity and publication overlap before repacking.
  Verify order, equality, invalidation and release. Recheck representative
  memory limits after regressions. Use [orchestration](../slug-agent-orchestration/SKILL.md)
  for ownership or lifecycle review and [focused validation](../slug-agent-orchestration/references/validation.md).
  Run `sh scripts/v2_archive_status.sh` and `git diff --check`.
