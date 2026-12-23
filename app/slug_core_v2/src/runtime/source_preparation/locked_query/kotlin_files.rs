//! rules_kotlin 1.9.6 compiler.bzl:18–64,108–123. The 1.9.23 compiler
//! selects the 1.9 capabilities file. Only the BUILD template substitutes text.
use std::path::Path;

use slug_bzlmod_v2::RepositorySourceSnapshotKind;
use slug_bzlmod_v2::RepositorySourceSnapshotNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
use slug_workspace_v2::PathObservationNamespace;

use super::*;

pub(in crate::runtime::dice) const KOTLIN_REPO: &str =
    "rules_kotlin++rules_kotlin_extensions+com_github_jetbrains_kotlin";
const WORKSPACE: &[u8] =
    br#"workspace(name = "rules_kotlin++rules_kotlin_extensions+com_github_jetbrains_kotlin")"#;
const MODULE: (&str, &str) = ("rules_kotlin", "1.9.6");
const COMPILER_BZL: &str = "@@rules_kotlin+//src/main/starlark/core/repositories:compiler.bzl";
const GIT: &str = "com_github_jetbrains_kotlin_git";

pub(in crate::runtime::dice) fn verify_kotlin_spec(spec: &RepoSpec) -> Check<()> {
    let attrs = &spec.attributes;
    if spec.rule_id.bzl_file != CanonicalLabel::parse(COMPILER_BZL).unwrap()
        || spec.rule_id.rule_name != "kotlin_capabilities_repository"
        || attrs.len() != 2
        || !matches!(attrs.get("git_repository_name"), Some(Value::String(s)) if s == GIT)
        || !matches!(attrs.get("compiler_version"), Some(Value::String(s)) if s == "1.9.23")
    {
        return Err("invalid_kotlin_capabilities_spec");
    }
    Ok(())
}

struct Pin {
    len: usize,
    sha: [u8; 32],
}

impl Pin {
    fn body(&self, body: &RepositoryWorkspaceBody) -> bool {
        if body.len() != self.len {
            return false;
        }
        let mut hash = Sha256::new();
        body.for_each_chunk(&mut |chunk| hash.update(chunk));
        <[u8; 32]>::from(hash.finalize()) == self.sha
    }
}

struct Template {
    source: &'static str,
    output: &'static str,
    input: Pin,
    substituted: Option<Pin>,
}

pub(in crate::runtime::dice) const KOTLIN_TEMPLATES: [&str; 3] = [
    "src/main/starlark/core/repositories/BUILD.kotlin_capabilities.bazel",
    "src/main/starlark/core/repositories/kotlin/artifacts.bzl",
    "src/main/starlark/core/repositories/kotlin/capabilities_1.9.bzl.com_github_jetbrains_kotlin.bazel",
];

const TEMPLATES: [Template; 3] = [
    Template {
        source: KOTLIN_TEMPLATES[0],
        output: "BUILD.bazel",
        input: Pin {
            len: 1_056,
            sha: [
                0x09, 0x73, 0x0b, 0xd3, 0x80, 0x81, 0x7f, 0xc0, 0xe0, 0x49, 0x00, 0x34, 0xc6, 0x9a,
                0xac, 0x46, 0x59, 0x3e, 0xd2, 0x82, 0x9b, 0x95, 0x41, 0xbc, 0xeb, 0xc9, 0x7f, 0xc3,
                0xb3, 0x83, 0x0a, 0x48,
            ],
        },
        substituted: Some(Pin {
            len: 1_098,
            sha: [
                0x8d, 0xdf, 0x27, 0xbc, 0x68, 0x50, 0x90, 0x9d, 0x9c, 0x39, 0x01, 0x62, 0xd5, 0x70,
                0x82, 0x53, 0x3f, 0x48, 0xac, 0x2b, 0x16, 0x35, 0xfd, 0x16, 0x88, 0x32, 0x5e, 0x1d,
                0x6f, 0x5d, 0xf3, 0x6e,
            ],
        }),
    },
    Template {
        source: KOTLIN_TEMPLATES[1],
        output: "artifacts.bzl",
        input: Pin {
            len: 4_812,
            sha: [
                0xf4, 0x24, 0xd3, 0x6c, 0x62, 0xbe, 0x9a, 0x40, 0x78, 0xb4, 0xb7, 0x63, 0x19, 0xf5,
                0x49, 0x9d, 0x80, 0x64, 0x77, 0xc0, 0x47, 0x44, 0x39, 0xc7, 0xf4, 0x5a, 0x10, 0x38,
                0x11, 0xda, 0xd0, 0xdf,
            ],
        },
        substituted: None,
    },
    Template {
        source: KOTLIN_TEMPLATES[2],
        output: "capabilities.bzl",
        input: Pin {
            len: 4_270,
            sha: [
                0xdb, 0x2f, 0xa0, 0xf7, 0x61, 0xcb, 0xee, 0x35, 0x15, 0xd9, 0x17, 0x3e, 0xbc, 0xbd,
                0x1e, 0x6c, 0x7c, 0x4d, 0xef, 0x8e, 0xea, 0xe0, 0xa1, 0x74, 0x79, 0x6a, 0xae, 0xba,
                0xe8, 0xc0, 0x2b, 0xae,
            ],
        },
        substituted: None,
    },
];

