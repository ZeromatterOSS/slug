//! Complete borrowed owner inputs may import prior arenas; pure atom admission
//! remains closed and cannot retain these projected/current-arena wrappers.
use std::mem::size_of;

use compact_str::CompactString;
use starlark_map::small_map::SmallMap;

use super::*;
use crate::ProviderIdentity;

const ARC_HEADER_BYTES: usize = 2 * size_of::<usize>();

fn owned_text_bytes(text: &CompactString) -> usize {
    if text.is_heap_allocated() {
        text.capacity()
    } else {
        0
    }
}

fn projected_identity_bytes(identity: &ProviderIdentity) -> usize {
    match identity {
        ProviderIdentity::Builtin(name) => owned_text_bytes(name),
        ProviderIdentity::User(id) => id.retained_identity_bytes(),
    }
}

pub(super) fn provider(
    b: &mut PublishedValueArenaBuilder,
    p: &crate::ProviderOccurrence,
    depth: usize,
) -> Result<(), PublishedValueError> {
    b.charge_visit()?;
    b.observe_depth(depth)?;
    b.charge_bytes(std::mem::size_of::<crate::ProviderOccurrence>())?;
    if let Some(origin) = p.original_origin() {
        return b.with_owner_projection_origin(origin, |b| projected_provider(b, p, depth));
    }
    match p.identity() {
        ProviderIdentity::Builtin(n) => text(b, n)?,
        ProviderIdentity::User(id) => {
            text(b, id.source_label())?;
            text(b, id.exported_name())?;
        }
    }
    for (n, v) in p.fields() {
        text(b, n)?;
        super::audit(b, v, depth + 1)?;
    }
    if let Some(f) = p.files_to_run() {
        files_to_run(b, f, depth + 1)?;
    }
    Ok(())
}

fn projected_fields(
    b: &mut PublishedValueArenaBuilder,
    fields: &SmallMap<CompactString, AnalysisValue>,
    depth: usize,
) -> Result<(), PublishedValueError> {
    // Each child header already pays its own inline AnalysisValue handle.
    let backing = fields
        .retained_storage_bytes_upper_bound()
        .and_then(|bytes| bytes.checked_sub(fields.len().checked_mul(size_of::<AnalysisValue>())?));
    b.charge_bytes(backing.unwrap_or(usize::MAX))?;
    for (name, value) in fields {
        b.charge_bytes(owned_text_bytes(name))?;
        super::audit_projected_child(b, value, depth + 1)?;
    }
    Ok(())
}

fn projected_items<'a>(
    b: &mut PublishedValueArenaBuilder,
    items: impl IntoIterator<Item = &'a AnalysisValue>,
    depth: usize,
) -> Result<(), PublishedValueError> {
    b.charge_bytes(ARC_HEADER_BYTES)?;
    for value in items {
        super::audit_projected_child(b, value, depth + 1)?;
    }
    Ok(())
}

fn projected_provider(
    b: &mut PublishedValueArenaBuilder,
    provider: &crate::ProviderOccurrence,
    depth: usize,
) -> Result<(), PublishedValueError> {
    b.charge_bytes(projected_identity_bytes(provider.identity()))?;
    projected_fields(b, provider.fields(), depth)?;
    if let Some(files) = provider.files_to_run() {
        b.charge_bytes(ARC_HEADER_BYTES + size_of::<FilesToRunProvider>())?;
        if files.support.is_some() {
            // Support owns the fixed and inherited launch-channel Arc slices.
            b.charge_bytes(3 * ARC_HEADER_BYTES + size_of::<crate::RunfilesSupport>())?;
        }
        files_to_run(b, files, depth + 1)?;
    }
    Ok(())
}

