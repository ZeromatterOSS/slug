//! Observed, metadata-only preparation of retained runfiles manifest inputs.

use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::RunfilesLayout;
use slug_build_api_v2::RunfilesSupport;
use slug_build_api_v2::RunfilesSupportActionSpec;

use super::source_staging::checked_build_frontier;
use super::source_staging::observe_declared_sources;
use super::*;
use crate::runtime::ObservedSourceArtifactInput;
use crate::runtime::SourceArtifactInput;
use crate::runtime::repository_io::NativeSourceGenerations;

#[path = "runfiles_manifest/aquery.rs"]
mod aquery;
#[path = "runfiles_manifest/paths.rs"]
pub(super) mod paths;
pub use aquery::PreparedAqueryText;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct RunfilesManifestPreparationKey {
    build: BuildCommandRootKey,
    owner: ConfiguredTargetKey,
}

/// Pure DICE metadata. Native filesystem lifetime owners never enter this value.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
struct RunfilesManifestInputs {
    evaluation: Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
    owner: usize,
    mapping_action: usize,
    sources: Arc<[Arc<ObservedSourceArtifactInput>]>,
    observations: PathObservationEpoch,
    certificate: SourceCertificate,
}

impl RunfilesManifestInputs {
    fn evaluation(&self) -> &BuildCommandEvaluation {
        self.evaluation.as_ref().as_ref().unwrap()
    }

    fn mapping_spec(&self) -> &RunfilesSupportActionSpec {
        self.evaluation().action_closure.owners()[self.owner].actions()[self.mapping_action]
            .runfiles_support_spec()
            .unwrap()
    }

    fn support(&self) -> &RunfilesSupport {
        self.mapping_spec().support()
    }

    fn sources(&self) -> impl ExactSizeIterator<Item = &SourceArtifactInput> {
        self.sources
            .iter()
            .map(|source| source.result().as_ref().unwrap())
    }

    fn source_manifest_bytes(&self) -> Result<Vec<u8>, Arc<str>> {
        RunfilesManifestPaths::new(self.evaluation(), self.sources())?
            .source_manifest_bytes(self.support())
    }

    fn repo_mapping_manifest_bytes(&self) -> Result<Vec<u8>, Arc<str>> {
        self.mapping_spec()
            .repo_mapping_manifest_bytes()
            .map_err(error)
    }
}

pub(in crate::runtime) struct RunfilesManifestPaths<'a> {
    workspace: &'a NormalizedAbsolutePath,
    declared: paths::DeclaredOutputs<'a>,
    sources: SmallMap<&'a CanonicalLabel, &'a SourceArtifactInput>,
}

impl<'a> RunfilesManifestPaths<'a> {
    fn new(
        evaluation: &'a BuildCommandEvaluation,
        sources: impl Iterator<Item = &'a SourceArtifactInput>,
    ) -> Result<Self, Arc<str>> {
        Ok(Self {
            workspace: evaluation.workspace(),
            declared: paths::declared_outputs(evaluation.analyses())?,
            sources: sources.map(|source| (source.label(), source)).collect(),
        })
    }

    pub(in crate::runtime) fn source_manifest_bytes(
        &self,
        support: &RunfilesSupport,
    ) -> Result<Vec<u8>, Arc<str>> {
        self.source_manifest_bytes_with_layout(support, |_, _| {})
    }

