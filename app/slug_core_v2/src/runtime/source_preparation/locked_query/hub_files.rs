//! Ordered File proofs for the locked crate and toolchain hubs and platforms host rule.
use std::sync::Arc;

use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::OverrideAttributeKey as Key;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryWorkspaceBody;
use slug_bzlmod_v2::RepositoryWorkspaceMode;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceResult;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_identity_v2::CanonicalLabel;
use starlark_map::small_map::SmallMap;

type Contents = SmallMap<Key, Value>;
type Check<T> = Result<T, &'static str>;
const HUB: &str = "rules_rust++crate+slug_crates";
const TRAILER: &[u8] = br#"workspace(name = "rules_rust++crate+slug_crates")"#;

// rules_rust 0.73.0 repository_utils.bzl:1127–1143, with the root's
// explicit rustfmt nightly 2025-09-14. The default yields a same-size BUILD.
const TOOLCHAIN_FILES: [(&str, usize, [u8; 32]); 2] = [
    (
        "WORKSPACE.bazel",
        52,
        [
            0x26, 0x2c, 0xb8, 0x2e, 0x4a, 0xd0, 0x63, 0x64, 0x65, 0x78, 0x79, 0x41, 0xbe, 0x92,
            0x89, 0xd6, 0xa7, 0x01, 0x6d, 0x20, 0x30, 0xb8, 0x9b, 0xb7, 0x12, 0xfa, 0x65, 0xa4,
            0x30, 0x8b, 0x74, 0xf9,
        ],
    ),
    (
        "BUILD.bazel",
        34_099,
        [
            0x7a, 0x36, 0x6c, 0xe0, 0x33, 0xf0, 0x9c, 0xbd, 0x38, 0xe9, 0xb7, 0xbc, 0x85, 0xdc,
            0xcf, 0xf4, 0xa7, 0x87, 0xec, 0xc3, 0x69, 0x5b, 0x8e, 0x8a, 0x02, 0xd0, 0x2d, 0x1b,
            0xfa, 0xec, 0x1d, 0x57,
        ],
    ),
];

fn verify_toolchains_file(
    index: usize,
    path: &str,
    len: usize,
    digest: impl FnOnce() -> [u8; 32],
) -> Check<()> {
    let &(name, size, sha) = TOOLCHAIN_FILES
        .get(index)
        .ok_or("unexpected_toolchains_file_index")?;
    if path != name || len != size || digest() != sha {
        return Err("unexpected_toolchains_file");
    }
    Ok(())
}

pub(in crate::runtime::dice) fn verify_toolchains_build(bytes: &[u8]) -> Check<()> {
    verify_toolchains_file(1, "BUILD.bazel", bytes.len(), || {
        Sha256::digest(bytes).into()
    })
}

// platforms 1.1.0 host/extension.bzl, Linux x86_64. Both leading and
// trailing newlines belong to the authored triple-quoted strings.
pub(in crate::runtime::dice) const HOST_REPO: &str = "platforms+host_platform+host_platform";
const HOST_BUILD: &[u8] = br#"
# DO NOT EDIT: automatically generated BUILD file
exports_files(["constraints.bzl"])
"#;
pub(in crate::runtime::dice) const HOST_CONSTRAINTS: &[u8] = br#"
# DO NOT EDIT: automatically generated constraints list
HOST_CONSTRAINTS = [
  '@platforms//cpu:x86_64',
  '@platforms//os:linux',
]
"#;
const HOST_FILES: [(&str, &[u8]); 2] = [
    ("BUILD.bazel", HOST_BUILD),
    ("constraints.bzl", HOST_CONSTRAINTS),
];

