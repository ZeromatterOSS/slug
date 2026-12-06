//! Qualify moving sealed Archive tokens under one detached read-only mount.
use std::ffi::OsStr;
use std::os::fd::AsFd;
use std::os::fd::AsRawFd;
use std::os::fd::BorrowedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::process::Stdio;

use nix::sys::socket::AddressFamily;
use nix::sys::socket::SockFlag;
use nix::sys::socket::SockType;
use nix::sys::socket::socketpair;

use super::*;
use crate::runtime::repository_physical_root::native_fixture::DEADLINE;
use crate::runtime::repository_physical_root::native_fixture::Reap;
use crate::runtime::repository_physical_root::native_fixture::STDERR_BYTES;
use crate::runtime::repository_physical_root::native_fixture::TEXT_BYTES;
use crate::runtime::repository_physical_root::native_fixture::drain;
use crate::runtime::repository_physical_root::native_fixture::nonblocking;
use crate::runtime::repository_physical_root::native_fixture::pause;
use crate::runtime::repository_physical_root::native_fixture::preflight_for;
use crate::runtime::repository_physical_root::native_fixture::receive_bounded;
use crate::runtime::repository_physical_root::process_owner::bwrap_path;

const HELPER: &str = "runtime::repository_physical_root::mount_lease::selected_runtime_volume::archive_overlay::tests::mount_group::trusted_archive_mount_group_helper";
const PARENT: &CStr = c"/tmp/slug-archive-read-group";
const SLOTS: [&CStr; 2] = [c"first", c"second"];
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
    let backings = sealed.each_ref().map(|archive| archive.backing.clone());
    let original = sealed.each_ref().map(|archive| &archive.view.mount.token);
    let identities = sealed.each_ref().map(|archive| archive.view.mount.detached);
    let sealed_backing_bytes = resources.snapshot().backing_bytes;
    assert_ne!(identities[0].device, identities[1].device);
    let (inflight, group) = launch_group(&domain, original, &resources).unwrap();
    assert!(readonly::check_readonly(&group).is_ok());
    let group_identity = identity(&group).unwrap();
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
    for ((slot, direct), (expected, content)) in SLOTS
        .into_iter()
        .zip(original)
        .zip(identities.into_iter().zip(BODY))
    {
        // The group resolver crosses a mount boundary only on the attested
        // slot. The resulting child FD starts the ordinary rooted read.
        assert!(matches!(
            open_mount_directory(&group, slot, false),
            Err(MountLeaseError::Io(error)) if error.raw_os_error() == Some(libc::EXDEV)
        ));
        let child = open_mount_directory(&group, slot, true).unwrap();
        assert_eq!(
            mount_identity(&child, MountRootKind::ArchiveOverlay).unwrap(),
            expected
        );
        assert_ne!(expected.mount, group_identity.mount);
        readonly::check_readonly(&child).unwrap();
        read(&child, content);
        read(direct, content);
    }
    drop((sealed, domain));
    // The group retains the original backing charges after their FDs close.
    assert_eq!(
        resources.snapshot().backing_bytes,
        sealed_backing_bytes + 4096
    );
    for (slot, content) in SLOTS.into_iter().zip(BODY) {
        let child = open_mount_directory(&group, slot, true).unwrap();
        read(&child, content);
    }
    drop((group, inflight, backings, request));
    assert!(retirement.wait_until(Instant::now() + DEADLINE));
    assert_eq!(resources.snapshot().native_fds, baseline.native_fds);
    assert_eq!(resources.snapshot().backing_bytes, baseline.backing_bytes);
}