    /// Lend the layout that produced the accepted bytes. The observer cannot
    /// change the source resolution or the ordinary command result.
    pub(in crate::runtime) fn source_manifest_bytes_with_layout(
        &self,
        support: &RunfilesSupport,
        observe: impl FnOnce(&RunfilesLayout<'_>, &[u8]),
    ) -> Result<Vec<u8>, Arc<str>> {
        let layout = support.layout().map_err(error)?;
        let bytes = layout
            .source_manifest_bytes(|artifact| match artifact {
                AnalysisArtifact::WorkspaceStatus(_) => {
                    Err(error("workspace-status materialization is unsupported"))
                }
                AnalysisArtifact::Source(label) => {
                    let source = self.sources.get(label).ok_or_else(|| {
                        error("runfiles source is absent from prepared observations")
                    })?;
                    paths::absolute_string(source.requested_path().as_path())
                }
                AnalysisArtifact::Derived { .. } => {
                    paths::generated_target(self.workspace, &self.declared, artifact)
                }
            })
            .map_err(error)?;
        observe(&layout, &bytes);
        Ok(bytes)
    }
}

fn runfiles_manifest_sources<'a>(
    evaluation: &BuildCommandEvaluation,
    supports: impl IntoIterator<Item = &'a RunfilesSupport>,
) -> Result<SmallSet<AnalysisArtifact>, Arc<str>> {
    let declared = paths::declared_outputs(evaluation.analyses())?;
    let mut sources = SmallSet::new();
    for support in supports {
        let layout = support.layout().map_err(error)?;
        // Check obscured targets and support manifests as well as printed
        // artifacts. The tree is excluded by layout and checked separately.
        for artifact in layout
            .constituents()
            .iter()
            .chain(std::iter::once(&support.tree))
        {
            match artifact {
                AnalysisArtifact::WorkspaceStatus(_) => {
                    return Err(error("workspace-status materialization is unsupported"));
                }
                AnalysisArtifact::Source(_) => {
                    sources.insert(artifact.clone());
                }
                AnalysisArtifact::Derived { .. } => {
                    paths::generated_target(evaluation.workspace(), &declared, artifact)?;
                }
            }
        }
    }
    Ok(sources)
}

/// Accepted manifest inputs with command-owned native repository lifetimes.
///
/// Held results keep materialized generation roots alive, including after runtime
/// shutdown. This grants neither historical reads nor durable output publication:
/// published runfiles must use backing that survives the final handle's release.
#[derive(Debug, Clone)]
pub struct PreparedRunfilesManifests {
    inputs: Arc<RunfilesManifestInputs>,
    _generations: NativeSourceGenerations,
}

impl PreparedRunfilesManifests {
    pub fn evaluation(&self) -> &BuildCommandEvaluation {
        self.inputs.evaluation()
    }

    pub fn support(&self) -> &RunfilesSupport {
        self.inputs.support()
    }

    pub fn sources(&self) -> impl ExactSizeIterator<Item = &SourceArtifactInput> {
        self.inputs.sources()
    }

    pub fn observations(&self) -> &PathObservationEpoch {
        &self.inputs.observations
    }

    pub fn source_manifest_bytes(&self) -> Result<Vec<u8>, Arc<str>> {
        self.inputs.source_manifest_bytes()
    }

    pub fn repo_mapping_manifest_bytes(&self) -> Result<Vec<u8>, Arc<str>> {
        self.inputs.repo_mapping_manifest_bytes()
    }
}

fn error(value: impl fmt::Display) -> Arc<str> {
    Arc::from(value.to_string())
}

impl RunfilesManifestPreparationKey {
    async fn prepare(
        &self,
        ctx: &mut DiceComputations<'_>,
    ) -> Result<PreparationOutcome<Arc<RunfilesManifestInputs>>, Arc<str>> {
        let root = BuildCommandRootObservationKey::for_source_staging(self.build.clone())
            .ok_or_else(|| {
                error("runfiles manifest preparation requires an observed build root")
            })?;
        let terminal = match ctx.compute(&root).await.map_err(error)? {
            PreparationOutcome::Need(need) => return Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(result) => result.map_err(error)?,
        };
        let mut observations =
            checked_build_frontier(Some(terminal.observations()), terminal.source_certificate())?;
        let evaluation = terminal.result;
        let build = evaluation.as_ref().as_ref().map_err(error)?;
        let owner = build
            .action_closure
            .owners()
            .iter()
            .position(|node| node.configured_target_key() == Some(&self.owner))
            .ok_or_else(|| error("runfiles manifest owner is absent from validated closure"))?;
        let node = &build.action_closure.owners()[owner];
        let mut mappings = node
            .actions()
            .iter()
            .enumerate()
            .filter_map(|(index, action)| {
                matches!(
                    action.runfiles_support_spec(),
                    Some(RunfilesSupportActionSpec::RepoMappingManifest { .. })
                )
                .then_some(index)
            });
        let mapping_action = mappings
            .next()
            .ok_or_else(|| error("selected owner has no runfiles repository mapping action"))?;
        if mappings.next().is_some() {
            return Err(error(
                "selected owner has ambiguous runfiles repository mapping actions",
            ));
        }
        let support = node.actions()[mapping_action]
            .runfiles_support_spec()
            .unwrap()
            .support();
        let source_action = node.actions().iter().any(|action| {
            matches!(
                action.runfiles_support_spec(),
                Some(RunfilesSupportActionSpec::SourceSymlinkManifest {
                    support: candidate,
                    ..
                }) if candidate == support
            )
        });
        if !source_action {
            return Err(error(
                "selected owner has no matching runfiles source manifest action",
            ));
        }
        let artifacts = runfiles_manifest_sources(build, [support.as_ref()])?;
        let sources = match observe_declared_sources(
            &self.build.workspace,
            &artifacts,
            &mut observations,
            ctx,
        )
        .await?
        {
            PreparationOutcome::Need(need) => return Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(sources) => sources,
        };
        let certificate = SourceCertificate::from_epoch(observations.dupe()).map_err(error)?;
        let prepared = Arc::new(RunfilesManifestInputs {
            evaluation,
            owner,
            mapping_action,
            sources: sources.into(),
            observations,
            certificate,
        });
        // Validate encodability before acceptance; bytes remain call-scoped scratch.
        prepared.source_manifest_bytes()?;
        prepared.repo_mapping_manifest_bytes()?;
        Ok(PreparationOutcome::Complete(prepared))
    }
}

