//! Private descriptor view of genuine normal namespace facts; no kernel mount.
#![allow(dead_code)]
use std::fs::File;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Instant;

use selected_tool_source::prepare::ScopedSelectedSources;
use selected_tool_source::prepare::SelectedSourceContinuation;
use slug_bzlmod_v2::GuestNamespacePolicy;
use slug_bzlmod_v2::GuestNamespaceTransaction;
use slug_loading_v2::GuestNamespaceBinding;
use slug_loading_v2::GuestNamespaceNode;
use slug_loading_v2::GuestNamespaceNodeKind;
use slug_loading_v2::ObservedGuestNamespaceFacts;
use slug_loading_v2::SelectedGuestNamespaceFactsKey;
use slug_workspace_v2::BudgetedImageBlock;
use slug_workspace_v2::ImageDescriptorReservation;

use super::*;
use crate::runtime::input_image;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use crate::runtime::repository_physical_root::SelectedProcessReplay;

#[path = "guest_namespace/attempt.rs"]
pub(super) mod attempt;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "guest_namespace/install.rs"]
mod install;
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "guest_namespace/owner.rs"]
mod owner;
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "guest_namespace/query_handoff.rs"]
mod query_handoff;
#[path = "guest_namespace/reader.rs"]
mod reader;
#[cfg(all(test, target_os = "linux"))]
#[path = "guest_namespace/tests.rs"]
pub(in crate::runtime::dice) mod tests;

fn failure(message: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::Computation(anyhow::anyhow!(message))
}
pub(super) fn install_transaction(
    data: &mut UserComputationData,
    runtime: &WorkspaceRuntime,
    policy: Option<GuestNamespacePolicy>,
) -> anyhow::Result<()> {
    if let Some(policy) = policy {
        data.data.set(GuestNamespaceTransaction::new(
            runtime.repository_materializer.workspace().dupe(),
            Some(policy),
            runtime.image_resources.descriptor_budget().dupe(),
        )?);
    }
    Ok(())
}
pub(super) fn validate(
    command: &NativeDemandCommand<'_>,
    key: &SelectedGuestNamespaceFactsKey,
    facts: &ObservedGuestNamespaceFacts,
    profile: &slug_loading_v2::ObservedRuntimeSourceProfile,
) -> Result<(), NativeDemandSessionError> {
    let policy = command
        .inputs
        .request
        .guest_namespace
        .ok_or_else(|| failure("missing guest policy"))?;
    let tx = GuestNamespaceTransaction::new(
        command.runtime.repository_materializer.workspace().dupe(),
        Some(policy),
        command.runtime.image_resources.descriptor_budget().dupe(),
    )
    .map_err(|_| failure("guest transaction resource"))?;
    let scratch = command
        .scratch_metadata
        .as_ref()
        .ok_or_else(|| failure("missing scratch authority"))?
        .transaction()?;
    if !facts.matches_key(key)
        || facts.profile() != profile
        || facts.policy() != policy
        || !facts.same_resources(&command.runtime.scratch_resources)
        || tx.workspace() != key.workspace()
        || !tx.same_budget(command.runtime.image_resources.descriptor_budget())
        || !facts.authorized_by(
            &tx,
            &runtime_sources::declaration_transaction(command)?,
            &scratch,
            &command.runtime.scratch_resources,
        )
    {
        return Err(failure("foreign guest namespace authority"));
    }
    Ok(())
}
struct ViewOwner {
    facts: ObservedGuestNamespaceFacts,
    sources: runtime_sources::CertifiedRuntimeSourcesLease,
    data: Option<selected_label_data::prepare::Lease>,
    command_scope: Option<Arc<source_service::SourceServiceScope>>,
    invalid: AtomicBool,
    budget: slug_workspace_v2::ImageDescriptorBudget,
}
#[derive(Clone, Dupe)]
pub(in crate::runtime) struct PreparedGuestNamespaceViewLease(BudgetedImageBlock<ViewOwner>);
impl fmt::Debug for PreparedGuestNamespaceViewLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedGuestNamespaceViewLease")
            .field("valid", &self.is_valid())
            .finish_non_exhaustive()
    }
}

/// Command-local discovery evidence and the immutable inputs that produced it.
pub(super) struct SelectedExtensionCheckpoint<'scope> {
    observed: slug_loading_v2::ObservedSelectedExtensionScratchPrefix,
    request: NativeDemandRequestInputBundle,
    scope: &'scope Arc<source_service::SourceServiceScope>,
}

/// The claimed observation and the drained command that still owns its sources.
pub(super) struct ClaimedExtensionCheckpoint<'a> {
    pub(super) guard: NativeDemandAbortGuard<'a>,
    pub(super) observed: slug_loading_v2::ObservedSelectedExtensionScratchPrefix,
    pub(super) previous_images: [Option<input_image::CapturedInputImageLease>; 3],
}

impl<'a> ClaimedExtensionCheckpoint<'a> {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn predecessor(
        &self,
    ) -> Result<Option<SelectedProcessReplay>, NativeDemandSessionError> {
        let command = self.guard.command();
        let runtime = command.runtime;
        let scope = command.extension_discovery_scope()?;
        let input = command
            .selected_extension_process
            .as_ref()
            .ok_or(NativeDemandSessionError::SelectedExtensionProcessRefused)?;
        SelectedProcessReplay::for_ordinary_checkpoint(
            scope,
            input,
            &self.observed,
            &runtime.scratch_resources,
            &|| runtime.repository_materializer.session_is_active(command.repository_session),
        )
        .map_err(NativeDemandSessionError::RepositoryWorkspace)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn prepare(
        self,
        tool_policy: slug_bzlmod_v2::SelectedToolSourcesPolicy,
    ) -> Result<ActiveSelectedExtension<'a>, NativeDemandSessionError> {
        let Self {
            mut guard,
            observed,
            previous_images,
        } = self;
        let command = guard.command();
        let runtime = command.runtime;
        if !observed.same_resources(&runtime.scratch_resources) {
            return guard.abort(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        let Some(stage_parent) = command.extension_stage_parent.as_ref() else {
            return guard.abort(NativeDemandSessionError::SelectedExtensionProcessRefused);
        };
        let key =
            SelectedGuestNamespaceFactsKey::new(slug_loading_v2::RuntimeSourceProfileKey::new(
                slug_loading_v2::SelectedExtensionToolSourceRequestsKey::new(
                    observed.checkpoint_key(),
                    tool_policy,
                ),
            ));
        let mut preparation = match SelectedExtensionPreparation::new(
            command,
            key,
            stage_parent.dupe(),
            previous_images,
        ) {
            Ok(preparation) => preparation,
            Err(error) => return guard.abort(error),
        };
        preparation.finish(runtime, guard, &observed)
    }
}

pub(super) struct SelectedExtensionPreparation {
    work: Option<(
        slug_loading_v2::SelectedExtensionToolSourcesKey,
        selected_tool_source::PreparationMode,
        selected_tool_source::prepare::setup::Stages,
    )>,
    stage_parent: input_image::CaptureStageParent,
    deadline: Instant,
}

impl SelectedExtensionPreparation {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn new(
        command: &NativeDemandCommand<'_>,
        key: SelectedGuestNamespaceFactsKey,
        stage_parent: input_image::CaptureStageParent,
        previous_images: [Option<input_image::CapturedInputImageLease>; 3],
    ) -> Result<Self, NativeDemandSessionError> {
        let runtime = command.runtime;
        let scope = command.extension_discovery_scope()?;
        let request = &command.inputs.request;
        let (tools, mode) = runtime.selected_guest_namespace_mode(
            key,
            request.runtime_sources.as_ref().map(Dupe::dupe),
            request.guest_namespace,
        )?;
        let mut stages = selected_tool_source::prepare::setup::Stages::new(
            runtime,
            *tools.checkpoint().policy(),
            request.runtime_sources.as_ref(),
            request.guest_namespace,
            Some(&stage_parent),
        )?;
        stages.bind_namespace_scope(scope);
        stages.previous_images = previous_images;
        Ok(Self {
            work: Some((tools, mode, stages)),
            stage_parent,
            deadline: scope.work_deadline(),
        })
    }

    pub(super) fn finish<'a>(
        &mut self,
        runtime: &'a WorkspaceRuntime,
        mut guard: NativeDemandAbortGuard<'a>,
        observed: &slug_loading_v2::ObservedSelectedExtensionScratchPrefix,
    ) -> Result<ActiveSelectedExtension<'a>, NativeDemandSessionError> {
        let (tools, mode, mut stages) = self.work.take().expect("one process preparation");
        let view = prepare_in_command(
            runtime,
            &mut guard,
            tools,
            mode,
            &mut stages,
            Some(observed),
            self.deadline,
        )?;
        Ok(ActiveSelectedExtension {
            guard,
            view,
            stage_parent: self.stage_parent.dupe(),
        })
    }
}

