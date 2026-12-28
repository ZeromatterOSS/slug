//! Resume the original root. Each installed policy fixes its stopping point
//! before discovery. No result from these checks is published.
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

use self::file_writer::Writer;
use self::host_reservation::python::Registration;
use self::registry_profile::Profile;
use self::rule_source::Rule;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredGoal;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredReceipt;
use crate::runtime::dice::source_preparation::locked_query::REMOTE_JDKS;

#[path = "apple_load.rs"]
mod apple_load;
#[path = "cc_load.rs"]
mod cc_load;
#[path = "compiler_environment.rs"]
mod compiler_environment;
#[path = "compiler_frontier.rs"]
mod compiler_frontier;
#[path = "compiler_inputs.rs"]
mod compiler_inputs;
#[path = "compiler_lookup.rs"]
mod compiler_lookup;
#[path = "compiler_scripts.rs"]
mod compiler_scripts;
#[path = "compiler_search.rs"]
mod compiler_search;
#[path = "compiler_template.rs"]
mod compiler_template;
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
#[path = "kotlin_load.rs"]
mod kotlin_load;
#[path = "next_repository.rs"]
mod next_repository;
#[path = "platform_load.rs"]
mod platform_load;
#[path = "python_config.rs"]
mod python_config;
#[path = "python_hub_load.rs"]
mod python_hub_load;
#[path = "python_hub_spec.rs"]
mod python_hub_spec;
#[path = "registry_profile.rs"]
mod registry_profile;
#[path = "registry_read.rs"]
mod registry_read;
#[path = "remote_jdk_load.rs"]
mod remote_jdk_load;
#[path = "rule_environment.rs"]
mod rule_environment;
#[path = "rule_source.rs"]
mod rule_source;
#[path = "rust_archive.rs"]
mod rust_archive;
#[path = "rust_files.rs"]
mod rust_files;
#[path = "rust_glob.rs"]
mod rust_glob;
#[path = "rust_package.rs"]
mod rust_package;
#[path = "shell_load.rs"]
mod shell_load;
#[path = "shell_lookup.rs"]
mod shell_lookup;
#[path = "swift_load.rs"]
mod swift_load;
#[path = "toolchain_frontier.rs"]
mod toolchain_frontier;
#[path = "toolchain_load.rs"]
mod toolchain_load;
#[path = "toolchain_pair.rs"]
mod toolchain_pair;
#[path = "uv_load.rs"]
mod uv_load;
#[path = "winsdk_load.rs"]
mod winsdk_load;

// Each step grants one kind of progress. Retain the license read witness
// alongside the Python writer while both requests are in flight.
enum Stage {
    AwaitHub,
    Hub(Writer),
    Registry(Profile, registry_read::Issued),
    MetadataProviders(registry_read::Issued, platform_load::Providers),
    PythonConfig(Box<python_config::Run>),
    PythonPaths(Box<python_config::Run>),
    ToolchainPair(Box<python_config::Run>, toolchain_frontier::Run),
    Host(Writer),
    Toolchains(Writer),
    WinSdk(Writer),
    FromArchive(Writer, Rule, Option<rule_source::Issued>),
    Shell(Writer, PathObservationDemand),
    JavaProxy(Writer, PathObservationDemand),
    LocalJdk(Writer, PathObservationDemand),
    RemoteJdk(Writer, PathObservationDemand, usize),
    PythonHub(Writer, PathObservationDemand),
    Uv(Writer, PathObservationDemand),
    SwiftLocal(Writer, PathObservationDemand),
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
    RemoteJdk(usize),
    PythonHub(usize),
    Uv,
    KotlinCapabilities,
    SwiftLocal,
    SwiftWrite,
    MetadataProviders(platform_load::Providers),
    PythonReservation(Arc<RepositoryMaterializationRequest>),
    PythonArchive,
    PythonComplete,
    CompilerTool(PathObservationDemand),
    CompilerTemplate,
    CompilerSource { index: usize, bytes: bool },
    CompilerWrite(usize),
    CompilerLinker,
}

impl Grant {
    // Registration order differs from the extension's call order. Admit
    // only the next configuration, never its paired JDK archive.
    async fn jdk_config(
        tx: &mut dice::DiceTransaction,
        command: &NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        index: usize,
    ) -> Result<Self, NativeDemandSessionError> {
        host_reservation::verify_remote_jdk(tx, command, need, REMOTE_JDKS[index]).await?;
        Ok(Self::RemoteJdk(index))
    }