pub(in crate::runtime::dice) fn verify_host_spec(spec: &RepoSpec) -> Check<()> {
    if spec.rule_id.bzl_file != CanonicalLabel::parse("@@platforms//host:extension.bzl").unwrap()
        || spec.rule_id.rule_name != "host_platform_repo"
        || !spec.attributes.is_empty()
    {
        return Err("invalid_host_spec");
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Files<'a> {
    Hub(&'a Contents),
    Host,
    Toolchains,
}

// The caller authenticated the reservation before issuance. The hub reads
// its ordered Starlark strings directly (crates_vendor.bzl:722–750).
fn files(transcript: &RepositoryWorkspaceTranscript) -> Check<Files<'_>> {
    let reservation = transcript.reservation();
    let spec = reservation.expected_repo_spec();
    match reservation.repository().as_str() {
        HUB => match spec.attributes.get("contents") {
            Some(Value::Map(files)) if spec.attributes.len() == 1 && !files.is_empty() => {
                Ok(Files::Hub(files))
            }
            _ => Err("invalid_hub_contents"),
        },
        HOST_REPO if reservation.ordinal() == 0 => {
            verify_host_spec(spec)?;
            Ok(Files::Host)
        }
        super::TOOLCHAINS_REPO if reservation.ordinal() == super::TOOLCHAINS_ORDINAL => {
            super::verify_toolchains_spec(spec)?;
            Ok(Files::Toolchains)
        }
        _ => Err("unknown_generated_sequence"),
    }
}

fn verify_file<'a>(
    files: Files<'_>,
    index: usize,
    operation: &'a RepositoryWorkspaceOperation,
) -> Check<(&'a str, &'a RepositoryWorkspaceBody)> {
    let RepositoryWorkspaceOperation::File {
        path,
        body,
        mode: 0o755,
    } = operation
    else {
        return Err("unexpected_generated_write");
    };
    let (name, bytes) = match files {
        Files::Hub(contents) => match contents.get_index(index) {
            Some((Key::String(path), Value::String(text))) => (path.as_str(), text.as_bytes()),
            None if index == contents.len() => ("WORKSPACE.bazel", TRAILER),
            _ => return Err("unexpected_hub_file_index"),
        },
        Files::Host => *HOST_FILES.get(index).ok_or("unexpected_host_file_index")?,
        Files::Toolchains => {
            verify_toolchains_file(index, path.as_str(), body.len(), || {
                let mut hash = Sha256::new();
                body.for_each_chunk(&mut |chunk| hash.update(chunk));
                hash.finalize().into()
            })?;
            return Ok((path.as_str(), body));
        }
    };
    if path.as_str() != name || !body.equals_slice(bytes) {
        return Err("unexpected_generated_write");
    }
    Ok((path.as_str(), body))
}

pub(in crate::runtime::dice) fn verify_batch(
    need: &SourcePreparationNeeds,
    transcript: &RepositoryWorkspaceTranscript,
) -> Check<usize> {
    let operations = need.workspace_operations();
    let demand = operations
        .values()
        .next()
        .ok_or("missing_generated_write")?;
    if operations.len() != 1
        || *need != SourcePreparationNeeds::repository_workspace_operation(demand.clone())
        || !demand.selected_entries().is_empty()
        || !demand.declared_sources().is_empty()
    {
        return Err("mixed_generated_write");
    }
    let request = demand.request();
    if !transcript.is_exact_next_request(request) {
        return Err("foreign_generated_predecessor");
    }
    let files = files(transcript)?;
    for (offset, operation) in std::iter::once(request.operation())
        .chain(demand.file_tail())
        .enumerate()
    {
        verify_file(files, request.index() + offset, operation)?;
    }
    // Core binds each tail operand to the actual successor. This number is
    // an upper bound on progress, never a cursor into the next batch.
    Ok(1 + demand.file_tail().len())
}

