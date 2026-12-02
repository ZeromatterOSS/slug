//! One dense list of distinct file stores per sealed arena.
use std::mem::size_of;

use super::owner_file_stores::FileStore;
use super::*;
use crate::AnalysisValueKind;
use crate::FilesToRunProvider;
use crate::ProviderValue;
use crate::RetainedRunfiles;

#[derive(Debug, Default)]
pub(super) struct LocalFileBackings {
    stores: fxhash::FxHashMap<usize, u32>,
    repeated_visits: usize,
}

#[derive(Debug, allocative::Allocative)]
pub(super) struct FileBacking {
    // The arena's checked native provider rows own these exact allocations.
    pub(super) key: usize,
    pub(super) visits: u32,
}

#[derive(Debug, allocative::Allocative)]
pub(in crate::published_value) struct FileBackings {
    pub(super) stores: Vec<FileBacking>,
    pub(super) repeated_visits: usize,
}

impl FileBackings {
    pub(in crate::published_value) fn is_empty(&self) -> bool {
        self.stores.is_empty()
    }
}

impl PublishedValueArenaBuilder {
    pub(super) fn index_file_backings(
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
        let key = store.identity();
        let stores = &self.local_file_backings.stores;
        if let Some(prior) = stores.get(&key) {
            if *prior != visits {
                return Err(PublishedValueError::Invalid(
                    "local file backing certificate",
                ));
            }
            self.local_file_backings.repeated_visits = self
                .local_file_backings
                .repeated_visits
                .checked_add(visits as usize)
                .ok_or(PublishedValueError::Limit("local file backing visits"))?;
            return Ok(());
        }
        self.charge_visit()?;
        let stores = &self.local_file_backings.stores;
        if stores.len() == stores.capacity() {
            let buckets = ((stores.len() + 1) * 4).next_power_of_two().max(4);
            let bytes = buckets * (size_of::<(usize, u32)>() + 1) + 32;
            self.producer_scratch().charge_bytes(bytes)?;
            self.local_file_backings.stores.reserve(1);
        }
        self.local_file_backings.stores.insert(key, visits);
        Ok(())
    }

    pub(super) fn finish_file_backings(&mut self) -> Result<FileBackings, PublishedValueError> {
        let local = std::mem::take(&mut self.local_file_backings);
        // Hash iteration scans empty buckets. Pay the complete scan and the
        // compact result before allocating, while the scratch map lives.
        for _ in 0..local.stores.capacity().saturating_mul(2) {
            self.charge_visit()?;
        }
        self.charge_bytes(local.stores.len() * size_of::<FileBacking>())?;
        let mut stores = Vec::with_capacity(local.stores.len());
        stores.extend(
            local
                .stores
                .into_iter()
                .map(|(key, visits)| FileBacking { key, visits }),
        );
        Ok(FileBackings {
            stores,
            repeated_visits: local.repeated_visits,
        })
    }
}

#[cfg(test)]
#[path = "file_backing_accounting_tests.rs"]
mod tests;