    fn reserve_jdk_config(
        self,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        expected: usize,
    ) -> Result<Stage, NativeDemandSessionError> {
        if !matches!(self, Self::RemoteJdk(index) if index == expected) {
            return Err(refused("missing_remote_jdk_grant"));
        }
        let writer = Writer::reserve(command, need)?;
        let config = REMOTE_JDKS[expected];
        let build = writer.pending_build(command, config.repo, config.ordinal)?;
        Ok(Stage::RemoteJdk(writer, build, expected))
    }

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
            Self::FromArchive(writer, rule, None) if !need.source_snapshots().is_empty() => {
                if !snapshot_ready(rule, writer.receipt()) {
                    return Err(refused("unexpected_snapshot_predecessor"));
                }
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
                if goal >= ConfiguredGoal::ConsumeRemoteJdks {
                    return Grant::jdk_config(tx, command, need, 0).await;
                }
            }
            Self::LocalJdk(_, _) if !need.workspace_operations().is_empty() => {
                compiler_lookup::verify_javac(tx, command).await?;
                return Ok(Grant::JdkWrite);
            }
            Self::RemoteJdk(writer, build, index) if writer.materialized => {
                writer.check_stop(need)?;
                let config = REMOTE_JDKS[*index];
                remote_jdk_load::verify(tx, command, &writer.reservation, build, config).await?;
                let next = *index + 1;
                eprintln!(
                    "SLUG_LOCKED_JDK_CONFIG count={next} ordinal={} repo={}",
                    config.ordinal, config.repo
                );
                if next < REMOTE_JDKS.len() {
                    return Grant::jdk_config(tx, command, need, next).await;
                }
                next_repository::report_frontier(need, "REMOTE_JDKS")?;
                if goal >= ConfiguredGoal::ConsumePython {
                    return Grant::archive(tx, command, need, Profile::RulesPython).await;
                }
            }
            Self::Registry(Profile::RulesPython, _) if need.repository_environment().is_none() => {
                next_repository::report_frontier(need, "PYTHON")?;
                let demand =
                    host_reservation::python::verify(tx, command, need, Registration::Python)
                        .await?;
                if goal >= ConfiguredGoal::ConsumePythonHub {
                    python_hub_spec::verify(demand.repo_spec()).map_err(refused)?;
                    return Ok(Grant::PythonHub(demand.key().ordinal()));
                }
            }
            Self::PythonHub(writer, build) if writer.materialized => {
                writer.check_stop(need)?;
                next_repository::report_frontier(need, "PYTHON_HUB")?;
                python_hub_load::verify(tx, command, &writer.reservation, build).await?;
                if goal >= ConfiguredGoal::ConsumeUv {
                    host_reservation::python::verify(tx, command, need, Registration::Uv).await?;
                    return Ok(Grant::Uv);
                }
            }
            Self::Uv(writer, build) if writer.materialized => {
                writer.check_stop(need)?;
                next_repository::report_frontier(need, "UV")?;
                uv_load::verify(tx, command, &writer.reservation, build).await?;
                if goal >= ConfiguredGoal::ConsumeKotlin {
                    return Grant::archive(tx, command, need, Profile::RulesKotlin).await;
                }
            }
            Self::Registry(Profile::RulesKotlin, _) => {
                next_repository::report_frontier(need, "KOTLIN")?;
                host_reservation::verify_kotlin(tx, command, need).await?;
                if goal >= ConfiguredGoal::ConsumeKotlinCapabilities {
                    return Ok(Grant::KotlinCapabilities);
                }
            }
            Self::FromArchive(writer, Rule::Kotlin(module), Some(_)) if writer.materialized => {
                writer.check_stop(need)?;
                next_repository::report_frontier(need, "KOTLIN_CAPABILITIES")?;
                kotlin_load::verify(tx, command, &writer.reservation, module).await?;
                if goal >= ConfiguredGoal::ConsumeSwift {
                    return Grant::archive(tx, command, need, Profile::RulesSwift).await;
                }
            }
            Self::Registry(Profile::RulesSwift, _) => {
                next_repository::report_frontier(need, "SWIFT")?;
                host_reservation::verify_swift(tx, command, need).await?;
                if goal >= ConfiguredGoal::ConsumeSwiftLocal {
                    rule_environment::require_swift_frontier(command)?;
                    return Ok(Grant::SwiftLocal);
                }
            }
            Self::SwiftLocal(writer, build) if writer.materialized => {
                writer.check_stop(need)?;
                next_repository::report_frontier(need, "SWIFT_LOCAL")?;
                swift_load::verify(tx, command, &writer.reservation, build).await?;
                if goal >= ConfiguredGoal::ConsumePlatformMetadata {
                    platform_load::build(command)?;
                    return Grant::archive(tx, command, need, Profile::PackageMetadata).await;
                }
            }
            Self::Registry(Profile::PackageMetadata, _) => {
                next_repository::report_frontier(need, "PLATFORM_METADATA")?;
                if goal >= ConfiguredGoal::ConsumeMetadataProviders {
                    if !need.path_observations().is_some_and(|paths| {
                        fresh_batch(&command.path_observations, paths.demands())
                    }) {
                        return Err(refused("unexpected_provider_batch"));
                    }
                    return platform_load::prepare(tx, command, need)
                        .await
                        .map(Grant::MetadataProviders);
                }
                platform_load::pending(command, need)?;
            }
            Self::MetadataProviders(issued, providers)
                if goal >= ConfiguredGoal::ConsumePythonConfig =>
            {
                issued.verify(command)?;
                providers.verify(command)?;
                return python_config::prepare(tx, command, need, providers.reservation()).await;
            }
            Self::PythonConfig(run) => return run.observe(tx, command, need).await,
            Self::PythonPaths(run) => {
                run.recheck(tx, command, Some(need)).await?;
                next_repository::report_frontier(need, "PYTHON_PATHS")?;
                host_reservation::verify_toolchain_pair(tx, command, need).await?;
                if goal >= ConfiguredGoal::ConsumeToolchainPair {
                    toolchain_frontier::verify_missing(tx, command).await?;
                }
            }
            Self::ToolchainPair(run, pair) => {
                let grant = pair.observe(tx, command, need).await?;
                toolchain_frontier::verify_missing(tx, command).await?;
                run.recheck(tx, command, Some(need)).await?;
                return Ok(grant);
            }
            Self::SwiftLocal(_, _) if !need.workspace_operations().is_empty() => {
                compiler_lookup::verify_swift(tx, command).await?;
                return Ok(Grant::SwiftWrite);
            }
            _ => {}
        }
        Ok(Grant::None)
    }
}

