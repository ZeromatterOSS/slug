//! Complete native source validation with one constructor-local mapping scan.
//! Full fact/byte volumes remain per occurrence; only actual row reads reuse a
//! borrowed immutable allocation guard. The caller prepays this entire memo.
use std::collections::hash_map::Entry;
use std::hash::Hash;
use std::hash::Hasher;
use std::mem::align_of;
use std::mem::size_of;

use super::*;
use crate::published_value::PublishedValueError;

type Mapping = Arc<[(ApparentRepoName, CanonicalRepoName)]>;
// The key borrows a guard from Data for the entire memo lifetime.
// Equality checks the allocation during the table probe.
struct MappingKey<'a>(&'a Mapping);

impl PartialEq for MappingKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(self.0, other.0)
    }
}

impl Eq for MappingKey<'_> {}

impl Hash for MappingKey<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(self.0).cast::<()>().hash(state);
    }
}

struct Memo<'a> {
    volumes: fxhash::FxHashMap<MappingKey<'a>, usize>,
    bound: usize,
    slot: usize,
    backings: MappingBackings,
}

pub(super) fn scratch_bytes(bound: usize) -> Result<usize, PublishedValueError> {
    if bound == 0 || bound > CALLABLE_GRAPH_NODE_LIMIT {
        return Err(PublishedValueError::Limit("source audit entries"));
    }
    // Full header, actual borrowed entry layout, table minimum/control and
    // alignment, conservative old/new coexistence, plus move temporary. This
    // maximum is paid at begin, before the first output Data clone.
    let cell = size_of::<(MappingKey<'_>, usize)>()
        .checked_add(16)
        .and_then(|n| n.checked_add(align_of::<(MappingKey<'_>, usize)>()));
    bound
        .max(4)
        .checked_mul(8)
        .and_then(|n| cell.and_then(|cell| n.checked_mul(cell)))
        .and_then(|n| n.checked_add(size_of::<Memo<'_>>()))
        .and_then(|n| n.checked_add(size_of::<(MappingKey<'_>, usize)>()))
        .ok_or(PublishedValueError::Limit("source audit bytes"))
}
pub(super) fn identities(
    data: &CallableSourceAuthorityData,
) -> impl Iterator<Item = &CallableModuleIdentity> {
    std::iter::once(&data.root)
        .chain(data.direct_children.iter())
        .chain(data.environment_bindings.iter().map(|b| &b.module))
        .chain(data.reachable.iter().map(|s| &s.identity))
}
fn add(total: &mut usize, value: usize) -> Result<(), PublishedValueError> {
    *total = total
        .checked_add(value)
        .ok_or(PublishedValueError::Limit("source bytes"))?;
    Ok(())
}
impl<'a> Memo<'a> {
    fn module(
        &mut self,
        module: &'a CallableModuleIdentity,
        charge: &mut impl FnMut() -> Result<(), PublishedValueError>,
    ) -> Result<usize, PublishedValueError> {
        charge()?;
        let mut bytes = CallableSourceAuthority::module_prefix_bytes(module);
        charge()?;
        let mapping = &module.repository_mapping;
        if self.slot >= self.bound {
            return Err(PublishedValueError::Invalid("source audit capacity"));
        }
        // All possible insertions fit the capacity prepaid by the caller.
        // Reuse the vacant bucket after paying for the mapping rows.
        debug_assert!(self.volumes.len() <= self.slot && self.slot < self.volumes.capacity());
        let (volume, repeated) = match self.volumes.entry(MappingKey(mapping)) {
            Entry::Occupied(entry) => (*entry.get(), true),
            Entry::Vacant(entry) => {
                let mut volume = 2 * size_of::<usize>();
                for (apparent, canonical) in &**mapping {
                    charge()?;
                    add(
                        &mut volume,
                        CallableSourceAuthority::mapping_entry_storage_bytes(apparent, canonical),
                    )?;
                }
                entry.insert(volume);
                (volume, false)
            }
        };
        self.backings.record(self.slot, mapping.len(), repeated);
        self.slot += 1;
        add(&mut bytes, volume)?;
        Ok(bytes)
    }
}

pub(super) fn prepare(
    data: CallableSourceAuthorityData,
    bound: usize,
    charge: impl FnMut() -> Result<(), PublishedValueError>,
) -> Result<PreparedCallableSourceAuthority, PublishedValueError> {
    let audit = prepare_borrowed((&data).into(), bound, charge)?;
    let PreparedCallableSourceAuthority {
        fact_count,
        bytes,
        mapping_backings,
        ..
    } = audit;
    Ok(PreparedCallableSourceAuthority {
        data,
        fact_count,
        bytes,
        mapping_backings,
    })
}

pub(super) fn prepare_borrowed<'a>(
    data: CallableSourceAuthorityInputs<'a>,
    bound: usize,
    mut charge: impl FnMut() -> Result<(), PublishedValueError>,
) -> Result<PreparedCallableSourceAuthority<CallableSourceAuthorityInputs<'a>>, PublishedValueError>
{
    charge()?;
    let bindings = data.bindings();
    if data.direct_children.len() > CALLABLE_GRAPH_NODE_LIMIT
        || bindings.len() > CALLABLE_GRAPH_NODE_LIMIT
        || data.reachable.len() > CALLABLE_GRAPH_NODE_LIMIT
    {
        return Err(PublishedValueError::Limit("source facts"));
    }
    let count = 1usize
        .checked_add(data.direct_children.len())
        .and_then(|n| n.checked_add(bindings.len()))
        .and_then(|n| n.checked_add(data.reachable.len()))
        .filter(|n| bound != 0 && bound <= CALLABLE_GRAPH_NODE_LIMIT && *n <= bound)
        .ok_or(PublishedValueError::Invalid(
            "source authority identity bound",
        ))?;
    let mut facts = bindings.len() * 2;
    let modules = std::iter::once(data.root)
        .chain(data.direct_children.iter())
        .chain(bindings.iter().map(|binding| &binding.module))
        .chain(data.reachable.iter().map(|source| &source.identity));
    for module in modules {
        charge()?;
        facts = facts
            .checked_add(1)
            .and_then(|n| n.checked_add(module.repository_mapping.len()))
            .ok_or(PublishedValueError::Limit("source facts"))?;
    }
    charge()?;
    if facts > CALLABLE_GRAPH_NODE_LIMIT {
        return Err(PublishedValueError::Limit("source facts"));
    }
    debug_assert!(count <= bound);
    let (bytes, mapping_backings) = {
        // The length-only full-F pass must precede allocation/row scans, just
        // as ordinary new rejects source facts before source bytes.
        let mut memo = Memo {
            volumes: fxhash::FxHashMap::with_capacity_and_hasher(bound, Default::default()),
            bound,
            slot: 0,
            backings: MappingBackings::new(count),
        };
        let mut bytes = memo.module(data.root, &mut charge)?;
        for module in data.direct_children.iter() {
            add(&mut bytes, memo.module(module, &mut charge)?)?;
        }
        for binding in bindings {
            charge()?;
            let global = binding.global.capacity();
            charge()?;
            let export = binding.export.capacity();
            add(&mut bytes, memo.module(&binding.module, &mut charge)?)?;
            add(
                &mut bytes,
                size_of::<CallableEnvironmentBinding>() - size_of::<CallableModuleIdentity>(),
            )?;
            add(&mut bytes, global)?;
            add(&mut bytes, export)?;
        }
        for source in data.reachable.iter() {
            add(&mut bytes, memo.module(&source.identity, &mut charge)?)?;
            add(
                &mut bytes,
                size_of::<CallableModuleSource>() - size_of::<CallableModuleIdentity>(),
            )?;
        }
        add(
            &mut bytes,
            size_of::<CallableSourceAuthorityData>() - size_of::<CallableModuleIdentity>(),
        )?;
        add(
            &mut bytes,
            CallableSourceAuthority::storage_overhead_bytes(),
        )?;
        add(&mut bytes, 6 * size_of::<usize>())?;
        add(
            &mut bytes,
            CallableSourceAuthority::mapping_backing_index_bytes(count),
        )?;
        (bytes, memo.backings)
        // The borrowed guard table drops before the audited tables are shared.
    };
    charge()?;
    if bytes > CALLABLE_GRAPH_BYTE_LIMIT {
        return Err(PublishedValueError::Limit("source bytes"));
    }
    Ok(PreparedCallableSourceAuthority {
        data,
        fact_count: facts,
        bytes,
        mapping_backings,
    })
}

#[cfg(test)]
#[path = "source_audit/tests.rs"]
mod tests;
