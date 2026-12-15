use super::*;

pub(super) const REPO_BOUNDARY: &str = "REPO.bazel";
const REPO_BOUNDARIES: [&str; 4] = [
    "WORKSPACE.bazel",
    "WORKSPACE",
    "MODULE.bazel",
    REPO_BOUNDARY,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative)]
pub enum RepositoryWorkspaceMode {
    Archive,
    Process,
}

/// Literal symlink text is preserved. External targets require an exact Source
/// binding in the same immutable state; resolution handles internal links,
/// one-way Source transitions, missing targets and cycles separately.
#[derive(Clone, PartialEq, Eq, Allocative)]
pub enum RepositoryWorkspaceNode {
    Directory,
    File(RepositoryWorkspaceBody),
    Link(CompactString),
}
impl fmt::Debug for RepositoryWorkspaceNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Directory => f.write_str("Directory"),
            Self::File(body) => f.debug_tuple("FileBytes").field(&body.len()).finish(),
            Self::Link(target) => f.debug_tuple("LinkBytes").field(&target.len()).finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct RepositoryWorkspaceEntry {
    path: CompactString,
    mode: u16,
    node: RepositoryWorkspaceNode,
}
impl RepositoryWorkspaceEntry {
    /// Transfers already-budgeted snapshot data; does not copy its body/path.
    pub fn new(
        path: CompactString,
        mode: u16,
        node: RepositoryWorkspaceNode,
    ) -> Result<Self, RepositoryWorkspaceError> {
        if !valid_relative(&path, true) || mode & !0o7777 != 0 {
            return Err(RepositoryWorkspaceError::InvalidPath);
        }
        Ok(Self { path, mode, node })
    }
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn mode(&self) -> u16 {
        self.mode
    }
    pub fn node(&self) -> &RepositoryWorkspaceNode {
        &self.node
    }
    pub(super) fn body_mut(&mut self) -> Option<&mut RepositoryWorkspaceBody> {
        match &mut self.node {
            RepositoryWorkspaceNode::File(body) => Some(body),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Allocative)]
pub struct RepositoryWorkspaceState {
    reservation: Arc<RepositoryWorkspaceReservation>,
    mode: RepositoryWorkspaceMode,
    entries: Arc<[RepositoryWorkspaceEntry]>,
    source_bindings: Arc<[RepositoryWorkspaceReadView]>,
    // Realizations share the digest with this immutable state. The cache is
    // derived data and never participates in structural equality.
    source_digest: std::sync::OnceLock<[u8; 32]>,
}
impl PartialEq for RepositoryWorkspaceState {
    fn eq(&self, other: &Self) -> bool {
        self.reservation == other.reservation
            && self.mode == other.mode
            && self.entries == other.entries
            && self.source_bindings == other.source_bindings
    }
}
impl Eq for RepositoryWorkspaceState {}

impl RepositoryWorkspaceState {
    pub(super) fn source_digest(&self) -> [u8; 32] {
        *self.source_digest.get_or_init(|| {
            crate::source_preparation::workspace_identity::derive_workspace_source_digest(self)
        })
    }

    pub(crate) fn remember_source_digest(&self, digest: [u8; 32]) {
        let stored = self.source_digest.get_or_init(|| digest);
        debug_assert_eq!(stored, &digest);
    }

    pub(super) fn source_digest_verification(
        &self,
    ) -> Option<crate::source_preparation::WorkspaceSourceDigestVerification<'_>> {
        self.source_digest
            .get()
            .is_none()
            .then(|| crate::source_preparation::WorkspaceSourceDigestVerification::new(self))
    }

    /// Intrinsic allocation paid by every retained state, including empty trees.
    /// This is also the history-count floor; no separate version policy exists.
    pub(super) fn minimum_metadata_bytes() -> Result<usize, RepositoryWorkspaceError> {
        add(
            Self::state_arc_storage_bytes()?,
            array_bytes::<RepositoryWorkspaceEntry>(1)?,
        )
    }

    fn state_arc_storage_bytes() -> Result<usize, RepositoryWorkspaceError> {
        add(
            std::mem::size_of::<Self>(),
            2 * std::mem::size_of::<usize>(),
        )
    }