// compiler.bzl writes WORKSPACE before the first template's file
// barrier. The C++ and Apple rules read their source before any write.
fn snapshot_ready(rule: &Rule, receipt: locked_query::FileReceipt) -> bool {
    let n = usize::from(matches!(rule, Rule::Kotlin(_)));
    (receipt.records, receipt.files, receipt.batches) == (n, n, n)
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
        jdk_configs: 0,
        jdk_config_batches: 0,
        python_env_names: 0,
        python_hub: None,
        uv: None,
        kotlin_capabilities: None,
        swift_env_names: 0,
        swift_local: None,
        python_config: None,
        python_paths: 0,
        toolchain_slots: 0,
        rust_archives: 0,
        rust_files: 0,
        rust_generation: false,
        rust_package_paths: 0,
        compiler_inputs: None,
        compiler_paths: 0,
        compiler_template_paths: 0,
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
                            if need.only_path_observations().is_none()
                                || matches!(
                                    stage,
                                    Stage::MetadataProviders(..)
                                        | Stage::PythonConfig(_)
                                        | Stage::ToolchainPair(..)
                                ) =>
                        {
                            stage.observe(&mut tx, guard.command(), goal, need).await?
                        }
                        SourcePreparationOutcome::Complete(_) => {
                            if let Stage::PythonPaths(run) | Stage::ToolchainPair(run, _) = &stage {
                                if let Stage::ToolchainPair(_, pair) = &stage {
                                    pair.verify(guard.command())?;
                                    toolchain_frontier::verify_missing(&mut tx, guard.command())
                                        .await?;
                                }
                                run.recheck(&mut tx, guard.command(), None).await?;
                            }
                            Grant::None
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
                if matches!(stage, Stage::PythonPaths(_) | Stage::ToolchainPair(..)) {
                    refresh(guard.command(), scope.work_deadline())?;
                    check(guard.command())?;
                }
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
        // Both permits require the very next root result to retain the
        // complete reservation. Never take a path-only detour here.
        if let Stage::MetadataProviders(issued, providers) = &stage {
            next_repository::report_frontier(&need, "METADATA_PROVIDERS")?;
            if !same_reservation(&need, providers.reservation()) {
                return Err(refused("changed_pending_python_config"));
            }
            if goal == ConfiguredGoal::ConsumeMetadataProviders {
                let command = guard.command();
                issued.verify(command)?;
                providers.verify(command)?;
                refresh(command, scope.work_deadline())?;
                check(command)?;
                return Ok(receipt);
            }
        }
        if matches!(grant, Grant::PythonComplete) {
            let Stage::PythonConfig(run) = stage else {
                return Err(refused("unexpected_python_config_completion"));
            };
            refresh(guard.command(), scope.work_deadline())?;
            check(guard.command())?;
            receipt.registry_reads += 1;
            receipt.python_config = Some(run.receipt());
            if goal == ConfiguredGoal::ConsumePythonConfig {
                return Ok(receipt);
            }
            stage = Stage::PythonPaths(run);
        } else if let Stage::PythonConfig(run) = &mut stage {
            if need.only_path_observations().is_some() {
                run.paths(guard.command(), &need)?;
            } else {
                let command = guard.command.as_mut().expect("live configured command");
                refresh(command, scope.work_deadline())?;
                check(command)?;
                run.advance(command, &need, grant)?;
                check(command)?;
                continue;
            }
        }
        // Serve only the exact resolver or template source fact from this
        // attempt. Refresh the full certificate before each effect or stop.
        if let Stage::ToolchainPair(run, pair) = stage {
            if let Grant::CompilerTool(demand) = grant {
                pair.verify_search(guard.command(), goal)?;
                compiler_frontier::progress(guard, &need, &demand, scope, receipt.compiler_paths)?;
                pair.verify_search(guard.command(), goal)?;
                check(guard.command())?;
                receipt.compiler_paths += 1;
                receipt.path_retries += 1;
                stage = Stage::ToolchainPair(run, pair);
                continue;
            }
            if let Grant::CompilerSource { index, bytes } = grant {
                pair.verify_search(guard.command(), goal)?;
                compiler_frontier::source_progress(
                    guard,
                    &need,
                    scope,
                    index,
                    bytes,
                    receipt.compiler_template_paths,
                )?;
                pair.verify_search(guard.command(), goal)?;
                check(guard.command())?;
                receipt.compiler_template_paths += 1;
                receipt.path_retries += 1;
                stage = Stage::ToolchainPair(run, pair);
                continue;
            }
            let command = guard.command.as_mut().expect("live configured command");
            refresh(command, scope.work_deadline())?;
            check(command)?;
            if matches!(grant, Grant::CompilerTemplate) {
                pair.verify_search(command, goal)?;
                eprintln!(
                    "SLUG_LOCKED_COMPILER_TOOLS_STOP tools=12 paths={} records=5 template_read=false",
                    receipt.compiler_paths
                );
                return Ok(receipt);
            }
            if goal == ConfiguredGoal::ConsumeCompilerTemplates
                && let Some((_, records @ 5..)) = pair.compiler_inputs()
            {
                pair.verify_search(command, goal)?;
                match grant {
                    Grant::CompilerWrite(index)
                        if index == records
                            && receipt.compiler_template_paths == 2 * (index - 4) => {}
                    Grant::CompilerLinker
                        if records == 8 && receipt.compiler_template_paths == 6 =>
                    {
                        eprintln!(
                            "SLUG_LOCKED_COMPILER_LINKER_STOP records=8 argv=8 executed=false"
                        );
                        return Ok(receipt);
                    }
                    _ => return Err(refused("wrong_compiler_template_grant")),
                }
            }
            let next = pair.advance(command, &need, goal, scope)?;
            check(command)?;
            let Some(next) = next else { return Ok(receipt) };
            (receipt.rust_archives, receipt.rust_files) = next.counts();
            receipt.rust_generation = next.materialized();
            let paths = next.package_paths();
            receipt.path_retries += paths - receipt.rust_package_paths;
            receipt.rust_package_paths = paths;
            receipt.compiler_inputs = next.compiler_inputs();
            stage = Stage::ToolchainPair(run, next);
            continue;
        }
        if let Stage::PythonPaths(run) = stage {
            if receipt.python_paths != 0 && need.only_path_observations().is_none() {
                refresh(guard.command(), scope.work_deadline())?;
                check(guard.command())?;
                if goal == ConfiguredGoal::ConsumePythonPaths {
                    return Ok(receipt);
                }
                let command = guard.command.as_mut().expect("live configured command");
                let pair = toolchain_frontier::Run::reserve(command, &need, goal)?;
                check(command)?;
                receipt.toolchain_slots = need.workspace_reservations().len();
                stage = Stage::ToolchainPair(run, pair);
                continue;
            }
            stage = Stage::PythonPaths(run);
            python_paths(guard, &need, receipt.python_paths == 0)?;
            receipt.python_paths += 1;
            receipt.path_retries += 1;
            continue;
        }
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
            Stage::Registry(Profile::RulesPython, _) => {
                // The extension requests its declared and dynamic names
                // separately. Drain each transaction before supplying one.
                if rule_environment::retry_python(command, &need, &mut receipt.python_env_names)? {
                    continue;
                }
            }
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
                let env = match rule {
                    Rule::Cc => Some((rule_environment::CC, &mut receipt.cc_env_names)),
                    Rule::Apple(_) => Some((rule_environment::APPLE, &mut receipt.apple_env_names)),
                    Rule::Kotlin(_) => None,
                };
                if let Some((names, observed)) = env
                    && rule_environment::retry(command, &need, names, source.is_some(), observed)?
                {
                    continue;
                }
                if let Grant::Snapshot(approved) = grant {
                    if source.is_some() || !snapshot_ready(rule, writer.receipt()) {
                        return Err(refused("late_rule_snapshot"));
                    }
                    *source = Some(approved.issue(command, &need)?);
                    check(command)?;
                    continue;
                }
                if let Some(issued) = source {
                    issued.verify(rule, command, &need)?;
                } else if !matches!(rule, Rule::Kotlin(_))
                    || writer.receipt().records != 0
                    || need.workspace_operations().len() != 1
                {
                    return Err(refused("missing_rule_snapshot_grant"));
                }
                // Writer::advance checks the sole source-free WORKSPACE
                // offer before Kotlin can acquire its template inputs.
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
            Stage::SwiftLocal(writer, _) if !writer.materialized => {
                if rule_environment::retry(
                    command,
                    &need,
                    rule_environment::SWIFT,
                    writer.receipt().records != 0,
                    &mut receipt.swift_env_names,
                )? {
                    continue;
                }
                if !need.workspace_operations().is_empty() && !matches!(grant, Grant::SwiftWrite) {
                    return Err(refused("missing_swift_lookup"));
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
        | Stage::LocalJdk(writer, _)
        | Stage::RemoteJdk(writer, _, _)
        | Stage::PythonHub(writer, _)
        | Stage::SwiftLocal(writer, _)
        | Stage::Uv(writer, _) = &mut stage
            && !writer.materialized
        {
            if !need.repository_materializations().is_empty() {
                refresh(command, scope.work_deadline())?;
                check(command)?;
            }
            writer.advance(command, &need)?;
            continue;
        }
        refresh(command, scope.work_deadline())?;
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
                if goal == ConfiguredGoal::ConsumeLocalJdk {
                    return Ok(receipt);
                }
                grant.reserve_jdk_config(command, &need, 0)?
            }
            Stage::RemoteJdk(writer, _, index) => {
                let files = writer.receipt();
                if index != receipt.jdk_configs || (files.files, files.records) != (2, 2) {
                    return Err(refused("unexpected_jdk_config_progress"));
                }
                receipt.jdk_configs += 1;
                receipt.jdk_config_batches += files.batches;
                if receipt.jdk_configs == REMOTE_JDKS.len() {
                    if goal == ConfiguredGoal::ConsumeRemoteJdks {
                        return Ok(receipt);
                    }
                    grant.issue(Profile::RulesPython, command, &need, &check)?
                } else {
                    grant.reserve_jdk_config(command, &need, receipt.jdk_configs)?
                }
            }
            Stage::Registry(Profile::RulesPython, _) => {
                if goal == ConfiguredGoal::ConsumePython {
                    return Ok(receipt);
                }
                let Grant::PythonHub(ordinal) = grant else {
                    return Err(refused("missing_python_hub_grant"));
                };
                let writer = Writer::reserve(command, &need)?;
                let build =
                    writer.pending_build(command, locked_query::PYTHON_HUB_REPO, ordinal)?;
                Stage::PythonHub(writer, build)
            }
            Stage::PythonHub(writer, _) => {
                receipt.python_hub = Some(writer.receipt());
                if goal == ConfiguredGoal::ConsumePythonHub {
                    return Ok(receipt);
                }
                if !matches!(grant, Grant::Uv) {
                    return Err(refused("missing_uv_grant"));
                }
                let writer = Writer::reserve(command, &need)?;
                let build = writer.pending_build(command, locked_query::UV_REPO, 0)?;
                Stage::Uv(writer, build)
            }
            Stage::Uv(writer, _) => {
                receipt.uv = Some(writer.receipt());
                if goal == ConfiguredGoal::ConsumeUv {
                    return Ok(receipt);
                }
                grant.issue(Profile::RulesKotlin, command, &need, &check)?
            }
            Stage::Registry(Profile::RulesKotlin, _) => {
                if goal == ConfiguredGoal::ConsumeKotlin {
                    return Ok(receipt);
                }
                if !matches!(grant, Grant::KotlinCapabilities) {
                    return Err(refused("missing_kotlin_capabilities_grant"));
                }
                let writer = Writer::reserve(command, &need)?;
                let module = writer.pending_file(
                    command,
                    locked_query::KOTLIN_REPO,
                    1,
                    "capabilities.bzl",
                )?;
                Stage::FromArchive(writer, Rule::Kotlin(module), None)
            }
            Stage::FromArchive(writer, Rule::Kotlin(_), Some(_)) => {
                receipt.kotlin_capabilities = Some(writer.receipt());
                if goal == ConfiguredGoal::ConsumeKotlinCapabilities {
                    return Ok(receipt);
                }
                grant.issue(Profile::RulesSwift, command, &need, &check)?
            }
            Stage::Registry(Profile::RulesSwift, _) => {
                if goal == ConfiguredGoal::ConsumeSwift {
                    return Ok(receipt);
                }
                if !matches!(grant, Grant::SwiftLocal) {
                    return Err(refused("missing_swift_local_grant"));
                }
                let writer = Writer::reserve(command, &need)?;
                let build = writer.pending_file(command, locked_query::SWIFT_REPO, 14, "BUILD")?;
                Stage::SwiftLocal(writer, build)
            }
            Stage::SwiftLocal(writer, _) => {
                receipt.swift_local = Some(writer.receipt());
                if goal == ConfiguredGoal::ConsumeSwiftLocal {
                    return Ok(receipt);
                }
                grant.issue(Profile::PackageMetadata, command, &need, &check)?
            }
            Stage::Registry(Profile::PackageMetadata, issued) => {
                if goal == ConfiguredGoal::ConsumePlatformMetadata {
                    return Ok(receipt);
                }
                let Grant::MetadataProviders(providers) = grant else {
                    return Err(refused("missing_provider_grant"));
                };
                mixed_paths(command, &need)?;
                providers.verify(command)?;
                receipt.path_retries += 1;
                Stage::MetadataProviders(issued, providers)
            }
            Stage::MetadataProviders(_, providers) => {
                let Grant::PythonReservation(license) = grant else {
                    return Err(refused("missing_python_config_grant"));
                };
                Stage::PythonConfig(Box::new(python_config::Run::reserve(
                    command,
                    &need,
                    providers.reservation(),
                    license,
                )?))
            }
            Stage::PythonPaths(_)
            | Stage::PythonConfig(_)
            | Stage::ToolchainPair(..)
            | Stage::Registry(Profile::RulesLicense, _) => {
                return Err(refused("unexpected_python_config_retry"));
            }
            Stage::FromArchive(_, Rule::Kotlin(_), None) => {
                return Err(refused("missing_kotlin_snapshot"));
            }
            // rules_cc is already present when its toolchain rule asks
            // for a snapshot. This sequence never issues that archive.
            Stage::Registry(Profile::RulesCc, _) => return Err(refused("unexpected_cc_archive")),
        };
    }
}

