//! Command-owned composition and sealing of projected Archive mounts.
//! Both transitions run through the private launcher before any payload.
use super::*;
use crate::runtime::ArchiveDistdirPolicy;
use crate::runtime::repository_io::reservations::SourceRootClaim;

#[path = "archive_upper_growth.rs"]
mod upper_growth;
pub(in crate::runtime::repository_physical_root) use upper_growth::grow_bound_archive;

/// Mutable view and private upper of one admitted repository. Native launch
/// consumes the pair before either backing can be published as immutable.
#[allow(dead_code)] // Pending integration with Archive progress and Process64.
pub(in crate::runtime::repository_physical_root) struct ArchiveOverlay {
    view: Root,
    upper: Root,
    reservation: Arc<RepositoryWorkspaceReservation>,
    scope: Arc<SourceServiceScope>,
    outcome: Option<archive::ArchiveProjectionOutcome>,
    lower_usage: quota::QuotaFacts,
    upper_quota: (u64, u64),
    frozen_upper: Option<FrozenArchiveQuota>,
    retirement: RepositoryWorkspaceRetirementObserver,
    backing: Arc<RepositoryRootBacking>,
    mount_credit: Arc<ResourceCredit>,
    _alias: Option<ResourceCredit>,
    _retirement: RepositoryWorkspaceRetirementGuard,
}

/// Paired proof carried by ordinary rooted progress. Both descriptors must
/// still name the mounts attested by the composer.
#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct ArchiveMounts {
    view: Option<AttachedMountClone>,
    upper: Root,
    lower_usage: quota::QuotaFacts,
    upper_quota: (u64, u64),
    _credit: Arc<ResourceCredit>,
}

impl ArchiveMounts {
    pub(in crate::runtime::repository_physical_root) fn check_archive_write_binding(
        &self,
        root: &RepositoryPhysicalRootBuilder,
        domain: &NativeMountDomain,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        root.check_origin(scope, active)?;
        domain
            .check_root(&root.reservation, &root.resources, scope, active)
            .map_err(PhysicalRootError::mount)?;
        let view = self.view.as_ref().ok_or(PhysicalRootError::Mode)?;
        for mount in [view, &self.upper.mount] {
            domain
                .check_clone(mount, scope, active)
                .map_err(PhysicalRootError::mount)?;
        }
        if root.mode != RepositoryWorkspaceMode::Archive
            || view.attached != root.identity
            || !same_backing(view.detached, root.identity)
            || self.writable_identity(&view.token)? != view.detached
            || !root
                .backing
                .source_claim()
                .is_some_and(|claim| claim.matches_reservation(&root.reservation))
        {
            return Err(PhysicalRootError::Reservation);
        }
        root.backing.matches(&root.resources, root.mode)?;
        root.check_writable_backing()
    }

    pub(in crate::runtime::repository_physical_root) fn upper_quota(&self) -> (u64, u64) {
        self.upper_quota
    }

    pub(in crate::runtime::repository_physical_root) fn growth_for(
        &self,
        operation: &RepositoryWorkspaceOperation,
    ) -> Result<Option<quota::ArchiveUpperGrowth>, PhysicalRootError> {
        let before = quota::facts_for_quota(&self.upper.file, self.upper_quota)?;
        quota::ArchiveUpperGrowth::for_operation(before, operation)
    }

    pub(in crate::runtime::repository_physical_root) fn process_quota(
        &self,
    ) -> Result<quota::LayeredProcessQuota, PhysicalRootError> {
        quota::LayeredProcessQuota::admit(
            self.lower_usage.allocated,
            self.lower_usage.used_inodes,
            quota::facts_for_quota(&self.upper.file, self.upper_quota)?,
        )
    }

    pub(in crate::runtime::repository_physical_root) fn take_view(
        &mut self,
    ) -> Result<AttachedMountClone, PhysicalRootError> {
        self.view.take().ok_or(PhysicalRootError::Mode)
    }

    pub(in crate::runtime::repository_physical_root) fn send_process_upper(
        &self,
        socket: BorrowedFd<'_>,
        nonce: &[u8; 16],
        index: usize,
        process: quota::LayeredProcessQuota,
    ) -> Result<(), PhysicalRootError> {
        send_mount_attachment(
            socket,
            [
                &self.upper.file,
                &self.upper.mount.token,
                &self.upper.mount.owner,
            ],
            wire::Kind::ArchiveUpper,
            nonce,
            index,
        )
        .map_err(PhysicalRootError::mount)?;
        send_process_budget(socket, nonce, index, process)
    }

