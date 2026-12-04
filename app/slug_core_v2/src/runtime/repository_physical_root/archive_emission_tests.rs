use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceEntry;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;

use super::super::native_tests::reservation;
use super::*;

fn archive(
    digest: Option<[u8; 32]>,
    prefix: &str,
    format: GeneratedRepositoryArchiveFormat,
) -> GeneratedRepositoryArchiveEffect {
    GeneratedRepositoryArchiveEffect::new(
        Arc::from(["https://example.invalid/archive".into()]),
        digest,
        prefix.into(),
        format,
        "archive".into(),
        "".into(),
    )
    .unwrap()
}

fn file(path: &str, mode: u16, bytes: &[u8]) -> RepositoryWorkspaceEntry {
    RepositoryWorkspaceEntry::new(
        path.into(),
        mode,
        RepositoryWorkspaceNode::File(Arc::<[u8]>::from(bytes).into()),
    )
    .unwrap()
}

#[test]
fn sealed_origins_follow_the_pinned_producer_and_exact_final_body() {
    use GeneratedRepositoryArchiveFormat::TarGz;
    use GeneratedRepositoryArchiveFormat::TarXz;

    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(1024 * 1024, 16, ARCHIVE_BYTES).unwrap(),
    )
    .unwrap();
    let initial =
        RepositoryWorkspaceTranscript::new(reservation(Path::new("/archive-emission"), 246), 0o755)
            .unwrap();
    let root = initial.current().entries()[0].clone();
    let keep = file("keep", 0o644, b"first");
    let replace = file("replace", 0o644, b"first");
    let first_archive = archive(Some([4; 32]), "src", TarXz);
    let first = initial
        .complete(
            initial
                .request(RepositoryWorkspaceOperation::Archive(first_archive.clone()))
                .unwrap(),
            RepositoryWorkspaceResult::Archive([4; 32]),
            RepositoryWorkspaceMode::Archive,
            vec![root.clone(), keep.clone(), replace],
        )
        .unwrap();
    let unpinned_archive = archive(None, "other", TarGz);
    let second = first
        .complete(
            first
                .request(RepositoryWorkspaceOperation::Archive(
                    unpinned_archive.clone(),
                ))
                .unwrap(),
            RepositoryWorkspaceResult::Archive([6; 32]),
            RepositoryWorkspaceMode::Archive,
            vec![
                root,
                keep,
                file("replace", 0o644, b"other"),
                file("unpinned", 0o644, b"bytes"),
            ],
        )
        .unwrap();
    let realization = second.realize(2).unwrap();
    let baseline = resources.snapshot().retained_bytes;

    let origins = ArchiveEmissionOrigins::from_sealed(&realization, &resources).unwrap();
    assert_eq!(origins.members, [None, NonZeroUsize::new(1), None, None]);
    assert_eq!(origins.inputs.len(), 1);
    let state = realization.final_state();
    let input = origins.input(&first_archive, [4; 32]).unwrap();
    assert!(origins.is_member(input, state.entry_index("keep").unwrap()));
    assert!(!origins.is_member(input, state.entry_index("replace").unwrap()));
    assert!(!origins.is_member(input, state.entries().len()));
    assert!(size_of::<Cell<Option<RootedFrame>>>() < size_of::<Cell<Option<libc::stat>>>());
    let origin = &origins.inputs[0];
    assert!(origin.matches(&first_archive, [4; 32]));
    assert!(!origin.matches(&first_archive, [9; 32]));
    assert!(!origin.matches(&archive(Some([4; 32]), "other", TarXz), [4; 32]));
    assert!(!origin.matches(&archive(Some([4; 32]), "src", TarGz), [4; 32]));
    assert!(
        pinned_archive(
            &RepositoryWorkspaceOperation::Archive(unpinned_archive),
            &RepositoryWorkspaceResult::Archive([6; 32])
        )
        .is_none()
    );
    assert!(resources.snapshot().retained_bytes > baseline);
    drop(origins);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
}
