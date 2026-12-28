use std::cell::RefCell;
use std::fs::File;
use std::fs::{self};
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
use std::path::Path;

use super::tests::append_entry;
use super::tests::archive_with_format;
use super::*;
use crate::runtime::repository_root_io::RootIo;
use crate::runtime::repository_root_io::RootIoLimits;

fn limits() -> RootIoLimits {
    RootIoLimits {
        max_path_bytes: 4096,
        max_name_bytes: 255,
        max_depth: 256,
        max_entries: 131_072,
        max_directory_name_bytes: 4 * 1024 * 1024,
        max_file_bytes: 1024 * 1024 * 1024,
        max_link_bytes: 4096,
    }
}

#[test]
#[ignore = "requires an unprivileged Linux user and mount namespace with overlayfs"]
fn native_layered_archive_and_file_writes_avoid_lower_copy_up() {
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::Instant;

    use nix::mount::MsFlags;
    use nix::mount::mount;
    use slug_workspace_v2::NormalizedAbsolutePath;

    use crate::runtime::dice::source_service::SourceServiceLimits;
    use crate::runtime::repository_root_io::WriteMode;

    const PRIVATE_ROOT: &str = "SLUG_LAYERED_ARCHIVE_TEST_ROOT";
    let Some(private_root) = std::env::var_os(PRIVATE_ROOT) else {
        let fixture = tempfile::tempdir().unwrap();
        let (_, harness_module) = module_path!().split_once("::").unwrap();
        let test =
            format!("{harness_module}::native_layered_archive_and_file_writes_avoid_lower_copy_up");
        let status = Command::new("/usr/bin/unshare")
            .args([
                "--user",
                "--map-root-user",
                "--mount",
                "--propagation",
                "private",
                "--",
            ])
            .arg(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", &test])
            .env(PRIVATE_ROOT, fixture.path())
            .status()
            .unwrap();
        assert!(status.success());
        assert!(fixture.path().join("verified").is_file());
        return;
    };
    let private_root = PathBuf::from(private_root);
    let lower = private_root.join("lower");
    let scratch = private_root.join("scratch");
    let view = private_root.join("view");
    let peer = private_root.join("peer");
    for path in [&lower, &scratch, &view, &peer] {
        fs::create_dir(path).unwrap();
    }
    let confined = MsFlags::MS_NOSUID | MsFlags::MS_NODEV;
    mount(
        Some("tmpfs"),
        &lower,
        Some("tmpfs"),
        confined,
        Some("size=1m,nr_inodes=64"),
    )
    .unwrap();
    let old = vec![0x57; 128 * 1024];
    fs::create_dir(lower.join("bin")).unwrap();
    for name in ["bin/archive", "body", "short"] {
        fs::write(lower.join(name), &old).unwrap();
    }
    mount(
        None::<&str>,
        &lower,
        None::<&str>,
        confined | MsFlags::MS_REMOUNT | MsFlags::MS_RDONLY,
        None::<&str>,
    )
    .unwrap();
    mount(
        Some("tmpfs"),
        &scratch,
        Some("tmpfs"),
        confined,
        Some("size=32k,nr_inodes=64"),
    )
    .unwrap();
    for (index, mountpoint) in [&view, &peer].into_iter().enumerate() {
        let upper = scratch.join(format!("upper{index}"));
        let work = scratch.join(format!("work{index}"));
        fs::create_dir(&upper).unwrap();
        fs::create_dir(&work).unwrap();
        let options = format!(
            "userxattr,xino=on,lowerdir={},upperdir={},workdir={}",
            lower.display(),
            upper.display(),
            work.display()
        );
        mount(
            Some("overlay"),
            mountpoint,
            Some("overlay"),
            confined,
            Some(options.as_str()),
        )
        .unwrap();
    }
    let upper = scratch.join("upper0");

    let fd = File::open(&view).unwrap();
    let root = RootIo::new(&fd, limits()).unwrap();
    let archive = Path::new("bin/archive");
    let error = root
        .open_write_regular(archive, WriteMode::ReplaceRegular)
        .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ENOSPC));
    let format = GeneratedRepositoryArchiveFormat::TarGz;
    let replacement = b"new archive";
    let capture = archive_with_format(format, |tar| {
        append_entry(
            tar,
            "pkg/bin/archive",
            tar::EntryType::Regular,
            0o755,
            replacement,
        );
    });
    let work = Instant::now() + Duration::from_secs(3);
    let scope = SourceServiceScope::new_for_test(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        work,
        work + Duration::from_secs(1),
        SourceServiceLimits {
            written_bytes: replacement.len() as u64,
            ..SourceServiceLimits::default()
        },
    )
    .unwrap();
    let mut decoded = 0;
    extract_generated_archive_at(
        capture.as_file(),
        &root,
        "pkg",
        format,
        &|| true,
        &mut decoded,
        Some(&scope),
        None,
        None,
    )
    .unwrap();
    assert_eq!(scope.snapshot().written_bytes, replacement.len() as u64);
    assert_eq!(scope.snapshot().decoded_bytes, decoded);
    assert!(decoded > replacement.len() as u64);
    root.write_file_chunks(
        Path::new("body"),
        8,
        0o640,
        WriteMode::ReplaceRegular,
        &|| true,
        |put| put(b"new body"),
    )
    .unwrap();
    for (name, body, mode) in [
        ("bin/archive", b"new archive".as_slice(), 0o755),
        ("body", b"new body".as_slice(), 0o640),
    ] {
        assert_eq!(fs::read(view.join(name)).unwrap(), body);
        assert_eq!(fs::metadata(view.join(name)).unwrap().mode() & 0o777, mode);
        assert_eq!(fs::metadata(upper.join(name)).unwrap().blocks() * 512, 4096);
        assert_eq!(fs::read(peer.join(name)).unwrap(), old);
    }
    assert_eq!(
        fs::metadata(view.join("bin/archive")).unwrap().mtime(),
        1_600_000_000
    );
    assert_eq!(fs::read_dir(&upper).unwrap().count(), 2);
    assert!(
        root.write_file_chunks(
            Path::new("short"),
            2,
            0o644,
            WriteMode::ReplaceRegular,
            &|| true,
            |put| put(b"x"),
        )
        .is_err()
    );
    assert_eq!(fs::read(view.join("short")).unwrap(), old);
    assert!(!upper.join("short").exists());
    fs::write(private_root.join("verified"), []).unwrap();
}

