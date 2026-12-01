//! Borrowed sequential path resolution over a complete normal namespace table.
use super::*;

const PATH_CAPACITY: usize = 4096;

struct PendingPath {
    bytes: [u8; PATH_CAPACITY],
    cursor: usize,
    len: usize,
}

impl PendingPath {
    fn new(path: &str) -> Self {
        let mut bytes = [0; PATH_CAPACITY];
        bytes[..path.len()].copy_from_slice(path.as_bytes());
        Self {
            bytes,
            cursor: 0,
            len: path.len(),
        }
    }

    fn next(&mut self) -> Option<&str> {
        while self.cursor < self.len && self.bytes[self.cursor] == b'/' {
            self.cursor += 1;
        }
        if self.cursor == self.len {
            return None;
        }
        let start = self.cursor;
        self.cursor += self.bytes[start..self.len]
            .iter()
            .position(|&byte| byte == b'/')
            .unwrap_or(self.len - start);
        // The buffer contains UTF-8 input and link bytes, split only at '/'.
        Some(std::str::from_utf8(&self.bytes[start..self.cursor]).expect("UTF-8 pathname"))
    }

    fn has_tail(&self) -> bool {
        self.cursor < self.len
    }

    fn ends_with_slash(&self) -> bool {
        self.bytes[..self.len].last() == Some(&b'/')
    }

    fn expand(&mut self, target: &str, prefix: usize, max: usize) -> Result<(), GuestLookupError> {
        let len = target.len() + self.len - self.cursor;
        if len > PATH_CAPACITY || len + prefix > max {
            return Err(GuestLookupError::PathLimit);
        }
        self.bytes.copy_within(self.cursor..self.len, target.len());
        self.bytes[..target.len()].copy_from_slice(target.as_bytes());
        self.cursor = 0;
        self.len = len;
        Ok(())
    }
}

impl ObservedGuestNamespaceFacts {
    pub fn lookup(
        &self,
        path: &str,
        operation: GuestNamespaceOperation,
    ) -> Result<&GuestNamespaceNode, GuestLookupError> {
        self.lookup_with(path, operation, &mut |_, _| true)
    }

    pub fn lookup_with(
        &self,
        path: &str,
        operation: GuestNamespaceOperation,
        check: &mut dyn FnMut(&GuestNamespaceNode, GuestDirectoryCheck) -> bool,
    ) -> Result<&GuestNamespaceNode, GuestLookupError> {
        self.lookup_with_absence(path, operation, check, &mut |_, _| true)
    }

    /// Supplies the first absent child relative to its certified parent.
    /// Native callers can corroborate absence before reporting its errno.
    pub fn lookup_with_absence(
        &self,
        path: &str,
        operation: GuestNamespaceOperation,
        check: &mut dyn FnMut(&GuestNamespaceNode, GuestDirectoryCheck) -> bool,
        check_missing: &mut dyn FnMut(&GuestNamespaceNode, &str) -> bool,
    ) -> Result<&GuestNamespaceNode, GuestLookupError> {
        if !path.starts_with('/') || path.as_bytes().contains(&0) {
            return Err(GuestLookupError::InvalidPath);
        }
        let max_path = self.policy().limits().max_path_bytes;
        if path.len() > PATH_CAPACITY || path.len() > max_path {
            return Err(GuestLookupError::PathLimit);
        }
        if matches!(operation, GuestNamespaceOperation::Unsupported)
            || matches!(operation, GuestNamespaceOperation::Access(mask) if mask > 7)
        {
            return Err(GuestLookupError::Unsupported);
        }
        // Physical scratch belongs to the actual service, independently of
        // semantic path admission. RAII also covers callback panic unwinding.
        let _credit = self
            .0
            .get()
            .lookup_budget
            .try_reserve(4352)
            .map_err(|_| GuestLookupError::ObservationRejected)?;
        let mut pending = PendingPath::new(path);
        let root = self
            .node(0)
            .filter(|node| node.path() == "/")
            .ok_or(GuestLookupError::Unowned)?;
        let mut current = root;
        let mut hops = 0;
        let mut traversed = false;
        while let Some(component) = pending.next() {
            traversed = true;
            self.search_directory(current, check)?;
            match component {
                "." => {}
                ".." => {
                    current = self
                        .node(current.parent.unwrap_or(current.index()))
                        .ok_or(GuestLookupError::Unowned)?;
                }
                name => {
                    checked(current, GuestDirectoryCheck::Membership, check)?;
                    let children = self.children(current.index());
                    let position = children.binary_search_by(|index| {
                        let child = &self.nodes()[*index];
                        child
                            .path()
                            .rsplit('/')
                            .next()
                            .unwrap_or("")
                            .as_bytes()
                            .cmp(name.as_bytes())
                    });
                    current = match position {
                        Ok(position) => &self.nodes()[children[position]],
                        Err(_)
                            if current.is_owned_tree()
                                || self.owns_missing_child(current, name) =>
                        {
                            return Err(if check_missing(current, name) {
                                GuestLookupError::Missing
                            } else {
                                GuestLookupError::ObservationRejected
                            });
                        }
                        Err(_) => return Err(GuestLookupError::Unowned),
                    };
                }
            }
            if hops != 0
                && matches!(
                    current.binding(),
                    GuestNamespaceBinding::ScratchEntry { .. }
                        | GuestNamespaceBinding::DataLeaf { .. }
                )
            {
                return Err(GuestLookupError::Unowned);
            }
            // A remaining slash, including a trailing one, makes this link
            // an intermediate component even for lstat and readlink.
            if current.kind() == GuestNamespaceNodeKind::Symlink
                && (pending.has_tail()
                    || !matches!(
                        operation,
                        GuestNamespaceOperation::Lstat | GuestNamespaceOperation::ReadLink
                    ))
            {
                checked(current, GuestDirectoryCheck::Metadata, check)?;
                let (target, limit) = self.link(current).ok_or(GuestLookupError::Unowned)?;
                if hops >= limit {
                    return Err(GuestLookupError::AliasLimit);
                }
                hops += 1;
                let prefix = if target.starts_with('/') {
                    current = root;
                    0
                } else {
                    current = self
                        .node(current.parent.ok_or(GuestLookupError::Unowned)?)
                        .ok_or(GuestLookupError::Unowned)?;
                    let len = current.path().len();
                    len + usize::from(len != 1)
                };
                pending.expand(target, prefix, max_path)?;
            }
        }
        // A final slash requires a directory search; plain stat("/dir") does
        // not require final-directory R/X permission. Root has no parent edge.
        if traversed && pending.ends_with_slash() {
            self.search_directory(current, check)?;
        }
        self.finish_lookup(current, operation, check)
    }

