use std::io::Write;

use super::*;
use crate::runtime::repository_root_io::RootIoLimits;

fn regular(root: &Path, path: &str, size: u64, first: u8) -> WalkEntry {
    let path_on_disk = root.join(path);
    std::fs::create_dir_all(path_on_disk.parent().unwrap()).unwrap();
    let mut file = File::create(path_on_disk).unwrap();
    file.write_all(&[first]).unwrap();
    file.set_len(size).unwrap();
    let root = File::open(root).unwrap();
    let source = RootIo::new(&root, limits()).unwrap();
    WalkEntry {
        entry: Entry::new(
            CompactString::new(path),
            0o644,
            Node::File(FileContentDigest::new([0; 32], size).unwrap()),
        )
        .unwrap(),
        frame: (&source.lstat(Path::new(path)).unwrap()).into(),
    }
}

fn limits() -> RootIoLimits {
    RootIoLimits {
        max_path_bytes: 4096,
        max_name_bytes: 255,
        max_depth: 64,
        max_entries: 8192,
        max_directory_name_bytes: 1024 * 1024,
        max_file_bytes: 64 * 1024 * 1024,
        max_link_bytes: 256,
    }
}

fn bank() -> Arc<RepositoryRootResources> {
    RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(1024 * 1024, 8, 1024 * 1024).unwrap(),
    )
    .unwrap()
}

#[test]
fn cross_directory_results_reopen_the_current_frame_and_refund_helpers() {
    let root = tempfile::tempdir().unwrap();
    let entries = [
        regular(root.path(), "a/body", MIN_FILE_BYTES, 0x11),
        regular(root.path(), "b/body", 33, 0x22),
        regular(root.path(), "c/body", MIN_FILE_BYTES + 11, 0x33),
        regular(root.path(), "d/body", MIN_FILE_BYTES + 43, 0x44),
    ];
    let file = File::open(root.path()).unwrap();
    let source = RootIo::new(&file, limits()).unwrap();
    let resources = bank();
    let before = resources.snapshot();
    let mut file_buffer = [0; FILE_READ_BUFFER_BYTES];
    let mut window = DigestWindow::with_width(2);
    let captured = window
        .read(&source, &entries, 0, &resources, &|| true, &mut file_buffer)
        .unwrap()
        .unwrap();
    assert_eq!(
        captured.digest,
        source
            .digest_file(Path::new("a/body"), &|| true)
            .unwrap()
            .digest
    );
    assert!(
        window
            .read(&source, &entries, 1, &resources, &|| true, &mut file_buffer)
            .is_none()
    );
    assert_eq!(resources.snapshot().retained_bytes, before.retained_bytes);
    assert_eq!(resources.snapshot().native_fds, 0);
    assert_eq!(resources.snapshot().peak_native_fds, 2 * WORKER_FDS);
    regular(root.path(), "replacement", MIN_FILE_BYTES + 11, 0x33);
    std::fs::rename(root.path().join("replacement"), root.path().join("c/body")).unwrap();
    let replacement = window
        .read(&source, &entries, 2, &resources, &|| true, &mut file_buffer)
        .unwrap();
    assert!(replacement.is_err());
    let captured = window
        .read(&source, &entries, 3, &resources, &|| true, &mut file_buffer)
        .unwrap()
        .unwrap();
    assert_eq!(
        captured.digest,
        source
            .digest_file(Path::new("d/body"), &|| true)
            .unwrap()
            .digest
    );
    assert!(window.ready.iter().all(Option::is_none));
}

#[test]
fn refusal_and_inactive_slot_keep_order_and_serial_fallback() {
    let root = tempfile::tempdir().unwrap();
    let entries = [
        regular(root.path(), "a/body", MIN_FILE_BYTES, 0x11),
        regular(root.path(), "b/body", MIN_FILE_BYTES, 0x22),
        regular(root.path(), "c/body", MIN_FILE_BYTES, 0x33),
    ];
    let file = File::open(root.path()).unwrap();
    let source = RootIo::new(&file, limits()).unwrap();
    let resources = bank();
    let mut file_buffer = [0; FILE_READ_BUFFER_BYTES];
    let mut window = DigestWindow::with_width(2);
    let lease = resources.reserve_optional(0, 3, 0).unwrap();
    assert!(
        window
            .read(&source, &entries, 0, &resources, &|| true, &mut file_buffer)
            .is_none()
    );
    assert!(window.ready.iter().all(Option::is_none));
    assert!(source.digest_file(Path::new("a/body"), &|| true).is_ok());
    drop(lease);

    std::fs::remove_file(root.path().join("c/body")).unwrap();
    assert!(
        window
            .read(&source, &entries, 0, &resources, &|| true, &mut file_buffer)
            .unwrap()
            .is_ok()
    );
    assert_eq!(
        window
            .read(
                &source,
                &entries,
                1,
                &resources,
                &|| false,
                &mut file_buffer
            )
            .unwrap()
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::Interrupted,
    );
    assert_eq!(
        window
            .read(&source, &entries, 2, &resources, &|| true, &mut file_buffer)
            .unwrap()
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::NotFound,
    );
    assert_eq!(resources.snapshot().native_fds, 0);
}
