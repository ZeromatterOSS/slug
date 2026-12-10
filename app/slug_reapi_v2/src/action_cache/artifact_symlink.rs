//! Wire result validation for an independently prepared artifact alias.

use crate::proto;

// Linux worker paths and link arguments must fit, including the terminating NUL.
const MAX_WORKER_PATH_BYTES: usize = 4096;
const MAX_WORKER_COMPONENTS: usize = 256;
const MAX_WORKER_COMPONENT_BYTES: usize = 255;

/// The actual modern wire record, retained only for the typed alias lane.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VerifiedArtifactSymlink(proto::OutputSymlink);

impl VerifiedArtifactSymlink {
    pub(crate) fn path(&self) -> &str {
        &self.0.path
    }

    pub(crate) fn target(&self) -> &str {
        &self.0.target
    }

    pub(crate) fn as_proto(&self) -> &proto::OutputSymlink {
        &self.0
    }
}

fn ordinary_component(component: &str) -> bool {
    !component.is_empty()
        && component.len() <= MAX_WORKER_COMPONENT_BYTES
        && !matches!(component, "." | "..")
        && !component.contains(['\\', '\0'])
}

pub(crate) fn valid_worker_path(path: &str) -> bool {
    path.len() < MAX_WORKER_PATH_BYTES
        && path.split('/').count() <= MAX_WORKER_COMPONENTS
        && path.split('/').all(ordinary_component)
}

fn valid_expected_link(path: &str, target: &str) -> bool {
    if !valid_worker_path(path) || target.len() >= MAX_WORKER_PATH_BYTES {
        return false;
    }
    let parent_depth = path.split('/').count() - 1;
    let ascents = target.split('/').take_while(|part| *part == "..").count();
    let target_tail = target.split('/').skip(ascents);
    if ascents > parent_depth
        || target_tail.clone().next().is_none()
        || !target_tail.clone().all(ordinary_component)
    {
        return false;
    }
    !path
        .split('/')
        .take(parent_depth - ascents)
        .chain(target_tail)
        .eq(path.split('/'))
}

#[allow(deprecated)]
pub(crate) fn validate_artifact_symlink_result(
    result: &proto::ActionResult,
    expected_path: &str,
    expected_target: &str,
) -> Result<VerifiedArtifactSymlink, &'static str> {
    if !valid_expected_link(expected_path, expected_target) {
        return Err("invalid expected REAPI artifact symlink path or target");
    }
    if result.exit_code != 0
        || !result.output_files.is_empty()
        || !result.output_directories.is_empty()
        || !result.output_directory_symlinks.is_empty()
    {
        return Err("incompatible REAPI artifact symlink result");
    }
    let [link] = result.output_symlinks.as_slice() else {
        return Err("REAPI artifact symlink result requires one modern output link");
    };
    if link.node_properties.is_some() {
        return Err("REAPI artifact symlink carries unexpected node properties");
    }
    if link.path != expected_path || link.target != expected_target {
        return Err("REAPI artifact symlink differs from its expected path or target");
    }
    // NativeLink 1.7.1 also emits the deprecated file link for this modern record.
    match result.output_file_symlinks.as_slice() {
        [] => {}
        [mirror] if mirror == link => {}
        _ => return Err("ambiguous REAPI artifact symlink file mirror"),
    }
    Ok(VerifiedArtifactSymlink(link.clone()))
}

#[cfg(test)]
#[allow(deprecated)]
mod tests {
    use prost::Message;

    use super::*;

    const PATH: &str = "bazel-out/config/bin/pkg/link";
    const TARGET: &str = "../../../../tools/actual";

    fn accepted() -> proto::ActionResult {
        let link = proto::OutputSymlink {
            path: PATH.into(),
            target: TARGET.into(),
            node_properties: None,
        };
        proto::ActionResult {
            output_symlinks: vec![link.clone()],
            output_file_symlinks: vec![link],
            execution_metadata: Some(Default::default()),
            ..Default::default()
        }
    }

    #[test]
    fn artifact_link_result_retains_the_modern_record_with_or_without_file_mirror() {
        let mut result = accepted();
        for _ in 0..2 {
            let proof = validate_artifact_symlink_result(&result, PATH, TARGET).unwrap();
            assert_eq!(proof.path(), PATH);
            assert_eq!(proof.target(), TARGET);
            assert_eq!(
                proof.as_proto().encode_to_vec(),
                result.output_symlinks[0].encode_to_vec()
            );
            result.output_file_symlinks.clear();
        }
    }

    #[test]
    fn artifact_link_result_refuses_nonexclusive_or_changed_wire_records() {
        let mutations: &[fn(&mut proto::ActionResult)] = &[
            |r| r.exit_code = 1,
            |r| r.output_files.push(Default::default()),
            |r| r.output_directories.push(Default::default()),
            |r| {
                r.output_directory_symlinks
                    .push(r.output_symlinks[0].clone())
            },
            |r| r.output_symlinks.clear(),
            |r| r.output_symlinks.push(r.output_symlinks[0].clone()),
            |r| r.output_symlinks[0].path.push_str(".other"),
            |r| r.output_symlinks[0].target.insert_str(0, "./"),
            |r| r.output_symlinks[0].node_properties = Some(Default::default()),
            |r| r.output_file_symlinks[0].target.push_str(".other"),
            |r| r.output_file_symlinks[0].node_properties = Some(Default::default()),
            |r| {
                r.output_file_symlinks
                    .push(r.output_file_symlinks[0].clone())
            },
        ];
        for (index, mutate) in mutations.iter().enumerate() {
            let mut result = accepted();
            mutate(&mut result);
            assert!(
                validate_artifact_symlink_result(&result, PATH, TARGET).is_err(),
                "accepted incompatible result {index}"
            );
        }
    }

    #[test]
    fn artifact_link_result_requires_a_bounded_contained_relative_expectation() {
        let long_target = "a".repeat(MAX_WORKER_PATH_BYTES);
        for target in [
            "",
            "/tools/actual",
            "../../../../../tools/actual",
            "tools/../actual",
            "tools//actual",
            "link",
            long_target.as_str(),
        ] {
            let mut result = accepted();
            result.output_file_symlinks.clear();
            result.output_symlinks[0].target = target.into();
            assert!(validate_artifact_symlink_result(&result, PATH, target).is_err());
        }
    }
}
