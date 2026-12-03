//! A dense list of immutable allocations guarded by checked rows of one arena.
use std::mem::size_of;

use super::owner_file_stores::FileStore;
use super::*;
use crate::AnalysisArtifact;
use crate::AnalysisValue;
use crate::AnalysisValueKind;
use crate::CcHeaderInfo;
use crate::FilesToRunProvider;
use crate::ProviderValue;
use crate::RetainedRunfiles;

#[derive(Debug, Default)]
pub(super) struct LocalRowBackings {
    index: fxhash::FxHashMap<usize, LocalBackingIndex>,
    proofs: RowBackings,
}

#[derive(Debug, Clone, Copy)]
enum LocalBackingIndex {
    Body(u32),
    HeaderDependencies(u32),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, allocative::Allocative)]
pub(super) enum RowBackingKind {
    FileStore,
    CanonicalLabel,
    ArtifactOutput,
    SourceArtifact,
    HeaderDependencies,
    ProviderIdentity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, allocative::Allocative)]
pub(super) struct RowBackingBody {
    pub(super) visits: u32,
    pub(super) kind: RowBackingKind,
}

#[derive(Debug, allocative::Allocative)]
pub(super) struct RowBacking {
    // The arena's checked rows keep the addressed allocation alive.
    pub(super) key: usize,
    pub(super) body: RowBackingBody,
}

#[derive(Debug, Default, allocative::Allocative)]
pub(in crate::published_value) struct RowBackings {
    pub(super) entries: Vec<RowBacking>,
    pub(super) repeated_visits: usize,
}

impl RowBackings {
    pub(in crate::published_value) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl RowBacking {
    pub(super) fn new(key: usize, kind: RowBackingKind, visits: u32) -> Self {
        Self {
            key,
            body: RowBackingBody { kind, visits },
        }
    }

    pub(super) fn source_artifact(value: &AnalysisValue) -> Option<Self> {
        let (key, label) = value.source_artifact_backing()?;
        // One AnalysisValue body owns both the artifact and its label. A
        // graph row or a file-store successor pays its own reference to it.
        Some(Self::new(
            key,
            RowBackingKind::SourceArtifact,
            source_artifact_visits(label),
        ))
    }

    pub(super) fn artifact(
        value: &AnalysisValue,
    ) -> Result<[Option<Self>; 3], PublishedValueError> {
        match value.kind() {
            AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output }) => Ok([
                Some(Self::canonical_label(owner.label_owner())),
                owner
                    .toolchain_execution_platform()
                    .map(Self::canonical_label),
                Some(Self::new(
                    output.storage_identity(),
                    RowBackingKind::ArtifactOutput,
                    1,
                )),
            ]),
            AnalysisValueKind::Artifact(AnalysisArtifact::Source(_)) => Ok([
                Some(
                    Self::source_artifact(value)
                        .ok_or(PublishedValueError::Invalid("source artifact backing"))?,
                ),
                None,
                None,
            ]),
            _ => Ok([None, None, None]),
        }
    }

    pub(super) fn canonical_label(label: &Arc<slug_identity_v2::CanonicalLabel>) -> Self {
        Self::new(
            Arc::as_ptr(label) as usize,
            RowBackingKind::CanonicalLabel,
            super::super::native::label_visits(label),
        )
    }
}

pub(super) fn source_artifact_visits(label: &slug_identity_v2::CanonicalLabel) -> u32 {
    2 + super::super::native::label_visits(label)
}

