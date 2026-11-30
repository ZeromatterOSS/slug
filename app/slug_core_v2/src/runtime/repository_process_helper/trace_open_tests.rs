use std::ffi::CStr;
use std::fs::File;
use std::os::fd::AsFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::time::Duration;

use super::super::super::selected_runtime_volume::MissingOpen;
use super::super::super::selected_runtime_volume::OpenResult;
use super::*;
use crate::runtime::repository_process_wire as wire;

const CONTENT: &[u8] = b"certified descriptor";
const OPEN: &CStr = c"/tmp/requested";
const MISSING: &CStr = c"/tmp/absent";
const NOT_DIRECTORY: &CStr = c"/tmp/not-directory";
const DENIED: &CStr = c"/tmp/denied";
const NONCE: [u8; 16] = [65; 16];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fixture {
    Deliver,
    Deny,
    Write,
    Bypass,
}

fn sockets() -> (OwnedFd, OwnedFd) {
    let mut fds = [0; 2];
    assert_eq!(
        unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
                0,
                fds.as_mut_ptr(),
            )
        },
        0
    );
    unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
}

fn listener_frame() -> wire::Frame {
    wire::Frame::new(wire::Kind::Ready, NONCE, 0)
}

fn child_open(path: &CStr, flags: i32) -> i32 {
    unsafe {
        libc::syscall(
            libc::SYS_openat,
            libc::AT_FDCWD as libc::c_long,
            path.as_ptr(),
            flags as libc::c_long,
            0usize,
            0usize,
            0usize,
        ) as i32
    }
}

fn trusted_child(socket: OwnedFd, fixture: Fixture) -> ! {
    let report = || -> io::Result<()> {
        let listener = OpenListener::install()?;
        wire::send(socket.as_fd(), &listener_frame(), &[listener.as_fd()])?;
        Ok(())
    };
    let installed = report();
    drop(socket);
    if installed.is_err()
        || stop_for_parent().is_err()
        || unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 1, 0, 0, 0) } != 0
    {
        unsafe { libc::_exit(70) };
    }
    if fixture != Fixture::Deliver {
        let flags = if fixture == Fixture::Write {
            libc::O_CREAT | libc::O_WRONLY | libc::O_CLOEXEC
        } else {
            libc::O_RDONLY | libc::O_CLOEXEC
        };
        child_open(DENIED, flags);
        unsafe { libc::_exit(71) };
    }
    let fd = child_open(OPEN, libc::O_RDONLY | libc::O_CLOEXEC);
    let mut bytes = [0u8; CONTENT.len()];
    unsafe {
        if fd < 0
            || libc::fcntl(fd, libc::F_GETFD) != libc::FD_CLOEXEC
            || libc::read(fd, bytes.as_mut_ptr().cast(), bytes.len()) != bytes.len() as isize
            || bytes != CONTENT
            || libc::close(fd) != 0
        {
            libc::_exit(72);
        }
    }
    for (path, errno) in [(MISSING, libc::ENOENT), (NOT_DIRECTORY, libc::ENOTDIR)] {
        if child_open(path, libc::O_RDONLY) != -1
            || io::Error::last_os_error().raw_os_error() != Some(errno)
        {
            unsafe { libc::_exit(73) };
        }
    }
    unsafe { libc::_exit(0) }
}

fn receive_listener(socket: OwnedFd, deadline: Instant) -> OpenListener {
    loop {
        match wire::receive(socket.as_fd()) {
            Ok((frame, files)) => {
                assert_eq!(frame, listener_frame());
                let [file] = files.try_into().expect("one listener");
                return OpenListener::received(file).unwrap();
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => panic!("listener handoff failed {error}"),
        }
    }
}

fn run(fixture: Fixture) {
    let deadline = Instant::now() + Duration::from_secs(3);
    let (parent, child) = sockets();
    let mut group = match TraceGroup::fork(deadline, TraceProc::pin().unwrap()).unwrap() {
        ForkedTrace::Child => {
            drop(parent);
            trusted_child(child, fixture);
        }
        ForkedTrace::Parent(group) => group,
    };
    drop(child);
    group
        .bind_open_listener(receive_listener(parent, deadline))
        .unwrap();
    let mut replies = 0usize;
    let mut exited = false;
    loop {
        match group.poll().unwrap() {
            Poll::Pending => std::thread::sleep(Duration::from_millis(1)),
            Poll::Ready(TraceEvent::Initial(task) | TraceEvent::SyscallExit { task, .. }) => {
                assert!(group.resume(task, false).unwrap().is_ready());
            }
            Poll::Ready(TraceEvent::SyscallEntry(task)) => {
                let Poll::Ready(entry) = group.guarded_entry(task).unwrap() else {
                    panic!("exclusive entry");
                };
                if entry.call().number != libc::SYS_openat as u32 {
                    entry.allow().unwrap();
                    continue;
                }
                if fixture == Fixture::Bypass {
                    assert!(entry.allow().is_err());
                    break;
                }
                let answer = entry.broker_read_open(|path| {
                    if fixture == Fixture::Write {
                        panic!("writable entry must fail before resolution");
                    }
                    let result = match path {
                        path if path == OPEN => OpenResult::File(File::open("/tmp/certified")?),
                        path if path == MISSING => OpenResult::Missing(MissingOpen::Entry),
                        path if path == NOT_DIRECTORY => {
                            OpenResult::Missing(MissingOpen::Directory)
                        }
                        path if path == DENIED => {
                            return Err(io::ErrorKind::PermissionDenied.into());
                        }
                        _ => return Err(invalid()),
                    };
                    replies += 1;
                    Ok(result)
                });
                if fixture == Fixture::Deliver {
                    answer.unwrap();
                } else {
                    assert!(answer.is_err());
                    break;
                }
            }
            Poll::Ready(TraceEvent::Exit { status, .. }) => {
                assert_eq!(status, 0);
                exited = true;
            }
            Poll::Ready(TraceEvent::Reaped) => {
                assert!(fixture == Fixture::Deliver);
                assert!(exited);
                assert_eq!(replies, 3);
                return;
            }
            event => panic!("unexpected broker trace event {event:?}"),
        }
    }
    assert_eq!(replies, 0);
    while group.poll_retired().unwrap().is_pending() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!std::fs::exists(DENIED.to_str().unwrap()).unwrap());
}

#[test]
#[ignore = "requires finite supervisor and a fresh native user/PID namespace"]
fn native_selected_trace_brokers_open_without_replaying_tracee_path() {
    assert_eq!(unsafe { libc::getpid() }, 1);
    assert_eq!(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) }, 0);
    super::super::setup::retire_privileges().unwrap();
    std::fs::write("/tmp/certified", CONTENT).unwrap();
    for path in [OPEN, MISSING, NOT_DIRECTORY] {
        std::fs::write(path.to_str().unwrap(), b"tracee pathname").unwrap();
    }
    for fixture in [
        Fixture::Deliver,
        Fixture::Deny,
        Fixture::Write,
        Fixture::Bypass,
    ] {
        run(fixture);
    }
}
