//! A dense list of immutable allocations guarded by checked rows of one arena.
use std::mem::size_of;

use super::owner_file_stores::FileStore;
use super::*;
use crate::AnalysisArtifact;
use crate::AnalysisValueKind;
use crate::FilesToRunProvider;
use crate::ProviderValue;
use crate::RetainedRunfiles;

#[derive(Debug, Default)]
pub(super) struct LocalRowBackings {
    stores: fxhash::FxHashMap<usize, RowBackingBody>,
    repeated_visits: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, allocative::Allocative)]
pub(super) enum RowBackingKind {
    FileStore,
    ArtifactOwner,
    ArtifactOutput,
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

#[derive(Debug, allocative::Allocative)]
pub(in crate::published_value) struct RowBackings {
    pub(super) stores: Vec<RowBacking>,
    pub(super) repeated_visits: usize,
}

impl RowBackings {
    pub(in crate::published_value) fn is_empty(&self) -> bool {
        self.stores.is_empty()
    }
}

impl PublishedValueArenaBuilder {
    pub(super) fn index_row_backings(
        &mut self,
        row: &PublishedNode,
    ) -> Result<(), PublishedValueError> {
        match row {
            PublishedNode::Native(atom) => match atom.value().kind() {
                AnalysisValueKind::Depset(files) => {
                    self.index_file_store(FileStore::Files(files))?
                }
                AnalysisValueKind::Runfiles(runfiles) => {
                    self.index_runfiles(runfiles.retained())?
                }
                AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output }) => {
                    self.charge_visit()?;
                    self.index_row_backing(
                        owner.storage_identity(),
                        RowBackingKind::ArtifactOwner,
                        super::super::native::configured_key_label_visits(owner),
                    )?;
                    self.charge_visit()?;
                    self.index_row_backing(
                        output.storage_identity(),
                        RowBackingKind::ArtifactOutput,
                        1,
                    )?;
                }
                _ => {}
            },
            PublishedNode::Provider(provider) => {
                if let Some(files) = &provider.files_to_run {
                    self.index_files_to_run(&files.0)?;
                }
            }
            PublishedNode::ConfiguredTarget { providers, .. } => {
                for provider in &**providers {
                    self.charge_visit()?;
                    let PublishedTargetProvider::Native { provider, .. } = provider else {
                        continue;
                    };
                    match provider.value() {
                        ProviderValue::DefaultInfo(default) => {
                            self.index_file_store(FileStore::Files(default.files()))?;
                            self.index_runfiles(&default.default_runfiles)?;
                            self.index_runfiles(&default.data_runfiles)?;
                            self.index_files_to_run(&default.files_to_run)?;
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
        if visits == 0 {
            return Ok(());
        }
        self.index_row_backing(store.identity(), RowBackingKind::FileStore, visits)
    }

    fn index_row_backing(
        &mut self,
        key: usize,
        kind: RowBackingKind,
        visits: u32,
    ) -> Result<(), PublishedValueError> {
        let body = RowBackingBody { kind, visits };
        let stores = &self.local_row_backings.stores;
        if let Some(prior) = stores.get(&key) {
            if *prior != body {
                return Err(PublishedValueError::Invalid(
                    "local row backing certificate",
                ));
            }
            self.local_row_backings.repeated_visits = self
                .local_row_backings
                .repeated_visits
                .checked_add(visits as usize)
                .ok_or(PublishedValueError::Limit("local row backing visits"))?;
            return Ok(());
        }
        self.charge_visit()?;
        let stores = &self.local_row_backings.stores;
        if stores.len() == stores.capacity() {
            let buckets = ((stores.len() + 1) * 4).next_power_of_two().max(4);
            let bytes = buckets * (size_of::<(usize, RowBackingBody)>() + 1) + 32;
            self.producer_scratch().charge_bytes(bytes)?;
            self.local_row_backings.stores.reserve(1);
        }
        self.local_row_backings.stores.insert(key, body);
        Ok(())
    }

    pub(super) fn finish_row_backings(&mut self) -> Result<RowBackings, PublishedValueError> {
        let local = std::mem::take(&mut self.local_row_backings);
        // Hash iteration scans empty buckets. Pay the complete scan and the
        // compact result before allocating, while the scratch map lives.
        for _ in 0..local.stores.capacity().saturating_mul(2) {
            self.charge_visit()?;
        }
        self.charge_bytes(local.stores.len() * size_of::<RowBacking>())?;
        let mut stores = Vec::with_capacity(local.stores.len());
        stores.extend(
            local
                .stores
                .into_iter()
                .map(|(key, body)| RowBacking { key, body }),
        );
        Ok(RowBackings {
            stores,
            repeated_visits: local.repeated_visits,
        })
    }
}

#[cfg(test)]
#[path = "row_backing_accounting_tests.rs"]
mod tests;