impl fmt::Display for RunfilesManifestPreparationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "runfiles-manifest-preparation:{}:{:?}",
            self.build, self.owner
        )
    }
}

#[async_trait]
impl Key for RunfilesManifestPreparationKey {
    type Value = PreparationOutcome<Result<Arc<RunfilesManifestInputs>, Arc<str>>>;
    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        ctx.store_evaluation_data(EventBatch::empty())
            .expect("one runfiles manifest preparation event batch");
        match self.prepare(ctx).await {
            Ok(outcome) => outcome.map(Ok),
            Err(error) => PreparationOutcome::Complete(Err(error)),
        }
    }
    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        Self::validity(x) && Self::validity(y) && x.complete_eq(y)
    }
    fn validity(value: &Self::Value) -> bool {
        matches!(value, PreparationOutcome::Complete(Ok(_)))
    }
}

#[async_trait]
impl NativeCommandRoot for RunfilesManifestPreparationKey {
    type Terminal = Arc<PreparedRunfilesManifests>;

    fn complete<'a>(
        &'a self,
        terminal: &'a mut Self::Terminal,
        context: NativeCommandCompletionContext<'a, '_>,
    ) -> impl std::future::Future<Output = Result<(), NativeDemandSessionError>> + 'a {
        async move {
            let generations = context.retain_source_generations(terminal.sources())?;
            Arc::make_mut(terminal)._generations = generations;
            Ok(())
        }
    }
    fn initializes_request_revision(&self) -> bool {
        true
    }
    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        Some(&terminal.inputs.observations)
    }
    fn source_certificate<'a>(
        &self,
        terminal: &'a Self::Terminal,
    ) -> Option<&'a SourceCertificate> {
        Some(&terminal.inputs.certificate)
    }
    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        ObservedSelectionAssociation::SelectedDependencySuperset
    }
    fn event_reconciliation_policy(&self, _: &Self::Terminal) -> EventReconciliationPolicy {
        EventReconciliationPolicy::SourceCertifiedCurrentClosure
    }
    async fn compute(
        &self,
        tx: &mut dice::DiceTransaction,
    ) -> Result<PreparationOutcome<Self::Terminal>, NativeDemandSessionError> {
        match tx
            .compute(self)
            .await
            .map_err(|value| NativeDemandSessionError::Computation(anyhow::anyhow!("{value}")))?
        {
            PreparationOutcome::Need(need) => Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(result) => result
                .map(|inputs| {
                    PreparationOutcome::Complete(Arc::new(PreparedRunfilesManifests {
                        inputs,
                        _generations: NativeSourceGenerations::default(),
                    }))
                })
                .map_err(|value| NativeDemandSessionError::Computation(anyhow::anyhow!("{value}"))),
        }
    }
}

impl WorkspaceRuntime {
    /// Prepare runfiles manifest metadata without executing actions or publishing outputs.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_runfiles_manifests_with_repository_environment(
        &self,
        targets: &[TargetPattern],
        owner: ConfiguredTargetKey,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<AcceptedCommand<Arc<PreparedRunfilesManifests>>, BuildCommandError> {
        let (build, request) = self.prepare_build_request(
            targets,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
        )?;
        self.drive_command(request, RunfilesManifestPreparationKey { build, owner })
            .map(|driven| driven.accepted)
            .map_err(BuildCommandError::infrastructure)
    }
}

#[cfg(test)]
#[path = "runfiles_manifest/tests.rs"]
mod tests;
