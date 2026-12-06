//! Descriptor custody for sealed workspace reads.

use super::*;

#[derive(Debug)]
pub(super) enum ReadRootFile {
    Tmpfs(File),
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    Archive(Arc<ArchiveReadFile>),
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
        // The builder has finished the layered setup and no longer shares its
        // acquisition debit. Reuse that debit for the published read file.
        let credit = Arc::into_inner(credit).ok_or(PhysicalRootError::Resource)?;
        Ok(Self::Archive(ArchiveReadFile::new(file, credit)))
    }

    pub(super) fn file(&self) -> &File {
        match self {
            Self::Tmpfs(file) => file,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            Self::Archive(read) => &read.file,
        }
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn replace_archive_file(&mut self, file: File) -> Result<(), PhysicalRootError> {
        let Self::Archive(read) = self else {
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
}

impl<'a> WorkspaceRead<'a> {
    pub(super) fn file(&self) -> &File {
        self.root.read_file.file()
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
    pub(super) fn archive_pin(&self) -> Option<Arc<ArchiveReadFile>> {
        match &self.root.read_file {
            ReadRootFile::Tmpfs(_) => None,
            ReadRootFile::Archive(read) => Some(read.clone()),
        }
    }
}
