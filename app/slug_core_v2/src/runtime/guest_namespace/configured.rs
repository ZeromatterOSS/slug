//! Resume the original root. Each installed policy fixes its stopping point
//! before discovery. No result from these checks is published.
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

use self::file_writer::Writer;
use self::registry_profile::Profile;
use self::rule_source::Rule;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredGoal;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredReceipt;

#[path = "apple_load.rs"]
mod apple_load;
#[path = "cc_load.rs"]
mod cc_load;
#[path = "file_writer.rs"]
mod file_writer;
#[path = "host_load.rs"]
mod host_load;
#[path = "host_reservation.rs"]
mod host_reservation;
#[path = "hub_load.rs"]
mod hub_load;
#[path = "java_proxy_load.rs"]
mod java_proxy_load;
#[path = "jdk_load.rs"]
mod jdk_load;
#[path = "jdk_lookup.rs"]
mod jdk_lookup;
#[path = "next_repository.rs"]
mod next_repository;
#[path = "registry_profile.rs"]
mod registry_profile;
#[path = "registry_read.rs"]
mod registry_read;
#[path = "rule_environment.rs"]
mod rule_environment;
#[path = "rule_source.rs"]
mod rule_source;
#[path = "shell_load.rs"]
mod shell_load;
#[path = "shell_lookup.rs"]
mod shell_lookup;
#[path = "toolchain_load.rs"]
mod toolchain_load;
#[path = "winsdk_load.rs"]
mod winsdk_load;

// Exactly one repository can own progress. Drop its writer or read witness
// when moving to the next stage. The command retains the issued generations.
enum Stage {
    AwaitHub,
    Hub(Writer),
    Registry(Profile, registry_read::Issued),
    Host(Writer),
    Toolchains(Writer),
    WinSdk(Writer),
    FromArchive(Writer, Rule, Option<rule_source::Issued>),
    Shell(Writer, PathObservationDemand),
    JavaProxy(Writer, PathObservationDemand),
    LocalJdk(Writer, PathObservationDemand),
}

