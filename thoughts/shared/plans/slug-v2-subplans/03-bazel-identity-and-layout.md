# Stage 3 · Labels and artifact coordinates

Use this reference for identity or path changes selected by the
[current packet](current-packet.md). Labels have pinned Bazel behavior on
the tested grammar. Configuration and output projections remain Slug-native.
Exact Bazel configuration and output bytes are deferred to M9.

## Resolve before comparing

[slug_identity_v2](../../../../app/slug_identity_v2/src) owns the grammar.

- In `label.rs`, `repo_mapping.rs` and `pattern.rs`, distinguish a package
  context, option context and target pattern. Resolve apparent `@name`
  through the defining repository's mapping. Preserve literal `@@name`,
  the main repository, invisible aliases and explicit empty names according
  to the selected grammar. Do not infer a generated repository from its
  module name. A DICE lookup starting from an apparent spelling must track
  the mapping used to resolve it.
- Centralize package and target validation in `package.rs`. For target
  names, preserve Bazel's exceptional `.` and trailing `/.` normalization.
  Reject invalid separators, controls and traversal before constructing a
  canonical label. Check pinned Bazel `LabelValidator.validateTargetName`
  and `LabelParser.validateAndProcessTargetName` for a grammar change.
- Keep display, natural ordering and `serialization.rs` distinct. A display
  change cannot silently change key equality, mapping provenance or persisted
  bytes. `layout.rs::BazelLayout` describes filesystem locations. A spelling
  alone confers no access to a workspace or a materialized repository.

## Coherent artifact roots (WP766)

[Build API](../../../../app/slug_build_api_v2/src/artifact_root.rs) owns
`AnalysisArtifactRoot`. Source roots retain the canonical repository with
an empty displayed root path. Workspace status has its own root. A derived
bin root retains the full `SlugConfiguration` independently of the action
owner. Its path is `bazel-out/slugcfg-v2-<hex>/bin`, with `-exec` appended
to the configuration component for the typed Exec role. HostLike and
NoConfig cannot own these outputs.

| Consumer | Coordinate |
|---|---|
| Ordinary declarations | `repository_relative_output_path` produces `pkg/file` or `external/<canonical-repo>/pkg/file` within the bin root. Solib uses its explicit bin-relative layout. |
| `actions/spec.rs::ActionOutput` | Construct from a derived root and a relative path. Equality includes root, path, kind and metadata. Keep the producing owner on the derived artifact. |
| `analysis_value.rs` | `File.path` uses the exec path. For derived `short_path`, remove the root and map an actual leading `external/` to `../`. Use source repository identity for source files. |
| `slug_reapi_v2/src/source_spawn.rs` and `requested_build.rs` | Declare and reconcile full exec paths. Preserve authored argv and parameter bytes. |
| `slug_core_v2/src/runtime/action_output_staging.rs` | Address leaves under the validated configured root with `root_relative_path()`. Apply the prefix only once, including runfiles links. |

Keep output conflicts on the complete rooted coordinate. Reject mismatched
action roots and unequal configurations sharing a projection before
publication, including when reopening an existing on-disk claim.

## When a path claim needs more evidence

1. Start with `slug_identity_v2` integration tests `label_roundtrip`,
   `pattern` and `layout`. For mapping changes, exercise two mappings of
   the same spelling and restoration in one DICE graph.
2. For derived outputs check `slug_build_api_v2`'s
   `output_roots_are_independent_of_owner_and_preserve_coordinates` and
   Core's `configured_output.rs` tests for collision and restoration.
   Follow the changed path through the actual producer, remote command,
   selected output and cleared-output replay.
3. The [labels-and-output-paths fixture](../../../../tests/v2_oracle/fixtures/labels-and-output-paths/fixture.toml)
   still has an empty `generated: false` oracle. Before using it for a new
   parity claim, check existing coverage, add only missing source, derived,
   tree, external or runfiles discriminators, then follow
   [Stage 1](01-compliance-oracle-harness.md#fixture-provenance-contract).
   Compare structural coordinates separately from exact byte claims.

Sibling repository layout, split genfiles, alternative output configurations
and execution-time path mapping require their own consumer evidence before
expanding the admitted layout.
