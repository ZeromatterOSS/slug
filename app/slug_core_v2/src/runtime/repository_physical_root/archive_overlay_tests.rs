//! Installed mount qualification. Its raw descriptors remain test-owned.
use std::io::Read;
use std::time::Duration;
use std::time::Instant;

use super::*;
use crate::runtime::repository_root_io::WriteMode;

struct ArchiveOverlay {
    view: Root,
    upper: Root,
    lower_backing: Arc<ResourceCredit>,
    upper_backing: Arc<ResourceCredit>,
    _retirement: RepositoryWorkspaceRetirementGuard,
}

struct ArchiveSetup {
    prior: Option<ArchiveOverlay>,
    lower: Option<SealedLower>,
    upper: Option<Root>,
    view: Option<Root>,
    renewed_lower: bool,
    display: NormalizedAbsolutePath,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    lower_backing: Arc<ResourceCredit>,
    upper_backing: Arc<ResourceCredit>,
    _overlap: ResourceCredit,
}

impl ArchiveSetup {
    fn namespace_mount(&self) -> &AttachedMountClone {
        if let Some(prior) = &self.prior {
            &prior.view.mount
        } else {
            &self.lower.as_ref().unwrap().root.mount
        }
    }
}

impl ProcessLaunch for ArchiveSetup {
    type Output = (ArchiveOverlay, Option<SealedLower>);

