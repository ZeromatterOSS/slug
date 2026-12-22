//! Resume the configured query. Only the separate hub permit can advance
//! the authenticated workspace. Both checks discard the command.
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

use super::*;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredGoal;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredReceipt;

#[path = "hub.rs"]
mod hub;
#[path = "hub_load.rs"]
mod hub_load;

pub(super) fn resume(
    guard: &mut NativeDemandAbortGuard<'_>,
    root: &CqueryCommandRoot,
    goal: ConfiguredGoal,
    generate: &SelectedScratchProcessResult,
    certificate: &HostSelectedExtensionOwnerCertificate,
    scope: &Arc<source_service::SourceServiceScope>,
    check: impl Fn(&NativeDemandCommand<'_>) -> Result<(), NativeDemandSessionError>,
) -> Result<ConfiguredReceipt, NativeDemandSessionError> {
    let runtime = guard.command().runtime;
    let mut path_retries = 0;
    let mut hub: Option<hub::Hub> = None;
    loop {
        check(guard.command())?;
        guard.begin_attempt()?;
        let step = runtime
            .runtime
            .block_on(repository_workspace_driver::command_source_work(
                Some(scope),
                async {
                    let mut tx = start_attempt(runtime, guard).await?;
                    let outcome = root.compute(&mut tx).await?;
                    if let Some(issued) = hub.as_ref().filter(|h| h.materialized)
                        && let SourcePreparationOutcome::Need(need) = &outcome
                        && need.only_path_observations().is_none()
                    {
                        issued.check_stop(need)?;
                        hub_load::verify(&mut tx, guard.command(), &issued.reservation).await?;
                    }
                    guard.seal_retry()?;
                    Ok(outcome)
                },
            ));
        guard.command().wait_command_idle()?;
        check(guard.command())?;
        let need = match step? {
            SourcePreparationOutcome::Need(need) => need,
            SourcePreparationOutcome::Complete(terminal) => {
                return Err(
                    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                        ordinal: 2,
                        stage: "locked_configured",
                        reason: root
                            .qualification_terminal_diagnostic(&terminal)
                            .unwrap_or_else(|| "unexpected_terminal".into()),
                    },
                );
            }
        };
        if need.only_path_observations().is_some() {
            if guard.progress(&need)? != NativeDemandProgress::Paths {
                return Err(refused("unexpected_configured_progress"));
            }
            path_retries += 1;
            continue;
        }
        let command = guard.command.as_mut().expect("live configured command");
        if let Some(active) = &mut hub {
            if active.materialized {
                // The additional load observation was complete in this
                // transaction. Do not grant the new frontier any progress.
                refresh(command, scope)?;
                check(command)?;
                return Ok(active.receipt(path_retries));
            }
            if !need.repository_materializations().is_empty() {
                refresh(command, scope)?;
                check(command)?;
            }
            active.advance(command, &need)?;
            continue;
        }
        let ordinal =
            locked_query::verify_frontier(&need, generate, certificate).map_err(|reason| {
                NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                    ordinal: 2,
                    stage: "locked_configured",
                    reason,
                }
            })?;
        refresh(command, scope)?;
        check(command)?;
        match goal {
            ConfiguredGoal::ObserveReservation => {
                return Ok(ConfiguredReceipt {
                    path_retries,
                    ordinal,
                    hub: None,
                });
            }
            ConfiguredGoal::ConsumeHub => hub = Some(hub::Hub::reserve(command, &need)?),
        }
    }
}

fn refresh(
    command: &mut NativeDemandCommand<'_>,
    scope: &source_service::SourceServiceScope,
) -> Result<(), NativeDemandSessionError> {
    let prior = command.path_observations.dupe();
    selected_scratch_source::refresh_after_progress(command, scope.work_deadline(), None)?;
    if !prior.shares_observations(&command.path_observations) {
        return Err(refused("changed_configured_paths"));
    }
    Ok(())
}
