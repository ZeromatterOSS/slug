use std::ffi::CStr;
use std::ffi::c_void;
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::time::Duration;

use super::*;

#[test]
fn trace_syscall_decode_refuses_foreign_abi_truncation_and_ambiguous_stop() {
    let mut entry = [0; ENTRY_BYTES];
    entry[0] = 1;
    entry[4..8].copy_from_slice(&AUDIT_ARCH_X86_64.to_le_bytes());
    let nr = libc::SYS_openat as u64;
    entry[24..32].copy_from_slice(&nr.to_le_bytes());
    entry[32..40].copy_from_slice(&42u64.to_le_bytes());
    assert_eq!(
        decode_syscall(&entry).unwrap(),
        Syscall::Entry(SyscallEntry {
            number: nr as u32,
            args: [42, 0, 0, 0, 0, 0]
        })
    );
    assert!(decode_syscall(&entry[..ENTRY_BYTES - 1]).is_err());
    assert!(decode_syscall(&entry[..23]).is_err());
    entry[24..32].copy_from_slice(&(nr | u64::from(X32_SYSCALL_BIT)).to_le_bytes());
    assert!(decode_syscall(&entry).is_err());
    entry[24..32].copy_from_slice(&nr.to_le_bytes());
    entry[4..8].copy_from_slice(&0x4000_0003u32.to_le_bytes());
    assert!(decode_syscall(&entry).is_err());

    let mut exit = [0; EXIT_BYTES];
    exit[0] = 2;
    exit[4..8].copy_from_slice(&AUDIT_ARCH_X86_64.to_le_bytes());
    exit[24..32].copy_from_slice(&(-i64::from(libc::ENOENT)).to_le_bytes());
    assert_eq!(
        decode_syscall(&exit).unwrap(),
        Syscall::Exit {
            value: -i64::from(libc::ENOENT),
            failed: false
        }
    );
    exit[32] = 1;
    assert_eq!(
        decode_syscall(&exit).unwrap(),
        Syscall::Exit {
            value: -i64::from(libc::ENOENT),
            failed: true
        }
    );
    exit[32] = 2;
    assert!(decode_syscall(&exit).is_err());
    exit[32] = 1;
    exit[0] = 3;
    assert!(decode_syscall(&exit).is_err());
}

#[test]
fn qualified_clone3_seccomp_requires_the_admitted_exact_entry() {
    let mut frame = [0u8; SECCOMP_BYTES];
    frame[0] = 3;
    frame[4..8].copy_from_slice(&AUDIT_ARCH_X86_64.to_le_bytes());
    frame[24..32].copy_from_slice(&(libc::SYS_clone3 as u64).to_le_bytes());
    frame[32..40].copy_from_slice(&0x1234u64.to_le_bytes());
    frame[40..48].copy_from_slice(&88u64.to_le_bytes());
    frame[ENTRY_BYTES..].copy_from_slice(&QUALIFIED_CLONE3_TAG.to_le_bytes());
    let expected = SyscallEntry {
        number: libc::SYS_clone3 as u32,
        args: [0x1234, 88, 0, 0, 0, 0],
    };
    verify_clone3_seccomp(expected, decode_syscall(&frame).unwrap()).unwrap();
    assert!(decode_syscall(&frame[..ENTRY_BYTES]).is_err());
    assert!(verify_clone3_seccomp(expected, Syscall::Entry(expected)).is_err());

    frame[ENTRY_BYTES] ^= 1;
    assert!(verify_clone3_seccomp(expected, decode_syscall(&frame).unwrap()).is_err());
    frame[ENTRY_BYTES] ^= 1;
    frame[32] ^= 1;
    assert!(verify_clone3_seccomp(expected, decode_syscall(&frame).unwrap()).is_err());
    frame[32] ^= 1;
    frame[24..32]
        .copy_from_slice(&(libc::SYS_clone3 as u64 | u64::from(X32_SYSCALL_BIT)).to_le_bytes());
    assert!(decode_syscall(&frame).is_err());
}

const CREATE: i32 = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
const EXEC_IMAGE: &CStr = c"/usr/bin/true";

extern "C" fn create(path: *mut c_void) -> libc::c_int {
    unsafe {
        let fd = libc::syscall(
            libc::SYS_openat,
            libc::AT_FDCWD as libc::c_long,
            path,
            CREATE as libc::c_long,
            0o600 as libc::c_long,
        );
        if fd < 0 {
            return 91;
        }
        let data = b"descendant";
        let result = libc::write(fd as i32, data.as_ptr().cast(), data.len());
        libc::close(fd as i32);
        if result != data.len() as isize {
            return 92;
        }
    }
    0
}

