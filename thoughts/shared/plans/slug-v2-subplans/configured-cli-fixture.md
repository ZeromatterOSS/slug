# Portable configured CLI inputs

Use this page for the `configured-cli-authentic` fixture. Its historical
F1–F3 and output-conflict labels are independent of the [current repository
gates](bootstrap-readiness.md#delivery-order). This page schedules no replay.

## Verify and assemble offline

From the repository root, with Python and pytest available, run

```sh
python3 -B -m tools.v2_oracle.configured_cli_fixture verify
python3 -B -m pytest -q tests/v2_oracle/test_configured_cli_fixture.py
slot=$(mktemp -d)
python3 -B -m tools.v2_oracle.configured_cli_fixture assemble --output "$slot/offline"
```

Use a new destination. Compare the returned inventory digest, object and
byte counts and the metadata count. Keep the slot only for a selected test.
At `4797eb00c` verification and assembly agreed on **38 objects, 32,559,262
source bytes and 177 bundled metadata entries**, inventory SHA-256
`982151a70f6b9b77265259028d53a64aae17482a0cb85474a84077fd1978d657`.
All 36 Python fixture tests passed. The metadata count describes the tar
members. Count loose metadata separately. These results establish portable
assembly only.

## Change the fixture only for a demonstrated input

1. Identify the first actual missing request under the original module graph,
   mapping and lock policy. Distinguish a missing metadata row, selected
   archive or patch from an unsupported operation or expired deadline. A
   catalog listing alone never establishes demand for a payload.
2. Use [fixture.toml](../../../../tests/v2_oracle/fixtures/configured-cli-authentic/fixture.toml),
   the registry index and the original URL, bytes, hash, size and license.
   Preserve the deterministic metadata tar and member order. Store ordinary
   archives and patches verbatim. Keep `NOTICE`, licenses and growth review
   current. Never substitute generated platform modules or a personal cache.
3. Run the checks above. Require missing, changed and mismatched inputs to
   fail before launch without network fallback. Compare the ordinary
   configured result separately on the same daemon after edit and restore.

## Acceptance dependencies

- **F1** remains limited to demonstrated inputs. **F2** is the verified
  assembly above. Preserve the bounded configured conflict, group, alias,
  sharing and computed-default evidence at `71d9ce4bf`.
- **F3** has no accepted full configured-source result. The old diagnostic
  stopped at the RootCompute deadline. Do not repeat that series, infer a
  cause from aggregate callbacks or widen its 30-second ceiling. If selected
  again, first state the new discriminator, exact nonignored selector,
  fixture hash, platform, binary, supervisor bounds and cleanup evidence.
  Consult `python3 -m tools.v2_oracle.configured_cli_fixture prove --help`
  only for that task.
- The default CLI build uses its own actual lock, toolchain and repository
  closure. Compare [current inputs](bootstrap-review-2026-12-28.md#fresh-oracle-and-acquisition-floor)
  before using an older fixture for an ordinary command claim.

The [archive](../plan-history.md#consolidated-snapshot) retains the original
proof recipes and measured failures.
