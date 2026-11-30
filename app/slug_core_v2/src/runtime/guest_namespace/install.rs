//! Stream the certified namespace into a private, empty runtime backing.
use std::io;
use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::runtime::dice::source_service::SourceCounter;
use crate::runtime::dice::source_service::SourceServiceScope;
use crate::runtime::repository_physical_root::PhysicalRootError;
use crate::runtime::repository_root_io::RootIo;
use crate::runtime::repository_root_io::RootIoLimits;
use crate::runtime::repository_root_io::WriteMode;

impl PreparedGuestNamespaceViewLease {
    pub(in crate::runtime) fn seed_runtime(
        &self,
        directory: &File,
        scope: &SourceServiceScope,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        let limits = self.facts().policy().limits();
        let root = RootIo::new(
            directory,
            RootIoLimits {
                max_path_bytes: limits.max_path_bytes,
                max_name_bytes: 255,
                max_depth: limits.max_depth,
                max_entries: limits.max_entries,
                max_directory_name_bytes: limits.max_descriptor_bytes,
                max_file_bytes: slug_workspace_v2::InputImageLimits::default().max_file_bytes,
                max_link_bytes: limits.max_path_bytes,
            },
        )?;
        for node in self.facts().nodes() {
            if !self.is_valid() || !active() {
                return Err(PhysicalRootError::Snapshot);
            }
            let path = relative(node)?;
            match node.kind() {
                GuestNamespaceNodeKind::Directory => root.ensure_directory(path, 0o755)?,
                GuestNamespaceNodeKind::RegularFile(digest) if node.read_only() => {
                    scope.charge(SourceCounter::WrittenBytes, digest.size_bytes())?;
                    root.write_file_chunks(
                        path,
                        digest.size_bytes(),
                        node.mode(),
                        WriteMode::CreateNew,
                        active,
                        |write| {
                            self.read_regular(
                                node.path(),
                                &mut |chunk| write(chunk).map_err(Into::into),
                                active,
                            )
                            .map_err(|_| io::Error::other("certified runtime file refused"))
                        },
                    )?;
                }
                // The writable instance is populated by the selected scratch
                // volume. Readonly scratch executables stay in this image.
                GuestNamespaceNodeKind::RegularFile(_) => {}
                GuestNamespaceNodeKind::Symlink => {
                    let literal = self
                        .read_link(node.path())
                        .map_err(|_| PhysicalRootError::Snapshot)?;
                    let parent =
                        root.open_directory(path.parent().ok_or(PhysicalRootError::Snapshot)?)?;
                    let name = path.file_name().ok_or(PhysicalRootError::Snapshot)?;
                    nix::unistd::symlinkat(literal, &parent, name).map_err(io::Error::from)?;
                    drop(parent);
                    let mut bytes = [0u8; 4097];
                    if root.read_link(path, &mut bytes)? != literal.as_bytes() {
                        return Err(PhysicalRootError::Snapshot);
                    }
                }
            }
        }
        // Every write is finished before applying the certified directory
        // modes, including directories that deny traversal.
        for node in self.facts().nodes().iter().rev() {
            if !self.is_valid() || !active() {
                return Err(PhysicalRootError::Snapshot);
            }
            if node.kind() == GuestNamespaceNodeKind::Directory {
                root.open_directory(relative(node)?)?
                    .set_permissions(std::fs::Permissions::from_mode(node.mode()))?;
            }
        }
        Ok(())
    }
}

fn relative(node: &GuestNamespaceNode) -> Result<&Path, PhysicalRootError> {
    Ok(Path::new(
        node.path()
            .strip_prefix('/')
            .ok_or(PhysicalRootError::Snapshot)?,
    ))
}