/// The caller already admitted the origin and the AnalysisValue Arc bodies.
/// Charge the additional storage reachable through the actual Rust payload.
pub(super) fn projected(
    b: &mut PublishedValueArenaBuilder,
    value: &AnalysisValue,
    depth: usize,
) -> Result<(), PublishedValueError> {
    match value.kind() {
        AnalysisValueKind::List(values) | AnalysisValueKind::Tuple(values) => {
            projected_items(b, values, depth)
        }
        AnalysisValueKind::Dictionary(values) => projected_items(
            b,
            values.iter().flat_map(|(key, value)| [key, value]),
            depth,
        ),
        AnalysisValueKind::Struct(fields) => projected_fields(b, fields, depth),
        AnalysisValueKind::Provider(provider) => projected_provider(b, provider, depth),
        AnalysisValueKind::ConfiguredTarget(target) => {
            let providers = target.providers();
            b.charge_bytes(
                providers
                    .owner_projection_backing_bytes()
                    .unwrap_or(usize::MAX),
            )?;
            for (identity, _) in providers.iter() {
                b.producer_scratch().charge_visit()?;
                b.charge_bytes(projected_identity_bytes(identity))?;
            }
            configured_target(b, target, depth)
        }
        AnalysisValueKind::CcToolchainVariables(variables_value) => {
            variables(b, variables_value, depth, true)
        }
        AnalysisValueKind::Function(symbol) => {
            if let FunctionSymbolName::Exported(name) = symbol.name() {
                b.charge_bytes(ARC_HEADER_BYTES + name.len())?;
            }
            b.audit_owner_shape_at_depth(symbol.owner(), depth)
        }
        AnalysisValueKind::ProviderConstructor(symbol) => {
            b.charge_bytes(symbol.id.retained_identity_bytes())?;
            if let PublishedProviderSchema::List(names)
            | PublishedProviderSchema::Documented(names)
            | PublishedProviderSchema::Initialized(names) = &symbol.schema
            {
                b.charge_bytes(ARC_HEADER_BYTES + std::mem::size_of_val(names.as_ref()))?;
                for name in &**names {
                    b.producer_scratch().charge_visit()?;
                    b.charge_bytes(owned_text_bytes(name))?;
                }
            }
            Ok(())
        }
        AnalysisValueKind::RawProviderConstructor(symbol) => {
            b.charge_bytes(ARC_HEADER_BYTES + symbol.provider.retained_identity_bytes())
        }
        _ => audit(b, value, depth),
    }
}

