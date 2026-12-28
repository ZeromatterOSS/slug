# Independent review

Read the packet, baseline and relevant source or oracle evidence. Stay read-only.

- **Design** — Check each invariant against its producer, dependencies and
  planned tests. Identify a case that would distinguish an incorrect design.
- **Final** — Check the actual diff and executed evidence, including relevant
  failure and rollback cases. Reject weakened checks and claims beyond scope.
  On rereview inspect the correction and affected evidence. Rerun only
  missing, stale or suspect checks.

Return one verdict. `ACCEPT` names the supported scope and residual risk.
`REVISE` lists up to five material issues with location, violated requirement,
smallest correction and test. `REPLAN` names a contradiction or decision
that prevents completion within the contract.
