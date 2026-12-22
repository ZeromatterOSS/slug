//! Resume the actual configured query without granting repository writer work.
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

use super::*;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredReceipt;

pub(super) fn resume(
    guard: &mut NativeDemandAbortGuard<'_>,
    root: &CqueryCommandRoot,
    generate: &SelectedScratchProcessResult,
    certificate: &HostSelectedExtensionOwnerCertificate,
    scope: &Arc<source_service::SourceServiceScope>,
    check: impl Fn(&NativeDemandCommand<'_>) -> Result<(), NativeDemandSessionError>,
) -> Result<ConfiguredReceipt, NativeDemandSessionError> {
    let runtime = guard.command().runtime;
    let mut path_retries = 0;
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
        let ordinal =
            locked_query::verify_frontier(&need, generate, certificate).map_err(|reason| {
                NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                    ordinal: 2,
                    stage: "locked_configured",
                    reason,
                }
            })?;
        // No new process or reservation can start here. Protect the evidence
        // against a Host edit between owner selection and the drained request.
        let command = guard.command.as_mut().expect("live configured command");
        let prior = command.path_observations.dupe();
        selected_scratch_source::refresh_after_progress(command, scope.work_deadline(), None)?;
        if !prior.shares_observations(&command.path_observations) {
            return Err(refused("changed_configured_paths"));
        }
        check(command)?;
        return Ok(ConfiguredReceipt {
            path_retries,
            ordinal,
        });
    }
}
