//! Command-owned composition and sealing of projected Archive mounts.
//! Both transitions run through the private launcher before any payload.
use super::*;
use crate::runtime::ArchiveDistdirPolicy;
use crate::runtime::repository_io::reservations::SourceRootClaim;

/// Mutable view and private upper of one admitted repository. Native launch
/// consumes the pair before either backing can be published as immutable.
#[allow(dead_code)] // Pending integration with Archive progress and Process64.
pub(in crate::runtime::repository_physical_root) struct ArchiveOverlay {
    view: Root,
    upper: Root,
    reservation: Arc<RepositoryWorkspaceReservation>,
    scope: Arc<SourceServiceScope>,
    outcome: archive::ArchiveProjectionOutcome,
    retirement: RepositoryWorkspaceRetirementObserver,
    backing: Arc<RepositoryRootBacking>,
    mount_credit: Arc<ResourceCredit>,
    _retirement: RepositoryWorkspaceRetirementGuard,
}

/// Paired proof carried by ordinary rooted progress. Both descriptors must
/// still name the mounts attested by the composer.
#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct ArchiveMounts {
    view: AttachedMountClone,
    upper: Root,
    _credit: Arc<ResourceCredit>,
}

impl ArchiveMounts {
    pub(in crate::runtime::repository_physical_root) fn writable_identity(
        &self,
        view: &File,
    ) -> Result<RootIdentity, PhysicalRootError> {
        let (identity, upper) = check_archive_overlay_backing(view, &self.upper.file, false)
            .map_err(PhysicalRootError::mount)?;
        if identity != self.view.attached || upper != self.upper.mount.attached {
            return Err(PhysicalRootError::RootIdentity);
        }
        Ok(identity)
    }
}

/// Detached lower authority. A peer must obtain a fresh verification of its
/// exact request before this owner hands the mount to the installed helper.
#[allow(dead_code)] // Pending integration with the command's Archive frontier.
pub(in crate::runtime::repository_physical_root) struct SealedArchiveLower {
    projection: archive::FirstArchiveProjection,
    mount: SealedLower,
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
        let capture = archive::VerifiedWorkspaceArchiveCapture::capture(
            request, resources, runtime, distdirs, scope, active,
        )?;
        let mut projection = None;
        let base = runtime.block_on(seal_layer(
            domain.borrow_namespace(),
            scope,
            resources,
            retirement.clone(),
            launcher,
            active,
            |root| {
                projection = Some(capture.project_first_archive(root, scope, active)?);
                Ok(())
            },
        ))?;
        domain
            .check_clone(&base.root.mount, scope, active)
            .map_err(PhysicalRootError::mount)?;
        let lower = Self {
            projection: projection.ok_or(PhysicalRootError::Snapshot)?,
            mount: SealedLower {
                root: base.root,
                scope: base.scope,
                _credit: base.credit,
                _root_credit: None,
                _retirement: base.retirement,
            },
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
            RepositoryWritableMount::ArchiveOverlay(Box::new(ArchiveMounts {
                view: self.view.mount,
                upper: self.upper,
                _credit: self.mount_credit,
            })),
            scope,
            active,
        )?;
        builder.retirement = Some(self._retirement);
        Ok((builder, self.outcome))
    }

    pub(in crate::runtime::repository_physical_root) async fn seal(
        self,
        launcher: &RepositoryWorkspaceLauncher,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<SealedArchiveOverlay, PhysicalRootError> {
        let reservation = self.reservation.clone();
        let launch = ArchiveSetup::new(Transition::Seal(self), reservation)?;
        let (view, _) = process_owner::run(launch, launcher.platform()?, active).await?;
        Ok(SealedArchiveOverlay(view))
    }
}

enum Transition {
    Compose {
        lower: SealedArchiveLower,
        renewed: bool,
    },
    Seal(ArchiveOverlay),
}

impl Transition {
    fn input(&self) -> &Root {
        match self {
            Self::Compose { lower, .. } => &lower.mount.root,
            Self::Seal(prior) => &prior.view,
        }
    }
}

