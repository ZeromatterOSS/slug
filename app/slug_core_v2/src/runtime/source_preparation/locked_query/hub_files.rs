//! The nonempty contents branch of rules_rust 0.73.0
//! crate_universe/private/crates_vendor.bzl:722–750.
use std::sync::Arc;

use slug_bzlmod_v2::OverrideAttributeKey as Key;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryWorkspaceMode;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceResult;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
use slug_bzlmod_v2::SourcePreparationNeeds;
use starlark_map::small_map::SmallMap;

type Contents = SmallMap<Key, Value>;
type Check<T> = Result<T, &'static str>;
const HUB: &str = "rules_rust++crate+slug_crates";
const TRAILER: &[u8] = br#"workspace(name = "rules_rust++crate+slug_crates")"#;

// The reservation was matched to the locked certificate before issue. Reuse
// its ordered, already decoded Starlark strings, including non-ASCII content.
fn contents(transcript: &RepositoryWorkspaceTranscript) -> Check<&Contents> {
    let reservation = transcript.reservation();
    let spec = reservation.expected_repo_spec();
    match spec.attributes.get("contents") {
        Some(Value::Map(files))
            if reservation.repository().as_str() == HUB
                && spec.attributes.len() == 1
                && !files.is_empty() =>
        {
            Ok(files)
        }
        _ => Err("invalid_hub_contents"),
    }
}

fn verify_file<'a>(
    files: &'a Contents,
    index: usize,
    operation: &RepositoryWorkspaceOperation,
) -> Check<(&'a str, &'a [u8])> {
    let (name, bytes) = match files.get_index(index) {
        Some((Key::String(path), Value::String(text))) => (path.as_str(), text.as_bytes()),
        None if index == files.len() => ("WORKSPACE.bazel", TRAILER),
        _ => return Err("unexpected_hub_file_index"),
    };
    match operation {
        RepositoryWorkspaceOperation::File {
            path,
            body,
            mode: 0o755,
        } if path.as_str() == name && body.equals_slice(bytes) => Ok((name, bytes)),
        _ => Err("unexpected_hub_write"),
    }
}

pub(in crate::runtime::dice) fn verify_batch(
    need: &SourcePreparationNeeds,
    transcript: &RepositoryWorkspaceTranscript,
) -> Check<usize> {
    let operations = need.workspace_operations();
    let demand = operations.values().next().ok_or("missing_hub_write")?;
    if operations.len() != 1
        || *need != SourcePreparationNeeds::repository_workspace_operation(demand.clone())
        || !demand.selected_entries().is_empty()
        || !demand.declared_sources().is_empty()
    {
        return Err("mixed_hub_write");
    }
    let request = demand.request();
    if !transcript.is_exact_next_request(request) {
        return Err("foreign_hub_predecessor");
    }
    let files = contents(transcript)?;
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
    let request = requests.values().next().ok_or("missing_hub_realization")?;
    let RepositoryMaterializationKind::GeneralWorkspace(realization) = &request.kind else {
        return Err("wrong_hub_realization");
    };
    if requests.len() != 1
        || *need != SourcePreparationNeeds::repository(request.as_ref().clone())
        || request.validate_general_workspace_binding().is_err()
        || realization.created_repo_boundary().is_some()
        || !Arc::ptr_eq(realization.reservation(), transcript.reservation())
        || !Arc::ptr_eq(realization.transcript().initial(), transcript.initial())
        || !std::ptr::eq(realization.transcript().records(), transcript.records())
        || realization.transcript() != transcript
    {
        return Err("foreign_hub_realization");
    }
    let files = contents(transcript)?;
    let state = realization.final_state();
    let [root] = transcript.initial().entries() else {
        return Err("unexpected_hub_root");
    };
    if transcript.records().len() != files.len() + 1
        || state.mode() != RepositoryWorkspaceMode::Archive
        || !state.source_bindings().is_empty()
        || state.entry("") != Some(root)
    {
        return Err("incomplete_hub_realization");
    }
    let mut entries = 1;
    for (index, record) in transcript.records().iter().enumerate() {
        let (path, bytes) = verify_file(files, index, record.request().operation())?;
        let entry = state.entry(path).ok_or("missing_hub_file")?;
        if !matches!(record.result(), RepositoryWorkspaceResult::Unit)
            || entry.mode() != 0o755
            || !matches!(entry.node(), RepositoryWorkspaceNode::File(body) if body.equals_slice(bytes))
        {
            return Err("changed_hub_file");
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
        return Err("extra_hub_entries");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::RepositoryMaterializationRequest;
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::RepositoryWorkspaceEntry;
    use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
    use slug_bzlmod_v2::RepositoryWorkspaceReservation;
    use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
    use slug_identity_v2::CanonicalLabel;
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
        let reservation = RepositoryWorkspaceReservation::new(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            crate::runtime::dice::physical_root_owner_for_test(),
            CanonicalRepoName::new(HUB).unwrap(),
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
        let reservation = tx.reservation();
        let realization = tx
            .realize_successful_repository_for_seal(tx.records().len())
            .unwrap();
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