fn path_turn<'a>(
    epoch: &PathObservationEpoch,
    need: &'a SourcePreparationNeeds,
    first: bool,
) -> Option<&'a [PathObservationDemand]> {
    let paths = need.only_path_observations()?.demands();
    ((!first || paths.len() == 1) && paths.iter().all(|key| epoch.get(key).is_none()))
        .then_some(paths)
}

fn python_paths(
    guard: &mut NativeDemandAbortGuard<'_>,
    need: &SourcePreparationNeeds,
    first: bool,
) -> Result<(), NativeDemandSessionError> {
    let paths = path_turn(&guard.command().path_observations, need, first)
        .ok_or_else(|| refused("unexpected_python_paths"))?;
    // Ordinary path progress may also complete an anchored file read.
    // Require the original observations, without assuming an epoch delta.
    if guard.progress(need)? != NativeDemandProgress::Paths
        || paths
            .iter()
            .any(|key| guard.command().path_observations.get(key).is_none())
    {
        return Err(refused("incomplete_python_paths"));
    }
    Ok(())
}

// Independent roots can add unrelated requests. The untouched Python
// reservation must still be present, including its original owner and spec.
fn same_reservation(
    need: &SourcePreparationNeeds,
    expected: &Arc<RepositoryWorkspaceReservationDemand>,
) -> bool {
    let mut matching = need.workspace_reservations().values().filter(|demand| {
        demand.key().workspace() == expected.key().workspace()
            && demand.key().repository() == expected.key().repository()
    });
    matching.next() == Some(expected) && matching.next().is_none()
}