    /// The same state and entry allocations are shared by the native owners.
    /// A generated boundary's existing quote pays only logical name lengths.
    pub(super) fn shareable_entry_storage_bytes(
        &self,
        generated_boundary: bool,
    ) -> Result<usize, RepositoryWorkspaceError> {
        let mut bytes = add(
            Self::state_arc_storage_bytes()?,
            array_bytes::<RepositoryWorkspaceEntry>(self.entries.len())?,
        )?;
        let paid_string = |value: &CompactString| {
            if !value.is_heap_allocated() {
                0
            } else if generated_boundary {
                value.len().min(value.capacity())
            } else {
                value.capacity()
            }
        };
        for entry in self.entries.iter() {
            bytes = add(bytes, paid_string(&entry.path))?;
            if let RepositoryWorkspaceNode::Link(target) = entry.node() {
                bytes = add(bytes, paid_string(target))?;
            }
        }
        Ok(bytes)
    }

    pub fn reservation(&self) -> &Arc<RepositoryWorkspaceReservation> {
        &self.reservation
    }
    pub fn mode(&self) -> RepositoryWorkspaceMode {
        self.mode
    }
    pub fn entries(&self) -> &[RepositoryWorkspaceEntry] {
        &self.entries
    }
    pub fn entry(&self, path: &str) -> Option<&RepositoryWorkspaceEntry> {
        self.entry_index(path).map(|index| &self.entries[index])
    }

    /// Index into this state's immutable ordered entries and their side tables.
    pub fn entry_index(&self, path: &str) -> Option<usize> {
        self.entries
            .binary_search_by(|entry| entry.path().cmp(path))
            .ok()
    }

    /// Bazel tests existence following symlinks after the rule returns.
    pub(super) fn needs_default_repo_boundary(&self) -> Result<bool, RepositoryWorkspaceError> {
        let entries = REPO_BOUNDARIES
            .into_iter()
            .filter_map(|path| self.entry(path));
        if entries
            .clone()
            .any(|entry| !matches!(entry.node(), RepositoryWorkspaceNode::Link(_)))
        {
            return Ok(false);
        }
        let mut unresolved = None;
        for entry in entries {
            match self.exists(entry.path()) {
                Ok(true) => return Ok(false),
                Ok(false) => {}
                Err(error) => {
                    unresolved = Some(error);
                }
            }
        }
        if let Some(error) = unresolved {
            return Err(error);
        }
        if self.entry(REPO_BOUNDARY).is_some() {
            return Err(RepositoryWorkspaceError::RepoBoundaryCollision);
        }
        Ok(true)
    }

    /// Additional owned storage; cloned body, source and reservation owners
    /// retain their existing allocations through the original transcript.
    pub(super) fn repo_boundary_storage(&self) -> Result<(usize, usize), RepositoryWorkspaceError> {
        let (max_entries, max_names, _) = state_limits(self.mode);
        let count = add(self.entries.len(), 1)?;
        let mut names = REPO_BOUNDARY.len();
        for entry in self.entries() {
            names = add(names, entry.path().len())?;
            if let RepositoryWorkspaceNode::Link(target) = entry.node() {
                names = add(names, target.len())?;
            }
        }
        let absolute_bytes = self.reservation.display_root().as_path().as_os_str().len();
        if count > max_entries
            || names > max_names
            || add(absolute_bytes, REPO_BOUNDARY.len() + 1)? > 4096
        {
            return Err(RepositoryWorkspaceError::StateLimit);
        }
        let rows = array_bytes::<RepositoryWorkspaceEntry>(count)?;
        let scratch = count
            .checked_mul(std::mem::size_of::<RepositoryWorkspaceEntry>())
            .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
        let empty_body = array_bytes::<u8>(0)?;
        let retained = add(array_bytes::<Self>(1)?, add(rows, add(names, empty_body)?)?)?;
        Ok((retained, scratch))
    }

