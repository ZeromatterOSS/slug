use slug_query_v2::AqueryScope;

use super::*;
use crate::runtime::AqueryTextOptions;
use crate::runtime::aquery_receipt;
use crate::runtime::aquery_receipt::ActionFields;
use crate::runtime::aquery_text::render_aquery_text_with_fields;
use crate::runtime::aquery_text::selected_source_manifests;

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "aquery_qualification_tests.rs"]
mod qualification_tests;

#[derive(Clone)]
struct AqueryManifestInputs {
    sources: Arc<[Arc<ObservedSourceArtifactInput>]>,
    observations: PathObservationEpoch,
    certificate: SourceCertificate,
    generations: NativeSourceGenerations,
}

impl AqueryManifestInputs {
    fn sources(&self) -> impl Iterator<Item = &SourceArtifactInput> {
        self.sources
            .iter()
            .map(|source| source.result().as_ref().unwrap())
    }
}

/// The accepted action graph and the source paths observed for its selection.
pub struct PreparedAqueryText<'a> {
    evaluation: Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
    manifests: Option<AqueryManifestInputs>,
    scope: AqueryScope,
    options: AqueryTextOptions<'a>,
    graph_receipt: bool,
}

impl PreparedAqueryText<'_> {
    #[doc(hidden)]
    pub fn render_terminal(&self) -> Result<(String, String), BuildCommandError> {
        self.render_terminal_inner(
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            None,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            None,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            None,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            None,
        )
    }

    fn render_terminal_inner<'evaluation>(
        &'evaluation self,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] cargo_probe: Option<
            &mut aquery_receipt::CargoCallbackProbe,
        >,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] rustc_probe: Option<(
            aquery_receipt::RustcCallRangeRequest<'evaluation>,
            &mut Result<aquery_receipt::RustcCallRangeObservation, &'static str>,
        )>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        rust_owner: Option<(
            Result<(usize, usize, &'evaluation slug_analysis_v2::ConfiguredNodeResult), &'static str>,
            &mut serde_json::Value,
        )>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] wrapper_probe: Option<(
            aquery_receipt::rustc_wrapper::Request<'evaluation>,
            &mut Result<aquery_receipt::rustc_wrapper::Observation<'evaluation>, &'static str>,
        )>,
    ) -> Result<(String, String), BuildCommandError> {
        self.render_terminal_with_family(
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))] cargo_probe,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))] rustc_probe,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))] rust_owner,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))] wrapper_probe,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))] None,
        )
    }

    fn render_terminal_with_family<'evaluation>(
        &'evaluation self,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] cargo_probe: Option<
            &mut aquery_receipt::CargoCallbackProbe,
        >,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] rustc_probe: Option<(
            aquery_receipt::RustcCallRangeRequest<'evaluation>,
            &mut Result<aquery_receipt::RustcCallRangeObservation, &'static str>,
        )>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        rust_owner: Option<(
            Result<(usize, usize, &'evaluation slug_analysis_v2::ConfiguredNodeResult), &'static str>,
            &mut serde_json::Value,
        )>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] wrapper_probe: Option<(
            aquery_receipt::rustc_wrapper::Request<'evaluation>,
            &mut Result<aquery_receipt::rustc_wrapper::Observation<'evaluation>, &'static str>,
        )>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] family_probe: Option<std::rc::Rc<std::cell::RefCell<dyn aquery_receipt::FamilyCommandObserver + 'evaluation>>>,
    ) -> Result<(String, String), BuildCommandError> {
        if !self.graph_receipt {
            return self.render().map(|stdout| (stdout, String::new()));
        }
        let evaluation = self.evaluation.as_ref().as_ref().map_err(Clone::clone)?;
        #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
        let receipt = aquery_receipt::declarations_with_prerequisites(evaluation);
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let (receipt, prepared_rustc, prepared_wrapper) = if rustc_probe.is_some() || wrapper_probe.is_some() {
            let mapper = rustc_probe.as_ref().map(|(request, _)| *request);
            let wrapper = wrapper_probe.as_ref().map(|(request, _)| *request);
            match aquery_receipt::declarations_with_rustc_ranges(evaluation, mapper, wrapper) {
                Ok((receipt, mapper, wrapper)) => (Ok(receipt), mapper, wrapper),
                Err(error) => (Err(error), None, None),
            }
        } else {
            (aquery_receipt::declarations_with_prerequisites(evaluation), None, None)
        };
        let mut fields = receipt.as_ref().ok().map(|receipt| receipt.action_fields());
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(fields) = fields.as_mut() {
            fields.rustc_call_range = prepared_rustc;
            fields.rustc_wrapper = prepared_wrapper;
            fields.family_command = family_probe;
        }
        let stdout = self.render_with_fields(fields.as_mut())?;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let observed = fields
            .as_mut()
            .and_then(|fields| fields.rustc_call_range.take());
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let wrapper = fields.as_mut().and_then(|fields| fields.rustc_wrapper.take());
        let receipt = receipt.map_err(BuildCommandError::infrastructure)?;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let rust_owner = rust_owner.map(|(selected, output)| {
            let observation = selected
                .map(|(first, rustc, owner)| receipt.inspect_rust_owner(owner, first, rustc))
                .unwrap_or_else(|reason| serde_json::json!({"result": {"status": "refused", "reason": reason}}));
            (output, observation)
        });
        let stderr = receipt
            .terminal_json_inner(
                fields.expect("admitted declaration receipt"),
                evaluation,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                cargo_probe,
            )
            .map_err(BuildCommandError::infrastructure)?;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some((output, observation)) = rust_owner {
            *output = observation;
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some((_, result)) = rustc_probe
            && let Some(observed) = observed
        {
            *result = observed.finish();
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some((_, result)) = wrapper_probe
            && let Some(wrapper) = wrapper
        {
            *result = wrapper.finish();
        }
        Ok((stdout, stderr))
    }

    pub fn render(&self) -> Result<String, BuildCommandError> {
        self.render_with_fields(None)
    }

    fn render_with_fields(
        &self,
        fields: Option<&mut ActionFields<'_>>,
    ) -> Result<String, BuildCommandError> {
        let evaluation = self.evaluation.as_ref().as_ref().map_err(Clone::clone)?;
        let paths = self
            .manifests
            .as_ref()
            .map(|inputs| RunfilesManifestPaths::new(evaluation, inputs.sources()))
            .transpose()
            .map_err(BuildCommandError::infrastructure)?;
        render_aquery_text_with_fields(
            evaluation,
            self.scope,
            self.options,
            &slug_build_api_v2::NoopArgsDirectoryContext,
            paths.as_ref(),
            fields,
        )
        .map_err(BuildCommandError::infrastructure)
    }
}

#[derive(Clone)]
struct AqueryManifestRoot {
    build: BuildCommandRootObservationKey,
    scope: AqueryScope,
    include_source_manifests: bool,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl guest_namespace::InstalledConfiguredReplayRoot for AqueryManifestRoot {
    fn replay_workspace(&self) -> &NormalizedAbsolutePath {
        &self.build.0.workspace
    }

    fn bootstrap_graph_clock(&self) -> Option<source_service::InstalledCommandClock> {
        matches!(self.build.0.targets.as_ref(), [target]
            if guest_namespace::is_bootstrap_graph_target(target))
        .then_some(source_service::InstalledCommandClock::BootstrapConfiguredGraph)
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[test]
fn bootstrap_action_graph_clock_requires_one_exact_main_target() {
    const SLUG: &str = "//app/slug_cli_v2:slug";
    for (targets, expected) in [
        (&[SLUG][..], true),
        (&["//app/slug_cli_v2:all"][..], false),
        (&["@foreign//app/slug_cli_v2:slug"][..], false),
        (&[SLUG, "//app/slug_cli_v2:slug_cli_v2"][..], false),
    ] {
        let targets = targets
            .iter()
            .map(|target| TargetPattern::parse(target).unwrap())
            .collect::<Vec<_>>();
        let root = AqueryManifestRoot {
            build: BuildCommandRootObservationKey(
                BuildCommandRootKey::new(
                    NormalizedAbsolutePath::new("/workspace").unwrap(),
                    &targets,
                    ConfigurationKey::target("abc123").unwrap(),
                )
                .unwrap(),
            ),
            scope: AqueryScope::Deps,
            include_source_manifests: true,
        };
        assert_eq!(
            matches!(
                guest_namespace::InstalledConfiguredReplayRoot::bootstrap_graph_clock(&root),
                Some(source_service::InstalledCommandClock::BootstrapConfiguredGraph)
            ),
            expected
        );
    }
}

#[derive(Clone)]
struct AqueryManifestTerminal {
    build: ObservedBuildCommandRoot,
    manifests: Option<AqueryManifestInputs>,
}

fn computation_error(error: impl fmt::Display) -> NativeDemandSessionError {
    NativeDemandSessionError::Computation(anyhow::anyhow!("{error}"))
}

#[async_trait]
impl NativeCommandRoot for AqueryManifestRoot {
    type Terminal = AqueryManifestTerminal;

    fn initializes_request_revision(&self) -> bool {
        true
    }

    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        terminal.manifests.as_ref().map_or_else(
            || self.build.observations(&terminal.build),
            |inputs| Some(&inputs.observations),
        )
    }

    fn source_certificate<'a>(
        &self,
        terminal: &'a Self::Terminal,
    ) -> Option<&'a SourceCertificate> {
        terminal.manifests.as_ref().map_or_else(
            || self.build.source_certificate(&terminal.build),
            |inputs| Some(&inputs.certificate),
        )
    }

    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        // Observed analysis can select registered repositories even without
        // source manifests. Check its observations against the full selection.
        ObservedSelectionAssociation::SelectedDependencySuperset
    }

    fn terminal_demand_association(&self, terminal: &Self::Terminal) -> TerminalDemandAssociation {
        self.build.terminal_demand_association(&terminal.build)
    }

    fn event_reconciliation_policy(&self, terminal: &Self::Terminal) -> EventReconciliationPolicy {
        if terminal.manifests.is_some() {
            EventReconciliationPolicy::SourceCertifiedCurrentClosure
        } else {
            self.build.event_reconciliation_policy(&terminal.build)
        }
    }

    fn allows_unavailable_terminal_roots(&self, terminal: &Self::Terminal) -> bool {
        self.build
            .allows_unavailable_terminal_roots(&terminal.build)
            || self.build.0.initializes_request_revision()
                && matches!(terminal.build.result.as_ref(), Err(error) if error.is_analysis_error())
    }

    fn complete<'a>(
        &'a self,
        terminal: &'a mut Self::Terminal,
        context: NativeCommandCompletionContext<'a, '_>,
    ) -> impl std::future::Future<Output = Result<(), NativeDemandSessionError>> + 'a {
        async move {
            if let Some(inputs) = &mut terminal.manifests {
                inputs.generations = context.retain_source_generations(inputs.sources())?;
            }
            Ok(())
        }
    }

    async fn compute(
        &self,
        tx: &mut dice::DiceTransaction,
    ) -> Result<PreparationOutcome<Self::Terminal>, NativeDemandSessionError> {
        let build = match NativeCommandRoot::compute(&self.build, tx).await? {
            PreparationOutcome::Need(need) => return Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(build) => build,
        };
        let mut terminal = AqueryManifestTerminal {
            build,
            manifests: None,
        };
        if !self.include_source_manifests {
            return Ok(PreparationOutcome::Complete(terminal));
        }
        let Ok(evaluation) = terminal.build.result.as_ref() else {
            return Ok(PreparationOutcome::Complete(terminal));
        };
        let supports =
            selected_source_manifests(evaluation, self.scope).map_err(computation_error)?;
        if supports.is_empty() {
            return Ok(PreparationOutcome::Complete(terminal));
        }
        let artifacts =
            runfiles_manifest_sources(evaluation, supports).map_err(computation_error)?;
        let mut observations = checked_build_frontier(
            Some(terminal.build.observations()),
            terminal.build.source_certificate(),
        )
        .map_err(computation_error)?;
        let sources = match observe_declared_sources(
            evaluation.workspace(),
            &artifacts,
            &mut observations,
            tx,
        )
        .await
        .map_err(computation_error)?
        {
            PreparationOutcome::Need(need) => return Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(sources) => sources,
        };
        let certificate =
            SourceCertificate::from_epoch(observations.dupe()).map_err(computation_error)?;
        terminal.manifests = Some(AqueryManifestInputs {
            sources: sources.into(),
            observations,
            certificate,
            generations: NativeSourceGenerations::default(),
        });
        Ok(PreparationOutcome::Complete(terminal))
    }
}

