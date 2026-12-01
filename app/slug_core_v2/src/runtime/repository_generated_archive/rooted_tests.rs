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
        append_entry(
            tar,
            "prefix/file",
            tar::EntryType::Regular,
            0o755,
            b"script",
        );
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
    let destination = RootedDestination {
        root: &root,
        writes: None,
    };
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