pub(super) fn audit(
    b: &mut PublishedValueArenaBuilder,
    v: &AnalysisValue,
    depth: usize,
) -> Result<(), PublishedValueError> {
    match v.kind() {
        AnalysisValueKind::List(values) | AnalysisValueKind::Tuple(values) => {
            for v in values {
                super::audit(b, v, depth + 1)?;
            }
        }
        AnalysisValueKind::Dictionary(values) => {
            for (k, v) in values {
                super::audit(b, k, depth + 1)?;
                super::audit(b, v, depth + 1)?;
            }
        }
        AnalysisValueKind::Struct(values) => {
            for (n, v) in values {
                text(b, n)?;
                super::audit(b, v, depth + 1)?;
            }
        }
        AnalysisValueKind::Provider(p) => provider(b, p, depth + 1)?,
        AnalysisValueKind::ConfiguredTarget(t) => configured_target(b, t, depth)?,
        AnalysisValueKind::CcToolchainVariables(v) => variables(b, v, depth + 1, false)?,
        AnalysisValueKind::PackageSpecificationInfo(v) => package_groups(b, v, depth + 1)?,
        _ => return Err(PublishedValueError::Unsupported("unmodeled owner input")),
    }
    Ok(())
}
pub(super) fn configured_target(
    b: &mut PublishedValueArenaBuilder,
    target: &crate::ConfiguredTargetValue,
    depth: usize,
) -> Result<(), PublishedValueError> {
    if let Some(key) = target.identity().configured() {
        configured_key(b, key)?;
    } else {
        label(b, target.identity().label())?;
    }
    if let Some(alias) = target.identity().alias_label() {
        b.charge_bytes(crate::AnalysisTargetIdentity::alias_backing_bytes())?;
        label(b, alias)?;
    }
    if b.owner_audit {
        return b.audit_owner_provider_collection(target.providers(), depth + 1, false);
    }
    for (_, provider) in target.providers().iter() {
        provider_value(b, provider, depth + 1)?;
    }
    Ok(())
}
fn variables(
    b: &mut PublishedValueArenaBuilder,
    v: &crate::cc_variables::CcToolchainVariables,
    depth: usize,
    projected: bool,
) -> Result<(), PublishedValueError> {
    b.charge_visit()?;
    b.observe_depth(depth)?;
    b.charge_bytes(std::mem::size_of::<crate::cc_variables::CcVariablesModel>())?;
    if projected {
        b.charge_bytes(2 * ARC_HEADER_BYTES)?;
    }
    let audit_child: fn(&mut PublishedValueArenaBuilder, &AnalysisValue, usize) -> _ = if projected
    {
        super::audit_projected_child
    } else {
        super::audit
    };
    let m = v.model();
    if let Some(parent) = &m.parent {
        variables(b, parent, depth + 1, projected)?;
    }
    for (n, v) in &m.locals {
        let bytes = if projected {
            owned_text_bytes(n)
        } else {
            n.len()
        };
        text_storage(b, bytes)?;
        audit_child(b, v, depth + 1)?;
    }
    for (n, c) in &m.cache {
        let bytes = if projected {
            owned_text_bytes(n)
        } else {
            n.len()
        };
        text_storage(b, bytes)?;
        if projected {
            let cell = size_of::<crate::cc_variables::CcVariableCacheEntry<AnalysisValue>>();
            let inline_value = matches!(c, crate::cc_variables::CcVariableCacheEntry::Value(_));
            b.charge_bytes(cell - usize::from(inline_value) * size_of::<AnalysisValue>())?;
        }
        for v in c.values() {
            audit_child(b, v, depth + 1)?;
        }
        if let crate::cc_variables::CcVariableCacheEntry::Error(e) = c {
            if projected {
                b.charge_bytes(owned_text_bytes(e))?;
            } else {
                text(b, e)?;
            }
        }
    }
    Ok(())
}
pub(super) fn package_groups(
    b: &mut PublishedValueArenaBuilder,
    v: &crate::PackageSpecificationInfo,
    depth: usize,
) -> Result<(), PublishedValueError> {
    depset::inspect(b, v.groups(), depth, |b, g, _| {
        charge_package_group_storage(b, package_group_storage_bytes(g))?;
        for p in g
            .exact_positive()
            .iter()
            .chain(g.subtree_positive())
            .chain(g.exact_negative().iter())
            .chain(g.subtree_negative())
        {
            text(b, p.repo().as_str())?;
            package_path(b, p.package())?;
        }
        Ok(())
    })
}

pub(super) fn charge_package_group_storage(
    b: &mut PublishedValueArenaBuilder,
    bytes: Option<usize>,
) -> Result<(), PublishedValueError> {
    // An unrepresentable forecast follows the same poisoning path as an
    // ordinary byte-budget refusal, including strict native admission.
    b.charge_storage(crate::DepsetStorageCharge {
        nodes: 0,
        edges: 4,
        visits: 1,
        bytes: bytes.unwrap_or(usize::MAX),
    })
}

pub(super) fn package_subtree_storage_bytes(len: usize) -> Option<usize> {
    (2 * std::mem::size_of::<usize>())
        .checked_add(len.checked_mul(std::mem::size_of::<slug_identity_v2::PackageIdentifier>())?)
}

/// Includes the group Arc, both actual set backings and both subtree Arc slices.
/// Inline package identifiers are paid here; their owned text is audited above.
fn package_group_storage_bytes(g: &crate::PackageGroupContents) -> Option<usize> {
    let arc_header = 2 * std::mem::size_of::<usize>();
    let mut bytes = std::mem::size_of::<crate::PackageGroupContents>().checked_add(arc_header)?;
    for set in [g.exact_positive(), g.exact_negative()] {
        bytes = bytes.checked_add(set.retained_storage_bytes_upper_bound()?)?;
    }
    for slice in [g.subtree_positive(), g.subtree_negative()] {
        bytes = bytes.checked_add(package_subtree_storage_bytes(slice.len())?)?;
    }
    Some(bytes)
}
