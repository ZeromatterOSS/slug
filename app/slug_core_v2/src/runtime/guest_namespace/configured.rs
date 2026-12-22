//! Resume the original root. Each installed policy fixes its stopping point
//! before discovery. No result from these checks is published.
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

use self::file_writer::Writer;
use self::registry_profile::Profile;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredGoal;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredReceipt;

#[path = "file_writer.rs"]
mod file_writer;
#[path = "host_load.rs"]
mod host_load;
#[path = "host_reservation.rs"]
mod host_reservation;
#[path = "hub_load.rs"]
mod hub_load;
#[path = "next_repository.rs"]
mod next_repository;
#[path = "registry_profile.rs"]
mod registry_profile;
#[path = "registry_read.rs"]
mod registry_read;
#[path = "toolchain_load.rs"]
mod toolchain_load;

// Exactly one repository can own progress. Drop its writer or read witness
// when moving to the next stage. The command retains the issued generations.
enum Stage {
    AwaitHub,
    Hub(Writer),
    Registry(Profile, registry_read::Issued),
    Host(Writer),
    Toolchains(Writer),
}

// The transaction authenticates exactly the next step. Only the drained
// command below can act on it, after rechecking the scope and inputs.
enum Grant {
    None,
    Registry(Profile, Arc<RepositoryMaterializationRequest>),
    Host,
    Toolchains,
}

impl Grant {
    async fn archive(
        tx: &mut dice::DiceTransaction,
        command: &NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        profile: Profile,
    ) -> Result<Self, NativeDemandSessionError> {
        let request = next_repository::admit(tx, command, need, profile).await?;
        Ok(Self::Registry(profile, request))
    }

