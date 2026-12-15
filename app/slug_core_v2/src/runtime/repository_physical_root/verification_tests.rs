//! Full-tree comparison controls. Ordinary directory fixtures exercise only the
//! private verifier; they never pass native tmpfs/root admission or grant IO.
use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
use std::path::Path;

use slug_bzlmod_v2::REPOSITORY_WORKSPACE_BODY_CHUNK_BYTES;
use slug_bzlmod_v2::RepositoryWorkspaceMode;

use super::super::native_fixture::BODY;
use super::super::native_tests::completed_body_fixture;
use super::super::native_tests::realization;
use super::super::native_tests::reservation;
use super::super::tests::resources;
use super::super::tests::scope;
use super::super::*;
use super::admit_verification_working;
use super::verify;
use super::verify_impl;

fn populate(root: &Path) {
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir(root.join("dir")).unwrap();
    std::fs::set_permissions(root.join("dir"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(root.join("dir/body"), BODY).unwrap();
    std::fs::set_permissions(
        root.join("dir/body"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    symlink("dir/body", root.join("link")).unwrap();
}

#[test]
fn complete_tree_verification_rejects_extra_root_and_nested_children() {
    let fixture = tempfile::tempdir().unwrap();
    populate(fixture.path());
    let selected = reservation(&fixture.path().join("logical-display"), 941);
    let terminal = realization(selected.clone(), RepositoryWorkspaceMode::Archive, BODY);
    let descriptor = File::open(fixture.path()).unwrap();
    let root = RootIo::new(
        &descriptor,
        io_limits(RepositoryWorkspaceMode::Archive, &selected),
    )
    .unwrap();
    let resources = resources();
    let baseline = resources.snapshot().retained_bytes;
    let scope = scope();
    let scratch = resources.reserve(IO_SCRATCH, 3, 0).unwrap();
    verify(&root, terminal.final_state(), &scope, &|| true).unwrap();
    for extra in ["unexpected", "dir/unexpected"] {
        std::fs::write(fixture.path().join(extra), b"extra").unwrap();
        assert!(matches!(
            verify(&root, terminal.final_state(), &scope, &|| true),
            Err(PhysicalRootError::Snapshot)
        ));
        std::fs::remove_file(fixture.path().join(extra)).unwrap();
        verify(&root, terminal.final_state(), &scope, &|| true).unwrap();
    }
    drop(scratch);
    assert_eq!(
        (
            resources.snapshot().retained_bytes,
            resources.snapshot().native_fds,
            resources.snapshot().backing_bytes
        ),
        (baseline, 0, 0)
    );
    assert_eq!(scope.snapshot().live_buffer_bytes, 0);
}

#[test]
fn complete_tree_verification_rejects_mode_and_equivalent_literal_link_changes() {
    let fixture = tempfile::tempdir().unwrap();
    populate(fixture.path());
    let selected = reservation(&fixture.path().join("logical-display"), 942);
    let terminal = realization(selected.clone(), RepositoryWorkspaceMode::Archive, BODY);
    let descriptor = File::open(fixture.path()).unwrap();
    let root = RootIo::new(
        &descriptor,
        io_limits(RepositoryWorkspaceMode::Archive, &selected),
    )
    .unwrap();
    let resources = resources();
    let baseline = resources.snapshot().retained_bytes;
    let scope = scope();
    let scratch = resources.reserve(IO_SCRATCH, 3, 0).unwrap();
    verify(&root, terminal.final_state(), &scope, &|| true).unwrap();
    std::fs::set_permissions(
        fixture.path().join("dir/body"),
        std::fs::Permissions::from_mode(0o744),
    )
    .unwrap();
    assert!(matches!(
        verify(&root, terminal.final_state(), &scope, &|| true),
        Err(PhysicalRootError::Snapshot)
    ));
    std::fs::set_permissions(
        fixture.path().join("dir/body"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    verify(&root, terminal.final_state(), &scope, &|| true).unwrap();
    std::fs::remove_file(fixture.path().join("link")).unwrap();
    symlink("dir/../dir/body", fixture.path().join("link")).unwrap();
    // The target denotes the same file and returns the same bytes, but its
    // literal link bytes are part of the selected immutable complete state.
    assert_eq!(std::fs::read(fixture.path().join("link")).unwrap(), BODY);
    assert!(matches!(
        verify(&root, terminal.final_state(), &scope, &|| true),
        Err(PhysicalRootError::Snapshot)
    ));
    drop(scratch);
    assert_eq!(
        (
            resources.snapshot().retained_bytes,
            resources.snapshot().native_fds,
            resources.snapshot().backing_bytes
        ),
        (baseline, 0, 0)
    );
    assert_eq!(scope.snapshot().live_buffer_bytes, 0);
}

#[test]
fn finalization_verification_streams_the_same_state_at_live_pressure() {
    use super::CommandComparisonWorkspace;
    use super::WorkspaceSourceDigestVerification;
    use crate::runtime::repository_root_io::FILE_READ_BUFFER_BYTES;
    use crate::runtime::repository_root_io::MIN_FILE_READ_BUFFER_BYTES;
    use crate::runtime::repository_root_io::read_work_for_test;

    let fixture = tempfile::tempdir().unwrap();
    populate(fixture.path());
    let body: Vec<_> = (0..FILE_READ_BUFFER_BYTES + MIN_FILE_READ_BUFFER_BYTES + 17)
        .map(|index| (index % 251) as u8)
        .collect();
    let body_path = fixture.path().join("dir/body");
    std::fs::write(&body_path, &body).unwrap();
    let selected = reservation(&fixture.path().join("logical-display"), 944);
    let expected = realization(selected.clone(), RepositoryWorkspaceMode::Archive, &body)
        .source_identity()
        .clone();
    let descriptor = File::open(fixture.path()).unwrap();
    let root = RootIo::new(
        &descriptor,
        io_limits(RepositoryWorkspaceMode::Archive, &selected),
    )
    .unwrap();
    let resources = resources();
    let baseline = resources.snapshot().retained_bytes;
    let scope = scope();
    let mut workspace = CommandComparisonWorkspace::new(&resources).unwrap();
    let decoder_paid = resources.snapshot().retained_bytes;
    let limit = resources.retained_descriptor_budget().limit_bytes();
    let compact_bytes =
        IO_DIRECTORY_SCRATCH + std::mem::size_of::<WorkspaceSourceDigestVerification<'_>>();
    let mut builder = RepositoryWorkspaceBodyBuilder::new(body.len()).unwrap();
    for chunk in body.chunks(REPOSITORY_WORKSPACE_BODY_CHUNK_BYTES) {
        builder.append(chunk, &mut |_| Ok::<(), ()>(())).unwrap();
    }
    let packed = builder.finish().unwrap();
    assert!(packed.contiguous_logical_bytes().is_none());

    for (available, full_read) in [(93_696, true), (compact_bytes, false)] {
        let terminal = completed_body_fixture(
            selected.clone(),
            RepositoryWorkspaceMode::Archive,
            packed.clone(),
        )
        .realize_for_seal(1)
        .unwrap();
        let pressure = resources
            .reserve(limit - decoder_paid - available, 0, 0)
            .unwrap();
        let working =
            admit_verification_working(&resources, &scope, Some(&mut workspace), true).unwrap();
        assert_eq!(working.read.full_buffer, full_read);
        let expected_working =
            compact_bytes + usize::from(full_read) * super::VERIFICATION_FULL_READ_EXTRA;
        assert_eq!(
            resources.snapshot().retained_bytes,
            limit - available + expected_working
        );
        assert_eq!(resources.snapshot().native_fds, 3);

        let mut source_digest = terminal.source_digest_verification().unwrap();
        let witness = read_work_for_test::begin();
        verify_impl(
            &root,
            terminal.final_state(),
            &scope,
            &|| true,
            None,
            Some(&mut source_digest),
            working.read,
        )
        .unwrap();
        assert!(
            source_digest
                .finish(|| Ok::<_, PhysicalRootError>(()))
                .unwrap()
        );
        assert_eq!(terminal.source_identity(), &expected);
        assert_eq!(witness.snapshot().contents_payload, body.len() as u64);
        assert_eq!(witness.snapshot().contents_sha, 0);
        drop(witness);
        if !full_read {
            let mut changed = body.clone();
            *changed.last_mut().unwrap() ^= 1;
            std::fs::write(&body_path, changed).unwrap();
            assert!(matches!(
                verify_impl(
                    &root,
                    terminal.final_state(),
                    &scope,
                    &|| true,
                    None,
                    None,
                    working.read,
                ),
                Err(PhysicalRootError::Snapshot)
            ));
        }
        drop((working, pressure));
        assert_eq!(resources.snapshot().retained_bytes, decoder_paid);
        assert_eq!(resources.snapshot().native_fds, 0);
    }
    drop(workspace);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
}

#[test]
fn complete_tree_contents_stream_preserves_bytes_refusals_and_required_digest() {
    use sha2::Digest;

    use crate::runtime::repository_root_io::read_work_for_test;

    let fixture = tempfile::tempdir().unwrap();
    populate(fixture.path());
    let selected = reservation(&fixture.path().join("logical-display"), 943);
    let terminal = realization(selected.clone(), RepositoryWorkspaceMode::Archive, BODY);
    let descriptor = File::open(fixture.path()).unwrap();
    let root = RootIo::new(
        &descriptor,
        io_limits(RepositoryWorkspaceMode::Archive, &selected),
    )
    .unwrap();
    let resources = resources();
    let baseline = resources.snapshot().retained_bytes;
    let scope = scope();
    let scratch = resources
        .reserve(
            IO_SCRATCH + RepositoryWorkspaceBody::decode_scratch_bytes(),
            3,
            0,
        )
        .unwrap();
    let witness = read_work_for_test::begin();
    verify(&root, terminal.final_state(), &scope, &|| true).unwrap();
    let contents = witness.snapshot();
    drop(witness);
    assert_eq!(
        std::fs::read(fixture.path().join("dir/body")).unwrap(),
        BODY
    );

    let witness = read_work_for_test::begin();
    let required = root.digest_file(Path::new("dir/body"), &|| true).unwrap();
    let digest = witness.snapshot();
    drop(witness);
    assert_eq!(
        required.digest,
        <[u8; 32]>::from(sha2::Sha256::digest(BODY))
    );
    assert_eq!(required.metadata.st_size as usize, BODY.len());
    assert_eq!(
        (digest.digest_payload, digest.digest_sha),
        (BODY.len() as u64, BODY.len() as u64)
    );
    assert_eq!((digest.contents_payload, digest.contents_sha), (0, 0));

    let mut changed = BODY.to_vec();
    changed[0] ^= 1;
    std::fs::write(fixture.path().join("dir/body"), &changed).unwrap();
    assert!(matches!(
        verify(&root, terminal.final_state(), &scope, &|| true),
        Err(PhysicalRootError::Snapshot)
    ));
    std::fs::write(fixture.path().join("dir/body"), BODY).unwrap();
    std::fs::write(fixture.path().join("extra"), b"extra").unwrap();
    assert!(matches!(
        verify(&root, terminal.final_state(), &scope, &|| true),
        Err(PhysicalRootError::Snapshot)
    ));
    std::fs::remove_file(fixture.path().join("extra")).unwrap();
    assert!(verify(&root, terminal.final_state(), &scope, &|| false).is_err());
    verify(&root, terminal.final_state(), &scope, &|| true).unwrap();
    drop(scratch);
    drop(root);
    drop(descriptor);
    let retired = resources.snapshot();
    assert_eq!(
        (
            retired.retained_bytes,
            retired.native_fds,
            retired.backing_bytes
        ),
        (baseline, 0, 0)
    );
    assert_eq!(scope.snapshot().live_buffer_bytes, 0);
    assert_eq!(scope.snapshot().decoded_bytes, 0);
    assert_eq!(contents.contents_payload, BODY.len() as u64);
    assert_eq!((contents.digest_payload, contents.digest_sha), (0, 0));
    assert_eq!(
        contents.contents_sha, 0,
        "seal must compare every byte without computing a discarded digest"
    );
}
