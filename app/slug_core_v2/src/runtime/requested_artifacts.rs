//! Ordinary top-level artifact selection from producer-owned configured providers.

use std::sync::Arc;

use allocative::Allocative;
use slug_analysis_v2::ConfiguredNodeKey;
use slug_analysis_v2::ConfiguredNodeKind;
use slug_analysis_v2::ConfiguredNodeResult;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::ProviderCollection;
use starlark_map::small_map::SmallMap;

use super::BuildCommandEvaluation;
use super::BuildRequestedTarget;
use super::BuildTargetCompletion;

// OutputGroupInfo.determineOutputGroups returns a sorted set. Ordinary builds
// enable validations and do not enable the experimental validation aspect.
const ORDINARY_GROUPS: [&str; 4] = [
    "_hidden_top_level_INTERNAL_",
    "_validation",
    "default",
    "temp_files_INTERNAL_",
];

/// Immutable metadata selected from a build evaluation. This view neither
/// plans producers nor authorizes source reads, execution, or publication.
#[derive(Debug, Eq, PartialEq, Allocative)]
pub struct RequestedArtifacts {
    targets: Vec<RequestedTargetArtifacts>,
    artifacts: Vec<AnalysisArtifact>,
}

#[derive(Debug, Eq, PartialEq, Allocative)]
pub struct RequestedTargetArtifacts {
    pattern: Arc<str>,
    analysis: Arc<ConfiguredNodeResult>,
    groups: Vec<RequestedOutputGroup>,
}

#[derive(Debug, Eq, PartialEq, Allocative)]
pub struct RequestedOutputGroup {
    name: &'static str,
    artifact_indices: Vec<usize>,
}

impl RequestedArtifacts {
    /// Requested targets in command order, including repeated requests.
    pub fn targets(&self) -> &[RequestedTargetArtifacts] {
        &self.targets
    }

    /// Structurally distinct artifacts in first request/group occurrence order.
    pub fn artifacts(&self) -> &[AnalysisArtifact] {
        &self.artifacts
    }
}

impl RequestedTargetArtifacts {
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    pub fn requested_target(&self) -> &ConfiguredNodeKey {
        self.analysis.key()
    }

    pub fn actual_target(&self) -> &ConfiguredNodeKey {
        self.analysis.actual_target()
    }

    /// Nonempty groups in ordinary output-group order.
    pub fn groups(&self) -> &[RequestedOutputGroup] {
        &self.groups
    }
}

impl RequestedOutputGroup {
    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn is_important(&self) -> bool {
        !self.name.starts_with('_')
    }

    /// Membership in RequestedArtifacts::artifacts(), in stable depset order.
    pub fn artifact_indices(&self) -> &[usize] {
        &self.artifact_indices
    }
}

impl BuildCommandEvaluation {
    /// Select the complete ordinary build output groups of every admitted root.
    /// Loading-only results are not empty analyzed targets. Unsupported artifact
    /// kinds remain selected: the later execution planner must admit or reject
    /// them explicitly, rather than silently dropping hidden requirements.
    pub fn requested_artifacts(&self) -> Result<RequestedArtifacts, Arc<str>> {
        let mut artifacts = SmallMap::new();
        let mut targets = Vec::with_capacity(self.targets.len());
        for target in &*self.targets {
            let analysis = requested_analysis(target)
                .ok_or_else(|| {
                    Arc::from(format!(
                        "requested artifact selection is unsupported for unactivated target {}",
                        target.pattern
                    ))
                })?;
            targets.push(RequestedTargetArtifacts {
                pattern: target.pattern.clone(),
                analysis: analysis.clone(),
                groups: select_groups(analysis.providers(), &mut artifacts)?,
            });
        }
        Ok(RequestedArtifacts {
            targets,
            artifacts: artifacts
                .into_iter()
                .map(|(artifact, _)| artifact)
                .collect(),
        })
    }

    /// The protected receipt needs membership only. Borrow the same group
    /// children without constructing the ordered union used by Build.
    pub(in crate::runtime) fn requested_group_inputs_for_receipt(
        &self,
    ) -> Option<impl Iterator<Item = &AnalysisDepset>> {
        let [target] = self.targets.as_ref() else {
            return None;
        };
        let providers = requested_analysis(target)?.providers();
        Some(
            ORDINARY_GROUPS
                .into_iter()
                .flat_map(move |name| ordinary_group_inputs(providers, name).into_iter().flatten()),
        )
    }
}

fn requested_analysis(target: &BuildRequestedTarget) -> Option<&Arc<ConfiguredNodeResult>> {
    target
        .analysis
        .as_ref()
        .filter(|_| target.completion != BuildTargetCompletion::LoadedOnly)
        .filter(|analysis| {
            matches!(
                analysis.kind(),
                ConfiguredNodeKind::Rule
                    | ConfiguredNodeKind::SourceFile
                    | ConfiguredNodeKind::GeneratedFile
                    | ConfiguredNodeKind::Alias
            )
        })
}

fn ordinary_group_inputs<'a>(
    providers: &'a ProviderCollection,
    name: &str,
) -> [Option<&'a AnalysisDepset>; 2] {
    [
        providers
            .default_info()
            .filter(|_| name == "default")
            .map(|info| info.files()),
        providers
            .output_group_info()
            .and_then(|info| info.groups().get(name)),
    ]
}

fn select_groups(
    providers: &ProviderCollection,
    artifacts: &mut SmallMap<AnalysisArtifact, usize>,
) -> Result<Vec<RequestedOutputGroup>, Arc<str>> {
    let mut groups = Vec::new();
    for name in ORDINARY_GROUPS {
        let mut children = Vec::with_capacity(2);
        children.extend(
            ordinary_group_inputs(providers, name)
                .into_iter()
                .flatten()
                .cloned(),
        );
        // Keep the retained children intact. Flatten only this command view,
        // after the same stable union used by TopLevelArtifactHelper.
        let files = AnalysisDepset::new(DepsetOrder::Default, Vec::new(), children)
            .map_err(|error| Arc::from(error.to_string()))?;
        if files.is_empty() {
            continue;
        }
        let mut artifact_indices = Vec::new();
        for value in files.to_list() {
            let AnalysisValueKind::Artifact(artifact) = value.kind() else {
                unreachable!("checked file/output-group providers contain only artifacts")
            };
            let next = artifacts.len();
            artifact_indices.push(*artifacts.entry(artifact.clone()).or_insert(next));
        }
        groups.push(RequestedOutputGroup {
            name,
            artifact_indices,
        });
    }
    Ok(groups)
}

#[cfg(test)]
#[path = "requested_artifacts/tests.rs"]
mod tests;
#[cfg(test)]
#[path = "requested_artifacts/unit_tests.rs"]
mod unit_tests;