fn launch_group(
    domain: &NativeMountDomain,
    inputs: [&File; 2],
    resources: &Arc<RepositoryRootResources>,
) -> io::Result<(ResourceCredit, File)> {
    let binary = std::env::current_exe()?;
    preflight_for(&binary, HELPER)?;
    let credit = resources
        .reserve(64 * 1024, 16, 4096)
        .map_err(|error| io::Error::other(format!("{error:?}")))?;
    let (parent, child) = socketpair(
        AddressFamily::Unix,
        SockType::SeqPacket,
        None,
        SockFlag::SOCK_CLOEXEC,
    )
    .map_err(io::Error::from)?;
    let mut nonce = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut nonce)?;
    wire::send(
        parent.as_fd(),
        &wire::Frame::new(wire::Kind::Incoming, nonce, 0),
        &inputs.map(|file| file.as_fd()),
    )?;
    let owner = domain.borrow_namespace().as_raw_fd();
    let mut command = Command::new(bwrap_path());
    command
        .args([
            "--userns",
            &owner.to_string(),
            "--unshare-pid",
            "--unshare-net",
            "--unshare-ipc",
            "--unshare-uts",
            "--die-with-parent",
            "--new-session",
            "--uid",
            "0",
            "--gid",
            "0",
            "--clearenv",
            "--cap-drop",
            "ALL",
            "--cap-add",
            "CAP_SYS_ADMIN",
            "--ro-bind",
            "/",
            "/",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--setenv",
            "SLUG_ARCHIVE_MOUNT_GROUP_FIXTURE",
            "1",
            "--",
        ])
        .arg(binary)
        .args([
            "--ignored",
            "--exact",
            HELPER,
            "--nocapture",
            "--test-threads=1",
        ])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::from(child))
        .stderr(Stdio::piped())
        .process_group(0);
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(owner, libc::F_SETFD, 0) < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = Reap(command.spawn()?);
    drop(command);
    let mut stderr = child.0.stderr.take().unwrap();
    nonblocking(stderr.as_raw_fd())?;
    let deadline = Instant::now() + DEADLINE;
    let mut err = Vec::new();
    let mut noise = 0usize;
    let mut group = None;
    let mut end = false;
    loop {
        while let Some((bytes, mut fds)) = receive_bounded(parent.as_raw_fd(), 1)? {
            if bytes.is_empty() {
                end = true;
                break;
            }
            if fds.is_empty() {
                noise += bytes.len();
                if noise > TEXT_BYTES || wire::Frame::decode(&bytes).is_ok() {
                    return Err(io::Error::other("invalid archive group helper output"));
                }
                continue;
            }
            let frame = wire::Frame::decode(&bytes)?;
            if frame != wire::Frame::new(wire::Kind::Successor, nonce, 0) || group.is_some() {
                return Err(io::Error::other("invalid archive group receipt"));
            }
            group = fds.pop().map(File::from);
        }
        let err_end = drain(&mut stderr, &mut err, STDERR_BYTES)?;
        if let Some(status) = child.0.try_wait()?
            && end
            && err_end
        {
            if !status.success() || !err.is_empty() {
                return Err(io::Error::other(String::from_utf8_lossy(&err).into_owned()));
            }
            return Ok((
                credit,
                group.ok_or_else(|| io::Error::other("missing archive group"))?,
            ));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "archive group helper deadline",
            ));
        }
        pause()?;
    }
}

#[test]
#[ignore = "invoked only by the bounded installed Archive mount-group test"]
fn trusted_archive_mount_group_helper() {
    assert_eq!(
        std::env::var("SLUG_ARCHIVE_MOUNT_GROUP_FIXTURE").as_deref(),
        Ok("1")
    );
    let socket = unsafe { BorrowedFd::borrow_raw(1) };
    let (request, tokens) = wire::receive(socket).unwrap();
    assert_eq!(
        request,
        wire::Frame::new(wire::Kind::Incoming, request.nonce, 0)
    );
    let tokens: [File; 2] = tokens.try_into().unwrap();
    let path = Path::new(OsStr::from_bytes(PARENT.to_bytes()));
    std::fs::create_dir(path).unwrap();
    assert_eq!(
        unsafe {
            libc::mount(
                c"tmpfs".as_ptr(),
                PARENT.as_ptr(),
                c"tmpfs".as_ptr(),
                libc::MS_NODEV | libc::MS_NOSUID,
                c"size=4096,nr_inodes=8,mode=0700".as_ptr().cast(),
            )
        },
        0
    );
    let stage = File::open(path).unwrap();
    for slot in SLOTS {
        assert_eq!(
            unsafe { libc::mkdirat(stage.as_raw_fd(), slot.as_ptr(), 0o700) },
            0
        );
    }
    assert_eq!(
        unsafe {
            libc::mount(
                std::ptr::null(),
                PARENT.as_ptr(),
                std::ptr::null(),
                libc::MS_REMOUNT | libc::MS_RDONLY | libc::MS_NODEV | libc::MS_NOSUID,
                std::ptr::null(),
            )
        },
        0
    );
    let group = detach_tree(&stage, false).unwrap();
    readonly::check_readonly(&group).unwrap();
    for (token, slot) in tokens.into_iter().zip(SLOTS) {
        let expected = mount_identity(&token, MountRootKind::ArchiveOverlay).unwrap();
        readonly::check_readonly(&token).unwrap();
        let destination = open_mount_directory(&group, slot, false).unwrap();
        move_mount_to(&token, destination.as_raw_fd(), c"", MOVE_TO_EMPTY).unwrap();
        drop(destination);
        let child = open_mount_directory(&group, slot, true).unwrap();
        assert_eq!(
            mount_identity(&child, MountRootKind::ArchiveOverlay).unwrap(),
            expected
        );
        readonly::check_readonly(&child).unwrap();
    }
    wire::send(
        socket,
        &wire::Frame::new(wire::Kind::Successor, request.nonce, 0),
        &[group.as_fd()],
    )
    .unwrap();
}
