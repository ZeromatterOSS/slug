# Bazel 9.2 source lookup

Use the [pinned checkout](../../../../thoughts/shared/plans/slug-v2-subplans/01-compliance-oracle-harness.md#canonical-bazel-9-baseline).
Under `src/main/java/com/google/devtools/build/lib/` check these first.

- Rule and symbol availability — `bazel/rules/BazelRuleClassProvider.java`,
  the relevant registry such as `CcRules.java`, `analysis/BaseRuleClasses.java`
  and `packages/AutoloadSymbols.java`. Distinguish empty rules from missing symbols.
- Lockfile schema and extension records — `bazel/bzlmod/BazelLockFileValue.java`
  and `bazel/bzlmod/LockFileModuleExtension.java`.

For `@bazel_tools` trace `src/embedded_tools.bzl` and `src/create_embedded_tools.py`
from the repository root to the exact upstream file and installed path.
