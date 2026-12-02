//! Audited immutable backing allocations owned by a configured function owner.
use std::mem::size_of;

use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;
use starlark_map::small_map::SmallMap;

use super::owner_file_stores::AuditedFileStore;
use super::*;
use crate::DepsetStorageEvent;
use crate::DepsetStorageVisitError;
use crate::DepsetStorageVisitSet;
use crate::RunfilesPackageDepset;
use crate::RunfilesPackageMetadata;
use crate::RunfilesRepositoryMapping;
use crate::depset::AccountedStorageEvent;

type Entries = Arc<[(ApparentRepoName, CanonicalRepoName)]>;
// Each mapping row includes the row and both repository names.
const VISITS_PER_ENTRY: usize = 3;
// Package row, repository name, package path, and mapping header.
const PACKAGE_VISITS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RunfilesBackingKey {
    Entries(usize),
    Package(usize),
}

#[derive(Debug, allocative::Allocative)]
enum RunfilesBacking {
    Entries(Entries),
    Package(Arc<RunfilesPackageMetadata>),
}

impl RunfilesBacking {
    fn certificate(&self) -> (RunfilesBackingKey, usize) {
        match self {
            Self::Entries(entries) => (entry_key(entries), entries.len() * VISITS_PER_ENTRY),
            Self::Package(package) => (
                package_key(package),
                PACKAGE_VISITS + usize::from(package.mapping().compact_group().is_some()),
            ),
        }
    }
}

#[doc(hidden)]
#[derive(Debug, Default, allocative::Allocative)]
pub struct AuditedOwnerBackings {
    runfiles: Box<[RunfilesBacking]>,
    files: Box<[AuditedFileStore]>,
    pub(in crate::published_value) visits: usize,
}

impl AuditedOwnerBackings {
    pub(super) fn runfiles(&self) -> impl Iterator<Item = (RunfilesBackingKey, usize)> + '_ {
        self.runfiles.iter().map(RunfilesBacking::certificate)
    }

    pub(super) fn file_stores(&self) -> &[AuditedFileStore] {
        &self.files
    }
}

#[derive(Debug, Default)]
pub(super) struct OwnerRunfilesDraft {
    stores: DepsetStorageVisitSet<Arc<RunfilesPackageMetadata>>,
    backings: SmallMap<RunfilesBackingKey, RunfilesBacking>,
    visits: usize,
    finished: bool,
    pub(super) scratch_bytes: usize,
}

fn entry_key(entries: &Entries) -> RunfilesBackingKey {
    RunfilesBackingKey::Entries(Arc::as_ptr(entries).cast::<()>() as usize)
}

fn package_key(package: &Arc<RunfilesPackageMetadata>) -> RunfilesBackingKey {
    RunfilesBackingKey::Package(Arc::as_ptr(package) as usize)
}

impl PublishedValueArenaBuilder {
    /// Walk exact physical stores. The caller pays the enclosing root reference
    /// and the visited arrays retain their own leaf and dependency references.
    #[doc(hidden)]
    pub fn audit_owner_runfiles_packages(
        &mut self,
        packages: &RunfilesPackageDepset,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        self.ensure_runfiles_draft_open()?;
        let mut stores = std::mem::take(&mut self.owner_runfiles_draft.stores);
        let result =
            packages.visit_storage_accounted_with(&mut stores, depth, |event| match event {
                AccountedStorageEvent::Body(DepsetStorageEvent::Charge(charge)) => {
                    self.charge_storage(charge)
                }
                AccountedStorageEvent::Revisit(charge) => {
                    self.charge_bytes(charge.bytes)?;
                    for _ in 0..charge.visits {
                        self.charge_closure_visit()?;
                    }
                    Ok(())
                }
                AccountedStorageEvent::Body(DepsetStorageEvent::Node { depth, .. }) => {
                    self.observe_depth(depth)
                }
                AccountedStorageEvent::Body(DepsetStorageEvent::Value { value, depth }) => {
                    self.observe_depth(depth)?;
                    self.audit_owner_runfiles_package(value)
                }
            });
        self.owner_runfiles_draft.stores = stores;
        result.map_err(|error| {
            self.failed_budget = true;
            match error {
                DepsetStorageVisitError::Visitor(error) => error,
                DepsetStorageVisitError::Poisoned => {
                    PublishedValueError::Invalid("runfiles storage audit")
                }
            }
        })
    }

    #[doc(hidden)]
    pub fn audited_owner_runfiles_store_count(&self) -> usize {
        self.owner_runfiles_draft.stores.len()
    }

    fn audit_owner_runfiles_package(
        &mut self,
        package: &Arc<RunfilesPackageMetadata>,
    ) -> Result<(), PublishedValueError> {
        let key = package_key(package);
        if self.has_runfiles_backing(key)? {
            return Ok(());
        }

        self.charge_visit()?;
        self.charge_bytes(size_of::<RunfilesPackageMetadata>())?;
        self.charge_owner_runfiles_text(package.package().repo().as_str())?;
        self.charge_owner_runfiles_text(package.package().package().as_str())?;
        self.audit_owner_runfiles_mapping_view(package.mapping())?;
        self.remember_runfiles_backing(key, || RunfilesBacking::Package(package.clone()))
    }