/// A drained, unpublished repository command. Its original materializations
/// and their spellings stay current while the confined process runs.
pub(super) struct ActiveSelectedExtension<'a> {
    // Failure or drop restores DICE and retires the session before releasing the view.
    guard: NativeDemandAbortGuard<'a>,
    view: PreparedGuestNamespaceViewLease,
    stage_parent: input_image::CaptureStageParent,
}
impl<'a> ActiveSelectedExtension<'a> {
    // Child discovery never confers generic launch, tool or replay authority.
    pub(super) fn require_process_execution(&self) -> Result<(), NativeDemandSessionError> {
        let input = self.guard.command().selected_extension_process.as_ref();
        if input.is_some_and(|input| {
            input.prepares_scratch_child()
                || input.probes_scratch_child()
                || input.is_scratch_child_pair()
        }) {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        Ok(())
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn execute_native_selected_view(
        &mut self,
        replay: Option<&mut SelectedProcessReplay>,
        keep_base: bool,
    ) -> Result<
        crate::runtime::repository_physical_root::SelectedProcessObservation,
        NativeDemandSessionError,
    > {
        self.require_process_execution()?;
        self.dispatch_selected_view(replay, keep_base)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn dispatch_selected_view(
        &mut self,
        replay: Option<&mut SelectedProcessReplay>,
        keep_base: bool,
    ) -> Result<
        crate::runtime::repository_physical_root::SelectedProcessObservation,
        NativeDemandSessionError,
    > {
        let command = self
            .guard
            .command
            .as_mut()
            .expect("active selected command");
        let progress = command
            .workspace_progress
            .as_mut()
            .ok_or_else(|| failure("selected tool views require the native workspace command"))?;
        progress.execute_native_selected_view(
            command.runtime,
            command.repository_session,
            self.view.dupe(),
            replay,
            keep_base,
        )
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn authorize_selected_process_replay(
        &self,
        observation: &mut crate::runtime::repository_physical_root::SelectedProcessObservation,
        previous: Option<&SelectedProcessReplay>,
    ) -> Result<SelectedProcessReplay, NativeDemandSessionError> {
        self.require_process_execution()?;
        self.record_selected_process(observation, previous)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn record_selected_process(
        &self,
        observation: &mut crate::runtime::repository_physical_root::SelectedProcessObservation,
        previous: Option<&SelectedProcessReplay>,
    ) -> Result<SelectedProcessReplay, NativeDemandSessionError> {
        let command = self.guard.command();
        let progress = command
            .workspace_progress
            .as_ref()
            .ok_or_else(|| failure("selected replay requires the native workspace command"))?;
        progress.authorize_selected_process_replay(
            command.runtime,
            command.repository_session,
            observation,
            previous,
        )
    }

    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn attach_native_tool_trees(
        &mut self,
    ) -> Result<
        Option<crate::runtime::repository_physical_root::SelectedWorkspace>,
        NativeDemandSessionError,
    > {
        self.require_process_execution()?;
        let command = self
            .guard
            .command
            .as_mut()
            .expect("active selected command");
        let progress = command
            .workspace_progress
            .as_mut()
            .ok_or_else(|| failure("selected tool views require the native workspace command"))?;
        progress.attach_native_tool_trees(
            command.runtime,
            command.repository_session,
            self.view.dupe(),
        )
    }

    pub(super) fn view(&self) -> &PreparedGuestNamespaceViewLease {
        &self.view
    }

    pub(super) fn discard(mut self) -> Result<(), NativeDemandSessionError> {
        let command = self.guard.command();
        let runtime = command.runtime;
        let deadline = command
            .command_scope
            .as_ref()
            .expect("selected command scope")
            .work_deadline();
        selected_tool_source::prepare::finalize(runtime, &mut self.guard, Ok(()), deadline)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn prepare_next(
        mut self,
        key: SelectedGuestNamespaceFactsKey,
        replay: &SelectedProcessReplay,
    ) -> Result<Self, NativeDemandSessionError> {
        let command = self.guard.command();
        if command.is_ordinary_extension_command() {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        let runtime = command.runtime;
        let scope = replay.command_scope();
        let records = self.verify_replay(replay)?;
        let requested_tools = key.profile_key().tool_sources_key();
        let checkpoint = requested_tools.checkpoint();
        if checkpoint.process_index() != records.completed()
            || checkpoint.workspace() != scope.workspace()
            || checkpoint.owner() != records.result().prefix().owner()
            || checkpoint.policy() != records.result().prefix().policy()
        {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        let request = &command.inputs.request;
        let policy = *checkpoint.policy();
        let (tools, mode) = runtime.selected_guest_namespace_mode(
            key,
            request.runtime_sources.as_ref().map(Dupe::dupe),
            request.guest_namespace,
        )?;
        let mut stages = selected_tool_source::prepare::setup::Stages::new(
            runtime,
            policy,
            request.runtime_sources.as_ref(),
            request.guest_namespace,
            Some(&self.stage_parent),
        )?;
        stages.bind_namespace_scope(scope);
        if self.view.is_valid() {
            stages.previous_images = self.view.0.get().sources.tools().captured_images();
        }
        // Scratch and the other private captures stay specific to the
        // completed process. Only exact tool image candidates carry forward.
        drop(self.view);
        Self::install_process_input(
            &mut self.guard,
            slug_loading_v2::SelectedExtensionProcessInput::Replay(records.dupe()),
        )?;
        let view = prepare_in_command(
            runtime,
            &mut self.guard,
            tools,
            mode,
            &mut stages,
            None,
            scope.work_deadline(),
        )?;
        Ok(Self {
            guard: self.guard,
            view,
            stage_parent: self.stage_parent,
        })
    }

    #[cfg(all(
        test,
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn resume_ordinary<R: NativeCommandRoot>(
        self,
        root: R,
        replay: &SelectedProcessReplay,
    ) -> Result<NativeCommandOutcome<'a, R::Terminal>, NativeDemandSessionError> {
        self.resume_ordinary_with_tool_image_reuse(root, replay, true)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn resume_ordinary_with_tool_image_reuse<R: NativeCommandRoot>(
        mut self,
        root: R,
        replay: &SelectedProcessReplay,
        retain_tool_images: bool,
    ) -> Result<NativeCommandOutcome<'a, R::Terminal>, NativeDemandSessionError> {
        let records = match self.advance_for_replay(replay) {
            Ok(records) => records,
            Err(error) => return self.guard.abort(error),
        };
        self.drive_after_replay(root, replay, records, retain_tool_images)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn advance_for_replay<'r>(
        &mut self,
        replay: &'r SelectedProcessReplay,
    ) -> Result<&'r slug_loading_v2::SelectedExtensionReplay, NativeDemandSessionError> {
        let records = self.verify_replay(replay)?;
        let command = self.guard.command();
        let runtime = command.runtime;
        let input = command
            .selected_extension_process
            .as_ref()
            .filter(|_| command.is_ordinary_extension_command())
            .ok_or(NativeDemandSessionError::SelectedExtensionProcessRefused)?
            .advance_ordinary(records, &runtime.scratch_resources)
            .map_err(|_| NativeDemandSessionError::SelectedExtensionProcessRefused)?;
        Self::install_process_input(&mut self.guard, input)?;
        let command = self.guard.command.as_mut().expect("active selected command");
        command
            .workspace_progress
            .as_mut()
            .ok_or_else(|| failure("selected replay requires the native workspace command"))?
            .park_selected_replay_comparison(replay.command_scope())?;
        if let Some(graph) = &mut self.guard.qualification_graph {
            graph.replay_comparison_parked = command.replay_comparison_boundary();
        }
        command
            .refresh_ordinary_extension_inputs(replay.command_scope().work_deadline())
            .map_err(selected_scratch_source::repository_execute_refresh_context)?;
        Ok(records)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn drive_after_replay<R: NativeCommandRoot>(
        self,
        root: R,
        replay: &SelectedProcessReplay,
        records: &slug_loading_v2::SelectedExtensionReplay,
        retain_tool_images: bool,
    ) -> Result<NativeCommandOutcome<'a, R::Terminal>, NativeDemandSessionError> {
        let command = self.guard.command();
        let runtime = command.runtime;
        let borrowed_scope = (!command.owns_command_scope).then(|| replay.command_scope());
        // These leases are only candidates for a fresh authenticated successor.
        // After the final admitted Execute they can retire before graph evaluation.
        let previous_images = if retain_tool_images && self.view.is_valid() {
            self.view.0.get().sources.tools().captured_images()
        } else {
            [None, None, None]
        };
        drop(self.view);
        let mut outcome = runtime.drive_guarded_command_attempts(
            root,
            self.guard,
            borrowed_scope,
            None,
            None,
        )?;
        if let NativeCommandOutcome::Claimed(claim) = &mut outcome
            && claim
                .observed
                .prefix()
                .predecessor()
                .is_some_and(|previous| previous.same_instance(records.result()))
        {
            claim.previous_images = previous_images;
        }
        Ok(outcome)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn finish<R: NativeCommandRoot>(
        mut self,
        root: R,
        replay: &SelectedProcessReplay,
    ) -> Result<DrivenCommand<R::Terminal>, NativeDemandSessionError> {
        if self.guard.command().is_ordinary_extension_command() {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        let records = self.verify_replay(replay)?;
        Self::install_process_input(
            &mut self.guard,
            slug_loading_v2::SelectedExtensionProcessInput::Replay(records.dupe()),
        )?;
        let command = self.guard.command();
        let runtime = command.runtime;
        // The immutable replay is installed on this command. An owned writer
        // may now retire, so graph retries follow the command's current scope.
        let borrowed_scope = (!command.owns_command_scope).then(|| replay.command_scope());
        match runtime.drive_guarded_command_attempts(
            root,
            self.guard,
            borrowed_scope,
            None,
            None,
        )? {
            NativeCommandOutcome::Complete(command) => Ok(command),
            NativeCommandOutcome::Prepared(_) | NativeCommandOutcome::Claimed(_) => {
                unreachable!("command did not request a checkpoint handoff")
            }
        }
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn verify_replay<'replay>(
        &self,
        replay: &'replay SelectedProcessReplay,
    ) -> Result<&'replay slug_loading_v2::SelectedExtensionReplay, NativeDemandSessionError> {
        let records = replay
            .records()
            .map_err(|_| failure("inactive selected process replay"))?;
        if !self
            .guard
            .command()
            .command_scope
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, replay.command_scope()))
            || !records.was_prepared_with(self.view.facts())
        {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        Ok(records)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn install_process_input(
        guard: &mut NativeDemandAbortGuard<'a>,
        input: slug_loading_v2::SelectedExtensionProcessInput,
    ) -> Result<(), NativeDemandSessionError> {
        let command = guard.command.as_mut().unwrap();
        let runtime = command.runtime;
        // Revoke the completed process's raw tool proof cells before replay.
        if let Some(previous) = &command.scratch_metadata {
            runtime.runtime.block_on(async {
                let data = runtime
                    .user_computation_data(None)
                    .map_err(|error| NativeDemandSessionError::Injection(error.into()))?;
                let mut updater = runtime.dice.updater_with_data(data);
                previous.inject(&mut updater, true)?;
                drop(runtime.request_revision.commit(updater).await);
                Ok::<_, NativeDemandSessionError>(())
            })?;
            runtime.wait_source_idle()?;
            command.scratch_metadata = None;
        }
        command.selected_extension_process = Some(input);
        Ok(())
    }
}

fn prepare_in_command(
    runtime: &WorkspaceRuntime,
    guard: &mut NativeDemandAbortGuard<'_>,
    tools: slug_loading_v2::SelectedExtensionToolSourcesKey,
    mode: selected_tool_source::PreparationMode,
    stages: &mut selected_tool_source::prepare::setup::Stages,
    expected: Option<&slug_loading_v2::ObservedSelectedExtensionScratchPrefix>,
    deadline: Instant,
) -> Result<PreparedGuestNamespaceViewLease, NativeDemandSessionError> {
    let result = runtime.prepare_selected_sources_in_command(
        tools,
        mode,
        stages,
        guard,
        None,
        expected,
        deadline,
        #[cfg(test)]
        None,
    );
    match result {
        Ok(selected_tool_source::PreparedLease::Namespace(view)) => Ok(view),
        Ok(_) => unreachable!("namespace preparation mode"),
        Err(error) => selected_tool_source::prepare::finalize(runtime, guard, Err(error), deadline),
    }
}

#[cfg(test)]
impl PreparedGuestNamespaceViewLease {
    pub(in crate::runtime::dice) fn stream_regular_for_test(
        &self,
        path: &str,
        sink: &mut dyn FnMut(&[u8]),
        active: &dyn Fn() -> bool,
    ) -> Result<(), ()> {
        self.read_regular(
            path,
            &mut |chunk| {
                sink(chunk);
                Ok(())
            },
            active,
        )
        .map_err(|_| ())
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) trait InstalledConfiguredReplayRoot: NativeCommandRoot {
    fn replay_workspace(&self) -> &NormalizedAbsolutePath;

    fn bootstrap_graph_clock(&self) -> Option<source_service::InstalledCommandClock> {
        None
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) fn is_bootstrap_graph_target(target: &str) -> bool {
    matches!(TargetPattern::parse(target), Ok(TargetPattern::Single(label))
        if label.repo().is_root()
            && label.package().as_str() == "app/slug_cli_v2"
            && label.target().as_str() == "slug")
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) fn is_bootstrap_graph_expression(expression: &QueryExpression) -> bool {
    match &expression.kind {
        slug_query_v2::QueryExpressionKind::TargetLiteral(literal) => {
            is_bootstrap_graph_target(literal)
        }
        _ => expression
            .cquery_deps_spec()
            .is_some_and(|deps| is_bootstrap_graph_target(deps.target())),
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl InstalledConfiguredReplayRoot for RootQueryCommandObservationKey {
    fn replay_workspace(&self) -> &NormalizedAbsolutePath {
        self.workspace()
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl InstalledConfiguredReplayRoot for CqueryCommandRoot {
    fn replay_workspace(&self) -> &NormalizedAbsolutePath {
        &self.workspace
    }

    fn bootstrap_graph_clock(&self) -> Option<source_service::InstalledCommandClock> {
        use source_service::InstalledCommandClock;
        if is_full_bootstrap_cquery(&self.expression, self.include_implicit, self.include_tool) {
            Some(InstalledCommandClock::BootstrapConfiguredGraph)
        } else {
            is_bootstrap_graph_expression(&self.expression)
                .then_some(InstalledCommandClock::BootstrapGraph)
        }
    }
}

pub(super) fn is_full_bootstrap_cquery(
    expression: &QueryExpression,
    include_implicit: bool,
    include_tool: bool,
) -> bool {
    !include_implicit
        && include_tool
        && expression.cquery_deps_spec().is_some_and(|deps| {
            deps.target() == "//app/slug_cli_v2:slug" && deps.depth().is_none()
        })
}

#[test]
fn full_bootstrap_cquery_requires_depthless_self_deps_with_tools() {
    let full = QueryExpression::parse("deps(//app/slug_cli_v2:slug)").unwrap();
    assert!(is_full_bootstrap_cquery(&full, false, true));
    assert!(!is_full_bootstrap_cquery(&full, true, true));
    assert!(!is_full_bootstrap_cquery(&full, false, false));
    for text in [
        "//app/slug_cli_v2:slug",
        "deps(//app/slug_cli_v2:slug, 1)",
        "deps(@other//app/slug_cli_v2:slug)",
    ] {
        let parsed = QueryExpression::parse(text).unwrap();
        assert!(!is_full_bootstrap_cquery(&parsed, false, true));
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[test]
fn bootstrap_graph_clock_admits_only_the_exact_graph_selectors() {
    let root = "//app/slug_cli_v2:slug";
    let alternate = "//app/slug_cli_v2:slug_cli_v2";
    for (expression, eligible) in [
        (root.to_owned(), true),
        (format!("deps({root})"), true),
        (format!("deps({root}, 1)"), true),
        (alternate.to_owned(), false),
        (format!("deps({alternate})"), false),
        (format!("@foreign{root}"), false),
        (format!("deps(@foreign{root})"), false),
        (format!("deps(set({root}))"), false),
        ("//app/slug_cli_v2:all".to_owned(), false),
        (format!("rdeps(deps({root}), {alternate})"), false),
        (format!("set({root})"), false),
        (format!("{root} + {root}"), false),
        (format!("{root} + {alternate}"), false),
    ] {
        let expression = QueryExpression::parse(&expression).unwrap();
        assert_eq!(is_bootstrap_graph_expression(&expression), eligible);
    }
    for (expression, eligible) in [
        (root.to_owned(), true),
        (format!("deps({root})"), true),
        (format!(r#"mnemonic("Rustc", deps({root}))"#), true),
        (format!("deps({alternate})"), false),
        (format!("@foreign{root}"), false),
        ("//app/slug_cli_v2:all".to_owned(), false),
    ] {
        let expression = QueryExpression::parse(&expression).unwrap();
        let selector = slug_query_v2::aquery_expression_spec(&expression).unwrap();
        assert_eq!(is_bootstrap_graph_target(selector.target()), eligible);
    }
}

impl WorkspaceRuntime {
    /// Record a first blocked scratch consumer without granting tool preparation,
    /// a staging directory, replay or a different Source clock.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn drive_installed_cquery_without_admission(
        &self,
        request: NativeDemandRequestInputBundle,
        root: CqueryCommandRoot,
    ) -> Result<DrivenCommand<CqueryCommandTerminal>, NativeDemandSessionError> {
        let preflight = self.begin_native_demand_command_with_inputs(request)?;
        let mut guard = NativeDemandAbortGuard::new(preflight.into_command());
        let command = guard.command.as_mut().expect("live installed cquery");
        command.selected_extension_process = Some(
            slug_loading_v2::SelectedExtensionProcessInput::probe_scratch_child(
                self.repository_materializer.workspace().dupe(),
            ),
        );
        match self.drive_guarded_command_attempts(root, guard, None, None, None)? {
            NativeCommandOutcome::Complete(command) => Ok(command),
            NativeCommandOutcome::Prepared(_) | NativeCommandOutcome::Claimed(_) => {
                Err(NativeDemandSessionError::SelectedExtensionProcessRefused)
            }
        }
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn drive_installed_configured_replay<R: InstalledConfiguredReplayRoot>(
        &self,
        request: NativeDemandRequestInputBundle,
        root: R,
        admission: &super::super::installed_cquery_admission::InstalledCqueryAdmission,
    ) -> Result<DrivenCommand<R::Terminal>, NativeDemandSessionError> {
        let clock = self
            .installed_bootstrap_build
            .then(|| root.bootstrap_graph_clock())
            .flatten()
            .unwrap_or(source_service::InstalledCommandClock::Cquery);
        self.drive_installed_configured_replay_with_clock(request, root, admission, clock)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn drive_installed_configured_replay_with_clock<R: InstalledConfiguredReplayRoot>(
        &self,
        mut request: NativeDemandRequestInputBundle,
        root: R,
        admission: &super::super::installed_cquery_admission::InstalledCqueryAdmission,
        clock: source_service::InstalledCommandClock,
    ) -> Result<DrivenCommand<R::Terminal>, NativeDemandSessionError> {
        if matches!(
            clock,
            source_service::InstalledCommandClock::BootstrapConfiguredGraph
        ) && !(self.installed_bootstrap_build
            && matches!(
                root.bootstrap_graph_clock(),
                Some(source_service::InstalledCommandClock::BootstrapConfiguredGraph)
            ))
        {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        let budget = self.image_resources.descriptor_budget();
        let (runtime_policy, guest_policy) = admission
            .policies(root.replay_workspace(), budget)
            .map_err(NativeDemandSessionError::Computation)?;
        request.runtime_sources = Some(runtime_policy);
        request.guest_namespace = Some(guest_policy);

        let mut outcome = self.drive_ordinary_extension_discovery_with_source(
            request,
            root.clone(),
            slug_bzlmod_v2::SelectedScratchPolicy::plain(),
            NativeDemandSourceScope::Installed(clock),
        )?;
        loop {
            let claim = match outcome {
                NativeCommandOutcome::Complete(command) => return Ok(command),
                NativeCommandOutcome::Claimed(claim) => claim,
                NativeCommandOutcome::Prepared(_) => {
                    return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
                }
            };
            let prefix = claim.observed.prefix();
            let owner = prefix.owner().dupe();
            let ordinal = prefix.process_index();
            let step_error = |step: &str, error: NativeDemandSessionError| {
                let message = format!(
                    "{step} Execute {ordinal} for {}: {}",
                    owner.unique_name(),
                    installed_repository_step_detail(&error)
                );
                NativeDemandSessionError::Computation(anyhow::Error::new(error).context(message))
            };
            let mut previous = claim
                .predecessor()
                .map_err(|error| step_error("checking the predecessor of", error))?;
            let (tool_policy, retain_tool_images) = admission.tool_policy(&claim.observed)?;
            let mut active = claim
                .prepare(tool_policy)
                .map_err(|error| step_error("preparing", error))?;
            let mut observation = active
                .execute_native_selected_view(previous.as_mut(), retain_tool_images)
                .map_err(|error| step_error("running or capturing", error))?;
            let replay = active
                .authorize_selected_process_replay(&mut observation, previous.as_ref())
                .map_err(|error| step_error("authorizing", error))?;
            let result = observation.result();
            let completion = (
                result.return_code(),
                result.stdout().len(),
                result.stderr().len(),
                result.entries().len(),
            );
            drop(observation);
            outcome = active
                .resume_ordinary_with_tool_image_reuse(root.clone(), &replay, retain_tool_images)
                .map_err(|error| {
                    let (code, stdout, stderr, entries) = completion;
                    step_error(
                        &format!(
                            "resuming after authorized result (exit {code}, {stdout}/{stderr} stdout/stderr bytes, {entries} captured entries) from"
                        ),
                        error,
                    )
                })?;
        }
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn drive_ordinary_extension_discovery<R: NativeCommandRoot>(
        &self,
        request: NativeDemandRequestInputBundle,
        root: R,
        policy: slug_bzlmod_v2::SelectedScratchPolicy,
    ) -> Result<NativeCommandOutcome<'_, R::Terminal>, NativeDemandSessionError> {
        self.drive_ordinary_extension_discovery_with_source(
            request,
            root,
            policy,
            NativeDemandSourceScope::Default,
        )
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn drive_ordinary_extension_discovery_with_source<R: NativeCommandRoot>(
        &self,
        request: NativeDemandRequestInputBundle,
        root: R,
        policy: slug_bzlmod_v2::SelectedScratchPolicy,
        source: NativeDemandSourceScope<'_>,
    ) -> Result<NativeCommandOutcome<'_, R::Terminal>, NativeDemandSessionError> {
        if self.repository_workspace_policy()
            != slug_bzlmod_v2::RepositoryWorkspaceExecutionPolicy::LinuxReadOnlyHostV1
        {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        let preflight = self.begin_native_demand_command_with_source(request, source)?;
        let mut guard = NativeDemandAbortGuard::new(preflight.into_command());
        let command = guard.command.as_mut().expect("live discovery command");
        let scope = command.extension_discovery_scope()?;
        command.selected_extension_process =
            Some(slug_loading_v2::SelectedExtensionProcessInput::discover(
                scope.workspace().dupe(),
                policy,
            ));
        command.extension_stage_parent = Some(
            input_image::CaptureStageParent::new(&self.image_resources)
                .map_err(NativeDemandSessionError::InputImage)?,
        );
        // Optional reuse must leave the source image ledger available for mandatory inputs.
        const EXTENSION_REPLAY_MEMO_BYTES: usize = 8 * 1024 * 1024;
        let make_memo = if root.uses_build_glob_prefix() {
            slug_loading_v2::SelectedExtensionReplayMemo::new_with_build_glob_prefix
        } else {
            slug_loading_v2::SelectedExtensionReplayMemo::new
        };
        command.extension_replay_memo =
            make_memo(&self.scratch_resources, EXTENSION_REPLAY_MEMO_BYTES);
        self.drive_guarded_command_attempts(root, guard, None, None, None)
    }

    pub(super) fn validate_selected_command_scope(
        &self,
        scope: &Arc<source_service::SourceServiceScope>,
    ) -> Result<(), NativeDemandSessionError> {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let command = scope.command_resources().is_some();
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        let command = false;
        if !command
            || scope.workspace() != self.repository_materializer.workspace()
            || self
                .source_scope()
                .is_some_and(|installed| !Arc::ptr_eq(installed, scope))
        {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        scope
            .check()
            .map_err(NativeDemandSessionError::SourceService)
    }

    pub(super) fn prepare_selected_guest_namespace_view(
        &self,
        key: SelectedGuestNamespaceFactsKey,
        runtime_policy: Option<slug_bzlmod_v2::RuntimeSourceDeclarationPolicy>,
        guest_policy: Option<GuestNamespacePolicy>,
    ) -> Result<PreparedGuestNamespaceViewLease, NativeDemandSessionError> {
        self.prepare_selected_guest_namespace_view_inner(
            key,
            runtime_policy,
            guest_policy,
            #[cfg(test)]
            None,
        )
    }
    fn prepare_selected_guest_namespace_view_inner(
        &self,
        key: SelectedGuestNamespaceFactsKey,
        runtime_policy: Option<slug_bzlmod_v2::RuntimeSourceDeclarationPolicy>,
        guest_policy: Option<GuestNamespacePolicy>,
        #[cfg(test)] hook: Option<
            &dyn Fn(selected_tool_source::ToolPhase<'_>) -> Result<(), NativeDemandSessionError>,
        >,
    ) -> Result<PreparedGuestNamespaceViewLease, NativeDemandSessionError> {
        self.prepare_selected_guest_namespace(
            key,
            runtime_policy,
            guest_policy,
            None,
            #[cfg(test)]
            hook,
        )
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn prepare_selected_guest_namespace_replay(
        &self,
        key: SelectedGuestNamespaceFactsKey,
        request: NativeDemandRequestInputBundle,
        replay: &crate::runtime::repository_physical_root::SelectedProcessReplay,
    ) -> Result<PreparedGuestNamespaceViewLease, NativeDemandSessionError> {
        let records = replay
            .records()
            .map_err(|_| failure("inactive selected process replay"))?;
        if key
            .profile_key()
            .tool_sources_key()
            .checkpoint()
            .process_index()
            != records.completed()
        {
            return Err(failure("selected process replay call index"));
        }
        self.prepare_scoped_selected_guest_namespace(
            key,
            ScopedSelectedSources {
                request,
                scope: replay.command_scope(),
                continuation: SelectedSourceContinuation::Replay(records),
            },
        )
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn drive_selected_extension_replay<R: NativeCommandRoot>(
        &self,
        request: NativeDemandRequestInputBundle,
        root: R,
        replay: &crate::runtime::repository_physical_root::SelectedProcessReplay,
    ) -> Result<DrivenCommand<R::Terminal>, NativeDemandSessionError> {
        let records = replay
            .records()
            .map_err(|_| failure("inactive selected process replay"))?;
        self.drive_command_inner(
            request,
            root,
            Some((
                slug_loading_v2::SelectedExtensionProcessInput::Replay(records.dupe()),
                replay.command_scope(),
            )),
            None,
        )
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn discover_selected_extension_checkpoint<'scope, R: NativeCommandRoot>(
        &self,
        request: NativeDemandRequestInputBundle,
        root: R,
        key: slug_loading_v2::HostSelectedExtensionScratchPrefixKey,
        scope: &'scope Arc<source_service::SourceServiceScope>,
    ) -> Result<SelectedExtensionCheckpoint<'scope>, NativeDemandSessionError> {
        if key.workspace() != self.repository_materializer.workspace() || key.process_index() != 0 {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        let outcome = self.drive_command_inner(
            request.clone(),
            root,
            Some((
                slug_loading_v2::SelectedExtensionProcessInput::First(Arc::new(key)),
                scope,
            )),
            None,
        );
        // The driver drains and restores before exposing the observation.
        match outcome {
            Err(NativeDemandSessionError::SelectedExtensionProcessPending(observed)) => {
                Ok(SelectedExtensionCheckpoint {
                    observed,
                    request,
                    scope,
                })
            }
            Err(error) => Err(error),
            Ok(_) => Err(NativeDemandSessionError::SelectedExtensionProcessRefused),
        }
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn prepare_selected_guest_namespace_checkpoint(
        &self,
        key: SelectedGuestNamespaceFactsKey,
        checkpoint: &SelectedExtensionCheckpoint<'_>,
    ) -> Result<PreparedGuestNamespaceViewLease, NativeDemandSessionError> {
        let expected = &checkpoint.observed;
        if !expected.matches_key(key.profile_key().tool_sources_key().checkpoint())
            || !expected.same_resources(&self.scratch_resources)
        {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        self.prepare_scoped_selected_guest_namespace(
            key,
            ScopedSelectedSources {
                request: checkpoint.request.clone(),
                scope: checkpoint.scope,
                continuation: SelectedSourceContinuation::First(expected),
            },
        )
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn prepare_selected_extension_first_active<'a, R: NativeCommandRoot>(
        &'a self,
        request: NativeDemandRequestInputBundle,
        root: R,
        key: SelectedGuestNamespaceFactsKey,
        scope: &Arc<source_service::SourceServiceScope>,
    ) -> Result<ActiveSelectedExtension<'a>, NativeDemandSessionError> {
        self.validate_selected_command_scope(scope)?;
        let preflight = self.begin_native_demand_command_with_scope(request, Some(scope))?;
        Self::prepare_selected_extension_in_command(
            NativeDemandAbortGuard::new(preflight.into_command()),
            root,
            key,
        )
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn prepare_selected_extension_in_command<'a, R: NativeCommandRoot>(
        mut guard: NativeDemandAbortGuard<'a>,
        root: R,
        key: SelectedGuestNamespaceFactsKey,
    ) -> Result<ActiveSelectedExtension<'a>, NativeDemandSessionError> {
        let command = guard.command();
        let runtime = command.runtime;
        let scope = command
            .command_scope
            .clone()
            .ok_or(NativeDemandSessionError::SelectedExtensionProcessRefused)?;
        runtime.validate_selected_command_scope(&scope)?;
        let checkpoint = key.profile_key().tool_sources_key().checkpoint().clone();
        if checkpoint.process_index() != 0 {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        let stage_parent = input_image::CaptureStageParent::new(&runtime.image_resources)
            .map_err(NativeDemandSessionError::InputImage)?;
        let mut preparation =
            SelectedExtensionPreparation::new(command, key, stage_parent, [None, None, None])?;
        guard.command.as_mut().unwrap().selected_extension_process = Some(
            slug_loading_v2::SelectedExtensionProcessInput::First(Arc::new(checkpoint)),
        );
        match runtime.drive_guarded_command_attempts(
            root,
            guard,
            Some(&scope),
            Some(&mut preparation),
            None,
        )? {
            NativeCommandOutcome::Prepared(view) => {
                runtime.validate_selected_command_scope(&scope)?;
                Ok(view)
            }
            NativeCommandOutcome::Complete(_) | NativeCommandOutcome::Claimed(_) => {
                unreachable!("first process must precede publication")
            }
        }
    }

    fn prepare_scoped_selected_guest_namespace(
        &self,
        key: SelectedGuestNamespaceFactsKey,
        scoped: ScopedSelectedSources<'_>,
    ) -> Result<PreparedGuestNamespaceViewLease, NativeDemandSessionError> {
        let scope = scoped.scope;
        let view = self.prepare_selected_guest_namespace(
            key,
            scoped.request.runtime_sources.as_ref().map(Dupe::dupe),
            scoped.request.guest_namespace,
            Some(scoped),
            #[cfg(test)]
            None,
        )?;
        self.validate_selected_command_scope(scope)?;
        Ok(view)
    }

    fn prepare_selected_guest_namespace(
        &self,
        key: SelectedGuestNamespaceFactsKey,
        runtime_policy: Option<slug_bzlmod_v2::RuntimeSourceDeclarationPolicy>,
        guest_policy: Option<GuestNamespacePolicy>,
        scoped: Option<ScopedSelectedSources<'_>>,
        #[cfg(test)] hook: Option<
            &dyn Fn(selected_tool_source::ToolPhase<'_>) -> Result<(), NativeDemandSessionError>,
        >,
    ) -> Result<PreparedGuestNamespaceViewLease, NativeDemandSessionError> {
        let (tools, mode) =
            self.selected_guest_namespace_mode(key, runtime_policy, guest_policy)?;
        match self.prepare_selected_sources_inner(
            tools,
            mode,
            scoped,
            #[cfg(test)]
            hook,
        )? {
            selected_tool_source::PreparedLease::Namespace(view) => Ok(view),
            _ => unreachable!("namespace preparation mode"),
        }
    }

    fn selected_guest_namespace_mode(
        &self,
        key: SelectedGuestNamespaceFactsKey,
        runtime_policy: Option<slug_bzlmod_v2::RuntimeSourceDeclarationPolicy>,
        guest_policy: Option<GuestNamespacePolicy>,
    ) -> Result<
        (
            slug_loading_v2::SelectedExtensionToolSourcesKey,
            selected_tool_source::PreparationMode,
        ),
        NativeDemandSessionError,
    > {
        let guest_policy = guest_policy.ok_or_else(|| failure("missing guest policy"))?;
        let runtime_policy = runtime_policy.ok_or_else(|| failure("missing runtime policy"))?;
        if key.workspace().as_path() != self.workspace
            || runtime_policy.workspace().as_path() != self.workspace
            || !runtime_policy.same_budget(self.image_resources.descriptor_budget())
        {
            return Err(failure("foreign guest workspace or resources"));
        }
        let runtime_key = key.profile_key().clone();
        Ok((
            runtime_key.tool_sources_key(),
            selected_tool_source::PreparationMode::Namespace {
                key,
                runtime_key,
                runtime_policy,
                guest_policy,
            },
        ))
    }
}

impl NativeDemandCommand<'_> {
    pub(super) fn is_ordinary_extension_command(&self) -> bool {
        self.extension_stage_parent.is_some()
    }

    pub(super) fn has_extension_discovery_input(&self) -> bool {
        self.is_ordinary_extension_command()
            || self
                .selected_extension_process
                .as_ref()
                .is_some_and(slug_loading_v2::SelectedExtensionProcessInput::probes_scratch_child)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn refresh_ordinary_extension_inputs(
        &mut self,
        deadline: Instant,
    ) -> Result<(), NativeDemandSessionError> {
        // Preparation's image observations belong to the completed process.
        // Keep its captured images under their leases and refresh only raw paths.
        let observations = self.path_observations.observations();
        let is_image = |demand: &PathObservationDemand| {
            matches!(demand.operation(), PathObservationOperation::InputImage(_))
        };
        if observations.keys().any(is_image) {
            let raw = || observations.iter().filter(|(demand, _)| !is_image(demand));
            let _credit = selected_scratch_source::reserve_raw_refresh(
                self,
                "filter_images",
                raw().map(|(demand, _)| demand),
            )?;
            let baseline = PathObservationEpoch::from_shared(
                raw().map(|(demand, result)| (demand.dupe(), result.dupe())),
            )
            .map_err(NativeDemandSessionError::PathEpoch)?;
            self.path_observations = baseline;
        }
        // Preparation can commit cells after the last ordinary attempt was
        // confirmed. A full injection revokes all known process-only cells.
        self.path_input_ledger.forget_attempt();
        selected_scratch_source::refresh_after_progress(
            self,
            deadline,
            #[cfg(test)]
            None,
        )
    }

    pub(super) fn extension_discovery_scope(
        &self,
    ) -> Result<&Arc<source_service::SourceServiceScope>, NativeDemandSessionError> {
        let scope = self
            .command_scope
            .as_ref()
            .ok_or(NativeDemandSessionError::SelectedExtensionProcessRefused)?;
        self.runtime.validate_selected_command_scope(scope)?;
        Ok(scope)
    }

    pub(super) async fn observe_selected_extension_handoff(
        &self,
        transaction: &mut dice::DiceComputations<'_>,
        prefix: &slug_bzlmod_v2::SelectedScratchPrefix,
    ) -> Result<slug_loading_v2::ObservedSelectedExtensionScratchPrefix, NativeDemandSessionError>
    {
        if self.has_extension_discovery_input() {
            let refused = |reason: String| {
                NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                    ordinal: prefix.process_index(),
                    stage: "claim",
                    reason,
                }
            };
            let input = self
                .selected_extension_process
                .as_ref()
                .ok_or_else(|| refused("missing_input".into()))?;
            let scope = self.extension_discovery_scope()?;
            if !prefix.same_resources(&self.runtime.scratch_resources) {
                return Err(refused("foreign_resources".into()));
            }
            let observed =
                slug_loading_v2::claim_discovered_extension_checkpoint(transaction, input, prefix)
                    .await
                    .map_err(|error| refused(format!("{error:?}")))?;
            self.runtime.validate_selected_command_scope(scope)?;
            #[cfg(all(
                test,
                feature = "installed-cquery-diagnostic",
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            if input.prepares_scratch_child() || input.is_scratch_child_pair() {
                let comparison = self
                    .runtime
                    .blocked_query_comparison
                    .as_ref()
                    .ok_or_else(|| refused("missing_comparison".into()))?;
                if input.is_scratch_child_pair() && input.has_ordinary_replay() {
                    comparison.compare_generate(transaction, &observed).await
                } else {
                    comparison.compare(transaction, &observed).await
                }
                .map_err(|reason| refused(reason.into()))?;
                self.runtime.validate_selected_command_scope(scope)?;
            }
            if input.probes_scratch_child() {
                #[cfg(all(
                    test,
                    feature = "installed-cquery-diagnostic",
                    target_os = "linux",
                    target_arch = "x86_64",
                    target_pointer_width = "64"
                ))]
                if let Some(comparison) = &self.runtime.blocked_query_comparison {
                    comparison.observe(transaction, &observed).await;
                    self.runtime.validate_selected_command_scope(scope)?;
                }
                // Fail inside the attempt. Its owner drops the transaction and
                // drains and aborts the command before returning this error.
                return Err(
                    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                        ordinal: observed.prefix().process_index(),
                        stage: "admission",
                        reason: "selected extension execution is disabled".into(),
                    },
                );
            }
            return Ok(observed);
        }
        let Some(slug_loading_v2::SelectedExtensionProcessInput::First(key)) =
            &self.selected_extension_process
        else {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        };
        if prefix.workspace().normalized_ref() != key.workspace()
            || prefix.owner() != key.owner()
            || prefix.policy() != key.policy()
            || prefix.process_index() != key.process_index()
            || !prefix.same_resources(&self.runtime.scratch_resources)
        {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        let observed = slug_loading_v2::compute_selected_scratch_prefix(transaction, key)
            .await
            .map_err(|e| NativeDemandSessionError::Computation(anyhow::Error::new(e)))?;
        match observed {
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(observed))
                if observed.prefix() == prefix =>
            {
                Ok(observed)
            }
            _ => Err(NativeDemandSessionError::SelectedExtensionProcessRefused),
        }
    }
}
pub(super) fn reserve_owner(
    runtime: &WorkspaceRuntime,
) -> Result<ImageDescriptorReservation, NativeDemandSessionError> {
    runtime
        .image_resources
        .descriptor_budget()
        .try_reserve(std::mem::size_of::<ViewOwner>() + 256)
        .map_err(|e| NativeDemandSessionError::InputImage(e.into()))
}
pub(in crate::runtime::dice) struct ViewCapture {
    partial: Option<ViewOwner>,
    complete: Option<PreparedGuestNamespaceViewLease>,
    credit: Option<ImageDescriptorReservation>,
    command_scope: Option<Arc<source_service::SourceServiceScope>>,
}
impl ViewCapture {
    pub(in crate::runtime::dice) fn new(credit: ImageDescriptorReservation) -> Self {
        Self {
            partial: None,
            complete: None,
            credit: Some(credit),
            command_scope: None,
        }
    }

    pub(in crate::runtime::dice) fn bind_command_scope(
        &mut self,
        scope: &Arc<source_service::SourceServiceScope>,
    ) {
        self.command_scope = Some(scope.clone());
    }
}
pub(super) fn finish(
    facts: ObservedGuestNamespaceFacts,
    sources: runtime_sources::CertifiedRuntimeSourcesLease,
    data: Option<selected_label_data::prepare::Lease>,
    credit: ImageDescriptorReservation,
    budget: &slug_workspace_v2::ImageDescriptorBudget,
) -> Result<PreparedGuestNamespaceViewLease, NativeDemandSessionError> {
    finish_retaining(facts, sources, data, &mut ViewCapture::new(credit), budget)
}
pub(super) fn finish_retaining(
    facts: ObservedGuestNamespaceFacts,
    sources: runtime_sources::CertifiedRuntimeSourcesLease,
    data: Option<selected_label_data::prepare::Lease>,
    capture: &mut ViewCapture,
    budget: &slug_workspace_v2::ImageDescriptorBudget,
) -> Result<PreparedGuestNamespaceViewLease, NativeDemandSessionError> {
    if capture.partial.is_some() || capture.complete.is_some() {
        return Err(failure("guest capture already attempted"));
    }
    capture.partial = Some(ViewOwner {
        facts,
        sources,
        data,
        command_scope: capture.command_scope.take(),
        invalid: AtomicBool::new(false),
        budget: budget.dupe(),
    });
    let owner = capture.partial.as_ref().unwrap();
    if owner.facts.profile() != owner.sources.profile()
        || !capture
            .credit
            .as_ref()
            .is_some_and(|r| r.same_budget(budget))
    {
        return Err(failure("guest capture profile mismatch"));
    }
    if owner.facts.data_sources() != owner.data.as_ref().map(|lease| lease.sources()) {
        return Err(failure("guest data capture association mismatch"));
    }
    let view = match capture
        .credit
        .take()
        .unwrap()
        .freeze_preserving(capture.partial.take().unwrap())
    {
        Ok(block) => PreparedGuestNamespaceViewLease(block),
        Err((error, owner, credit)) => {
            capture.partial = Some(owner);
            capture.credit = Some(credit);
            return Err(NativeDemandSessionError::InputImage(error.into()));
        }
    };
    capture.complete = Some(view.dupe());
    for node in view.facts().nodes() {
        if !matches!(
            node.binding(),
            GuestNamespaceBinding::Scaffold | GuestNamespaceBinding::DataScaffold
        ) {
            view.with_bound_source(node, |_, _| Ok(()))
                .map_err(|_| failure("guest source association mismatch"))?;
        }
    }
    Ok(view)
}

impl PreparedGuestNamespaceViewLease {
    #[cfg(test)]
    pub(in crate::runtime::dice) fn sources(
        &self,
    ) -> &runtime_sources::CertifiedRuntimeSourcesLease {
        &self.0.get().sources
    }
    pub(in crate::runtime) fn facts(&self) -> &ObservedGuestNamespaceFacts {
        &self.0.get().facts
    }
    pub(in crate::runtime) fn authorizes_command_scope(
        &self,
        scope: &Arc<source_service::SourceServiceScope>,
    ) -> bool {
        self.0
            .get()
            .command_scope
            .as_ref()
            .is_none_or(|original| Arc::ptr_eq(original, scope))
    }
    pub(super) fn is_valid(&self) -> bool {
        !self.0.get().invalid.load(Ordering::Acquire)
    }
    fn poison(&self) {
        self.0.get().invalid.store(true, Ordering::Release);
    }
    fn budget(&self) -> &slug_workspace_v2::ImageDescriptorBudget {
        &self.0.get().budget
    }
    fn with_bound_source<R>(
        &self,
        node: &GuestNamespaceNode,
        visitor: impl FnOnce(&File, &Path) -> Result<R, reader::ViewError>,
    ) -> Result<R, reader::ViewError> {
        if self.facts().node(node.index()) != Some(node) {
            return Err(reader::ViewError::Stale);
        }
        let sources = &self.0.get().sources;
        match node.binding() {
            GuestNamespaceBinding::Scaffold | GuestNamespaceBinding::DataScaffold => {
                Err(reader::ViewError::Stale)
            }
            GuestNamespaceBinding::DataLeaf { occurrence } => {
                self.with_data_source(occurrence, node, visitor)
            }
            GuestNamespaceBinding::ScratchEntry { entry } => {
                sources.tools().with_scratch_root(|root, observed| {
                    if observed != self.facts().profile().tool_sources().prefix() {
                        return Err(reader::ViewError::Stale);
                    }
                    let e = observed
                        .prefix()
                        .entries()
                        .get(entry)
                        .ok_or(reader::ViewError::Stale)?;
                    let matches = match (node.kind(), e.blob()) {
                        (GuestNamespaceNodeKind::Directory, None) => true,
                        (GuestNamespaceNodeKind::RegularFile(d), Some(blob)) => {
                            // FULL immutable observed prefix equality above binds
                            // the selected bytes. Actual reads verify the normal
                            // digest incrementally with cancellation per chunk.
                            d.size_bytes() == blob.bytes().len() as u64
                        }
                        _ => false,
                    };
                    if !matches || node.mode() != e.mode() {
                        return Err(reader::ViewError::Stale);
                    }
                    visitor(root, Path::new(e.path().relative()))
                })
            }
            GuestNamespaceBinding::ToolImage { role, entry } => {
                let expected = self
                    .facts()
                    .profile()
                    .tool_sources()
                    .sources()
                    .nth(role)
                    .and_then(|s| s.label_metadata())
                    .ok_or(reader::ViewError::Stale)?
                    .image();
                sources
                    .tools()
                    .with_image_root(role, |root, image| {
                        image_member(root, image, expected, entry, node, visitor)
                    })
                    .ok_or(reader::ViewError::Stale)?
            }
            GuestNamespaceBinding::RuntimeImage { declaration, entry } => {
                let expected = self
                    .facts()
                    .profile()
                    .images()
                    .nth(declaration)
                    .ok_or(reader::ViewError::Stale)?;
                sources
                    .with_image_source(declaration, |root, base, image| {
                        image_member_at_base(root, base, image, expected, entry, node, visitor)
                    })
                    .ok_or(reader::ViewError::Stale)?
            }
        }
    }
}
impl PreparedGuestNamespaceViewLease {
    fn with_data_source<R>(
        &self,
        occurrence: usize,
        node: &GuestNamespaceNode,
        visitor: impl FnOnce(&File, &Path) -> Result<R, reader::ViewError>,
    ) -> Result<R, reader::ViewError> {
        let lease = self.0.get().data.as_ref().ok_or(reader::ViewError::Stale)?;
        let expected = self
            .facts()
            .data_sources()
            .ok_or(reader::ViewError::Stale)?;
        if lease.sources() != expected || expected.profile() != self.facts().profile() {
            return Err(reader::ViewError::Stale);
        }
        let request = expected
            .requests()
            .requests()
            .nth(occurrence)
            .ok_or(reader::ViewError::Stale)?;
        if node.path()
            != request
                .selection()
                .selected_file()
                .as_path()
                .to_str()
                .ok_or(reader::ViewError::Stale)?
        {
            return Err(reader::ViewError::Stale);
        }
        let source = expected
            .sources()
            .nth(occurrence)
            .ok_or(reader::ViewError::Stale)?;
        let (image, entry) = expected.member(source).ok_or(reader::ViewError::Stale)?;
        match source.binding(){
            slug_loading_v2::SelectedDataLabelBinding::StructuralAncestor=>Err(reader::ViewError::Stale),
            slug_loading_v2::SelectedDataLabelBinding::Leaf{..}=>lease.with_leaf(occurrence,|root,relative,actual|{
                if actual!=image || !actual.is_regular_file_root() || actual.entries().len()!=1{return Err(reader::ViewError::Stale)}
                let e=&actual.entries()[0];
                if e.mode()!=node.mode() || !matches!((node.kind(),e.kind()),(GuestNamespaceNodeKind::RegularFile(a),slug_workspace_v2::InputImageEntryKind::RegularFile(b)) if a==b){return Err(reader::ViewError::Stale)}
                visitor(root,relative)
            }).ok_or(reader::ViewError::Stale)?,
            slug_loading_v2::SelectedDataLabelBinding::ToolMember{role,..}=>self.0.get().sources.tools().with_image_root(*role,|root,actual|image_member(root,actual,image,entry,node,visitor)).ok_or(reader::ViewError::Stale)?,
            slug_loading_v2::SelectedDataLabelBinding::RuntimeMember{declaration,..}=>self.0.get().sources.with_image_source(*declaration,|root,base,actual|image_member_at_base(root,base,actual,image,entry,node,visitor)).ok_or(reader::ViewError::Stale)?,
        }
    }
}

fn image_member<R>(
    root: &File,
    image: &slug_workspace_v2::ObservedInputImage,
    expected: &slug_workspace_v2::ObservedInputImage,
    entry: usize,
    node: &GuestNamespaceNode,
    visitor: impl FnOnce(&File, &Path) -> Result<R, reader::ViewError>,
) -> Result<R, reader::ViewError> {
    image_member_at_base(root, Path::new(""), image, expected, entry, node, visitor)
}

fn image_member_at_base<R>(
    root: &File,
    base: &Path,
    image: &slug_workspace_v2::ObservedInputImage,
    expected: &slug_workspace_v2::ObservedInputImage,
    entry: usize,
    node: &GuestNamespaceNode,
    visitor: impl FnOnce(&File, &Path) -> Result<R, reader::ViewError>,
) -> Result<R, reader::ViewError> {
    if image != expected {
        return Err(reader::ViewError::Stale);
    }
    let e = image.entries().get(entry).ok_or(reader::ViewError::Stale)?;
    let same = match (node.kind(), e.kind()) {
        (GuestNamespaceNodeKind::Directory, slug_workspace_v2::InputImageEntryKind::Directory) => {
            true
        }
        (
            GuestNamespaceNodeKind::RegularFile(a),
            slug_workspace_v2::InputImageEntryKind::RegularFile(b),
        ) => a == b,
        (GuestNamespaceNodeKind::Symlink, slug_workspace_v2::InputImageEntryKind::Symlink) => {
            image.is_symlink_root()
                && e.link_target()
                    .is_some_and(|target| target.as_os_str().len() as u64 == node.metadata().size)
        }
        _ => false,
    };
    if !same || node.mode() != e.mode() {
        return Err(reader::ViewError::Stale);
    }
    if image.is_regular_file_root() || image.is_symlink_root() {
        if entry != 0
            || image.entries().len() != 1
            || e.path().as_path() != image.source_root().as_path()
            || base.file_name().map(Path::new) != Some(base)
        {
            return Err(reader::ViewError::Stale);
        }
        return visitor(root, base);
    }
    // Compose the certified relative base without allocating a second path:
    // strip the exact suffix from the normal absolute image root, then borrow
    // the member relative to that actual backing root. No ambient pathname IO.
    let mut backing_root = image.source_root().as_path();
    for component in base.components() {
        if !matches!(component, std::path::Component::Normal(_)) {
            return Err(reader::ViewError::Stale);
        }
        backing_root = backing_root.parent().ok_or(reader::ViewError::Stale)?;
    }
    if image
        .source_root()
        .as_path()
        .strip_prefix(backing_root)
        .ok()
        != Some(base)
    {
        return Err(reader::ViewError::Stale);
    }
    let relative = e
        .path()
        .as_path()
        .strip_prefix(backing_root)
        .map_err(|_| reader::ViewError::Stale)?;
    visitor(root, relative)
}