impl WorkspaceRuntime {
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_aquery_text_with_repository_environment_and_distdirs<'a>(
        &self,
        target: &TargetPattern,
        scope: AqueryScope,
        options: AqueryTextOptions<'a>,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        archive_distdirs: crate::runtime::ArchiveDistdirPolicy,
    ) -> Result<AcceptedCommand<PreparedAqueryText<'a>>, BuildCommandError> {
        self.prepare_aquery_terminal(
            target,
            scope,
            options,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
            archive_distdirs,
            false,
        )
    }

    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_aquery_terminal<'a>(
        &self,
        target: &TargetPattern,
        scope: AqueryScope,
        options: AqueryTextOptions<'a>,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        archive_distdirs: crate::runtime::ArchiveDistdirPolicy,
        graph_receipt: bool,
    ) -> Result<AcceptedCommand<PreparedAqueryText<'a>>, BuildCommandError> {
        let targets = std::slice::from_ref(target);
        let include_source_manifests = options.may_include_source_manifest();
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let admission = self.installed_cquery_admission.as_ref();
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let protected = admission.is_some();
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        let protected = false;
        if graph_receipt {
            if scope != AqueryScope::Deps || options.mnemonic_filter.is_some() {
                return Err(BuildCommandError::infrastructure(
                    "--slug_graph_receipt requires unfiltered aquery deps",
                ));
            }
            if !matches!(target, TargetPattern::Single(label) if label.repo().is_root()
                && label.package().as_str() == "app/slug_cli_v2"
                && label.target().as_str() == "slug")
            {
                return Err(BuildCommandError::infrastructure(
                    "--slug_graph_receipt requires deps(//app/slug_cli_v2:slug)",
                ));
            }
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            let admitted = protected && self.installed_bootstrap_build;
            #[cfg(not(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            )))]
            let admitted = false;
            if !admitted {
                return Err(BuildCommandError::infrastructure(
                    "--slug_graph_receipt requires the installed bootstrap profile",
                ));
            }
        }
        if protected && !matches!(target, TargetPattern::Single(label) if label.repo().is_root()) {
            return Err(BuildCommandError::infrastructure(
                "protected aquery requires one main-repository literal target",
            ));
        }
        if !protected && !include_source_manifests {
            return self
                .build_command_with_repository_environment_and_distdirs(
                    targets,
                    command_policy,
                    environment_policy,
                    lockfile_mode,
                    registry_urls,
                    repository_environment,
                    configuration_overlay,
                    archive_distdirs,
                )
                .map(|accepted| {
                    accepted.map_terminal(|evaluation| PreparedAqueryText {
                        evaluation,
                        manifests: None,
                        scope,
                        options,
                        graph_receipt,
                    })
                });
        }
        let (build, request) = self.prepare_build_request(
            targets,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
        )?;
        let request = NativeDemandRequestInputBundle {
            archive_distdirs,
            ..request
        };
        let build = BuildCommandRootObservationKey::for_source_staging(build).ok_or_else(|| {
            BuildCommandError::infrastructure(
                "aquery manifest preparation requires an observed build root",
            )
        })?;
        let root = AqueryManifestRoot {
            build,
            scope,
            include_source_manifests,
        };
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let driven = match admission {
            Some(admission) => self.drive_installed_configured_replay(request, root, admission),
            None => self.drive_command(request, root),
        };
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        let driven = self.drive_command(request, root);
        let accepted = driven.map_err(BuildCommandError::infrastructure)?.accepted;
        if let Ok(evaluation) = accepted.terminal().build.result.as_ref() {
            self.claim_configured_output_roots(evaluation)?;
        }
        Ok(accepted.map_terminal(|terminal| PreparedAqueryText {
            evaluation: terminal.build.result,
            manifests: terminal.manifests,
            scope,
            options,
            graph_receipt,
        }))
    }
}