impl PublishedValueArenaBuilder {
    pub(super) fn index_row_backings(
        &mut self,
        row: &PublishedNode,
    ) -> Result<(), PublishedValueError> {
        match row {
            PublishedNode::SourceArtifact(file) => match &file.0 {
                SourceArtifactStorage::Anchor { value, .. } => {
                    self.charge_visit()?;
                    let backing = RowBacking::source_artifact(value)
                        .ok_or(PublishedValueError::Invalid("source artifact backing"))?;
                    self.index_row_backing(backing)?;
                }
                SourceArtifactStorage::Local(id) => {
                    if !matches!(
                        self.node(*id)?,
                        PublishedNode::SourceArtifact(PublishedSourceArtifact(
                            SourceArtifactStorage::Anchor { .. }
                        ))
                    ) {
                        return Err(PublishedValueError::Invalid("source artifact anchor"));
                    }
                }
            },
            PublishedNode::Native(atom) => match atom.value().kind() {
                AnalysisValueKind::Depset(files) => {
                    self.index_file_store(FileStore::Files(files))?
                }
                AnalysisValueKind::Runfiles(runfiles) if !runfiles.uses_canonical_empty() => {
                    self.index_runfiles(runfiles.retained())?
                }
                AnalysisValueKind::Artifact(_) => {
                    for backing in RowBacking::artifact(atom.value())?.into_iter().flatten() {
                        self.charge_visit()?;
                        self.index_row_backing(backing)?;
                    }
                }
                AnalysisValueKind::CcHeaderInfo(headers) => {
                    let dependencies = self.index_header_dependencies(headers)?;
                    // The native wrapper and root inspection are independent
                    // of the entries in the dependency slices.
                    if dependencies as usize + 2 > atom.retained_visits() {
                        return Err(PublishedValueError::Invalid("header dependency facts"));
                    }
                }
                _ => {}
            },
            PublishedNode::Provider(provider) => {
                if let Some(identity) = provider.identity.as_ref().user_id() {
                    self.charge_visit()?;
                    self.index_row_backing_and_bytes(
                        RowBacking::new(
                            identity.storage_identity(),
                            RowBackingKind::ProviderIdentity,
                            1,
                        ),
                        identity.retained_identity_bytes(),
                    )?;
                }
                if let Some(files) = &provider.files_to_run {
                    self.index_files_to_run(&files.0)?;
                }
            }
            PublishedNode::FileTarget(target) => {
                self.charge_visit()?;
                let files = self
                    .file_default_view(target.default_view())
                    .ok_or(PublishedValueError::Invalid("file target default view"))?;
                if target.identity.is_none() && PublishedFileTarget::source_label(files).is_none() {
                    return Err(PublishedValueError::Invalid("file target source identity"));
                }
            }
            PublishedNode::ConfiguredTarget { providers, .. } => {
                for provider in &**providers {
                    self.charge_visit()?;
                    if let PublishedTargetProvider::FileDefault(default) = provider
                        && self.file_default_view(*default).is_none()
                    {
                        return Err(PublishedValueError::Invalid("file default view"));
                    }
                    let PublishedTargetProvider::Native { provider, .. } = provider else {
                        continue;
                    };
                    match provider.value() {
                        ProviderValue::DefaultInfo(default) => {
                            if default.has_details() {
                                self.index_file_store(FileStore::Files(default.files()))?;
                                self.index_runfiles(default.default_runfiles())?;
                                self.index_runfiles(default.data_runfiles())?;
                            }
                            self.index_files_to_run(default.files_to_run())?;
                        }
                        ProviderValue::FilesToRunProvider(files) => {
                            self.index_files_to_run(files)?
                        }
                        ProviderValue::OutputGroupInfo(groups) => {
                            for (_, files) in groups.groups() {
                                self.index_file_store(FileStore::Files(files))?;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn index_files_to_run(
        &mut self,
        files: &FilesToRunProvider,
    ) -> Result<(), PublishedValueError> {
        self.index_file_store(FileStore::Files(files.files()))?;
        if let Some(support) = &files.support {
            self.index_runfiles(&support.runfiles)?;
        }
        Ok(())
    }

    fn index_runfiles(&mut self, runfiles: &RetainedRunfiles) -> Result<(), PublishedValueError> {
        for store in [
            FileStore::Files(&runfiles.files),
            FileStore::Symlinks(&runfiles.symlinks),
            FileStore::Symlinks(&runfiles.root_symlinks),
            FileStore::Names(&runfiles.empty_filenames),
        ] {
            self.index_file_store(store)?;
        }
        Ok(())
    }

    fn index_file_store(&mut self, store: FileStore<'_>) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        let visits = store.body_visits();
        if visits != 0 {
            for backing in store.backings(visits)? {
                if backing.body.kind != RowBackingKind::FileStore {
                    self.charge_visit()?;
                }
                self.index_row_backing(backing)?;
            }
        }
        Ok(())
    }

    pub(super) fn index_row_backing(&mut self, row: RowBacking) -> Result<(), PublishedValueError> {
        self.index_row_backing_and_bytes(row, 0)
    }

    fn index_row_backing_and_bytes(
        &mut self,
        row: RowBacking,
        bytes: usize,
    ) -> Result<(), PublishedValueError> {
        let RowBacking { key, body } = row;
        if let Some(entry) = self.local_row_backings.index.get(&key).copied() {
            let LocalBackingIndex::Body(index) = entry else {
                return Err(PublishedValueError::Invalid("local row backing kind"));
            };
            if !self
                .local_row_backings
                .proofs
                .entries
                .get(index as usize)
                .is_some_and(|prior| prior.key == key && prior.body == body)
            {
                return Err(PublishedValueError::Invalid(
                    "local row backing certificate",
                ));
            }
            return self.repeat_row_backing_facts(body.visits);
        }
        self.reserve_row_backing_index()?;
        self.charge_bytes(bytes)?;
        let index = self.append_row_backing(row)?;
        self.local_row_backings
            .index
            .insert(key, LocalBackingIndex::Body(index));
        Ok(())
    }

    fn index_header_dependencies(
        &mut self,
        headers: &CcHeaderInfo,
    ) -> Result<u32, PublishedValueError> {
        self.charge_visit()?;
        let key = headers.occurrence().pointer();
        if let Some(entry) = self.local_row_backings.index.get(&key).copied() {
            let LocalBackingIndex::HeaderDependencies(total) = entry else {
                return Err(PublishedValueError::Invalid(
                    "header dependency backing kind",
                ));
            };
            // The same immutable node owns the same child slice and all its
            // descendants. The caller still pays its incoming reference.
            self.repeat_row_backing_facts(total)?;
            return Ok(total);
        }
        let children = &headers.model().deps;
        if children.is_empty() {
            return Ok(0);
        }
        let direct = u32::try_from(children.len())
            .map_err(|_| PublishedValueError::Limit("header dependency facts"))?;
        let mut total = direct;
        for child in children {
            total = total
                .checked_add(self.index_header_dependencies(child)?)
                .ok_or(PublishedValueError::Limit("header dependency facts"))?;
        }
        self.reserve_row_backing_index()?;
        self.append_row_backing(RowBacking::new(
            key,
            RowBackingKind::HeaderDependencies,
            direct,
        ))?;
        self.local_row_backings
            .index
            .insert(key, LocalBackingIndex::HeaderDependencies(total));
        Ok(total)
    }

    fn repeat_row_backing_facts(&mut self, visits: u32) -> Result<(), PublishedValueError> {
        let repeated = &mut self.local_row_backings.proofs.repeated_visits;
        *repeated = repeated
            .checked_add(visits as usize)
            .ok_or(PublishedValueError::Limit("local row backing visits"))?;
        Ok(())
    }

    fn reserve_row_backing_index(&mut self) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        let index = &self.local_row_backings.index;
        if index.len() == index.capacity() {
            let buckets = ((index.len() + 1) * 4).next_power_of_two().max(4);
            let bytes = buckets * (size_of::<(usize, LocalBackingIndex)>() + 1) + 32;
            self.producer_scratch().charge_bytes(bytes)?;
            self.local_row_backings.index.reserve(1);
        }
        Ok(())
    }

    fn append_row_backing(&mut self, row: RowBacking) -> Result<u32, PublishedValueError> {
        let list = &self.local_row_backings.proofs.entries;
        let index = u32::try_from(list.len())
            .map_err(|_| PublishedValueError::Limit("local row backing index"))?;
        let capacity = list.capacity();
        if list.len() == capacity {
            let next = (capacity * 2).max(2);
            let bytes = size_of::<RowBacking>();
            self.producer_scratch()
                .charge_parts((next - capacity) * bytes, capacity * bytes)?;
            self.local_row_backings
                .proofs
                .entries
                .reserve_exact(next - capacity);
        }
        self.local_row_backings.proofs.entries.push(row);
        Ok(index)
    }

    pub(super) fn finish_row_backings(&mut self) -> RowBackings {
        // Dense records were admitted and stored during row installation.
        // Only the producer's address-to-index lookup drops here.
        std::mem::take(&mut self.local_row_backings).proofs
    }
}

#[cfg(test)]
#[path = "row_backing_accounting_tests.rs"]
mod tests;
