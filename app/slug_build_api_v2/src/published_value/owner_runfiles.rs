//! Audited immutable backing allocations owned by a configured function owner.
use std::mem::size_of;

use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::owner_file_stores::AuditedFileStore;
use super::*;
use crate::DepsetStorageVisitError;
use crate::DepsetStorageVisitSet;
use crate::OutputGroupInfo;
use crate::OwnerDependencyProviderWitnesses;
use crate::PlatformInfo;
use crate::ProviderCollection;
use crate::ProviderIdentity;
use crate::ProviderValue;
use crate::RunfilesPackageDepset;
use crate::RunfilesPackageMetadata;
use crate::RunfilesRepositoryMapping;
use crate::depset::AccountedStorageEvent;
use crate::providers::DefaultInfoDetails;
use crate::providers::OwnerProviderWitness;

type Entries = Arc<[(ApparentRepoName, CanonicalRepoName)]>;
// Each mapping row includes the row and both repository names.
pub(super) const VISITS_PER_ENTRY: usize = 3;
// Package row, repository name, and mapping header. The optional path and
// mapping group each contribute their own record when present.
const PACKAGE_VISITS: usize = 3;
// Details header and its two runfiles repository-prefix fields.
const DEFAULT_INFO_DETAILS_VISITS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum OwnerBackingKey {
    Entries(usize),
    Package(usize),
    Providers(usize),
    OutputGroupNames(usize),
    DefaultInfoDetails(usize),
    Label(usize),
}

#[derive(Debug, allocative::Allocative)]
enum OwnerBacking {
    Entries(Entries),
    Package(Arc<RunfilesPackageMetadata>),
    Providers(ProviderCollection, u32),
    OutputGroupNames(OutputGroupInfo),
    DefaultInfoDetails(Arc<DefaultInfoDetails>),
    Label(Arc<CanonicalLabel>),
}

impl OwnerBacking {
    fn certificate(&self) -> (OwnerBackingKey, usize) {
        match self {
            Self::Entries(entries) => (entry_key(entries), entries.len() * VISITS_PER_ENTRY),
            Self::Package(package) => (
                package_key(package),
                PACKAGE_VISITS
                    + usize::from(!package.package().package().as_str().is_empty())
                    + usize::from(package.mapping().compact_group().is_some()),
            ),
            Self::Providers(providers, visits) => (
                OwnerBackingKey::Providers(providers.storage_identity()),
                *visits as usize,
            ),
            Self::OutputGroupNames(info) => (
                OwnerBackingKey::OutputGroupNames(info.storage_identity()),
                info.groups().len(),
            ),
            Self::DefaultInfoDetails(details) => (
                default_info_details_key(details),
                DEFAULT_INFO_DETAILS_VISITS,
            ),
            Self::Label(label) => (label_key(label), 1 + native::label_visits(label) as usize),
        }
    }
}

#[doc(hidden)]
#[derive(Debug, Default, allocative::Allocative)]
pub struct AuditedOwnerBackings {
    native: Box<[OwnerBacking]>,
    files: Box<[AuditedFileStore]>,
    pub(in crate::published_value) visits: usize,
    pub(in crate::published_value) certified_mapping_visits: usize,
}

impl AuditedOwnerBackings {
    pub(super) fn native_bodies(&self) -> impl Iterator<Item = (OwnerBackingKey, usize)> + '_ {
        self.native.iter().map(OwnerBacking::certificate)
    }

    pub(super) fn file_stores(&self) -> &[AuditedFileStore] {
        &self.files
    }
}

#[derive(Debug, Default)]
pub(super) struct OwnerBackingDraft {
    stores: DepsetStorageVisitSet<Arc<RunfilesPackageMetadata>>,
    backings: SmallMap<OwnerBackingKey, OwnerBacking>,
    pending_mapping_rows: Option<usize>,
    visits: usize,
    pub(super) certified_mapping_visits: usize,
    finished: bool,
    pub(super) scratch_bytes: usize,
}

fn entry_key(entries: &Entries) -> OwnerBackingKey {
    OwnerBackingKey::Entries(Arc::as_ptr(entries).cast::<()>() as usize)
}

fn package_key(package: &Arc<RunfilesPackageMetadata>) -> OwnerBackingKey {
    OwnerBackingKey::Package(Arc::as_ptr(package) as usize)
}

fn default_info_details_key(details: &Arc<DefaultInfoDetails>) -> OwnerBackingKey {
    OwnerBackingKey::DefaultInfoDetails(Arc::as_ptr(details) as usize)
}