pub(in crate::runtime::dice) fn verify_kotlin_source(index: usize, bytes: &[u8]) -> Check<()> {
    let pin = &TEMPLATES
        .get(index)
        .ok_or("unexpected_kotlin_source_index")?
        .input;
    if bytes.len() != pin.len || <[u8; 32]>::from(Sha256::digest(bytes)) != pin.sha {
        return Err("changed_kotlin_template");
    }
    Ok(())
}

// The writer authenticates the issued snapshot and its matching FileBytes
// observation. Bind each singleton operation to that snapshot's exact leaf.
pub(super) fn verify_declaration(demand: &RepositoryWorkspaceOperationDemand) -> Check<()> {
    if !demand.file_tail().is_empty() || !demand.selected_entries().is_empty() {
        return Err("mixed_kotlin_write");
    }
    let request = demand.request();
    let Some(index) = request.index().checked_sub(1) else {
        return match request.operation() {
            RepositoryWorkspaceOperation::File { .. } if demand.declared_sources().is_empty() => {
                Ok(())
            }
            _ => Err("expected_kotlin_workspace"),
        };
    };
    let row = TEMPLATES
        .get(index)
        .ok_or("unexpected_kotlin_template_index")?;
    let [state] = demand.declared_sources() else {
        return Err("expected_one_kotlin_source");
    };
    let RepositoryWorkspaceOperation::Template { source, .. } = request.operation() else {
        return Err("expected_kotlin_template");
    };
    let reservation = state.reservation();
    let snapshot = reservation.request();
    if snapshot.repository().as_str() != "rules_kotlin+"
        || snapshot.kind() != RepositorySourceSnapshotKind::Immutable
        || snapshot.selected_identity() != Some(MODULE)
        || snapshot.module_metadata() != Some(MODULE)
        || source.namespace() != PathObservationNamespace::Materialization(reservation.instance())
        || source
            .path()
            .as_path()
            .strip_prefix(reservation.display_root().as_path())
            .ok()
            != Some(Path::new(row.source))
        || !matches!(state.entry(row.source).map(|entry| entry.node()),
            Some(RepositorySourceSnapshotNode::File(digest))
                if digest.size_bytes() == row.input.len as u64 && *digest.sha256() == row.input.sha)
    {
        return Err("foreign_kotlin_template_source");
    }
    Ok(())
}

impl Template {
    fn verify<'a>(
        &self,
        operation: &'a RepositoryWorkspaceOperation,
    ) -> Check<(&'a str, &'a RepositoryWorkspaceBody)> {
        let RepositoryWorkspaceOperation::Template {
            path,
            body,
            mode: 0o644,
            source,
            source_body,
            substitutions,
        } = operation
        else {
            return Err("expected_kotlin_template");
        };
        if path.as_str() != self.output
            || !matches!(
                source.namespace(),
                PathObservationNamespace::Materialization(_)
            )
            || !source.path().as_path().ends_with(self.source)
            || !self.input.body(source_body)
            || match &self.substituted {
                Some(output) => {
                    substitutions.len() != 1
                        || substitutions.get("$git_repo$").map(|s| s.as_str()) != Some(GIT)
                        || !output.body(body)
                }
                None => !substitutions.is_empty() || body != source_body,
            }
        {
            return Err("unexpected_kotlin_template");
        }
        Ok((path.as_str(), body))
    }
}

pub(super) fn verify(
    index: usize,
    operation: &RepositoryWorkspaceOperation,
) -> Check<(&str, &RepositoryWorkspaceBody)> {
    if index == 0 {
        return match operation {
            RepositoryWorkspaceOperation::File {
                path,
                body,
                mode: 0o755,
            } if path.as_str() == "WORKSPACE" && body.equals_slice(WORKSPACE) => {
                Ok((path.as_str(), body))
            }
            _ => Err("expected_kotlin_workspace"),
        };
    }
    TEMPLATES
        .get(index - 1)
        .ok_or("unexpected_kotlin_template_index")?
        .verify(operation)
}

#[cfg(test)]
mod tests {
    use compact_str::CompactString;
    use slug_bzlmod_v2::HostRepositoryLabelPathValue;
    use slug_bzlmod_v2::RepoRuleId;
    use slug_workspace_v2::NormalizedAbsolutePath;
    use slug_workspace_v2::PathObservationInstanceId;

