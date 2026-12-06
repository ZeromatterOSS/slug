//! Descriptor custody for sealed workspace reads.

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use std::sync::RwLock;

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use mount_lease::archive_read_group::ArchiveReadGroup;

use super::*;

#[derive(Debug)]
pub(super) enum ReadRootFile {
    Tmpfs(File),
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    Archive(RwLock<ArchiveReadStorage>),
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Debug, Clone)]
pub(super) enum ArchiveReadStorage {
    Direct(Arc<ArchiveReadFile>),
    Grouped {
        group: Arc<ArchiveReadGroup>,
        slot: usize,
    },
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Debug)]
pub(super) struct ArchiveReadFile {
    pub(super) file: File,
    _credit: ResourceCredit,
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl ArchiveReadFile {
    pub(super) fn new(file: File, credit: ResourceCredit) -> Arc<Self> {
        Arc::new(Self {
            file,
            _credit: credit,
        })
    }
}

impl ReadRootFile {
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn archive(
        file: File,
        credit: Arc<ResourceCredit>,
    ) -> Result<Self, PhysicalRootError> {
        // Separate descriptor custody from layered metadata before publishing.
        let mut setup = Arc::into_inner(credit).ok_or(PhysicalRootError::Resource)?;
        let descriptor = setup.split_descriptor_credit(1)?;
        let mut read = ArchiveReadFile {
            file,
            _credit: descriptor,
        };
        read._credit
            .bytes
            .try_grow(arc_bytes::<ArchiveReadFile>()?)
            .map_err(|_| PhysicalRootError::Resource)?;
        Ok(Self::Archive(RwLock::new(ArchiveReadStorage::Direct(
            Arc::new(read),
        ))))
    }

    pub(super) fn tmpfs_file(&self) -> Result<&File, PhysicalRootError> {
        match self {
            Self::Tmpfs(file) => Ok(file),
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            Self::Archive(_) => Err(PhysicalRootError::Mode),
        }
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn direct_archive(&self) -> Option<Arc<ArchiveReadFile>> {
        let Self::Archive(storage) = self else {
            return None;
        };
        let storage = storage.read().unwrap_or_else(|poison| poison.into_inner());
        match &*storage {
            ArchiveReadStorage::Direct(read) => Some(read.clone()),
            ArchiveReadStorage::Grouped { .. } => None,
        }
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn publish_group(&self, group: Arc<ArchiveReadGroup>, slot: usize) {
        let Self::Archive(storage) = self else {
            unreachable!("selected layered Archive")
        };
        let mut storage = storage.write().unwrap_or_else(|poison| poison.into_inner());
        // Drop the descriptor and return its credit outside the storage lock.
        let old = std::mem::replace(&mut *storage, ArchiveReadStorage::Grouped { group, slot });
        drop(storage);
        drop(old);
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn replace_archive_file(&mut self, file: File) -> Result<(), PhysicalRootError> {
        let Self::Archive(storage) = self else {
            return Err(PhysicalRootError::Mode);
        };
        let ArchiveReadStorage::Direct(read) = storage
            .get_mut()
            .map_err(|_| PhysicalRootError::Reservation)?
        else {
            return Err(PhysicalRootError::Mode);
        };
        Arc::get_mut(read)
            .ok_or(PhysicalRootError::Reservation)?
            .file = file;
        Ok(())
    }
}

/// An operation borrows the selected immutable view and its exact root.
pub(super) struct WorkspaceRead<'a> {
    pub(super) root: &'a RepositoryPhysicalRoot,
    descriptor: WorkspaceReadFile<'a>,
}

enum WorkspaceReadFile<'a> {
    Tmpfs(&'a File),
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    Pinned(Arc<ArchiveReadFile>),
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    Opened(ArchiveReadFile),
}

impl<'a> WorkspaceRead<'a> {
    pub(super) fn new(root: &'a RepositoryPhysicalRoot) -> Result<Self, PhysicalRootError> {
        let descriptor = match &root.read_file {
            ReadRootFile::Tmpfs(file) => WorkspaceReadFile::Tmpfs(file),
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            ReadRootFile::Archive(storage) => {
                let storage = storage
                    .read()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .clone();
                match storage {
                    ArchiveReadStorage::Direct(read) => WorkspaceReadFile::Pinned(read),
                    ArchiveReadStorage::Grouped { group, slot } => {
                        let credit =
                            root.resources
                                .reserve(arc_bytes::<ArchiveReadFile>()?, 1, 0)?;
                        let file = group.member(slot, root.file_identity())?;
                        WorkspaceReadFile::Opened(ArchiveReadFile {
                            file,
                            _credit: credit,
                        })
                    }
                }
            }
        };
        Ok(Self { root, descriptor })
    }

    pub(super) fn file(&self) -> &File {
        match &self.descriptor {
            WorkspaceReadFile::Tmpfs(file) => file,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            WorkspaceReadFile::Pinned(read) => &read.file,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            WorkspaceReadFile::Opened(read) => &read.file,
        }
    }

    pub(super) fn io(&self) -> Result<RootIo<'_>, PhysicalRootError> {
        Ok(RootIo::new(
            self.file(),
            io_limits(self.root.mode, &self.root.reservation),
        )?)
    }

    pub(super) fn validate(&self) -> Result<u64, PhysicalRootError> {
        self.root.validate_read_file(self.file())
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn into_archive_pin(self) -> Option<Arc<ArchiveReadFile>> {
        match self.descriptor {
            WorkspaceReadFile::Tmpfs(_) => None,
            WorkspaceReadFile::Pinned(read) => Some(read),
            WorkspaceReadFile::Opened(read) => Some(Arc::new(read)),
        }
    }
}