    pub(super) fn with_default_repo_boundary(
        &self,
        marker: RepositoryWorkspaceEntry,
    ) -> Result<Self, RepositoryWorkspaceError> {
        let index = self
            .entries
            .binary_search_by(|entry| entry.path().cmp(REPO_BOUNDARY))
            .err()
            .ok_or(RepositoryWorkspaceError::RepoBoundaryCollision)?;
        let mut entries = Vec::with_capacity(self.entries.len() + 1);
        entries.extend_from_slice(&self.entries[..index]);
        entries.push(marker);
        entries.extend_from_slice(&self.entries[index..]);
        Ok(Self {
            reservation: self.reservation.clone(),
            mode: self.mode,
            entries: entries.into(),
            source_bindings: self.source_bindings.clone(),
            source_digest: Default::default(),
        })
    }

    pub fn source_bindings(&self) -> &[RepositoryWorkspaceReadView] {
        &self.source_bindings
    }
    pub fn visit_read_views(&self, visit: &mut impl FnMut(&RepositoryWorkspaceReadView)) {
        for view in self.source_bindings.iter() {
            visit(view);
        }
    }

    /// Complete state/entry/path/link and reservation guard, excluding the
    /// allocations owned by File bodies. Borrows existing storage only.
    #[doc(hidden)]
    pub fn retained_metadata_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        add(
            self.reservation.metadata()?,
            add(
                Self::validate_base(&self.reservation, self.mode, &self.entries)?,
                state_sources::BindingSelection::for_state(self)?.owned_bytes()?,
            )?,
        )
    }

    /// Complete conservative retained state guard. Every File occurrence pays
    /// its full Arc allocation header, padding and payload, even when shared.
    #[doc(hidden)]
    pub fn retained_storage_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        let mut bytes = self.retained_metadata_bytes()?;
        for entry in self.entries.iter() {
            if let RepositoryWorkspaceNode::File(body) = entry.node() {
                bytes = add(bytes, body.retained_storage_bytes())?;
            }
        }
        add(
            bytes,
            read_views::source_storage_bytes(|visit| self.visit_read_views(&mut |v| visit(v)))?,
        )
    }

    pub fn storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let mut owned = self.retained_metadata_bytes()?;
        for entry in self.entries.iter() {
            if let RepositoryWorkspaceNode::File(body) = entry.node() {
                owned = add(owned, body.retained_storage_bytes())?;
            }
        }
        RepositoryWorkspaceStoragePartition::new(
            owned,
            read_views::source_storage_bytes(|visit| self.visit_read_views(&mut |v| visit(v)))?,
        )
    }

    pub(super) fn from_admitted(
        reservation: Arc<RepositoryWorkspaceReservation>,
        mode: RepositoryWorkspaceMode,
        entries: Vec<RepositoryWorkspaceEntry>,
    ) -> Self {
        Self {
            reservation,
            mode,
            entries: entries.into(),
            source_bindings: Arc::from([]),
            source_digest: Default::default(),
        }
    }
    pub(super) fn from_admitted_with_sources(
        reservation: Arc<RepositoryWorkspaceReservation>,
        mode: RepositoryWorkspaceMode,
        entries: Vec<RepositoryWorkspaceEntry>,
        source_bindings: Vec<RepositoryWorkspaceReadView>,
    ) -> Self {
        Self {
            reservation,
            mode,
            entries: entries.into(),
            source_bindings: source_bindings.into(),
            source_digest: Default::default(),
        }
    }
    pub(super) fn validate(
        reservation: &RepositoryWorkspaceReservation,
        mode: RepositoryWorkspaceMode,
        entries: &[RepositoryWorkspaceEntry],
    ) -> Result<usize, RepositoryWorkspaceError> {
        add(
            Self::validate_base(reservation, mode, entries)?,
            state_sources::BindingSelection::new(reservation, entries, std::iter::empty())?
                .owned_bytes()?,
        )
    }
    pub(super) fn validate_base(
        reservation: &RepositoryWorkspaceReservation,
        mode: RepositoryWorkspaceMode,
        entries: &[RepositoryWorkspaceEntry],
    ) -> Result<usize, RepositoryWorkspaceError> {
        let process = mode == RepositoryWorkspaceMode::Process;
        let (max_entries, max_names, max_body) = state_limits(mode);
        if entries.is_empty() || entries.len() > max_entries {
            return Err(RepositoryWorkspaceError::StateLimit);
        }
        if entries[0].path() != "" || entries[0].node != RepositoryWorkspaceNode::Directory {
            return Err(RepositoryWorkspaceError::MissingRoot);
        }
        let root = reservation
            .display_root
            .as_path()
            .to_str()
            .ok_or(RepositoryWorkspaceError::InvalidPath)?;
        let mut names = 0usize;
        let mut bodies = 0u64;
        let additional_entries = array_bytes::<RepositoryWorkspaceEntry>(entries.len())?
            .checked_sub(array_bytes::<RepositoryWorkspaceEntry>(1)?)
            .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
        let mut metadata = add(Self::minimum_metadata_bytes()?, additional_entries)?;
        for (index, entry) in entries.iter().enumerate() {
            let path = entry.path();
            if !valid_relative(path, true) || entry.mode & !0o7777 != 0 {
                return Err(RepositoryWorkspaceError::InvalidPath);
            }
            if index > 0 {
                if entries[index - 1].path() >= path {
                    return Err(RepositoryWorkspaceError::NonCanonicalEntries);
                }
                let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
                let parent_entry = entries[..index]
                    .binary_search_by(|entry| entry.path().cmp(parent))
                    .ok()
                    .map(|i| &entries[i]);
                if parent_entry.is_none_or(|entry| entry.node != RepositoryWorkspaceNode::Directory)
                {
                    return Err(RepositoryWorkspaceError::MissingParent);
                }
            }
            let absolute_len = add(
                root.len(),
                if path.is_empty() {
                    0
                } else {
                    add(1, path.len())?
                },
            )?;
            if absolute_len > 4096 || (process && !path.is_empty() && path.split('/').count() > 64)
            {
                return Err(RepositoryWorkspaceError::StateLimit);
            }
            names = add(names, path.len())?;
            metadata = add(metadata, entry.path.capacity())?;
            match &entry.node {
                RepositoryWorkspaceNode::Directory => {}
                RepositoryWorkspaceNode::File(body) => {
                    bodies = bodies
                        .checked_add(body.len() as u64)
                        .ok_or(RepositoryWorkspaceError::StateLimit)?;
                }
                RepositoryWorkspaceNode::Link(target) => {
                    if target.is_empty() || target.len() > 4096 || target.contains(['\0', '\\']) {
                        return Err(RepositoryWorkspaceError::InvalidPath);
                    }
                    let relative = if target.starts_with('/') {
                        target
                            .strip_prefix(root)
                            .and_then(|tail| {
                                if tail.is_empty() {
                                    Some("")
                                } else {
                                    tail.strip_prefix('/')
                                }
                            })
                            .unwrap_or("")
                    } else {
                        target.as_str()
                    };
                    let mut depth = if target.starts_with('/') {
                        0
                    } else {
                        path.rsplit_once('/')
                            .map_or(0, |(parent, _)| parent.split('/').count())
                    };
                    for part in relative.split('/') {
                        match part {
                            "" | "." => {}
                            ".." => {
                                depth = depth
                                    .checked_sub(1)
                                    .ok_or(RepositoryWorkspaceError::InvalidPath)?;
                            }
                            _ => {
                                depth = add(depth, 1)?;
                            }
                        }
                    }
                    names = add(names, target.len())?;
                    metadata = add(metadata, target.capacity())?;
                }
            }
        }
        if names > max_names || bodies > max_body {
            return Err(RepositoryWorkspaceError::StateLimit);
        }
        Ok(metadata)
    }
}

fn state_limits(mode: RepositoryWorkspaceMode) -> (usize, usize, u64) {
    match mode {
        RepositoryWorkspaceMode::Process => (
            REPOSITORY_WORKSPACE_PROCESS_ENTRIES,
            REPOSITORY_WORKSPACE_PROCESS_NAMES,
            REPOSITORY_WORKSPACE_PROCESS_BODY_BYTES,
        ),
        RepositoryWorkspaceMode::Archive => (131_072, 4 * 1024 * 1024, 1024 * 1024 * 1024),
    }
}
