//! Pure request/history proof only; Core separately verifies actual captures.
use super::*;
use crate::GeneratedRepositoryArchiveEffect;
use crate::GeneratedRepositoryArchiveFormat;

fn archive(expected: Option<[u8; 32]>) -> GeneratedRepositoryArchiveEffect {
    GeneratedRepositoryArchiveEffect::new(
        Arc::from(["https://ordinary.test/archive.tar.gz".into()]),
        expected,
        "".into(),
        GeneratedRepositoryArchiveFormat::TarGz,
        "".into(),
        "".into(),
    )
    .unwrap()
}
fn complete(
    transcript: &RepositoryWorkspaceTranscript,
    expected: Option<[u8; 32]>,
    actual: [u8; 32],
) -> Result<RepositoryWorkspaceTranscript, RepositoryWorkspaceError> {
    transcript.complete(
        transcript.request(RepositoryWorkspaceOperation::Archive(archive(expected)))?,
        RepositoryWorkspaceResult::Archive(actual),
        RepositoryWorkspaceMode::Archive,
        vec![
            root(),
            file(
                "out",
                RepositoryWorkspaceBody::from_arc(Arc::from(&b"same extracted content"[..])),
            ),
        ],
    )
}

#[test]
fn general_archive_omission_retains_actual_digest_and_exact_history_replay() {
    let before = transcript();
    let request = before
        .request(RepositoryWorkspaceOperation::Archive(archive(None)))
        .unwrap();
    let completed = complete(&before, None, [9; 32]).unwrap();
    assert_eq!(completed.records().len(), 1);
    assert_eq!(completed.current().mode(), RepositoryWorkspaceMode::Archive);
    assert_eq!(
        completed.records()[0].result(),
        &RepositoryWorkspaceResult::Archive([9; 32])
    );
    assert_eq!(
        completed
            .request_at(0, RepositoryWorkspaceOperation::Archive(archive(None)))
            .unwrap(),
        request
    );
    assert_eq!(
        completed.replay(&request).unwrap().unwrap().result(),
        &RepositoryWorkspaceResult::Archive([9; 32])
    );
    let changed = completed
        .request_at(
            0,
            RepositoryWorkspaceOperation::Archive(archive(Some([9; 32]))),
        )
        .unwrap();
    assert!(
        completed.replay(&changed).is_err(),
        "declared expectation absence remains request identity"
    );
    assert_eq!(
        complete(&before, Some([8; 32]), [9; 32]),
        Err(RepositoryWorkspaceError::InvalidResult)
    );
    assert!(before.records().is_empty());
    let alternate = complete(&before, None, [10; 32]).unwrap();
    assert_ne!(
        completed, alternate,
        "actual compressed digests remain full history identity"
    );
    assert_eq!(completed.current(), alternate.current());
    assert_eq!(
        completed.realize(1).unwrap().source_identity(),
        alternate.realize(1).unwrap().source_identity(),
        "final-content SHA remains based on the complete extracted tree"
    );
    assert_eq!(
        completed.retention().body_bytes(),
        alternate.retention().body_bytes()
    );
}

