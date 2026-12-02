//! A dense list of immutable allocations guarded by checked rows of one arena.
use std::mem::size_of;

use super::owner_file_stores::FileStore;
use super::*;
use crate::AnalysisArtifact;
use crate::AnalysisValue;
use crate::AnalysisValueKind;
use crate::FilesToRunProvider;
use crate::ProviderValue;
use crate::RetainedRunfiles;

#[derive(Debug, Default)]
pub(super) struct LocalRowBackings {
    index: fxhash::FxHashMap<usize, u32>,
    proofs: RowBackings,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, allocative::Allocative)]
pub(super) enum RowBackingKind {
    FileStore,
    ArtifactOwner,
    ArtifactOutput,
    SourceArtifact,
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
    pub(super) files: Vec<RowBacking>,
    pub(super) artifacts: Vec<RowBacking>,
    pub(super) repeated_visits: usize,
}

impl RowBackings {
    pub(in crate::published_value) fn is_empty(&self) -> bool {
        self.files.is_empty() && self.artifacts.is_empty()
    }

    fn list_mut(&mut self, kind: RowBackingKind) -> &mut Vec<RowBacking> {
        match kind {
            RowBackingKind::FileStore => &mut self.files,
            _ => &mut self.artifacts,
        }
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
    ) -> Result<[Option<Self>; 2], PublishedValueError> {
        use super::super::native::configured_key_label_visits;

        match value.kind() {
            AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output }) => Ok([
                Some(Self::new(
                    owner.storage_identity(),
                    RowBackingKind::ArtifactOwner,
                    configured_key_label_visits(owner),
                )),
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
            ]),
            _ => Ok([None, None]),
        }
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
                _ => {}
            },
            PublishedNode::Provider(provider) => {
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
        let RowBacking { key, body } = row;
        let RowBackingBody { kind, visits } = body;
        let local = &mut self.local_row_backings;
        if let Some(&index) = local.index.get(&key) {
            let list = local.proofs.list_mut(kind);
            if !list
                .get(index as usize)
                .is_some_and(|prior| prior.key == key && prior.body == body)
            {
                return Err(PublishedValueError::Invalid(
                    "local row backing certificate",
                ));
            }
            local.proofs.repeated_visits = local
                .proofs
                .repeated_visits
                .checked_add(visits as usize)
                .ok_or(PublishedValueError::Limit("local row backing visits"))?;
            return Ok(());
        }
        self.charge_visit()?;
        let index = &self.local_row_backings.index;
        if index.len() == index.capacity() {
            let buckets = ((index.len() + 1) * 4).next_power_of_two().max(4);
            let bytes = buckets * (size_of::<(usize, u32)>() + 1) + 32;
            self.producer_scratch().charge_bytes(bytes)?;
            self.local_row_backings.index.reserve(1);
        }
        let list = self.local_row_backings.proofs.list_mut(kind);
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
                .list_mut(kind)
                .reserve_exact(next - capacity);
        }
        self.local_row_backings.proofs.list_mut(kind).push(row);
        self.local_row_backings.index.insert(key, index);
        Ok(())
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
