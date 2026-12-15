//! Exercise the installed runner's sealed Archive mount-group handoff.

use super::*;
use crate::runtime::repository_physical_root::mount_lease::archive_read_group::ArchiveGroupMember;
use crate::runtime::repository_physical_root::mount_lease::archive_read_group::PackArchiveReadGroup;
use crate::runtime::repository_physical_root::native_fixture::DEADLINE;
use crate::runtime::repository_physical_root::read_view::ArchiveReadFile;

const BODY: [&[u8]; 2] = [b"first frozen archive", b"second frozen archive"];

#[test]
#[ignore = "requires installed Archive helper, Bubblewrap and unprivileged overlayfs"]
fn installed_detached_archive_mount_group_preserves_original_read_roots() {
    let first = reservation(Path::new("/__slug_repositories__/group_first"), 71);
    let second = reservation(Path::new("/__slug_repositories__/group_second"), 72);
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 << 20, 512, 8 << 30).unwrap(),
    )
    .unwrap();
    let baseline = resources.snapshot();
    let work = Instant::now() + Duration::from_secs(27);
    let scope = SourceServiceScope::new_command(
        first.workspace().clone(),
        work,
        work + Duration::from_secs(2),
        Default::default(),
        resources.clone(),
    )
    .unwrap();
    let request = RepositoryWorkspaceCommand::new(
        first.workspace().clone(),
        first.lease(),
        first.limits(),
        resources.clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap();
    let retirement = request.retirement_observer();
    let launcher = request.launcher();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let bootstrap =
        launch::BootstrapLaunch::new(first.clone(), resources.clone(), scope.clone(), &|| true)
            .unwrap();
    let (seed, initial) = runtime
        .block_on(process_owner::run(
            bootstrap,
            launcher.platform().unwrap(),
            &|| true,
        ))
        .unwrap();
    let domain = NativeMountDomain::from_initial(&seed, &initial, &scope, &|| true).unwrap();
    drop((seed, initial));

    let seal = |reservation, body: &[u8]| {
        let (file, digest) = tiny_archive(body);
        let request = archive_request(
            reservation,
            file.path(),
            digest,
            "package",
            GeneratedRepositoryArchiveFormat::TarGz,
        );
        let (lower, overlay) = SealedArchiveLower::initialize(
            &request,
            &domain,
            &scope,
            &resources,
            retirement.clone(),
            launcher,
            &runtime,
            &ArchiveDistdirPolicy::default(),
            &|| true,
        )
        .unwrap();
        drop(lower);
        let SealedArchiveOverlay(sealed) =
            runtime.block_on(overlay.seal(launcher, &|| true)).unwrap();
        sealed
    };
    let sealed = [seal(first.clone(), BODY[0]), seal(second, BODY[1])];
    let identities = sealed.each_ref().map(|archive| archive.view.mount.detached);
    let sealed_backing_bytes = resources.snapshot().backing_bytes;
    assert_ne!(identities[0].device, identities[1].device);
    let members = sealed.each_ref().map(|archive| {
        let debit = resources
            .reserve(arc_bytes::<ArchiveReadFile>().unwrap(), 1, 0)
            .unwrap();
        let file = archive.view.mount.token.try_clone().unwrap();
        ArchiveGroupMember {
            reservation: archive.reservation.clone(),
            read: ArchiveReadFile::new(file, debit),
            identity: archive.view.mount.detached,
            backing: archive.backing.clone(),
            frozen: None,
        }
    });
    let pack = PackArchiveReadGroup::new(
        members.into_iter(),
        domain.clone(),
        scope.clone(),
        resources.clone(),
        retirement.clone(),
        &|| true,
    )
    .unwrap();
    // Keep both real archives and the pending group live at the retained
    // Stage 10 handoff's observed pressure.
    #[cfg(target_env = "gnu")]
    const OCCUPIED_AT_HANDOFF: usize = 536_023_048;
    #[cfg(not(target_env = "gnu"))]
    const OCCUPIED_AT_HANDOFF: usize = 535_325_920;
    let pressure = resources
        .reserve(OCCUPIED_AT_HANDOFF - resources.snapshot().retained_bytes, 0, 0)
        .unwrap();
    let group = runtime
        .block_on(process_owner::run(
            pack,
            launcher.platform().unwrap(),
            &|| true,
        ))
        .unwrap();
    drop(pressure);
    let limits = io_limits(RepositoryWorkspaceMode::Archive, &first);
    let read = |file: &File, expected: &[u8]| {
        let io = RootIo::new(file, limits).unwrap();
        let mut contents = Vec::new();
        io.open_read_regular(Path::new("data"))
            .unwrap()
            .read_to_end(&mut contents)
            .unwrap();
        assert_eq!(contents, expected);
    };
    for (index, expected) in identities.into_iter().enumerate() {
        assert!(group.member(index, identities[1 - index]).is_err());
        let child = group.member(index, expected).unwrap();
        read(&child, BODY[index]);
        read(&sealed[index].view.mount.token, BODY[index]);
    }
    drop((sealed, domain, request));
    assert!(retirement.wait_until(Instant::now() + DEADLINE));
    // The single group descriptor pins both original backing charges.
    assert_eq!(resources.snapshot().native_fds, baseline.native_fds + 1);
    assert_eq!(
        resources.snapshot().backing_bytes,
        sealed_backing_bytes + 4096
    );
    for (index, expected) in identities.into_iter().enumerate() {
        let child = group.member(index, expected).unwrap();
        read(&child, BODY[index]);
    }
    drop(group);
    assert_eq!(resources.snapshot().native_fds, baseline.native_fds);
    assert_eq!(resources.snapshot().backing_bytes, baseline.backing_bytes);
}
