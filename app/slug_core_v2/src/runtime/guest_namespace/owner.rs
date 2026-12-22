//! Terminal evidence for the admitted owner. No acceptance or publication.
use selected_tool_source::attempt::Attempt;
use slug_bzlmod_v2::SelectedScratchProcessResult;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_events_v2::EvaluationEvent;
use slug_loading_v2::HostSelectedExtensionOwnerCertificateObservationKey;
use slug_loading_v2::ObservedHostSelectedExtensionOwnerCertificate;
use slug_loading_v2::SelectedExtensionProcessInputKey;
use slug_workspace_v2::FileContentDigest;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathOperationResult;

use super::*;
use crate::runtime::dice::source_preparation::locked_query;
use crate::runtime::dice::source_preparation::locked_query::OwnerReceipt;

#[path = "configured.rs"]
mod configured;

fn refused(reason: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 2,
        stage: "locked_owner",
        reason: reason.into(),
    }
}

impl ActiveSelectedExtension<'_> {
    pub(super) fn verify_owner(
        &mut self,
        replay: &SelectedProcessReplay,
        inputs: [FileContentDigest; 3],
        configured: Option<(&CqueryCommandRoot, locked_query::ConfiguredGoal)>,
    ) -> Result<OwnerReceipt, NativeDemandSessionError> {
        let records = self.advance_for_replay(replay)?;
        let result = records.result();
        let scope = replay.command_scope();
        let guard = &mut self.guard;
        let command = guard.command();
        let runtime = command.runtime;
        let session = command.repository_session;
        let advanced = command.selected_extension_process.dupe();
        if records.completed() != 2
            || !advanced
                .as_ref()
                .is_some_and(|input| input.is_scratch_child_owner() && input.has_ordinary_replay())
        {
            return Err(refused("unexpected_owner_replay"));
        }
        let key = HostSelectedExtensionOwnerCertificateObservationKey::new(
            runtime.repository_materializer.workspace().dupe(),
            result.prefix().owner().dupe(),
        );
        let check = |command: &NativeDemandCommand<'_>| {
            if !command.owns_command_scope
                || command.repository_session != session
                || !runtime.repository_materializer.session_is_active(session)
                || !Arc::ptr_eq(scope, command.extension_discovery_scope()?)
                || !SelectedExtensionProcessInputKey::equality(
                    &advanced,
                    &command.selected_extension_process,
                )
            {
                return Err(refused("foreign_owner_command"));
            }
            Ok(())
        };
        let ((observed, routes), selected) = loop {
            check(guard.command())?;
            guard.begin_attempt()?;
            let step = runtime
                .runtime
                .block_on(repository_workspace_driver::command_source_work(
                    Some(scope),
                    owner_attempt(runtime, guard, &key, configured.as_ref().map(|_| result)),
                ));
            // The transaction must be gone and its tasks drained before progress.
            guard.command().wait_command_idle()?;
            match step? {
                Attempt::Need(need) => {
                    if need.only_path_observations().is_none()
                        || guard.progress(&need)? != NativeDemandProgress::Paths
                    {
                        return Err(refused("unexpected_owner_need"));
                    }
                }
                Attempt::Complete(value, selected) => break (value, selected),
            }
        };
        let command = guard.command();
        let (events, demands, terminal) = selected.sidecars.into_parts();
        let checked = (|| {
            check(command)?;
            if !Arc::ptr_eq(&command.effects, &selected.effects) {
                return Err(refused("foreign_owner_effects"));
            }
            let certificate = observed
                .result()
                .as_ref()
                .as_ref()
                .map_err(|_| refused("owner_evaluation"))?;
            locked_query::verify_repositories(certificate, result, inputs[0]).map_err(refused)?;
            let generate = self.view.facts().profile().tool_sources().prefix();
            selected_scratch_source::verify_current(
                command,
                &generate.checkpoint_key(),
                generate,
                &demands,
                scope.work_deadline(),
            )?;
            let (snapshot, _validation) = command.selected_snapshot(demands)?;
            for epoch in std::iter::once(observed.observations()).chain(&routes) {
                validate_observed_terminal_with_association(
                    epoch,
                    &snapshot,
                    ObservedSelectionAssociation::SelectedDependencySuperset,
                )?;
            }
            let paths = snapshot.path_observations.observations();
            let _credit = selected_scratch_source::reserve_raw_refresh(
                command,
                "locked_owner",
                paths.keys(),
            )?;
            if input_image_bridge::observe_raw_command_paths(
                command,
                paths.keys().cloned().collect(),
            )? != snapshot.path_observations
            {
                return Err(refused("changed_owner_paths"));
            }
            let watches =
                verify_watches(result, &self.view, observed.observations()).map_err(refused)?;
            let warnings = output(result, "slug_crates/warnings_output.json").map_err(refused)?;
            let events = verify_events(
                warnings,
                events.batches().iter().flat_map(|batch| batch.events()),
            )
            .map_err(refused)?;
            check(command)?;
            Ok((certificate, watches, events))
        })();
        terminal
            .reset_to_idle()
            .map_err(NativeDemandSessionError::Effect)?;
        let (certificate, watches, events) = checked?;
        // Generate has already been appended. Only the configured admission
        // can keep the command live after the owner's terminal has retired.
        let configured = match configured {
            None => None,
            Some((root, goal)) => Some(configured::resume(
                guard,
                root,
                goal,
                result,
                certificate,
                scope,
                check,
            )?),
        };
        Ok(OwnerReceipt {
            watches,
            events,
            configured,
        })
    }
}