extern "C" fn create_then_exec(path: *mut c_void) -> libc::c_int {
    if create(path) != 0 {
        return 96;
    }
    let program = EXEC_IMAGE;
    let argv = [program.as_ptr(), std::ptr::null()];
    let env = [std::ptr::null()];
    unsafe { libc::execve(program.as_ptr(), argv.as_ptr(), env.as_ptr()) };
    97
}

fn clone_stack_top() -> *mut c_void {
    const STACK_BYTES: usize = 64 * 1024;
    unsafe {
        let stack = libc::mmap(
            std::ptr::null_mut(),
            STACK_BYTES,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_STACK,
            -1,
            0,
        );
        if stack == libc::MAP_FAILED {
            libc::_exit(94);
        }
        stack.cast::<u8>().add(STACK_BYTES).cast()
    }
}

fn fixture_child(path: &'static CStr, birth: Birth) -> ! {
    if stop_for_parent().is_err() {
        unsafe { libc::_exit(93) };
    }
    // Beyond the initial gate the trusted probe uses only libc/raw syscalls.
    let pointer = path.as_ptr().cast_mut().cast();
    let child = unsafe {
        match birth {
            Birth::Fork => {
                let other = libc::syscall(libc::SYS_fork) as libc::pid_t;
                if other == 0 {
                    libc::_exit(create(pointer));
                }
                other
            }
            Birth::Clone | Birth::Vfork => {
                let (entry, flags): (extern "C" fn(*mut c_void) -> i32, i32) = match birth {
                    Birth::Clone => (create, libc::CLONE_VM),
                    Birth::Vfork => (
                        create_then_exec,
                        libc::CLONE_VM | libc::CLONE_VFORK | libc::SIGCHLD,
                    ),
                    Birth::Fork => unreachable!(),
                };
                libc::clone(entry, clone_stack_top(), flags, pointer)
            }
        }
    };
    wait_fixture_child(child);
}

fn wait_fixture_child(child: libc::pid_t) -> ! {
    let mut status = 0;
    unsafe {
        if child < 0 || libc::waitpid(child, &mut status, libc::__WALL) != child || status != 0 {
            libc::_exit(95);
        }
        libc::_exit(0);
    }
}