#[test]
fn rooted_archives_replace_on_retained_backing_without_touching_foreign_display_tree() {
    for format in [
        GeneratedRepositoryArchiveFormat::TarXz,
        GeneratedRepositoryArchiveFormat::TarGz,
    ] {
        let parent = tempfile::tempdir().unwrap();
        let display = parent.path().join("display");
        let retained = parent.path().join("retained");
        fs::create_dir(&display).unwrap();
        let descriptor = File::open(&display).unwrap();
        fs::rename(&display, &retained).unwrap();
        fs::create_dir(&display).unwrap();
        fs::write(display.join("untouched"), b"foreign tree").unwrap();
        let root = RootIo::new(&descriptor, limits()).unwrap();
        let long_path = format!("nested/{}", "long-name".repeat(14));
        let first = archive_with_format(format, |tar| {
            append_entry(
                tar,
                "prefix/nested/file",
                tar::EntryType::Regular,
                0o644,
                b"long original body",
            );
            append_entry(
                tar,
                "prefix/kept",
                tar::EntryType::Regular,
                0o644,
                b"retained",
            );
            let long_body = b"gnu long name";
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(0o644);
            header.set_mtime(1_600_000_000);
            header.set_size(long_body.len() as u64);
            tar.append_data(&mut header, format!("prefix/{long_path}"), &long_body[..])
                .unwrap();
        });
        let second = archive_with_format(format, |tar| {
            append_entry(
                tar,
                "prefix/nested/file",
                tar::EntryType::Regular,
                0o755,
                b"new",
            );
        });
        let mut decoded = 0;
        #[derive(Default)]
        struct Writes {
            opened: RefCell<Vec<String>>,
            completed: RefCell<Vec<(String, u64, i64)>>,
        }
        impl RootedArchiveWrites for Writes {
            fn opened(&self, path: &str) {
                self.opened.borrow_mut().push(path.to_owned());
            }

            fn completed(&self, path: &str, file: &File) {
                let frame = file.metadata().unwrap();
                self.completed
                    .borrow_mut()
                    .push((path.to_owned(), frame.len(), frame.mtime()));
            }
        }
        let writes = Writes::default();
        for capture in [&first, &second] {
            extract_generated_archive_at(
                capture.as_file(),
                &root,
                "prefix",
                format,
                &|| true,
                &mut decoded,
                None,
                Some(&writes),
                None,
            )
            .unwrap();
        }
        assert_eq!(
            writes.opened.into_inner(),
            ["nested/file", "kept", long_path.as_str(), "nested/file"],
        );
        let completed = writes.completed.into_inner();
        assert_eq!(
            completed
                .iter()
                .map(|(path, _, _)| path.as_str())
                .collect::<Vec<_>>(),
            ["nested/file", "kept", long_path.as_str(), "nested/file"]
        );
        let (_, length, mtime) = completed.last().unwrap();
        let final_file = fs::metadata(retained.join("nested/file")).unwrap();
        assert_eq!((*length, *mtime), (final_file.len(), final_file.mtime()));
        assert_eq!(fs::read(retained.join("nested/file")).unwrap(), b"new");
        assert_eq!(fs::read(retained.join("kept")).unwrap(), b"retained");
        assert_eq!(
            fs::read(retained.join(long_path)).unwrap(),
            b"gnu long name"
        );
        // Both lanes request mkdir(0777), leaving process umask in force.
        assert_eq!(
            fs::metadata(retained.join("nested"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            fs::metadata(&retained).unwrap().permissions().mode() & 0o777,
        );
        let meta = fs::metadata(retained.join("nested/file")).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o755);
        assert_eq!(meta.mtime(), 1_600_000_000);
        assert_eq!(
            fs::read(display.join("untouched")).unwrap(),
            b"foreign tree"
        );
        assert_eq!(fs::read_dir(&display).unwrap().count(), 1);
        assert!(decoded > 0);
    }
}

#[test]
fn replayed_archive_keeps_rooted_writes_modes_and_decoded_limits() {
    use std::time::Duration;
    use std::time::Instant;

    use slug_workspace_v2::NormalizedAbsolutePath;

    use crate::runtime::dice::source_service::SourceServiceLimits;

    let scope = || {
        let work = Instant::now() + Duration::from_secs(3);
        SourceServiceScope::new_for_test(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            work,
            work + Duration::from_secs(1),
            SourceServiceLimits {
                written_bytes: b"script".len() as u64,
                ..SourceServiceLimits::default()
            },
        )
        .unwrap()
    };
    let format = GeneratedRepositoryArchiveFormat::TarXz;
    let capture = archive_with_format(format, |tar| {
        append_entry(
            tar,
            "discarded",
            tar::EntryType::Regular,
            0o644,
            &[b'x'; 1024],
        );
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(0o100755);
        header.set_size(6);
        header.as_old_mut().mtime.fill(0);
        tar.append_data(&mut header, "prefix/file", &b"script"[..])
            .unwrap();
    });
    let ordinary = tempfile::tempdir().unwrap();
    let fd = File::open(ordinary.path()).unwrap();
    let ordinary_io = RootIo::new(&fd, limits()).unwrap();
    let mut bytes = Vec::new();
    let mut decoded = 0;
    let ordinary_scope = scope();
    extract_generated_archive_at(
        capture.as_file(),
        &ordinary_io,
        "prefix",
        format,
        &|| true,
        &mut decoded,
        Some(&ordinary_scope),
        None,
        Some(&mut |slice| bytes.extend_from_slice(slice)),
    )
    .unwrap();
    assert_eq!(decoded, bytes.len() as u64);
    assert_eq!(ordinary_scope.snapshot().decoded_bytes, decoded);
    assert_eq!(ordinary_scope.snapshot().written_bytes, 6);
    assert!(!ordinary.path().join("discarded").exists());
    assert_eq!(
        fs::metadata(ordinary.path().join("file"))
            .unwrap()
            .modified()
            .unwrap(),
        UNIX_EPOCH
    );

    let replayed = tempfile::tempdir().unwrap();
    let fd = File::open(replayed.path()).unwrap();
    let replayed_io = RootIo::new(&fd, limits()).unwrap();
    let mut replayed_bytes = AGGREGATE_DECODED_LIMIT - decoded;
    let replayed_scope = scope();
    extract_replayed_archive_at(
        bytes.as_slice(),
        &replayed_io,
        "prefix",
        &|| true,
        &mut replayed_bytes,
        Some(&replayed_scope),
        None,
    )
    .unwrap();
    assert_eq!(replayed_bytes, AGGREGATE_DECODED_LIMIT);
    assert_eq!(replayed_scope.snapshot().decoded_bytes, decoded);
    assert_eq!(replayed_scope.snapshot().written_bytes, 6);
    assert!(!replayed.path().join("discarded").exists());
    assert_eq!(fs::read(replayed.path().join("file")).unwrap(), b"script");
    assert_eq!(
        fs::metadata(replayed.path().join("file")).unwrap().mode() & 0o777,
        0o755
    );
    assert_eq!(
        fs::metadata(replayed.path().join("file"))
            .unwrap()
            .modified()
            .unwrap(),
        UNIX_EPOCH
    );

    let mut over = AGGREGATE_DECODED_LIMIT - decoded + 1;
    assert!(
        extract_replayed_archive_at(
            bytes.as_slice(),
            &replayed_io,
            "prefix",
            &|| true,
            &mut over,
            None,
            None,
        )
        .is_err()
    );
}

#[test]
fn rooted_archive_refuses_symlink_ancestors_and_leaf_without_touching_target() {
    for leaf in [false, true] {
        let parent = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("victim"), b"outside").unwrap();
        if leaf {
            symlink(outside.path().join("victim"), parent.path().join("victim")).unwrap();
        } else {
            symlink(outside.path(), parent.path().join("parent")).unwrap();
        }
        let path = if leaf { "victim" } else { "parent/victim" };
        let capture = archive_with_format(GeneratedRepositoryArchiveFormat::TarGz, |tar| {
            append_entry(tar, path, tar::EntryType::Regular, 0o644, b"overwritten");
        });
        let descriptor = File::open(parent.path()).unwrap();
        let root = RootIo::new(&descriptor, limits()).unwrap();
        assert!(
            extract_generated_archive_at(
                capture.as_file(),
                &root,
                "",
                GeneratedRepositoryArchiveFormat::TarGz,
                &|| true,
                &mut 0,
                None,
                None,
                None,
            )
            .is_err()
        );
        assert_eq!(fs::read(outside.path().join("victim")).unwrap(), b"outside");
    }
}