    /// Audit a mapping object's header, optional group, and exact ordered array.
    #[doc(hidden)]
    pub fn audit_owner_runfiles_mapping_view(
        &mut self,
        mapping: &RunfilesRepositoryMapping,
    ) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        self.charge_bytes(size_of::<RunfilesRepositoryMapping>() + 2 * size_of::<usize>())?;
        if let Some(group) = mapping.compact_group() {
            self.charge_owner_runfiles_text(group)?;
        }
        self.audit_owner_runfiles_mapping(mapping)
    }

    fn charge_owner_runfiles_text(&mut self, text: &str) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        self.charge_bytes(size_of::<compact_str::CompactString>() + text.len())
    }

    /// Audit the mapping array before retaining its guard. Callers pay the
    /// enclosing package and mapping reference records.
    #[doc(hidden)]
    pub fn audit_owner_runfiles_mapping(
        &mut self,
        mapping: &RunfilesRepositoryMapping,
    ) -> Result<(), PublishedValueError> {
        let entries = mapping.entries_owner();
        let key = entry_key(entries);
        if self.has_runfiles_backing(key)? {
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
        self.remember_runfiles_backing(key, || RunfilesBacking::Entries(entries.clone()))
    }

    fn ensure_runfiles_draft_open(&mut self) -> Result<(), PublishedValueError> {
        if self.owner_runfiles_draft.finished {
            self.failed_budget = true;
            return Err(PublishedValueError::Invalid("finished runfiles draft"));
        }
        Ok(())
    }

    fn has_runfiles_backing(
        &mut self,
        key: RunfilesBackingKey,
    ) -> Result<bool, PublishedValueError> {
        self.ensure_runfiles_draft_open()?;
        self.charge_closure_visit()?;
        Ok(self.owner_runfiles_draft.backings.contains_key(&key))
    }

    fn remember_runfiles_backing(
        &mut self,
        key: RunfilesBackingKey,
        backing: impl FnOnce() -> RunfilesBacking,
    ) -> Result<(), PublishedValueError> {
        self.charge_closure_visit()?;
        let count = self.owner_runfiles_draft.backings.len() + 1;
        // Bound both ordered storage and its optional hash index, including
        // overlapping old and new allocations.
        let required = 8 * count.max(4) * (size_of::<(RunfilesBackingKey, RunfilesBacking)>() + 24)
            + size_of::<OwnerRunfilesDraft>();
        let growth = required - self.owner_runfiles_draft.scratch_bytes;
        self.producer_scratch().charge_bytes(growth)?;
        self.owner_runfiles_draft.scratch_bytes = required;
        let backing = backing();
        self.owner_runfiles_draft.visits += backing.certificate().1;
        self.owner_runfiles_draft.backings.insert(key, backing);
        Ok(())
    }

    /// Transfer the exact package, mapping, and file-store guards into an owner proof.
    #[doc(hidden)]
    pub fn finish_owner_backings(&mut self) -> Result<AuditedOwnerBackings, PublishedValueError> {
        self.ensure_runfiles_draft_open()?;
        let (files, file_visits) = self.finish_audited_file_stores()?;
        let count = self.owner_runfiles_draft.backings.len();
        self.charge_bytes(count * size_of::<RunfilesBacking>())?;
        for _ in 0..count {
            self.charge_closure_visit()?;
        }
        let runfiles = std::mem::take(&mut self.owner_runfiles_draft.backings)
            .into_values()
            .collect();
        self.owner_runfiles_draft.finished = true;
        Ok(AuditedOwnerBackings {
            runfiles,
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

    #[test]
    fn configured_owners_share_package_bodies_by_allocation() {
        let make_package = |mapping| {
            Arc::new(RunfilesPackageMetadata::new(
                slug_identity_v2::PackageIdentifier::parse_bazel_package_identifier("//pkg")
                    .unwrap(),
                mapping,
            ))
        };
        let mapping = Arc::new(RunfilesRepositoryMapping::new(
            entries(),
            Some("group".into()),
        ));
        let package = make_package(mapping.clone());
        let make_owner = |leaf| {
            let packages =
                RunfilesPackageDepset::from_direct(crate::DepsetOrder::Default, vec![leaf])
                    .unwrap();
            let mut b = PublishedValueArenaBuilder::new();
            b.audit_owner_runfiles_packages(&packages, 0).unwrap();
            let backings = b.finish_owner_backings().unwrap();
            FunctionEvaluationOwner::new_configured_rule(
                Arc::new(Part {
                    shape: PublicationShape::default(),
                    parents: Vec::new(),
                }),
                Arc::new(Part {
                    shape: b.owner_draft_shape(),
                    parents: Vec::new(),
                }),
                backings,
            )
            .unwrap()
        };
        let first = make_owner(package.clone());
        let aliased = make_owner(package);
        let distinct = make_owner(make_package(mapping));
        let combined = |second| {
            let mut b = PublishedValueArenaBuilder::new();
            b.audit_owner_shape(&first).unwrap();
            b.audit_owner_shape(second).unwrap();
            b.cached_owner_visits().unwrap()
        };
        assert_eq!(
            aliased.intrinsic_shape().visits,
            distinct.intrinsic_shape().visits
        );
        assert_eq!(combined(&distinct) - combined(&aliased), PACKAGE_VISITS + 1);
    }
}