fn fixture_trace(path: &'static CStr, birth: Birth, permit: bool) {
    let pathname = std::str::from_utf8(path.to_bytes()).unwrap();
    assert!(!fs::exists(pathname).unwrap());
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut group = match TraceGroup::fork(deadline, TraceProc::pin().unwrap(), false).unwrap() {
        ForkedTrace::Child => fixture_child(path, birth),
        ForkedTrace::Parent(group) => group,
    };
    let mut parent_id = None;
    let mut child_id = None;
    let mut saw_access = false;
    let mut saw_exec = false;
    let mut exits = 0;
    loop {
        let event = next_event(&mut group);
        match event {
            TraceEvent::QualifiedClone3 => panic!("unexpected tagged clone3 in un-enrolled trace"),
            TraceEvent::Initial(task) => {
                if parent_id.is_none() {
                    if birth == Birth::Vfork {
                        let inherited = ExecutableIdentity::from_metadata(
                            &fs::metadata("/proc/self/exe").unwrap(),
                        );
                        assert!(group.attest_executable(task, inherited, None).is_err());
                    }
                    parent_id = Some(task);
                } else {
                    assert_eq!(Some(task), child_id);
                }
                assert!(group.resume(task, false).unwrap().is_ready());
            }
            TraceEvent::Spawn {
                parent,
                child,
                kind,
                stopped,
            } => {
                assert_eq!(Some(parent), parent_id);
                assert_eq!(kind, birth);
                assert!(child_id.replace(child).is_none());
                if stopped {
                    assert!(group.resume(child, false).unwrap().is_ready());
                }
                if kind == Birth::Vfork {
                    assert!(group.resume(parent, false).unwrap().is_pending());
                }
                // Let the descendant finish before its parent enters wait4.
                // wait4 with a status pointer is an exclusive kernel writer.
            }
            TraceEvent::SyscallEntry(task) => {
                let guard = take_entry(&mut group, task);
                let SyscallEntry { number, args } = guard.call();
                if number == libc::SYS_openat as u32 && !saw_exec {
                    assert_eq!(Some(task), child_id);
                    assert_eq!(
                        args[..4],
                        [
                            libc::AT_FDCWD as i64 as u64,
                            path.as_ptr() as u64,
                            CREATE as u64,
                            0o600,
                        ]
                    );
                    assert!(!saw_access);
                    assert!(!fs::exists(pathname).unwrap());
                    saw_access = true;
                    if !permit {
                        drop(guard);
                        retire(&mut group, deadline);
                        assert!(!fs::exists(pathname).unwrap());
                        break;
                    }
                }
                guard.allow().unwrap();
            }
            TraceEvent::SyscallExit { task, .. } => {
                assert!(group.resume(task, false).unwrap().is_ready())
            }
            TraceEvent::Signal { task, number } => {
                assert_eq!(number, libc::SIGCHLD);
                assert!(group.resume(task, true).unwrap().is_ready());
            }
            TraceEvent::Exit { task, status, .. } => {
                assert_eq!(status, 0);
                exits += 1;
                if Some(task) == child_id {
                    assert!(group.resume(parent_id.unwrap(), false).unwrap().is_ready());
                }
            }
            TraceEvent::Reaped => {
                assert!(permit);
                assert_eq!(exits, 2);
                assert_eq!(fs::read(pathname).unwrap(), b"descendant");
                break;
            }
            TraceEvent::Exec(task) => {
                assert_eq!(Some(task), child_id);
                assert_eq!(birth, Birth::Vfork);
                assert!(saw_access && !saw_exec);
                let image =
                    fs::canonicalize(std::ffi::OsStr::from_bytes(EXEC_IMAGE.to_bytes())).unwrap();
                let expected = ExecutableIdentity::from_metadata(&fs::metadata(&image).unwrap());
                let image = std::ffi::CString::new(image.as_os_str().as_bytes()).unwrap();
                let other = ExecutableIdentity::from_metadata(&fs::metadata(pathname).unwrap());
                group
                    .attest_executable(task, expected, Some(&image))
                    .unwrap();
                group.attest_executable(task, expected, None).unwrap();
                assert!(group.attest_executable(task, other, Some(&image)).is_err());
                assert!(group.attest_executable(task, expected, Some(path)).is_err());
                saw_exec = true;
                assert!(group.resume(task, false).unwrap().is_ready());
            }
        }
    }
    assert!(saw_access);
    assert_eq!(saw_exec, birth == Birth::Vfork);
}

fn next_event(group: &mut TraceGroup) -> TraceEvent {
    loop {
        match group.poll().unwrap() {
            Poll::Pending => std::thread::sleep(Duration::from_millis(1)),
            Poll::Ready(event) => return event,
        }
    }
}

fn take_entry(group: &mut TraceGroup, task: TaskId) -> entry::ExclusiveEntry<'_> {
    let Poll::Ready(guard) = group.guarded_entry(task).unwrap() else {
        panic!("trace entry should have the sole slot");
    };
    guard
}

fn retire(group: &mut TraceGroup, deadline: Instant) {
    while group.poll_retired().unwrap().is_pending() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn retire_fixture_privileges() {
    assert_eq!(unsafe { libc::getpid() }, 1);
    assert_eq!(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) }, 0);
    super::super::setup::retire_privileges().unwrap();
}