#[test]
fn pinned_archive_identity_requires_exact_complete_content() {
    use crate::source_preparation::workspace_identity::source_identity_derivation_count;

    let chunk = REPOSITORY_WORKSPACE_BODY_CHUNK_BYTES;
    let packed = |byte| {
        let bytes = vec![byte; chunk];
        let mut body = RepositoryWorkspaceBodyBuilder::new(chunk + 128).unwrap();
        body.append(&bytes, &mut |_| Ok::<(), ()>(())).unwrap();
        body.append(&bytes[..128], &mut |_| Ok::<(), ()>(()))
            .unwrap();
        body.finish().unwrap()
    };
    let entries = || {
        vec![
            root(),
            RepositoryWorkspaceEntry::new(
                "link".into(),
                0o777,
                RepositoryWorkspaceNode::Link("out".into()),
            )
            .unwrap(),
            file("out", packed(7)),
            file("raw", Vec::from(b"raw").into()),
        ]
    };
    let finish = |transcript: &RepositoryWorkspaceTranscript, checksum, entries| {
        let request = transcript
            .request(RepositoryWorkspaceOperation::Archive(archive(checksum)))
            .unwrap();
        transcript
            .complete(
                request,
                RepositoryWorkspaceResult::Archive(checksum.unwrap_or([9; 32])),
                RepositoryWorkspaceMode::Archive,
                entries,
            )
            .unwrap()
    };
    let previous = finish(&transcript(), Some([1; 32]), entries())
        .realize(1)
        .unwrap();
    let proof = previous.pinned_archive_content_identity().unwrap();
    let next =
        RepositoryWorkspaceTranscript::new(reservation_with(8, 12, limits()), 0o755).unwrap();
    let unhinted = finish(&next, Some([2; 32]), entries()).realize(1).unwrap();
    let mut matched = finish(&next, Some([2; 32]), entries());
    let before = source_identity_derivation_count();
    matched
        .reuse_pinned_archive_identity(&proof, || Ok::<_, ()>(()))
        .unwrap();
    assert!(matched.realize(0).is_err());
    let reused = matched.realize(1).unwrap();
    assert_eq!(source_identity_derivation_count(), before);
    assert_eq!(reused, unhinted);
    assert_ne!(reused, previous);
    assert_eq!(reused.source_identity(), previous.source_identity());

    let mut cancelled = finish(&next, Some([2; 32]), entries());
    let mut checks = 0;
    assert_eq!(
        cancelled.reuse_pinned_archive_identity(&proof, || {
            checks += 1;
            // Cancel after the initial scope check and first packed block.
            if checks < 3 { Ok(()) } else { Err("cancelled") }
        }),
        Err("cancelled")
    );
    assert!(
        cancelled
            .realize_for_seal(1)
            .unwrap()
            .source_digest_verification()
            .is_some()
    );

    let mut differently_stored = entries();
    differently_stored[2] = file("out", vec![7; chunk + 128].into());
    let mut same = finish(&next, Some([2; 32]), differently_stored);
    let before = source_identity_derivation_count();
    same.reuse_pinned_archive_identity(&proof, || Ok::<_, ()>(()))
        .unwrap();
    assert_eq!(
        same.realize(1).unwrap().source_identity(),
        previous.source_identity()
    );
    assert_eq!(source_identity_derivation_count(), before + 1);

    let changed_mode = RepositoryWorkspaceEntry::new(
        "out".into(),
        0o755,
        RepositoryWorkspaceNode::File(packed(7)),
    )
    .unwrap();
    let changed_link = RepositoryWorkspaceEntry::new(
        "link".into(),
        0o777,
        RepositoryWorkspaceNode::Link("raw".into()),
    )
    .unwrap();
    for (index, entry) in [
        (1, changed_link),
        (2, changed_mode),
        (2, file("out", packed(8))),
        (3, file("renamed", Vec::from(b"raw").into())),
    ] {
        let mut changed = entries();
        changed[index] = entry;
        let mut changed = finish(&matched, Some([3; 32]), changed);
        let before = source_identity_derivation_count();
        changed
            .reuse_pinned_archive_identity(&proof, || Ok::<_, ()>(()))
            .unwrap();
        assert_ne!(
            changed.realize(2).unwrap().source_identity(),
            previous.source_identity()
        );
        assert_eq!(source_identity_derivation_count(), before + 1);
    }

    let mut omitted = finish(&matched, None, entries());
    omitted = finish(&omitted, Some([4; 32]), entries());
    let before = source_identity_derivation_count();
    omitted
        .reuse_pinned_archive_identity(&proof, || Ok::<_, ()>(()))
        .unwrap();
    let omitted = omitted.realize(3).unwrap();
    assert_eq!(source_identity_derivation_count(), before + 1);
    assert_eq!(omitted.source_identity(), previous.source_identity());
    assert!(omitted.pinned_archive_content_identity().is_none());
}

#[test]
fn archive_expected_option_layout_is_included_in_operation_metadata() {
    #[allow(dead_code)]
    struct OriginalArchive {
        urls: Arc<[CompactString]>,
        sha256: [u8; 32],
        strip_prefix: CompactString,
        format: GeneratedRepositoryArchiveFormat,
        output: crate::GeneratedRepositoryArchiveOutput,
        canonical_id: CompactString,
        declared_integrity: CompactString,
    }
    assert!(std::mem::size_of::<Option<[u8; 32]>>() > std::mem::size_of::<[u8; 32]>());
    assert!(
        std::mem::size_of::<GeneratedRepositoryArchiveEffect>()
            >= std::mem::size_of::<OriginalArchive>()
    );
    let none = RepositoryWorkspaceOperation::Archive(archive(None));
    let pinned = RepositoryWorkspaceOperation::Archive(archive(Some([0; 32])));
    assert!(none.metadata().unwrap() >= std::mem::size_of::<GeneratedRepositoryArchiveEffect>());
    assert_eq!(none.metadata().unwrap(), pinned.metadata().unwrap());
}
