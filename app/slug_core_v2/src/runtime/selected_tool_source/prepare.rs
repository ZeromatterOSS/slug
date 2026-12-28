//! One command lifecycle for Tools and configured Runtime preparation.
use super::super::guest_namespace;
use super::super::runtime_sources;
use super::super::selected_label_data;
use super::*;
#[path = "prepare/capture.rs"]
mod capture;
#[path = "prepare/setup.rs"]
pub(in crate::runtime::dice) mod setup;

pub(in crate::runtime::dice) enum PreparationMode {
    Tools,
    Namespace {
        key: slug_loading_v2::SelectedGuestNamespaceFactsKey,
        runtime_key: slug_loading_v2::RuntimeSourceProfileKey,
        runtime_policy: slug_bzlmod_v2::RuntimeSourceDeclarationPolicy,
        guest_policy: slug_bzlmod_v2::GuestNamespacePolicy,
    },
    Runtime {
        key: slug_loading_v2::RuntimeSourceProfileKey,
        policy: slug_bzlmod_v2::RuntimeSourceDeclarationPolicy,
    },
}
pub(in crate::runtime::dice) enum PreparedLease {
    Tools(CertifiedSelectedToolInputsLease),
    Namespace(guest_namespace::PreparedGuestNamespaceViewLease),
    Runtime(runtime_sources::CertifiedRuntimeSourcesLease),
}

pub(in crate::runtime::dice) enum SelectedSourceContinuation<'a> {
    First(&'a slug_loading_v2::ObservedSelectedExtensionScratchPrefix),
    Replay(&'a slug_loading_v2::SelectedExtensionReplay),
}

pub(in crate::runtime::dice) struct ScopedSelectedSources<'a> {
    pub request: NativeDemandRequestInputBundle,
    pub scope: &'a Arc<source_service::SourceServiceScope>,
    pub continuation: SelectedSourceContinuation<'a>,
}

impl WorkspaceRuntime {
    pub(in crate::runtime::dice) fn prepare_selected_sources_inner(
        &self,
        key: SelectedExtensionToolSourcesKey,
        mode: PreparationMode,
        scoped: Option<ScopedSelectedSources<'_>>,
        #[cfg(test)] hook: Option<&dyn Fn(ToolPhase<'_>) -> Result<(), NativeDemandSessionError>>,
    ) -> Result<PreparedLease, NativeDemandSessionError> {
        if key.checkpoint().workspace().as_path() != self.workspace {
            return Err(refusal("foreign tool workspace"));
        }
        #[cfg(not(target_os = "linux"))]
        {
            return Err(NativeDemandSessionError::InputImage(
                input_image::InputImageCaptureError::UnsupportedPlatform,
            ));
        }
        let mut deadline = self.source_work_deadline(Instant::now() + Duration::from_secs(60))?;
        let (runtime_policy, guest_policy) = match &mode {
            PreparationMode::Tools => (None, None),
            PreparationMode::Runtime { policy, .. } => (Some(policy), None),
            PreparationMode::Namespace {
                runtime_policy,
                guest_policy,
                ..
            } => (Some(runtime_policy), Some(*guest_policy)),
        };
        let (inputs, scope, replay, expected) = match scoped {
            None => {
                let mut inputs = NativeDemandRequestInputBundle::normalized_initial();
                inputs.guest_namespace = guest_policy;
                inputs.runtime_sources = runtime_policy.map(Dupe::dupe);
                (inputs, None, None, None)
            }
            Some(scoped) => {
                self.validate_selected_command_scope(scoped.scope)?;
                if scoped.request.runtime_sources.as_ref() != runtime_policy
                    || scoped.request.guest_namespace != guest_policy
                {
                    return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
                }
                deadline = deadline.min(scoped.scope.work_deadline());
                let (replay, expected) = match scoped.continuation {
                    SelectedSourceContinuation::First(expected) => (None, Some(expected)),
                    SelectedSourceContinuation::Replay(replay) => (Some(replay.dupe()), None),
                };
                (scoped.request, Some(scoped.scope), replay, expected)
            }
        };
        let mut stages = setup::Stages::new(
            self,
            *key.checkpoint().policy(),
            runtime_policy,
            guest_policy,
            None,
        )?;
        if let Some(scope) = scope {
            stages.bind_namespace_scope(scope);
        }
        let mut command = self
            .begin_native_demand_command_with_scope(inputs, scope)?
            .into_command();
        command.selected_extension_process =
            replay.map(slug_loading_v2::SelectedExtensionProcessInput::Replay);
        let guard = NativeDemandAbortGuard::new(command);
        self.run_selected_sources(
            key,
            mode,
            stages,
            guard,
            None,
            expected,
            deadline,
            #[cfg(test)]
            hook,
        )
    }

