//! Inactive original-evaluation join. Native authority stays in the exclusive
//! command; only its immutable epoch and explicit policy enter DICE.
use slug_bzlmod_v2::RepositoryMaterializationResult;
use source_service::TerminalSourcePermit;

use super::*;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
use crate::runtime::repository_physical_root::InstalledProcessPlatform;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
use crate::runtime::repository_physical_root::RepositoryWorkspaceLauncher;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) struct GeneralJobDrain<'a> {
    _processes: crate::runtime::repository_physical_root::RepositoryProcessJobDrain<'a>,
    _registry: Option<crate::runtime::registry_io::LocalRegistryDrain<'a>>,
    _dns: source_service::ScopedDnsDrain<'a>,
}

fn refusal(message: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::Computation(anyhow::anyhow!(message))
}

impl WorkspaceRuntime {
    pub(super) fn repository_workspace_policy(
        &self,
    ) -> slug_bzlmod_v2::RepositoryWorkspaceExecutionPolicy {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if self.general_workspaces.is_some() {
            return slug_bzlmod_v2::RepositoryWorkspaceExecutionPolicy::LinuxReadOnlyHostV1;
        }
        slug_bzlmod_v2::RepositoryWorkspaceExecutionPolicy::Disabled
    }

    /// Alternate native images are confined to controlled test runtimes.
    #[cfg(all(
        any(test, feature = "repository-workspace-test-support"),
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(in crate::runtime) fn enable_general_repository_workspaces_for_test(
        &mut self,
        resources: Arc<super::super::repository_physical_root::RepositoryRootResources>,
        limits: slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits,
    ) -> Result<(), NativeDemandSessionError> {
        self.check_source_scope()?;
        if self.general_workspaces.is_some()
            || !matches!(
                self.native_demand_sessions
                    .state
                    .lock()
                    .expect("native demand mutex poisoned")
                    .phase,
                NativeDemandLeasePhase::Idle
            )
        {
            return Err(refusal("general workspace policy is already bound"));
        }
        self.general_workspaces = Some(GeneralWorkspaceRuntime {
            resources,
            limits,
            workspace_staging: None,
            _archive_replay: None,
            launcher: RepositoryWorkspaceLauncher::TestFixture,
            #[cfg(test)]
            probe: None,
        });
        Ok(())
    }
    #[cfg(all(
        test,
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn enable_repository_writer_stages_for_test(
        &mut self,
        target: std::num::NonZeroUsize,
        publications: std::num::NonZeroUsize,
        work: source_service::SourceWorkBudget,
        allow_network: bool,
    ) {
        self.general_workspaces
            .as_mut()
            .expect("enabled general workspaces")
            .workspace_staging = Some(native::WorkspaceStaging {
            target,
            publications,
            work,
            allow_network,
        });
    }

