//! Inactive one-way quota transition. Semantic admission comes only from the
//! consuming whole-command owner; kernel quota facts cannot establish history.
use super::super::progress::command::NativeProcessAdmission;
use super::super::progress::command::PendingFirstExecute;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::runtime::repository_physical_root) struct QuotaFacts {
    pub bytes: u64,
    pub inodes: u64,
    pub allocated: u64,
    pub used_inodes: u64,
}
impl QuotaFacts {
    pub(super) fn transition_words(self, after: Self) -> [u64; 8] {
        [
            self.bytes,
            self.inodes,
            self.allocated,
            self.used_inodes,
            after.bytes,
            after.inodes,
            after.allocated,
            after.used_inodes,
        ]
    }
}
fn facts(file: &File, mode: RepositoryWorkspaceMode) -> Result<QuotaFacts, PhysicalRootError> {
    facts_for_quota(file, quota(mode))
}
pub(super) fn facts_for_quota(
    file: &File,
    expected: (u64, u64),
) -> Result<QuotaFacts, PhysicalRootError> {
    let mut fs = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    let mut vfs = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    if unsafe { libc::fstatfs(file.as_raw_fd(), fs.as_mut_ptr()) } != 0
        || unsafe { libc::fstatvfs(file.as_raw_fd(), vfs.as_mut_ptr()) } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let fs = unsafe { fs.assume_init() };
    let vfs = unsafe { vfs.assume_init() };
    let (bytes, inodes) = expected;
    if unsafe { libc::sysconf(libc::_SC_PAGESIZE) } != 4096
        || fs.f_type != libc::TMPFS_MAGIC
        || fs.f_bsize != 4096
        || vfs.f_frsize != 4096
        || vfs.f_bsize != 4096
        || vfs.f_bfree > vfs.f_blocks
        || vfs.f_ffree > vfs.f_files
        || (vfs.f_blocks as u64).checked_mul(vfs.f_frsize as u64) != Some(bytes)
        || vfs.f_files as u64 != inodes
    {
        return Err(PhysicalRootError::Backing);
    }
    Ok(QuotaFacts {
        bytes,
        inodes,
        allocated: (vfs.f_blocks as u64 - vfs.f_bfree as u64)
            .checked_mul(4096)
            .ok_or(PhysicalRootError::Resource)?,
        used_inodes: vfs.f_files as u64 - vfs.f_ffree as u64,
    })
}

#[cfg(all(test, feature = "native-probe-observer"))]
pub(in crate::runtime::repository_physical_root) fn archive_usage_for_probe(
    file: &File,
    expected: (u64, u64),
) -> Result<(u64, u64), PhysicalRootError> {
    let facts = facts_for_quota(file, expected)?;
    Ok((facts.allocated, facts.used_inodes))
}
fn admit_physical(value: QuotaFacts) -> Result<(), PhysicalRootError> {
    if value.allocated > PROCESS_BYTES || value.used_inodes > 8192 {
        return Err(PhysicalRootError::Backing);
    }
    Ok(())
}