    use super::super::tests::append;
    use super::super::tests::batch;
    use super::super::tests::file;
    use super::super::tests::realize;
    use super::super::tests::transcript_at;
    use super::*;

    fn source(path: &str) -> HostRepositoryLabelPathValue {
        HostRepositoryLabelPathValue::new(
            NormalizedAbsolutePath::new(format!("/external/snapshot/{path}")).unwrap(),
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(2)),
        )
        .unwrap()
    }

    // Exercise the same body checks without embedding the archived templates.
    fn sample(index: usize) -> (Template, RepositoryWorkspaceOperation) {
        let pin = |bytes: &[u8]| Pin {
            len: bytes.len(),
            sha: Sha256::digest(bytes).into(),
        };
        let mut substitutions = SmallMap::new();
        let (input, output) = if index == 0 {
            substitutions.insert("$git_repo$".into(), GIT.into());
            ("$git_repo$", GIT)
        } else {
            ("literal", "literal")
        };
        let row = &TEMPLATES[index];
        let op = RepositoryWorkspaceOperation::Template {
            path: row.output.into(),
            mode: 0o644,
            source: source(row.source),
            source_body: input.as_bytes().to_vec().into(),
            body: output.as_bytes().to_vec().into(),
            substitutions,
        };
        (
            Template {
                input: pin(input.as_bytes()),
                substituted: row.substituted.as_ref().map(|_| pin(output.as_bytes())),
                source: row.source,
                output: row.output,
            },
            op,
        )
    }

    #[test]
    fn locked_kotlin_workspace_precedes_unbatched_templates() {
        let spec = RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(COMPILER_BZL).unwrap(),
                rule_name: "kotlin_capabilities_repository".into(),
            },
            attributes: Arc::new(SmallMap::from_iter([
                (
                    CompactString::new("git_repository_name"),
                    Value::String(GIT.into()),
                ),
                (
                    CompactString::new("compiler_version"),
                    Value::String("1.9.23".into()),
                ),
            ])),
        };
        let tx = transcript_at(KOTLIN_REPO, spec, 1);
        let mut op = file("WORKSPACE", WORKSPACE);
        let first = batch(&tx, op.clone(), vec![]);
        assert_eq!(verify_batch(&first, &tx), Ok(1));
        assert_eq!(
            verify_batch(&batch(&tx, op.clone(), vec![file("BUILD.bazel", b"")]), &tx),
            Err("mixed_kotlin_write")
        );
        let next = append(&tx, op.clone());
        assert_eq!(
            verify_batch(&first, &next),
            Err("foreign_generated_predecessor")
        );
        assert!(verify_realization(&realize(&next), &next).is_err());
        let (_, template) = sample(0);
        assert_eq!(
            verify_batch(&batch(&next, template, vec![]), &next),
            Err("expected_one_kotlin_source")
        );
        assert!(verify(1, &op).is_err());
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut op {
            *mode = 0o644;
        }
        assert!(verify(0, &op).is_err());
        assert!(verify(0, &file("WORKSPACE", &[WORKSPACE, b"\n"].concat())).is_err());
    }

    #[test]
    fn locked_kotlin_templates_bind_source_substitutions_and_mode() {
        for (i, row) in TEMPLATES.iter().enumerate() {
            let (test, op) = sample(i);
            assert!(test.verify(&op).is_ok());
            assert!(verify(i + 1, &op).is_err());
            assert!(verify_kotlin_source(i, &vec![0; row.input.len]).is_err());
            for mutation in ["mode", "output", "source", "input", "body", "extra", "git"] {
                let mut changed = op.clone();
                let RepositoryWorkspaceOperation::Template {
                    path,
                    mode,
                    source: label,
                    source_body,
                    body,
                    substitutions,
                } = &mut changed
                else {
                    unreachable!()
                };
                match mutation {
                    "mode" => *mode = 0o755,
                    "output" => *path = TEMPLATES[(i + 1) % 3].output.into(),
                    "source" => *label = source(KOTLIN_TEMPLATES[(i + 1) % 3]),
                    "input" => *source_body = vec![0; source_body.len()].into(),
                    "body" => *body = vec![0; body.len()].into(),
                    "extra" => {
                        substitutions.insert("unused".into(), GIT.into());
                    }
                    "git" => {
                        substitutions.insert("$git_repo$".into(), "other".into());
                    }
                    _ => unreachable!(),
                }
                assert!(test.verify(&changed).is_err(), "{i} {mutation}");
            }
        }
        assert!(verify_kotlin_source(3, b"").is_err());
        assert!(verify(4, &sample(2).1).is_err());
    }
}