#[test]
#[ignore = "requires a fresh native user/PID namespace and env --block-signal=CHLD before libtest"]
fn native_selected_trace_wakeup_leaves_stop_and_reap_to_waitpid() {
    use super::super::supervisor;

    // Production PID 1 is single-threaded. Libtest also has a main thread,
    // which must inherit the block so it cannot consume this notification.
    let mut inherited = MaybeUninit::<libc::sigset_t>::uninit();
    assert_eq!(
        unsafe { libc::sigprocmask(libc::SIG_SETMASK, std::ptr::null(), inherited.as_mut_ptr()) },
        0
    );
    assert_eq!(
        unsafe { libc::sigismember(inherited.as_ptr(), libc::SIGCHLD) },
        1
    );
    retire_fixture_privileges();
    supervisor::reset_child_status_disposition().unwrap();
    let mask = supervisor::block_child_status().unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut group = match TraceGroup::fork(deadline, TraceProc::pin().unwrap(), false).unwrap() {
        ForkedTrace::Child => {
            if supervisor::reset_child_signals().is_ok() && stop_for_parent().is_ok() {
                unsafe { libc::syscall(libc::SYS_exit, 17) };
            }
            unsafe { libc::_exit(125) }
        }
        ForkedTrace::Parent(group) => group,
    };
    let wakeup = supervisor::child_status_wakeup(&mask).unwrap();
    let mut ready = libc::pollfd {
        fd: wakeup.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut wait = || {
        assert_eq!(unsafe { libc::poll(&mut ready, 1, 1000) }, 1);
        assert_eq!(ready.revents, libc::POLLIN);
        assert!(supervisor::consume_child_status_wakeup(ready.fd));
    };

    wait();
    let TraceEvent::Initial(task) = next_event(&mut group) else {
        panic!("expected the initial trace stop");
    };
    assert!(group.resume(task, false).unwrap().is_ready());
    wait();
    let TraceEvent::SyscallEntry(entry_task) = next_event(&mut group) else {
        panic!("expected the exit syscall entry");
    };
    assert_eq!(entry_task, task);
    let entry = take_entry(&mut group, task);
    assert_eq!(entry.call().number, libc::SYS_exit as u32);
    entry.allow().unwrap();
    wait();
    let TraceEvent::Exit {
        task: exited,
        status,
        ..
    } = next_event(&mut group)
    else {
        panic!("expected the tracee exit");
    };
    assert_eq!(exited, task);
    assert!(libc::WIFEXITED(status));
    assert_eq!(libc::WEXITSTATUS(status), 17);
    assert!(matches!(next_event(&mut group), TraceEvent::Reaped));
}

#[test]
#[ignore = "requires finite supervisor and a fresh native user/PID namespace"]
fn native_selected_trace_stops_fork_clone_and_vfork_before_create() {
    retire_fixture_privileges();
    fixture_trace(c"/tmp/allowed", Birth::Fork, true);
    fixture_trace(c"/tmp/refused", Birth::Clone, false);
    fixture_trace(c"/tmp/exec", Birth::Vfork, true);
}

const INSPECTED: &CStr = c"/tmp/path-inspected";
const RACED: &CStr = c"/tmp/path-raced";
const PATH_OFFSET: usize = 7;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathFixture {
    Race,
    CloneTid,
    RegisterTid,
    Robust(RobustFixture),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RobustFixture {
    Parked,
    ParkedOverlap,
    ParkedExit,
    Empty,
    Disjoint,
    PendingOverlap,
    MetadataOverlap,
    DirectHeadOverlap,
    Cycle,
}

impl PathFixture {
    fn pathname(self) -> &'static CStr {
        match self {
            Self::Race => INSPECTED,
            Self::CloneTid => c"/tmp/clone-tid",
            Self::RegisterTid => c"/tmp/registered-tid",
            Self::Robust(fixture) => match fixture {
                RobustFixture::Parked => c"/tmp/robust-parked",
                RobustFixture::ParkedOverlap => c"/tmp/robust-parked-overlap",
                RobustFixture::ParkedExit => c"/tmp/robust-parked-exit",
                RobustFixture::Empty => c"/tmp/robust-empty",
                RobustFixture::Disjoint => c"/tmp/robust-disjoint",
                RobustFixture::PendingOverlap => c"/tmp/robust-pending",
                RobustFixture::MetadataOverlap => c"/tmp/robust-metadata",
                RobustFixture::DirectHeadOverlap => c"/tmp/robust-head",
                RobustFixture::Cycle => c"/tmp/robust-cycle",
            },
        }
    }
    fn admits_robust_open(self) -> bool {
        matches!(
            self,
            Self::Robust(RobustFixture::Parked | RobustFixture::Empty | RobustFixture::Disjoint)
        )
    }

    fn keeps_robust_peer_stopped(self) -> bool {
        matches!(self, Self::Robust(kind) if !matches!(
            kind, RobustFixture::Parked | RobustFixture::ParkedOverlap | RobustFixture::ParkedExit
        ))
    }
}

extern "C" fn park_peer(mapping: *mut c_void) -> i32 {
    unsafe {
        libc::syscall(
            libc::SYS_futex,
            mapping,
            (libc::FUTEX_WAIT | libc::FUTEX_PRIVATE_FLAG) as libc::c_long,
            0usize,
            0usize,
            0usize,
            0usize,
        );
    }
    88
}

extern "C" fn race_and_wait(mapping: *mut c_void) -> i32 {
    let bytes = RACED.to_bytes_with_nul();
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            mapping.cast::<u8>().add(PATH_OFFSET),
            bytes.len(),
        );
    }
    park_peer(mapping)
}

