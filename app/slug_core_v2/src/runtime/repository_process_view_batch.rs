//! One pre-admitted selected set. Every phase keeps data and setup ownership
//! armed until the existing process worker establishes actual namespace death.
use super::domain::NativeMountDomain;
use super::readonly::FinalizedRepositoryView;
use super::readonly::PendingReadOnlyView;
use super::readonly::ReadOnlyViewAttempt;
use super::readonly::ReadOnlyViewInFlight;
use super::readonly::ViewUseBinding;
use super::*;
use crate::runtime::repository_process_wire as wire;

struct Slot {
    data: Option<Arc<NativeReadViewData>>,
    ready: Option<FinalizedRepositoryView>,
    attempt: Option<ReadOnlyViewAttempt>,
    inflight: Option<ReadOnlyViewInFlight>,
    pending: Option<PendingReadOnlyView>,
}
pub(in crate::runtime::repository_physical_root) struct NativeViewBatch {
    incoming: Vec<(FinalizedRepositoryView, Arc<NativeReadViewData>)>,
    slots: Vec<Slot>,
    entries: Vec<wire::ViewEntry>,
    purpose: BatchUse,
    executor: RootIdentity,
    domain: Arc<NativeMountDomain>,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    binding: Option<Arc<ViewUseBinding>>,
    _credit: Arc<resources::ResourceCredit>,
}
enum BatchUse {
    Repository(Arc<CoveredWorkspaceRequest>),
    Selected(wire::RunMode),
}
pub(in crate::runtime::repository_physical_root) struct RestoredProcessViews {
    pairs: Vec<(FinalizedRepositoryView, Arc<NativeReadViewData>)>,
    _credit: Arc<resources::ResourceCredit>,
}

pub(super) struct MountedToolViews {
    entries: Vec<MountedToolView>,
    _credit: resources::ResourceCredit,
}

pub(super) struct MountedToolView {
    display: std::ffi::CString,
    pub(super) root: File,
    pub(super) identity: RootIdentity,
}

impl MountedToolViews {
    pub(super) fn route<'path>(
        &self,
        path: &'path Path,
    ) -> Option<(&MountedToolView, &'path Path)> {
        self.entries.iter().find_map(|entry| {
            let prefix = Path::new(std::ffi::OsStr::from_bytes(entry.display.as_bytes()));
            path.strip_prefix(prefix).ok().map(|suffix| (entry, suffix))
        })
    }
}
impl RestoredProcessViews {
    pub(in crate::runtime::repository_physical_root) fn pairs(
        &self,
    ) -> &[(FinalizedRepositoryView, Arc<NativeReadViewData>)] {
        &self.pairs
    }
    /// Caller keeps this bundle alive until its pre-admitted command pool owns
    /// every returned element and its retained allocation.
    pub(in crate::runtime::repository_physical_root) fn take_pairs(
        &mut self,
    ) -> Vec<(FinalizedRepositoryView, Arc<NativeReadViewData>)> {
        std::mem::take(&mut self.pairs)
    }
}
impl NativeViewBatch {
    pub(in crate::runtime::repository_physical_root) fn new(
        pairs: Vec<(FinalizedRepositoryView, Arc<NativeReadViewData>)>,
        covered: Arc<CoveredWorkspaceRequest>,
        executor: RootIdentity,
        domain: Arc<NativeMountDomain>,
        scope: Arc<SourceServiceScope>,
        resources: Arc<RepositoryRootResources>,
    ) -> Result<Self, PhysicalRootError> {
        Self::prepare(
            pairs,
            BatchUse::Repository(covered),
            executor,
            domain,
            scope,
            resources,
        )
    }