fn fresh_batch(epoch: &PathObservationEpoch, paths: &[PathObservationDemand]) -> bool {
    paths.len() == 5 && paths.iter().all(|key| epoch.get(key).is_none())
}

fn completed_batch(
    epoch: &PathObservationEpoch,
    prior: usize,
    paths: &[PathObservationDemand],
) -> bool {
    epoch.observations().len().checked_sub(prior) == Some(paths.len())
        && paths.iter().all(|key| epoch.get(key).is_some())
}

fn mixed_paths(
    command: &mut NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    command.validate_source_progress(need)?;
    let paths = need
        .path_observations()
        .ok_or_else(|| refused("missing_mixed_paths"))?
        .demands();
    let prior = command.path_observations.observations().len();
    // Keep the reservation or environment pending. A paths-only projection
    // would allow anchored reads beyond the keys the root actually issued.
    if need.only_path_observations().is_some()
        || command.progress_path_observations(need, PathObservationRound::Ordinary)?
            != Some(NativeDemandProgress::Paths)
        || !completed_batch(&command.path_observations, prior, paths)
    {
        return Err(refused("unexpected_mixed_path_progress"));
    }
    Ok(())
}

fn refresh(
    command: &NativeDemandCommand<'_>,
    deadline: Instant,
) -> Result<(), NativeDemandSessionError> {
    // This continuation can only accept the original observations. Compare
    // the entire epoch so sealed source frames can be verified in place
    // instead of acquiring their contents again at every repository boundary.
    selected_scratch_source::active(command, deadline)?;
    let prior = &command.path_observations;
    let _credit = selected_scratch_source::reserve_raw_refresh(
        command,
        "observe_raw",
        prior.observations().keys(),
    )?;
    let materializer = &command.runtime.repository_materializer;
    let context = crate::runtime::source_attempt_context::SourceAttemptContext::need_paths(
        materializer.workspace(),
        Some(&command.repository_results),
    );
    selected_scratch_source::active(command, deadline)?;
    let equal = materializer
        .compare_native_certificate(
            command.repository_session,
            prior,
            &mut |demand| context.report(demand),
            &mut |scope, demand, record| context.report_charge(scope, demand, record),
        )
        .map_err(NativeDemandSessionError::Repository)?;
    selected_scratch_source::active(command, deadline)?;
    if equal != Some(true) {
        return Err(refused("changed_configured_paths"));
    }
    Ok(())
}

