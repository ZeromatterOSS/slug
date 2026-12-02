//! Audited mapping allocations owned by a configured function owner.
use std::mem::size_of;

use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;
use starlark_map::small_map::SmallMap;

use super::*;

type Entries = Arc<[(ApparentRepoName, CanonicalRepoName)]>;
// Each mapping row includes the row and both repository names.
const VISITS_PER_ENTRY: usize = 3;

#[doc(hidden)]
#[derive(Debug, Default, allocative::Allocative)]
pub struct AuditedOwnerRunfiles {
    entries: Box<[Entries]>,
    pub(in crate::published_value) visits: usize,
}

impl AuditedOwnerRunfiles {
    pub(super) fn backings(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.entries
            .iter()
            .map(|entries| (identity(entries), entries.len() * VISITS_PER_ENTRY))
    }
}

#[derive(Debug, Default)]
pub(super) struct OwnerRunfilesDraft {
    entries: SmallMap<usize, Entries>,
    visits: usize,
    finished: bool,
    pub(super) scratch_bytes: usize,
}

fn identity(entries: &Entries) -> usize {
    Arc::as_ptr(entries).cast::<()>() as usize
}

impl PublishedValueArenaBuilder {
    /// Audit the mapping array before retaining its guard. Callers pay the
    /// enclosing package and mapping reference records.
    #[doc(hidden)]
    pub fn audit_owner_runfiles_mapping(
        &mut self,
        mapping: &crate::RunfilesRepositoryMapping,
    ) -> Result<(), PublishedValueError> {
        if self.owner_runfiles_draft.finished {
            self.failed_budget = true;
            return Err(PublishedValueError::Invalid(
                "finished runfiles mapping draft",
            ));
        }
        self.charge_closure_visit()?;
        let entries = mapping.entries_owner();
        let key = identity(entries);
        if let Some(existing) = self.owner_runfiles_draft.entries.get(&key) {
            debug_assert!(Arc::ptr_eq(existing, entries));
            return Ok(());
        }
        self.charge_visit()?;
        self.charge_bytes(2 * size_of::<usize>())?;
        for (apparent, canonical) in entries.iter() {
            for _ in 0..VISITS_PER_ENTRY {
                self.charge_visit()?;
            }
            self.charge_owner_edge()?;
            self.charge_bytes(
                size_of::<usize>()
                    + size_of::<(ApparentRepoName, CanonicalRepoName)>()
                    + apparent.retained_capacity_bytes()
                    + canonical.retained_capacity_bytes(),
            )?;
        }
        self.charge_closure_visit()?;
        let count = self.owner_runfiles_draft.entries.len() + 1;
        // Bound growth of the ordered storage and its optional hash index,
        // including overlapping old/new allocations.
        let required = 8 * count.max(4) * (size_of::<(usize, Entries)>() + 24)
            + size_of::<OwnerRunfilesDraft>();
        let growth = required - self.owner_runfiles_draft.scratch_bytes;
        self.producer_scratch().charge_bytes(growth)?;
        self.owner_runfiles_draft.scratch_bytes = required;
        self.owner_runfiles_draft
            .entries
            .insert(key, entries.clone());
        self.owner_runfiles_draft.visits += entries.len() * VISITS_PER_ENTRY;
        Ok(())
    }

    /// Transfer the exact charged mapping guards into an owner proof.
    #[doc(hidden)]
    pub fn finish_owner_runfiles(&mut self) -> Result<AuditedOwnerRunfiles, PublishedValueError> {
        if self.owner_runfiles_draft.finished {
            self.failed_budget = true;
            return Err(PublishedValueError::Invalid(
                "finished runfiles mapping draft",
            ));
        }
        let count = self.owner_runfiles_draft.entries.len();
        self.charge_bytes(count * size_of::<Entries>())?;
        for _ in 0..count {
            self.charge_closure_visit()?;
        }
        let entries: Box<[Entries]> = std::mem::take(&mut self.owner_runfiles_draft.entries)
            .into_values()
            .collect();
        self.owner_runfiles_draft.finished = true;
        Ok(AuditedOwnerRunfiles {
            entries,
            visits: self.owner_runfiles_draft.visits,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunfilesRepositoryMapping;

    #[derive(Debug, allocative::Allocative)]
    struct Part {
        shape: PublicationShape,
        parents: Vec<FunctionEvaluationOwner>,
    }

    impl StructuralFunctionOwnerPart for Part {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
            other.as_any().is::<Part>()
        }
        fn hash_part(&self, _: &mut dyn std::hash::Hasher) {}
        fn retained_bytes(&self) -> usize {
            self.shape.bytes
        }
        fn retained_shape(&self) -> PublicationShape {
            self.shape
        }
        fn retained_owners(&self) -> &[FunctionEvaluationOwner] {
            &self.parents
        }
    }

    fn owner(entries: Entries, parents: Vec<FunctionEvaluationOwner>) -> FunctionEvaluationOwner {
        let mut draft = PublishedValueArenaBuilder::new();
        draft
            .audit_owner_runfiles_mapping(&RunfilesRepositoryMapping::new(entries, None))
            .unwrap();
        let runfiles = draft.finish_owner_runfiles().unwrap();
        FunctionEvaluationOwner::new_configured_rule(
            Arc::new(Part {
                shape: PublicationShape::default(),
                parents: Vec::new(),
            }),
            Arc::new(Part {
                shape: draft.owner_draft_shape(),
                parents,
            }),
            runfiles,
        )
        .unwrap()
    }

    fn entries() -> Entries {
        Arc::from([(
            ApparentRepoName::new("dependency").unwrap(),
            CanonicalRepoName::new("dependency+").unwrap(),
        )])
    }

    #[test]
    fn configured_owners_share_exact_mapping_rows_across_their_closure() {
        let shared = entries();
        let first = owner(shared.clone(), Vec::new());
        let second = owner(shared.clone(), Vec::new());
        let separate = owner(entries(), Vec::new());
        let repeated = owner(shared.clone(), vec![first.clone(), second.clone()]);
        let distinct = owner(shared, vec![first.clone(), separate]);
        assert_eq!(
            repeated.intrinsic_shape().visits,
            distinct.intrinsic_shape().visits
        );
        assert_eq!(
            distinct.retained_shape().visits - repeated.retained_shape().visits,
            VISITS_PER_ENTRY
        );

        let mut consumer = PublishedValueArenaBuilder::new();
        consumer.audit_owner_shape(&first).unwrap();
        consumer.audit_owner_shape(&second).unwrap();
        assert_eq!(
            consumer.cached_owner_visits(),
            Some(
                first.intrinsic_shape().visits + second.intrinsic_shape().visits - VISITS_PER_ENTRY
            )
        );
    }
}