    fn owns_missing_child(&self, parent: &GuestNamespaceNode, name: &str) -> bool {
        // The runtime policy has at most 64 declarations. Borrow those exact
        // spellings on a sparse lookup miss without adding synthetic nodes.
        self.profile()
            .requests()
            .requests()
            .zip(self.profile().images())
            .filter(|(_, image)| image.is_missing_root())
            .any(|(request, _)| {
                let path = request.guest_prefix().as_path();
                path.parent() == Some(std::path::Path::new(parent.path()))
                    && path.file_name() == Some(std::ffi::OsStr::new(name))
            })
    }

    fn search_directory(
        &self,
        node: &GuestNamespaceNode,
        check: &mut dyn FnMut(&GuestNamespaceNode, GuestDirectoryCheck) -> bool,
    ) -> Result<(), GuestLookupError> {
        if node.kind() != GuestNamespaceNodeKind::Directory {
            checked(node, GuestDirectoryCheck::Metadata, check)?;
            return Err(GuestLookupError::NotDirectory);
        }
        checked(node, GuestDirectoryCheck::Traverse, check)?;
        self.permission(node, 1)
    }

    fn permission(&self, node: &GuestNamespaceNode, mask: u8) -> Result<(), GuestLookupError> {
        let policy = self.policy();
        let metadata = node.metadata();
        let shift = if policy.caller_uid() == metadata.uid {
            6
        } else if policy.caller_gid() == metadata.gid {
            3
        } else {
            0
        };
        let available = ((node.mode() >> shift) & 7) as u8;
        if available & mask != mask {
            Err(GuestLookupError::PermissionDenied)
        } else {
            Ok(())
        }
    }

    fn finish_lookup<'a>(
        &self,
        node: &'a GuestNamespaceNode,
        operation: GuestNamespaceOperation,
        check: &mut dyn FnMut(&GuestNamespaceNode, GuestDirectoryCheck) -> bool,
    ) -> Result<&'a GuestNamespaceNode, GuestLookupError> {
        // A backed final node must still match the certificate before even a
        // certified errno can be returned. Metadata checks apply to both file
        // and directory nodes, including denied reads/listings.
        checked(node, GuestDirectoryCheck::Metadata, check)?;
        let directory = node.kind() == GuestNamespaceNodeKind::Directory;
        if matches!(operation, GuestNamespaceOperation::ListDirectory) {
            if !directory {
                return Err(GuestLookupError::NotDirectory);
            }
            self.permission(node, 5)?;
            if node.binding() == GuestNamespaceBinding::DataScaffold {
                return Err(GuestLookupError::Unowned);
            }
            checked(node, GuestDirectoryCheck::Listing, check)?;
            return Ok(node);
        }
        match operation {
            GuestNamespaceOperation::Lstat | GuestNamespaceOperation::Stat => Ok(node),
            GuestNamespaceOperation::Access(mask) => {
                self.permission(node, mask)?;
                if mask & 2 != 0 && node.read_only() {
                    return Err(GuestLookupError::ReadOnly);
                }
                Ok(node)
            }
            GuestNamespaceOperation::ReadRegular => {
                if directory {
                    return Err(GuestLookupError::IsDirectory);
                }
                self.permission(node, 4)?;
                Ok(node)
            }
            GuestNamespaceOperation::ReadLink if node.kind() == GuestNamespaceNodeKind::Symlink => {
                Ok(node)
            }
            GuestNamespaceOperation::ReadLink => Err(GuestLookupError::NotSymlink),
            GuestNamespaceOperation::ListDirectory | GuestNamespaceOperation::Unsupported => {
                Err(GuestLookupError::Unsupported)
            }
        }
    }
}

fn checked(
    node: &GuestNamespaceNode,
    kind: GuestDirectoryCheck,
    check: &mut dyn FnMut(&GuestNamespaceNode, GuestDirectoryCheck) -> bool,
) -> Result<(), GuestLookupError> {
    if check(node, kind) {
        Ok(())
    } else {
        Err(GuestLookupError::ObservationRejected)
    }
}