#[test]
fn locked_python_paths_require_a_fresh_singleton_then_full_path_only_requests() {
    use slug_bzlmod_v2::RootModuleBootstrapRequest;
    use slug_workspace_v2::NeedPathObservations;

    let key = |path| {
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(path).unwrap(),
            PathObservationOperation::FileBytes,
        )
    };
    let a = key("/repo/a");
    let b = key("/repo/b");
    let one = SourcePreparationNeeds::path(NeedPathObservations::singleton(a.clone()));
    let second = SourcePreparationNeeds::path(NeedPathObservations::singleton(b.clone()));
    let many = one.try_union(&second).unwrap();
    let other = SourcePreparationNeeds::root_module_bootstrap(RootModuleBootstrapRequest {
        workspace: NormalizedAbsolutePath::new("/repo").unwrap(),
    });
    let empty = PathObservationEpoch::empty();
    let prior = PathObservationEpoch::new([(
        a.clone(),
        PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(&b"prior"[..]))),
    )])
    .unwrap();
    assert_eq!(
        path_turn(&empty, &one, true),
        Some(std::slice::from_ref(&a))
    );
    assert!(path_turn(&empty, &many, true).is_none());
    assert_eq!(path_turn(&empty, &many, false).unwrap(), [a, b]);
    for first in [true, false] {
        assert!(path_turn(&prior, &one, first).is_none());
        assert!(path_turn(&prior, &many, first).is_none());
        assert!(path_turn(&empty, &one.try_union(&other).unwrap(), first).is_none());
        assert!(path_turn(&empty, &other, first).is_none());
    }
}