    pub(in crate::runtime::repository_physical_root) fn verify_process_upper(
        &mut self,
        file: File,
        mount: AttachedMountClone,
        process: quota::LayeredProcessQuota,
    ) -> Result<(), PhysicalRootError> {
        let target = process.upper_quota();
        if mount.namespace != self.upper.mount.namespace
            || !same_backing(mount.attached, self.upper.mount.attached)
            || backing_identity_for_quota(&self.upper.file, target)? != self.upper.mount.attached
            || backing_identity_for_quota(&file, target)? != mount.attached
        {
            return Err(PhysicalRootError::Backing);
        }
        for descriptor in [&self.upper.file, &file, &mount.token] {
            readonly::check_writable(descriptor).map_err(PhysicalRootError::mount)?;
            if quota::facts_for_quota(descriptor, target)? != process.after {
                return Err(PhysicalRootError::Backing);
            }
        }
        self.upper = Root { file, mount };
        Ok(())
    }

    pub(in crate::runtime::repository_physical_root) fn commit_quota(
        &mut self,
        target: (u64, u64),
    ) {
        self.upper_quota = target;
    }

    pub(in crate::runtime::repository_physical_root) fn writable_identity(
        &self,
        view: &File,
    ) -> Result<RootIdentity, PhysicalRootError> {
        self.identity_at_quota(view, self.upper_quota)
    }

    pub(in crate::runtime::repository_physical_root) fn identity_at_quota(
        &self,
        view: &File,
        expected: (u64, u64),
    ) -> Result<RootIdentity, PhysicalRootError> {
        let (identity, upper) =
            check_archive_overlay_quota(view, &self.upper.file, expected, false)
                .map_err(PhysicalRootError::mount)?;
        if upper != self.upper.mount.attached {
            return Err(PhysicalRootError::RootIdentity);
        }
        Ok(identity)
    }
}

fn send_process_budget(
    socket: BorrowedFd<'_>,
    nonce: &[u8; 16],
    index: usize,
    process: quota::LayeredProcessQuota,
) -> Result<(), PhysicalRootError> {
    let mut frame = wire::Frame::new(wire::Kind::ArchiveProcessBudget, *nonce, index as u64);
    frame.words[..4].copy_from_slice(&[
        process.lower_allocated,
        process.lower_inodes,
        process.before.bytes,
        process.before.inodes,
    ]);
    wire::send(socket, &frame, &[])?;
    Ok(())
}

/// The pinned overlay mount keeps its globally frozen upper and lower alive.
#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct SealedArchiveBacking {
    filesystem: ArchiveOverlayFilesystem,
    quota: (u64, u64),
    pub(in crate::runtime::repository_physical_root) read_mount: u64,
}

impl SealedArchiveBacking {
    pub(in crate::runtime::repository_physical_root) fn upper_quota(&self) -> (u64, u64) {
        self.quota
    }

    pub(in crate::runtime::repository_physical_root) fn checked_view(
        &self,
        view: &File,
    ) -> Result<(RootIdentity, u64), PhysicalRootError> {
        self.filesystem
            .checked_sealed_view(view)
            .map_err(PhysicalRootError::mount)
    }
}

/// Reaped setup evidence held until the full native data seal commits.
pub(in crate::runtime::repository_physical_root) struct ReapedArchiveUpper {
    file: File,
    identity: RootIdentity,
    _credit: ResourceCredit,
}

/// Detached lower authority. A peer must obtain a fresh verification of its
/// exact request before this owner hands the mount to the installed helper.
#[allow(dead_code)] // Pending integration with the command's Archive frontier.
pub(in crate::runtime::repository_physical_root) struct SealedArchiveLower {
    projection: archive::FirstArchiveProjection,
    mount: SealedLower,
    usage: quota::QuotaFacts,
    retirement: RepositoryWorkspaceRetirementObserver,
}

