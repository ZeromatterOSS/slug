//! Complete borrowed conversion admission before allocating source authorities.
use std::mem::size_of;

use super::*;

mod mapping_audit;
pub(super) use mapping_audit::MappingAudits;
use mapping_audit::MappingPlan;

fn add(total: &mut usize, bytes: usize) -> Result<(), String> {
    *total = total
        .checked_add(bytes)
        .ok_or("Args source conversion byte overflow")?;
    Ok(())
}

fn array<T>(count: usize) -> Result<usize, String> {
    count
        .checked_mul(size_of::<T>())
        .and_then(|bytes| bytes.checked_add(2 * size_of::<usize>()))
        .ok_or_else(|| "Args source conversion array overflow".into())
}

fn identity_bound(manifest: SourceManifest<'_>) -> Result<usize, String> {
    1usize
        .checked_add(manifest.direct_children().len())
        .and_then(|n| n.checked_add(manifest.environment_bindings().map_or(0, |rows| rows.len())))
        .and_then(|n| n.checked_add(manifest.reachable().len()))
        .filter(|n| *n <= slug_build_api_v2::callable_graph::CALLABLE_GRAPH_NODE_LIMIT)
        .ok_or_else(|| "Args source identity bound".to_owned())
}

fn identity_bytes<'a>(
    identity: &'a BzlModuleIdentity,
    audits: &MappingAudits,
    plan: &mut MappingPlan<'a>,
    builder: &mut PublishedValueArenaBuilder,
    remaining: &mut usize,
) -> Result<usize, String> {
    step(builder, remaining)?;
    let label = &identity.label;
    let mut bytes = identity
        .source
        .retained_text_bytes()
        .ok_or("Args source origin byte overflow")?;
    for length in [
        label.package().repo().as_str().len(),
        label.package().package().retained_capacity_bytes(),
        label.target().as_str().len(),
        label.mapping_id().map_or(0, |id| id.as_str().len()),
    ] {
        add(&mut bytes, length)?;
    }
    // The complete old bound remains in EVERY identity's output forecast.
    add(
        &mut bytes,
        plan.mapping_bytes(&identity.repository_mapping, audits, builder, remaining)?,
    )?;
    Ok(bytes)
}

fn forecast_manifest<'a>(
    manifest: SourceManifest<'a>,
    audits: &MappingAudits,
    builder: &mut PublishedValueArenaBuilder,
    remaining: &mut usize,
) -> Result<MappingPlan<'a>, String> {
    use slug_build_api_v2::callable_graph::CALLABLE_GRAPH_NODE_LIMIT;
    audits.check()?;
    let mut plan = MappingPlan::new(builder)?;
    if manifest.reachable().len() > CALLABLE_GRAPH_NODE_LIMIT
        || manifest.direct_children().len() > CALLABLE_GRAPH_NODE_LIMIT
    {
        return Err("Args source closure fact limit".into());
    }
    let bindings = manifest.environment_bindings().map_or(&[][..], Arc::as_ref);
    if bindings.len() > CALLABLE_GRAPH_NODE_LIMIT {
        return Err("Args environment source fact limit".into());
    }
    // The inline root and all three arrays/Arc controls are forecast in full.
    let mut bytes = size_of::<CallableSourceAuthorityData>()
        + CallableSourceAuthority::storage_overhead_bytes();
    add(
        &mut bytes,
        CallableSourceAuthority::mapping_backing_index_bytes(identity_bound(manifest)?),
    )?;
    add(
        &mut bytes,
        array::<CallableModuleIdentity>(manifest.direct_children().len())?,
    )?;
    add(
        &mut bytes,
        array::<CallableModuleSource>(manifest.reachable().len())?,
    )?;
    add(
        &mut bytes,
        array::<CallableEnvironmentBinding>(bindings.len())?,
    )?;
    add(
        &mut bytes,
        identity_bytes(manifest.root(), audits, &mut plan, builder, remaining)?,
    )?;
    for child in manifest.direct_children().iter() {
        add(
            &mut bytes,
            identity_bytes(child, audits, &mut plan, builder, remaining)?,
        )?;
    }
    for binding in bindings {
        step(builder, remaining)?;
        step(builder, remaining)?;
        add(&mut bytes, binding.global.capacity())?;
        add(&mut bytes, binding.export.capacity())?;
        add(
            &mut bytes,
            identity_bytes(&binding.module, audits, &mut plan, builder, remaining)?,
        )?;
    }
    for source in manifest.reachable().iter() {
        add(
            &mut bytes,
            identity_bytes(&source.identity, audits, &mut plan, builder, remaining)?,
        )?;
    }
    plan.output_bytes = bytes;
    Ok(plan)
}

#[cfg(test)]
pub(super) fn convert(
    manifest: &BzlLoadManifest,
    audits: &mut MappingAudits,
    builder: &mut PublishedValueArenaBuilder,
    remaining: &mut usize,
) -> Result<CallableSourceAuthority, String> {
    convert_manifest(SourceManifest::Raw(manifest), audits, builder, remaining)
}
#[cfg(test)]
fn forecast<'a>(
    manifest: &'a BzlLoadManifest,
    audits: &MappingAudits,
    builder: &mut PublishedValueArenaBuilder,
    remaining: &mut usize,
) -> Result<MappingPlan<'a>, String> {
    forecast_manifest(SourceManifest::Raw(manifest), audits, builder, remaining)
}
pub(super) fn convert_manifest(
    manifest: SourceManifest<'_>,
    audits: &mut MappingAudits,
    builder: &mut PublishedValueArenaBuilder,
    remaining: &mut usize,
) -> Result<CallableSourceAuthority, String> {
    let result = convert_inner(manifest, audits, builder, remaining);
    if result.is_err() {
        audits.fail();
        let _ = builder.charge_bytes(usize::MAX);
    }
    result
}

fn convert_inner(
    manifest: SourceManifest<'_>,
    audits: &mut MappingAudits,
    builder: &mut PublishedValueArenaBuilder,
    remaining: &mut usize,
) -> Result<CallableSourceAuthority, String> {
    audits.admit_header(builder)?;
    let plan = forecast_manifest(manifest, audits, builder, remaining)?;
    let (credit, preparation) =
        plan.admit(audits, builder, remaining, identity_bound(manifest)?)?;
    plan.commit(audits, credit);
    preparation
        .finish(CallableSourceAuthorityData {
            root: manifest.root().clone(),
            direct_children: manifest.direct_children().clone(),
            environment_bindings: manifest.environment_bindings().cloned().unwrap_or_default(),
            reachable: manifest.reachable().clone(),
            fingerprint: *manifest.fingerprint(),
        })
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests;
