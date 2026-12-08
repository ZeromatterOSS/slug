//! One complete fixed identity prefix, then independent immutable mapping records.
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;

use super::*;

fn prefix(identity: &BzlModuleIdentity) -> anyhow::Result<PublicationShape> {
    let mapping_id = identity.label.mapping_id();
    let bytes = (std::mem::size_of::<BzlModuleIdentity>() + 2 * std::mem::size_of::<usize>())
        .saturating_add(identity.label.retained_text_bytes())
        .saturating_add(
            identity
                .source
                .retained_text_bytes()
                .unwrap_or(usize::MAX)
                .saturating_mul(2),
        );
    // The fixed prefix is one work record and keeps each label text owner
    // and the complete physical origin in its storage forecast.
    let shape = fact(bytes, 5 + usize::from(mapping_id.is_some()), 2);
    check_shape(shape)?;
    Ok(shape)
}

fn append_entry(
    shape: &mut PublicationShape,
    apparent: &ApparentRepoName,
    canonical: &CanonicalRepoName,
) -> anyhow::Result<()> {
    let bytes = std::mem::size_of::<(ApparentRepoName, CanonicalRepoName)>()
        .saturating_add(apparent.retained_capacity_bytes())
        .saturating_add(canonical.retained_capacity_bytes());
    // A dynamic entry is separately checked before the next entry is touched.
    // The pair and both strings remain complete; the relative depth is three.
    add_shape(shape, fact(bytes, 2, 3), 0)
}

pub(super) fn shape(identity: &BzlModuleIdentity) -> anyhow::Result<PublicationShape> {
    let mut shape = prefix(identity)?;
    for (apparent, canonical) in &*identity.repository_mapping {
        append_entry(&mut shape, apparent, canonical)?;
    }
    Ok(shape)
}

#[cfg(test)]
#[path = "identity_record_tests.rs"]
mod tests;