    pub(in crate::runtime::dice) fn run_selected_sources(
        &self,
        key: SelectedExtensionToolSourcesKey,
        mode: PreparationMode,
        mut stages: setup::Stages,
        mut guard: NativeDemandAbortGuard<'_>,
        owner: Option<&mut super::super::source_preparation::OwnerAuthorization<'_>>,
        expected: Option<&slug_loading_v2::ObservedSelectedExtensionScratchPrefix>,
        deadline: Instant,
        #[cfg(test)] hook: Option<&dyn Fn(ToolPhase<'_>) -> Result<(), NativeDemandSessionError>>,
    ) -> Result<PreparedLease, NativeDemandSessionError> {
        let result = self.prepare_selected_sources_in_command(
            key,
            mode,
            &mut stages,
            &mut guard,
            owner,
            expected,
            deadline,
            #[cfg(test)]
            hook,
        );
        let restored = finalize_with_hook(
            self,
            &mut guard,
            result,
            deadline,
            #[cfg(test)]
            hook,
            #[cfg(test)]
            Some(&stages),
        );
        // This includes unsuccessful cells, unused stages and completed partial
        // leases. Release only after discard/restoration and its DICE drain.
        drop(stages);
        restored
    }

    pub(in crate::runtime::dice) fn prepare_selected_sources_in_command(
        &self,
        key: SelectedExtensionToolSourcesKey,
        mode: PreparationMode,
        stages: &mut setup::Stages,
        guard: &mut NativeDemandAbortGuard<'_>,
        mut owner: Option<&mut super::super::source_preparation::OwnerAuthorization<'_>>,
        expected: Option<&slug_loading_v2::ObservedSelectedExtensionScratchPrefix>,
        deadline: Instant,
        #[cfg(test)] hook: Option<&dyn Fn(ToolPhase<'_>) -> Result<(), NativeDemandSessionError>>,
    ) -> Result<PreparedLease, NativeDemandSessionError> {
        #[cfg(test)]
        let mut calls = [0u64; 7];
        #[cfg(test)]
        let mut micros = [0u64; 7];
        #[cfg(test)]
        let mut stamp = |phase| {
            calls[phase] += 1;
            std::time::Instant::now()
        };
        for _ in 0..stages.attempts {
            selected_scratch_source::active(guard.command(), deadline)?;
            if let Some(owner) = owner.as_deref_mut() {
                guard.begin_attempt()?;
                let fresh = self.runtime.block_on(async {
                    tokio::time::timeout_at(
                        tokio::time::Instant::from_std(deadline),
                        super::super::source_preparation::attempt::owner(
                            self, guard, &owner.key, deadline,
                        ),
                    )
                    .await
                    .map_err(|_| refusal("source owner preparation cancelled"))?
                });
                self.wait_source_idle()?;
                match fresh? {
                    attempt::Attempt::Need(need) => {
                        #[cfg(test)]
                        if let Some(hook) = hook {
                            hook(ToolPhase::ProgressFrom(ProgressOrigin::OwnerRefresh))?;
                            hook(ToolPhase::BeforeProgress(&need))?;
                        }
                        progress_baseline(guard, &need, deadline)?;
                        continue;
                    }
                    attempt::Attempt::Complete(fresh, selected) => {
                        if fresh.owner() != owner.observed.owner()
                            || fresh.requested() != owner.observed.requested()
                        {
                            return Err(refusal("selected source ownership changed"));
                        }
                        let (_, _, terminal) = selected.sidecars.into_parts();
                        terminal
                            .reset_to_idle()
                            .map_err(NativeDemandSessionError::Effect)?;
                        #[cfg(test)]
                        if let Some(hook) = hook {
                            hook(ToolPhase::OwnerRefreshed(&owner.observed, &fresh))?;
                        }
                        owner.observed = fresh;
                    }
                }
            }
            guard.begin_attempt()?;
            let mut runtime_plan = None;
            let mut data_plan = None;
            #[cfg(test)]
            let timer = stamp(0);
            let plan_attempt = self.runtime.block_on(async {
                tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), async {
                    match &mode {
                        PreparationMode::Tools => {
                            attempt::plan(self, guard, &key, deadline, owner.as_deref()).await
                        }
                        PreparationMode::Runtime { key, .. }
                        | PreparationMode::Namespace {
                            runtime_key: key, ..
                        } => {
                            match runtime_sources::attempt::plan(
                                self,
                                guard,
                                key,
                                deadline,
                                owner.as_deref(),
                            )
                            .await?
                            {
                                attempt::Attempt::Need(need) => Ok(attempt::Attempt::Need(need)),
                                attempt::Attempt::Complete(plan, selected) => {
                                    let tools = plan.tool_requests().dupe();
                                    runtime_plan = Some(plan);
                                    Ok(attempt::Attempt::Complete(tools, selected))
                                }
                            }
                        }
                    }
                })
                .await
                .map_err(|_| refusal("tool preparation cancelled"))?
            });
            self.wait_source_idle()?;
            #[cfg(test)]
            { micros[0] += timer.elapsed().as_micros() as u64; }
            let (plan, mut plan_demands) = match plan_attempt? {
                attempt::Attempt::Need(need) => {
                    #[cfg(test)]
                    if let Some(hook) = hook {
                        hook(ToolPhase::ProgressFrom(ProgressOrigin::Plan))?;
                        hook(ToolPhase::BeforeProgress(&need))?;
                    }
                    #[cfg(test)]
                    let timer = stamp(4);
                    progress_baseline(guard, &need, deadline)?;
                    #[cfg(test)]
                    { micros[4] += timer.elapsed().as_micros() as u64; }
                    continue;
                }
                attempt::Attempt::Complete(plan, selected) => {
                    if expected.is_some_and(|expected| plan.prefix() != expected) {
                        return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
                    }
                    validate_plan(
                        guard.command(),
                        &key,
                        &plan,
                        selected.sidecars().demands(),
                        deadline,
                    )?;
                    if let (
                        PreparationMode::Runtime { key, .. }
                        | PreparationMode::Namespace {
                            runtime_key: key, ..
                        },
                        Some(runtime_plan),
                    ) = (&mode, &runtime_plan)
                    {
                        runtime_sources::validate_plan(
                            guard.command(),
                            key,
                            runtime_plan,
                            selected.sidecars().demands(),
                            deadline,
                        )?;
                    }
                    let (_, demands, terminal) = selected.sidecars.into_parts();
                    terminal
                        .reset_to_idle()
                        .map_err(NativeDemandSessionError::Effect)?;
                    (plan, demands)
                }
            };
            let state = ScratchMetadataState::for_plan(
                &plan,
                &self.scratch_resources,
                guard.command().scratch_metadata.as_ref(),
            )?;
            guard
                .command
                .as_mut()
                .expect("live tool command")
                .scratch_metadata = Some(state);
            if stages.data_storage.is_some() {
                let runtime_key = match &mode {
                    PreparationMode::Namespace { runtime_key, .. } => runtime_key,
                    _ => unreachable!(),
                };
                guard.begin_attempt()?;
                #[cfg(test)]
                let timer = stamp(1);
                let next = self.runtime.block_on(async {
                    tokio::time::timeout_at(
                        tokio::time::Instant::from_std(deadline),
                        selected_label_data::plan(
                            self,
                            guard,
                            runtime_key,
                            deadline,
                            owner.as_deref(),
                        ),
                    )
                    .await
                    .map_err(|_| refusal("data preparation cancelled"))?
                });
                self.wait_source_idle()?;
                #[cfg(test)]
                { micros[1] += timer.elapsed().as_micros() as u64; }
                match next? {
                    attempt::Attempt::Need(need) => {
                        #[cfg(test)]
                        if let Some(hook) = hook {
                            hook(ToolPhase::ProgressFrom(ProgressOrigin::DataPlan))?;
                            hook(ToolPhase::BeforeProgress(&need))?;
                        }
                        #[cfg(test)]
                        let timer = stamp(5);
                        progress_baseline(guard, &need, deadline)?;
                        #[cfg(test)]
                        { micros[5] += timer.elapsed().as_micros() as u64; }
                        continue;
                    }
                    attempt::Attempt::Complete(data, selected) => {
                        if data.runtime_requests() != runtime_plan.as_ref().unwrap() {
                            return Err(refusal("data runtime plan changed"));
                        }
                        selected_label_data::validate_requests(
                            guard.command(),
                            runtime_key,
                            &data,
                            selected.sidecars().demands(),
                            deadline,
                        )?;
                        let (_, demands, terminal) = selected.sidecars.into_parts();
                        terminal
                            .reset_to_idle()
                            .map_err(NativeDemandSessionError::Effect)?;
                        plan_demands = demands;
                        data_plan = Some(data);
                    }
                }
            }
            #[cfg(test)]
            let timer = stamp(2);
            let data_catalog = if let Some(data) = &data_plan {
                let runtime_key = match &mode {
                    PreparationMode::Namespace { runtime_key, .. } => runtime_key,
                    _ => unreachable!(),
                };
                Some(selected_label_data::catalogue::Catalogue::new(
                    self,
                    runtime_key,
                    data,
                    &plan_demands,
                    deadline,
                )?)
            } else {
                None
            };
            let mut catalog = declarations::Catalog::new(self, &plan, deadline)?;
            let runtime_catalog = if let (
                PreparationMode::Runtime { key, .. }
                | PreparationMode::Namespace {
                    runtime_key: key, ..
                },
                Some(plan),
            ) = (&mode, &runtime_plan)
            {
                Some(runtime_sources::catalogue::Catalogue::new(
                    self,
                    key,
                    plan,
                    &plan_demands,
                    deadline,
                )?)
            } else {
                None
            };
            #[cfg(test)]
            { micros[2] += timer.elapsed().as_micros() as u64; }
            let mut runtime_profile = None;
            let mut namespace_facts = None;
            guard.begin_attempt()?;
            #[cfg(test)]
            let timer = stamp(3);
            let outcome = self.runtime.block_on(async {
                tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), async {
                    match &mode {
                        PreparationMode::Tools => {
                            attempt::sources(
                                self,
                                guard,
                                &key,
                                &plan,
                                &mut catalog,
                                deadline,
                                owner.as_deref(),
                            )
                            .await
                        }
                        PreparationMode::Namespace { key, .. } => {
                            match guest_namespace::attempt::sources(
                                self,
                                guard,
                                key,
                                runtime_plan.as_ref().expect("normal runtime plan"),
                                &mut catalog,
                                deadline,
                                owner.as_deref(),
                            )
                            .await?
                            {
                                attempt::Attempt::Need(need) => Ok(attempt::Attempt::Need(need)),
                                attempt::Attempt::Complete(facts, selected) => {
                                    let tools = facts.profile().tool_sources().dupe();
                                    runtime_profile = Some(facts.profile().dupe());
                                    namespace_facts = Some(facts);
                                    Ok(attempt::Attempt::Complete(tools, selected))
                                }
                            }
                        }
                        PreparationMode::Runtime { key, .. } => {
                            match runtime_sources::attempt::sources(
                                self,
                                guard,
                                key,
                                runtime_plan.as_ref().expect("normal runtime plan"),
                                &mut catalog,
                                deadline,
                                owner.as_deref(),
                            )
                            .await?
                            {
                                attempt::Attempt::Need(need) => Ok(attempt::Attempt::Need(need)),
                                attempt::Attempt::Complete(profile, selected) => {
                                    let tools = profile.tool_sources().dupe();
                                    runtime_profile = Some(profile);
                                    Ok(attempt::Attempt::Complete(tools, selected))
                                }
                            }
                        }
                    }
                })
                .await
                .map_err(|_| refusal("tool preparation cancelled"))?
            });
            self.wait_source_idle()?;
            #[cfg(test)]
            { micros[3] += timer.elapsed().as_micros() as u64; }
            validate_plan(guard.command(), &key, &plan, &plan_demands, deadline)?;
            match outcome? {
                attempt::Attempt::Need(need) => {
                    #[cfg(test)]
                    if let Some(hook) = hook {
                        hook(ToolPhase::ProgressFrom(ProgressOrigin::Sources))?;
                        hook(ToolPhase::BeforeProgress(&need))?;
                    }
                    #[cfg(test)]
                    let timer = stamp(6);
                    if let PreparationMode::Runtime { key, .. }
                    | PreparationMode::Namespace {
                        runtime_key: key, ..
                    } = &mode
                    {
                        runtime_sources::prepare::progress_sources_with_data(
                            guard,
                            &need,
                            key,
                            runtime_plan.as_ref().expect("normal runtime plan"),
                            &plan_demands,
                            &catalog,
                            runtime_catalog.as_ref().expect("runtime catalogue"),
                            data_catalog.as_ref(),
                            deadline,
                        )?;
                    } else {
                        progress_sources(
                            guard,
                            &need,
                            &key,
                            &plan,
                            &plan_demands,
                            &catalog,
                            deadline,
                        )?;
                    }
                    #[cfg(test)]
                    { micros[6] += timer.elapsed().as_micros() as u64; }
                }
                attempt::Attempt::Complete(certificate, selected) => {
                    #[cfg(test)]
                    eprintln!("PINNED_PREPARATION_PHASES {:?} {:?}", calls, micros);
                    return capture::Completion {
                        mode: &mode,
                        key: &key,
                        plan: &plan,
                        runtime_plan: runtime_plan.as_ref(),
                        runtime_profile,
                        namespace_facts,
                        data_plan: data_plan.as_ref(),
                        catalog: &catalog,
                        runtime_catalog: runtime_catalog.as_ref(),
                        data_catalog: data_catalog.as_ref(),
                        certificate,
                        selected,
                        owner: owner.as_deref(),
                        deadline,
                        #[cfg(test)]
                        hook,
                    }
                    .complete(self, guard.command(), stages);
                }
            }
        }
        Err(refusal("tool preparation made no progress"))
    }
}