    fn issue(
        self,
        expected: Profile,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        check: &impl Fn(&NativeDemandCommand<'_>) -> Result<(), NativeDemandSessionError>,
    ) -> Result<Stage, NativeDemandSessionError> {
        let Self::Registry(profile, request) = self else {
            return Err(refused("missing_registry_grant"));
        };
        if profile != expected
            || need.repository_materializations().get(&request.id) != Some(&request)
        {
            return Err(refused("changed_registry_grant"));
        }
        if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Repositories {
            return Err(refused("unexpected_registry_progress"));
        }
        check(command)?;
        Ok(Stage::Registry(
            profile,
            registry_read::Issued::new(command, &request)?,
        ))
    }
}

impl Stage {
    // Only the configured root produces progress requests. Witness keys
    // must be complete with inputs already supplied to that root.
    async fn observe(
        &self,
        tx: &mut dice::DiceTransaction,
        command: &NativeDemandCommand<'_>,
        goal: ConfiguredGoal,
        need: &SourcePreparationNeeds,
    ) -> Result<Grant, NativeDemandSessionError> {
        match self {
            Self::Hub(hub) if hub.materialized => {
                hub.check_stop(need)?;
                hub_load::verify(tx, command, &hub.reservation).await?;
                eprintln!(
                    "SLUG_LOCKED_HUB_STOP reservations={} operations={} materializations={} paths={}",
                    need.workspace_reservations().len(),
                    need.workspace_operations().len(),
                    need.repository_materializations().len(),
                    need.path_observations().map_or(0, |p| p.demands().len()),
                );
                if matches!(
                    goal,
                    ConfiguredGoal::ConsumeRegistry
                        | ConfiguredGoal::ConsumeHost
                        | ConfiguredGoal::ConsumeToolchains
                        | ConfiguredGoal::ConsumeBaseRegistry
                ) {
                    return Grant::archive(tx, command, need, Profile::Platforms).await;
                }
            }
            Self::Registry(Profile::Platforms, issued) => {
                // Freeze the original root's read evidence before checking
                // the pending reservation with any auxiliary observation.
                issued.verify(command)?;
                next_repository::report_frontier(need, "REGISTRY")?;
                if matches!(
                    goal,
                    ConfiguredGoal::ConsumeHost
                        | ConfiguredGoal::ConsumeToolchains
                        | ConfiguredGoal::ConsumeBaseRegistry
                ) {
                    host_reservation::verify(tx, command, need).await?;
                    return Ok(Grant::Host);
                }
            }
            Self::Host(host) if host.materialized => {
                host.check_stop(need)?;
                host_load::verify(tx, command, &host.reservation).await?;
                next_repository::report_frontier(need, "HOST")?;
                if matches!(
                    goal,
                    ConfiguredGoal::ConsumeToolchains | ConfiguredGoal::ConsumeBaseRegistry
                ) {
                    host_reservation::verify_toolchains(tx, command, need).await?;
                    return Ok(Grant::Toolchains);
                }
            }
            Self::Toolchains(hub) if hub.materialized => {
                hub.check_stop(need)?;
                toolchain_load::verify(tx, command, &hub.reservation).await?;
                next_repository::report_frontier(need, "TOOLCHAINS")?;
                if goal == ConfiguredGoal::ConsumeBaseRegistry {
                    return Grant::archive(tx, command, need, Profile::RulesShell).await;
                }
            }
            Self::Registry(Profile::RulesShell, issued) => {
                issued.verify(command)?;
                // Stop at the next reservation. Observing it grants no writer.
                let demand = need
                    .workspace_reservations()
                    .values()
                    .next()
                    .ok_or_else(|| refused("missing_winsdk_reservation"))?;
                if *need != SourcePreparationNeeds::repository_workspace_reservation(demand.clone())
                    || demand.key().workspace()
                        != command.runtime.repository_materializer.workspace()
                    || demand.key().repository().as_str()
                        != "bazel_tools+winsdk_configure+local_config_winsdk"
                {
                    return Err(refused("unexpected_base_registry_successor"));
                }
                next_repository::report_frontier(need, "BASE_REGISTRY")?;
            }
            _ => {}
        }
        Ok(Grant::None)
    }
}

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
    let mut stage = Stage::AwaitHub;
    let mut receipt = ConfiguredReceipt {
        path_retries: 0,
        ordinal: 0,
        hub: None,
        registry_reads: 0,
        host: None,
        toolchains: None,
    };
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
                    let grant = match &outcome {
                        SourcePreparationOutcome::Need(need)
                            if need.only_path_observations().is_none() =>
                        {
                            stage.observe(&mut tx, guard.command(), goal, need).await?
                        }
                        _ => Grant::None,
                    };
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
            if let Stage::Registry(_, issued) = &mut stage {
                issued.observe(guard.command(), &need)?;
            }
            if guard.progress(&need)? != NativeDemandProgress::Paths {
                return Err(refused("unexpected_configured_progress"));
            }
            receipt.path_retries += 1;
            continue;
        }
        let command = guard.command.as_mut().expect("live configured command");
        if let Stage::Hub(writer) | Stage::Host(writer) | Stage::Toolchains(writer) = &mut stage
            && !writer.materialized
        {
            if !need.repository_materializations().is_empty() {
                refresh(command, scope)?;
                check(command)?;
            }
            writer.advance(command, &need)?;
            continue;
        }
        refresh(command, scope)?;
        check(command)?;
        stage = match stage {
            Stage::AwaitHub => {
                receipt.ordinal = locked_query::verify_frontier(&need, generate, certificate)
                    .map_err(|reason| {
                        NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                            ordinal: 2,
                            stage: "locked_configured",
                            reason,
                        }
                    })?;
                if matches!(goal, ConfiguredGoal::ObserveReservation) {
                    return Ok(receipt);
                }
                Stage::Hub(Writer::reserve(command, &need)?)
            }
            Stage::Hub(hub) => {
                receipt.hub = Some(hub.receipt());
                if matches!(goal, ConfiguredGoal::ConsumeHub) {
                    return Ok(receipt);
                }
                grant.issue(Profile::Platforms, command, &need, &check)?
            }
            Stage::Registry(Profile::Platforms, _) => {
                receipt.registry_reads = 1;
                if goal == ConfiguredGoal::ConsumeRegistry {
                    return Ok(receipt);
                }
                if !matches!(grant, Grant::Host) {
                    return Err(refused("missing_host_grant"));
                }
                Stage::Host(Writer::reserve(command, &need)?)
            }
            Stage::Host(host) => {
                receipt.host = Some(host.receipt());
                if goal == ConfiguredGoal::ConsumeHost {
                    return Ok(receipt);
                }
                if !matches!(grant, Grant::Toolchains) {
                    return Err(refused("missing_toolchain_grant"));
                }
                Stage::Toolchains(Writer::reserve(command, &need)?)
            }
            Stage::Toolchains(hub) => {
                receipt.toolchains = Some(hub.receipt());
                if goal == ConfiguredGoal::ConsumeToolchains {
                    return Ok(receipt);
                }
                grant.issue(Profile::RulesShell, command, &need, &check)?
            }
            Stage::Registry(Profile::RulesShell, _) => {
                receipt.registry_reads += 1;
                return Ok(receipt);
            }
        };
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
