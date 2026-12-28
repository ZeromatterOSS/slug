# Native Solib construction and consumption

Consult only if a production graph contains `SolibSymlink`. Preserve the
generated regular-File constructor. Defer any broader execution until a
requested output, runfiles entry or actual input edge requires it.

## Demand and provenance

[WP755](solib-demand.json) found two declarations for
`@@rules_rust+//ffi/cc/allocator_library:cc_allocator_library` in target
and exec configurations. Both call `dynamic_library_symlink` with both
flags false. [WP757](solib-consumption.json) found the backing producers
but no direct declared or scheduling consumer under its recorded filters.
This leaves runfiles, default outputs and other configurations undecided.
[WP916](wp916-solib-aquery-2026-10-06.json) accepts bounded Aquery text
for the generated ordinary File. Preserve that projection. It does not
demonstrate execution or support for source, constant or tree inputs.

## Bazel construction contract

Use the [original source inventory](https://github.com/ZeromatterOSS/slug/blob/4797eb00cf098471f2690825b6cf4707ee71b863/thoughts/shared/plans/slug-v2-subplans/solib-construction-inventory.md#bazel-construction-contract)
for Bazel 9.2 anchors. Check `StarlarkCcCommonTest` for default, custom and
long names, `CcLibraryConfiguredTargetTest` for duplicates and transitions
and `CcBinaryThinLtoTest` for the input edge. Pin the actual option set.
The Slug-native path projection omits unowned Bazel ST history.

## Slug owners and missing prerequisites

1. Reproduce the selected configured owner and configuration, generated
   library and actual consumers. Trace target and exec separately. Check
   requested outputs, manifests and runfiles even if the action input
   filter is empty. Record an explicit scoped negative if no demand exists.
2. For construction, start in `app/slug_build_api_v2/src/actions/solib_symlink.rs`,
   `tests/actions.rs` in that crate and the Analysis rules_cc bridge.
   Check identical sharing, conflicting generators, repository-sensitive
   escaping, placement under the bin root and configuration A/B/A.
   True flags, tree/source inputs and custom or runtime constructors
   require independent evidence.
3. If an output is consumed, first demonstrate the refusal in
   `actions/reapi_projection.rs` and the corresponding Core prerequisite.
   Preserve it until [Analysis](06-analysis-toolchains-and-actions.md),
   [Aquery](08-ruleset-and-command-conformance.md) and
   [execution](07-reapi-native-execution.md) agree on the same action.
   Require cold and restored backing, link text, modes and usability after
   process exit. A regular alias proof cannot discharge this gate.
   Track an exact Bazel ActionKey separately.

No progress on full C++ rule evaluation follows from this constructor alone.
