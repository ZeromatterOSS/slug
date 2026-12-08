//! Transfer an actual module's borrowed source tables into publication.
use slug_build_api_v2::callable_graph::CallableSourceAuthorityInputs;

use super::*;

#[cfg(test)]
pub(super) fn convert(
    manifest: &BzlLoadManifest,
    builder: &mut PublishedValueArenaBuilder,
    remaining: &mut usize,
) -> Result<CallableSourceAuthority, String> {
    convert_manifest(SourceManifest::Raw(manifest), builder, remaining)
}

pub(super) fn convert_manifest(
    manifest: SourceManifest<'_>,
    builder: &mut PublishedValueArenaBuilder,
    remaining: &mut usize,
) -> Result<CallableSourceAuthority, String> {
    step(builder, remaining)?;
    builder
        .publish_source_authority(CallableSourceAuthorityInputs {
            root: manifest.root(),
            direct_children: manifest.direct_children(),
            environment_bindings: manifest.environment_bindings(),
            reachable: manifest.reachable(),
            fingerprint: manifest.fingerprint(),
        })
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests;