#[test]
fn rooted_archive_admits_file_size_before_truncation_and_shares_decoded_limits() {
    let parent = tempfile::tempdir().unwrap();
    let descriptor = File::open(parent.path()).unwrap();
    fs::write(parent.path().join("file"), b"keep").unwrap();
    let capture = archive_with_format(GeneratedRepositoryArchiveFormat::TarGz, |tar| {
        append_entry(tar, "file", tar::EntryType::Regular, 0o644, b"data");
    });
    let mut small = limits();
    small.max_file_bytes = 3;
    let root = RootIo::new(&descriptor, small).unwrap();
    assert!(
        extract_generated_archive_at(
            capture.as_file(),
            &root,
            "",
            GeneratedRepositoryArchiveFormat::TarGz,
            &|| true,
            &mut 0,
            None,
            None,
            None,
        )
        .is_err()
    );
    assert_eq!(fs::read(parent.path().join("file")).unwrap(), b"keep");
    small.max_file_bytes = 4;
    let root = RootIo::new(&descriptor, small).unwrap();
    let destination = RootedDestination::new(&root, None).unwrap();
    let mut exact = 0;
    extract_with_destination_and_limits(
        capture.as_file(),
        &destination,
        "",
        GeneratedRepositoryArchiveFormat::TarGz,
        &|| true,
        &mut exact,
        DecodeLimits {
            per_call: 2048,
            aggregate: 2048,
        },
        None,
        None,
    )
    .unwrap();
    assert_eq!(exact, 2048);
    assert_eq!(fs::read(parent.path().join("file")).unwrap(), b"data");
    let mut short = 0;
    assert!(
        extract_with_destination_and_limits(
            capture.as_file(),
            &destination,
            "",
            GeneratedRepositoryArchiveFormat::TarGz,
            &|| true,
            &mut short,
            DecodeLimits {
                per_call: 2047,
                aggregate: 2048
            },
            None,
            None,
        )
        .is_err()
    );
    assert_eq!(short, 2047);
}