extern "C" fn register_tid_and_wait(mapping: *mut c_void) -> i32 {
    let address = unsafe { mapping.cast::<u8>().add(PATH_OFFSET) };
    if unsafe { libc::syscall(libc::SYS_set_tid_address, address) } <= 0 {
        return 86;
    }
    park_peer(mapping)
}

const ROBUST_HEAD_WORD: usize = 8;
const ROBUST_NODE_WORD: usize = 16;

extern "C" fn register_robust_and_wait(mapping: *mut c_void) -> i32 {
    let head = unsafe { mapping.cast::<u64>().add(ROBUST_HEAD_WORD) };
    if unsafe { libc::syscall(libc::SYS_set_robust_list, head, 24usize) } != 0 {
        return 87;
    }
    park_peer(mapping)
}

fn initialize_robust_links(mapping: *mut c_void, fixture: RobustFixture) {
    unsafe {
        let head = mapping.cast::<u64>().add(ROBUST_HEAD_WORD);
        let node = mapping.cast::<u64>().add(ROBUST_NODE_WORD);
        let (first, offset, pending) = match fixture {
            RobustFixture::Empty | RobustFixture::DirectHeadOverlap => {
                (head, 8, std::ptr::null_mut())
            }
            RobustFixture::Parked | RobustFixture::ParkedExit | RobustFixture::Disjoint => {
                (node, 8, std::ptr::null_mut())
            }
            RobustFixture::PendingOverlap | RobustFixture::ParkedOverlap => {
                (head, 8 - (ROBUST_NODE_WORD as i64 * 8), node)
            }
            RobustFixture::MetadataOverlap => (node, 0, std::ptr::null_mut()),
            RobustFixture::Cycle => (node, 8, std::ptr::null_mut()),
        };
        head.write(first as u64);
        head.add(1).write(offset as u64);
        head.add(2).write(pending as u64);
        node.write(if fixture == RobustFixture::Cycle {
            node
        } else {
            head
        } as u64);
    }
}

