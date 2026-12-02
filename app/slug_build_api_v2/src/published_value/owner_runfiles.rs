//! Audited immutable backing allocations owned by a configured function owner.
use std::mem::size_of;

use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;
use starlark_map::small_map::SmallMap;

use super::owner_file_stores::AuditedFileStore;
use super::*;

type Entries = Arc<[(ApparentRepoName, CanonicalRepoName)]>;
// Each mapping row includes the row and both repository names.
const VISITS_PER_ENTRY: usize = 3;

#[doc(hidden)]
#[derive(Debug, Default, allocative::Allocative)]
pub struct AuditedOwnerBackings {
    entries: Box<[Entries]>,
    files: Box<[AuditedFileStore]>,
    pub(in crate::published_value) visits: usize,
}

impl AuditedOwnerBackings {
    pub(super) fn runfiles_mappings(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.entries
            .iter()
            .map(|entries| (identity(entries), entries.len() * VISITS_PER_ENTRY))
    }

    pub(super) fn file_stores(&self) -> &[AuditedFileStore] {
        &self.files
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

    /// Transfer the exact charged mapping and file-store guards into an owner proof.
    #[doc(hidden)]
    pub fn finish_owner_backings(&mut self) -> Result<AuditedOwnerBackings, PublishedValueError> {
        if self.owner_runfiles_draft.finished {
            self.failed_budget = true;
            return Err(PublishedValueError::Invalid(
                "finished runfiles mapping draft",
            ));
        }
        let (files, file_visits) = self.finish_audited_file_stores()?;
        let count = self.owner_runfiles_draft.entries.len();
        self.charge_bytes(count * size_of::<Entries>())?;
        for _ in 0..count {
            self.charge_closure_visit()?;
        }
        let entries: Box<[Entries]> = std::mem::take(&mut self.owner_runfiles_draft.entries)
            .into_values()
            .collect();
        self.owner_runfiles_draft.finished = true;
        Ok(AuditedOwnerBackings {
            entries,
            files,
            visits: self.owner_runfiles_draft.visits + file_visits,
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
        let backings = draft.finish_owner_backings().unwrap();
        FunctionEvaluationOwner::new_configured_rule(
            Arc::new(Part {
                shape: PublicationShape::default(),
                parents: Vec::new(),
            }),
            Arc::new(Part {
                shape: draft.owner_draft_shape(),
                parents,
            }),
            backings,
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
    fn root_backing_reuse_does_not_reduce_incoming_owner_visits() {
        use crate::AnalysisArtifact;
        use crate::AnalysisDepset;
        use crate::DepsetOrder;

        let label = slug_identity_v2::CanonicalLabel::parse("@@//pkg:source").unwrap();
        let source_visits =
            super::super::row_backing_accounting::source_artifact_visits(&label) as usize;
        let file = AnalysisValue::artifact(AnalysisArtifact::Source(label));
        let mut draft = PublishedValueArenaBuilder::new();
        for _ in 0..2 {
            let files =
                AnalysisDepset::new(DepsetOrder::Default, vec![file.clone()], vec![]).unwrap();
            draft
                .audit_owner_native(&AnalysisValue::depset(files))
                .unwrap();
        }
        let backings = draft.finish_owner_backings().unwrap();
        let part = || {
            Arc::new(Part {
                shape: PublicationShape::default(),
                parents: Vec::new(),
            })
        };
        let parent =
            FunctionEvaluationOwner::new(FunctionOwnerDomain::BzlLoad, part(), part()).unwrap();
        let root = FunctionEvaluationOwner::new_configured_rule(
            part(),
            Arc::new(Part {
                shape: draft.owner_draft_shape(),
                parents: vec![parent],
            }),
            backings,
        )
        .unwrap();
        assert_eq!(
            root.retained_shape().visits + source_visits,
            root.intrinsic_shape().visits + 1
        );
    }

    #[test]
    fn closed_file_stores_share_across_owner_and_arena_routes() {
        use crate::AnalysisArtifact;
        use crate::AnalysisDepset;
        use crate::DepsetOrder;

        let files = || {
            AnalysisDepset::new(
                DepsetOrder::Default,
                vec![AnalysisValue::artifact(AnalysisArtifact::Source(
                    slug_identity_v2::CanonicalLabel::parse("@@//pkg:source").unwrap(),
                ))],
                vec![],
            )
            .unwrap()
        };
        let owner = |files: AnalysisDepset, parents| {
            let mut draft = PublishedValueArenaBuilder::new();
            draft
                .audit_owner_native(&AnalysisValue::depset(files))
                .unwrap();
            let backings = draft.finish_owner_backings().unwrap();
            FunctionEvaluationOwner::new_configured_rule(
                Arc::new(Part {
                    shape: PublicationShape::default(),
                    parents: Vec::new(),
                }),
                Arc::new(Part {
                    shape: draft.owner_draft_shape(),
                    parents,
                }),
                backings,
            )
            .unwrap()
        };
        let shared = files();
        let first = owner(shared.clone(), vec![]);
        let visits = first.backings().visits;
        let repeated = owner(shared.clone(), vec![first.clone()]);
        let distinct = owner(files(), vec![first.clone()]);
        assert_eq!(
            repeated.intrinsic_shape().visits,
            distinct.intrinsic_shape().visits
        );
        // Each owner still contributes its wrapper and stored reference.
        assert_eq!(
            distinct.retained_shape().visits - repeated.retained_shape().visits,
            visits
        );

        let file = shared.singleton_value().unwrap();
        let (_, label) = file.source_artifact_backing().unwrap();
        let source_visits =
            super::super::row_backing_accounting::source_artifact_visits(label) as usize;
        let install = |draft: &mut PublishedValueArenaBuilder, atom| {
            let id = draft.reserve().unwrap();
            draft.set_node(id, PublishedNode::Native(atom)).unwrap();
            draft
                .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
                .unwrap();
        };
        let finish = super::super::import_accounting::tests::finish;
        let mut producer = PublishedValueArenaBuilder::new();
        let atom = producer.depset_atom_borrowed(&shared).unwrap();
        install(&mut producer, atom);
        let atom = producer.native_atom_borrowed(file).unwrap();
        install(&mut producer, atom);
        let arena = finish(producer).unwrap();
        let raw = first.intrinsic_shape().visits + arena.0.local_shape.visits;
        for owner_first in [true, false] {
            let mut consumer = PublishedValueArenaBuilder::new();
            if owner_first {
                consumer.audit_owner_shape(&first).unwrap();
                consumer.import(arena.clone()).unwrap();
            } else {
                consumer.import(arena.clone()).unwrap();
                consumer.audit_owner_shape(&first).unwrap();
            }
            assert_eq!(
                consumer.checked_cached_visits(),
                Some(raw - visits - source_visits)
            );
        }

        let mut draft = PublishedValueArenaBuilder::new();
        draft.audit_owner_shape(&first).unwrap();
        let atom = draft.native_atom_borrowed(file).unwrap();
        install(&mut draft, atom);
        let local = finish(draft).unwrap();
        assert_eq!(
            local.shape().visits + source_visits,
            first.intrinsic_shape().visits + local.0.local_shape.visits
        );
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