#[test]
fn locked_metadata_providers_require_exactly_five_new_observations_without_lookahead() {
    let keys: [_; 6] = std::array::from_fn(|i| {
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(format!("/repo/file{i}")).unwrap(),
            PathObservationOperation::FileBytes,
        )
    });
    let epoch = |keys: &[PathObservationDemand]| {
        PathObservationEpoch::new(keys.iter().cloned().map(|key| {
            (
                key,
                PathObservationResult::FileBytes(PathOperationResult::Missing),
            )
        }))
        .unwrap()
    };
    let batch = &keys[..5];
    assert!(fresh_batch(&epoch(&keys[5..]), batch));
    assert!(!fresh_batch(&epoch(&keys[..1]), batch));
    assert!(!fresh_batch(&PathObservationEpoch::empty(), &keys));
    assert!(!fresh_batch(&PathObservationEpoch::empty(), &keys[..4]));
    assert!(completed_batch(&epoch(&keys), 1, batch));
    assert!(!completed_batch(&epoch(&keys), 0, batch));
    assert!(!completed_batch(&epoch(&keys[1..]), 0, batch));
}

#[test]
fn locked_metadata_providers_recheck_the_original_python_demand_at_the_next_root() {
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
    use slug_identity_v2::CanonicalRepoName;

    let request = |repo: &str, ordinal: usize, rule: &str| {
        let key = RepositoryWorkspaceStableKey::new(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            crate::runtime::dice::physical_root_owner_for_test(),
            CanonicalRepoName::new(repo).unwrap(),
            ordinal,
        )
        .unwrap();
        let spec = RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(
                    "@@rules_python+//python/private:internal_config_repo.bzl",
                )
                .unwrap(),
                rule_name: rule.into(),
            },
            attributes: Arc::default(),
        };
        Arc::new(RepositoryWorkspaceReservationDemand::new(Arc::new(key), Arc::new(spec)).unwrap())
    };
    let one = SourcePreparationNeeds::repository_workspace_reservation;
    let expected = request("internal", 0, "internal_config_repo");
    let sibling = one(request("other", 1, "other"));
    let unchanged = one(request("internal", 0, "internal_config_repo"));
    assert!(same_reservation(&unchanged, &expected));
    assert!(same_reservation(
        &sibling.try_union(&unchanged).unwrap(),
        &expected
    ));
    let path_only = SourcePreparationNeeds::path(
        slug_workspace_v2::NeedPathObservations::singleton(PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new("/workspace/pending").unwrap(),
            PathObservationOperation::Lstat,
        )),
    );
    assert!(!same_reservation(&path_only, &expected));
    assert!(!same_reservation(&sibling, &expected));
    assert!(!same_reservation(
        &one(request("internal", 1, "internal_config_repo")),
        &expected
    ));
    assert!(!same_reservation(
        &one(request("internal", 0, "other")),
        &expected
    ));
}