struct ArchiveSetup {
    transition: Transition,
    upper: Option<Root>,
    view: Option<Root>,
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
            Transition::Seal(prior) => (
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
        Ok(Self {
            transition,
            upper: None,
            view: None,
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
}

impl ProcessLaunch for ArchiveSetup {
    type Output = (ArchiveOverlay, Option<SealedArchiveLower>);

    fn mode(&self) -> RunMode {
        match &self.transition {
            Transition::Compose { .. } => RunMode::ComposeArchiveOverlay,
            Transition::Seal(_) => RunMode::SealArchiveOverlay,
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
            Transition::Compose { lower, .. } => send(wire::Kind::ArchiveLower, &lower.mount.root),
            Transition::Seal(prior) => {
                send(wire::Kind::Incoming, &prior.view)?;
                send(wire::Kind::ArchiveUpper, &prior.upper)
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
        let mount = attest_successor(&file, token, owner, words, &self.resources)?;
        if mount.namespace != self.namespace_mount().namespace
            || self.view.is_some()
            || self.upper.is_some()
        {
            return Err(PhysicalRootError::Backing);
        }
        let readonly =
            |file: &File| readonly::check_readonly(file).map_err(PhysicalRootError::mount);
        match (&mut self.transition, kind) {
            (Transition::Compose { lower, renewed }, wire::Kind::ArchiveLower) if !*renewed => {
                let root = &mut lower.mount.root;
                if !same_backing(root.mount.attached, mount.attached)
                    || backing_identity_for_quota(&file, SELECTED_RUNTIME_QUOTA)? != mount.attached
                {
                    return Err(PhysicalRootError::Backing);
                }
                readonly(&root.file)?;
                readonly(&file)?;
                readonly(&mount.token)?;
                *root = Root { file, mount };
                *renewed = true;
            }
            (transition, wire::Kind::ArchiveUpper) => {
                if backing_identity_for_quota(&file, quota(RepositoryWorkspaceMode::Archive))?
                    != mount.attached
                {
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
                    Transition::Seal(prior) => {
                        if !same_backing(prior.upper.mount.attached, mount.attached) {
                            return Err(PhysicalRootError::Backing);
                        }
                        readonly(&prior.upper.file)?;
                        readonly(&file)?;
                        readonly(&mount.token)?;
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
        if self.view.is_some() || quota.is_some() {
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
        )?;
        if mount.namespace != self.namespace_mount().namespace {
            return Err(PhysicalRootError::Backing);
        }
        let sealed = matches!(&self.transition, Transition::Seal(_));
        check_archive_overlay_backing(&file, &upper.file, sealed)
            .map_err(PhysicalRootError::mount)?;
        match &self.transition {
            Transition::Seal(prior) => {
                if !same_backing(prior.view.mount.attached, mount.attached) {
                    return Err(PhysicalRootError::Backing);
                }
                for alias in [&prior.view.file, &mount.token] {
                    readonly::check_readonly(alias).map_err(PhysicalRootError::mount)?;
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
        let (lower, outcome) = match self.transition {
            Transition::Compose {
                lower,
                renewed: true,
            } => {
                let outcome = lower.projection.outcome();
                (Some(lower), outcome)
            }
            Transition::Compose { renewed: false, .. } => return Err(PhysicalRootError::Mode),
            Transition::Seal(prior) => (None, prior.outcome),
        };
        let guard = self.retirement.worker_guard();
        Ok((
            ArchiveOverlay {
                view: self.view.ok_or(PhysicalRootError::RootIdentity)?,
                upper: self.upper.ok_or(PhysicalRootError::RootIdentity)?,
                reservation: self.reservation,
                scope: self.scope,
                outcome,
                retirement: self.retirement,
                backing: self.backing,
                mount_credit: self.mount_credit,
                _retirement: guard,
            },
            lower,
        ))
    }
}

#[cfg(test)]
#[path = "archive_overlay_tests.rs"]
mod tests;
