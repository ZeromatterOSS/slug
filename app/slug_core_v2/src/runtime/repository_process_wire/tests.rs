use std::os::fd::AsFd;

use super::*;
fn plan() -> RunPlan {
    RunPlan {
        mode: RunMode::FirstExecute,
        display: CString::new("/__slug_repositories__/example").unwrap(),
        workspace: CString::new("/workspace").unwrap(),
        cwd: CString::new("/__slug_repositories__/example/sub").unwrap(),
        argv: vec![
            CString::new("/bin/sh").unwrap(),
            CString::new("literal whitespace;$(no shell)").unwrap(),
            CString::new("").unwrap(),
        ],
        env: vec![
            CString::new("PATH=/bin").unwrap(),
            CString::new("EMPTY=").unwrap(),
        ],
        mirrors: vec![MirrorEntry {
            name: CString::new("usr").unwrap(),
            source: MirrorSource::Bind {
                fd: FIRST_MIRROR_FD,
                device: 1,
                inode: 2,
                mode: libc::S_IFDIR | 0o755,
            },
        }],
        views: vec![ViewEntry {
            display: CString::new("/__slug_repositories__/source").unwrap(),
            instance: 17,
            device: 71,
            inode: 1,
            mount: 72,
        }],
        selected_overlays: Vec::new(),
        selected_interpreters: Vec::new(),
        nonce: [27; 16],
        index: 45,
        timeout_millis: 27000,
    }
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
#[test]
fn plan_roundtrip_preserves_literal_arguments_environment_and_mirror_identity() {
    let mut p = plan();
    p.mirrors.push(MirrorEntry {
        name: c"bin".into(),
        source: MirrorSource::Symlink(c"usr/bin".into()),
    });
    p.mirrors.push(MirrorEntry {
        name: c"var".into(),
        source: MirrorSource::Bind {
            fd: FIRST_MIRROR_FD + 1,
            device: 1,
            inode: 3,
            mode: libc::S_IFDIR | 0o755,
        },
    });
    let encoded = p.encode().unwrap();
    let decoded = RunPlan::decode(&encoded).unwrap();
    assert_eq!(decoded.encode().unwrap(), encoded);
    assert_eq!(
        decoded.argv[1].as_bytes(),
        b"literal whitespace;$(no shell)"
    );
    assert!(decoded.argv[2].as_bytes().is_empty());
    assert_eq!(decoded.env[1].as_bytes(), b"EMPTY=");
    assert_eq!(decoded.mirror_bind_count(), 2);
    assert!(matches!(
        decoded.mirrors[0].source,
        MirrorSource::Bind {
            fd: FIRST_MIRROR_FD,
            inode: 2,
            ..
        }
    ));
    assert!(
        matches!(&decoded.mirrors[1].source, MirrorSource::Symlink(target) if target.as_c_str() == c"usr/bin")
    );
    assert!(
        matches!(decoded.mirrors[2].source, MirrorSource::Bind { fd, inode: 3, .. } if fd == FIRST_MIRROR_FD + 1)
    );
    assert_eq!(decoded.index, 45);
    assert_eq!(decoded.views[0].instance, 17);
    assert_eq!(decoded.views[0].mount, 72);
}
#[test]
fn metadata_plan_encoding_uses_the_smaller_bound_and_matches_full_format() {
    for mode in [
        RunMode::InitializeArchive,
        RunMode::InitializeSelectedRuntime,
        RunMode::SealArchiveOverlay,
    ] {
        let mut p = plan();
        p.mode = mode;
        if let Some(display) = mode.selected_root() {
            p.display = CString::new(display).unwrap();
        } else {
            p.display = CString::new(format!("{RESERVED_PREFIX}/v1/{}", "a".repeat(64))).unwrap();
        }
        p.workspace = CString::new(format!("/{}", "w".repeat(52))).unwrap();
        p.cwd = p.display.clone();
        p.argv.clear();
        p.env.clear();
        p.views.clear();
        p.index = 0;
        p.mirrors.push(MirrorEntry {
            name: c"bin".into(),
            source: MirrorSource::Symlink(c"usr/bin".into()),
        });
        let bytes = p.encode().unwrap();
        let paths = p.display.as_bytes().len() * 2 + p.workspace.as_bytes().len();
        let bind = 4 + 3 + MIRROR_BIND_BYTES;
        let link = 4 + 3 + 1 + 4 + 7;
        assert_eq!(
            bytes.capacity(),
            PLAN_FIXED_BYTES + 12 + paths + bind + link
        );
        assert_eq!(bytes.capacity(), bytes.len());
        assert!(bytes.capacity() < METADATA_PLAN_WIRE_BYTES);
        let paths = [p.display.as_bytes(), p.workspace.as_bytes(), p.cwd.as_bytes()];
        assert_eq!(
            actual_closed_plan_allowance(paths, &p.mirrors, &[]),
            Some((4 * bytes.len() + 8 * p.mirrors.len() * 512).next_multiple_of(4096))
        );
        assert_eq!(RunPlan::decode(&bytes).unwrap().encode().unwrap(), bytes);
        let file = p.sealed_file().unwrap();
        assert_eq!(
            RunPlan::read_sealed(&file).unwrap().encode().unwrap(),
            bytes
        );

        // Valid closed header and paths followed by a forbidden payload row.
        let argv = PLAN_FIXED_BYTES - 16
            + [&p.display, &p.workspace, &p.cwd]
                .iter()
                .map(|path| 4 + path.as_bytes().len())
                .sum::<usize>();
        let mut forged = bytes.clone();
        drop(forged.splice(argv..argv + 4, [1, 0, 0, 0, 1, 0, 0, 0, b'x']));
        assert!(RunPlan::decode(&forged).is_err());

        // An unexpected view count is also refused in a closed mode.
        let mut forged = bytes.clone();
        forged[bytes.len() - 4] = 1;
        forged.extend_from_slice(&[0; 36]);
        assert!(RunPlan::decode(&forged).is_err());

        p.argv = vec![c"payload".into()];
        assert!(p.encode().is_err());
        p.argv.clear();
        p.views = plan().views;
        assert!(p.encode().is_err());
    }
}

#[test]
fn archive_pack_closed_plan_fits_maximum_views_and_mirror_text() {
    let mut p = plan();
    p.mode = RunMode::PackArchiveReadGroup;
    p.display = CString::new(ARCHIVE_READ_GROUP_ROOT).unwrap();
    p.cwd = p.display.clone();
    p.argv.clear();
    p.env.clear();
    p.index = 0;
    p.workspace = CString::new(format!("/{}", "w".repeat(255)).repeat(16)).unwrap();
    assert_eq!(p.workspace.as_bytes().len(), MAX_PLAN_PATH_BYTES);
    p.mirrors = (0..MAX_MIRRORS)
        .map(|index| {
            let name = format!("m{index:03}");
            let target = "x".repeat(MAX_MIRROR_TEXT / MAX_MIRRORS - name.len());
            MirrorEntry {
                name: CString::new(name).unwrap(),
                source: MirrorSource::Symlink(CString::new(target).unwrap()),
            }
        })
        .collect();
    p.views = (0..MAX_ARCHIVE_READ_GROUP_MEMBERS)
        .map(|index| {
            let mut display = format!("{RESERVED_PREFIX}/{index:02}{}", "a".repeat(253));
            // 30 * 16 + 2 * 15, plus the group root, fills the existing
            // scaffold component allowance as well as the view count.
            let components = if index < MAX_ARCHIVE_READ_GROUP_MEMBERS - 2 {
                16
            } else {
                15
            };
            for _ in 1..components {
                display.push('/');
                display.extend(std::iter::repeat_n(
                    'a',
                    (MAX_PLAN_PATH_BYTES - display.len()).min(255),
                ));
            }
            let id = index as u64 + 1;
            ViewEntry {
                display: CString::new(display).unwrap(),
                instance: id,
                device: 1,
                inode: id,
                mount: id,
            }
        })
        .collect();
    let bytes = p.encode().unwrap();
    let paths = [p.display.as_bytes(), p.workspace.as_bytes(), p.cwd.as_bytes()];
    assert_eq!(closed_plan_wire_len(paths, &p.mirrors, &p.views), Some(bytes.len()));
    assert_eq!(bytes.capacity(), bytes.len());
    assert!(bytes.len() <= ARCHIVE_PACK_PLAN_WIRE_BYTES);
    assert!(actual_closed_plan_allowance(paths, &p.mirrors, &p.views).unwrap()
        <= ARCHIVE_PACK_PLAN_RETAINED_BYTES);
    assert!(bytes.len() > METADATA_PLAN_WIRE_BYTES);
    let decoded = RunPlan::read_sealed(&p.sealed_file().unwrap()).unwrap();
    assert_eq!(decoded.encode().unwrap(), bytes);
    assert_eq!(p.hello_ack_words(true, false).unwrap(), [1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        decoded.hello_ack_words(true, false).unwrap(),
        p.hello_ack_words(true, false).unwrap(),
    );
    let mut too_large = bytes;
    too_large.resize(ARCHIVE_PACK_PLAN_WIRE_BYTES + 1, 0);
    assert_eq!(
        RunPlan::decode(&too_large).err().unwrap().kind(),
        io::ErrorKind::InvalidData
    );
    p.argv.push(c"payload".into());
    assert!(p.encode().is_err());
}

#[test]
fn compact_source_modes_require_exact_source_slot_and_closed_plan() {
    for mode in [
        RunMode::InitializeCompactSourceArchive,
        RunMode::FinalizeCompactSourceArchive,
    ] {
        let mut p = plan();
        p.mode = mode;
        p.argv.clear();
        p.env.clear();
        p.mirrors.clear();
        p.views.clear();
        p.index = 0;
        p.cwd = p.display.clone();
        assert!(
            p.encode().is_err(),
            "a General slot cannot choose compact Source"
        );
        p.display = CString::new(format!("/__slug_repositories__/s1/{}", "a".repeat(64))).unwrap();
        p.cwd = p.display.clone();
        let encoded = p.encode().unwrap();
        assert_eq!(RunPlan::decode(&encoded).unwrap().mode, mode);
        assert!(!mode.has_payload());
        assert_eq!(mode.expects_quota(), mode.is_finalize());
        p.argv.push(CString::new("payload").unwrap());
        assert!(p.encode().is_err());
    }
}

#[test]
fn plan_refuses_truncation_trailing_bytes_version_and_forged_counts() {
    let encoded = plan().encode().unwrap();
    for length in 0..encoded.len() {
        assert!(RunPlan::decode(&encoded[..length]).is_err(), "{length}");
    }
    let mut extra = encoded.clone();
    extra.push(0);
    assert!(RunPlan::decode(&extra).is_err());
    let mut version = encoded.clone();
    version[8] = 1;
    assert!(RunPlan::decode(&version).is_err());
    let mut count = encoded;
    let mut offset = 42;
    for _ in 0..3 {
        let len = u32::from_le_bytes(count[offset..offset + 4].try_into().unwrap()) as usize;
        offset += 4 + len;
    }
    count[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(RunPlan::decode(&count).is_err());
}
#[test]
fn plan_path_scope_environment_roles_and_native_caps_fail_closed() {
    let mut p = plan();
    p.display = CString::new("/__slug_repositories__/../escape").unwrap();
    assert!(p.validate().is_err());
    p = plan();
    p.cwd = CString::new("/__slug_repositories__/example-other").unwrap();
    assert!(p.validate().is_err());
    p = plan();
    p.display = CString::new("/__slug_repositories__").unwrap();
    assert!(p.validate().is_err());
    p = plan();
    p.timeout_millis = 27001;
    assert!(p.validate().is_err());
    p = plan();
    p.env.push(CString::new("PATH=other").unwrap());
    assert!(p.validate().is_err());
    p = plan();
    p.mode = RunMode::InitializeArchive;
    assert!(p.validate().is_err());
    p.argv.clear();
    p.env.clear();
    p.views.clear();
    p.cwd = p.display.clone();
    p.index = 0;
    assert!(p.validate().is_ok());
    p = plan();
    p.argv = vec![CString::new(vec![b'x'; MAX_PLAN]).unwrap()];
    assert!(p.encode().is_err());
    p = plan();
    p.mirrors[0].name = CString::new("proc").unwrap();
    assert!(p.validate().is_err());
    p = plan();
    let MirrorSource::Bind { fd, .. } = &mut p.mirrors[0].source else {
        panic!("bind fixture required");
    };
    *fd += 1;
    assert!(p.validate().is_err());
    p = plan();
    for target in [
        CString::default(),
        CString::new(vec![b'a'; MAX_MIRROR_LINK_BYTES + 1]).unwrap(),
    ] {
        p.mirrors[0].source = MirrorSource::Symlink(target);
        assert!(p.validate().is_err());
    }
}

#[test]
fn archive_overlay_setup_refuses_payload_and_read_views() {
    for mode in [
        RunMode::ComposeArchiveOverlay,
        RunMode::SealArchiveOverlay,
        RunMode::PrepareArchiveOverlayProcess,
    ] {
        let mut p = plan();
        p.mode = mode;
        p.cwd = p.display.clone();
        p.index = 0;
        let views = std::mem::take(&mut p.views);
        assert!(p.validate().is_err());
        p.argv.clear();
        assert!(p.validate().is_err());
        p.env.clear();
        let encoded = p.encode().unwrap();
        assert_eq!(RunPlan::decode(&encoded).unwrap().mode, mode);
        p.views = views;
        assert!(p.validate().is_err());
    }
}

#[test]
fn selected_scratch_initialization_has_one_mountpoint_and_no_payload() {
    let mut p = plan();
    p.mode = RunMode::InitializeSelectedScratch;
    p.display = CString::new(SELECTED_SCRATCH_ROOT).unwrap();
    p.cwd = p.display.clone();
    p.index = 0;
    p.argv.clear();
    p.env.clear();
    p.views.clear();
    let encoded = p.encode().unwrap();
    assert_eq!(RunPlan::decode(&encoded).unwrap().mode, p.mode);

    p.argv.push(CString::new("/bin/sh").unwrap());
    assert!(p.validate().is_err());
    p.argv.clear();
    p.mirrors[0].name = CString::new(&SELECTED_SCRATCH_ROOT[1..]).unwrap();
    assert!(p.validate().is_err());
    p.mirrors.clear();
    p.cwd = CString::new("/__slug_module/nested").unwrap();
    assert!(p.validate().is_err());
    p.cwd = p.display.clone();
    p.mode = RunMode::InitializeArchive;
    assert!(p.validate().is_err());
}

#[test]
fn selected_runtime_setup_cannot_request_a_payload_or_mirror_its_root() {
    for mode in [
        RunMode::InitializeSelectedRuntime,
        RunMode::FinalizeSelectedRuntime,
        RunMode::FinalizeProjectedArchiveLower,
        RunMode::AttachSelectedWorkspace,
    ] {
        let mut p = plan();
        p.mode = mode;
        p.display = CString::new(SELECTED_RUNTIME_ROOT).unwrap();
        p.cwd = p.display.clone();
        p.index = 0;
        p.argv.clear();
        p.env.clear();
        p.views.clear();
        if mode == RunMode::AttachSelectedWorkspace {
            assert!(p.encode().is_ok());
            p.views.push(ViewEntry {
                display: CString::new("/__slug_repositories__/v1/tool").unwrap(),
                instance: 5,
                device: 7,
                inode: 1,
                mount: 9,
            });
            let encoded = p.encode().unwrap();
            assert_eq!(
                RunPlan::decode(&encoded).unwrap().encode().unwrap(),
                encoded
            );
            p.mode = RunMode::FinalizeSelectedRuntime;
            assert!(p.encode().is_err());
            p.mode = RunMode::AttachSelectedWorkspace;
            p.views.clear();
            let leaf = CString::new(format!("{SELECTED_SCRATCH_ROOT}/bin/generator")).unwrap();
            p.selected_overlays.push(leaf.clone());
            p.selected_overlays.push(leaf);
            assert!(p.encode().is_err());
            p.selected_overlays[1] =
                CString::new(format!("{SELECTED_SCRATCH_ROOT}/bin/generator/nested")).unwrap();
            assert!(p.encode().is_err());
            p.selected_overlays[1] = CString::new("/etc/shadow").unwrap();
            assert!(p.encode().is_err());
            p.selected_overlays.pop();
            let interpreter = CString::new("/lib/ld.so").unwrap();
            p.selected_interpreters.push(interpreter.clone());
            p.selected_interpreters.push(interpreter);
            assert!(p.encode().is_err());
            p.selected_interpreters[1] = CString::new("/__slug_module/ld.so").unwrap();
            assert!(p.encode().is_err());
            p.selected_interpreters.pop();
        }
        let decoded = RunPlan::decode(&p.encode().unwrap()).unwrap();
        assert_eq!(decoded.mode, mode);
        assert_eq!(decoded.selected_overlays, p.selected_overlays);
        assert_eq!(decoded.selected_interpreters, p.selected_interpreters);

        if mode == RunMode::AttachSelectedWorkspace {
            p.mode = RunMode::ExecuteSelectedWorkspace;
            p.cwd = CString::new(SELECTED_SCRATCH_ROOT).unwrap();
            p.argv.push(p.selected_overlays[0].clone());
            assert!(
                RunPlan::decode(&p.encode().unwrap())
                    .unwrap()
                    .mode
                    .has_payload()
            );
            p.argv[0] = CString::new("/__slug_module/bin/unowned").unwrap();
            assert!(p.encode().is_err());
            p.selected_overlays.clear();
            p.argv[0] = CString::new("/tools/cargo").unwrap();
            assert!(p.encode().is_ok());
            p.argv[0] = CString::new("tools/cargo").unwrap();
            assert!(p.encode().is_err());
            p.mode = mode;
            p.cwd = p.display.clone();
            p.argv.clear();
        }
        p.argv.push(CString::new("/bin/sh").unwrap());
        assert!(p.encode().is_err());
        p.argv.clear();
        p.mirrors[0].name = CString::new(&SELECTED_RUNTIME_ROOT[1..]).unwrap();
        assert!(p.encode().is_err());
        p.mirrors.clear();
        p.mode = RunMode::InitializeSelectedScratch;
        assert!(p.encode().is_err());
    }
}

#[test]
fn readonly_batch_refuses_aliases_overlap_and_scaffold_overflow_before_encoding() {
    let mut p = plan();
    p.views[0].display = p.display.clone();
    assert!(p.validate().is_err());
    p = plan();
    p.views.push(ViewEntry {
        display: CString::new("/__slug_repositories__/other").unwrap(),
        instance: p.views[0].instance,
        device: 81,
        inode: 1,
        mount: 82,
    });
    assert!(p.validate().is_err());
    p.views[1].instance += 1;
    assert!(p.validate().is_ok());
    p.views[1].display = CString::new("/__slug_repositories__/source/sub").unwrap();
    assert!(p.validate().is_err());
    p.views.clear();
    for i in 0..MAX_VIEWS {
        p.views.push(ViewEntry {
            display: CString::new(format!("/__slug_repositories__/{i}/a/b/c")).unwrap(),
            instance: i as u64 + 1,
            device: i as u64 + 1,
            inode: 1,
            mount: i as u64 + 1,
        });
    }
    assert!(p.validate().is_err());
    p.views.pop();
    assert!(p.validate().is_ok());
    for mode in [RunMode::FinalizeArchive, RunMode::FinalizeProcess] {
        p = plan();
        p.mode = mode;
        assert!(p.validate().is_err());
        p.argv.clear();
        p.env.clear();
        p.views.clear();
        p.index = 0;
        p.cwd = p.display.clone();
        assert!(p.validate().is_ok());
        assert_eq!(RunPlan::decode(&p.encode().unwrap()).unwrap().mode, mode);
    }
}
#[test]
fn only_complete_immutable_memfd_plans_are_admitted() {
    let p = plan();
    let file = p.sealed_file().unwrap();
    assert_eq!(
        RunPlan::read_sealed(&file).unwrap().encode().unwrap(),
        p.encode().unwrap()
    );
    assert_eq!(unsafe { libc::ftruncate(file.as_raw_fd(), 0) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EPERM));
    let mut ordinary = tempfile::tempfile().unwrap();
    ordinary.write_all(&p.encode().unwrap()).unwrap();
    assert!(RunPlan::read_sealed(&ordinary).is_err());
    let fd = unsafe {
        libc::memfd_create(
            c"unsealed".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    assert!(fd >= 0);
    let mut unsealed = unsafe { File::from_raw_fd(fd) };
    unsealed.write_all(&p.encode().unwrap()).unwrap();
    assert!(RunPlan::read_sealed(&unsealed).is_err());
}
#[test]
fn private_seqpacket_transfers_exact_correlation_and_cloexec_owned_rights() {
    let (a, b) = sockets();
    check_socket(a.as_fd()).unwrap();
    let mut f = Frame::new(Kind::Successor, [4; 16], 9);
    f.words = [1, 2, 3, 4, 5, 6, 7, 8];
    let file = File::open("/dev/null").unwrap();
    send(a.as_fd(), &f, &[file.as_fd(), file.as_fd(), file.as_fd()]).unwrap();
    let (g, rights) = receive(b.as_fd()).unwrap();
    assert_eq!(g, f);
    assert_eq!(rights.len(), 3);
    for right in rights {
        assert_ne!(
            unsafe { libc::fcntl(right.as_raw_fd(), libc::F_GETFD) } & libc::FD_CLOEXEC,
            0
        );
    }
    assert_eq!(
        receive(b.as_fd()).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}
fn fd_count() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}
#[test]
fn excessive_or_malformed_scm_packets_close_every_received_descriptor() {
    let (a, b) = sockets();
    let file = File::open("/dev/null").unwrap();
    let before = fd_count();
    let mut control = Control([0; 128]);
    let bytes = Frame::new(Kind::Incoming, [0; 16], 1).bytes();
    let mut iov = libc::iovec {
        iov_base: bytes.as_ptr().cast_mut().cast(),
        iov_len: bytes.len(),
    };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.0.as_mut_ptr().cast();
    msg.msg_controllen = unsafe { libc::CMSG_SPACE(16) } as usize;
    unsafe {
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(16) as usize;
        for i in 0..4 {
            libc::CMSG_DATA(c)
                .cast::<i32>()
                .add(i)
                .write_unaligned(file.as_raw_fd());
        }
        assert_eq!(
            libc::sendmsg(a.as_raw_fd(), &msg, libc::MSG_NOSIGNAL),
            bytes.len() as isize
        );
    }
    assert!(receive(b.as_fd()).is_err());
    assert_eq!(fd_count(), before);
    let mut malformed = bytes;
    malformed[8] = 99;
    iov.iov_base = malformed.as_mut_ptr().cast();
    msg.msg_controllen = unsafe { libc::CMSG_SPACE(4) } as usize;
    unsafe {
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_len = libc::CMSG_LEN(4) as usize;
        assert_eq!(
            libc::sendmsg(a.as_raw_fd(), &msg, libc::MSG_NOSIGNAL),
            malformed.len() as isize
        );
    }
    assert!(receive(b.as_fd()).is_err());
    assert_eq!(fd_count(), before);
}