    fn mode(&self) -> RunMode {
        if self.prior.is_some() {
            RunMode::SealArchiveOverlay
        } else {
            RunMode::ComposeArchiveOverlay
        }
    }
    fn workspace(&self) -> &NormalizedAbsolutePath {
        self.scope.workspace()
    }
    fn display_root(&self) -> &NormalizedAbsolutePath {
        &self.display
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
        if let Some(prior) = &self.prior {
            send(wire::Kind::Incoming, &prior.view)?;
            send(wire::Kind::ArchiveUpper, &prior.upper)
        } else {
            send(wire::Kind::ArchiveLower, &self.lower.as_ref().unwrap().root)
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
        if mount.namespace != self.namespace_mount().namespace || self.view.is_some() {
            return Err(PhysicalRootError::Backing);
        }
        let readonly =
            |file: &File| readonly::check_readonly(file).map_err(PhysicalRootError::mount);
        match kind {
            wire::Kind::ArchiveLower
                if self.prior.is_none() && !self.renewed_lower && self.upper.is_none() =>
            {
                let lower = self.lower.as_mut().unwrap();
                if !same_backing(lower.root.mount.attached, mount.attached)
                    || backing_identity_for_quota(&file, SELECTED_RUNTIME_QUOTA)? != mount.attached
                {
                    return Err(PhysicalRootError::Backing);
                }
                readonly(&lower.root.file)?;
                readonly(&file)?;
                readonly(&mount.token)?;
                lower.root = Root { file, mount };
                self.renewed_lower = true;
            }
            wire::Kind::ArchiveUpper
                if self.upper.is_none() && (self.renewed_lower || self.prior.is_some()) =>
            {
                if backing_identity_for_quota(&file, quota(RepositoryWorkspaceMode::Archive))?
                    != mount.attached
                {
                    return Err(PhysicalRootError::Backing);
                }
                if let Some(prior) = &self.prior {
                    if !same_backing(prior.upper.mount.attached, mount.attached) {
                        return Err(PhysicalRootError::Backing);
                    }
                    readonly(&prior.upper.file)?;
                    readonly(&file)?;
                    readonly(&mount.token)?;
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
        let sealed = self.prior.is_some();
        check_archive_overlay_backing(&file, &upper.file, sealed)
            .map_err(PhysicalRootError::mount)?;
        if let Some(prior) = &self.prior {
            if !same_backing(prior.view.mount.attached, mount.attached) {
                return Err(PhysicalRootError::Backing);
            }
            for alias in [&prior.view.file, &mount.token] {
                readonly::check_readonly(alias).map_err(PhysicalRootError::mount)?;
            }
        } else if mount.attached.device == self.lower.as_ref().unwrap().root.mount.attached.device {
            return Err(PhysicalRootError::Backing);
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
        Ok((
            ArchiveOverlay {
                view: self.view.ok_or(PhysicalRootError::RootIdentity)?,
                upper: self.upper.ok_or(PhysicalRootError::RootIdentity)?,
                lower_backing: self.lower_backing,
                upper_backing: self.upper_backing,
                _retirement: self.retirement.worker_guard(),
            },
            self.lower,
        ))
    }
}

#[test]
#[ignore = "requires the installed repository helper and unprivileged overlayfs"]
fn installed_archive_overlay_hands_off_and_seals_both_backings() {
    let path = "/__slug_repositories__/archive_overlay_fixture";
    let reservation = super::super::super::native_tests::reservation(Path::new(path), 31);
    let limits = io_limits(RepositoryWorkspaceMode::Archive, &reservation);
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(64 << 20, 512, 8 << 30).unwrap(),
    )
    .unwrap();
    let work = Instant::now() + Duration::from_secs(10);
    let scope = SourceServiceScope::new_command(
        reservation.workspace().clone(),
        work,
        work + Duration::from_secs(2),
        Default::default(),
        resources.clone(),
    )
    .unwrap();
    let command = RepositoryWorkspaceCommand::new(
        reservation.workspace().clone(),
        reservation.lease(),
        reservation.limits(),
        resources.clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap();
    let retirement = command.retirement_observer();
    let launcher = command.launcher();
    let baseline = resources.snapshot();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let bootstrap =
            launch::BootstrapLaunch::new(reservation, resources.clone(), scope.clone(), &|| true)
                .unwrap();
        let (seed, namespace) =
            process_owner::run(bootstrap, launcher.platform().unwrap(), &|| true)
                .await
                .unwrap();
        drop(seed);
        let body = [b'L'; 8192];
        let base = seal_layer(
            &namespace.clone.owner,
            &scope,
            &resources,
            retirement.clone(),
            launcher,
            &|| true,
            |file| {
                RootIo::new(file, limits)?
                    .write_file(
                        Path::new("data"),
                        &body,
                        0o755,
                        WriteMode::CreateNew,
                        &|| true,
                    )
                    .map_err(Into::into)
            },
        )
        .await
        .unwrap();
        drop(namespace);
        let lower = SealedLower {
            root: base.root,
            scope: base.scope,
            _credit: base.credit,
            _root_credit: None,
            _retirement: base.retirement,
        };
        let setup = |lower: Option<SealedLower>, prior: Option<ArchiveOverlay>| {
            let (lower_backing, upper_backing) = if let Some(prior) = &prior {
                (prior.lower_backing.clone(), prior.upper_backing.clone())
            } else {
                (
                    lower.as_ref().unwrap()._credit.clone(),
                    Arc::new(resources.reserve(4096, 2, ARCHIVE_BYTES).unwrap()),
                )
            };
            ArchiveSetup {
                lower,
                prior,
                lower_backing,
                upper_backing,
                upper: None,
                view: None,
                renewed_lower: false,
                display: NormalizedAbsolutePath::new(path).unwrap(),
                scope: scope.clone(),
                resources: resources.clone(),
                retirement: retirement.clone(),
                _overlap: resources.reserve(4096, 2, 0).unwrap(),
            }
        };
        let (first, lower) = process_owner::run(
            setup(Some(lower), None),
            launcher.platform().unwrap(),
            &|| true,
        )
        .await
        .unwrap();
        let (peer, lower) =
            process_owner::run(setup(lower, None), launcher.platform().unwrap(), &|| true)
                .await
                .unwrap();
        drop(lower);
        assert_ne!(
            first.view.mount.attached.device,
            peer.view.mount.attached.device
        );
        // The blank uppers still have the same capacity and usage.
        assert!(check_archive_overlay_backing(&first.view.file, &peer.upper.file, false).is_err());
        assert_eq!(resources.snapshot().backing_bytes, 3 * ARCHIVE_BYTES);
        let file = Path::new("data");
        RootIo::new(&first.view.file, limits)
            .unwrap()
            .write_file(file, b"private", 0o640, WriteMode::ReplaceRegular, &|| true)
            .unwrap();
        let read = |root: &File| {
            let mut bytes = Vec::new();
            RootIo::new(root, limits)
                .unwrap()
                .open_read_regular(file)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            bytes
        };
        assert_eq!(read(&peer.view.file), body);
        let aliases = resources.reserve(0, 2, 0).unwrap();
        let old_view = first.view.file.try_clone().unwrap();
        let old_upper = first.upper.file.try_clone().unwrap();
        let id = first.view.mount.attached;
        let (sealed, _) = process_owner::run(
            setup(None, Some(first)),
            launcher.platform().unwrap(),
            &|| true,
        )
        .await
        .unwrap();
        assert!(same_backing(id, sealed.view.mount.attached));
        assert_eq!(read(&sealed.view.file), b"private");
        for file in [&old_view, &old_upper] {
            readonly::check_readonly(file).unwrap();
            let error = RootIo::new(file, limits)
                .unwrap()
                .write_file(
                    Path::new("late"),
                    b"refused",
                    0o644,
                    WriteMode::CreateNew,
                    &|| true,
                )
                .unwrap_err();
            assert_eq!(error.raw_os_error(), Some(libc::EROFS));
        }
        drop((old_view, old_upper, aliases, sealed));
        assert_eq!(resources.snapshot().backing_bytes, 2 * ARCHIVE_BYTES);
        readonly::check_writable(&peer.view.file).unwrap();
        assert_eq!(read(&peer.view.file), body);

        // A raw upper writer is outside the view. Its existence must still
        // prevent the pair from being published as sealed.
        let backing = peer.upper_backing.clone();
        let writer_credit = resources.reserve(0, 1, 0).unwrap();
        let writer = RootIo::new(&peer.upper.file, limits)
            .unwrap()
            .open_write_regular(Path::new("held-writer"), WriteMode::CreateNew)
            .unwrap();
        let result = process_owner::run(
            setup(None, Some(peer)),
            launcher.platform().unwrap(),
            &|| true,
        )
        .await;
        assert!(matches!(result, Err(PhysicalRootError::Io(error))
            if error.to_string() == format!("repository helper stage 24 errno {}", libc::EBUSY)));
        assert_eq!(resources.snapshot().backing_bytes, ARCHIVE_BYTES);
        drop((writer, writer_credit, backing));
    });
    let final_state = resources.snapshot();
    assert_eq!(final_state.retained_bytes, baseline.retained_bytes);
    assert_eq!(final_state.native_fds, baseline.native_fds);
    assert_eq!(final_state.backing_bytes, baseline.backing_bytes);
}