    pub(super) fn selected(
        pairs: Vec<(FinalizedRepositoryView, Arc<NativeReadViewData>)>,
        mode: wire::RunMode,
        executor: RootIdentity,
        domain: Arc<NativeMountDomain>,
        scope: Arc<SourceServiceScope>,
        resources: Arc<RepositoryRootResources>,
    ) -> Result<Self, PhysicalRootError> {
        if !mode.selected_workspace()
            || pairs.is_empty()
            || pairs.len() > wire::MAX_SELECTED_TOOL_VIEWS
        {
            return Err(PhysicalRootError::Mode);
        }
        Self::prepare(
            pairs,
            BatchUse::Selected(mode),
            executor,
            domain,
            scope,
            resources,
        )
    }

    fn prepare(
        pairs: Vec<(FinalizedRepositoryView, Arc<NativeReadViewData>)>,
        purpose: BatchUse,
        executor: RootIdentity,
        domain: Arc<NativeMountDomain>,
        scope: Arc<SourceServiceScope>,
        resources: Arc<RepositoryRootResources>,
    ) -> Result<Self, PhysicalRootError> {
        let n = pairs.len();
        if n > wire::MAX_VIEWS || pairs.capacity() > wire::MAX_VIEWS {
            return Err(PhysicalRootError::Resource);
        }
        let pair_bytes = std::mem::size_of::<(FinalizedRepositoryView, Arc<NativeReadViewData>)>();
        let bytes = add(
            add(
                std::mem::size_of::<Self>(),
                add(
                    std::mem::size_of::<RestoredProcessViews>(),
                    arc_bytes::<resources::ResourceCredit>()?,
                )?,
            )?,
            add(
                pairs
                    .capacity()
                    .checked_mul(pair_bytes)
                    .ok_or(PhysicalRootError::Resource)?,
                n.checked_mul(
                    std::mem::size_of::<Slot>()
                        + std::mem::size_of::<wire::ViewEntry>()
                        + pair_bytes
                        + 4098,
                )
                .ok_or(PhysicalRootError::Resource)?,
            )?,
        )?;
        let credit = Arc::new(resources.reserve(
            bytes,
            n.checked_mul(8).ok_or(PhysicalRootError::Resource)?,
            0,
        )?);
        // Arm input owners before any subsequent validation/allocation can fail.
        let mut owner = Self {
            incoming: pairs,
            slots: Vec::new(),
            entries: Vec::new(),
            purpose,
            executor,
            domain,
            scope,
            resources,
            binding: None,
            _credit: credit,
        };
        check(&owner.scope, &|| true)?;
        let manifest = match &owner.purpose {
            BatchUse::Repository(covered) => {
                let RepositoryWorkspaceOperation::Execute(execute) = covered.request().operation()
                else {
                    return Err(PhysicalRootError::Mode);
                };
                let manifest = execute.read_views();
                manifest
                    .validate_for(covered.request().reservation())
                    .map_err(PhysicalRootError::Protocol)?;
                if manifest.views().len() != n {
                    return Err(PhysicalRootError::Reservation);
                }
                owner
                    .domain
                    .check_root(
                        covered.request().reservation(),
                        &owner.resources,
                        &owner.scope,
                        &|| true,
                    )
                    .map_err(PhysicalRootError::mount)?;
                Some((covered, manifest))
            }
            BatchUse::Selected(_) => None,
        };
        owner.incoming.sort_unstable_by(|a, b| {
            a.1.projection()
                .display_root()
                .cmp(b.1.projection().display_root())
                .then_with(|| {
                    a.1.projection()
                        .repository()
                        .cmp(b.1.projection().repository())
                })
        });
        // The whole metadata set is checked before any native descriptor probe.
        for (index, (view, data)) in owner.incoming.iter().enumerate() {
            let expected = data.projection();
            if !Arc::ptr_eq(view.domain(), &owner.domain)
                || !match (
                    view.data_root(),
                    data.root(),
                    view.source_data_root(),
                    data.source_root(),
                ) {
                    (Some(a), Some(b), None, None) => Arc::ptr_eq(a, b),
                    (None, None, Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    _ => false,
                }
                || manifest.is_some_and(|(covered, manifest)| {
                    let declared = &manifest.views()[index];
                    !covered
                        .dependencies()
                        .owners()
                        .iter()
                        .any(|known| Arc::ptr_eq(known, data))
                        || !data.same_state_allocation(declared)
                        || expected.repo_spec() != declared.repo_spec()
                        || view.display() != declared.display_root()
                        || view.instance() != declared.instance()
                })
                || view.display() != expected.display_root()
                || view.instance() != expected.instance()
                || view.display().as_path().as_os_str().len() > 4096
            {
                return Err(PhysicalRootError::Reservation);
            }
        }
        owner
            .slots
            .try_reserve_exact(n)
            .map_err(|_| PhysicalRootError::Resource)?;
        owner
            .entries
            .try_reserve_exact(n)
            .map_err(|_| PhysicalRootError::Resource)?;
        if owner.slots.capacity() > n || owner.entries.capacity() > n {
            return Err(PhysicalRootError::Resource);
        }
        for (view, data) in owner.incoming.drain(..) {
            let id = view.attachment_identity();
            owner.entries.push(wire::ViewEntry {
                display: std::ffi::CString::new(
                    view.display().as_path().as_os_str().as_encoded_bytes(),
                )
                .map_err(|_| PhysicalRootError::Reservation)?,
                instance: view.instance().value(),
                device: id.device,
                inode: id.inode,
                mount: id.mount,
            });
            owner.slots.push(Slot {
                data: Some(data),
                ready: Some(view),
                attempt: None,
                inflight: None,
                pending: None,
            });
        }
        for slot in &mut owner.slots {
            slot.attempt = Some(
                slot.ready
                    .take()
                    .expect("armed ready view")
                    .begin(&owner.scope, &|| true)
                    .map_err(PhysicalRootError::mount)?,
            );
        }
        Ok(owner)
    }
    pub(super) fn request_cover(&self) -> Option<&Arc<CoveredWorkspaceRequest>> {
        match &self.purpose {
            BatchUse::Repository(covered) => Some(covered),
            BatchUse::Selected(_) => None,
        }
    }
    pub(super) fn executor(&self) -> RootIdentity {
        self.executor
    }
    pub(super) fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.scope
    }
    pub(super) fn resources(&self) -> &Arc<RepositoryRootResources> {
        &self.resources
    }
    pub(in crate::runtime::repository_physical_root) fn entries(&self) -> &[wire::ViewEntry] {
        &self.entries
    }

