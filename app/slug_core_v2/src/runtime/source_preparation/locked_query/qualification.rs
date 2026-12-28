//! Only two-site checks can resume after Query. All checks discard the command.
use std::time::Duration;
use std::time::Instant;

use dupe::Dupe;
use slug_loading_v2::SelectedExtensionProcessInput;
use slug_loading_v2::SelectedExtensionProcessInputKey;

use super::ConfiguredGoal;
use super::InstalledCqueryAdmission;
use super::prepared;
use crate::runtime::dice::*;
use crate::runtime::input_image;

#[path = "launch.rs"]
mod launch;
pub(in crate::runtime::dice) use launch::LaunchPermit;

pub(in crate::runtime::dice) enum LockedQueryRequest {
    Prepare(&'static [u8]),
    LaunchOnce(&'static [u8]),
    PrepareGenerate(&'static [u8]),
    LaunchPair(&'static [u8]),
    ValidateOwner(&'static [u8]),
    Configured(ConfiguredGoal, &'static [u8]),
}

pub(in crate::runtime::dice) enum OwnerContinuation {
    Discard,
    Configured(ConfiguredGoal),
}

// Only counts can leave the discarded command.
pub(in crate::runtime::dice) struct GeneratedReceipt {
    pub(in crate::runtime::dice) entries: usize,
    pub(in crate::runtime::dice) owner: Option<OwnerReceipt>,
}

pub(in crate::runtime::dice) struct OwnerReceipt {
    pub(in crate::runtime::dice) watches: usize,
    pub(in crate::runtime::dice) events: usize,
    pub(in crate::runtime::dice) configured: Option<ConfiguredReceipt>,
}

pub(in crate::runtime::dice) struct ConfiguredReceipt {
    pub(in crate::runtime::dice) path_retries: usize,
    pub(in crate::runtime::dice) ordinal: usize,
    pub(in crate::runtime::dice) hub: Option<FileReceipt>,
    pub(in crate::runtime::dice) registry_reads: usize,
    pub(in crate::runtime::dice) host: Option<FileReceipt>,
    pub(in crate::runtime::dice) toolchains: Option<FileReceipt>,
    pub(in crate::runtime::dice) winsdk: Option<FileReceipt>,
    pub(in crate::runtime::dice) winsdk_env_names: usize,
    pub(in crate::runtime::dice) cc_toolchains: Option<FileReceipt>,
    pub(in crate::runtime::dice) cc_env_names: usize,
    pub(in crate::runtime::dice) shell: Option<FileReceipt>,
    pub(in crate::runtime::dice) shell_env_names: usize,
    pub(in crate::runtime::dice) apple: Option<FileReceipt>,
    pub(in crate::runtime::dice) apple_env_names: usize,
    pub(in crate::runtime::dice) java_proxy: Option<FileReceipt>,
    pub(in crate::runtime::dice) local_jdk: Option<FileReceipt>,
    pub(in crate::runtime::dice) jdk_env_names: usize,
    pub(in crate::runtime::dice) jdk_configs: usize,
    pub(in crate::runtime::dice) jdk_config_batches: usize,
    pub(in crate::runtime::dice) python_env_names: usize,
    pub(in crate::runtime::dice) python_hub: Option<FileReceipt>,
    pub(in crate::runtime::dice) uv: Option<FileReceipt>,
    pub(in crate::runtime::dice) kotlin_capabilities: Option<FileReceipt>,
    pub(in crate::runtime::dice) swift_env_names: usize,
    pub(in crate::runtime::dice) swift_local: Option<FileReceipt>,
    pub(in crate::runtime::dice) python_config: Option<FileReceipt>,
    pub(in crate::runtime::dice) python_paths: usize,
    pub(in crate::runtime::dice) toolchain_slots: usize,
    pub(in crate::runtime::dice) rust_archives: usize,
    pub(in crate::runtime::dice) rust_files: usize,
    pub(in crate::runtime::dice) rust_generation: bool,
    pub(in crate::runtime::dice) rust_package_paths: usize,
    pub(in crate::runtime::dice) compiler_inputs: Option<(usize, usize)>,
    pub(in crate::runtime::dice) compiler_paths: usize,
    pub(in crate::runtime::dice) compiler_template_paths: usize,
}

pub(in crate::runtime::dice) struct FileReceipt {
    pub(in crate::runtime::dice) records: usize,
    pub(in crate::runtime::dice) files: usize,
    pub(in crate::runtime::dice) batches: usize,
}

fn refused(reason: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 0,
        stage: "locked_query",
        reason: reason.into(),
    }
}

impl WorkspaceRuntime {
    pub(in crate::runtime::dice) fn qualify_locked_query(
        &self,
        mut request: NativeDemandRequestInputBundle,
        root: CqueryCommandRoot,
        authorization: LockedQueryRequest,
    ) -> Result<(Duration, Option<GeneratedReceipt>), NativeDemandSessionError> {
        if self.blocked_query_comparison.is_none()
            || self.installed_cquery_admission.is_some()
            || self.installed_bootstrap_build
            || self.source_scope().is_some()
            || !self
                .general_workspaces
                .as_ref()
                .is_some_and(|r| r.has_unstaged_installed_launcher())
            || request.runtime_sources.is_some()
            || request.guest_namespace.is_some()
        {
            return Err(refused("unexpected_command_authority"));
        }
        // The qualification policy is explicit, command-local and independent
        // of the observed site's comparison data.
        let (policy, approval) =
            launch::Approval::parse(authorization, &request.repository_environment)?;
        let (runtime, guest) = policy
            .policies(&root.workspace, self.image_resources.descriptor_budget())
            .map_err(NativeDemandSessionError::Computation)?;
        request.runtime_sources = Some(runtime);
        request.guest_namespace = Some(guest);

        let started = Instant::now();
        let mut guard = match approval.as_ref().and_then(|a| a.pair_input(&root)) {
            Some(input) => self.start_child_command(request, input)?,
            None => self.start_child_preparation(request)?,
        };
        let command = guard.command();
        let prior = command.prior.clone();
        let session = command.repository_session;
        let scope = match command.extension_discovery_scope() {
            Ok(scope) => scope.clone(),
            Err(error) => return guard.abort(error),
        };
        if !command.owns_command_scope
            || scope.work_deadline() > Instant::now() + Duration::from_secs(27)
            || scope.cleanup_deadline() != scope.work_deadline() + Duration::from_secs(3)
            || scope.limits().allow_network
        {
            return guard.abort(refused("wrong_command_scope"));
        }
        // Bind before the first attempt. An existing claim or view cannot
        // be upgraded by supplying an admission after discovery.
        let permit = approval.map(|approval| approval.bind(command, scope.dupe()));
        let result = self.check_and_discard_query(root, guard, &policy, permit);
        let elapsed = started.elapsed();
        // The attempt must be gone before reading DICE again. Discard or
        // abort owns restoration, including when comparison or capture fails.
        if self.repository_materializer.session_is_active(session) {
            return Err(result
                .err()
                .unwrap_or_else(|| refused("live_session_after_discard")));
        }
        self.check_child_retirement(&prior, &scope)?;
        let generated = result?;
        if scope.first_error() != Some(source_service::SourceServiceError::Cancelled) {
            return Err(refused("missing_scope_cancellation"));
        }
        Ok((elapsed, generated))
    }

    pub(in crate::runtime::dice) fn start_child_preparation(
        &self,
        request: NativeDemandRequestInputBundle,
    ) -> Result<NativeDemandAbortGuard<'_>, NativeDemandSessionError> {
        self.start_child_command(
            request,
            SelectedExtensionProcessInput::prepare_scratch_child(
                self.repository_materializer.workspace().dupe(),
            ),
        )
    }

    fn start_child_command(
        &self,
        request: NativeDemandRequestInputBundle,
        input: SelectedExtensionProcessInput,
    ) -> Result<NativeDemandAbortGuard<'_>, NativeDemandSessionError> {
        let preflight = self
            .begin_native_demand_command_with_source(request, NativeDemandSourceScope::Offline)?;
        let mut guard = NativeDemandAbortGuard::new(preflight.into_command());
        let parent = match input_image::CaptureStageParent::new(&self.image_resources) {
            Ok(parent) => parent,
            Err(error) => return guard.abort(NativeDemandSessionError::InputImage(error)),
        };
        let command = guard.command.as_mut().expect("live preparation");
        command.selected_extension_process = Some(input);
        command.extension_stage_parent = Some(parent);
        Ok(guard)
    }

    fn check_and_discard_query<'a>(
        &'a self,
        root: CqueryCommandRoot,
        guard: NativeDemandAbortGuard<'a>,
        policy: &InstalledCqueryAdmission,
        permit: Option<LaunchPermit>,
    ) -> Result<Option<GeneratedReceipt>, NativeDemandSessionError> {
        let NativeCommandOutcome::Claimed(mut claim) =
            self.drive_guarded_command_attempts(root.clone(), guard, None, None, None)?
        else {
            return Err(refused("missing_first_claim"));
        };
        match claim.predecessor() {
            Ok(None) => {}
            Ok(Some(_)) => return claim.guard.abort(refused("unexpected_predecessor")),
            Err(error) => return claim.guard.abort(error),
        }
        let handoff = permit.as_ref().is_some_and(LaunchPermit::is_handoff);
        let tools = match policy.tool_policy(&claim.observed) {
            Ok((tools, next)) if next == handoff => tools,
            Ok(_) => return claim.guard.abort(refused("unexpected_successor")),
            Err(error) => return claim.guard.abort(error),
        };
        // The comparison pins and the separate authorization must agree
        // before accessing any images, even for two genuine tool inputs.
        if super::genuine_root::inputs_tool_policy() != Ok(tools) {
            return claim.guard.abort(refused("unexpected_tool_roles"));
        }
        let active = claim.prepare(tools)?;
        let checked = match active.require_process_execution() {
            Err(NativeDemandSessionError::SelectedExtensionProcessRefused) => {
                prepared::verify(active.view())
            }
            _ => Err("unexpected_launch_authority"),
        };
        if let Ok(inputs) = checked
            && let Some(permit) = permit
        {
            return active.execute_locked_query(permit, root, policy, inputs);
        }
        active.discard()?;
        checked.map(|_| None).map_err(refused)
    }

    fn check_child_retirement(
        &self,
        prior: &AcceptedNativeDemandSnapshot,
        scope: &Arc<source_service::SourceServiceScope>,
    ) -> Result<(), NativeDemandSessionError> {
        {
            let state = self.native_demand_sessions.state.lock().unwrap();
            let now = &state.accepted;
            if !matches!(state.phase, NativeDemandLeasePhase::Idle)
                || now.inputs != prior.inputs
                || now.repository_results != prior.repository_results
                || now.path_observations != prior.path_observations
                || now.repository_environment_frontier != prior.repository_environment_frontier
                || now.download_results != prior.download_results
                || now.selected != prior.selected
                || now.events != prior.events
            {
                return Err(refused("changed_accepted_state"));
            }
        }
        use NativeDemandTestTrace::*;
        if self
            .native_demand_sessions
            .take_trace()
            .iter()
            .any(|event| {
                matches!(
                    event,
                    MaterializerAccepted | AcceptedSnapshotReplaced | OutputBufferMoved
                )
            })
        {
            return Err(refused("unexpected_publication"));
        }
        self.runtime
            .block_on(repository_workspace_driver::command_source_cleanup(
                Some(scope),
                async {
                    let mut tx = self.dice.updater().commit().await;
                    let workspace = self.repository_materializer.workspace();
                    let process = SelectedExtensionProcessInputKey::new(workspace.dupe());
                    let runtime =
                        slug_bzlmod_v2::RuntimeSourceDeclarationPolicyKey::new(workspace.dupe());
                    let guest = slug_bzlmod_v2::RawGuestNamespacePolicyKey::new(workspace.dupe());
                    if !matches!(tx.compute(&process).await, Ok(None))
                        || !matches!(tx.compute(&runtime).await, Ok(None))
                        || !matches!(tx.compute(&guest).await, Ok(None))
                    {
                        return Err(refused("retained_process_inputs"));
                    }
                    drop(tx);
                    self.dice.wait_for_idle().await;
                    Ok(())
                },
            ))
    }
}