#[test]
fn rooted_archive_cancelled_before_decode_preserves_existing_file() {
    let parent = tempfile::tempdir().unwrap();
    fs::write(parent.path().join("file"), b"keep").unwrap();
    let descriptor = File::open(parent.path()).unwrap();
    let root = RootIo::new(&descriptor, limits()).unwrap();
    let capture = archive_with_format(GeneratedRepositoryArchiveFormat::TarGz, |tar| {
        append_entry(tar, "file", tar::EntryType::Regular, 0o644, b"changed");
    });
    let mut decoded = 0;
    assert!(
        extract_generated_archive_at(
            capture.as_file(),
            &root,
            "",
            GeneratedRepositoryArchiveFormat::TarGz,
            &|| false,
            &mut decoded,
            None,
            None,
            None,
        )
        .is_err()
    );
    assert_eq!(decoded, 0);
    assert_eq!(fs::read(parent.path().join("file")).unwrap(), b"keep");
    assert!(root.lstat(Path::new("")).is_ok());
}

#[test]
#[ignore = "requires the verified Bazel 9.2 configured crate archive corpus"]
fn pinned_configured_crate_archive_corpus() {
    use std::io::Write;

    use slug_workspace_v2::NormalizedAbsolutePath;

    use crate::runtime::dice::source_service::SourceServiceLimits;

    let manifest = std::env::var_os("SLUG_PINNED_ARCHIVE_MANIFEST").unwrap();
    let destination = std::path::PathBuf::from(
        std::env::var_os("SLUG_PINNED_ARCHIVE_DESTINATION").unwrap(),
    );
    let mut results = File::create(destination.join("outcomes.tsv")).unwrap();
    let manifest = fs::read_to_string(manifest).unwrap();
    let mut refused = 0;
    for row in manifest.lines() {
        let (name, archive) = row.split_once('\t').unwrap();
        assert!(!name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != "..");
        let path = destination.join(name);
        fs::create_dir(&path).unwrap();
        let dir = File::open(&path).unwrap();
        let root = RootIo::new(&dir, limits()).unwrap();
        let input = File::open(archive).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(27);
        let scope = SourceServiceScope::new_for_test(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            deadline,
            deadline + Duration::from_secs(3),
            SourceServiceLimits::default(),
        )
        .unwrap();
        let mut decoded = 0;
        let result = extract_generated_archive_at(
            &input,
            &root,
            name,
            GeneratedRepositoryArchiveFormat::TarGz,
            &|| true,
            &mut decoded,
            Some(&scope),
            None,
            None,
        );
        let written = scope.snapshot().written_bytes;
        match result {
            Ok(()) => writeln!(results, "{name}\t{decoded}\t{written}").unwrap(),
            Err(error) => {
                refused += 1;
                writeln!(results, "{name}\tREFUSED\t{error:?}").unwrap();
            }
        }
    }
    assert_eq!(refused, 0, "see per-archive outcomes");
}