async fn start_attempt(
    runtime: &WorkspaceRuntime,
    guard: &mut NativeDemandAbortGuard<'_>,
) -> Result<dice::DiceTransaction, NativeDemandSessionError> {
    let mut updater = runtime
        .dice
        .updater_with_data(guard.attempt_user_computation_data()?);
    guard.inject_attempt(&mut updater)?;
    let tx = runtime.request_revision.commit(updater).await;
    guard
        .command
        .as_mut()
        .expect("live owner command")
        .confirm_attempt_inputs();
    Ok(tx)
}

type OwnerEvidence = (
    ObservedHostSelectedExtensionOwnerCertificate,
    Vec<PathObservationEpoch>,
);

async fn owner_attempt(
    runtime: &WorkspaceRuntime,
    guard: &mut NativeDemandAbortGuard<'_>,
    key: &HostSelectedExtensionOwnerCertificateObservationKey,
    route_source: Option<&SelectedScratchProcessResult>,
) -> Result<Attempt<OwnerEvidence>, NativeDemandSessionError> {
    let mut tx = start_attempt(runtime, guard).await?;
    let outcome = tx
        .compute(key)
        .await
        .map_err(|e| NativeDemandSessionError::Computation(e.into()))?;
    match outcome {
        SourcePreparationOutcome::Need(need) => {
            guard.seal_retry()?;
            Ok(Attempt::Need(need))
        }
        SourcePreparationOutcome::Complete(value) => {
            let observed = value.map_err(|_| refused("owner_observation"))?;
            let routes = if let Some(result) = route_source {
                let certificate = observed
                    .result()
                    .as_ref()
                    .as_ref()
                    .map_err(|_| refused("owner_evaluation"))?;
                match locked_query::verify_routes(
                    &mut tx,
                    runtime.repository_materializer.workspace(),
                    certificate,
                    result.prefix().owner(),
                )
                .await
                .map_err(refused)?
                {
                    SourcePreparationOutcome::Need(need) => {
                        guard.seal_retry()?;
                        return Ok(Attempt::Need(need));
                    }
                    SourcePreparationOutcome::Complete(epochs) => epochs,
                }
            } else {
                Vec::new()
            };
            let selected = guard.select_prepared_inputs(&tx).await?;
            Ok(Attempt::Complete((observed, routes), selected))
        }
    }
}

fn output<'a>(
    result: &'a SelectedScratchProcessResult,
    name: &str,
) -> Result<&'a [u8], &'static str> {
    result
        .entry(name)
        .and_then(|entry| entry.blob())
        .map(|blob| blob.bytes())
        .ok_or("missing_owner_output")
}

fn verify_watches(
    result: &SelectedScratchProcessResult,
    view: &PreparedGuestNamespaceViewLease,
    observed: &PathObservationEpoch,
) -> Result<usize, &'static str> {
    let data = view.facts().data_sources().ok_or("missing_owner_data")?;
    let workspace = result.prefix().workspace().as_path();
    let verify = |path: &Path| {
        let digest = data
            .sources()
            .find_map(|source| {
                let (image, index) = data.member(source)?;
                let entry = image.entries().get(index)?;
                (entry.path().as_path() == path)
                    .then(|| entry.file_digest())
                    .flatten()
            })
            .ok_or("unissued_owner_watch")?;
        observed.observations().iter().any(|(demand, value)| {
            demand.namespace() == PathObservationNamespace::Host
                && demand.path().as_path() == path
                && matches!(value.as_ref(), PathObservationResult::FileDigest(PathOperationResult::Present(current)) if *current == digest)
        }).then_some(()).ok_or("missing_owner_watch")
    };
    let labels = [
        "Cargo.lock",
        ".cargo/config.toml",
        "Cargo.toml",
        "Cargo.Bazel.lock",
    ];
    for file in labels {
        verify(&workspace.join(file))?;
    }
    // The generator can repeat a watched Label by its issued absolute spelling.
    locked_query::string_array(output(result, "slug_crates/paths_to_track.json")?, |path| {
        verify(Path::new(path))
    })?;
    Ok(labels.len())
}

fn verify_events<'a>(
    warnings: &[u8],
    mut events: impl Iterator<Item = &'a EvaluationEvent>,
) -> Result<usize, &'static str> {
    let mut count = 0;
    locked_query::string_array(warnings, |warning| match events.next() {
        Some(EvaluationEvent::StarlarkPrint { text, .. })
            if text.strip_prefix("WARN: ") == Some(warning) =>
        {
            count += 1;
            Ok(())
        }
        _ => Err("missing_owner_warning"),
    })?;
    events
        .next()
        .is_none()
        .then_some(count)
        .ok_or("unexpected_owner_event")
}

#[test]
fn locked_owner_requires_exact_ordered_warning_batch() {
    let print = |text: &str| EvaluationEvent::StarlarkPrint {
        location: slug_events_v2::StarlarkSourceLocation::new("extensions.bzl".into(), 708, 9),
        text: text.into(),
    };
    let events = [print("WARN: a"), print("WARN: b")];
    assert_eq!(verify_events(br#"["a","b"]"#, events.iter()), Ok(2));
    assert_eq!(verify_events(b"[]", std::iter::empty()), Ok(0));
    for warnings in [
        r#"["a"]"#,
        r#"["a","b","c"]"#,
        r#"["b","a"]"#,
        r#"["a","a"]"#,
    ] {
        assert!(verify_events(warnings.as_bytes(), events.iter()).is_err());
    }
}