    pub(super) fn new_command_source_scope(
        &self,
        limits: source_service::SourceServiceLimits,
    ) -> Result<(Option<Arc<source_service::SourceServiceScope>>, bool), NativeDemandSessionError>
    {
        if let Some(scope) = &self.source_scope {
            scope
                .check()
                .map_err(NativeDemandSessionError::SourceService)?;
            return Ok((Some(scope.clone()), false));
        }
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if let Some(config) = &self.general_workspaces {
            let work = std::time::Instant::now() + std::time::Duration::from_secs(27);
            let cleanup = work + std::time::Duration::from_secs(3);
            let workspace = self.repository_materializer.workspace().clone();
            let scope = match config.workspace_staging {
                Some(staging) => source_service::SourceServiceScope::new_command_with_work_budget(
                    workspace,
                    work,
                    cleanup,
                    source_service::SourceServiceLimits {
                        allow_network: limits.allow_network && staging.allow_network,
                        ..limits
                    },
                    staging.work,
                    config.resources.clone(),
                ),
                None => source_service::SourceServiceScope::new_command(
                    workspace,
                    work,
                    cleanup,
                    limits,
                    config.resources.clone(),
                ),
            }
            .map_err(NativeDemandSessionError::SourceService)?;
            return Ok((Some(scope), true));
        }
        Ok((None, false))
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn new_installed_source_scope(
        &self,
        clock: source_service::InstalledCommandClock,
    ) -> Result<(Option<Arc<source_service::SourceServiceScope>>, bool), NativeDemandSessionError>
    {
        if matches!(
            clock,
            source_service::InstalledCommandClock::BootstrapBuild
                | source_service::InstalledCommandClock::BootstrapGraph
                | source_service::InstalledCommandClock::BootstrapConfiguredGraph
        ) && !self.installed_bootstrap_build
        {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        let config = self
            .general_workspaces
            .as_ref()
            .ok_or(NativeDemandSessionError::SelectedExtensionProcessRefused)?;
        let staging = config
            .workspace_staging
            .ok_or(NativeDemandSessionError::SelectedExtensionProcessRefused)?;
        let scope = source_service::SourceServiceScope::new_installed_command(
            self.repository_materializer.workspace().dupe(),
            source_service::SourceServiceLimits {
                allow_network: staging.allow_network,
                ..source_service::SourceServiceLimits::default()
            },
            staging.work,
            config.resources.dupe(),
            clock,
        )
        .map_err(NativeDemandSessionError::SourceService)?;
        Ok((Some(scope), true))
    }
    #[cfg(all(
        test,
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn observe_general_processes_for_test(
        &mut self,
        stage: Arc<std::sync::atomic::AtomicUsize>,
        hold_before_hello: bool,
    ) -> Arc<
        Mutex<
            Option<crate::runtime::repository_physical_root::RepositoryWorkspaceRetirementObserver>,
        >,
    > {
        let retirement = Arc::new(Mutex::new(None));
        self.general_workspaces
            .as_mut()
            .expect("enabled generic test policy")
            .probe = Some(native::GeneralWorkspaceProbe {
            stage,
            hold_before_hello,
            retirement: retirement.clone(),
        });
        retirement
    }
}

impl NativeDemandCommand<'_> {
    pub(in crate::runtime::dice) fn command_source_scope(
        &self,
    ) -> Option<&Arc<source_service::SourceServiceScope>> {
        self.command_scope.as_ref()
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn installed_workspace_publication_limit(&self) -> Option<std::num::NonZeroUsize> {
        if !self.owns_command_scope {
            return None;
        }
        self.command_source_scope()?.installed_cquery_progress()?;
        let staging = self
            .runtime
            .general_workspaces
            .as_ref()?
            .workspace_staging?;
        Some(staging.publications)
    }

    pub(super) fn cancel_owned_command_scope(&self) {
        if self.owns_command_scope {
            self.command_scope
                .as_ref()
                .expect("owned command scope")
                .cancel();
        }
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn install_command_registry_epoch(
        &self,
        data: &mut dice::UserComputationData,
    ) -> Result<(), NativeDemandSessionError> {
        use crate::runtime::registry_io::pooled_epoch::RegistryPoolEpoch;

        let (Some(scope), Some(tls)) = (self.command_source_scope(), &self.runtime.registry_tls)
        else {
            return Ok(());
        };
        if scope.command_resources().is_none() {
            return Ok(());
        }
        scope
            .check_acquisition()
            .map_err(NativeDemandSessionError::SourceService)?;
        let mut current = self.registry_epoch.lock().unwrap();
        if current
            .as_ref()
            .is_some_and(|epoch| epoch.is_closed() && !epoch.is_retired())
        {
            return Err(NativeDemandSessionError::SourceService(
                source_service::SourceServiceError::AcquisitionClosed,
            ));
        }
        if current.as_ref().is_none_or(|epoch| epoch.is_retired()) {
            *current = Some(
                RegistryPoolEpoch::new(scope, tls.clone())
                    .map_err(NativeDemandSessionError::SourceService)?,
            );
        }
        let io: Arc<dyn slug_bzlmod_v2::RegistryIo> = current.as_ref().unwrap().clone();
        slug_bzlmod_v2::install_transaction_remote_registry_io(data, Some(Arc::downgrade(&io)));
        Ok(())
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn current_registry_epoch(
        &self,
    ) -> Option<Arc<crate::runtime::registry_io::pooled_epoch::RegistryPoolEpoch>> {
        self.registry_epoch.lock().unwrap().clone()
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn close_registry_epoch(
        &self,
    ) -> Option<Arc<crate::runtime::registry_io::pooled_epoch::RegistryPoolEpoch>> {
        let epoch = self.current_registry_epoch()?;
        epoch.close();
        Some(epoch)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) async fn retire_registry_for_terminal(
        &self,
    ) -> Result<(), NativeDemandSessionError> {
        let Some(epoch) = self.close_registry_epoch() else {
            return Ok(());
        };
        let scope = self
            .command_source_scope()
            .expect("registry epoch requires a command Source scope");
        command_source_work(Some(scope), async {
            epoch.wait_retired().await;
            let _dns = scope
                .close_dns_jobs()
                .await
                .map_err(|error| NativeDemandSessionError::Computation(error.into()))?;
            Ok(())
        })
        .await
    }

    pub(super) fn wait_command_idle(&self) -> Result<(), NativeDemandSessionError> {
        self.wait_command_idle_with_terminal(None)
    }

    pub(super) fn wait_command_idle_with_terminal(
        &self,
        terminal: Option<&TerminalSourcePermit>,
    ) -> Result<(), NativeDemandSessionError> {
        self.runtime
            .runtime
            .block_on(command_source_cleanup_with_terminal(
                self.command_scope.as_ref(),
                terminal,
                async {
                    self.runtime.dice.wait_for_idle().await;
                    // Join detached I/O after DICE retires its cancelled computations.
                    #[cfg(all(
                        target_os = "linux",
                        target_arch = "x86_64",
                        target_pointer_width = "64"
                    ))]
                    if let Some(scope) = self
                        .command_source_scope()
                        .filter(|scope| scope.command_resources().is_some())
                    {
                        if let Some(epoch) = self
                            .current_registry_epoch()
                            .filter(|epoch| epoch.is_closed())
                        {
                            epoch.wait_retired().await;
                        }
                        let _registry = close_local_registry_jobs(self.runtime).await?;
                        let _dns = scope
                            .close_dns_jobs()
                            .await
                            .map_err(|error| NativeDemandSessionError::Computation(error.into()))?;
                    }
                    Ok(())
                },
            ))
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) async fn close_general_jobs(
        &self,
    ) -> Result<Option<GeneralJobDrain<'_>>, NativeDemandSessionError> {
        let Some(progress) = &self.workspace_progress else {
            return Ok(None);
        };
        let scope = self
            .command_source_scope()
            .expect("native workspace admission requires the original Source scope");
        scope
            .check_acquisition()
            .map_err(NativeDemandSessionError::SourceService)?;
        let registry_epoch = self.close_registry_epoch();
        let active = || {
            self.runtime
                .repository_materializer
                .session_is_active(self.repository_session)
        };
        command_source_work(Some(scope), async {
            use crate::runtime::repository_physical_root::PhysicalRootError;

            if !active() {
                return Err(NativeDemandSessionError::RepositoryWorkspace(
                    PhysicalRootError::Inactive,
                ));
            }
            if let Some(epoch) = registry_epoch {
                epoch.wait_retired().await;
            }
            let registry = close_local_registry_jobs(self.runtime).await?;
            let dns = scope
                .close_dns_jobs()
                .await
                .map_err(|error| NativeDemandSessionError::Computation(error.into()))?;
            let processes = progress.close_process_jobs().await?;
            if !active() {
                return Err(NativeDemandSessionError::RepositoryWorkspace(
                    PhysicalRootError::Inactive,
                ));
            }
            Ok(Some(GeneralJobDrain {
                _processes: processes,
                _registry: registry,
                _dns: dns,
            }))
        })
        .await
    }

    pub(super) fn repository_requests_equal(
        &self,
        left: &RepositoryMaterializationRequest,
        right: &RepositoryMaterializationRequest,
    ) -> Result<bool, NativeDemandSessionError> {
        let general = matches!(
            left.kind,
            RepositoryMaterializationKind::GeneralWorkspace(_)
        );
        if general
            != matches!(
                right.kind,
                RepositoryMaterializationKind::GeneralWorkspace(_)
            )
        {
            return Ok(false);
        }
        if general {
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            if let Some(progress) = &self.workspace_progress {
                return progress.request_equal(left, right, &|| {
                    self.runtime
                        .repository_materializer
                        .session_is_active(self.repository_session)
                });
            }
            return Err(refusal(
                "general request comparison requires its original native owner",
            ));
        }
        Ok(left == right)
    }
    pub(super) fn current_workspace_epoch(&self) -> &slug_bzlmod_v2::RepositoryWorkspaceEpoch {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if let Some(progress) = &self.workspace_progress {
            return progress
                .command
                .as_ref()
                .expect("native workspace command is not in flight during DICE")
                .epoch();
        }
        &self.workspace_epoch
    }

    pub(super) fn current_source_snapshot_epoch(
        &self,
    ) -> Arc<slug_bzlmod_v2::RepositorySourceSnapshotEpoch> {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if let Some(progress) = &self.workspace_progress {
            return progress.source_epoch.clone();
        }
        Arc::new(slug_bzlmod_v2::RepositorySourceSnapshotEpoch::revoked())
    }

    pub(super) fn progress_general_workspace(
        &mut self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
        _allow_workspace_stage_handoff: bool,
    ) -> Result<Option<NativeDemandProgress>, NativeDemandSessionError> {
        let demanded = !needs.workspace_reservations().is_empty()
            || !needs.workspace_operations().is_empty()
            || !needs.source_snapshots().is_empty();
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let staging = if _allow_workspace_stage_handoff && self.owns_command_scope {
            self.runtime
                .general_workspaces
                .as_ref()
                .and_then(|config| config.workspace_staging)
        } else {
            None
        };
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let paths_can_advance = staging.is_some()
            && needs.repository_materializations().is_empty()
            && needs.source_snapshots().is_empty()
            && needs.repository_environment().is_none()
            && needs.selected_extension_downloads().is_empty()
            && self.has_fresh_path_observations(needs);
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if let Some(progress) = &mut self.workspace_progress {
            if !needs.repository_executes().is_empty()
                || !needs.repository_filesystem_operations().is_empty()
                || needs.repository_materializations().values().any(|request| {
                    matches!(
                        request.kind,
                        RepositoryMaterializationKind::GeneratedFileEffects(_)
                            | RepositoryMaterializationKind::GeneratedFilesystemEffects(_)
                    )
                })
            {
                return Err(refusal(
                    "general original evaluation emitted a legacy operation or realization",
                ));
            }
            if !demanded {
                return Ok(None);
            }
            let dispatch = if paths_can_advance
                && progress
                    .command
                    .as_ref()
                    .is_some_and(|writer| writer.bound_roots_waiting(needs))
            {
                native::WorkspaceDispatch::Paths
            } else if let Some(staging) = staging {
                native::WorkspaceDispatch::Staged(staging.target)
            } else {
                native::WorkspaceDispatch::Standard
            };
            // A failed dispatch can consume the writer before we see its refusal.
            #[cfg(all(test, feature = "native-probe-observer"))]
            let writer_before_dispatch = self.runtime.probe_observer.as_ref().and_then(|_| {
                let staging = self
                    .runtime
                    .general_workspaces
                    .as_ref()?
                    .workspace_staging?;
                Some(
                    progress
                        .command
                        .as_ref()?
                        .writer_roots_for_probe(staging.target.get()),
                )
            });
            let result = progress.progress(
                self.runtime,
                self.repository_session,
                needs,
                &self.inputs.request.repository_environment,
                &self.inputs.request.archive_distdirs,
                dispatch,
            );
            #[cfg(all(test, feature = "native-probe-observer"))]
            if result.is_err()
                && let Some(observer) = self.runtime.probe_observer.as_ref()
                && let Some((used, stage_limit, request_remaining)) =
                    progress.source_attempt_budget_at_refusal()
            {
                use crate::runtime::probe_observer::workspace_progress::SourceAttemptRefusal;

                observer.record_source_attempt_refusal(SourceAttemptRefusal {
                    stage_attempts: used,
                    stage_limit,
                    request_remaining_at_stage_entry: request_remaining,
                    writer_before_dispatch,
                    reservations: needs.workspace_reservations().len(),
                    operations: needs.workspace_operations().len(),
                    archives: needs
                        .workspace_operations()
                        .values()
                        .filter(|demand| {
                            matches!(
                                demand.request().operation(),
                                slug_bzlmod_v2::RepositoryWorkspaceOperation::Archive(_)
                            )
                        })
                        .count(),
                    source_snapshots: needs.source_snapshots().len(),
                    materializations: needs.repository_materializations().len(),
                });
            }
            let advanced = result?;
            if matches!(dispatch, native::WorkspaceDispatch::Paths) {
                return self.progress_path_observations(
                    needs,
                    PathObservationRound::ValidatedWorkspaceFrontier,
                );
            }
            if advanced
                && paths_can_advance
                && let Some(staging) = staging
            {
                // Published roots have their own immutable namespaces. Their
                // reads can share this retry with the completed writer work.
                let paths = needs
                    .path_observations()
                    .expect("fresh paths require observations");
                let _pairing = super::anchored_file_reads::observe_published_workspace_prefix(
                    self,
                    paths,
                    staging.publications.get(),
                )?;
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let Some(observer) = &self.runtime.probe_observer {
                    observer.record_staged_path_pair(
                        _pairing,
                        Some(paths),
                        &self.path_observations,
                        self.runtime.repository_materializer.workspace().as_path(),
                    );
                }
            }
            return Ok(advanced.then_some(NativeDemandProgress::Workspaces));
        }
        if demanded {
            return Err(refusal(
                "general repository workspace execution is disabled",
            ));
        }
        Ok(None)
    }

    #[cfg(all(test, feature = "native-probe-observer"))]
    fn observe_writer_retry(
        &self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
        target: usize,
        observer: &crate::runtime::probe_observer::Observer,
    ) {
        use crate::runtime::probe_observer::writer_wait::WriterRetry;

        let Some(writer) = self
            .workspace_progress
            .as_ref()
            .and_then(|p| p.command.as_ref())
        else {
            observer.observe_writer_retry(WriterRetry::BelowTarget);
            return;
        };
        let roots = writer.writer_roots_for_probe(target);
        if roots.ready {
            observer.observe_writer_retry(WriterRetry::Quiescent {
                fresh_path_only: needs.only_path_observations().is_some()
                    && self.has_fresh_path_observations(needs),
                reservations: !needs.workspace_reservations().is_empty(),
            });
            return;
        }
        if roots.finalized < target || roots.bound + roots.pending == 0 {
            observer.observe_writer_retry(WriterRetry::BelowTarget);
            return;
        }
        if roots.bound == 0 {
            observer.observe_writer_retry(WriterRetry::PendingReservations);
            return;
        }
        let Some((reservation, records)) = writer.first_bound_for_probe() else {
            observer.observe_writer_retry(WriterRetry::BelowTarget);
            return;
        };
        let bound_operation = needs.workspace_operations().values().any(|demand| {
            demand.request().reservation().as_ref() == reservation
                && demand.request().index() == records
        });
        let bound_terminal = needs.repository_materializations().values().any(|request| {
            matches!(&request.kind, RepositoryMaterializationKind::GeneralWorkspace(realization)
                if realization.reservation().as_ref() == reservation)
        });
        if bound_operation || bound_terminal {
            observer.observe_writer_retry(WriterRetry::ReadyBoundRoot);
            return;
        }
        let namespace =
            slug_workspace_v2::PathObservationNamespace::Materialization(reservation.instance());
        let fresh_bound_paths = needs.path_observations().is_some_and(|paths| {
            paths.demands().iter().any(|demand| {
                demand.namespace() == namespace && self.path_observations.get(demand).is_none()
            })
        });
        observer.observe_writer_retry(WriterRetry::Waiting {
            lease: reservation.lease(),
            instance: reservation.instance().value(),
            repository: reservation.repository().as_str(),
            records,
            reservations: !needs.workspace_reservations().is_empty(),
            other_operations: !needs.workspace_operations().is_empty(),
            fresh_paths: self.has_fresh_path_observations(needs),
            fresh_bound_paths,
            fresh_environment: needs.repository_environment().is_some_and(|environment| {
                environment
                    .names()
                    .difference(&self.repository_environment_frontier)
                    .next()
                    .is_some()
            }),
        });
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn advance_workspace_stage_on_retry(
        &mut self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
    ) -> Result<bool, NativeDemandSessionError> {
        let runtime = self.runtime;
        let Some(config) = runtime.general_workspaces.as_ref() else {
            return Ok(false);
        };
        let Some(staging) = config.workspace_staging else {
            return Ok(false);
        };
        #[cfg(all(test, feature = "native-probe-observer"))]
        if self.owns_command_scope
            && let Some(observer) = runtime.probe_observer.as_ref()
        {
            self.observe_writer_retry(needs, staging.target.get(), observer);
        }
        let workspace = runtime.repository_materializer.workspace();
        if !self.owns_command_scope
            || needs.workspace_reservations().is_empty()
            || !needs.workspace_operations().is_empty()
            || !needs.source_snapshots().is_empty()
            || !needs.repository_materializations().is_empty()
            || !needs.repository_filesystem_operations().is_empty()
            || needs
                .workspace_reservations()
                .values()
                .any(|demand| demand.key().workspace() != workspace)
        {
            return Ok(false);
        }
        let Some(writer) = self
            .workspace_progress
            .as_ref()
            .and_then(|progress| progress.command.as_ref())
        else {
            return Ok(false);
        };
        if !writer.workspace_stage_ready(staging.target.get()) {
            return Ok(false);
        }
        #[cfg(all(test, feature = "native-probe-observer"))]
        let handoff = runtime.probe_observer.as_ref().and_then(|observer| {
            observer.workspace_progress_interval(
                crate::runtime::probe_observer::workspace_progress::Stage::WriterHandoff,
            )
        });
        let (origin, reservations_are_fresh) = self
            .workspace_input_ledger
            .prepare_workspace_handoff(writer.epoch(), workspace, needs)
            .map_err(|error| NativeDemandSessionError::Injection(error.into()))?;
        let previous = self.command_scope.clone().expect("owned command scope");
        previous
            .check_acquisition()
            .map_err(NativeDemandSessionError::SourceService)?;
        let registry = self.close_registry_epoch();
        // The retry has dropped its DICE transaction. Retain both job drains
        // until the former scope has irrevocably lost acquisition authority.
        let (_local, _dns) =
            runtime
                .runtime
                .block_on(command_source_work(Some(&previous), async {
                    runtime.dice.wait_for_idle().await;
                    if let Some(registry) = registry {
                        registry.wait_retired().await;
                    }
                    let local = close_local_registry_jobs(runtime).await?;
                    let dns = previous
                        .close_dns_jobs()
                        .await
                        .map_err(|error| NativeDemandSessionError::Computation(error.into()))?;
                    Ok((local, dns))
                }))?;
        let progress = self.workspace_progress.as_mut().expect("workspace writer");
        let writer = progress.command.take().expect("workspace writer");
        let source_epoch = progress.source_epoch.clone();
        self.workspace_input_ledger.forget_attempt();
        let token = self.repository_session;
        let retired = writer
            .retire_workspace_stage(&runtime.runtime, &|| {
                runtime.repository_materializer.session_is_active(token)
            })
            .map_err(|error| native::physical_at(&previous, "writer_handoff", None, error))?;
        self.workspace_input_ledger
            .retain_workspace_stage(
                &origin,
                &retired,
                &self.repository_results,
                staging.publications,
                previous.command_resources().expect("owned scope bank"),
            )
            .map_err(NativeDemandSessionError::Injection)?;
        let successor = runtime
            .repository_materializer
            .advance_workspace_stage(token, retired)
            .map_err(NativeDemandSessionError::Repository)?;
        // Abort cleanup uses the same successor scope as the actor even when
        // construction of the successor writer fails.
        self.command_scope = Some(successor.scope().clone());
        let archive_replay = progress.command_archive_replay.take();
        drop(self.workspace_progress.take());
        self.workspace_progress = NativeWorkspaceProgress::new(
            runtime,
            token,
            self.command_scope.as_ref(),
            Some(source_epoch),
            archive_replay,
            Some(successor),
        )?;
        #[cfg(test)]
        runtime
            .native_demand_sessions
            .record_trace(NativeDemandTestTrace::WorkspaceWriterStageAdvanced);
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(handoff) = handoff {
            handoff.finish();
        }
        // The retired writer's publications can satisfy an existing slot on
        // reevaluation. Carry only a wholly fresh reservation frontier into
        // normal admission under the successor scope.
        if reservations_are_fresh {
            let _progress = self.progress_general_workspace(needs, true)?;
            #[cfg(test)]
            if matches!(_progress, Some(NativeDemandProgress::Workspaces)) {
                runtime
                    .native_demand_sessions
                    .record_trace(NativeDemandTestTrace::WorkspaceWriterStageReserved);
                #[cfg(feature = "native-probe-observer")]
                if let Some(observer) = &runtime.probe_observer {
                    observer.record_staged_reservation_handoff();
                }
            }
        }
        Ok(true)
    }

    pub(super) fn finish_general_workspace(
        &mut self,
        request: Arc<RepositoryMaterializationRequest>,
    ) -> Result<RepositoryMaterializationResultEpoch, NativeDemandSessionError> {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if let Some(progress) = &mut self.workspace_progress {
            return progress.finish(
                self.runtime,
                self.repository_session,
                request,
                self.inputs.generations.repository,
                &self.repository_results,
            );
        }
        let _ = request;
        Err(refusal("general repository materialization is disabled"))
    }
    pub(super) fn retire_general_workspace(&mut self) -> Result<(), NativeDemandSessionError> {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if let Some(progress) = &mut self.workspace_progress {
            progress.retire()?;
        }
        self.workspace_input_ledger.retire_stage_inputs();
        Ok(())
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
async fn close_local_registry_jobs(
    runtime: &WorkspaceRuntime,
) -> Result<Option<crate::runtime::registry_io::LocalRegistryDrain<'_>>, NativeDemandSessionError> {
    let Some(jobs) = &runtime.local_registry_jobs else {
        return Ok(None);
    };
    jobs.close()
        .await
        .map(Some)
        .map_err(|error| NativeDemandSessionError::Computation(error.into()))
}

#[derive(Clone, Copy, Debug)]
pub(super) enum TerminalBuildPhase {
    Admitted,
    StartTransport,
    StageAction,
    PreCache,
    ProbeCache,
    PostMiss,
    CompleteAction,
    StageOutputs,
    FinishTransport,
    FinalRevision,
    FinalCertificate,
    Publish,
    Drain,
    Accept,
}

struct TerminalBuildPosition {
    completed: usize,
    phase: TerminalBuildPhase,
    action: Option<usize>,
}

struct TerminalBuildProgress {
    actions: usize,
    started: std::time::Instant,
    position: Mutex<TerminalBuildPosition>,
}

/// The attempt offers its exact terminal permit and waits while the driver
/// retires the preparation watchdog. The terminal future cannot run early.
#[derive(Default)]
pub(super) struct TerminalSourceHandoff {
    permit: tokio::sync::OnceCell<TerminalSourcePermit>,
    progress: std::sync::OnceLock<TerminalBuildProgress>,
    ready: tokio::sync::Notify,
    released: tokio::sync::Notify,
}

impl TerminalSourceHandoff {
    pub(super) fn start_progress(&self, actions: std::num::NonZeroUsize) {
        let progress = TerminalBuildProgress {
            actions: actions.get(),
            started: std::time::Instant::now(),
            position: Mutex::new(TerminalBuildPosition {
                completed: 0,
                phase: TerminalBuildPhase::Admitted,
                action: None,
            }),
        };
        assert!(
            self.progress.set(progress).is_ok(),
            "one terminal plan per attempt"
        );
    }

    pub(super) fn set_phase(&self, phase: TerminalBuildPhase) {
        self.record_phase(phase, None);
    }

    pub(super) fn set_action_phase(&self, phase: TerminalBuildPhase, action: usize) {
        self.record_phase(phase, Some(action));
    }

    fn record_phase(&self, phase: TerminalBuildPhase, action: Option<usize>) {
        if let Some(progress) = self.progress.get() {
            let mut position = progress.position.lock().unwrap();
            position.phase = phase;
            position.action = action;
        }
    }

    pub(super) fn action_completed(&self, index: usize) {
        if let Some(progress) = self.progress.get() {
            let mut position = progress.position.lock().unwrap();
            debug_assert_eq!(position.completed, index);
            debug_assert!(index < progress.actions);
            position.completed = index + 1;
        }
    }

    pub(super) fn report_failure<T>(
        &self,
        result: Result<T, NativeDemandSessionError>,
    ) -> Result<T, NativeDemandSessionError> {
        result.map_err(|error| {
            let Some(progress) = self.progress.get() else {
                return error;
            };
            let position = progress.position.lock().unwrap();
            NativeDemandSessionError::TerminalBuildAt {
                error: Box::new(error),
                progress: format!(
                    "terminal Build planned={} completed={} phase={:?} action={:?} elapsed_ms={}",
                    progress.actions,
                    position.completed,
                    position.phase,
                    position.action,
                    progress.started.elapsed().as_millis(),
                ),
            }
        })
    }

    pub(super) async fn enter(
        &self,
        permit: TerminalSourcePermit,
    ) -> Result<(), NativeDemandSessionError> {
        self.permit.set(permit).map_err(|_| {
            NativeDemandSessionError::SourceService(
                source_service::SourceServiceError::AcquisitionClosed,
            )
        })?;
        self.ready.notify_one();
        self.released.notified().await;
        Ok(())
    }

    pub(super) fn permit(&self) -> Option<&TerminalSourcePermit> {
        self.permit.get()
    }
}

#[test]
fn terminal_build_failure_reports_the_verified_completed_prefix() {
    let handoff = TerminalSourceHandoff::default();
    assert!(matches!(
        handoff.report_failure::<()>(Err(NativeDemandSessionError::Busy)),
        Err(NativeDemandSessionError::Busy)
    ));

    handoff.start_progress(std::num::NonZeroUsize::new(3).unwrap());
    handoff.set_action_phase(TerminalBuildPhase::StageAction, 0);
    handoff.action_completed(0);
    handoff.set_action_phase(TerminalBuildPhase::PostMiss, 1);
    let original =
        NativeDemandSessionError::SourceService(source_service::SourceServiceError::WorkDeadline);
    let NativeDemandSessionError::TerminalBuildAt { error, progress } =
        handoff.report_failure::<()>(Err(original)).unwrap_err()
    else {
        panic!("terminal failure must report its progress");
    };
    assert!(matches!(
        *error,
        NativeDemandSessionError::SourceService(source_service::SourceServiceError::WorkDeadline)
    ));
    assert!(
        progress.starts_with("terminal Build planned=3 completed=1 phase=PostMiss action=Some(1)")
    );
}

pub(super) async fn command_attempt_source_work<T>(
    scope: Option<&Arc<source_service::SourceServiceScope>>,
    handoff: &TerminalSourceHandoff,
    future: impl std::future::Future<Output = Result<T, NativeDemandSessionError>>,
) -> Result<T, NativeDemandSessionError> {
    let scope = scope.ok_or(NativeDemandSessionError::SourceService(
        source_service::SourceServiceError::ForeignScope,
    ))?;
    tokio::pin!(future);
    tokio::select! {
        biased;
        _ = handoff.ready.notified() => {}
        refusal = source_work_refusal(scope) => return Err(refusal),
        outcome = &mut future => {
            let value = outcome?;
            scope.check().map_err(NativeDemandSessionError::SourceService)?;
            return Ok(value);
        }
    }
    let permit = handoff
        .permit()
        .expect("the handoff announces an owned permit");
    if !permit.belongs_to(scope) {
        return Err(NativeDemandSessionError::SourceService(
            source_service::SourceServiceError::ForeignScope,
        ));
    }
    handoff.released.notify_one();
    permit
        .run(async {
            // The first branch both prechecks the permit's clock and drives its
            // timer. Once a poll completes publication, preserve that result.
            tokio::select! {
                biased;
                refusal = source_work_refusal(scope) => Err(refusal),
                outcome = future => outcome,
            }
        })
        .await
}

async fn source_work_refusal(
    scope: &Arc<source_service::SourceServiceScope>,
) -> NativeDemandSessionError {
    command_source_work(Some(scope), std::future::pending::<Result<(), _>>())
        .await
        .expect_err("a source watchdog never completes successfully")
}

pub(super) async fn command_source_work<T>(
    scope: Option<&Arc<source_service::SourceServiceScope>>,
    future: impl std::future::Future<Output = Result<T, NativeDemandSessionError>>,
) -> Result<T, NativeDemandSessionError> {
    let Some(scope) = scope else {
        return future.await;
    };
    let mut outcome = None;
    let remaining = scope
        .work_deadline()
        .saturating_duration_since(std::time::Instant::now());
    let completion = scope
        .during(remaining, async {
            outcome = Some(future.await);
            Ok(())
        })
        .await;
    match outcome {
        Some(Err(primary)) => Err(primary),
        Some(Ok(value)) => completion
            .map(|()| value)
            .map_err(NativeDemandSessionError::SourceService),
        None => Err(NativeDemandSessionError::SourceService(
            completion.err().expect("unfinished command work refused"),
        )),
    }
}

pub(super) async fn command_source_cleanup<T>(
    scope: Option<&Arc<source_service::SourceServiceScope>>,
    future: impl std::future::Future<Output = Result<T, NativeDemandSessionError>>,
) -> Result<T, NativeDemandSessionError> {
    command_source_cleanup_with_terminal(scope, None, future).await
}

pub(super) async fn command_source_cleanup_with_terminal<T>(
    scope: Option<&Arc<source_service::SourceServiceScope>>,
    terminal: Option<&TerminalSourcePermit>,
    future: impl std::future::Future<Output = Result<T, NativeDemandSessionError>>,
) -> Result<T, NativeDemandSessionError> {
    if terminal.is_some_and(|permit| !scope.is_some_and(|scope| permit.belongs_to(scope))) {
        return Err(NativeDemandSessionError::SourceService(
            source_service::SourceServiceError::ForeignScope,
        ));
    }
    let Some(scope) = scope else {
        return future.await;
    };
    let mut outcome = None;
    let cleanup = scope.during_cleanup(async {
        outcome = Some(future.await);
        Ok(())
    });
    let completion = match terminal {
        Some(permit) => permit.run(cleanup).await,
        None => cleanup.await,
    };
    match outcome {
        Some(Err(primary)) => Err(primary),
        Some(Ok(value)) => completion
            .map(|()| value)
            .map_err(NativeDemandSessionError::SourceService),
        None => Err(NativeDemandSessionError::SourceService(
            completion
                .err()
                .expect("unfinished command cleanup refused"),
        )),
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) use native::GeneralWorkspaceRuntime;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) use native::NativeWorkspaceProgress;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod native {
    use std::num::NonZeroUsize;

    use slug_bzlmod_v2::RepositoryWorkspaceOperation;
    use slug_bzlmod_v2::RepositoryWorkspaceReservation;
    use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
    use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
    use starlark_map::small_map::BoundedMapError;

    use super::*;
    use crate::runtime::repository_io::process_views::OperationSelection;
    use crate::runtime::repository_io::reservations::ReservedRepositoryWorkspace;
    use crate::runtime::repository_io::reservations::WorkspaceAdmissionLimits;
    use crate::runtime::repository_io::reservations::WorkspaceStageSuccessor;
    use crate::runtime::repository_physical_root::ArchiveReplay;
    use crate::runtime::repository_physical_root::PhysicalRootError;
    use crate::runtime::repository_physical_root::RepositoryProcessJobDrain;
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResources;
    use crate::runtime::repository_physical_root::RepositoryWorkspaceCommand;
    use crate::runtime::repository_physical_root::ResourceCredit;

    #[derive(Clone, Copy)]
    pub(super) struct WorkspaceStaging {
        pub(super) target: NonZeroUsize,
        pub(super) publications: NonZeroUsize,
        pub(super) work: source_service::SourceWorkBudget,
        pub(super) allow_network: bool,
    }

    #[derive(Clone, Copy)]
    pub(super) enum WorkspaceDispatch {
        Standard,
        Staged(NonZeroUsize),
        Paths,
    }

    impl WorkspaceDispatch {
        fn reservation_limit(self, live_tickets: usize) -> usize {
            match self {
                Self::Standard => usize::MAX,
                // One extra slot permits dependency progress when the active
                // cohort has no runnable work and cannot yet retire.
                Self::Staged(target) => target.get().saturating_sub(live_tickets).max(1),
                Self::Paths => 0,
            }
        }
    }

    pub(in crate::runtime::dice) struct GeneralWorkspaceRuntime {
        pub(super) resources: Arc<RepositoryRootResources>,
        pub(super) limits: RepositoryWorkspaceRetentionLimits,
        pub(super) workspace_staging: Option<WorkspaceStaging>,
        pub(super) _archive_replay: Option<Arc<ArchiveReplay>>,
        pub(super) launcher: RepositoryWorkspaceLauncher,
        #[cfg(test)]
        pub(super) probe: Option<GeneralWorkspaceProbe>,
    }
    impl GeneralWorkspaceRuntime {
        pub(in crate::runtime::dice) fn archive_retained_bank(&self) -> &Arc<RepositoryRootResources> {
            &self.resources
        }

        pub(in crate::runtime::dice) fn attach_stage_custody(
            &mut self,
            fd: std::os::fd::OwnedFd,
            deadline: std::time::Instant,
        ) -> anyhow::Result<crate::runtime::InstalledStageCustody> {
            match &mut self.launcher {
                RepositoryWorkspaceLauncher::Installed(platform) => {
                    Ok(platform.attach_custody(fd, deadline).map_err(physical)?)
                }
                #[cfg(any(test, feature = "repository-workspace-test-support"))]
                RepositoryWorkspaceLauncher::TestFixture => {
                    anyhow::bail!("expected protected repository launcher")
                }
            }
        }

        pub(in crate::runtime::dice) fn has_installed_qualification_custody(&self) -> bool {
            matches!(&self.launcher, RepositoryWorkspaceLauncher::Installed(platform)
                if platform.has_qualification_custody())
        }

        pub(in crate::runtime::dice) fn has_installed_cquery_staging(&self) -> bool {
            self.workspace_staging.is_some()
                && matches!(self.launcher, RepositoryWorkspaceLauncher::Installed(_))
        }

        pub(in crate::runtime::dice) fn has_unstaged_installed_launcher(&self) -> bool {
            self.workspace_staging.is_none()
                && matches!(self.launcher, RepositoryWorkspaceLauncher::Installed(_))
        }

        pub(in crate::runtime::dice) fn installed_with_cquery_staging(
            helper: &'static [u8],
            retain_decoded_archives: bool,
        ) -> anyhow::Result<Self> {
            let mut runtime = Self::installed(helper, retain_decoded_archives)?;
            runtime.workspace_staging = Some(WorkspaceStaging {
                target: const { NonZeroUsize::new(24).unwrap() },
                publications: const { NonZeroUsize::new(512).unwrap() },
                work: source_service::SourceWorkBudget::staged_cquery_qualification(),
                allow_network: false,
            });
            Ok(runtime)
        }

        pub(in crate::runtime::dice) fn installed(
            helper: &'static [u8],
            retain_decoded_archives: bool,
        ) -> anyhow::Result<Self> {
            let resources =
                RepositoryRootResourceLimits::new(512 * 1024 * 1024, 512, 8 * 1024 * 1024 * 1024)
                    .and_then(RepositoryRootResources::new)
                    .map_err(physical)?;
            let limits = repository_workspace_retention_limits()
                .map_err(|error| anyhow::anyhow!("workspace policy: {error:?}"))?;
            let launcher =
                InstalledProcessPlatform::acquire(resources.clone(), helper).map_err(physical)?;
            let archive_replay = retain_decoded_archives
                .then(|| resources.enable_archive_replay(limits.max_roots()))
                .transpose()
                .map_err(physical)?;
            Ok(Self {
                resources,
                limits,
                workspace_staging: None,
                _archive_replay: archive_replay,
                launcher: RepositoryWorkspaceLauncher::Installed(launcher),
                #[cfg(test)]
                probe: None,
            })
        }
    }

    #[cfg(test)]
    pub(super) struct GeneralWorkspaceProbe {
        pub(super) stage: Arc<std::sync::atomic::AtomicUsize>,
        pub(super) hold_before_hello: bool,
        pub(super) retirement: Arc<
            Mutex<
                Option<
                    crate::runtime::repository_physical_root::RepositoryWorkspaceRetirementObserver,
                >,
            >,
        >,
    }
    pub(in crate::runtime::dice) struct NativeWorkspaceProgress {
        pub(super) command: Option<RepositoryWorkspaceCommand>,
        retirement: crate::runtime::repository_physical_root::RepositoryWorkspaceRetirementObserver,
        tickets: SmallMap<Arc<RepositoryWorkspaceStableKey>, ReservedRepositoryWorkspace>,
        ticket_storage: Option<ResourceCredit>,
        scope: Arc<source_service::SourceServiceScope>,
        resources: Arc<RepositoryRootResources>,
        max_roots: usize,
        pub(super) source_epoch: Arc<slug_bzlmod_v2::RepositorySourceSnapshotEpoch>,
        // Verified decoded bytes are owned by the request. Each writer still
        // verifies its current pinned input against its own acquisition scope.
        pub(super) command_archive_replay: Option<Arc<ArchiveReplay>>,
        _credit: ResourceCredit,
    }
    fn physical(error: PhysicalRootError) -> NativeDemandSessionError {
        NativeDemandSessionError::RepositoryWorkspace(error)
    }

    type OperationContext = (&'static str, usize);

    fn operation_context(
        operation: &RepositoryWorkspaceOperation,
        index: usize,
    ) -> OperationContext {
        let kind = match operation {
            RepositoryWorkspaceOperation::File { .. } => "File",
            RepositoryWorkspaceOperation::Template { .. } => "Template",
            RepositoryWorkspaceOperation::Symlink { .. } => "Symlink",
            RepositoryWorkspaceOperation::Read(_) => "Read",
            RepositoryWorkspaceOperation::Exists(_) => "Exists",
            RepositoryWorkspaceOperation::Archive(_) => "Archive",
            RepositoryWorkspaceOperation::Delete(_) => "Delete",
            RepositoryWorkspaceOperation::Execute(_) => "Execute",
        };
        (kind, index)
    }

    pub(super) fn physical_at(
        scope: &source_service::SourceServiceScope,
        stage: &'static str,
        operation: Option<OperationContext>,
        error: PhysicalRootError,
    ) -> NativeDemandSessionError {
        if (error.is_resource()
            || matches!(
                &error,
                PhysicalRootError::XzArchiveRetained(_)
                    | PhysicalRootError::SourceService(
                        source_service::SourceServiceError::RetainedBytes { .. }
                    )
            ))
            && scope.installed_cquery_progress().is_some()
        {
            NativeDemandSessionError::RepositoryWorkspaceAt {
                error,
                stage,
                operation,
                source_selection: None,
            }
        } else {
            physical(error)
        }
    }

    fn physical_acquisition_error(
        error: PhysicalRootError,
        scope: &source_service::SourceServiceScope,
        stage: &'static str,
        operation: Option<OperationContext>,
        repository: &slug_identity_v2::CanonicalRepoName,
        acquisition: impl FnOnce() -> String,
    ) -> NativeDemandSessionError {
        if !matches!(
            error,
            PhysicalRootError::SourceService(
                source_service::SourceServiceError::NetworkDisabled
                    | source_service::SourceServiceError::Limit(
                        source_service::SourceCounter::SourceAttempts,
                    )
            )
        ) || scope.installed_cquery_progress().is_none()
        {
            return physical_at(scope, stage, operation, error);
        }
        let error = physical(error);
        let name = repository.as_str();
        let suffix = if name.len() > 128 { "..." } else { "" };
        let message = format!(
            "{error} while acquiring {} for @@{name:.128}{suffix}",
            acquisition()
        );
        NativeDemandSessionError::Computation(anyhow::Error::new(error).context(message))
    }

    impl NativeWorkspaceProgress {
        fn stage_error(
            &self,
            stage: &'static str,
            operation: Option<OperationContext>,
        ) -> impl Fn(PhysicalRootError) -> NativeDemandSessionError + '_ {
            move |error| physical_at(&self.scope, stage, operation, error)
        }

        #[cfg(all(test, feature = "native-probe-observer"))]
        pub(super) fn source_attempt_budget_at_refusal(&self) -> Option<(u64, u64, u64)> {
            self.scope.source_attempt_budget_at_refusal()
        }

        pub(in crate::runtime::dice) fn execute_native_selected_view(
            &mut self,
            runtime: &WorkspaceRuntime,
            token: super::super::super::repository_io::RepositorySessionToken,
            view: crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease,
            replay: Option<&mut crate::runtime::repository_physical_root::SelectedProcessReplay>,
            keep_base: bool,
        ) -> Result<
            crate::runtime::repository_physical_root::SelectedProcessObservation,
            NativeDemandSessionError,
        > {
            let command = self
                .command
                .take()
                .ok_or_else(|| refusal("workspace command was consumed"))?;
            let (command, observation) = runtime
                .runtime
                .block_on(
                    command.execute_native_selected_view(view, replay, keep_base, &|| {
                        runtime.repository_materializer.session_is_active(token)
                    }),
                )
                .map_err(self.stage_error("selected_execute", None))?;
            self.command = Some(command);
            Ok(observation)
        }

        pub(in crate::runtime::dice) fn authorize_selected_process_replay(
            &self,
            runtime: &WorkspaceRuntime,
            token: super::super::super::repository_io::RepositorySessionToken,
            observation: &mut crate::runtime::repository_physical_root::SelectedProcessObservation,
            previous: Option<&crate::runtime::repository_physical_root::SelectedProcessReplay>,
        ) -> Result<
            crate::runtime::repository_physical_root::SelectedProcessReplay,
            NativeDemandSessionError,
        > {
            let command = self
                .command
                .as_ref()
                .ok_or_else(|| refusal("workspace command was consumed"))?;
            command
                .authorize_selected_process_replay(
                    observation,
                    previous,
                    &runtime.scratch_resources,
                    &|| runtime.repository_materializer.session_is_active(token),
                )
                .map_err(self.stage_error("selected_replay_authorization", None))
        }

        pub(in crate::runtime::dice) fn replay_comparison_state(
            &self,
            scope: &Arc<source_service::SourceServiceScope>,
        ) -> Option<(u64, &'static str, usize, usize)> {
            self.command.as_ref()?.replay_comparison_state(scope)
        }

        #[cfg(test)]
        pub(in crate::runtime::dice) fn admit_replay_comparison_for_test(
            &mut self,
            scope: &Arc<source_service::SourceServiceScope>,
            lease: u64,
            active: &dyn Fn() -> bool,
        ) -> Result<usize, PhysicalRootError> {
            let resources = &self.resources;
            self.command
                .as_mut()
                .ok_or(PhysicalRootError::Reservation)?
                .with_view_comparison(lease, resources, scope, active, |_| {
                    Ok(resources.retained_descriptor_budget().used_bytes())
                })
        }

        pub(in crate::runtime::dice) fn park_selected_replay_comparison(
            &mut self,
            scope: &Arc<source_service::SourceServiceScope>,
        ) -> Result<(), NativeDemandSessionError> {
            let result = self
                .command
                .as_mut()
                .ok_or_else(|| refusal("workspace command was consumed"))?
                .park_selected_replay_comparison(scope);
            result.map_err(self.stage_error("selected_replay_credit", None))
        }

        #[cfg(test)]
        pub(in crate::runtime::dice) fn attach_native_tool_trees(
            &mut self,
            runtime: &WorkspaceRuntime,
            token: super::super::super::repository_io::RepositorySessionToken,
            view: crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease,
        ) -> Result<
            Option<crate::runtime::repository_physical_root::SelectedWorkspace>,
            NativeDemandSessionError,
        > {
            let command = self
                .command
                .take()
                .ok_or_else(|| refusal("workspace command was consumed"))?;
            let (command, attached) = runtime
                .runtime
                .block_on(command.attach_native_tool_trees(view, &|| {
                    runtime.repository_materializer.session_is_active(token)
                }))
                .map_err(physical)?;
            self.command = Some(command);
            Ok(attached)
        }

        pub(super) async fn close_process_jobs(
            &self,
        ) -> Result<RepositoryProcessJobDrain<'_>, NativeDemandSessionError> {
            self.retirement
                .close_process_jobs()
                .await
                .map_err(|error| physical(PhysicalRootError::Io(error)))
        }

        pub(in crate::runtime::dice) fn new(
            runtime: &WorkspaceRuntime,
            token: super::super::super::repository_io::RepositorySessionToken,
            command_scope: Option<&Arc<source_service::SourceServiceScope>>,
            source_epoch: Option<Arc<slug_bzlmod_v2::RepositorySourceSnapshotEpoch>>,
            command_archive_replay: Option<Arc<ArchiveReplay>>,
            successor: Option<WorkspaceStageSuccessor>,
        ) -> Result<Option<Self>, NativeDemandSessionError> {
            let Some(config) = &runtime.general_workspaces else {
                return Ok(None);
            };
            #[cfg(test)]
            runtime
                .native_demand_sessions
                .mark_workspace_stage("native_admission");
            let scope = command_scope
                .ok_or_else(|| refusal("general workspace requires original command scope"))?
                .clone();
            scope
                .check_acquisition()
                .map_err(NativeDemandSessionError::SourceService)?;
            let max_roots = config.limits.max_roots();
            let bytes = std::mem::size_of::<Self>() + 32768;
            let admission_error = |error| physical_at(&scope, "native_admission", None, error);
            let credit = config
                .resources
                .reserve(bytes, 0, 0)
                .map_err(admission_error)?;
            let admission = match config.workspace_staging {
                Some(staging) => {
                    WorkspaceAdmissionLimits::staged(config.limits, staging.publications)
                        .map_err(NativeDemandSessionError::Repository)?
                }
                None => config.limits.into(),
            };
            let lease = runtime
                .repository_materializer
                .begin_general_workspace(token, config.resources.clone(), admission, &scope)
                .map_err(NativeDemandSessionError::Repository)?;
            let command = RepositoryWorkspaceCommand::new_with_launcher(
                runtime.repository_materializer.workspace().clone(),
                lease,
                config.limits,
                config.resources.clone(),
                scope.clone(),
                config.launcher.clone(),
                successor,
                &|| runtime.repository_materializer.session_is_active(token),
            )
            .map_err(admission_error)?;
            let retirement = command.retirement_observer();
            #[cfg(test)]
            let command = if let Some(probe) = &config.probe {
                *probe
                    .retirement
                    .lock()
                    .expect("retirement probe mutex poisoned") = Some(retirement.clone());
                command.with_process_probe_for_test(probe.stage.clone(), probe.hold_before_hello)
            } else {
                command
            };
            // A managed daemon may already own replay for this bank. A
            // transient command moves its optional owner between writers.
            let command_archive_replay = command_archive_replay
                .or_else(|| config.resources.enable_archive_replay(max_roots).ok());
            Ok(Some(Self {
                command: Some(command),
                retirement,
                tickets: SmallMap::new(),
                ticket_storage: None,
                scope,
                resources: config.resources.clone(),
                max_roots,
                source_epoch: if let Some(epoch) = source_epoch {
                    epoch
                } else {
                    Arc::new(
                        slug_bzlmod_v2::RepositorySourceSnapshotEpoch::fresh(
                            runtime.repository_materializer.workspace().clone(),
                            lease,
                        )
                        .map_err(|_| refusal("invalid source snapshot epoch"))?,
                    )
                },
                command_archive_replay,
                _credit: credit,
            }))
        }
        pub(in crate::runtime::dice) fn source_selection_credit(
            &self,
            bytes: usize,
        ) -> Result<ResourceCredit, NativeDemandSessionError> {
            self.resources
                .reserve(bytes, 0, 0)
                .map_err(self.stage_error("source_selection", None))
        }
        pub(super) fn retire(&mut self) -> Result<(), NativeDemandSessionError> {
            let deadline = self
                .scope
                .cleanup_deadline_checked()
                .map_err(NativeDemandSessionError::SourceService)?;
            // Native semantic projections retire while the command/actor data
            // owners still cover their canonical tree allocations.
            self.source_epoch = Arc::new(slug_bzlmod_v2::RepositorySourceSnapshotEpoch::revoked());
            drop(self.command.take());
            if !self.retirement.wait_until(deadline) {
                return Err(NativeDemandSessionError::SourceService(
                    source_service::SourceServiceError::CleanupDeadline,
                ));
            }
            // Drop provisional claims before the materializer retires its rows.
            drop(std::mem::take(&mut self.tickets));
            drop(self.ticket_storage.take());
            Ok(())
        }

        fn reserve_ticket_slot(&mut self) -> Result<(), PhysicalRootError> {
            let capacity = self.tickets.capacity();
            if self.tickets.len() < capacity {
                return Ok(());
            }
            let next = capacity.saturating_mul(2).max(4).min(self.max_roots);
            if next <= capacity {
                return Err(PhysicalRootError::Resource);
            }
            // Pay for the replacement while the old map still owns its claims.
            let mut credit = None;
            let mut grown = SmallMap::try_with_capacity_bounded(next, &mut |_, bytes| {
                credit = Some(self.resources.reserve(bytes, 0, 0)?);
                Ok(())
            })
            .map_err(|error| match error {
                BoundedMapError::Operation(error) => error,
                _ => PhysicalRootError::Resource,
            })?;
            for (key, ticket) in std::mem::take(&mut self.tickets).into_iter_hashed() {
                grown.insert_hashed_unique_unchecked(key, ticket);
            }
            self.tickets = grown;
            self.ticket_storage = credit;
            Ok(())
        }

        pub(super) fn request_equal(
            &self,
            left: &RepositoryMaterializationRequest,
            right: &RepositoryMaterializationRequest,
            active: &dyn Fn() -> bool,
        ) -> Result<bool, NativeDemandSessionError> {
            let comparison_error = self.stage_error("request_comparison", None);
            crate::runtime::repository_physical_root::ViewComparison::new(
                &self.resources,
                &self.scope,
                active,
            )
            .map_err(&comparison_error)?
            .request_equal(left, right)
            .map_err(comparison_error)
        }
        fn ticket(
            &self,
            reservation: &RepositoryWorkspaceReservation,
        ) -> Result<&ReservedRepositoryWorkspace, NativeDemandSessionError> {
            self.tickets
                .values()
                .find(|ticket| ticket.reservation().as_ref() == reservation)
                .ok_or_else(|| refusal("workspace operation has no exact reservation ticket"))
        }
        fn bind_pending_root(
            &mut self,
            runtime: &WorkspaceRuntime,
            token: super::super::super::repository_io::RepositorySessionToken,
            reservation: &RepositoryWorkspaceReservation,
            operation: Option<OperationContext>,
        ) -> Result<(), NativeDemandSessionError> {
            let needed = self
                .command
                .as_ref()
                .ok_or_else(|| refusal("workspace command was consumed"))?
                .root_binding_needed(reservation)
                .map_err(self.stage_error("bootstrap", operation))?;
            if !needed {
                return Ok(());
            }
            let reservation = self.ticket(reservation)?.reservation().clone();
            let command = self
                .command
                .take()
                .ok_or_else(|| refusal("workspace command was consumed"))?;
            #[cfg(test)]
            runtime
                .native_demand_sessions
                .mark_workspace_stage("bootstrap");
            self.command = Some(
                runtime
                    .runtime
                    .block_on(command.bind_claimed_root(
                        &reservation,
                        &self.resources,
                        &self.scope,
                        &|| runtime.repository_materializer.session_is_active(token),
                    ))
                    .map_err(self.stage_error("bootstrap", operation))?,
            );
            Ok(())
        }
        fn selected(
            &self,
            demand: &slug_bzlmod_v2::RepositoryWorkspaceOperationDemand,
            operation: Option<OperationContext>,
        ) -> Result<OperationSelection, NativeDemandSessionError> {
            let entries = demand.selected_entries();
            let dynamic = entries.iter().try_fold(0usize, |total, entry| {
                let result = match &entry.result {
                    RepositoryMaterializationResult::Success(
                        slug_bzlmod_v2::RepositoryMaterializationSuccess::Immutable {
                            generation_root,
                            ..
                        },
                    ) => generation_root.capacity(),
                    RepositoryMaterializationResult::Success(_) => 0,
                    RepositoryMaterializationResult::SpecError(message)
                    | RepositoryMaterializationResult::MaterializationError { message, .. }
                    | RepositoryMaterializationResult::TransportError { message, .. } => {
                        message.capacity()
                    }
                };
                total
                    .checked_add(
                        result
                            .checked_add(entry.request.id.canonical_repo.retained_capacity_bytes())
                            .and_then(|n| n.checked_mul(4))
                            .ok_or_else(|| refusal("workspace selection storage overflow"))?,
                    )
                    .ok_or_else(|| refusal("workspace selection storage overflow"))
            })?;
            let bytes = entries
                .len()
                .checked_mul(
                    8 * std::mem::size_of::<slug_bzlmod_v2::RepositoryMaterializationEpochEntry>()
                        + 4 * std::mem::size_of::<Arc<RepositoryMaterializationRequest>>()
                        + 256,
                )
                .and_then(|n| n.checked_add(dynamic))
                .and_then(|n| n.checked_add(4096))
                .ok_or_else(|| refusal("workspace selection storage overflow"))?;
            let credit = self
                .resources
                .reserve(bytes, 0, 0)
                .map_err(self.stage_error("operation_selection", operation))?;
            let requests = entries.iter().map(|entry| entry.request.clone()).collect();
            let epoch = RepositoryMaterializationResultEpoch::new(
                demand.request().reservation().workspace().clone(),
                entries.iter().cloned(),
            )
            .map_err(|_| refusal("workspace selected epoch is invalid"))?;
            Ok(OperationSelection::new(requests, epoch, credit))
        }
        /// Validate the whole General/Source frontier. Only reservations this
        /// dispatch can issue use live root capacity in this stage.
        pub(super) fn preflight_root_capacity(
            &self,
            workspace: &NormalizedAbsolutePath,
            needs: &slug_bzlmod_v2::SourcePreparationNeeds,
            dispatch: WorkspaceDispatch,
        ) -> Result<(), NativeDemandSessionError> {
            let reservations_to_issue = needs
                .workspace_reservations()
                .keys()
                .filter(|key| !self.tickets.contains_key(*key))
                .take(dispatch.reservation_limit(self.tickets.len()))
                .count();
            if needs.workspace_operations().len() > self.max_roots
                || self
                    .tickets
                    .len()
                    .checked_add(reservations_to_issue)
                    .is_none_or(|count| count > self.max_roots)
            {
                return Err(refusal("workspace demand count exceeds policy"));
            }
            // Validate the complete frontier before setup or mutation. The pure
            // carrier's source declarations are independent of argv/manifest.
            for demand in needs.workspace_reservations().values() {
                if demand.key().workspace() != workspace {
                    return Err(refusal("foreign workspace reservation demand"));
                }
                if let Some(ticket) = self.tickets.get(demand.key()) {
                    if !demand.matches(ticket.reservation()) {
                        return Err(refusal("workspace reservation demand changed"));
                    }
                }
            }
            let fresh_sources =
                needs
                    .source_snapshots()
                    .values()
                    .try_fold(0usize, |count, request| {
                        if request.workspace() != workspace
                            || Some(request.lease()) != self.source_epoch.lease()
                        {
                            return Err(refusal("foreign source snapshot demand"));
                        }
                        let existing = self
                            .source_epoch
                            .find(request)
                            .map_err(|_| refusal("source snapshot demand changed"))?;
                        Ok(count + usize::from(existing.is_none()))
                    })?;
            let writer_lease = self
                .command
                .as_ref()
                .and_then(|writer| writer.epoch().lease());
            let stage_sources = self
                .source_epoch
                .states()
                .into_iter()
                .flatten()
                .filter(|state| writer_lease == Some(state.reservation().lease()))
                .count();
            let roots = self
                .tickets
                .len()
                .checked_add(stage_sources)
                .and_then(|n| n.checked_add(fresh_sources))
                .and_then(|n| n.checked_add(reservations_to_issue))
                .ok_or_else(|| refusal("combined source root count overflow"))?;
            if roots > self.max_roots {
                return Err(refusal("combined source root count exceeds policy"));
            }
            Ok(())
        }
        // A false result leaves this authenticated frontier for the ordinary
        // materialization phase, which can finalize a completed writable root.
        pub(super) fn progress(
            &mut self,
            runtime: &WorkspaceRuntime,
            token: super::super::super::repository_io::RepositorySessionToken,
            needs: &slug_bzlmod_v2::SourcePreparationNeeds,
            environment: &slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
            distdirs: &crate::runtime::ArchiveDistdirPolicy,
            dispatch: WorkspaceDispatch,
        ) -> Result<bool, NativeDemandSessionError> {
            #[cfg(all(test, feature = "native-probe-observer"))]
            use crate::runtime::probe_observer::workspace_progress::Stage;
            #[cfg(all(test, feature = "native-probe-observer"))]
            let span = |stage| {
                runtime
                    .probe_observer
                    .as_ref()
                    .and_then(|observer| observer.workspace_progress_span(stage))
            };
            #[cfg(all(test, feature = "native-probe-observer"))]
            let preflight = span(Stage::Preflight);
            #[cfg(test)]
            runtime
                .native_demand_sessions
                .mark_workspace_stage("frontier_preflight");
            self.scope
                .check_acquisition()
                .map_err(NativeDemandSessionError::SourceService)?;
            self.preflight_root_capacity(
                runtime.repository_materializer.workspace(),
                needs,
                dispatch,
            )?;
            let active = || runtime.repository_materializer.session_is_active(token);
            let mut comparison = None;
            for demand in needs.workspace_operations().values() {
                let request = demand.request();
                let operation = Some(operation_context(request.operation(), request.index()));
                let scope = &self.scope;
                let preflight_error =
                    |error| physical_at(scope, "frontier_preflight", operation, error);
                self.ticket(demand.request().reservation())?;
                self.command
                    .as_ref()
                    .ok_or_else(|| refusal("workspace command was consumed"))?
                    .validate_frontier_request(
                        demand.request(),
                        &self.scope,
                        &active,
                        &mut comparison,
                    )
                    .map_err(&preflight_error)?;
                if let RepositoryWorkspaceOperation::Execute(execute) = demand.request().operation()
                {
                    if execute.environment() != environment {
                        return Err(NativeDemandSessionError::ExecuteEnvironmentMismatch);
                    }
                    let selected = self.selected(demand, operation)?;
                    let command = self
                        .command
                        .as_mut()
                        .ok_or_else(|| refusal("workspace command was consumed"))?;
                    let checked = runtime
                        .repository_materializer
                        .selected_process_sources(
                            token,
                            &selected.requests,
                            &selected.epoch,
                            demand.declared_sources(),
                            scope,
                            &active,
                            Some(&mut *command),
                        )
                        .map_err(&preflight_error)?;
                    checked
                        .validate_manifest(
                            execute.read_views(),
                            demand.request().reservation(),
                            &self.resources,
                            scope,
                            &active,
                            command,
                        )
                        .map_err(preflight_error)?;
                }
                // Authenticate the complete current Source epoch independently
                // of the exact prefix that may grant this operation access.
                let selected = self.selected(demand, operation)?;
                runtime
                    .repository_materializer
                    .pin_selected_roots(
                        token,
                        &selected.requests,
                        &selected.epoch,
                        &self.source_epoch,
                        &runtime.source_readers,
                    )
                    .map_err(|error| {
                        // The checked lease construction can cross the command deadline.
                        // Preserve its recorded Source failure and the actual selection error.
                        self.scope.first_error().map_or_else(
                            || {
                                NativeDemandSessionError::Computation(anyhow::anyhow!(
                                    "workspace source declaration preflight refused: {error}"
                                ))
                            },
                            NativeDemandSessionError::SourceService,
                        )
                    })?;
            }
            drop(comparison);
            #[cfg(all(test, feature = "native-probe-observer"))]
            if let Some(preflight) = preflight {
                preflight.finish();
            }
            // A fresh path observation can unblock a bound root before we
            // start more sibling work. The complete frontier was validated.
            if matches!(dispatch, WorkspaceDispatch::Paths) {
                return Ok(false);
            }
            if needs.repository_materializations().values().any(|request| {
                matches!(
                    request.kind,
                    RepositoryMaterializationKind::GeneralWorkspace(_)
                )
            }) {
                return Ok(false);
            }

            let mut advanced = false;
            let mut spare_slots = self.max_roots - needs.workspace_operations().len();
            let mut demands = needs.workspace_operations().values();
            let mut first_pending = None;
            loop {
                let demand = match demands.next() {
                    Some(demand) => {
                        if self
                            .command
                            .as_ref()
                            .ok_or_else(|| refusal("workspace command was consumed"))?
                            .root_binding_needed(demand.request().reservation())
                            .map_err(physical)?
                        {
                            first_pending.get_or_insert(demand);
                            continue;
                        }
                        demand
                    }
                    None if advanced => break,
                    None => {
                        // A fresh evaluation can now expose a terminal root
                        // before we debit another full writable backing.
                        let Some(demand) = first_pending.take() else {
                            break;
                        };
                        let request = demand.request();
                        let operation =
                            Some(operation_context(request.operation(), request.index()));
                        let project_archive = self
                            .command
                            .as_ref()
                            .ok_or_else(|| refusal("workspace command was consumed"))?
                            .can_project_pending_archive(request)
                            .map_err(self.stage_error("archive_projection", operation))?;
                        if !project_archive {
                            self.bind_pending_root(
                                runtime,
                                token,
                                request.reservation(),
                                operation,
                            )?;
                        }
                        #[cfg(test)]
                        if project_archive {
                            runtime.native_demand_sessions.record_trace(
                                NativeDemandTestTrace::FirstArchiveProjectionSelected,
                            );
                        }
                        demand
                    }
                };
                let tail_count = demand.file_tail().len().min(spare_slots);
                spare_slots -= tail_count;
                let operations = std::iter::once(demand.request().operation())
                    .chain(&demand.file_tail()[..tail_count]);
                for (offset, operation) in operations.enumerate() {
                    #[cfg(all(test, feature = "native-probe-observer"))]
                    let operation_span = span(Stage::operation(operation));
                    let before = self
                        .command
                        .as_ref()
                        .ok_or_else(|| refusal("workspace command was consumed"))?
                        .epoch()
                        .transcripts()
                        .unwrap()
                        .iter()
                        .find(|transcript| {
                            transcript.reservation() == demand.request().reservation()
                        })
                        .ok_or_else(|| refusal("workspace operation has no transcript"))?
                        .records()
                        .len();
                    let command = self
                        .command
                        .take()
                        .ok_or_else(|| refusal("workspace command was consumed"))?;
                    let request = if offset == 0 {
                        demand.request().as_ref().clone()
                    } else {
                        let index = demand
                            .request()
                            .index()
                            .checked_add(offset)
                            .ok_or_else(|| refusal("workspace operation index overflow"))?;
                        command
                            .epoch()
                            .request_at(demand.request().reservation(), index, operation.clone())
                            .map_err(|error| physical(PhysicalRootError::Protocol(error)))?
                    };
                    let ordinal = request.index();
                    let operation_index = Some(operation_context(operation, ordinal));
                    let selected = self.selected(demand, operation_index)?;
                    self.command = Some(
                        if matches!(operation, RepositoryWorkspaceOperation::Execute(_)) {
                            #[cfg(test)]
                            runtime
                                .native_demand_sessions
                                .mark_workspace_stage("execute");
                            runtime
                                .runtime
                                .block_on(
                                    runtime
                                        .repository_materializer
                                        .execute_workspace_with_current_sources(
                                            token,
                                            command,
                                            request,
                                            selected,
                                            demand.declared_sources(),
                                            &self.source_epoch,
                                            &runtime.source_readers,
                                            &self.scope,
                                            &|| {
                                                runtime
                                                    .repository_materializer
                                                    .session_is_active(token)
                                            },
                                        ),
                                )
                                .map_err(self.stage_error("execute", operation_index))?
                        } else {
                            #[cfg(test)]
                            runtime
                                .native_demand_sessions
                                .mark_workspace_stage("trusted_operation");
                            runtime
                                .repository_materializer
                                .apply_workspace_with_sources(
                                    token,
                                    command,
                                    request,
                                    selected,
                                    demand.declared_sources(),
                                    &self.source_epoch,
                                    &runtime.source_readers,
                                    &runtime.runtime,
                                    distdirs,
                                    &self.scope,
                                    &|| runtime.repository_materializer.session_is_active(token),
                                )
                                .map_err(|error| {
                                    let RepositoryWorkspaceOperation::Archive(archive) = operation
                                    else {
                                        return self
                                            .stage_error("trusted_operation", operation_index)(error);
                                    };
                                    physical_acquisition_error(
                                        error,
                                        &self.scope,
                                        "trusted_operation",
                                        operation_index,
                                        demand.request().reservation().repository(),
                                        || {
                                            let checksum = archive.expected_sha256().map_or_else(
                                                || "omitted".to_owned(),
                                                hex::encode,
                                            );
                                            format!("Workspace Archive ordinal={ordinal} checksum={checksum}")
                                        },
                                    )
                                })?
                        },
                    );
                    let operation_advanced = self
                        .command
                        .as_ref()
                        .unwrap()
                        .epoch()
                        .transcripts()
                        .unwrap()
                        .iter()
                        .find(|transcript| {
                            transcript.reservation() == demand.request().reservation()
                        })
                        .unwrap()
                        .records()
                        .len()
                        > before;
                    advanced |= operation_advanced;
                    #[cfg(test)]
                    if operation_advanced && offset != 0 {
                        runtime
                            .native_demand_sessions
                            .record_trace(NativeDemandTestTrace::OrderedFileWriteAdvanced);
                    }
                    #[cfg(all(test, feature = "native-probe-observer"))]
                    if let Some(operation) = operation_span {
                        operation.finish();
                    }
                }
            }
            if advanced {
                return Ok(true);
            }

            for request in needs.source_snapshots().values() {
                if self
                    .source_epoch
                    .find(request)
                    .map_err(|_| refusal("source snapshot demand changed"))?
                    .is_some()
                {
                    continue;
                }
                #[cfg(all(test, feature = "native-probe-observer"))]
                let snapshot = span(Stage::SourceSnapshot);
                let ticket = runtime
                    .repository_materializer
                    .reserve_source_snapshot(token, request.clone(), &self.scope)
                    .map_err(NativeDemandSessionError::Repository)?;
                #[cfg(all(test, feature = "native-probe-observer"))]
                let capture = span(Stage::SourceInputCapture);
                #[cfg(test)]
                runtime
                    .native_demand_sessions
                    .mark_workspace_stage("source_capture");
                let input =
                    crate::runtime::repository_physical_root::source::SourceRootInput::capture(
                        request.clone(),
                        &self.resources,
                        &runtime.runtime,
                        distdirs,
                        &self.scope,
                        &active,
                    )
                    .map_err(|error| {
                        physical_acquisition_error(
                            error.with_source_cause(&self.scope),
                            &self.scope,
                            "source_capture",
                            None,
                            request.repository(),
                            || "SourceSnapshot".to_owned(),
                        )
                    })?;
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let Some(capture) = capture {
                    capture.finish();
                }
                let command = self
                    .command
                    .take()
                    .ok_or_else(|| refusal("workspace command was consumed"))?;
                #[cfg(test)]
                runtime
                    .native_demand_sessions
                    .mark_workspace_stage("source_bootstrap");
                let (command, sealed) = runtime
                    .runtime
                    .block_on(command.initialize_source_snapshot(
                        ticket.reservation().clone(),
                        ticket.claim().clone(),
                        input,
                        &self.scope,
                        &active,
                    ))
                    .map_err(|error| {
                        self.stage_error("source_bootstrap", None)(
                            error.with_source_cause(&self.scope),
                        )
                    })?;
                self.command = Some(command);
                #[cfg(all(test, feature = "native-probe-observer"))]
                let adoption = span(Stage::SourceAdoption);
                let state = runtime
                    .repository_materializer
                    .adopt_source_snapshot(token, &ticket, sealed, &self.scope)
                    .map_err(NativeDemandSessionError::Repository)?;
                let epoch = self
                    .source_epoch
                    .with_snapshot(state)
                    .map_err(|_| refusal("source snapshot epoch publication refused"))?;
                self.source_epoch = Arc::new(epoch);
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let Some(adoption) = adoption {
                    adoption.finish();
                }
                advanced = true;
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let Some(snapshot) = snapshot {
                    snapshot.finish();
                }
            }
            if advanced {
                return Ok(true);
            }

            // Publish the logical paths after ready work, using the dispatch
            // limit already accounted for during full-frontier preflight.
            let reservation_limit = dispatch.reservation_limit(self.tickets.len());
            let mut reserved = 0;
            for demand in needs.workspace_reservations().values() {
                if self.tickets.contains_key(demand.key()) {
                    continue;
                }
                self.reserve_ticket_slot()
                    .map_err(self.stage_error("reservation", None))?;
                #[cfg(all(test, feature = "native-probe-observer"))]
                let reservation = span(Stage::ReserveAndInitialize);
                #[cfg(test)]
                runtime
                    .native_demand_sessions
                    .mark_workspace_stage("reservation");
                let ticket = runtime
                    .repository_materializer
                    .reserve_workspace(
                        token,
                        demand.key().clone(),
                        demand.repo_spec().clone(),
                        &self.scope,
                    )
                    .map_err(NativeDemandSessionError::Repository)?;
                let command = self
                    .command
                    .take()
                    .ok_or_else(|| refusal("workspace command was consumed"))?;
                self.command = Some(
                    command
                        .reserve_claimed_root(
                            ticket.reservation().clone(),
                            ticket.claim().clone(),
                            &self.scope,
                            &active,
                        )
                        .map_err(self.stage_error("reservation", None))?,
                );
                self.tickets.insert(demand.key().clone(), ticket);
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let Some(reservation) = reservation {
                    reservation.finish();
                }
                reserved += 1;
                if reserved == reservation_limit {
                    break;
                }
            }
            if reserved == 0 {
                return Err(refusal("workspace frontier made no progress"));
            }
            Ok(true)
        }
        pub(super) fn finish(
            &mut self,
            runtime: &WorkspaceRuntime,
            token: super::super::super::repository_io::RepositorySessionToken,
            request: Arc<RepositoryMaterializationRequest>,
            generation: RepositoryMaterializationGeneration,
            previous: &RepositoryMaterializationResultEpoch,
        ) -> Result<RepositoryMaterializationResultEpoch, NativeDemandSessionError> {
            self.scope
                .check_acquisition()
                .map_err(NativeDemandSessionError::SourceService)?;
            let RepositoryMaterializationKind::GeneralWorkspace(realization) = &request.kind else {
                return Err(refusal("workspace terminal kind mismatch"));
            };
            let ticket = self.ticket(realization.reservation())?;
            if ticket.repo_spec().as_ref() != &request.repo_spec
                || &request.id.workspace != realization.reservation().workspace()
                || &request.id.canonical_repo != realization.reservation().repository()
            {
                return Err(refusal(
                    "workspace terminal identity or spec differs from ticket",
                ));
            }
            let key = ticket.claim().key().clone();
            let active = || runtime.repository_materializer.session_is_active(token);
            self.command
                .as_ref()
                .ok_or_else(|| refusal("workspace command was consumed"))?
                .validate_pending_terminal(realization, &self.scope, &active)
                .map_err(self.stage_error("terminal_validation", None))?;
            self.bind_pending_root(runtime, token, realization.reservation(), None)?;
            #[cfg(test)]
            runtime
                .native_demand_sessions
                .mark_workspace_stage("finalization");
            let command = self
                .command
                .take()
                .ok_or_else(|| refusal("workspace command was consumed"))?;
            #[cfg(all(test, feature = "native-probe-observer"))]
            let finalization = runtime.probe_observer.as_ref().and_then(|observer| {
                observer.workspace_progress_interval(
                    crate::runtime::probe_observer::workspace_progress::Stage::WorkspaceFinalize,
                )
            });
            let (command, sealed) = runtime
                .runtime
                .block_on(command.finalize_workspace(request, &self.scope, &active))
                .map_err(self.stage_error("finalization", None))?;
            #[cfg(all(test, feature = "native-probe-observer"))]
            if let Some(finalization) = finalization {
                finalization.finish();
            }
            self.command = Some(command);
            #[cfg(test)]
            runtime
                .native_demand_sessions
                .mark_workspace_stage("adoption");
            runtime
                .repository_materializer
                .adopt_workspace(
                    token,
                    self.tickets.get(&key).expect("retained reservation ticket"),
                    generation,
                    sealed,
                    &self.scope,
                    Some(previous),
                )
                .map_err(NativeDemandSessionError::Repository)
        }
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "repository_workspace_driver/tests.rs"]
mod tests;