/// The immutable lower occupies part of the Process envelope even when a
/// private upper hides a member. A zero tmpfs limit would mean unlimited.
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LayeredProcessQuota {
    pub(super) lower_allocated: u64,
    pub(super) lower_inodes: u64,
    pub(super) before: QuotaFacts,
    pub(super) after: QuotaFacts,
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl LayeredProcessQuota {
    pub(super) fn upper_quota(&self) -> (u64, u64) {
        (self.after.bytes, self.after.inodes)
    }
    pub(super) fn attestation(&self) -> [u64; 8] {
        self.before.transition_words(self.after)
    }

    pub(super) fn admit(
        lower_allocated: u64,
        lower_inodes: u64,
        before: QuotaFacts,
    ) -> Result<Self, PhysicalRootError> {
        let (max_bytes, max_inodes) = quota(RepositoryWorkspaceMode::Process);
        let bytes = max_bytes
            .checked_sub(lower_allocated)
            .filter(|bytes| *bytes >= 4096 && *bytes % 4096 == 0)
            .ok_or(PhysicalRootError::Backing)?;
        let inodes = max_inodes
            .checked_sub(lower_inodes)
            .filter(|inodes| *inodes != 0 && lower_inodes != 0)
            .ok_or(PhysicalRootError::Backing)?;
        if !archive_upper_quota((before.bytes, before.inodes))
            || before.allocated > bytes
            || before.used_inodes > inodes
        {
            return Err(PhysicalRootError::Backing);
        }
        Ok(Self {
            lower_allocated,
            lower_inodes,
            before,
            after: QuotaFacts {
                bytes,
                inodes,
                ..before
            },
        })
    }
}

pub(super) fn valid_process_upper((bytes, inodes): (u64, u64)) -> bool {
    (4096..=PROCESS_BYTES).contains(&bytes) && bytes % 4096 == 0 && (1..=8192).contains(&inodes)
}

/// Kernel-only trusted setup stage. The parent has already authenticated a
/// NativeProcessAdmission for this exact incoming setup/nonce. This function
/// does not pretend to reconstruct command history from an FD or wire digest.
pub(super) fn shrink_attached(
    root: &AttachedSetupRoot,
    display: &Path,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(QuotaFacts, QuotaFacts), MountLeaseError> {
    shrink_attached_to(
        root,
        display,
        quota(RepositoryWorkspaceMode::Process),
        resources,
        scope,
        active,
    )
}

pub(super) fn shrink_attached_to(
    root: &AttachedSetupRoot,
    display: &Path,
    target: (u64, u64),
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(QuotaFacts, QuotaFacts), MountLeaseError> {
    if !valid_process_upper(target) {
        return Err(MountLeaseError::AttachedRoot);
    }
    remount_writable(
        root,
        display,
        quota(RepositoryWorkspaceMode::Archive),
        target,
        resources,
        scope,
        active,
    )
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) fn resize_layered_process_upper(
    root: &AttachedSetupRoot,
    display: &Path,
    admitted: LayeredProcessQuota,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(QuotaFacts, QuotaFacts), MountLeaseError> {
    remount_writable(
        root,
        display,
        (admitted.before.bytes, admitted.before.inodes),
        admitted.upper_quota(),
        resources,
        scope,
        active,
    )
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::runtime::repository_physical_root) struct ArchiveUpperGrowth {
    pub(super) before: QuotaFacts,
    pub(super) after: QuotaFacts,
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl ArchiveUpperGrowth {
    pub(super) fn for_operation(
        before: QuotaFacts,
        operation: &RepositoryWorkspaceOperation,
    ) -> Result<Option<Self>, PhysicalRootError> {
        let bytes = match operation {
            RepositoryWorkspaceOperation::Archive(_) => ARCHIVE_BYTES,
            _ => {
                let extra = match operation {
                    // Replacement stages the complete body. Old upper pages
                    // remain charged until the rename has actually retired them.
                    RepositoryWorkspaceOperation::File { body, .. }
                    | RepositoryWorkspaceOperation::Template { body, .. } => {
                        (body.len() as u64).div_ceil(4096) * 4096
                    }
                    RepositoryWorkspaceOperation::Symlink { .. } => 4096,
                    // Parent copy-up and deletion whiteouts use inode space.
                    RepositoryWorkspaceOperation::Delete(_) => 0,
                    _ => return Ok(None),
                };
                before
                    .allocated
                    .checked_add(extra)
                    .ok_or(PhysicalRootError::Backing)?
                    // At the ceiling, rooted IO still decides whether the
                    // operation fits, including links stored inline by tmpfs.
                    .min(ARCHIVE_BYTES)
                    .max(before.bytes)
            }
        };
        let after = QuotaFacts {
            // Use the seal's classes so that freezing can never require
            // more backing than the writable upper has already admitted.
            bytes: FrozenArchiveQuota::round_bytes(bytes),
            ..before
        };
        Ok((before != after).then_some(Self { before, after }))
    }
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) fn grow_archive_upper(
    root: &AttachedSetupRoot,
    display: &Path,
    expected: (u64, u64),
    target: (u64, u64),
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(QuotaFacts, QuotaFacts), MountLeaseError> {
    if !archive_upper_quota(expected) || !archive_upper_quota(target) || target.0 <= expected.0 {
        return Err(MountLeaseError::AttachedRoot);
    }
    remount_writable(root, display, expected, target, resources, scope, active)
}

fn remount_writable(
    root: &AttachedSetupRoot,
    display: &Path,
    expected: (u64, u64),
    target: (u64, u64),
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(QuotaFacts, QuotaFacts), MountLeaseError> {
    let (bytes, inodes) = target;
    check(scope, active)?;
    let _scratch = resources.reserve(IO_METADATA_SCRATCH, 3, 0)?;
    let before_id = identity(&root.file)?;
    path_identity(display, before_id)?;
    let _owner = current_owner(resources)?;
    let before = facts_for_quota(&root.file, expected)?;
    super::readonly::check_writable(&root.file)?;
    if before.allocated > bytes || before.used_inodes > inodes {
        return Err(PhysicalRootError::Backing.into());
    }
    let path = std::ffi::CString::new(display.as_os_str().as_bytes())
        .map_err(|_| MountLeaseError::AttachedRoot)?;
    let options = std::ffi::CString::new(format!("size={bytes},nr_inodes={inodes}"))
        .map_err(|_| MountLeaseError::AttachedRoot)?;
    if unsafe {
        libc::mount(
            std::ptr::null(),
            path.as_ptr(),
            c"tmpfs".as_ptr(),
            libc::MS_REMOUNT | libc::MS_NOSUID | libc::MS_NODEV,
            options.as_ptr().cast(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let after = facts_for_quota(&root.file, target)?;
    super::readonly::check_writable(&root.file)?;
    if identity(&root.file)? != before_id
        || before.allocated != after.allocated
        || before.used_inodes != after.used_inodes
    {
        return Err(MountLeaseError::AttachedRoot);
    }
    path_identity(display, before_id)?;
    check(scope, active)?;
    Ok((before, after))
}

/// A current parent-side physical verification, not an execution completion.
/// Constructor is private and all retained guards precede their own credit.
pub(in crate::runtime::repository_physical_root) struct VerifiedProcessQuota {
    request: Arc<CoveredWorkspaceRequest>,
    root: RootIdentity,
    backing: Arc<RepositoryRootBacking>,
    scope: Arc<SourceServiceScope>,
    upper_quota: (u64, u64),
    _credit: resources::ResourceCredit,
}
impl VerifiedProcessQuota {
    pub(in crate::runtime::repository_physical_root) fn capacity(&self) -> u64 {
        self.upper_quota.0
    }
    pub(in crate::runtime::repository_physical_root) fn matches_binding(
        &self,
        backing: &RepositoryRootBacking,
        identity: RootIdentity,
        reservation: &Arc<RepositoryWorkspaceReservation>,
    ) -> bool {
        std::ptr::eq(backing, self.backing.as_ref())
            && self.root == identity
            && self.request.request().reservation() == reservation
    }
    pub(in crate::runtime::repository_physical_root) fn commit(
        &self,
        builder: &mut RepositoryPhysicalRootBuilder,
        request: &RepositoryWorkspaceRequest,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        crate::runtime::repository_io::source_service::check_identity(
            Some(&self.scope),
            Some(scope),
        )?;
        check(scope, active)?;
        if request != self.request.request()
            || builder.mode != RepositoryWorkspaceMode::Archive
            || builder.identity != self.root
            || !Arc::ptr_eq(&builder.backing, &self.backing)
        {
            return Err(PhysicalRootError::Reservation);
        }
        let identity = match &builder.mount {
            RepositoryMount::Tmpfs
                if self.upper_quota == quota(RepositoryWorkspaceMode::Process) =>
            {
                backing_identity(&builder.file, RepositoryWorkspaceMode::Process)?
            }
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            RepositoryMount::ArchiveOverlay(pair) => {
                pair.identity_at_quota(&builder.file, self.upper_quota)?
            }
            _ => return Err(PhysicalRootError::Mode),
        };
        if identity != self.root {
            return Err(PhysicalRootError::RootIdentity);
        }
        builder.backing.commit_process_quota(self)?;
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if let RepositoryMount::ArchiveOverlay(pair) = &mut builder.mount {
            pair.commit_quota(self.upper_quota);
        }
        // No fallible operation follows the bank change. The caller keeps this
        // owner quarantined until ACK and actual setup/child lifecycle settles.
        builder.mode = RepositoryWorkspaceMode::Process;
        Ok(())
    }
}

pub(in crate::runtime::repository_physical_root) struct ProcessQuotaTransition {
    attempt: Option<RepositoryMountAttempt>,
    inflight: Option<MountInFlight>,
    pending: Option<PendingMountLease>,
    admission: NativeProcessAdmission,
    before: QuotaFacts,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    layered: Option<LayeredProcessQuota>,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    upper_verified: bool,
    confirmed: bool,
    poisoned: bool,
    _credit: resources::ResourceCredit,
}
pub(in crate::runtime::repository_physical_root) struct ProcessQuotaReady {
    pending_mount: PendingMountLease,
    owner: PendingFirstExecute,
}
impl ProcessQuotaReady {
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn finish_reaped(
        self,
        capture: super::super::process_owner::ReapedCapture,
    ) -> Result<super::super::progress::command::RepositoryWorkspaceCommand, PhysicalRootError>
    {
        self.owner.finish_reaped(self.pending_mount, capture)
    }

    pub(in crate::runtime::repository_physical_root) fn builder(
        &self,
    ) -> &RepositoryPhysicalRootBuilder {
        self.owner.builder()
    }
    pub(in crate::runtime::repository_physical_root) fn request(
        &self,
    ) -> &RepositoryWorkspaceRequest {
        self.owner.request()
    }
}
impl ProcessQuotaTransition {
    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn process_probe(
        &self,
    ) -> Option<super::super::progress::command::RepositoryWorkspaceProcessProbe> {
        self.admission.process_probe()
    }
    pub(super) fn retirement_observer(
        &self,
    ) -> super::super::progress::command::RepositoryWorkspaceRetirementObserver {
        self.admission.retirement_observer()
    }
    pub(in crate::runtime::repository_physical_root) fn new(
        mut admission: NativeProcessAdmission,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        check(admission.scope(), active)?;
        let root = admission.builder();
        let credit = root
            .resources
            .reserve(add(std::mem::size_of::<Self>(), IO_SCRATCH)?, 0, 0)?;
        root.check_writable_backing()?;
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let layered = match &root.mount {
            RepositoryMount::ArchiveOverlay(pair) => Some(pair.process_quota()?),
            _ => None,
        };
        let plain_seed = |admission: &mut NativeProcessAdmission| {
            let before = facts(&admission.builder().file, RepositoryWorkspaceMode::Archive)?;
            admit_physical(before)?;
            let seed = admission.take_initial_seed()?;
            seed.check_binding(admission.builder(), admission.scope(), active)
                .map_err(PhysicalRootError::mount)?;
            Ok::<_, PhysicalRootError>((before, seed.clone))
        };
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let (before, clone) = if let Some(quota) = layered {
            let root = admission.builder_mut();
            let RepositoryMount::ArchiveOverlay(pair) = &mut root.mount else {
                return Err(PhysicalRootError::Mode);
            };
            let mut clone = pair.take_view()?;
            clone.backing = Some(root.backing.clone());
            (quota.before, clone)
        } else {
            plain_seed(&mut admission)?
        };
        #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
        let (before, clone) = plain_seed(&mut admission)?;
        let request = admission.request_cover();
        // This seed exists only until the first Execute transfers it. Keep
        // the existing covered-request bound for its Archive predecessor.
        let predecessor_credit = clone.resources.reserve_body_bytes(request.owned_bytes())?;
        let lease = RepositoryMountLease {
            reservation: admission.request().reservation().clone(),
            root: admission.builder().identity,
            index: admission.request().index(),
            predecessor: CreditedMountPredecessor {
                state: request.request().predecessor().clone(),
                credit: predecessor_credit,
            },
            clone,
        };
        let attempt = lease
            .begin_covered(admission.builder(), request, admission.scope(), active)
            .map_err(PhysicalRootError::mount)?;
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if let Some(quota) = layered {
            if quota.after.bytes > quota.before.bytes {
                let root = admission.builder();
                root.backing.prepay_archive_growth(
                    root.identity,
                    &root.reservation,
                    quota.before.bytes,
                    quota.after.bytes,
                )?;
            }
        }
        Ok(Self {
            attempt: Some(attempt),
            inflight: None,
            pending: None,
            admission,
            before,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            layered,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            upper_verified: false,
            confirmed: false,
            poisoned: false,
            _credit: credit,
        })
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn is_layered(&self) -> bool {
        self.layered.is_some()
    }
    pub(super) fn scope(&self) -> &Arc<SourceServiceScope> {
        self.admission.scope()
    }
    pub(super) fn covered_request_owner(&self) -> Arc<CoveredWorkspaceRequest> {
        self.admission.request_cover()
    }
    pub(in crate::runtime::repository_physical_root) fn builder(
        &self,
    ) -> &RepositoryPhysicalRootBuilder {
        self.admission.builder()
    }
    pub(in crate::runtime::repository_physical_root) fn request(
        &self,
    ) -> &RepositoryWorkspaceRequest {
        self.admission.request()
    }
    /// Called by the owning driver only after its local Reap has settled. The
    /// whole command stays quarantined until Drop; no authority survives error.
    pub(super) fn poison(&mut self) {
        self.poisoned = true;
        drop(self.pending.take());
        drop(self.attempt.take());
        drop(self.inflight.take());
    }
    pub(super) fn namespace(&self) -> Result<BorrowedFd<'_>, PhysicalRootError> {
        if self.poisoned {
            return Err(PhysicalRootError::Mode);
        }
        self.attempt
            .as_ref()
            .map(|attempt| attempt.owning_user_namespace())
            .ok_or(PhysicalRootError::Mode)
    }
    pub(super) fn transfer(
        &mut self,
        socket: BorrowedFd<'_>,
        nonce: &[u8; 16],
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        if self.poisoned {
            return Err(PhysicalRootError::Mode);
        }
        let attempt = self.attempt.take().ok_or(PhysicalRootError::Mode)?;
        self.inflight = Some(
            attempt
                .transfer(
                    self.admission.builder(),
                    socket,
                    nonce,
                    self.admission.scope(),
                    active,
                )
                .map_err(PhysicalRootError::mount)?,
        );
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if let Some(process) = self.layered {
            let RepositoryMount::ArchiveOverlay(pair) = &self.admission.builder().mount else {
                return Err(PhysicalRootError::Mode);
            };
            pair.send_process_upper(socket, nonce, self.request().index(), process)?;
        }
        Ok(())
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn verify_upper(
        &mut self,
        file: File,
        token: File,
        owner: File,
        words: [u64; 8],
    ) -> Result<(), PhysicalRootError> {
        if self.poisoned || self.upper_verified || self.inflight.is_none() {
            return Err(PhysicalRootError::Mode);
        }
        let process = self.layered.ok_or(PhysicalRootError::Mode)?;
        let root = self.admission.builder_mut();
        let mount = super::launch::attest_successor(&file, token, owner, words, &root.resources)?;
        let RepositoryMount::ArchiveOverlay(pair) = &mut root.mount else {
            return Err(PhysicalRootError::Mode);
        };
        pair.verify_process_upper(file, mount, process)?;
        self.upper_verified = true;
        Ok(())
    }
    pub(super) fn verify_and_commit(
        &mut self,
        attached: &File,
        successor: AttachedMountClone,
        wire: (QuotaFacts, QuotaFacts),
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        if self.poisoned {
            return Err(PhysicalRootError::Mode);
        }
        check(self.admission.scope(), active)?;
        let root = self.admission.builder();
        if self.confirmed
            || wire.0 != self.before
            || wire.1.allocated != self.before.allocated
            || wire.1.used_inodes != self.before.used_inodes
        {
            return Err(PhysicalRootError::Backing);
        }
        let upper_quota = (wire.1.bytes, wire.1.inodes);
        match &root.mount {
            RepositoryMount::Tmpfs
                if wire.1 == facts(attached, RepositoryWorkspaceMode::Process)?
                    && wire.1 == facts(&root.file, RepositoryWorkspaceMode::Process)?
                    && identity(&root.file).map_err(PhysicalRootError::mount)? == root.identity
                    && same_backing(
                        identity(attached).map_err(PhysicalRootError::mount)?,
                        root.identity,
                    ) => {}
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            RepositoryMount::ArchiveOverlay(pair)
                if self.upper_verified
                    && self
                        .layered
                        .is_some_and(|proof| wire == (proof.before, proof.after))
                    && pair.identity_at_quota(&root.file, upper_quota)? == root.identity
                    && pair.identity_at_quota(attached, upper_quota)? == successor.attached
                    && pair.identity_at_quota(&successor.token, upper_quota)?
                        == successor.detached => {}
            _ => return Err(PhysicalRootError::Backing),
        }
        let credit = root.resources.reserve(
            add(
                std::mem::size_of::<VerifiedProcessQuota>(),
                self.admission.request_cover().owned_bytes(),
            )?,
            0,
            0,
        )?;
        let proof = VerifiedProcessQuota {
            request: self.admission.request_cover(),
            root: root.identity,
            backing: root.backing.clone(),
            scope: self.admission.scope().clone(),
            upper_quota,
            _credit: credit,
        };
        let pending = self
            .inflight
            .take()
            .ok_or(PhysicalRootError::Mode)?
            .stage(successor, self.admission.scope(), active)
            .map_err(PhysicalRootError::mount)?;
        self.pending = Some(pending);
        self.admission.commit_process_in_place(&proof, active)?;
        self.confirmed = true;
        Ok(())
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn into_ready_after_reap(
        self,
        _proof: &super::super::process_owner::ReapedCapture,
    ) -> Result<ProcessQuotaReady, PhysicalRootError> {
        self.into_ready()
    }
    /// Physical transport probe only: retain the entire real admission and its
    /// guards without accepting a semantic result, record, epoch or replay.
    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn into_native_probe_after_reap(
        mut self,
        capture: &super::super::process_owner::ReapedCapture,
    ) -> Result<(NativeProcessAdmission, AttachedMountClone), PhysicalRootError> {
        capture
            .binding()
            .verify(self.request(), self.builder().identity)?;
        check(self.scope(), &|| true)?;
        if self.poisoned || !self.confirmed || self.attempt.is_some() || self.inflight.is_some() {
            return Err(PhysicalRootError::Mode);
        }
        let pending = self.pending.take().ok_or(PhysicalRootError::Mode)?;
        if pending.request.request() != self.request()
            || pending.root != self.builder().identity
            || pending.reservation != *self.request().reservation()
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok((self.admission, pending.successor))
    }
    // The general runner enters through into_ready_after_reap and retains its
    // exact capture proof. Fixed native tests call this private readiness-only
    // conversion after actual helper reap; it mints no completion receipt.
    fn into_ready(mut self) -> Result<ProcessQuotaReady, PhysicalRootError> {
        if self.poisoned || !self.confirmed {
            return Err(PhysicalRootError::Mode);
        }
        let pending_mount = self.pending.take().ok_or(PhysicalRootError::Mode)?;
        let owner = self.admission.into_pending_first_execute()?;
        Ok(ProcessQuotaReady {
            pending_mount,
            owner,
        })
    }
}

#[cfg(test)]
#[path = "repository_quota_transition/tests.rs"]
mod tests;

/// Test-only actual initialized Archive backing. This does not mint admission
/// or execute a payload; the command must own the returned never-used seed.
#[cfg(test)]
pub(in crate::runtime::repository_physical_root) fn initialized_archive_for_test(
    reservation: Arc<RepositoryWorkspaceReservation>,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
) -> Result<(RepositoryPhysicalRootBuilder, InitialRepositoryMount), PhysicalRootError> {
    let receipt = super::native_fixture::archive_seed(
        reservation.display_root().as_path(),
        resources,
        scope,
    )?;
    let builder = RepositoryPhysicalRootBuilder::from_quiescent_tmpfs_with_backing(
        receipt.root,
        reservation,
        RepositoryWorkspaceMode::Archive,
        resources.clone(),
        receipt.backing.clone(),
        scope,
        &|| true,
    )?;
    let seed = InitialRepositoryMount::bind(&builder, receipt.successor, scope, &|| true)
        .map_err(PhysicalRootError::mount)?;
    Ok((builder, seed))
}