pub(in crate::runtime::dice) fn finalize<T>(
    runtime: &WorkspaceRuntime,
    guard: &mut NativeDemandAbortGuard<'_>,
    result: Result<T, NativeDemandSessionError>,
    deadline: Instant,
) -> Result<T, NativeDemandSessionError> {
    finalize_with_hook(
        runtime,
        guard,
        result,
        deadline,
        #[cfg(test)]
        None,
        #[cfg(test)]
        None,
    )
}

fn finalize_with_hook<T>(
    runtime: &WorkspaceRuntime,
    guard: &mut NativeDemandAbortGuard<'_>,
    result: Result<T, NativeDemandSessionError>,
    deadline: Instant,
    #[cfg(test)] hook: Option<&dyn Fn(ToolPhase<'_>) -> Result<(), NativeDemandSessionError>>,
    #[cfg(test)] stages: Option<&setup::Stages>,
) -> Result<T, NativeDemandSessionError> {
    // Underlying source stages/certificates remain alive until restoration.
    let suppression = guard.suppress_attempt();
    #[cfg(test)]
    let before = match (hook, stages) {
        (Some(hook), Some(stages)) => hook(ToolPhase::BeforeRestore(stages)),
        _ => Ok(()),
    };
    let restoration = guard
        .command
        .as_mut()
        .expect("tool command")
        .discard_in_place();
    match restoration {
        Ok(()) => {
            guard.phase = NativeDemandAbortPhase::Closed;
            guard.command = None;
            let drained = runtime.wait_source_idle();
            #[cfg(test)]
            let after = match (hook, stages) {
                (Some(hook), Some(stages)) => hook(ToolPhase::AfterRestore(stages)),
                _ => Ok(()),
            };
            // Scoped cleanup is attempted even after acquisition failure. The
            // primary refusal remains authoritative if cleanup also fails.
            if runtime.source_scope().is_some() && result.is_err() {
                return result;
            }
            drained?;
            suppression?;
            #[cfg(test)]
            {
                before?;
                after?;
            }
            if result.is_ok() || runtime.source_scope().is_none() {
                runtime.check_source_scope()?;
                if Instant::now() >= deadline {
                    return Err(refusal("tool preparation cancelled"));
                }
            }
            result
        }
        Err(error) => {
            guard.phase = NativeDemandAbortPhase::FailClosed;
            let drained = runtime.wait_source_idle();
            if runtime.source_scope().is_some() && result.is_err() {
                return result;
            }
            drained?;
            Err(error)
        }
    }
}
