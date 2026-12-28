use super::*;

/// Expand only the private upper. The active view and its original mount ID
/// stay with the builder while the no-payload helper owns the upper's token.
pub(in crate::runtime::repository_physical_root) async fn grow_bound_archive(
    builder: &mut RepositoryPhysicalRootBuilder,
    domain: &NativeMountDomain,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    scope: &Arc<SourceServiceScope>,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<(), PhysicalRootError> {
    let RepositoryMount::ArchiveOverlay(pair) = &builder.mount else {
        return Err(PhysicalRootError::Mode);
    };
    if pair.upper_quota != PROJECTED_ARCHIVE_UPPER_QUOTA {
        return Err(PhysicalRootError::Mode);
    }
    pair.check_archive_write_binding(builder, domain, scope, active)?;
    let before = quota::facts_for_quota(&pair.upper.file, PROJECTED_ARCHIVE_UPPER_QUOTA)?;
    let (bytes, inodes) = quota(RepositoryWorkspaceMode::Archive);
    let after = quota::QuotaFacts {
        bytes,
        inodes,
        ..before
    };
    let platform = launcher.platform()?;
    let credit = builder
        .resources
        .reserve(std::mem::size_of::<Growth>(), 1, 0)?;
    builder
        .backing
        .prepay_projected_upper(builder.identity, &builder.reservation, bytes)?;
    let transitioning = RepositoryMount::TransitioningArchiveOverlay {
        _credit: pair._credit.clone(),
    };
    let RepositoryMount::ArchiveOverlay(pair) =
        std::mem::replace(&mut builder.mount, transitioning)
    else {
        unreachable!("checked the projected archive pair");
    };
    let pair = process_owner::run(
        Growth {
            pair,
            successor: None,
            before,
            after,
            reservation: builder.reservation.clone(),
            scope: scope.clone(),
            retirement,
            _backing: builder.backing.clone(),
            _credit: credit,
        },
        platform,
        active,
    )
    .await?;
    domain
        .check_clone(&pair.upper.mount, scope, active)
        .map_err(PhysicalRootError::mount)?;
    if pair.writable_identity(&builder.file)? != builder.identity {
        return Err(PhysicalRootError::RootIdentity);
    }
    builder
        .backing
        .commit_archive_growth(builder.identity, &builder.reservation)?;
    builder.mount = RepositoryMount::ArchiveOverlay(pair);
    Ok(())
}

struct Growth {
    pair: Box<ArchiveMounts>,
    successor: Option<Root>,
    before: quota::QuotaFacts,
    after: quota::QuotaFacts,
    reservation: Arc<RepositoryWorkspaceReservation>,
    scope: Arc<SourceServiceScope>,
    retirement: RepositoryWorkspaceRetirementObserver,
    _backing: Arc<RepositoryRootBacking>,
    _credit: ResourceCredit,
}

impl ProcessLaunch for Growth {
    type Output = Box<ArchiveMounts>;

    fn mode(&self) -> RunMode {
        RunMode::GrowProjectedArchiveUpper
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
        self.successor.as_ref().map(|upper| upper.mount.attached)
    }
    fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.scope
    }
    fn resources(&self) -> &Arc<RepositoryRootResources> {
        &self.pair.upper.mount.resources
    }
    fn retirement_observer(&self) -> Option<RepositoryWorkspaceRetirementObserver> {
        Some(self.retirement.clone())
    }
    fn namespace(&self) -> Result<Option<BorrowedFd<'_>>, PhysicalRootError> {
        Ok(Some(self.pair.upper.mount.owner.as_fd()))
    }
    fn transfer(
        &mut self,
        socket: BorrowedFd<'_>,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        let upper = &self.pair.upper;
        send_mount_attachment(
            socket,
            [&upper.file, &upper.mount.token, &upper.mount.owner],
            wire::Kind::Incoming,
            nonce,
            0,
        )
        .map_err(PhysicalRootError::mount)
    }
    fn verify_successor(
        &mut self,
        file: File,
        token: File,
        owner: File,
        words: [u64; 8],
        quota: Option<[u64; 8]>,
    ) -> Result<(), PhysicalRootError> {
        if self.successor.is_some() || quota != Some(self.before.transition_words(self.after)) {
            return Err(PhysicalRootError::Backing);
        }
        let mount = attest_successor(&file, token, owner, words, self.resources())?;
        let prior = &self.pair.upper;
        let target = (self.after.bytes, self.after.inodes);
        if mount.namespace != prior.mount.namespace
            || mount.attached != prior.mount.detached
            || backing_identity_for_quota(&prior.file, target)? != prior.mount.attached
            || backing_identity_for_quota(&file, target)? != mount.attached
        {
            return Err(PhysicalRootError::RootIdentity);
        }
        for fd in [&prior.file, &file, &mount.token] {
            readonly::check_writable(fd).map_err(PhysicalRootError::mount)?;
            if quota::facts_for_quota(fd, target)? != self.after {
                return Err(PhysicalRootError::Backing);
            }
        }
        self.successor = Some(Root { file, mount });
        Ok(())
    }
    fn finish_reaped(
        mut self,
        capture: ReapedCapture,
        active: &dyn Fn() -> bool,
    ) -> Result<Self::Output, PhysicalRootError> {
        check(&self.scope, active)?;
        let upper = self
            .successor
            .take()
            .ok_or(PhysicalRootError::RootIdentity)?;
        capture
            .binding()
            .verify_finalize(upper.mount.attached, self.mode())?;
        if capture.return_code() != 0
            || !capture.stdout().is_empty()
            || !capture.stderr().is_empty()
        {
            return Err(PhysicalRootError::Snapshot);
        }
        let target = (self.after.bytes, self.after.inodes);
        if quota::facts_for_quota(&upper.file, target)? != self.after {
            return Err(PhysicalRootError::Backing);
        }
        self.pair.upper = upper;
        self.pair.commit_quota(target);
        Ok(self.pair)
    }
}
