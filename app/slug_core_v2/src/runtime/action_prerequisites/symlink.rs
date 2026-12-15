//! Artifact-target aliases retain one exact dependency; unresolved paths are separate.

use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::SymlinkSpec;
use slug_build_api_v2::SymlinkTarget;

use super::*;

/// The extra declared output needed when a selected artifact alias is published.
/// Source backings use a separate physical staging lane.
pub(in crate::runtime) fn publication_backing(
    action: &ConfiguredAction,
) -> Result<Option<(&AnalysisArtifact, &ActionOutput)>, Arc<str>> {
    let Some(spec) = action.symlink_spec() else {
        return Ok(None);
    };
    let artifact = target(action, spec)?;
    Ok(match artifact {
        AnalysisArtifact::Derived { output, .. } => Some((artifact, output)),
        _ => None,
    })
}

pub(in crate::runtime) fn target<'a>(
    action: &ConfiguredAction,
    spec: &'a SymlinkSpec,
) -> Result<&'a AnalysisArtifact, Arc<str>> {
    if !cfg!(all(target_os = "linux", target_env = "gnu")) {
        return Err("artifact symlinks require Linux GNU".into());
    }
    if spec.output().kind() != ActionOutputKind::File || action.outputs() != [spec.output().clone()]
    {
        return Err("artifact symlink must declare exactly one regular File output".into());
    }
    for path in std::iter::once(spec.output()).chain(derived_target(spec)) {
        if !path.has_canonical_symlink_path() {
            return Err("noncanonical artifact symlink path".into());
        }
    }
    if action
        .context()
        .owner()
        .configuration()
        .slug_configuration()
        .is_none()
    {
        return Err("artifact symlink requires structural configuration".into());
    }
    match spec.target() {
        SymlinkTarget::Artifact {
            input,
            use_exec_root_for_source: false,
            ..
        } if match input {
            AnalysisArtifact::Source(_) => true,
            AnalysisArtifact::WorkspaceStatus(_) => false,
            AnalysisArtifact::Derived { output, .. } => output.kind() == ActionOutputKind::File,
        } =>
        {
            Ok(input)
        }
        _ => Err("unsupported artifact symlink target or source-root policy".into()),
    }
}

pub(in crate::runtime) fn path_validation_visits(spec: &SymlinkSpec) -> usize {
    1 + usize::from(derived_target(spec).is_some())
}

fn derived_target(spec: &SymlinkSpec) -> Option<&ActionOutput> {
    match spec.target() {
        SymlinkTarget::Artifact {
            input: AnalysisArtifact::Derived { output, .. },
            ..
        } => Some(output),
        _ => None,
    }
}
