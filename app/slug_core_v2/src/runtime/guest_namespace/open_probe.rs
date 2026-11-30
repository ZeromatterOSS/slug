use std::os::fd::AsFd;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use nix::sys::socket::AddressFamily;
use nix::sys::socket::SockFlag;
use nix::sys::socket::SockType;
use nix::sys::socket::socketpair;
use sha2::Digest;
use sha2::Sha256;

use crate::runtime::repository_physical_root::OpenChannel;
use crate::runtime::repository_physical_root::RepositoryRootResources;
use crate::runtime::repository_physical_root::SelectedWorkspace;

const TRACE_TEST: &str = concat!(
    "runtime::repository_physical_root::mount_lease::helper::trace::open_tests::",
    "native_selected_trace_brokers_the_paired_workspace"
);

pub(super) fn run(
    workspace: &SelectedWorkspace,
    resources: &Arc<RepositoryRootResources>,
    alias: &Path,
    absent: &Path,
    not_directory: &Path,
    expected: &[u8],
) {
    let _transfer = resources.reserve(8192, 4, 0).unwrap();
    let (server, client) = socketpair(
        AddressFamily::Unix,
        SockType::SeqPacket,
        None,
        SockFlag::SOCK_CLOEXEC,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut child = Command::new("/usr/bin/bwrap")
        .args([
            "--unshare-user",
            "--unshare-pid",
            "--as-pid-1",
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
            "--cap-add",
            "CAP_SETPCAP",
            "--size",
            "1048576",
            "--tmpfs",
            "/",
            "--proc",
            "/proc",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--setenv",
            "SLUG_TEST_BROKER_ALIAS",
        ])
        .arg(alias)
        .args(["--setenv", "SLUG_TEST_BROKER_ABSENT"])
        .arg(absent)
        .args(["--setenv", "SLUG_TEST_BROKER_NOT_DIRECTORY"])
        .arg(not_directory)
        .args(["--setenv", "SLUG_TEST_BROKER_SHA256"])
        .arg(hex::encode(Sha256::digest(expected)))
        .arg("--ro-bind")
        .arg(std::env::current_exe().unwrap())
        .args([
            "/qualification",
            "--",
            "/qualification",
            "--ignored",
            "--exact",
            TRACE_TEST,
        ])
        .stdin(Stdio::from(client))
        .spawn()
        .unwrap();
    let mut broker = OpenChannel::new(server.as_fd(), [65; 16], 0, deadline).unwrap();
    let result = (0..3)
        .try_for_each(|_| workspace.serve_runtime_read(&mut broker, &|| Instant::now() < deadline));
    drop(server);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if result.is_err() || Instant::now() >= deadline {
            let _ = child.kill();
            break child.wait().unwrap();
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    result.unwrap();
    assert!(status.success(), "native broker trace failed with {status}");
}
