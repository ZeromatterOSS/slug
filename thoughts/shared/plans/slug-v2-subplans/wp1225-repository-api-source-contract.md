# Repository APIs and observable behavior

Bazel 9.2.0 at `8220c6198837d5c13d53fea211cf3282aa12408a` is the
oracle. Use the [pinned checkout](01-compliance-oracle-harness.md#canonical-bazel-9-baseline).
The implementation below refers to **General repository-rule replay**.
The [selected extension](current-packet.md#contract-for-the-handoff)
has separate admission and completion checks. Neither proves default
production support. For native effects see [workspace ownership](wp1225-general-repository-workspace-design.md).

## API behavior and current gaps

Check `StarlarkBaseExternalContext.java` lines 1898–1911 and 1938–2075,
`Param.java` lines 78 and 94 and `StarlarkExecutionResult.java` lines
60–99, 132–149 and 179–276. The first local checks are in
`app/slug_loading_v2/src/repository_rule_context/workspace.rs::execute`,
`exec_result.rs` and `tests/workspace_tests.rs`. Reuse those owners.

| Observable | What must be distinguished |
|---|---|
| Arguments | Non-remotable Bazel accepts String, Path and Label throughout argv. Remotable validation excludes Path even on local fallback. Exercise both positions, empty argv, wrong type, unmapped Label, a literal executable without `which()` and an actual workspace Path. Preserve resolved provenance and any restart. Verify positional and named option binding separately. |
| Timeout | Validate argument types, then signed i32 timeout, then environment. Default 600 seconds is the API request. A positive timeout, scaling and the native 30-second safety limit have different meanings. Distinguish command timeout from supervisor cancellation. |
| Environment | Begin with the selected repository environment. Validate all keys before values. String overrides, an empty string remains present and None removes the key. Reject `environment=None`. Include the base snapshot and overrides in request equality. |
| Cwd | Empty selects the reserved root. Resolve relative paths against it. Verify actual creation and subsequent reads. A permitted absolute location must belong to the granted namespace. Reject a foreign root before I/O. |
| Output and events | Capture both streams in either quiet mode. Bazel forwards both to stderr for `quiet=False`. The Slug replay buffers an ordered event at the operation and delivers selected output once. Timing and cross-stream interleaving are Slug-native. Test prints before and after, failure, retry, cancellation and no duplicate output. |
| Result | `exec_result.rs` already exposes nominal `exec_result` with code and Latin-1 stdout/stderr. Check all bytes including NUL and values above 127. Preserve the next tree after a nonzero exit. Bazel timeout and start errors can report 256 with empty stdout. Do not synthesize that code for an infrastructure refusal or claim signal and diagnostic parity without tests. |

Use `general_execute_validates_argv_before_timeout_and_all_environment_keys_before_values`,
`general_own_labels_resolve_before_terminal_materialization_in_every_argv_position`
and `general_original_replays_nonzero_state_reads_template_delete_and_ordered_output`.
For the upstream comparison select `test_starlark_repository_execute_env_and_workdir`,
`test_execute_environment_remove_vars` and `test_starlark_repository_execute_stderr`
in `src/test/shell/bazel/starlark_repository_test.sh`.

Executable search is Slug-native. A path with a slash is literal after
cwd selection. A bare name uses the effective PATH, empty segments mean
cwd and absent PATH uses `/bin:/usr/bin`. No shell fallback on ENOEXEC.
`Command.java` lines 169–205 and `JavaSubprocessFactory.java` lines 161–178
do not establish parity for JDK-specific lookup corners.

## Paths and sequential state

Use `StarlarkBaseExternalContext.java` lines 1443–1497, 1544–1645 and
2354–2381, `StarlarkPath.java` lines 52–74 and 127–210 and
`StarlarkRepositoryContext.java` lines 259–352. Preserve absolute path
spelling, Label resolution, actual parent/child traversal, file and
template replacement, default executable mode and ordered reads/deletes.
Check path values separately from strings and from observed file bytes.
An unavailable source operation stays unsupported. Exercise the same API
on another original with different names and branch outcomes before
broadening scope. Never match a ruleset to decide what the operation does.

## General archive checksum omission

`StarlarkBaseExternalContext.java` lines 443–562 and 900–1177 and
`DownloadManager.java` lines 240–315 and 359–367 distinguish absent
expectation from malformed or conflicting checksums. Omission excludes
plain HTTP and checksum-keyed lookup. Retain the actual compressed SHA-256
and SRI on success. A canonical ID alone cannot prove content.

Loading's `general_original_archive_without_checksum_replays_observed_digest_and_state`
already covers the replay. Core's `repository_workspace_driver/optional_archive_tests.rs`
has ignored file and loopback HTTPS A/B/A controls. Use the selected native
supervisor and `scripts/v2_optional_archive_https.py` for the latter. Require
one acquisition per command and no second acquisition on exact replay.
Preserve the original pinned Source policy. Other formats, authentication,
rename, headers and `allow_fail` require independent scope.

Upstream controls are `test_starlark_repository_context_downloads_return_struct`
in `starlark_repository_test.sh` and `test_write_cache_without_hash` in
`bazel_repository_cache_test.sh`.