pub(in crate::runtime::dice) fn verify_realization(
    need: &SourcePreparationNeeds,
    transcript: &RepositoryWorkspaceTranscript,
) -> Check<()> {
    let requests = need.repository_materializations();
    let request = requests
        .values()
        .next()
        .ok_or("missing_generated_realization")?;
    let RepositoryMaterializationKind::GeneralWorkspace(realization) = &request.kind else {
        return Err("wrong_generated_realization");
    };
    if requests.len() != 1
        || *need != SourcePreparationNeeds::repository(request.as_ref().clone())
        || request.validate_general_workspace_binding().is_err()
        || !Arc::ptr_eq(realization.reservation(), transcript.reservation())
        || !Arc::ptr_eq(realization.transcript().initial(), transcript.initial())
        || !std::ptr::eq(realization.transcript().records(), transcript.records())
        || realization.transcript() != transcript
    {
        return Err("foreign_generated_realization");
    }
    let files = files(transcript)?;
    let state = realization.final_state();
    let [root] = transcript.initial().entries() else {
        return Err("unexpected_generated_root");
    };
    // Slug adds the host marker when sealing, outside the authored history.
    // A third request writing even the same bytes is a different transcript.
    let (writes, mut entries) = match (files, realization.created_repo_boundary()) {
        (Files::Hub(contents), None) => (contents.len() + 1, 1),
        (Files::Toolchains, None) => (TOOLCHAIN_FILES.len(), 1),
        (Files::Host, Some(marker))
            if marker.path() == "REPO.bazel"
                && transcript.current().entry("REPO.bazel").is_none()
                && state.entry("REPO.bazel") == Some(marker)
                && marker.mode() == 0o644
                && matches!(marker.node(), RepositoryWorkspaceNode::File(body) if body.equals_slice(b"")) =>
        {
            (HOST_FILES.len(), 2)
        }
        _ => return Err("unexpected_generated_boundary"),
    };
    if transcript.records().len() != writes
        || state.mode() != RepositoryWorkspaceMode::Archive
        || !state.source_bindings().is_empty()
        || state.entry("") != Some(root)
    {
        return Err("incomplete_generated_realization");
    }
    for (index, record) in transcript.records().iter().enumerate() {
        let (path, verified) = verify_file(files, index, record.request().operation())?;
        let entry = state.entry(path).ok_or("missing_generated_file")?;
        if !matches!(record.result(), RepositoryWorkspaceResult::Unit)
            || entry.mode() != 0o755
            || !matches!(entry.node(), RepositoryWorkspaceNode::File(body) if body == verified)
        {
            return Err("changed_generated_file");
        }
        entries += 1;
        // Each validated alias contributes one distinct, single-component
        // parent. mkdir uses the process umask, so retain its observed mode.
        if let Some(alias) = path.strip_suffix("/BUILD.bazel") {
            let dir = state.entry(alias).ok_or("missing_hub_package")?;
            if !matches!(dir.node(), RepositoryWorkspaceNode::Directory)
                || record.request().predecessor().entry(alias).is_some()
                || record.next().entry(alias) != Some(dir)
            {
                return Err("changed_hub_package");
            }
            entries += 1;
        }
    }
    if state.entries().len() != entries {
        return Err("extra_generated_entries");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepositoryMaterializationRequest;
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::RepositoryWorkspaceEntry;
    use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
    use slug_bzlmod_v2::RepositoryWorkspaceRealization;
    use slug_bzlmod_v2::RepositoryWorkspaceReservation;
    use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NormalizedAbsolutePath;
    use slug_workspace_v2::PathObservationInstanceId;

    use super::*;

    fn initial() -> RepositoryWorkspaceTranscript {
        let files = [("defs.bzl", "é"), ("pkg/BUILD.bazel", "alias")]
            .into_iter()
            .map(|(name, body)| (Key::String(name.into()), Value::String(body.into())))
            .collect();
        let spec = RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(
                    "@@rules_rust+//crate_universe/private:crates_vendor.bzl",
                )
                .unwrap(),
                rule_name: "crates_vendor_remote_repository".into(),
            },
            attributes: Arc::new(SmallMap::from_iter([(
                compact_str::CompactString::new("contents"),
                Value::Map(Arc::new(files)),
            )])),
        };
        transcript(HUB, spec)
    }

    fn host_spec() -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@platforms//host:extension.bzl").unwrap(),
                rule_name: "host_platform_repo".into(),
            },
            attributes: Arc::default(),
        }
    }

    fn transcript(repo: &str, spec: RepoSpec) -> RepositoryWorkspaceTranscript {
        let reservation = RepositoryWorkspaceReservation::new(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            crate::runtime::dice::physical_root_owner_for_test(),
            CanonicalRepoName::new(repo).unwrap(),
            0,
            Arc::new(spec),
            NormalizedAbsolutePath::new("/external/hub").unwrap(),
            PathObservationInstanceId::new(1),
            7,
            RepositoryWorkspaceRetentionLimits::new(1, 1024 * 1024, 4096).unwrap(),
        )
        .unwrap();
        RepositoryWorkspaceTranscript::new(Arc::new(reservation), 0o755).unwrap()
    }

    fn file(path: &str, bytes: &[u8]) -> RepositoryWorkspaceOperation {
        RepositoryWorkspaceOperation::File {
            path: path.into(),
            body: bytes.to_vec().into(),
            mode: 0o755,
        }
    }

    fn batch(
        tx: &RepositoryWorkspaceTranscript,
        first: RepositoryWorkspaceOperation,
        tail: Vec<RepositoryWorkspaceOperation>,
    ) -> SourcePreparationNeeds {
        let request = Arc::new(tx.request(first).unwrap());
        let demand = RepositoryWorkspaceOperationDemand::new(request, Arc::from([])).unwrap();
        SourcePreparationNeeds::repository_workspace_operation(Arc::new(
            demand.with_file_tail(tail),
        ))
    }

    fn append(
        tx: &RepositoryWorkspaceTranscript,
        op: RepositoryWorkspaceOperation,
    ) -> RepositoryWorkspaceTranscript {
        let request = tx.request(op).unwrap();
        let RepositoryWorkspaceOperation::File { path, body, mode } = request.operation() else {
            unreachable!()
        };
        let mut entries = tx.current().entries().to_vec();
        if let Some((parent, _)) = path.split_once('/') {
            entries.push(
                RepositoryWorkspaceEntry::new(
                    parent.into(),
                    0o700,
                    RepositoryWorkspaceNode::Directory,
                )
                .unwrap(),
            );
        }
        entries.push(
            RepositoryWorkspaceEntry::new(
                path.clone(),
                *mode,
                RepositoryWorkspaceNode::File(body.clone()),
            )
            .unwrap(),
        );
        entries.sort_by(|a, b| a.path().cmp(b.path()));
        tx.complete(
            request,
            RepositoryWorkspaceResult::Unit,
            RepositoryWorkspaceMode::Archive,
            entries,
        )
        .unwrap()
    }

    fn realize(tx: &RepositoryWorkspaceTranscript) -> SourcePreparationNeeds {
        materialization(
            tx.realize_successful_repository_for_seal(tx.records().len())
                .unwrap(),
        )
    }

    fn materialization(realization: RepositoryWorkspaceRealization) -> SourcePreparationNeeds {
        let reservation = realization.reservation();
        SourcePreparationNeeds::repository(RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: reservation.workspace().clone(),
                canonical_repo: reservation.repository().clone(),
            },
            repo_spec: reservation.expected_repo_spec().as_ref().clone(),
            kind: RepositoryMaterializationKind::GeneralWorkspace(realization),
        })
    }

    #[test]
    fn locked_toolchains_requires_ordered_executable_writes() {
        let workspace = br#"workspace(name = "rules_rust++rust+rust_toolchains")"#;
        let mut first = file("WORKSPACE.bazel", workspace);
        assert!(verify_file(Files::Toolchains, 0, &first).is_ok());
        for index in [1, 2] {
            assert!(verify_file(Files::Toolchains, index, &first).is_err());
        }
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut first {
            *mode = 0o644;
        }
        assert!(verify_file(Files::Toolchains, 0, &first).is_err());
        for wrong in [
            file("BUILD.bazel", workspace),
            file("WORKSPACE.bazel", &workspace[1..]),
            file(
                "WORKSPACE.bazel",
                br#"workspace(name = "rules_rust++rust+rust_toolchainx")"#,
            ),
        ] {
            assert!(verify_file(Files::Toolchains, 0, &wrong).is_err());
        }
    }

    #[test]
    fn locked_toolchains_rejects_default_rustfmt_and_wrong_build_bytes() {
        // WP1018 used the default rustfmt nightly 2026-07-16.
        let mut old = [0; 32];
        hex::decode_to_slice(
            "8437353871c6e34d650ff265d31437de104601ec5501c8a308d80c1a398d6998",
            &mut old,
        )
        .unwrap();
        assert!(verify_toolchains_file(1, "BUILD.bazel", 34_099, || old).is_err());
        assert!(verify_toolchains_file(1, "BUILD.bazel", 34_098, || unreachable!()).is_err());
        let wrong = vec![b'x'; 34_099];
        assert!(verify_toolchains_build(&wrong).is_err());
        assert!(verify_file(Files::Toolchains, 1, &file("BUILD.bazel", &wrong)).is_err());
    }

    #[test]
    fn locked_host_requires_the_declared_rule_and_canonical_repository() {
        let mut spec = host_spec();
        spec.rule_id.bzl_file = CanonicalLabel::parse("@@other//host:extension.bzl").unwrap();
        assert!(verify_host_spec(&spec).is_err());
        spec = host_spec();
        spec.rule_id.rule_name = "other".into();
        assert!(verify_host_spec(&spec).is_err());
        spec = host_spec();
        Arc::make_mut(&mut spec.attributes)
            .insert("name".into(), Value::String("host_platform".into()));
        for tx in [
            transcript(HOST_REPO, spec),
            transcript("other", host_spec()),
        ] {
            let build = file("BUILD.bazel", HOST_BUILD);
            assert!(verify_batch(&batch(&tx, build.clone(), vec![]), &tx).is_err());
            let done = append(
                &append(&tx, build),
                file("constraints.bzl", HOST_CONSTRAINTS),
            );
            assert!(verify_realization(&realize(&done), &done).is_err());
        }
    }

    #[test]
    fn locked_host_checks_both_executable_files_in_order() {
        // Pinned Bazel 9 Linux x86_64 external host repository.
        assert_eq!(
            hex::encode(Sha256::digest(HOST_BUILD)),
            "d2d2d073873fac52400b05a56a0aa20fe817be459a9cc935ff46f5d80a19d9d5"
        );
        assert_eq!(
            hex::encode(Sha256::digest(HOST_CONSTRAINTS)),
            "633645e09527e509d9de5d33b42b85e508c67f42ebbbb50ec8b0b953cb8d4b44"
        );
        let tx = transcript(HOST_REPO, host_spec());
        let build = file("BUILD.bazel", HOST_BUILD);
        let constraints = file("constraints.bzl", HOST_CONSTRAINTS);
        let both = batch(&tx, build.clone(), vec![constraints.clone()]);
        assert_eq!(verify_batch(&both, &tx), Ok(2));
        assert!(verify_batch(&batch(&tx, constraints.clone(), vec![build.clone()]), &tx).is_err());
        assert!(
            verify_batch(
                &batch(&tx, file("BUILD.bazel", &HOST_BUILD[1..]), vec![]),
                &tx
            )
            .is_err()
        );
        let one = append(&tx, build.clone());
        assert_eq!(
            verify_batch(&batch(&one, constraints.clone(), vec![]), &one),
            Ok(1)
        );
        assert!(verify_batch(&both, &one).is_err());
        assert!(verify_realization(&realize(&one), &one).is_err());
        let mut wrong_mode = constraints;
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut wrong_mode {
            *mode = 0o644;
        }
        for wrong in [wrong_mode, file("constraints.bzl", &HOST_CONSTRAINTS[1..])] {
            assert!(verify_batch(&batch(&tx, build.clone(), vec![wrong.clone()]), &tx).is_err());
            let changed = append(&one, wrong);
            assert!(verify_realization(&realize(&changed), &changed).is_err());
        }
    }

    #[test]
    fn locked_host_requires_an_automatic_empty_boundary() {
        let tx = transcript(HOST_REPO, host_spec());
        let one = append(&tx, file("BUILD.bazel", HOST_BUILD));
        let done = append(&one, file("constraints.bzl", HOST_CONSTRAINTS));
        assert_eq!(verify_realization(&realize(&done), &done), Ok(()));
        let missing = materialization(done.realize_for_seal(2).unwrap());
        assert!(verify_realization(&missing, &done).is_err());
        let mut marker = file("REPO.bazel", b"");
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut marker {
            *mode = 0o644;
        }
        assert!(verify_batch(&batch(&done, marker.clone(), vec![]), &done).is_err());
        let authored = append(&done, marker);
        assert_eq!(
            authored.realize_for_seal(3).unwrap().source_identity(),
            done.realize_successful_repository_for_seal(2)
                .unwrap()
                .source_identity()
        );
        assert!(verify_realization(&realize(&authored), &authored).is_err());
    }

    #[test]
    fn locked_hub_checks_whole_file_tail_and_actual_progress() {
        let tx = initial();
        let first = file("defs.bzl", "é".as_bytes());
        let second = file("pkg/BUILD.bazel", b"alias");
        let last = file("WORKSPACE.bazel", TRAILER);
        let all = batch(&tx, first.clone(), vec![second.clone(), last.clone()]);
        assert_eq!(verify_batch(&all, &tx), Ok(3));
        let foreign = RepositoryWorkspaceTranscript::new(tx.reservation().clone(), 0o700).unwrap();
        assert!(verify_batch(&all, &foreign).is_err());
        let mixed = all.try_union(&realize(&tx)).unwrap();
        assert!(verify_batch(&mixed, &tx).is_err());
        assert!(verify_batch(&batch(&tx, file("defs.bzl", &[0xe9]), vec![]), &tx).is_err());
        let mut wrong_mode = second.clone();
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut wrong_mode {
            *mode = 0o644;
        }
        for tail in [
            vec![wrong_mode],
            vec![last.clone(), second.clone()],
            vec![second.clone(), file("WORKSPACE.bazel", b"wrong")],
        ] {
            assert!(verify_batch(&batch(&tx, first.clone(), tail), &tx).is_err());
        }
        let one = append(&tx, first);
        assert!(verify_batch(&all, &one).is_err());
        assert_eq!(verify_batch(&batch(&one, second, vec![last]), &one), Ok(2));
    }

    #[test]
    fn locked_hub_requires_full_realization_and_canonical_workspace_trailer() {
        let one = append(&initial(), file("defs.bzl", "é".as_bytes()));
        let two = append(&one, file("pkg/BUILD.bazel", b"alias"));
        assert!(verify_realization(&realize(&two), &two).is_err());
        let wrong = append(
            &two,
            file("WORKSPACE.bazel", br#"workspace(name = "slug_crates")"#),
        );
        assert!(verify_realization(&realize(&wrong), &wrong).is_err());
        let done = append(&two, file("WORKSPACE.bazel", TRAILER));
        let need = realize(&done);
        assert_eq!(verify_realization(&need, &done), Ok(()));
        assert!(verify_realization(&need, &wrong).is_err());
        let extra = append(&done, file("stray", b"not in manifest"));
        assert!(verify_realization(&realize(&extra), &extra).is_err());
    }
}
