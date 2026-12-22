//! Resume the original root. Each installed policy fixes its stopping point
//! before discovery. No result from these checks is published.
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

use super::*;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredGoal;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredReceipt;

#[path = "hub.rs"]
mod hub;
#[path = "hub_load.rs"]
mod hub_load;
#[path = "next_repository.rs"]
mod next_repository;
#[path = "registry_profile.rs"]
mod registry_profile;
#[path = "registry_read.rs"]
mod registry_read;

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
    let mut registry: Option<registry_read::Issued> = None;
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
                    let mut grant = None;
                    if let Some(issued) = hub.as_ref().filter(|h| h.materialized)
                        && registry.is_none()
                        && let SourcePreparationOutcome::Need(need) = &outcome
                        && need.only_path_observations().is_none()
                    {
                        issued.check_stop(need)?;
                        hub_load::verify(&mut tx, guard.command(), &issued.reservation).await?;
                        if matches!(goal, ConfiguredGoal::ConsumeRegistry) {
                            grant =
                                Some(next_repository::admit(&mut tx, guard.command(), need).await?);
                        }
                    }
                    guard.seal_retry()?;
                    Ok((outcome, grant))
                },
            ));
        guard.command().wait_command_idle()?;
        check(guard.command())?;
        let (outcome, grant) = step?;
        let need = match outcome {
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
            if let Some(issued) = &mut registry {
                issued.observe(guard.command(), &need)?;
            }
            if guard.progress(&need)? != NativeDemandProgress::Paths {
                return Err(refused("unexpected_configured_progress"));
            }
            path_retries += 1;
            continue;
        }
        let command = guard.command.as_mut().expect("live configured command");
        if let Some(active) = &mut hub {
            if active.materialized {
                refresh(command, scope)?;
                check(command)?;
                if let Some(issued) = &registry {
                    // Only the original configured root ran after issuance.
                    // Freeze its evidence before reporting the next frontier.
                    issued.verify(command)?;
                    next_repository::stop(&need)?;
                    return Ok(active.receipt(path_retries, 1));
                }
                if let Some(request) = grant {
                    if command.progress_admitted_needs(&need, false)?
                        != NativeDemandProgress::Repositories
                    {
                        return Err(refused("unexpected_registry_progress"));
                    }
                    check(command)?;
                    registry = Some(registry_read::Issued::new(command, &request)?);
                    continue;
                }
                if !matches!(goal, ConfiguredGoal::ConsumeHub) {
                    return Err(refused("missing_registry_grant"));
                }
                return Ok(active.receipt(path_retries, 0));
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
                    registry_reads: 0,
                });
            }
            ConfiguredGoal::ConsumeHub | ConfiguredGoal::ConsumeRegistry => {
                hub = Some(hub::Hub::reserve(command, &need)?)
            }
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
