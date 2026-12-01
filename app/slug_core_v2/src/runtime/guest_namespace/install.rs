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
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn certifies_native_tool_tree(
        &self,
        root: &crate::runtime::repository_physical_root::RepositoryPhysicalRoot,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<bool, PhysicalRootError> {
        use sha2::Digest as _;
        use slug_bzlmod_v2::RepositoryWorkspaceNode;
        use slug_workspace_v2::InputImageEntryKind;

        if !self.is_valid() || !self.authorizes_command_scope(scope) {
            return Err(PhysicalRootError::Reservation);
        }
        root.check_origin(scope, active)?;
        let path = root.anchor().root();
        let Some((role, image)) = self
            .facts()
            .profile()
            .tool_sources()
            .sources()
            .enumerate()
            .filter_map(|(role, source)| Some((role, source.label_metadata()?.image())))
            .find(|(_, image)| {
                image.namespace() == root.anchor().namespace()
                    && image.anchor_root() == path
                    && image.source_root() == path
            })
        else {
            return Ok(false);
        };
        let tree = root.state();
        if !tree.source_bindings().is_empty() || tree.entries().len() != image.entries().len() {
            return Ok(false);
        }
        let mut count = 0;
        for node in self
            .facts()
            .nodes()
            .iter()
            .filter(|node| Path::new(node.path()).starts_with(path.as_path()))
        {
            if !active() {
                return Err(PhysicalRootError::Inactive);
            }
            let GuestNamespaceBinding::ToolImage { role: owner, entry } = node.binding() else {
                return Ok(false);
            };
            let Some(certified) = image.entries().get(entry).filter(|_| owner == role) else {
                return Ok(false);
            };
            let path = Path::new(node.path());
            let relative = path.strip_prefix(image.source_root().as_path()).unwrap();
            let Some(native) = relative.to_str().and_then(|name| tree.entry(name)) else {
                return Ok(false);
            };
            if !node.read_only()
                || path != certified.path().as_path()
                || node.mode() != certified.mode()
                || node.mode() & 0o7777 != u32::from(native.mode())
            {
                return Ok(false);
            }
            let same = match (node.kind(), certified.kind(), native.node()) {
                (
                    GuestNamespaceNodeKind::Directory,
                    InputImageEntryKind::Directory,
                    RepositoryWorkspaceNode::Directory,
                ) => true,
                (
                    GuestNamespaceNodeKind::RegularFile(guest),
                    InputImageEntryKind::RegularFile(expected),
                    RepositoryWorkspaceNode::File(body),
                ) if guest == expected && expected.size_bytes() == body.len() as u64 => {
                    let mut hash = sha2::Sha256::new();
                    body.try_for_each_chunk(&mut |bytes| {
                        if !active() {
                            return Err(PhysicalRootError::Inactive);
                        }
                        hash.update(bytes);
                        Ok(())
                    })?;
                    let digest: [u8; 32] = hash.finalize().into();
                    expected.sha256() == &digest
                }
                (
                    GuestNamespaceNodeKind::Symlink,
                    InputImageEntryKind::Symlink,
                    RepositoryWorkspaceNode::Link(target),
                ) => {
                    self.facts().link_target(node) == Some(target.as_str())
                        && certified.link_target() == Some(Path::new(target.as_str()))
                }
                _ => false,
            };
            if !same {
                return Ok(false);
            }
            count += 1;
        }
        root.check_origin(scope, active)?;
        Ok(count == image.entries().len() && count != 0)
    }

    pub(in crate::runtime) fn extends_runtime(
        &self,
        lower: &ObservedGuestNamespaceFacts,
        active: &dyn Fn() -> bool,
    ) -> Result<bool, PhysicalRootError> {
        let current = self.facts();
        let mut nodes = current
            .nodes()
            .iter()
            .filter(|node| installed(node))
            .peekable();
        for base in lower.nodes().iter().filter(|node| installed(node)) {
            if !self.is_valid() || !active() {
                return Err(PhysicalRootError::Snapshot);
            }
            while nodes.peek().is_some_and(|next| next.path() < base.path()) {
                nodes.next();
            }
            let Some(next) = nodes.next() else {
                return Ok(false);
            };
            if next.path() != base.path()
                || next.kind() != base.kind()
                || next.mode() != base.mode()
                || (base.kind() == GuestNamespaceNodeKind::Symlink
                    && current.link_target(next) != lower.link_target(base))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(in crate::runtime) fn seed_runtime(
        &self,
        directory: &File,
        scope: &SourceServiceScope,
        lower: Option<&ObservedGuestNamespaceFacts>,
        native_roots: &[&Path],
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
        let mut reused = lower
            .into_iter()
            .flat_map(|facts| facts.nodes())
            .filter(|node| installed(node))
            .peekable();
        for node in self.facts().nodes() {
            if !self.is_valid() || !active() {
                return Err(PhysicalRootError::Snapshot);
            }
            if !installed(node) {
                continue;
            }
            let was_reused = reused.next_if(|base| base.path() == node.path()).is_some();
            if native_roots.iter().any(|root| {
                Path::new(node.path())
                    .strip_prefix(root)
                    .is_ok_and(|suffix| !suffix.as_os_str().is_empty())
            }) {
                continue;
            }
            if was_reused {
                // The current certificate is still live evidence. Rechecking
                // it reads the source and verifies its digest without copying it.
                match node.kind() {
                    GuestNamespaceNodeKind::Directory => {}
                    GuestNamespaceNodeKind::RegularFile(_) => self
                        .read_regular(node.path(), &mut |_| Ok(()), active)
                        .map_err(|_| PhysicalRootError::Snapshot)?,
                    GuestNamespaceNodeKind::Symlink => {
                        self.read_link(node.path())
                            .map_err(|_| PhysicalRootError::Snapshot)?;
                    }
                }
                continue;
            }
            let path = relative(node)?;
            if lower.is_some() && node.kind() != GuestNamespaceNodeKind::Directory {
                root.ensure_directory(path.parent().ok_or(PhysicalRootError::Snapshot)?, 0o755)?;
            }
            match node.kind() {
                GuestNamespaceNodeKind::Directory => root.ensure_directory(path, 0o755)?,
                GuestNamespaceNodeKind::RegularFile(digest) => {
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
                if native_roots.iter().any(|root| {
                    Path::new(node.path())
                        .strip_prefix(root)
                        .is_ok_and(|suffix| !suffix.as_os_str().is_empty())
                }) {
                    continue;
                }
                let file = match root.open_directory(relative(node)?) {
                    Ok(file) => file,
                    Err(error) if lower.is_some() && error.kind() == io::ErrorKind::NotFound => {
                        continue;
                    }
                    Err(error) => return Err(error.into()),
                };
                file.set_permissions(std::fs::Permissions::from_mode(node.mode()))?;
            }
        }
        Ok(())
    }
}

fn installed(node: &GuestNamespaceNode) -> bool {
    node.read_only() || !matches!(node.kind(), GuestNamespaceNodeKind::RegularFile(_))
}

fn relative(node: &GuestNamespaceNode) -> Result<&Path, PhysicalRootError> {
    Ok(Path::new(
        node.path()
            .strip_prefix('/')
            .ok_or(PhysicalRootError::Snapshot)?,
    ))
}