#[allow(dead_code)]
impl SealedArchiveLower {
    pub(in crate::runtime::repository_physical_root) fn initialize(
        request: &RepositoryWorkspaceRequest,
        domain: &NativeMountDomain,
        scope: &Arc<SourceServiceScope>,
        resources: &Arc<RepositoryRootResources>,
        retirement: RepositoryWorkspaceRetirementObserver,
        launcher: &RepositoryWorkspaceLauncher,
        runtime: &tokio::runtime::Runtime,
        distdirs: &ArchiveDistdirPolicy,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<(Self, ArchiveOverlay), PhysicalRootError> {
        check(scope, active)?;
        check_bank(scope, resources)?;
        domain
            .check_root(request.reservation(), resources, scope, active)
            .map_err(PhysicalRootError::mount)?;
        archive::first_pinned_archive(request)?;
        // Acquire before entering the async mount owner. Scoped HTTPS uses this
        // same runtime to drive transport and cannot run inside block_on.
        let before_capture = archive::xz_archive_retained_sample(request, resources, scope);
        let capture = archive::VerifiedWorkspaceArchiveCapture::capture(
            request, resources, runtime, distdirs, scope, active,
        )?;
        let replay = capture.replay_owner();
        let capture = capture.for_first_projection()?;
        let input = capture.seed_input();
        let mut projection = None;
        let initialized = runtime.block_on(seal_layer(
            domain.borrow_namespace(),
            resources::SelectedLayerRole::ProjectedArchiveLower,
            scope,
            resources,
            retirement.clone(),
            launcher,
            active,
            |seed| {
                projection = Some(
                    capture
                        .project_first_archive(seed, replay.as_deref(), scope, active)
                        .map_err(|error| error.with_xz_archive_before_capture(before_capture))?,
                );
                Ok(())
            },
        ));
        let mut base = initialized.map_err(|error| error.at_archive_seed_input(input))?;
        domain
            .check_clone(&base.root.mount, scope, active)
            .map_err(PhysicalRootError::mount)?;
        let usage = base.archive_lower_usage.ok_or(PhysicalRootError::Backing)?;
        check(scope, active)?;
        let credit = Arc::get_mut(&mut base.credit).ok_or(PhysicalRootError::Resource)?;
        let descriptors = credit.take_descriptor_credit()?;
        // Both setup helpers have reaped. The detachable lower and its shared
        // backing keep their own control; the launch shape and display are gone.
        credit.shrink_retained_to(add(
            arc_bytes::<ResourceCredit>()?,
            std::mem::size_of::<SealedLower>(),
        )?)?;
        let lower = Self {
            projection: projection.ok_or(PhysicalRootError::Snapshot)?.finish(),
            mount: SealedLower {
                root: base.root,
                scope: base.scope,
                _credit: base.credit,
                _root_credit: Some(descriptors),
                _retirement: base.retirement,
            },
            usage,
            retirement,
        };
        runtime.block_on(lower.compose(request.reservation().clone(), launcher, active))
    }

    pub(in crate::runtime::repository_physical_root) fn reuse(
        self,
        request: &RepositoryWorkspaceRequest,
        runtime: &tokio::runtime::Runtime,
        distdirs: &ArchiveDistdirPolicy,
        scope: &Arc<SourceServiceScope>,
        launcher: &RepositoryWorkspaceLauncher,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<(Self, Option<ArchiveOverlay>), PhysicalRootError> {
        if !self
            .projection
            .verify_current(request, runtime, distdirs, scope, active)?
        {
            return Ok((self, None));
        }
        let (lower, view) =
            runtime.block_on(self.compose(request.reservation().clone(), launcher, active))?;
        Ok((lower, Some(view)))
    }

    async fn compose(
        self,
        reservation: Arc<RepositoryWorkspaceReservation>,
        launcher: &RepositoryWorkspaceLauncher,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<(Self, ArchiveOverlay), PhysicalRootError> {
        let launch = ArchiveSetup::new(
            Transition::Compose {
                lower: self,
                renewed: false,
            },
            reservation,
        )?;
        let (view, lower) = process_owner::run(launch, launcher.platform()?, active).await?;
        Ok((lower.ok_or(PhysicalRootError::Mode)?, view))
    }
}

/// Neither the consumed writable pair nor its detached tokens survive a seal
/// refusal. The reaped successor holds both backing charges for its lifetime.
#[allow(dead_code)]
pub(in crate::runtime::repository_physical_root) struct SealedArchiveOverlay(ArchiveOverlay);

/// Actual no-payload handoff. Semantic Process admission and the command's
/// backing debit are deliberately left to the consuming Execute owner.
#[allow(dead_code)]
struct PreparedArchiveProcess {
    overlay: ArchiveOverlay,
    quota: quota::LayeredProcessQuota,
}

#[allow(dead_code)]
impl ArchiveOverlay {
    pub(in crate::runtime::repository_physical_root) fn bind_root(
        self,
        claim: Arc<SourceRootClaim>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<
        (
            RepositoryPhysicalRootBuilder,
            archive::ArchiveProjectionOutcome,
        ),
        PhysicalRootError,
    > {
        check_origin(&self.scope, scope, active)?;
        let resources = self.view.mount.resources.clone();
        self.backing.bind_claim(&self.reservation, claim)?;
        let mut builder = RepositoryPhysicalRootBuilder::from_writable_mount(
            self.view.file,
            self.reservation,
            RepositoryWorkspaceMode::Archive,
            resources,
            self.backing,
            RepositoryMount::ArchiveOverlay(Box::new(ArchiveMounts {
                view: Some(self.view.mount),
                upper: self.upper,
                lower_usage: self.lower_usage,
                upper_quota: self.upper_quota,
                _credit: self.mount_credit,
            })),
            scope,
            active,
        )?;
        builder.retirement = Some(self._retirement);
        Ok((builder, self.outcome.ok_or(PhysicalRootError::Mode)?))
    }

    #[cfg(test)]
    pub(in crate::runtime::repository_physical_root) async fn seal(
        self,
        launcher: &RepositoryWorkspaceLauncher,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<SealedArchiveOverlay, PhysicalRootError> {
        self.reap_seal(launcher, active).await
    }

    async fn reap_seal(
        self,
        launcher: &RepositoryWorkspaceLauncher,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<SealedArchiveOverlay, PhysicalRootError> {
        let reservation = self.reservation.clone();
        let launch = ArchiveSetup::new(
            Transition::Existing {
                prior: self,
                process: None,
            },
            reservation,
        )?;
        let (view, _) = process_owner::run(launch, launcher.platform()?, active).await?;
        Ok(SealedArchiveOverlay(view))
    }

    async fn prepare_process(
        self,
        launcher: &RepositoryWorkspaceLauncher,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<PreparedArchiveProcess, PhysicalRootError> {
        check(&self.scope, active)?;
        let (_, upper) =
            check_archive_overlay_quota(&self.view.file, &self.upper.file, self.upper_quota, false)
                .map_err(PhysicalRootError::mount)?;
        if upper != self.upper.mount.attached {
            return Err(PhysicalRootError::RootIdentity);
        }
        let before = quota::facts_for_quota(&self.upper.file, self.upper_quota)?;
        let process = quota::LayeredProcessQuota::admit(
            self.lower_usage.allocated,
            self.lower_usage.used_inodes,
            before,
        )?;
        let reservation = self.reservation.clone();
        if process.after.bytes > process.before.bytes {
            self.backing.bind(self.view.mount.attached, &reservation)?;
            self.backing.prepay_archive_growth(
                self.view.mount.attached,
                &reservation,
                process.before.bytes,
                process.after.bytes,
            )?;
        }
        let launch = ArchiveSetup::new(
            Transition::Existing {
                prior: self,
                process: Some(process),
            },
            reservation,
        )?;
        let (overlay, _) = process_owner::run(launch, launcher.platform()?, active).await?;
        Ok(PreparedArchiveProcess {
            overlay,
            quota: process,
        })
    }
}

pub(in crate::runtime::repository_physical_root) async fn seal_bound_archive(
    builder: &mut RepositoryPhysicalRootBuilder,
    domain: &NativeMountDomain,
    retirement: RepositoryWorkspaceRetirementObserver,
    rolling: Option<AttachedMountClone>,
    launcher: &RepositoryWorkspaceLauncher,
    scope: &Arc<SourceServiceScope>,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<(readonly::ReadOnlyMountClone, ReapedArchiveUpper), PhysicalRootError> {
    builder.check_origin(scope, active)?;
    builder.check_writable_backing()?;
    domain
        .check_root(&builder.reservation, &builder.resources, scope, active)
        .map_err(PhysicalRootError::mount)?;
    let RepositoryMount::ArchiveOverlay(pair) = &builder.mount else {
        return Err(PhysicalRootError::Mode);
    };
    let sealing = RepositoryMount::TransitioningArchiveOverlay {
        _credit: pair._credit.clone(),
    };
    let RepositoryMount::ArchiveOverlay(pair) = std::mem::replace(&mut builder.mount, sealing)
    else {
        return Err(PhysicalRootError::Mode);
    };
    let view = match (pair.view, rolling) {
        (Some(view), None) if builder.mode == RepositoryWorkspaceMode::Archive => view,
        (None, Some(view)) if builder.mode == RepositoryWorkspaceMode::Process => view,
        _ => return Err(PhysicalRootError::Mode),
    };
    for mount in [&view, &pair.upper.mount] {
        domain
            .check_clone(mount, scope, active)
            .map_err(PhysicalRootError::mount)?;
    }
    // Keep the original data FD and mount ID in the builder. The worker owns
    // the duplicate's charge through reap even when the await is cancelled.
    let alias = builder.resources.reserve(0, 1, 0)?;
    let prior = ArchiveOverlay {
        view: Root {
            file: builder.file.try_clone()?,
            mount: view,
        },
        upper: pair.upper,
        reservation: builder.reservation.clone(),
        scope: scope.clone(),
        outcome: None,
        lower_usage: pair.lower_usage,
        upper_quota: pair.upper_quota,
        frozen_upper: None,
        retirement: retirement.clone(),
        backing: builder.backing.clone(),
        mount_credit: pair._credit,
        _alias: Some(alias),
        _retirement: retirement.worker_guard(),
    };
    let SealedArchiveOverlay(sealed) = prior.reap_seal(launcher, active).await?;
    drop(sealed.view.file);
    drop(sealed._alias);
    let (view, upper, filesystem) =
        archive_overlay_pair(&builder.file, &sealed.upper.file, sealed.upper_quota, true)
            .map_err(PhysicalRootError::mount)?;
    if view != builder.identity || upper != sealed.upper.mount.attached {
        return Err(PhysicalRootError::RootIdentity);
    }
    let mut mount = sealed.view.mount;
    mount.backing = Some(builder.backing.clone());
    let pending = readonly::ReadOnlyMountClone::from_received_archive_overlay(mount)
        .map_err(PhysicalRootError::mount)?;
    builder.mount = RepositoryMount::SealedArchiveOverlay {
        backing: Box::new(SealedArchiveBacking {
            filesystem,
            quota: sealed.upper_quota,
            read_mount: view.mount,
        }),
        credit: sealed.mount_credit,
    };
    builder.frozen_archive_quota = sealed.frozen_upper;
    let RepositoryMount::SealedArchiveOverlay { credit, .. } = &mut builder.mount else {
        unreachable!("just installed the sealed backing");
    };
    let upper_credit = Arc::get_mut(credit)
        .ok_or(PhysicalRootError::Resource)?
        .split_descriptor_credit(1)?;
    Ok((
        pending,
        ReapedArchiveUpper {
            file: sealed.upper.file,
            identity: upper,
            _credit: upper_credit,
        },
    ))
}

/// The closed sealed data root and its paired token are the only witnesses
/// capable of reducing a layered upper's Archive debit.
pub(in crate::runtime::repository_physical_root) struct VerifiedLayeredArchiveFreeze<'a> {
    root: &'a RepositoryPhysicalRoot,
    class: FrozenArchiveQuota,
}

impl VerifiedLayeredArchiveFreeze<'_> {
    pub(in crate::runtime::repository_physical_root) fn class(&self) -> FrozenArchiveQuota {
        self.class
    }
    pub(in crate::runtime::repository_physical_root) fn matches_binding(
        &self,
        backing: &RepositoryRootBacking,
        identity: RootIdentity,
        reservation: &Arc<RepositoryWorkspaceReservation>,
    ) -> bool {
        std::ptr::eq(backing, self.root.backing.as_ref())
            && identity == self.root.identity
            && Arc::ptr_eq(reservation, &self.root.reservation)
    }
}

impl ReapedArchiveUpper {
    pub(in crate::runtime::repository_physical_root) fn commit(
        self,
        root: &RepositoryPhysicalRoot,
        pending: &readonly::ReadOnlyMountClone,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        root.check_origin(scope, active)?;
        let sealed = root
            .archive_overlay
            .as_ref()
            .ok_or(PhysicalRootError::Mode)?;
        if !same_backing(pending.clone.attached, root.identity)
            || !same_backing(pending.clone.detached, root.identity)
            || !pending
                .clone
                .backing
                .as_ref()
                .is_some_and(|backing| Arc::ptr_eq(backing, &root.backing))
        {
            return Err(PhysicalRootError::Backing);
        }
        let read = root.read_view()?;
        for (file, expected) in [
            (read.file(), root.identity),
            (&pending.clone.token, pending.clone.detached),
        ] {
            let (view, upper, filesystem) =
                archive_overlay_pair(file, &self.file, sealed.quota, true)
                    .map_err(PhysicalRootError::mount)?;
            if view != expected || upper != self.identity || filesystem != sealed.filesystem {
                return Err(PhysicalRootError::Backing);
            }
        }
        if let Some(class) = root.frozen_archive_quota {
            if root.mode != RepositoryWorkspaceMode::Archive || sealed.quota != class.quota() {
                return Err(PhysicalRootError::Backing);
            }
            root.backing
                .freeze_layered_archive(&VerifiedLayeredArchiveFreeze { root, class })?;
        }
        // The attested view now supplies the live filesystem checks. The
        // paired upper FD and its debit retire together on return.
        Ok(())
    }
}

enum Transition {
    Compose {
        lower: SealedArchiveLower,
        renewed: bool,
    },
    Existing {
        prior: ArchiveOverlay,
        process: Option<quota::LayeredProcessQuota>,
    },
}

impl Transition {
    fn input(&self) -> &Root {
        match self {
            Self::Compose { lower, .. } => &lower.mount.root,
            Self::Existing { prior, .. } => &prior.view,
        }
    }

    fn process(&self) -> Option<quota::LayeredProcessQuota> {
        match self {
            Self::Existing { process, .. } => *process,
            Self::Compose { .. } => None,
        }
    }

    fn upper_quota(&self) -> (u64, u64) {
        match self {
            Self::Compose { .. } => PROJECTED_ARCHIVE_UPPER_QUOTA,
            Self::Existing {
                process: Some(proof),
                ..
            } => proof.upper_quota(),
            Self::Existing {
                prior,
                process: None,
            } => prior.upper_quota,
        }
    }
}

struct ArchiveSetup {
    transition: Transition,
    upper: Option<Root>,
    view: Option<Root>,
    seal: Option<(quota::QuotaFacts, quota::QuotaFacts)>,
    reservation: Arc<RepositoryWorkspaceReservation>,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    backing: Arc<RepositoryRootBacking>,
    mount_credit: Arc<ResourceCredit>,
    _overlap: ResourceCredit,
}

impl ArchiveSetup {
    fn new(
        transition: Transition,
        reservation: Arc<RepositoryWorkspaceReservation>,
    ) -> Result<Self, PhysicalRootError> {
        let resources = transition.input().mount.resources.clone();
        let (scope, backing, mount_credit, retirement) = match &transition {
            Transition::Compose { lower, .. } => (
                lower.mount.scope.clone(),
                RepositoryRootBacking::new_layered_archive(
                    &resources,
                    lower.mount._credit.clone(),
                )?,
                Arc::new(resources.reserve(
                    add(
                        std::mem::size_of::<ArchiveOverlay>()
                            + std::mem::size_of::<ArchiveMounts>(),
                        arc_bytes::<ResourceCredit>()?,
                    )?,
                    2,
                    0,
                )?),
                lower.retirement.clone(),
            ),
            Transition::Existing { prior, .. } => (
                prior.scope.clone(),
                prior.backing.clone(),
                prior.mount_credit.clone(),
                prior.retirement.clone(),
            ),
        };
        if scope.workspace() != reservation.workspace() {
            return Err(PhysicalRootError::Reservation);
        }
        // Two new attached descriptors can overlap the still-live old pair.
        // Detached clones have separate admission in attest_successor_mount.
        let overlap = resources.reserve(std::mem::size_of::<Self>(), 2, 0)?;
        let seal = match &transition {
            Transition::Existing {
                prior,
                process: None,
            } => {
                let before = quota::facts_for_quota(&prior.upper.file, prior.upper_quota)?;
                let after = if archive_upper_quota(prior.upper_quota) {
                    FrozenArchiveQuota::compact_facts(before)
                } else {
                    before
                };
                Some((before, after))
            }
            _ => None,
        };
        Ok(Self {
            transition,
            upper: None,
            view: None,
            seal,
            reservation,
            scope,
            resources,
            retirement,
            backing,
            mount_credit,
            _overlap: overlap,
        })
    }

    fn namespace_mount(&self) -> &AttachedMountClone {
        &self.transition.input().mount
    }
    fn upper_quota(&self) -> (u64, u64) {
        self.seal.map_or_else(
            || self.transition.upper_quota(),
            |(_, after)| (after.bytes, after.inodes),
        )
    }
}

impl ProcessLaunch for ArchiveSetup {
    type Output = (ArchiveOverlay, Option<SealedArchiveLower>);

    fn mode(&self) -> RunMode {
        match &self.transition {
            Transition::Compose { .. } => RunMode::ComposeArchiveOverlay,
            Transition::Existing {
                process: Some(_), ..
            } => RunMode::PrepareArchiveOverlayProcess,
            Transition::Existing { process: None, .. } => RunMode::SealArchiveOverlay,
        }
    }
    fn workspace(&self) -> &NormalizedAbsolutePath {
        self.scope.workspace()
    }
    fn display_root(&self) -> &NormalizedAbsolutePath {
        self.reservation.display_root()
    }
    fn request(&self) -> Option<&RepositoryWorkspaceRequest> {
        None
    }
    fn covered_request_owner(&self) -> Option<Arc<CoveredWorkspaceRequest>> {
        None
    }
    fn root_identity(&self) -> Option<RootIdentity> {
        self.view.as_ref().map(|view| view.mount.attached)
    }
    fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.scope
    }
    fn resources(&self) -> &Arc<RepositoryRootResources> {
        &self.resources
    }
    fn retirement_observer(&self) -> Option<RepositoryWorkspaceRetirementObserver> {
        Some(self.retirement.clone())
    }
    fn namespace(&self) -> Result<Option<BorrowedFd<'_>>, PhysicalRootError> {
        Ok(Some(self.namespace_mount().owner.as_fd()))
    }
    fn transfer(
        &mut self,
        socket: BorrowedFd<'_>,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        let send = |kind, root: &Root| {
            send_mount_attachment(
                socket,
                [&root.file, &root.mount.token, &root.mount.owner],
                kind,
                nonce,
                0,
            )
            .map_err(PhysicalRootError::mount)
        };
        match &self.transition {
            Transition::Compose { lower, .. } => {
                let mut quota = wire::Frame::new(wire::Kind::ArchiveLowerQuota, *nonce, 0);
                quota.words[..2].copy_from_slice(&[lower.usage.bytes, lower.usage.inodes]);
                wire::send(socket, &quota, &[])?;
                send(wire::Kind::ArchiveLower, &lower.mount.root)
            }
            Transition::Existing { prior, process } => {
                send(wire::Kind::Incoming, &prior.view)?;
                if process.is_none() {
                    let mut quota = wire::Frame::new(wire::Kind::ArchiveSealQuota, *nonce, 0);
                    quota.words[..2].copy_from_slice(&[prior.upper_quota.0, prior.upper_quota.1]);
                    wire::send(socket, &quota, &[])?;
                }
                send(wire::Kind::ArchiveUpper, &prior.upper)?;
                if let Some(process) = process {
                    send_process_budget(socket, nonce, 0, *process)?;
                }
                Ok(())
            }
        }
    }
    fn verify_archive_layer(
        &mut self,
        kind: wire::Kind,
        file: File,
        token: File,
        owner: File,
        words: [u64; 8],
    ) -> Result<(), PhysicalRootError> {
        let mount = attest_successor_mount(
            &file,
            token,
            owner,
            words,
            &self.resources,
            MountRootKind::Tmpfs,
            Some(self.namespace_mount()),
        )?;
        if self.view.is_some() || self.upper.is_some() {
            return Err(PhysicalRootError::Backing);
        }
        let readonly =
            |file: &File| readonly::check_readonly(file).map_err(PhysicalRootError::mount);
        let upper_quota = self.upper_quota();
        match (&mut self.transition, kind) {
            (Transition::Compose { lower, renewed }, wire::Kind::ArchiveLower) if !*renewed => {
                let root = &mut lower.mount.root;
                let expected = (lower.usage.bytes, lower.usage.inodes);
                if !same_backing(root.mount.attached, mount.attached)
                    || backing_identity_for_quota(&file, expected)? != mount.attached
                {
                    return Err(PhysicalRootError::Backing);
                }
                for descriptor in [&root.file, &file, &mount.token] {
                    readonly(descriptor)?;
                    if quota::facts_for_quota(descriptor, expected)? != lower.usage {
                        return Err(PhysicalRootError::Backing);
                    }
                }
                *root = Root { file, mount };
                *renewed = true;
            }
            (transition, wire::Kind::ArchiveUpper) => {
                if backing_identity_for_quota(&file, upper_quota)? != mount.attached {
                    return Err(PhysicalRootError::Backing);
                }
                match transition {
                    Transition::Compose {
                        lower,
                        renewed: true,
                    } => {
                        if lower.mount.root.mount.attached.device == mount.attached.device {
                            return Err(PhysicalRootError::Backing);
                        }
                        super::readonly::check_writable(&file).map_err(PhysicalRootError::mount)?;
                        super::readonly::check_writable(&mount.token)
                            .map_err(PhysicalRootError::mount)?;
                    }
                    Transition::Existing { prior, process } => {
                        if !same_backing(prior.upper.mount.attached, mount.attached) {
                            return Err(PhysicalRootError::Backing);
                        }
                        for descriptor in [&prior.upper.file, &file, &mount.token] {
                            if let Some(process) = process {
                                if quota::facts_for_quota(descriptor, upper_quota)? != process.after
                                {
                                    return Err(PhysicalRootError::Backing);
                                }
                                super::readonly::check_writable(descriptor)
                                    .map_err(PhysicalRootError::mount)?;
                            } else {
                                readonly(descriptor)?;
                                let (_, after) = self.seal.ok_or(PhysicalRootError::Mode)?;
                                if quota::facts_for_quota(descriptor, upper_quota)? != after {
                                    return Err(PhysicalRootError::Backing);
                                }
                            }
                        }
                    }
                    Transition::Compose { renewed: false, .. } => {
                        return Err(PhysicalRootError::Mode);
                    }
                }
                self.upper = Some(Root { file, mount });
            }
            _ => return Err(PhysicalRootError::Mode),
        }
        Ok(())
    }
    fn verify_successor(
        &mut self,
        file: File,
        token: File,
        owner: File,
        words: [u64; 8],
        quota: Option<[u64; 8]>,
    ) -> Result<(), PhysicalRootError> {
        let expected = self
            .seal
            .map(|(before, after)| before.transition_words(after))
            .or_else(|| self.transition.process().map(|facts| facts.attestation()));
        if self.view.is_some() || quota != expected {
            return Err(PhysicalRootError::Mode);
        }
        let upper = self.upper.as_ref().ok_or(PhysicalRootError::Mode)?;
        let mount = attest_successor_mount(
            &file,
            token,
            owner,
            words,
            &self.resources,
            MountRootKind::ArchiveOverlay,
            Some(self.namespace_mount()),
        )?;
        let sealed = self.mode() == RunMode::SealArchiveOverlay;
        let upper_quota = self.upper_quota();
        check_archive_overlay_quota(&file, &upper.file, upper_quota, sealed)
            .map_err(PhysicalRootError::mount)?;
        match &self.transition {
            Transition::Existing { prior, .. } => {
                if !same_backing(prior.view.mount.attached, mount.attached) {
                    return Err(PhysicalRootError::Backing);
                }
                for alias in [&prior.view.file, &mount.token] {
                    check_archive_overlay_quota(alias, &upper.file, upper_quota, sealed)
                        .map_err(PhysicalRootError::mount)?;
                }
            }
            Transition::Compose { lower, .. } => {
                if mount.attached.device == lower.mount.root.mount.attached.device {
                    return Err(PhysicalRootError::Backing);
                }
                readonly::check_writable(&mount.token).map_err(PhysicalRootError::mount)?;
            }
        }
        self.view = Some(Root { file, mount });
        Ok(())
    }
    fn finish_reaped(
        self,
        capture: ReapedCapture,
        active: &dyn Fn() -> bool,
    ) -> Result<Self::Output, PhysicalRootError> {
        check(&self.scope, active)?;
        let root = self
            .root_identity()
            .ok_or(PhysicalRootError::RootIdentity)?;
        capture.binding().verify_finalize(root, self.mode())?;
        if capture.return_code() != 0
            || !capture.stdout().is_empty()
            || !capture.stderr().is_empty()
        {
            return Err(PhysicalRootError::Snapshot);
        }
        let upper_quota = self.upper_quota();
        if let Some((_, after)) = self.seal {
            let upper = self.upper.as_ref().ok_or(PhysicalRootError::Mode)?;
            let view = self.view.as_ref().ok_or(PhysicalRootError::Mode)?;
            if quota::facts_for_quota(&upper.file, upper_quota)? != after {
                return Err(PhysicalRootError::Backing);
            }
            check_archive_overlay_quota(&view.file, &upper.file, upper_quota, true)
                .map_err(PhysicalRootError::mount)?;
        }
        let frozen_upper = self.seal.and_then(|(before, _)| {
            archive_upper_quota((before.bytes, before.inodes))
                .then(|| FrozenArchiveQuota::select(before))
        });
        let (lower, outcome, lower_usage, alias) = match self.transition {
            Transition::Compose {
                lower,
                renewed: true,
            } => {
                let outcome = lower.projection.outcome();
                let usage = lower.usage;
                (Some(lower), Some(outcome), usage, None)
            }
            Transition::Compose { renewed: false, .. } => return Err(PhysicalRootError::Mode),
            Transition::Existing { prior, .. } => {
                (None, prior.outcome, prior.lower_usage, prior._alias)
            }
        };
        let guard = self.retirement.worker_guard();
        Ok((
            ArchiveOverlay {
                view: self.view.ok_or(PhysicalRootError::RootIdentity)?,
                upper: self.upper.ok_or(PhysicalRootError::RootIdentity)?,
                reservation: self.reservation,
                scope: self.scope,
                outcome,
                lower_usage,
                upper_quota,
                frozen_upper,
                retirement: self.retirement,
                backing: self.backing,
                mount_credit: self.mount_credit,
                _alias: alias,
                _retirement: guard,
            },
            lower,
        ))
    }
}

#[cfg(test)]
#[path = "archive_overlay_tests.rs"]
mod tests;