fn path_fixture_child(fixture: PathFixture) -> ! {
    if stop_for_parent().is_err() {
        unsafe { libc::_exit(80) };
    }
    unsafe {
        // Only this fixed fixture child enables dumpability, after the
        // initial trace stop. The supervisor remains nondumpable.
        if libc::prctl(libc::PR_SET_DUMPABLE, 1, 0, 0, 0) != 0 {
            libc::_exit(81);
        }
        let mapping = libc::mmap(
            std::ptr::null_mut(),
            4096,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        if mapping == libc::MAP_FAILED {
            libc::_exit(82);
        }
        let path = mapping.cast::<u8>().add(PATH_OFFSET);
        let initial = fixture.pathname().to_bytes_with_nul();
        std::ptr::copy_nonoverlapping(initial.as_ptr(), path, initial.len());
        let (peer, child_tid): (extern "C" fn(*mut c_void) -> i32, *mut c_void) = match fixture {
            PathFixture::Race => (race_and_wait, mapping),
            PathFixture::CloneTid => (park_peer, path.cast()),
            PathFixture::RegisterTid => (register_tid_and_wait, std::ptr::null_mut()),
            PathFixture::Robust(kind) => {
                initialize_robust_links(mapping, kind);
                let child_tid = if kind == RobustFixture::DirectHeadOverlap {
                    mapping.cast::<u64>().add(ROBUST_HEAD_WORD).cast()
                } else {
                    std::ptr::null_mut()
                };
                (register_robust_and_wait, child_tid)
            }
        };
        let mut flags = libc::CLONE_VM;
        if !child_tid.is_null() {
            flags |= libc::CLONE_CHILD_CLEARTID;
        }
        if libc::clone(
            peer,
            clone_stack_top(),
            flags,
            mapping,
            std::ptr::null_mut::<c_void>(),
            std::ptr::null_mut::<c_void>(),
            child_tid,
        ) < 0
        {
            libc::_exit(83);
        }
        if create(path.cast()) != 0 || (fixture == PathFixture::Race && create(path.cast()) != 0) {
            libc::_exit(84);
        }
        if fixture == PathFixture::Robust(RobustFixture::Parked)
            && libc::syscall(
                libc::SYS_futex,
                mapping,
                (libc::FUTEX_WAKE | libc::FUTEX_PRIVATE_FLAG) as libc::c_long,
                1usize,
                0usize,
                0usize,
                0usize,
            ) != 1
        {
            libc::_exit(89);
        }
        libc::_exit(if fixture.admits_robust_open() { 0 } else { 85 });
    }
}

fn wait_exited_without_consuming(tid: libc::pid_t, deadline: Instant) {
    loop {
        let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
        assert_eq!(
            unsafe {
                libc::waitid(
                    libc::P_PID,
                    tid as libc::id_t,
                    info.as_mut_ptr(),
                    libc::WEXITED | libc::WNOWAIT | libc::WNOHANG | libc::__WALL,
                )
            },
            0,
            "{}",
            io::Error::last_os_error()
        );
        let info = unsafe { info.assume_init() };
        if unsafe { info.si_pid() } == tid {
            assert_eq!(info.si_code, libc::CLD_KILLED);
            return;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn run_path_fixture(fixture: PathFixture) {
    let inspected = fixture.pathname().to_str().unwrap();
    let raced = RACED.to_str().unwrap();
    assert!(!fs::exists(inspected).unwrap() && !fs::exists(raced).unwrap());
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut group = match TraceGroup::fork(deadline, TraceProc::pin().unwrap(), false).unwrap() {
        ForkedTrace::Child => path_fixture_child(fixture),
        ForkedTrace::Parent(group) => group,
    };
    let TraceEvent::Initial(leader) = next_event(&mut group) else {
        panic!("first task must be the leader");
    };
    assert!(group.resume(leader, false).unwrap().is_ready());
    let mut peer = None;
    let mut guarded_open = None;
    let mut peer_held = false;
    let mut registering_robust = false;
    let mut peer_woke = false;
    loop {
        match next_event(&mut group) {
            TraceEvent::Spawn {
                parent,
                child,
                kind: Birth::Clone,
                stopped,
            } => {
                assert_eq!(parent, leader);
                assert!(peer.replace(child).is_none());
                if stopped {
                    let first = if fixture == PathFixture::Race {
                        leader
                    } else {
                        child
                    };
                    assert!(group.resume(first, false).unwrap().is_ready());
                }
            }
            TraceEvent::Initial(task) => {
                assert_eq!(Some(task), peer);
                let first = if fixture == PathFixture::Race {
                    leader
                } else {
                    task
                };
                assert!(group.resume(first, false).unwrap().is_ready());
            }
            TraceEvent::SyscallEntry(task) => {
                let mut guard = take_entry(&mut group, task);
                let call = guard.call();
                if Some(task) == peer {
                    match i64::from(call.number) {
                        libc::SYS_set_tid_address if fixture == PathFixture::RegisterTid => {
                            guard.allow().unwrap();
                            continue;
                        }
                        libc::SYS_set_robust_list if matches!(fixture, PathFixture::Robust(_)) => {
                            registering_robust = true;
                            guard.allow().unwrap();
                            continue;
                        }
                        libc::SYS_futex => guard.park_futex().unwrap(),
                        number => panic!("unexpected writer registration {number}"),
                    }
                    if fixture == PathFixture::Robust(RobustFixture::ParkedExit) {
                        let tid = group.tasks[task.slot].unwrap().tid;
                        group.proc.attest_wait(&group, tid, call).unwrap();
                        assert_eq!(unsafe { libc::kill(tid, libc::SIGKILL) }, 0);
                        wait_exited_without_consuming(tid, deadline);
                        assert!(group.proc.attest_wait(&group, tid, call).is_err());
                        retire(&mut group, deadline);
                        assert!(!fs::exists(inspected).unwrap());
                        break;
                    }
                    peer_held = true;
                    assert!(group.resume(leader, false).unwrap().is_ready());
                    continue;
                }
                assert_eq!(task, leader);
                if call.number != libc::SYS_openat as u32 {
                    guard.allow().unwrap();
                    continue;
                }
                let mut path = [0; 64];
                let observed = guard.read_c_string(1, &mut path);
                if fixture.admits_robust_open() {
                    assert!(peer_held);
                    assert_eq!(observed.unwrap(), fixture.pathname());
                    assert!(!fs::exists(inspected).unwrap());
                    guard.allow().unwrap();
                    continue;
                }
                if fixture != PathFixture::Race {
                    assert!(peer_held);
                    assert_eq!(
                        observed.unwrap_err().kind(),
                        io::ErrorKind::PermissionDenied
                    );
                    assert!(guard.allow().is_err());
                    retire(&mut group, deadline);
                    assert!(!fs::exists(inspected).unwrap());
                    break;
                }
                let observed = observed.unwrap();
                if let Some(address) = guarded_open {
                    assert!(peer_held);
                    assert_eq!(address, call.args[1]);
                    assert_eq!(observed, RACED);
                    drop(guard);
                    retire(&mut group, deadline);
                    assert!(!fs::exists(raced).unwrap());
                    assert_eq!(fs::read(inspected).unwrap(), b"descendant");
                    break;
                }
                assert_eq!(observed, INSPECTED);
                assert!(!fs::exists(inspected).unwrap());
                guard.allow().unwrap();
                guarded_open = Some(call.args[1]);
                // The kernel owns the slot until its actual exit is consumed.
                assert!(group.resume(peer.unwrap(), false).unwrap().is_pending());
                let TraceEvent::SyscallExit {
                    task: exited,
                    failed: false,
                    ..
                } = next_event(&mut group)
                else {
                    panic!("the guarded open must exit before a sibling can run");
                };
                assert_eq!(exited, leader);
                assert!(fs::exists(inspected).unwrap() && !fs::exists(raced).unwrap());
                assert!(group.resume(peer.unwrap(), false).unwrap().is_ready());
            }
            TraceEvent::SyscallExit {
                task,
                value,
                failed,
            } => {
                if Some(task) == peer
                    && peer_held
                    && fixture == PathFixture::Robust(RobustFixture::Parked)
                {
                    assert!(!failed);
                    assert_eq!(
                        value, 0,
                        "the original futex wait must return after the wake"
                    );
                    peer_woke = true;
                    continue;
                }
                if Some(task) == peer && registering_robust && fixture.keeps_robust_peer_stopped() {
                    assert!(!failed);
                    registering_robust = false;
                    peer_held = true;
                    assert!(group.resume(leader, false).unwrap().is_ready());
                    continue;
                }
                assert!(group.resume(task, false).unwrap().is_ready());
            }
            TraceEvent::Exit {
                task, status: 0, ..
            } if fixture.admits_robust_open() && task == leader => {
                if fixture == PathFixture::Robust(RobustFixture::Parked) && !peer_woke {
                    let TraceEvent::SyscallExit {
                        task,
                        value: 0,
                        failed: false,
                    } = next_event(&mut group)
                    else {
                        panic!("one wake must complete the parked wait");
                    };
                    assert_eq!(Some(task), peer);
                }
                retire(&mut group, deadline);
                assert_eq!(fs::read(inspected).unwrap(), b"descendant");
                break;
            }
            event => panic!("unexpected trace event {event:?}"),
        }
    }
}

#[test]
#[ignore = "requires finite supervisor and a fresh native user/PID namespace"]
fn native_selected_trace_guards_shared_path_through_kernel_open() {
    retire_fixture_privileges();
    run_path_fixture(PathFixture::Race);
}

#[test]
#[ignore = "requires finite supervisor and a fresh native user/PID namespace"]
fn native_selected_trace_refuses_shared_kernel_writer_ranges() {
    retire_fixture_privileges();
    for fixture in [PathFixture::CloneTid, PathFixture::RegisterTid] {
        run_path_fixture(fixture);
    }
}

#[test]
#[ignore = "requires finite supervisor and a fresh native user/PID namespace"]
fn native_selected_trace_proves_stopped_robust_futex_targets() {
    retire_fixture_privileges();
    for fixture in [
        RobustFixture::Empty,
        RobustFixture::Disjoint,
        RobustFixture::PendingOverlap,
        RobustFixture::MetadataOverlap,
        RobustFixture::DirectHeadOverlap,
        RobustFixture::Cycle,
    ] {
        run_path_fixture(PathFixture::Robust(fixture));
    }
}

#[test]
#[ignore = "requires finite supervisor and a fresh native user/PID namespace"]
fn native_selected_trace_attests_parked_robust_owners_without_interrupting_wait() {
    retire_fixture_privileges();
    for fixture in [
        RobustFixture::Parked,
        RobustFixture::ParkedOverlap,
        RobustFixture::ParkedExit,
    ] {
        run_path_fixture(PathFixture::Robust(fixture));
    }
}