fn label_key(label: &Arc<CanonicalLabel>) -> OwnerBackingKey {
    OwnerBackingKey::Label(Arc::as_ptr(label) as usize)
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
        self.ensure_owner_backing_draft_open()?;
        let mut stores = std::mem::take(&mut self.owner_backing_draft.stores);
        let result =
            packages.visit_storage_accounted_with(&mut stores, depth, |event| match event {
                AccountedStorageEvent::Charge {
                    retained,
                    extra_work,
                } => self.charge_accounted_depset_storage(retained, extra_work),
                AccountedStorageEvent::Node { depth, .. } => self.observe_depth(depth),
                AccountedStorageEvent::Value { value, depth } => {
                    self.observe_depth(depth)?;
                    self.audit_owner_runfiles_package(value)
                }
            });
        self.owner_backing_draft.stores = stores;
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
        self.owner_backing_draft.stores.len()
    }

    /// Summarize the bounded draft when a runfiles audit fails.
    #[doc(hidden)]
    pub fn owner_runfiles_audit_progress(&self) -> String {
        let mut packages = 0;
        let mut mappings = 0;
        let mut rows = 0;
        for backing in self.owner_backing_draft.backings.values() {
            match backing {
                OwnerBacking::Package(_) => packages += 1,
                OwnerBacking::Entries(entries) => {
                    mappings += 1;
                    rows += entries.len();
                }
                _ => {}
            }
        }
        let stores = self.audited_owner_runfiles_store_count();
        let pending = self.owner_backing_draft.pending_mapping_rows;
        let checked = self.owner_backing_draft.certified_mapping_visits;
        format!(
            "{stores} stores, {packages} packages, {rows} rows in {mappings} mappings, {checked} checked mapping facts, pending mapping width {pending:?}"
        )
    }

    fn audit_owner_runfiles_package(
        &mut self,
        package: &Arc<RunfilesPackageMetadata>,
    ) -> Result<(), PublishedValueError> {
        let key = package_key(package);
        if self.has_owner_backing(key)? {
            return Ok(());
        }

        self.charge_visit()?;
        self.charge_bytes(size_of::<RunfilesPackageMetadata>())?;
        self.charge_owner_runfiles_text(package.package().repo().as_str())?;
        let path = package.package().package().as_str();
        if path.is_empty() {
            self.charge_closure_visit()?;
        } else {
            self.charge_owner_runfiles_text(path)?;
        }
        self.audit_owner_runfiles_mapping_view(package.mapping())?;
        self.remember_owner_backing(key, || OwnerBacking::Package(package.clone()))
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
        if self.has_owner_backing(key)? {
            return Ok(());
        }
        self.owner_backing_draft.pending_mapping_rows = Some(entries.len());
        self.charge_visit()?;
        self.charge_bytes(2 * size_of::<usize>())?;
        let certified_visits = if !self.strict_shared_audit
            && self.strict_replayed_visits.is_none()
            && let Some(entry_bytes) = mapping.checked_entry_storage_bytes()
        {
            let rows = entries.len();
            let next = (|| {
                let visits = rows.checked_mul(VISITS_PER_ENTRY)?;
                let total = self
                    .owner_backing_draft
                    .certified_mapping_visits
                    .checked_add(visits)
                    .filter(|total| *total <= RETAINED_FACT_LIMIT)?;
                let bytes = rows
                    .checked_mul(size_of::<usize>())?
                    .checked_add(entry_bytes)?;
                Some((total, bytes))
            })()
            .ok_or_else(|| {
                self.failed_budget = true;
                PublishedValueError::Limit("checked runfiles mapping shape")
            })?;
            self.charge_closure_visit()?;
            self.charge_owner_edges(rows)?;
            self.charge_bytes(next.1)?;
            next.0
        } else {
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
            self.owner_backing_draft.certified_mapping_visits
        };
        self.remember_owner_backing(key, || OwnerBacking::Entries(entries.clone()))?;
        self.owner_backing_draft.certified_mapping_visits = certified_visits;
        self.owner_backing_draft.pending_mapping_rows = None;
        Ok(())
    }

    fn ensure_owner_backing_draft_open(&mut self) -> Result<(), PublishedValueError> {
        if self.owner_backing_draft.finished {
            self.failed_budget = true;
            return Err(PublishedValueError::Invalid("finished owner backing draft"));
        }
        Ok(())
    }

    fn has_owner_backing(&mut self, key: OwnerBackingKey) -> Result<bool, PublishedValueError> {
        self.ensure_owner_backing_draft_open()?;
        self.charge_closure_visit()?;
        Ok(self.owner_backing_draft.backings.contains_key(&key))
    }

    fn remember_owner_backing(
        &mut self,
        key: OwnerBackingKey,
        backing: impl FnOnce() -> OwnerBacking,
    ) -> Result<(), PublishedValueError> {
        self.charge_closure_visit()?;
        let count = self.owner_backing_draft.backings.len() + 1;
        // Bound both ordered storage and its optional hash index, including
        // overlapping old and new allocations.
        let required = 8 * count.max(4) * (size_of::<(OwnerBackingKey, OwnerBacking)>() + 24)
            + size_of::<OwnerBackingDraft>();
        let growth = required - self.owner_backing_draft.scratch_bytes;
        self.producer_scratch().charge_bytes(growth)?;
        self.owner_backing_draft.scratch_bytes = required;
        let backing = backing();
        self.owner_backing_draft.visits += backing.certificate().1;
        self.owner_backing_draft.backings.insert(key, backing);
        Ok(())
    }

    /// Retain only the audited details allocation and its inline prefixes.
    /// The File stores and all containment references keep their own charges.
    pub(in crate::published_value) fn retain_owner_default_info_details(
        &mut self,
        details: &Arc<DefaultInfoDetails>,
    ) -> Result<(), PublishedValueError> {
        let key = default_info_details_key(details);
        if !self.has_owner_backing(key)? {
            self.remember_owner_backing(key, || OwnerBacking::DefaultInfoDetails(details.clone()))?;
        }
        Ok(())
    }

    /// The containing configured key already accounts for its label reference.
    #[doc(hidden)]
    pub fn audit_owner_shared_label(
        &mut self,
        label: &Arc<CanonicalLabel>,
    ) -> Result<(), PublishedValueError> {
        let key = label_key(label);
        if self.has_owner_backing(key)? {
            return Ok(());
        }
        let (_, bytes) = native::label_storage(label);
        let records = native::label_visits(label);
        if label.package().package().as_str().is_empty() {
            self.charge_closure_visit()?;
        }
        for _ in 0..=records {
            self.charge_visit()?;
        }
        self.charge_bytes(
            bytes.saturating_add(size_of::<CanonicalLabel>() + 2 * size_of::<usize>()),
        )?;
        self.remember_owner_backing(key, || OwnerBacking::Label(label.clone()))
    }

    /// Audit all dependency provider references. Retain one guard for the
    /// inline records owned by this exact immutable provider collection.
    #[doc(hidden)]
    pub fn audit_owner_dependency_providers(
        &mut self,
        providers: &ProviderCollection,
    ) -> Result<(), PublishedValueError> {
        let prior = self.owner_audit;
        self.owner_audit = true;
        let result = self.audit_owner_provider_collection(providers, 0, true);
        self.owner_audit = prior;
        result
    }

    /// Admit only the values this configured owner holds for structural equality.
    #[doc(hidden)]
    pub fn snapshot_owner_dependency_providers(
        &mut self,
        providers: &ProviderCollection,
    ) -> Result<OwnerDependencyProviderWitnesses, PublishedValueError> {
        self.ensure_owner_backing_draft_open()?;
        let mut projected = false;
        for (_, value) in providers.iter() {
            self.charge_closure_visit()?;
            if OwnerProviderWitness::origin(value).is_some() {
                projected = true;
                break;
            }
        }
        if !projected {
            self.audit_owner_dependency_providers(providers)?;
            return Ok(OwnerDependencyProviderWitnesses::native(providers.clone()));
        }
        let prior = self.owner_audit;
        self.owner_audit = true;
        let result = self.snapshot_mixed_dependency_providers(providers);
        self.owner_audit = prior;
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }

    fn snapshot_mixed_dependency_providers(
        &mut self,
        providers: &ProviderCollection,
    ) -> Result<OwnerDependencyProviderWitnesses, PublishedValueError> {
        self.charge_bytes(
            size_of::<SmallMap<ProviderIdentity, OwnerProviderWitness>>() + 2 * size_of::<usize>(),
        )?;
        for (identity, value) in providers.iter() {
            self.charge_owner_edge()?;
            self.charge_visit()?;
            self.charge_bytes(size_of::<usize>())?;
            self.charge_bytes(match identity {
                ProviderIdentity::Builtin(name) => name.capacity(),
                ProviderIdentity::User(id) => id.retained_identity_bytes(),
            })?;
            if let Some(origin) = OwnerProviderWitness::origin(value) {
                self.charge_visit()?;
                self.import(origin.arena().clone())?;
            } else if let ProviderValue::PlatformInfo(platform) = value {
                self.audit_owner_platform_witness(platform)?;
            } else {
                native::provider_value(self, value, 0)?;
                if let ProviderValue::Occurrence(provider) = value {
                    self.charge_bytes(
                        provider
                            .fields()
                            .retained_storage_bytes_upper_bound()
                            .unwrap_or(usize::MAX),
                    )?;
                }
                if let ProviderValue::OutputGroupInfo(info) = value {
                    self.remember_output_group_names(info)?;
                }
            }
        }
        let rows = providers.iter_hashed().map(|(key, value)| {
            (
                Hashed::new_unchecked(key.hash(), (*key.key()).clone()),
                OwnerProviderWitness::from_value(value),
            )
        });
        let witnesses =
            SmallMap::try_from_unique_hashed_rows(providers.len(), rows, |work, bytes| {
                for _ in 0..work {
                    self.charge_closure_visit()?;
                }
                self.charge_bytes(bytes)
            })
            .map_err(|error| match error {
                BoundedMapError::Operation(error) => error,
                BoundedMapError::SizeOverflow | BoundedMapError::AllocationFailed => {
                    PublishedValueError::Limit("dependency provider witnesses")
                }
                BoundedMapError::RowCountMismatch => {
                    PublishedValueError::Invalid("dependency provider witness count")
                }
            })?;
        Ok(OwnerDependencyProviderWitnesses::mixed(witnesses))
    }

    fn audit_owner_platform_witness(
        &mut self,
        platform: &PlatformInfo,
    ) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        self.observe_depth(0)?;
        let rows = platform
            .constraints
            .len()
            .checked_add(platform.exec_properties.len());
        let cells = rows.and_then(|rows| rows.checked_mul(size_of::<(Box<str>, Box<str>)>()));
        self.charge_bytes(cells.unwrap_or(usize::MAX))?;
        self.charge_visit()?;
        self.charge_owner_edge()?;
        self.charge_bytes(platform.label.len())?;
        for (key, value) in platform.constraints.iter().chain(&platform.exec_properties) {
            self.charge_visit()?;
            self.charge_visit()?;
            self.charge_owner_edges(2)?;
            self.charge_bytes(key.len().checked_add(value.len()).unwrap_or(usize::MAX))?;
        }
        Ok(())
    }

    fn remember_output_group_names(
        &mut self,
        info: &OutputGroupInfo,
    ) -> Result<(), PublishedValueError> {
        let key = OwnerBackingKey::OutputGroupNames(info.storage_identity());
        if !info.groups().is_empty() && !self.has_owner_backing(key)? {
            self.remember_owner_backing(key, || OwnerBacking::OutputGroupNames(info.dupe()))?;
        }
        Ok(())
    }

    pub(in crate::published_value) fn audit_owner_provider_collection(
        &mut self,
        providers: &ProviderCollection,
        depth: usize,
        dependency_references: bool,
    ) -> Result<(), PublishedValueError> {
        self.ensure_owner_backing_draft_open()?;
        if providers.len() == 0 {
            return Ok(());
        }
        let key = OwnerBackingKey::Providers(providers.storage_identity());
        let repeated = self.has_owner_backing(key)?;
        let prior = self.direct_visits();
        let mut inline_records = 0;
        for (_, value) in providers.iter() {
            if dependency_references {
                self.charge_owner_edge()?;
                self.charge_visit()?;
                self.charge_bytes(size_of::<usize>())?;
            }
            native::provider_value(self, value, depth)?;
            // The native occurrence and FilesToRun headers are inline in the
            // table. Their imported origins and file stores have separate proofs.
            inline_records += 1;
            match value {
                ProviderValue::DefaultInfo(_)
                | ProviderValue::FilesToRunProvider(_)
                | ProviderValue::Occurrence(_) => inline_records += 1,
                ProviderValue::OutputGroupInfo(info) => self.remember_output_group_names(info)?,
                _ => {}
            }
        }
        if repeated {
            // Each occurrence pays the native walk, imports and depth. The
            // draft already owns the exact table's inline records.
            let count = inline_records as usize;
            if self.direct_visits().saturating_sub(prior) < count {
                self.failed_budget = true;
                return Err(PublishedValueError::Invalid("repeated provider body facts"));
            }
            self.closure_walk_visits += count;
        } else {
            self.remember_owner_backing(key, || {
                OwnerBacking::Providers(providers.dupe(), inline_records)
            })?;
        }
        Ok(())
    }

    /// Transfer the exact native storage guards into an owner proof.
    #[doc(hidden)]
    pub fn finish_owner_backings(&mut self) -> Result<AuditedOwnerBackings, PublishedValueError> {
        self.ensure_owner_backing_draft_open()?;
        let (files, file_visits) = self.finish_audited_file_stores()?;
        let count = self.owner_backing_draft.backings.len();
        self.charge_bytes(count * size_of::<OwnerBacking>())?;
        for _ in 0..count {
            self.charge_closure_visit()?;
        }
        let native = std::mem::take(&mut self.owner_backing_draft.backings)
            .into_values()
            .collect();
        self.owner_backing_draft.finished = true;
        Ok(AuditedOwnerBackings {
            native,
            files,
            visits: self.owner_backing_draft.visits + file_visits,
            certified_mapping_visits: self.owner_backing_draft.certified_mapping_visits,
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

    #[test]
    fn exact_target_projection_requires_the_selected_provider_original() {
        use crate::AnalysisArtifact;
        use crate::AnalysisTargetIdentity;
        use crate::AnalysisValue;
        use crate::AnalysisValueKind;
        use crate::DefaultInfo;
        use crate::analysis_value::PublishedTargetProjectionError;

        let mut builder = PublishedValueArenaBuilder::new();
        let mut provider_row = |name| {
            let row = builder.reserve().unwrap();
            let values = builder.append_edges(&[]).unwrap();
            builder
                .set_node(
                    row,
                    PublishedNode::Provider(PublishedProvider {
                        identity: ProviderIdentity::builtin(name).into(),
                        has_schema: false,
                        names: Arc::<[_]>::from([]).into(),
                        values,
                        files_to_run: None,
                    }),
                )
                .unwrap();
            row
        };
        let selected = provider_row("OriginInfo");
        let equivalent = provider_row("OriginInfo");
        let default_view = provider_row("DefaultInfo");
        let label = CanonicalLabel::parse("@@//pkg:target").unwrap();
        let default = DefaultInfo::from_file_target(AnalysisArtifact::Source(label.clone()));
        let default_provider = builder
            .provider_value_atom_borrowed(&ProviderValue::DefaultInfo(default.clone()))
            .unwrap();
        let target = builder.reserve().unwrap();
        builder
            .set_node(
                target,
                PublishedNode::ConfiguredTarget {
                    identity: AnalysisTargetIdentity::null(label),
                    providers: Arc::from([
                        PublishedTargetProvider::Occurrence(PublishedEdge::Local(selected)),
                        PublishedTargetProvider::Native {
                            provider: default_provider,
                            view: PublishedEdge::Local(default_view),
                        },
                    ]),
                },
            )
            .unwrap();
        for row in [selected, equivalent, default_view, target] {
            builder
                .set_original_slot(row, PublishedRootSlot::new(row.index()).unwrap())
                .unwrap();
        }
        let arena = super::super::import_accounting::tests::finish(builder).unwrap();
        let selected = arena.value(selected).unwrap();
        let equivalent = arena.value(equivalent).unwrap();
        let target = arena.value(target).unwrap();
        assert!(selected.publication_eq(&equivalent));
        assert_ne!(selected.original_slot(), equivalent.original_slot());

        let occurrence = |row: &PublishedValueRef| {
            row.project_provider(std::iter::empty::<(&str, AnalysisValue)>())
        };
        let refusal = AnalysisValue::project_exact_target(target.clone(), None, |expected| {
            assert!(expected.same_original(&selected));
            occurrence(&equivalent)
        });
        assert!(matches!(
            refusal,
            Err(PublishedTargetProjectionError::Value(
                PublishedValueError::Invalid("target occurrence origin")
            ))
        ));
        let projected =
            AnalysisValue::project_exact_target(target.clone(), None, occurrence).unwrap();
        assert!(projected.original_origin().unwrap().same_original(&target));
        let AnalysisValueKind::ConfiguredTarget(projected) = projected.kind() else {
            panic!("expected a configured target");
        };
        let providers = projected.providers();
        assert!(
            providers
                .occurrences()
                .next()
                .unwrap()
                .original_origin()
                .unwrap()
                .same_original(&selected)
        );
        assert!(
            providers
                .default_info()
                .unwrap()
                .files()
                .shares_node_with(default.files())
        );
    }

    #[test]
    fn mixed_dependency_witnesses_retain_origins_and_compare_native_aliases() {
        use crate::AnalysisArtifact;
        use crate::AnalysisDepset;
        use crate::AnalysisValue;
        use crate::FilesToRunProvider;
        use crate::ProviderOccurrence;

        let executable = || {
            FilesToRunProvider::single_executable_without_support(AnalysisArtifact::Source(
                CanonicalLabel::parse("@@//pkg:tool").unwrap(),
            ))
        };
        let snapshot = |platform| {
            let mut producer = PublishedValueArenaBuilder::new();
            let leaf = producer.reserve().unwrap();
            let none = producer.none_leaf().unwrap();
            producer.set_node(leaf, none).unwrap();
            let root = producer.reserve().unwrap();
            let values = producer
                .append_edges(&[PublishedEdge::Local(leaf)])
                .unwrap();
            producer
                .set_node(
                    root,
                    PublishedNode::Provider(PublishedProvider {
                        identity: ProviderIdentity::builtin("OriginInfo").into(),
                        has_schema: false,
                        names: [compact_str::CompactString::new("value")].into(),
                        values,
                        files_to_run: None,
                    }),
                )
                .unwrap();
            for node in [leaf, root] {
                producer
                    .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
                    .unwrap();
            }
            let arena = super::super::import_accounting::tests::finish(producer).unwrap();
            let originated = arena
                .value(root)
                .unwrap()
                .project_provider([("value", AnalysisValue::none())])
                .unwrap();
            let executable = executable();
            let files = AnalysisValue::depset(executable.files().clone());
            let providers = ProviderCollection::from_values(
                vec![
                    ProviderValue::Occurrence(originated),
                    ProviderValue::Occurrence(ProviderOccurrence::new(
                        ProviderIdentity::builtin("NativeInfo"),
                        [("files", files.clone())],
                    )),
                    ProviderValue::PlatformInfo(platform),
                ],
                false,
            )
            .unwrap();
            let mut draft = PublishedValueArenaBuilder::new();
            let witnesses = draft
                .snapshot_owner_dependency_providers(&providers)
                .unwrap();
            assert_eq!(draft.imports().len(), 1);
            assert_eq!(draft.imports()[0].identity(), arena.identity());
            assert!(
                draft
                    .finish_owner_backings()
                    .unwrap()
                    .native_bodies()
                    .all(|(key, _)| !matches!(key, OwnerBackingKey::Providers(_)))
            );
            (witnesses, executable, AnalysisValue::tuple([files]))
        };
        let mut platform = PlatformInfo::new("//platform:local");
        platform
            .constraints
            .insert("//cpu:arch".into(), "//cpu:x86".into());
        platform
            .exec_properties
            .insert("worker".into(), "local".into());
        let left = snapshot(platform.clone());
        let right = snapshot(platform.clone());
        let compare = |right: &(
            OwnerDependencyProviderWitnesses,
            FilesToRunProvider,
            AnalysisValue,
        ),
                       remaining: &AnalysisValue| {
            crate::publication_eq_owner_dependency_inputs(
                [((&left.0, Some(&left.1)), (&right.0, Some(&right.1)))],
                (&left.2, remaining),
            )
        };
        assert!(compare(&right, &right.2));
        let detached: AnalysisDepset = executable().files().clone();
        let detached = AnalysisValue::tuple([AnalysisValue::depset(detached)]);
        assert!(right.2.publication_eq(&detached));
        assert!(!compare(&right, &detached));

        let mut changed_constraints = platform.clone();
        changed_constraints
            .constraints
            .insert("//cpu:arch".into(), "//cpu:arm".into());
        platform
            .exec_properties
            .insert("worker".into(), "remote".into());
        for changed in [changed_constraints, platform] {
            let right = snapshot(changed);
            assert!(!compare(&right, &right.2));
        }
    }

    #[test]
    fn configured_owners_share_only_exact_provider_and_group_name_allocations() {
        let label = slug_identity_v2::CanonicalLabel::parse("@@//pkg:file").unwrap();
        let file = crate::DefaultInfo::from_file_target(crate::AnalysisArtifact::Source(label));
        let groups = || {
            OutputGroupInfo::new([
                ("files_a", file.files().clone()),
                ("files_b", file.files().clone()),
            ])
            .unwrap()
        };
        let collection = |info| {
            ProviderCollection::new(vec![
                ProviderValue::DefaultInfo(file.clone()),
                ProviderValue::Occurrence(crate::ProviderOccurrence::empty(
                    crate::ProviderIdentity::builtin("ExampleInfo"),
                )),
                ProviderValue::OutputGroupInfo(info),
            ])
            .unwrap()
        };
        let names = groups();
        let shared = collection(names.clone());
        let shared_names = collection(names);
        let distinct = collection(groups());
        assert_eq!(shared, shared_names);
        assert_eq!(shared, distinct);

        let owner = |providers: &ProviderCollection, parents| {
            let mut draft = PublishedValueArenaBuilder::new();
            draft.audit_owner_dependency_providers(providers).unwrap();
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
        let first = owner(&shared, Vec::new());
        let reused = owner(&shared, vec![first.clone()]);
        let names_only = owner(&shared_names, vec![first.clone()]);
        let separate = owner(&distinct, vec![first]);
        assert_eq!(
            separate.intrinsic_shape().visits,
            reused.intrinsic_shape().visits
        );
        // Each owner already uses the same file store. The two proofs
        // independently account for headers and for the ordered name records.
        assert_eq!(
            names_only.retained_shape().visits - reused.retained_shape().visits,
            5
        );
        assert_eq!(
            separate.retained_shape().visits - names_only.retained_shape().visits,
            2
        );

        let dependency_and_attribute = |providers: &ProviderCollection| {
            let mut draft = PublishedValueArenaBuilder::new();
            draft.audit_owner_dependency_providers(&shared).unwrap();
            let identity = crate::AnalysisTargetIdentity::null(
                CanonicalLabel::parse("@@//pkg:dependency").unwrap(),
            );
            let value = crate::AnalysisValue::configured_target(crate::ConfiguredTargetValue::new(
                identity,
                providers.clone(),
            ));
            draft.audit_owner_native(&value).unwrap();
            (draft.owner_draft_shape().visits, draft.charged_visits())
        };
        let (shared_facts, shared_work) = dependency_and_attribute(&shared);
        let (distinct_facts, distinct_work) = dependency_and_attribute(&shared_names);
        assert_eq!(distinct_facts - shared_facts, 5);
        assert_eq!(distinct_work - shared_work, 1); // Only the new guard costs extra work.

        let detailed = || {
            let mut runfiles = crate::RetainedRunfiles::empty();
            runfiles.repository_prefix = "custom".into();
            crate::DefaultInfo::from_effective(
                file.files().clone(),
                runfiles,
                crate::RetainedRunfiles::empty(),
                None,
            )
            .unwrap()
        };
        let with_details =
            |default| ProviderCollection::new(vec![ProviderValue::DefaultInfo(default)]).unwrap();
        let default = detailed();
        let parent = owner(&with_details(default.clone()), Vec::new());
        let shared_details = owner(&with_details(default), vec![parent.clone()]);
        let separate_details = owner(&with_details(detailed()), vec![parent]);
        assert_eq!(
            separate_details.retained_shape().visits - shared_details.retained_shape().visits,
            3
        );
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
    fn checked_mapping_admits_full_facts_and_matches_raw_identity() {
        let rows: Entries = (0..4)
            .map(|index| {
                let mut name = String::with_capacity(128);
                name.push_str(&format!("apparent{index}"));
                (
                    ApparentRepoName::new(name).unwrap(),
                    CanonicalRepoName::new(format!("canonical+{index}")).unwrap(),
                )
            })
            .collect();
        let raw = RunfilesRepositoryMapping::new(rows.clone(), Some("group".into()));
        let checked = RunfilesRepositoryMapping::new_checked(
            slug_identity_v2::CheckedRepositoryMappingEntries::new(rows.clone()),
            Some("group".into()),
        );
        assert_eq!(raw, checked);
        assert_eq!(fxhash::hash64(&raw), fxhash::hash64(&checked));
        let mut baseline = PublishedValueArenaBuilder::new();
        baseline.audit_owner_runfiles_mapping_view(&raw).unwrap();
        let required_bytes = baseline.charged_bytes();
        let mut draft = PublishedValueArenaBuilder::new();
        draft.audit_owner_runfiles_mapping_view(&checked).unwrap();
        let actual = draft.owner_draft_shape();
        let expected = baseline.owner_draft_shape();
        assert_eq!(actual.nodes, expected.nodes);
        assert_eq!(actual.edges, expected.edges);
        assert_eq!(actual.bytes, expected.bytes);
        assert_eq!(actual.visits, expected.visits);
        assert_eq!(actual.depth, expected.depth);
        assert_eq!(draft.charged_bytes(), required_bytes);
        assert_eq!(
            baseline.charged_visits() - draft.charged_visits(),
            VISITS_PER_ENTRY * rows.len() - 1
        );
        let facts = VISITS_PER_ENTRY * rows.len();
        let repeated = draft.owner_draft_shape().visits;
        draft.audit_owner_runfiles_mapping(&raw).unwrap();
        assert_eq!(draft.owner_draft_shape().visits, repeated);
        assert_eq!(
            draft
                .finish_owner_backings()
                .unwrap()
                .certified_mapping_visits,
            facts
        );
        baseline.audit_owner_runfiles_mapping(&checked).unwrap();
        assert_eq!(
            baseline
                .finish_owner_backings()
                .unwrap()
                .certified_mapping_visits,
            0
        );

        let mut strict = PublishedValueArenaBuilder::new_strict_shared_audit();
        strict.audit_owner_runfiles_mapping_view(&checked).unwrap();
        assert_eq!(
            strict
                .finish_owner_backings()
                .unwrap()
                .certified_mapping_visits,
            0
        );
        for extra in [0, 1] {
            let mut limited = PublishedValueArenaBuilder::new();
            limited
                .charge_bytes(BYTE_LIMIT - required_bytes + extra)
                .unwrap();
            let result = limited.audit_owner_runfiles_mapping_view(&checked);
            assert_eq!(result.is_ok(), extra == 0);
            assert_eq!(
                limited.owner_backing_draft.certified_mapping_visits,
                if extra == 0 { facts } else { 0 }
            );
        }
    }

    #[test]
    fn checked_mapping_owner_seal_keeps_the_local_fact_limit() {
        let count = (RETAINED_FACT_LIMIT - NODE_LIMIT + 256).div_ceil(VISITS_PER_ENTRY);
        let entries = (0..count)
            .map(|index| {
                (
                    ApparentRepoName::new(format!("apparent{index}")).unwrap(),
                    CanonicalRepoName::new(format!("canonical+{index}")).unwrap(),
                )
            })
            .collect();
        let mapping = RunfilesRepositoryMapping::new_checked(
            slug_identity_v2::CheckedRepositoryMappingEntries::new(entries),
            None,
        );
        for extra in [0, 1] {
            let mut draft = PublishedValueArenaBuilder::new();
            draft.audit_owner_runfiles_mapping(&mapping).unwrap();
            let padding = RETAINED_FACT_LIMIT + extra - draft.owner_draft_shape().visits;
            for _ in 0..padding {
                draft.charge_visit().unwrap();
            }
            let backings = draft.finish_owner_backings().unwrap();
            let shape = draft.owner_draft_shape();
            assert_eq!(shape.visits, RETAINED_FACT_LIMIT + extra);
            let result = FunctionEvaluationOwner::new_configured_rule(
                Arc::new(Part {
                    shape: PublicationShape::default(),
                    parents: Vec::new(),
                }),
                Arc::new(Part {
                    shape,
                    parents: Vec::new(),
                }),
                backings,
            );
            if extra == 0 {
                let owner = result.unwrap();
                assert_eq!(owner.retained_shape().visits, RETAINED_FACT_LIMIT);
                let mut consumer = PublishedValueArenaBuilder::new();
                consumer.audit_owner_shape(&owner).unwrap();
                assert!(consumer.charged_visits() < count);
            } else {
                assert!(matches!(
                    result,
                    Err(PublishedValueError::Limit("local owner retained facts"))
                ));
            }
        }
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
    fn callable_sources_share_only_exact_mapping_rows_with_runfiles_owners() {
        use super::super::import_accounting::tests::finish;
        use super::super::retained_facts::tests::code;
        use super::super::retained_facts::tests::source;

        let callable_source = source(64);
        let entries = callable_source.data().root.repository_mapping.clone();
        // Rebuild the names so their String capacities match the original.
        let distinct_source = source(entries.len());
        let distinct_entries = distinct_source.data().root.repository_mapping.clone();
        assert_eq!(entries, distinct_entries);
        assert!(!Arc::ptr_eq(&entries, &distinct_entries));
        let mut callable = PublishedValueArenaBuilder::new();
        code(&mut callable, callable_source);
        let callable = finish(callable).unwrap();
        let seal_owner = |entries| {
            let owner = owner(entries, Vec::new());
            let mut draft = PublishedValueArenaBuilder::new();
            draft.audit_owner_shape(&owner).unwrap();
            finish(draft).unwrap()
        };
        let shared = seal_owner(entries.clone());
        let separate = seal_owner(distinct_entries);
        assert_eq!(shared.shape().bytes, separate.shape().bytes);

        for source_first in [false, true] {
            for seeded in [false, true] {
                let combined = |owner_arena: &PublishedValueArena| {
                    let [first, next] = if source_first {
                        [&callable, owner_arena]
                    } else {
                        [owner_arena, &callable]
                    };
                    let mut draft = PublishedValueArenaBuilder::new();
                    if seeded {
                        let mut proof = PublishedValueArenaBuilder::new();
                        proof.keep_region_row_backing_index = true;
                        proof.track_regional_row_overlaps();
                        proof.import(first.clone()).unwrap();
                        let index = proof.finish_regional_import_seed().unwrap().unwrap();
                        draft.track_regional_row_overlaps();
                        draft.register_import(first).unwrap();
                        draft.audit_first_regional_import(first, &index).unwrap();
                    } else {
                        draft.import(first.clone()).unwrap();
                    }
                    draft.import(next.clone()).unwrap();
                    finish(draft).unwrap().shape()
                };
                let reused = combined(&shared);
                let separate = combined(&separate);
                assert_eq!(separate.visits - reused.visits, entries.len());
                assert_eq!(reused.bytes, separate.bytes);
                assert_eq!(reused.edges, separate.edges);
                assert_eq!(reused.depth, separate.depth);
            }
        }
    }

    #[test]
    fn configured_owners_share_package_bodies_by_allocation() {
        let make_package = |path, mapping| {
            Arc::new(RunfilesPackageMetadata::new(
                slug_identity_v2::PackageIdentifier::parse_bazel_package_identifier(path).unwrap(),
                mapping,
            ))
        };
        let mapping = Arc::new(RunfilesRepositoryMapping::new(
            entries(),
            Some("group".into()),
        ));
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
        for (path, facts) in [("//", PACKAGE_VISITS + 1), ("//pkg", PACKAGE_VISITS + 2)] {
            let package = make_package(path, mapping.clone());
            let first = make_owner(package.clone());
            let aliased = make_owner(package);
            let distinct = make_owner(make_package(path, mapping.clone()));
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
            assert_eq!(combined(&distinct) - combined(&aliased), facts);
        }
    }
}