#[test]
fn locked_kotlin_snapshot_requires_one_workspace_record_but_earlier_rules_start_empty() {
    let file = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new("/repo/capabilities.bzl").unwrap(),
        PathObservationOperation::FileBytes,
    );
    let receipt = |records, files, batches| locked_query::FileReceipt {
        records,
        files,
        batches,
    };
    for rule in [Rule::Cc, Rule::Apple(file.clone())] {
        assert!(snapshot_ready(&rule, receipt(0, 0, 0)));
        assert!(!snapshot_ready(&rule, receipt(1, 1, 1)));
    }
    let rule = Rule::Kotlin(file);
    assert!(snapshot_ready(&rule, receipt(1, 1, 1)));
    for changed in [
        receipt(0, 0, 0),
        receipt(1, 0, 0),
        receipt(1, 1, 0),
        receipt(2, 2, 2),
    ] {
        assert!(!snapshot_ready(&rule, changed));
    }
}

#[test]
fn configured_refresh_rechecks_live_bytes_without_replacing_the_epoch() {
    use selected_tool_source::tests::Fixture;
    use selected_tool_source::tests::scratch_program;

    let fixture = Fixture::new(&scratch_program(1));
    let runtime = &fixture.runtime;
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let command = guard.command.as_mut().unwrap();
    let path = fixture.workspace.path().join("marker");
    let demand = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(path.clone()).unwrap(),
        PathObservationOperation::FileBytes,
    );
    command.path_observations =
        input_image_bridge::observe_command_paths(command, vec![demand]).unwrap();
    let prior = command.path_observations.dupe();
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    let budget = runtime.image_resources.descriptor_budget();
    let held = budget
        .try_reserve(budget.limit_bytes() - budget.used_bytes())
        .unwrap();
    assert!(refresh(command, deadline).is_err());
    drop(held);
    assert!(refresh(command, Instant::now()).is_err());
    refresh(command, deadline).unwrap();
    std::fs::write(&path, b"edited").unwrap();
    assert!(matches!(
        refresh(command, deadline),
        Err(NativeDemandSessionError::SelectedExtensionCheckpointRefused { reason, .. })
            if reason == "changed_configured_paths"
    ));
    assert!(command.path_observations.shares_observations(&prior));
    std::fs::write(&path, b"marker").unwrap();
    refresh(command, deadline).unwrap();
    guard.discard().unwrap();
}