// The transaction authenticates exactly the next step. Only the drained
// command below can act on it, after rechecking the scope and inputs.
enum Grant {
    None,
    Registry(Profile, Arc<RepositoryMaterializationRequest>),
    Host,
    Toolchains,
    WinSdk,
    Cc,
    Snapshot(rule_source::Approved),
    Shell,
    ShellWrite,
    Apple,
    JavaProxy,
    LocalJdk,
    JdkWrite,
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
        // Check the original root's reads before any successor observation
        // can contribute evidence, including a second archive's route.
        if let Self::Registry(_, issued) = self {
            issued.verify(command)?;
        }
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
                if goal >= ConfiguredGoal::ConsumeRegistry {
                    return Grant::archive(tx, command, need, Profile::Platforms).await;
                }
            }
            Self::Registry(Profile::Platforms, _) => {
                next_repository::report_frontier(need, "REGISTRY")?;
                if goal >= ConfiguredGoal::ConsumeHost {
                    host_reservation::verify(tx, command, need).await?;
                    return Ok(Grant::Host);
                }
            }
            Self::Host(host) if host.materialized => {
                host.check_stop(need)?;
                host_load::verify(tx, command, &host.reservation).await?;
                next_repository::report_frontier(need, "HOST")?;
                if goal >= ConfiguredGoal::ConsumeToolchains {
                    host_reservation::verify_toolchains(tx, command, need).await?;
                    return Ok(Grant::Toolchains);
                }
            }
            Self::Toolchains(hub) if hub.materialized => {
                hub.check_stop(need)?;
                toolchain_load::verify(tx, command, &hub.reservation).await?;
                next_repository::report_frontier(need, "TOOLCHAINS")?;
                if goal >= ConfiguredGoal::ConsumeBaseRegistry {
                    return Grant::archive(tx, command, need, Profile::RulesShell).await;
                }
            }
            Self::Registry(Profile::RulesShell, _) => {
                // Both scopes must reach precisely the same reservation.
                let demand = need
                    .workspace_reservations()
                    .values()
                    .next()
                    .ok_or_else(|| refused("missing_winsdk_reservation"))?;
                if *need != SourcePreparationNeeds::repository_workspace_reservation(demand.clone())
                    || demand.key().workspace()
                        != command.runtime.repository_materializer.workspace()
                    || demand.key().repository().as_str() != locked_query::WINSDK_REPO
                {
                    return Err(refused("unexpected_base_registry_successor"));
                }
                next_repository::report_frontier(need, "BASE_REGISTRY")?;
                if goal >= ConfiguredGoal::ConsumeWinSdk {
                    host_reservation::verify_winsdk(tx, command, need).await?;
                    return Ok(Grant::WinSdk);
                }
            }
            Self::WinSdk(writer) if writer.materialized => {
                writer.check_stop(need)?;
                winsdk_load::verify(tx, command, &writer.reservation).await?;
                next_repository::report_frontier(need, "WINSDK")?;
                if goal >= ConfiguredGoal::ConsumeCcToolchains {
                    rule_environment::require_cc_enabled(
                        &command.inputs.request.repository_environment,
                    )?;
                    host_reservation::verify_cc(tx, command, need).await?;
                    return Ok(Grant::Cc);
                }
            }
            Self::FromArchive(writer, Rule::Cc, _) if writer.materialized => {
                writer.check_stop(need)?;
                cc_load::verify(tx, command, &writer.reservation).await?;
                next_repository::report_frontier(need, "CC_TOOLCHAINS")?;
                if goal >= ConfiguredGoal::ConsumeShell {
                    rule_environment::require_shell_search(
                        &command.inputs.request.repository_environment,
                    )?;
                    host_reservation::verify_shell(tx, command, need).await?;
                    return Ok(Grant::Shell);
                }
            }
            Self::FromArchive(_, rule, None) if !need.source_snapshots().is_empty() => {
                return rule_source::admit(rule, tx, command, need)
                    .await
                    .map(Grant::Snapshot);
            }
            Self::Shell(writer, module) if writer.materialized => {
                writer.check_stop(need)?;
                shell_load::verify(tx, command, &writer.reservation, module).await?;
                next_repository::report_frontier(need, "SHELL")?;
                if goal >= ConfiguredGoal::ConsumeApple {
                    return Grant::archive(tx, command, need, Profile::Apple).await;
                }
            }
            Self::Shell(_, _) if !need.workspace_operations().is_empty() => {
                shell_lookup::verify(tx, command).await?;
                return Ok(Grant::ShellWrite);
            }
            Self::Registry(Profile::Apple, _) => {
                rule_environment::require_apple_defaults(
                    &command.inputs.request.repository_environment,
                )?;
                host_reservation::verify_apple(tx, command, need).await?;
                return Ok(Grant::Apple);
            }
            Self::FromArchive(writer, Rule::Apple(module), _) if writer.materialized => {
                writer.check_stop(need)?;
                apple_load::verify(tx, command, &writer.reservation, module).await?;
                next_repository::report_frontier(need, "APPLE")?;
                if goal >= ConfiguredGoal::ConsumeProtoJava {
                    return Grant::archive(tx, command, need, Profile::Protobuf).await;
                }
            }
            Self::Registry(Profile::Protobuf, _) => {
                next_repository::report_frontier(need, "PROTOBUF")?;
                return Grant::archive(tx, command, need, Profile::RulesJava).await;
            }
            Self::Registry(Profile::RulesJava, _) => {
                next_repository::report_frontier(need, "PROTO_JAVA")?;
                if goal >= ConfiguredGoal::ConsumeJavaProxy {
                    host_reservation::verify_java_proxy(tx, command, need).await?;
                    return Ok(Grant::JavaProxy);
                }
            }
            Self::JavaProxy(writer, proxy) if writer.materialized => {
                writer.check_stop(need)?;
                java_proxy_load::verify(tx, command, &writer.reservation, proxy).await?;
                next_repository::report_frontier(need, "JAVA_PROXY")?;
                if goal >= ConfiguredGoal::ConsumeLocalJdk {
                    rule_environment::require_jdk_search(
                        &command.inputs.request.repository_environment,
                    )?;
                    host_reservation::verify_local_jdk(tx, command, need).await?;
                    return Ok(Grant::LocalJdk);
                }
            }
            Self::LocalJdk(writer, module) if writer.materialized => {
                writer.check_stop(need)?;
                jdk_load::verify(tx, command, &writer.reservation, module).await?;
                next_repository::report_frontier(need, "LOCAL_JDK")?;
            }
            Self::LocalJdk(_, _) if !need.workspace_operations().is_empty() => {
                jdk_lookup::verify(tx, command).await?;
                return Ok(Grant::JdkWrite);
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
        winsdk: None,
        winsdk_env_names: 0,
        cc_toolchains: None,
        cc_env_names: 0,
        shell: None,
        shell_env_names: 0,
        apple: None,
        apple_env_names: 0,
        java_proxy: None,
        local_jdk: None,
        jdk_env_names: 0,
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
        match &mut stage {
            Stage::WinSdk(writer) if !writer.materialized => {
                if rule_environment::retry(
                    command,
                    &need,
                    rule_environment::WINSDK,
                    writer.receipt().files != 0,
                    &mut receipt.winsdk_env_names,
                )? {
                    continue;
                }
            }
            Stage::FromArchive(writer, rule, source) if !writer.materialized => {
                let (names, observed) = match rule {
                    Rule::Cc => (rule_environment::CC, &mut receipt.cc_env_names),
                    Rule::Apple(_) => (rule_environment::APPLE, &mut receipt.apple_env_names),
                };
                if rule_environment::retry(command, &need, names, source.is_some(), observed)? {
                    continue;
                }
                if let Grant::Snapshot(approved) = grant {
                    if source.is_some() || writer.receipt().files != 0 {
                        return Err(refused("late_rule_snapshot"));
                    }
                    *source = Some(approved.issue(command, &need)?);
                    check(command)?;
                    continue;
                }
                source
                    .as_ref()
                    .ok_or_else(|| refused("missing_rule_snapshot_grant"))?
                    .verify(rule, command, &need)?;
            }
            Stage::Shell(writer, _) if !writer.materialized => {
                if rule_environment::retry(
                    command,
                    &need,
                    rule_environment::SHELL,
                    writer.receipt().files != 0,
                    &mut receipt.shell_env_names,
                )? {
                    continue;
                }
                if !need.workspace_operations().is_empty() && !matches!(grant, Grant::ShellWrite) {
                    return Err(refused("missing_shell_lookup"));
                }
            }
            Stage::LocalJdk(writer, _) if !writer.materialized => {
                if rule_environment::retry(
                    command,
                    &need,
                    rule_environment::JDK,
                    writer.receipt().records != 0,
                    &mut receipt.jdk_env_names,
                )? {
                    continue;
                }
                if !need.workspace_operations().is_empty() && !matches!(grant, Grant::JdkWrite) {
                    return Err(refused("missing_javac_lookup"));
                }
            }
            _ => {}
        }
        if let Stage::Hub(writer)
        | Stage::Host(writer)
        | Stage::Toolchains(writer)
        | Stage::WinSdk(writer)
        | Stage::FromArchive(writer, _, _)
        | Stage::Shell(writer, _)
        | Stage::JavaProxy(writer, _)
        | Stage::LocalJdk(writer, _) = &mut stage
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
        if matches!(stage, Stage::Registry(..)) {
            receipt.registry_reads += 1;
        }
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
                if goal == ConfiguredGoal::ConsumeBaseRegistry {
                    return Ok(receipt);
                }
                if !matches!(grant, Grant::WinSdk) {
                    return Err(refused("missing_winsdk_grant"));
                }
                Stage::WinSdk(Writer::reserve(command, &need)?)
            }
            Stage::WinSdk(writer) => {
                receipt.winsdk = Some(writer.receipt());
                if goal == ConfiguredGoal::ConsumeWinSdk {
                    return Ok(receipt);
                }
                if !matches!(grant, Grant::Cc) {
                    return Err(refused("missing_cc_grant"));
                }
                Stage::FromArchive(Writer::reserve(command, &need)?, Rule::Cc, None)
            }
            Stage::FromArchive(writer, Rule::Cc, _) => {
                receipt.cc_toolchains = Some(writer.receipt());
                if goal == ConfiguredGoal::ConsumeCcToolchains {
                    return Ok(receipt);
                }
                if !matches!(grant, Grant::Shell) {
                    return Err(refused("missing_shell_grant"));
                }
                let module = shell_load::pending_module(command)?;
                Stage::Shell(Writer::reserve(command, &need)?, module)
            }
            Stage::Shell(writer, _) => {
                receipt.shell = Some(writer.receipt());
                if goal == ConfiguredGoal::ConsumeShell {
                    return Ok(receipt);
                }
                grant.issue(Profile::Apple, command, &need, &check)?
            }
            Stage::Registry(Profile::Apple, _) => {
                if !matches!(grant, Grant::Apple) {
                    return Err(refused("missing_apple_grant"));
                }
                let module = apple_load::pending_module(command)?;
                Stage::FromArchive(Writer::reserve(command, &need)?, Rule::Apple(module), None)
            }
            Stage::FromArchive(writer, Rule::Apple(_), _) => {
                receipt.apple = Some(writer.receipt());
                if goal == ConfiguredGoal::ConsumeApple {
                    return Ok(receipt);
                }
                grant.issue(Profile::Protobuf, command, &need, &check)?
            }
            Stage::Registry(Profile::Protobuf, _) => {
                grant.issue(Profile::RulesJava, command, &need, &check)?
            }
            Stage::Registry(Profile::RulesJava, _) => {
                if goal == ConfiguredGoal::ConsumeProtoJava {
                    return Ok(receipt);
                }
                if !matches!(grant, Grant::JavaProxy) {
                    return Err(refused("missing_java_proxy_grant"));
                }
                let writer = Writer::reserve(command, &need)?;
                let file = java_proxy_load::pending(command, &writer.reservation)?;
                Stage::JavaProxy(writer, file)
            }
            Stage::JavaProxy(writer, _) => {
                receipt.java_proxy = Some(writer.receipt());
                if goal == ConfiguredGoal::ConsumeJavaProxy {
                    return Ok(receipt);
                }
                if !matches!(grant, Grant::LocalJdk) {
                    return Err(refused("missing_local_jdk_grant"));
                }
                let writer = Writer::reserve(command, &need)?;
                let module = jdk_load::pending(command, &writer.reservation)?;
                Stage::LocalJdk(writer, module)
            }
            Stage::LocalJdk(writer, _) => {
                receipt.local_jdk = Some(writer.receipt());
                return Ok(receipt);
            }
            // rules_cc is already present when its toolchain rule asks
            // for a snapshot. This sequence never issues that archive.
            Stage::Registry(Profile::RulesCc, _) => return Err(refused("unexpected_cc_archive")),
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
