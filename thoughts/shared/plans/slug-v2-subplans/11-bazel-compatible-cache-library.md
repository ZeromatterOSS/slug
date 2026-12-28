# Stage 11: Bazel-Compatible Cache Library

## Outcome and scheduling

A Rust application can use a Bazel 9.2 remote cache or a Linux
`--disk_cache` directory with no Slug graph, workspace, daemon or executor.
The [current packet](current-packet.md#next-check) selects work.
During M7A only the [shared cache and execution rows](bootstrap-readiness.md#readiness-matrix)
can demand changes here. M8 proves the same core in the self-build.
The standalone remote and disk release follows M8 and precedes M7B.
C/C++ ABI, Python bindings, HTTP cache transport, compression, additional
digests, servers, automatic tiering and garbage collection remain deferred.

## Owners and dependency boundary

[`slug_reapi_cache_v2`](../../../../app/slug_reapi_cache_v2/src/lib.rs)
is the existing graph-independent leaf. It accepts protocol values, explicit
bytes or readers. Its [Cargo](../../../../app/slug_reapi_cache_v2/Cargo.toml)
and [Bazel](../../../../app/slug_reapi_cache_v2/BUILD.bazel) targets use the
same [generation entry point](../../../../app/slug_reapi_cache_v2/build.rs).
Verify the [protocol pins, licenses and checksums](../../../../app/slug_reapi_cache_v2/PROVENANCE.md)
before changing the generated API. Check the full build and runtime dependency
closure for graph imports and public signature leaks on both build routes.

| Existing surface | What the caller must still establish |
|---|---|
| [`CacheClient`](../../../../app/slug_reapi_cache_v2/src/cache_client.rs) accepts a caller-owned tonic channel, instance and `TransferPolicy`. `apply_server_batch_limit` can lower the batch cap and tolerates an unimplemented capability RPC. | Endpoint, credentials, deadlines, cacheability and broader capability agreement. A batch limit alone cannot authorize writes. |
| `find_missing`, [`upload_missing_checked`](../../../../app/slug_reapi_cache_v2/src/cache_client/missing_uploads.rs), `upload_reader_verified` and `read_blob_verified` support SHA-256 CAS traffic. | Bound the request set and source lifetime. Sink bytes are provisional until digest and size pass. Interrupted Write status is diagnostic only. |
| [`verify_required_blobs` and its worker variant](../../../../app/slug_reapi_cache_v2/src/cache_client/required_reads.rs) check a supplied digest set through bounded batches and streams. | The caller discovers the complete required set, supplies cancellation and owns worker credit. A supplied subset cannot prove a complete hit. |
| `get_action_result` returns `Option<proto::ActionResult>`. Only AC `NOT_FOUND` means miss. [Executor](../../../../app/slug_reapi_v2/src/executor.rs) and [action chain](../../../../app/slug_reapi_v2/src/action_chain.rs) consume the leaf. | Lookup does not validate all referenced outputs. The raw `UpdateActionResult` call in [a test](../../../../app/slug_reapi_v2/src/source_execution/tests.rs) does not implement a publication API. There is no direct disk backend. |

Stage 6/Core supplies validated semantic inputs and source certificates.
[Stage 7](07-reapi-native-execution.md) owns Action lowering, miss execution,
result admission, materialization and final publication. The library never
discovers workspace files, evaluates rules or executes a miss. A cache client
and channel may be reused under caller policy. Scope any shared work by
backend authority, instance, digest function and authorization/policy.
Never persist credentials. Bound transfer buffers, task count and staging
files. Cancel and join on every exit without losing another waiter's work.

## Implementation slices

### 11.1 Bootstrap cache core — M7A/M8

Preserve the existing leaf. Follow [E](bootstrap-readiness.md#delivery-order)
from a failing ordinary action to the first differing request, response or
verified blob. Use `action_cache_only_not_found_is_a_miss`,
`multi_read_requires_exact_complete_uncompressed_and_verified_membership`
and `stalled_rpc_backpressures_reads_and_cancellation_drops_reader` as focused
controls. Keep malformed batches, short reads, early Write replies, empty
blobs, exact limits and cancellation covered. Verify the Slug consumer with
managed NativeLink, generated-input reuse, cold execution, cleared-output
hit, restart, stale and corrupt outputs. Require zero direct-local actions.
Record the [fixed point](10-bazel-build-and-bootstrap.md#104-self-hosted-fixed-point)
separately. Neither standalone writes nor disk support gate bootstrap.

### 11.2 Standalone remote cache client — after M8

1. **Read without an executor.** Use a separate Rust consumer with only the
   library and ordinary protocol/runtime dependencies. Against a cache-only
   gRPC endpoint exercise TLS, a read-only policy, hit, typed miss and stale
   reference. Denied, unavailable, unsupported, cancelled and corrupt results
   stay distinct from misses. Count RPCs. Require zero Execute and zero
   writes on read-only and unsupported paths.
2. **Publish a verified result.** First model one regular output. Validate
   the Action digest and capability/policy, upload and verify missing CAS
   content, then issue `UpdateActionResult`. Reopen from a fresh client.
   Inject upload failure, digest mismatch, cancellation and a denied update.
   Never publish an AC entry for incomplete content. Distinguish an uncertain
   update reply from verified success and from a miss.
3. **Close the result shapes.** Cover exit status, executable bits, files,
   output directories and Trees, symlinks, inline and digested stdout/stderr.
   Test a missing descendant, unsafe target and unknown protobuf field.
   Preserve all admitted data, including through re-encoding. If a decoder
   can discard fields, retain the original wire data or reject that shape
   before lossy decoding and republication. Document the supported matrix.
4. **Prove both directions.** Pin one Bazel 9.2 action and its actual digest.
   Read a Bazel-written remote result and verify the full output manifest.
   Populate an isolated namespace through the library, then have Bazel
   retrieve the same result. Record AC/CAS traffic, execution counts and
   verified bytes. A previously warm client cannot prove the reverse path.

### 11.3 Direct Bazel disk cache — after 11.2

1. Pin the disk client's layout, digest namespace, AC record encoding and
   access-time/eviction behavior. Read a Bazel-written entry beneath an
   explicit root. Verify every referenced blob before successful extraction.
   Reject escapes, symlink traversal, collisions, partial files and corruption.
   Treat eviction during a read as missing data.
2. Write verified CAS content before atomically publishing the AC record.
   Exercise competing writers, interrupted staging, a corrupt existing blob,
   disappearing data and cleanup. No successful read may expose a partial
   record. Keep any Slug-private index outside the interchange format.
3. Have Bazel reuse that entry with a fresh output base and no remote cache.
   Require unchanged action bytes and output manifest, a hit and zero
   execution for the selected action. Remove one required blob and prove
   the stale entry cannot count as a hit.

## Oracle and evidence

Pin Bazel 9.2.0 `8220c6198837d5c13d53fea211cf3282aa12408a`. Use
`third_party/remoteapis/build/bazel/remote/execution/v2/remote_execution.proto`,
`src/main/java/com/google/devtools/build/lib/remote/GrpcCacheClient.java`,
its sibling `disk/DiskCacheClient.java`, the matching
`src/test/java/com/google/devtools/build/lib/remote/disk/DiskCacheClientTest.java`
and selected `src/test/shell/bazel/remote/` tests. A selected packet names
the precise methods, endpoint, fixture and limits before claiming exactness.

Release requires the external consumer, both bidirectional cache proofs,
negative controls and support matrix. API and error policy are Slug-native.
Interoperability is exact only for the tested protocol, platform and layout.
Independent Bazel/Slug reuse of separately generated actions is a different
claim. It requires identical Action, Command and input tree bytes under aligned
toolchains, paths, environment and platform. A shared cache, aquery ActionKey
or matching label cannot prove it. Bazel's internal incremental database and
repository download cache remain outside scope.

Earlier decisions are in `git show 4797eb00c:thoughts/shared/plans/slug-v2-subplans/11-bazel-compatible-cache-library.md`.
