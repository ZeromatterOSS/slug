use std::ffi::CStr;
use std::ffi::c_void;
use std::fs;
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
        Syscall::Entry {
            number: nr as u32,
            args: [42, 0, 0, 0, 0, 0]
        }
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

const CREATE: i32 = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;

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
    let program = c"/usr/bin/true";
    let argv = [program.as_ptr(), std::ptr::null()];
    let env = [std::ptr::null()];
    unsafe { libc::execve(program.as_ptr(), argv.as_ptr(), env.as_ptr()) };
    97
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
                // A dedicated mapping remains live until both sharers exit.
                const STACK_BYTES: usize = 64 * 1024;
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
                let top = stack.cast::<u8>().add(STACK_BYTES).cast();
                let (entry, flags): (extern "C" fn(*mut c_void) -> i32, i32) = match birth {
                    Birth::Clone => (create, libc::CLONE_VM),
                    Birth::Vfork => (
                        create_then_exec,
                        libc::CLONE_VM | libc::CLONE_VFORK | libc::SIGCHLD,
                    ),
                    Birth::Fork => unreachable!(),
                };
                libc::clone(entry, top, flags, pointer)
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
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "{}", io::Error::last_os_error());
    if pid == 0 {
        fixture_child(path, birth);
    }
    let mut group = TraceGroup::new(pid, deadline).unwrap();
    let mut parent_id = None;
    let mut child_id = None;
    let mut saw_access = false;
    let mut saw_exec = false;
    let mut exits = 0;
    loop {
        let event = match group.poll().unwrap() {
            Poll::Pending => {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            Poll::Ready(event) => event,
        };
        match event {
            TraceEvent::Initial(task) => {
                if parent_id.is_none() {
                    parent_id = Some(task);
                } else {
                    assert_eq!(Some(task), child_id);
                }
                group.resume(task, false).unwrap();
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
                    group.resume(child, false).unwrap();
                }
                group.resume(parent, false).unwrap();
            }
            TraceEvent::Syscall { task, call } => {
                if let Syscall::Entry { number, args } = call {
                    if number == libc::SYS_openat as u32 && !saw_exec {
                        assert_eq!(Some(task), child_id);
                        assert_eq!(
                            args[..4],
                            [
                                libc::AT_FDCWD as i64 as u64,
                                path.as_ptr() as u64,
                                CREATE as u64,
                                0o600
                            ]
                        );
                        assert!(!saw_access);
                        assert!(!fs::exists(pathname).unwrap());
                        saw_access = true;
                        if !permit {
                            while group.poll_retired().unwrap().is_pending() {
                                assert!(Instant::now() < deadline);
                                std::thread::sleep(Duration::from_millis(1));
                            }
                            assert!(!fs::exists(pathname).unwrap());
                            break;
                        }
                    }
                }
                group.resume(task, false).unwrap();
            }
            TraceEvent::Signal { task, number } => {
                assert_eq!(number, libc::SIGCHLD);
                group.resume(task, true).unwrap();
            }
            TraceEvent::Exit { status, .. } => {
                assert_eq!(status, 0);
                exits += 1;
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
                saw_exec = true;
                group.resume(task, false).unwrap();
            }
        }
    }
    assert!(saw_access);
    assert_eq!(saw_exec, birth == Birth::Vfork);
}

#[test]
#[ignore = "requires finite supervisor and a fresh native user/PID namespace"]
fn native_selected_trace_stops_fork_clone_and_vfork_before_create() {
    assert_eq!(unsafe { libc::getpid() }, 1);
    assert_eq!(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) }, 0);
    super::super::setup::retire_privileges().unwrap();
    fixture_trace(c"/tmp/allowed", Birth::Fork, true);
    fixture_trace(c"/tmp/refused", Birth::Clone, false);
    fixture_trace(c"/tmp/exec", Birth::Vfork, true);
}
