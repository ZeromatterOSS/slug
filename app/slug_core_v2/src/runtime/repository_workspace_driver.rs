//! Inactive original-evaluation join. Native authority stays in the exclusive
//! command; only its immutable epoch and explicit policy enter DICE.
use slug_bzlmod_v2::RepositoryMaterializationResult;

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
    ) {
        self.general_workspaces
            .as_mut()
            .expect("enabled general workspaces")
            .workspace_staging = Some(native::WorkspaceStaging {
            target,
            publications,
            work,
        });
    }

    pub(super) fn new_command_source_scope(
        &self,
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
            let limits = source_service::SourceServiceLimits {
                allow_network: false,
                ..source_service::SourceServiceLimits::default()
            };
            let scope = match config.workspace_staging {
                Some(staging) => source_service::SourceServiceScope::new_command_with_work_budget(
                    workspace,
                    work,
                    cleanup,
                    limits,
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
        self.runtime
            .runtime
            .block_on(command_source_cleanup(self.command_scope.as_ref(), async {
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
            }))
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
    ) -> Result<Option<NativeDemandProgress>, NativeDemandSessionError> {
        let demanded = !needs.workspace_reservations().is_empty()
            || !needs.workspace_operations().is_empty()
            || !needs.source_snapshots().is_empty();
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
            if demanded
                && progress.progress(
                    self.runtime,
                    self.repository_session,
                    needs,
                    &self.inputs.request.repository_environment,
                    &self.inputs.request.archive_distdirs,
                )?
            {
                return Ok(Some(NativeDemandProgress::Workspaces));
            }
            return Ok(None);
        }
        if demanded {
            return Err(refusal(
                "general repository workspace execution is disabled",
            ));
        }
        Ok(None)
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
        let Some(staging) = runtime
            .general_workspaces
            .as_ref()
            .and_then(|config| config.workspace_staging)
        else {
            return Ok(false);
        };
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
        let observer = crate::runtime::probe_observer::capture();
        let handoff = observer.as_ref().and_then(|probe| probe.workspace_progress_span(
            crate::runtime::probe_observer::workspace_progress::Stage::WriterHandoff,
        ));
        let origin = self
            .workspace_input_ledger
            .workspace_stage_context(writer.epoch(), workspace)
            .map_err(|error| NativeDemandSessionError::Injection(error.into()))?;
        let previous = self.command_scope.clone().expect("owned command scope");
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
        let archive_replay = progress.archive_replay.take();
        self.workspace_input_ledger.forget_attempt();
        let token = self.repository_session;
        let retired = writer
            .retire_workspace_stage(&|| runtime.repository_materializer.session_is_active(token))
            .map_err(NativeDemandSessionError::RepositoryWorkspace)?;
        self.workspace_input_ledger
            .retain_workspace_stage(
                &origin,
                &retired,
                &self.repository_results,
                staging.publications,
                previous.command_resources().expect("owned scope bank"),
            )
            .map_err(NativeDemandSessionError::Injection)?;
        let (next, _, staged_sources) = runtime
            .repository_materializer
            .advance_workspace_stage(token, retired)
            .map_err(NativeDemandSessionError::Repository)?;
        #[cfg(test)]
        {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static STAGES: AtomicUsize = AtomicUsize::new(0);
            let stage = STAGES.fetch_add(1, Ordering::Relaxed);
            if stage < 12 {
                let resources = next.command_resources().unwrap().snapshot();
                eprintln!("STAGE number={} previous_attempts={} fds={} backing={}",
                    stage + 1, previous.snapshot().source_attempts, resources.native_fds,
                    resources.backing_bytes);
            }
        }
        // Abort cleanup uses the same successor scope as the actor even when
        // construction of the successor writer fails.
        self.command_scope = Some(next);
        drop(self.workspace_progress.take());
        self.workspace_progress = NativeWorkspaceProgress::new(
            runtime,
            token,
            self.command_scope.as_ref(),
            Some(source_epoch),
            archive_replay,
            Some(staged_sources),
        )?;
        if let Some(handoff) = handoff {
            handoff.finish();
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

pub(super) async fn command_source_work<T>(
    scope: Option<&Arc<source_service::SourceServiceScope>>,
    future: impl std::future::Future<Output = Result<T, NativeDemandSessionError>>,
) -> Result<T, NativeDemandSessionError> {
    let Some(scope) = scope else {
        return future.await;
    };
    let mut outcome = None;
    let completion = scope
        .during(std::time::Duration::from_secs(27), async {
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
    let Some(scope) = scope else {
        return future.await;
    };
    let mut outcome = None;
    let completion = scope
        .during_cleanup(async {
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
            completion
                .err()
                .expect("unfinished command cleanup refused"),
        )),
    }
}

#[cfg(test)]
static PINNED_FRONTIER: std::sync::Mutex<std::collections::VecDeque<String>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

#[cfg(test)]
pub(super) fn record_pinned_frontier(
    phase: &'static str,
    owner: &str,
    scope: &source_service::SourceServiceScope,
    count: usize,
) {
    let mut tail = PINNED_FRONTIER.lock().unwrap();
    if tail.len() == 16 {
        tail.pop_front();
    }
    let owner: String = owner.chars().take(140).collect();
    let left_ms = scope.work_deadline().saturating_duration_since(std::time::Instant::now()).as_millis();
    let row = format!("{phase} owner={owner} value={count} left_ms={left_ms}");
    tail.push_back(row);
}

#[cfg(test)]
pub(super) fn dump_pinned_frontier() {
    let tail = PINNED_FRONTIER.lock().unwrap();
    for row in tail.iter() {
        eprintln!("PINNED_FRONTIER {row}");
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

    use super::*;
    use crate::runtime::repository_io::reservations::ReservedRepositoryWorkspace;
    use crate::runtime::repository_io::reservations::WorkspaceAdmissionLimits;
    use crate::runtime::repository_physical_root::PhysicalRootError;
    use crate::runtime::repository_physical_root::RepositoryProcessJobDrain;
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResources;
    use crate::runtime::repository_physical_root::RepositoryWorkspaceCommand;
    use crate::runtime::repository_physical_root::ResourceCredit;
    use crate::runtime::repository_physical_root::StagedSourceViews;

    #[derive(Clone, Copy)]
    pub(super) struct WorkspaceStaging {
        pub(super) target: NonZeroUsize,
        pub(super) publications: NonZeroUsize,
        pub(super) work: source_service::SourceWorkBudget,
    }

    pub(in crate::runtime::dice) struct GeneralWorkspaceRuntime {
        pub(super) resources: Arc<RepositoryRootResources>,
        pub(super) limits: RepositoryWorkspaceRetentionLimits,
        pub(super) workspace_staging: Option<WorkspaceStaging>,
        pub(super) _archive_replay:
            Option<Arc<crate::runtime::repository_physical_root::ArchiveReplay>>,
        pub(super) launcher: RepositoryWorkspaceLauncher,
        #[cfg(test)]
        pub(super) probe: Option<GeneralWorkspaceProbe>,
    }
    impl GeneralWorkspaceRuntime {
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
        scope: Arc<source_service::SourceServiceScope>,
        resources: Arc<RepositoryRootResources>,
        max_roots: usize,
        pub(super) source_epoch: Arc<slug_bzlmod_v2::RepositorySourceSnapshotEpoch>,
        pub(super) archive_replay: Option<Arc<crate::runtime::repository_physical_root::ArchiveReplay>>,
        _credit: ResourceCredit,
    }
    struct OperationSelection {
        requests: Vec<Arc<RepositoryMaterializationRequest>>,
        epoch: RepositoryMaterializationResultEpoch,
        _credit: ResourceCredit,
    }
    fn physical(error: PhysicalRootError) -> NativeDemandSessionError {
        NativeDemandSessionError::RepositoryWorkspace(error)
    }
    impl NativeWorkspaceProgress {
        #[cfg(test)]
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
                .map_err(physical)?;
            self.command = Some(command);
            Ok(observation)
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
            archive_replay: Option<Arc<crate::runtime::repository_physical_root::ArchiveReplay>>,
            staged_sources: Option<StagedSourceViews>,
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
                .check()
                .map_err(NativeDemandSessionError::SourceService)?;
            let max_roots = config.limits.max_roots();
            let bytes = max_roots
                .checked_mul(
                    4 * (std::mem::size_of::<(
                        Arc<RepositoryWorkspaceStableKey>,
                        ReservedRepositoryWorkspace,
                    )>() + 64),
                )
                .and_then(|n| n.checked_add(std::mem::size_of::<Self>() + 32768))
                .ok_or_else(|| refusal("workspace ticket storage overflow"))?;
            let credit = config.resources.reserve(bytes, 0, 0).map_err(physical)?;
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
                &|| runtime.repository_materializer.session_is_active(token),
            )
            .map_err(physical)?;
            let command = if let Some(sources) = staged_sources {
                command.with_staged_source_views(sources)
            } else {
                command
            };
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
            // transient command keeps its own optional owner through writer changes.
            let archive_replay = archive_replay
                .or_else(|| config.resources.enable_archive_replay(max_roots).ok());
            Ok(Some(Self {
                command: Some(command),
                retirement,
                tickets: SmallMap::new(),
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
                archive_replay,
                _credit: credit,
            }))
        }
        pub(in crate::runtime::dice) fn source_selection_credit(
            &self,
            bytes: usize,
        ) -> Result<Arc<ResourceCredit>, NativeDemandSessionError> {
            Ok(Arc::new(
                self.resources.reserve(bytes, 0, 0).map_err(physical)?,
            ))
        }
        pub(super) fn retire(&mut self) -> Result<(), NativeDemandSessionError> {
            // Native semantic projections retire while the command/actor data
            // owners still cover their canonical tree allocations.
            self.source_epoch = Arc::new(slug_bzlmod_v2::RepositorySourceSnapshotEpoch::revoked());
            drop(self.command.take());
            if !self.retirement.wait_until(self.scope.cleanup_deadline()) {
                return Err(NativeDemandSessionError::SourceService(
                    source_service::SourceServiceError::CleanupDeadline,
                ));
            }
            // Drop provisional claims before the materializer retires its rows.
            drop(std::mem::take(&mut self.tickets));
            Ok(())
        }
        pub(super) fn request_equal(
            &self,
            left: &RepositoryMaterializationRequest,
            right: &RepositoryMaterializationRequest,
            active: &dyn Fn() -> bool,
        ) -> Result<bool, NativeDemandSessionError> {
            crate::runtime::repository_physical_root::ViewComparison::new(
                &self.resources,
                &self.scope,
                active,
            )
            .map_err(physical)?
            .request_equal(left, right)
            .map_err(physical)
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
        ) -> Result<(), NativeDemandSessionError> {
            let needed = self
                .command
                .as_ref()
                .ok_or_else(|| refusal("workspace command was consumed"))?
                .root_binding_needed(reservation)
                .map_err(physical)?;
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
                    .map_err(physical)?,
            );
            Ok(())
        }
        fn selected(
            &self,
            demand: &slug_bzlmod_v2::RepositoryWorkspaceOperationDemand,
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
            let credit = self.resources.reserve(bytes, 0, 0).map_err(physical)?;
            let requests = entries.iter().map(|entry| entry.request.clone()).collect();
            let epoch = RepositoryMaterializationResultEpoch::new(
                demand.request().reservation().workspace().clone(),
                entries.iter().cloned(),
            )
            .map_err(|_| refusal("workspace selected epoch is invalid"))?;
            Ok(OperationSelection {
                requests,
                epoch,
                _credit: credit,
            })
        }
        /// Metadata-only admission for the whole combined General/Source
        /// frontier. This remains independent of retained history capacity.
        pub(super) fn preflight_root_capacity(
            &self,
            workspace: &NormalizedAbsolutePath,
            needs: &slug_bzlmod_v2::SourcePreparationNeeds,
        ) -> Result<(), NativeDemandSessionError> {
            if needs.workspace_operations().len() > self.max_roots
                || self
                    .tickets
                    .len()
                    .checked_add(
                        needs
                            .workspace_reservations()
                            .keys()
                            .filter(|key| !self.tickets.contains_key(*key))
                            .count(),
                    )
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
                .and_then(|n| {
                    n.checked_add(
                        needs
                            .workspace_reservations()
                            .keys()
                            .filter(|key| !self.tickets.contains_key(*key))
                            .count(),
                    )
                })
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
                .check()
                .map_err(NativeDemandSessionError::SourceService)?;
            self.preflight_root_capacity(runtime.repository_materializer.workspace(), needs)?;
            let active = || runtime.repository_materializer.session_is_active(token);
            let mut comparison = crate::runtime::repository_physical_root::ViewComparison::new(
                &self.resources,
                &self.scope,
                &active,
            )
            .map_err(physical)?;
            for demand in needs.workspace_operations().values() {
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
                    .map_err(physical)?;
                if let RepositoryWorkspaceOperation::Execute(execute) = demand.request().operation()
                {
                    if execute.environment() != environment {
                        return Err(NativeDemandSessionError::ExecuteEnvironmentMismatch);
                    }
                    let selected = self.selected(demand)?;
                    let checked = runtime
                        .repository_materializer
                        .selected_process_sources(
                            token,
                            &selected.requests,
                            &selected.epoch,
                            demand.declared_sources(),
                            &self.scope,
                            &|| runtime.repository_materializer.session_is_active(token),
                        )
                        .map_err(physical)?;
                    checked
                        .validate_manifest(
                            execute.read_views(),
                            demand.request().reservation(),
                            &self.resources,
                            &self.scope,
                            &|| runtime.repository_materializer.session_is_active(token),
                        )
                        .map_err(physical)?;
                }
                // Authenticate the complete current Source epoch independently
                // of the exact prefix that may grant this operation access.
                let selected = self.selected(demand)?;
                runtime
                    .repository_materializer
                    .pin_selected_roots(
                        token,
                        &selected.requests,
                        &selected.epoch,
                        &self.source_epoch,
                        &runtime.source_readers,
                    )
                    .map_err(|_| {
                        refusal("workspace source declarations differ from current selection")
                    })?;
            }
            drop(comparison);
            #[cfg(all(test, feature = "native-probe-observer"))]
            if let Some(preflight) = preflight {
                preflight.finish();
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
                        let project_archive = self
                            .command
                            .as_ref()
                            .ok_or_else(|| refusal("workspace command was consumed"))?
                            .can_project_pending_archive(demand.request())
                            .map_err(physical)?;
                        if !project_archive {
                            self.bind_pending_root(runtime, token, demand.request().reservation())?;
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
                #[cfg(test)]
                if let slug_bzlmod_v2::RepositoryWorkspaceOperation::File { body, .. } =
                    demand.request().operation()
                {
                    super::materialized_path_progress::workspace_file(
                        body.len(), demand.file_tail().len(), tail_count,
                    );
                }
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
                    let selected = self.selected(demand)?;
                    #[cfg(test)]
                    let operation_kind = match operation {
                        RepositoryWorkspaceOperation::Archive(_) => "archive",
                        RepositoryWorkspaceOperation::Execute(_) => "execute",
                        RepositoryWorkspaceOperation::Symlink { .. } => "symlink",
                        _ => "workspace_fs",
                    };
                    #[cfg(test)]
                    record_pinned_frontier(
                        operation_kind, demand.request().reservation().repository().as_str(),
                        &self.scope, demand.request().index() + offset,
                    );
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
                                            &selected.requests,
                                            &selected.epoch,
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
                                .map_err(physical)?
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
                                    &selected.requests,
                                    &selected.epoch,
                                    demand.declared_sources(),
                                    &self.source_epoch,
                                    &runtime.source_readers,
                                    &runtime.runtime,
                                    distdirs,
                                    &self.scope,
                                    &|| runtime.repository_materializer.session_is_active(token),
                                )
                                .map_err(physical)?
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
                    #[cfg(test)]
                    if operation_advanced
                        && matches!(operation, RepositoryWorkspaceOperation::Execute(_))
                        && demand.request().reservation().repository().as_str()
                            == "rules_cc++cc_configure_extension+local_config_cc"
                    {
                        let reservation = demand.request().reservation();
                        let record = self.command.as_ref().unwrap().epoch()
                            .transcripts().unwrap().iter()
                            .find(|t| t.reservation() == reservation).unwrap()
                            .records().last().unwrap();
                        let slug_bzlmod_v2::RepositoryWorkspaceResult::Execute(result) = record.result() else {
                            unreachable!("Execute must publish a Process result");
                        };
                        let source_writers: Vec<_> = demand.declared_sources().iter()
                            .map(|state| state.reservation().lease()).collect();
                        eprintln!("COLD_RULES_CC_EXECUTE writer={} source_writers={source_writers:?} index={} exit={}",
                            reservation.lease(), demand.request().index(), result.return_code());
                    }
                    #[cfg(test)]
                    if operation_advanced {
                        record_pinned_frontier(
                            "operation_record", demand.request().reservation().repository().as_str(),
                            &self.scope, demand.request().index() + offset,
                        );
                    }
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
                    .map_err(|error| physical(error.with_source_cause(&self.scope)))?;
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
                    .map_err(|error| physical(error.with_source_cause(&self.scope)))?;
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

            // Expose the next logical path after ready work. The first effect
            // or terminal demand chooses when its native backing is needed.
            if let Some(demand) = needs
                .workspace_reservations()
                .values()
                .find(|demand| !self.tickets.contains_key(demand.key()))
            {
                if self.tickets.len() >= self.max_roots {
                    return Err(refusal("workspace reservation count exceeds policy"));
                }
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
                        .map_err(physical)?,
                );
                self.tickets.insert(demand.key().clone(), ticket);
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let Some(reservation) = reservation {
                    reservation.finish();
                }
                return Ok(true);
            }
            Err(refusal("workspace frontier made no progress"))
        }
        pub(super) fn finish(
            &mut self,
            runtime: &WorkspaceRuntime,
            token: super::super::super::repository_io::RepositorySessionToken,
            request: Arc<RepositoryMaterializationRequest>,
            generation: RepositoryMaterializationGeneration,
        ) -> Result<RepositoryMaterializationResultEpoch, NativeDemandSessionError> {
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
            #[cfg(test)]
            record_pinned_frontier("seal_started", request.id.canonical_repo.as_str(),
                &self.scope, realization.transcript().records().len());
            let active = || runtime.repository_materializer.session_is_active(token);
            self.command
                .as_ref()
                .ok_or_else(|| refusal("workspace command was consumed"))?
                .validate_pending_terminal(realization, &self.scope, &active)
                .map_err(physical)?;
            self.bind_pending_root(runtime, token, realization.reservation())?;
            #[cfg(test)]
            runtime
                .native_demand_sessions
                .mark_workspace_stage("finalization");
            let command = self
                .command
                .take()
                .ok_or_else(|| refusal("workspace command was consumed"))?;
            let observer = crate::runtime::probe_observer::capture();
            let finalize = observer.as_ref().and_then(|probe| probe.workspace_progress_span(
                crate::runtime::probe_observer::workspace_progress::Stage::FinalizeWorkspace,
            ));
            #[cfg(test)]
            let repo = request.id.canonical_repo.clone();
            let (command, sealed) = runtime
                .runtime
                .block_on(command.finalize_workspace(request, &self.scope, &active))
                .map_err(physical)?;
            self.command = Some(command);
            if let Some(finalize) = finalize {
                finalize.finish();
            }
            let adopt = observer.as_ref().and_then(|probe| probe.workspace_progress_span(
                crate::runtime::probe_observer::workspace_progress::Stage::AdoptWorkspace,
            ));
            #[cfg(test)]
            runtime
                .native_demand_sessions
                .mark_workspace_stage("adoption");
            #[cfg(test)]
            record_pinned_frontier("adoption_started", repo.as_str(), &self.scope, 0);
            let adopted = runtime
                .repository_materializer
                .adopt_workspace(
                    token,
                    self.tickets.get(&key).expect("retained reservation ticket"),
                    generation,
                    sealed,
                    &self.scope,
                )
                .map_err(NativeDemandSessionError::Repository)?;
            #[cfg(test)]
            if repo.as_str() == "rules_cc++cc_configure_extension+local_config_cc" {
                eprintln!("PINNED_RULES_CC_ADOPTED");
            }
            if let Some(adopt) = adopt {
                adopt.finish();
            }
            Ok(adopted)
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
