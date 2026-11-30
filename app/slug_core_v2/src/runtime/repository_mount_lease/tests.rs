use std::os::fd::AsRawFd;

use super::super::tests::resources;
use super::super::tests::scope;
use super::*;

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
fn mount_child_preflight_requires_a_single_unmounted_directory() {
    let fixture = tempfile::tempdir().unwrap();
    let parent = File::open(fixture.path()).unwrap();
    std::fs::create_dir(fixture.path().join("directory")).unwrap();
    std::os::unix::fs::symlink("directory", fixture.path().join("link")).unwrap();
    assert!(open_mount_directory(&parent, c"directory", false).is_ok());
    assert!(matches!(
        open_mount_directory(&parent, c"link", false),
        Err(MountLeaseError::Io(error)) if error.raw_os_error() == Some(libc::ELOOP)
    ));
    for name in [c"", c".", c"..", c"directory/../directory"] {
        assert!(matches!(
            mount_parent(&parent, name),
            Err(MountLeaseError::AttachedRoot)
        ));
    }
    let root = File::open("/").unwrap();
    assert!(matches!(
        open_mount_directory(&root, c"proc", false),
        Err(MountLeaseError::Io(error)) if error.raw_os_error() == Some(libc::EXDEV)
    ));
    assert!(matches!(
        mount_parent(&root, c"proc/sys"),
        Err(MountLeaseError::Io(error)) if error.raw_os_error() == Some(libc::EXDEV)
    ));
}

#[test]
fn mint_rejects_host_directory_before_clone_and_releases_all_credits() {
    let fixture = tempfile::tempdir().unwrap();
    let root = File::open(fixture.path()).unwrap();
    let resources = resources();
    let baseline = resources.snapshot().retained_bytes;
    let scope = scope();
    assert!(matches!(
        clone_from_attached_root(&root, fixture.path(), &resources, &scope, &|| true),
        Err(MountLeaseError::AttachedRoot)
    ));
    assert_eq!(
        (
            resources.snapshot().retained_bytes,
            resources.snapshot().native_fds,
            resources.snapshot().backing_bytes
        ),
        (baseline, 0, 0)
    );
}

#[test]
fn cancelled_or_inactive_setup_closes_consumed_input_before_any_allocation() {
    let fixture = tempfile::tempdir().unwrap();
    for cancelled in [false, true] {
        let input = File::open(fixture.path()).unwrap();
        let raw = input.as_raw_fd();
        let owner = File::open(fixture.path()).unwrap();
        let resources = resources();
        let baseline = resources.snapshot().retained_bytes;
        let scope = scope();
        if cancelled {
            scope.cancel();
        }
        let result =
            attach_in_owning_namespace(input, &owner, fixture.path(), &resources, &scope, &|| {
                false
            });
        if cancelled {
            assert!(matches!(
                result,
                Err(MountLeaseError::Root(PhysicalRootError::SourceService(
                    SourceServiceError::Cancelled
                )))
            ));
        } else {
            assert!(matches!(
                result,
                Err(MountLeaseError::Root(PhysicalRootError::Inactive))
            ));
        }
        assert_eq!(unsafe { libc::fcntl(raw, libc::F_GETFD) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EBADF));
        assert_eq!(
            (
                resources.snapshot().retained_bytes,
                resources.snapshot().native_fds
            ),
            (baseline, 0)
        );
    }
}