    pub(super) fn verify_selected_runtime(
        &self,
        runtime: &File,
    ) -> Result<MountedToolViews, PhysicalRootError> {
        use nix::fcntl::OFlag;
        use nix::fcntl::OpenHow;
        use nix::fcntl::ResolveFlag;
        use nix::fcntl::openat2;

        if !matches!(self.purpose, BatchUse::Selected(_)) {
            return Err(PhysicalRootError::Mode);
        }
        check(&self.scope, &|| true)?;
        let n = self.entries.len();
        let bytes = self.entries.iter().try_fold(0usize, |total, entry| {
            add(
                total,
                std::mem::size_of::<MountedToolView>() + entry.display.as_bytes_with_nul().len(),
            )
        })?;
        let credit = self.resources.reserve(bytes, n, 0)?;
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(n)
            .map_err(|_| PhysicalRootError::Resource)?;
        if entries.capacity() > n {
            return Err(PhysicalRootError::Resource);
        }
        let how = OpenHow::new()
            .flags(OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC)
            .resolve(ResolveFlag::RESOLVE_IN_ROOT | ResolveFlag::RESOLVE_NO_SYMLINKS);
        for entry in &self.entries {
            // Trusted assembly admits the only mounts under these spellings.
            // Recheck the recursively cloned result, which has new mount IDs.
            let member =
                File::from(openat2(runtime, &*entry.display, how).map_err(io::Error::from)?);
            let kind = readonly::received_mount_kind(&member).map_err(PhysicalRootError::mount)?;
            let id = mount_identity(&member, kind).map_err(PhysicalRootError::mount)?;
            if (id.device, id.inode) != (entry.device, entry.inode) || id.mount == entry.mount {
                return Err(PhysicalRootError::Backing);
            }
            entries.push(MountedToolView {
                display: entry.display.clone(),
                root: member,
                identity: id,
            });
        }
        check(&self.scope, &|| true)?;
        Ok(MountedToolViews {
            entries,
            _credit: credit,
        })
    }
    pub(in crate::runtime::repository_physical_root) fn bind_attempt(
        &mut self,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        check(&self.scope, &|| true)?;
        if self.binding.is_some() {
            return Err(PhysicalRootError::Mode);
        }
        self.binding = Some(
            match &self.purpose {
                BatchUse::Repository(covered) => {
                    ViewUseBinding::new(covered.clone(), self.executor, *nonce, &self.resources)
                }
                BatchUse::Selected(mode) => ViewUseBinding::selected(
                    *mode,
                    self.domain.clone(),
                    self.executor,
                    *nonce,
                    &self.resources,
                ),
            }
            .map_err(PhysicalRootError::mount)?,
        );
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn transfer(
        &mut self,
        slot: usize,
        socket: BorrowedFd<'_>,
    ) -> Result<(), PhysicalRootError> {
        let binding = self
            .binding
            .as_ref()
            .ok_or(PhysicalRootError::Mode)?
            .clone();
        let row = self.slots.get_mut(slot).ok_or(PhysicalRootError::Mode)?;
        if row.inflight.is_some() || row.pending.is_some() {
            return Err(PhysicalRootError::Mode);
        }
        let next = row
            .attempt
            .as_mut()
            .ok_or(PhysicalRootError::Mode)?
            .transfer(socket, binding, slot, &self.scope, &|| true)
            .map_err(PhysicalRootError::mount)?;
        drop(row.attempt.take());
        row.inflight = Some(next);
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn stage(
        &mut self,
        slot: usize,
        attached: File,
        token: File,
        words: [u64; 8],
    ) -> Result<(), PhysicalRootError> {
        let row = self.slots.get_mut(slot).ok_or(PhysicalRootError::Mode)?;
        if row.pending.is_some() {
            return Err(PhysicalRootError::Mode);
        }
        let next = row
            .inflight
            .as_mut()
            .ok_or(PhysicalRootError::Mode)?
            .stage_successor(attached, token, words, &self.scope, &|| true)
            .map_err(PhysicalRootError::mount)?;
        drop(row.inflight.take());
        row.pending = Some(next);
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn complete(
        &mut self,
        capture: &super::super::process_owner::ReapedCapture,
    ) -> Result<RestoredProcessViews, PhysicalRootError> {
        self.binding
            .as_ref()
            .ok_or(PhysicalRootError::Mode)?
            .check_capture(capture)
            .map_err(PhysicalRootError::mount)?;
        for row in &self.slots {
            row.pending
                .as_ref()
                .ok_or(PhysicalRootError::Mode)?
                .check_completion(capture, &self.scope, &|| true)
                .map_err(PhysicalRootError::mount)?;
        }
        let mut restored = Vec::new();
        restored
            .try_reserve_exact(self.slots.len())
            .map_err(|_| PhysicalRootError::Resource)?;
        if restored.capacity() > self.slots.len() {
            return Err(PhysicalRootError::Resource);
        }
        for row in &mut self.slots {
            let view = row
                .pending
                .as_mut()
                .ok_or(PhysicalRootError::Mode)?
                .accept_after_reap(capture, &self.scope, &|| true)
                .map_err(PhysicalRootError::mount)?;
            drop(row.pending.take());
            restored.push((view, row.data.take().expect("owned selected data")));
        }
        Ok(RestoredProcessViews {
            pairs: restored,
            _credit: self._credit.clone(),
        })
    }
}
