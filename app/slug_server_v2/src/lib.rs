/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file or the Apache-License, Version 2.0 found in the
 * LICENSE-APACHE file in the root directory of this source tree. You may
 * select, at your option, one of the above-listed licenses.
 */

//! Same-daemon workspace runtime requests.
//!
//! The daemon owns one [`WorkspaceRuntime`]. A filesystem observation adapter
//! retains advisory metadata-change counts; typed
//! build/query commands discover their semantic path inputs through DICE.

use std::path::Path;
use std::path::PathBuf;

mod workspace_metrics;
use slug_bzlmod_v2::BzlmodCommandPolicyKey;
use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
use slug_bzlmod_v2::LockfileMode;
use slug_configuration_v2::CommandConfigurationOccurrence;
use slug_configuration_v2::CommandConfigurationOverlay;
use slug_configuration_v2::NativeCommandOption;
use slug_core_v2::error::json_escape;
use slug_core_v2::runtime::ArchiveDistdirPolicy;
use slug_core_v2::runtime::ProcessHostOwner;
use slug_core_v2::runtime::TerminalOutput;
use slug_core_v2::runtime::WorkspaceRuntime;
use slug_core_v2::runtime::format_cquery_starlark_file;
use slug_core_v2::runtime::publish_cquery_starlark_file;
use slug_core_v2::runtime::validate_cquery_starlark_source;
use slug_identity_v2::TargetPattern;
use slug_query_v2::AqueryScope;
use slug_query_v2::QueryOrder;
use slug_query_v2::QueryOutputCompletion;
use slug_query_v2::QueryPolicy;
use slug_reapi_v2::ActionChainReapiTransport;
use slug_reapi_v2::NativeSupportWorker;
use slug_reapi_v2::RemoteConfig;
use slug_reapi_v2::RemoteMode;
use workspace_metrics::FilesystemObservationAdapter;

/// The retained daemon state: one workspace runtime and a non-semantic
/// observation adapter. The adapter's previous values are used only to report
/// the compatibility metric.
pub struct Daemon {
    workspace: PathBuf,
    runtime: WorkspaceRuntime,
    native_support_worker: Option<NativeSupportWorker>,
    observations: FilesystemObservationAdapter,
    #[cfg(test)]
    forwarded_bzlmod_inputs: Vec<crate::server::BzlmodRequestInputs>,
    #[cfg(test)]
    forwarded_repository_environments: Vec<slug_bzlmod_v2::RepositoryEnvironmentSnapshot>,
    #[cfg(test)]
    forwarded_archive_distdirs: Vec<ArchiveDistdirPolicy>,
    #[cfg(test)]
    process_host_for_test: Option<std::sync::Arc<ProcessHostOwner>>,
}

impl Daemon {
    /// Create a new daemon for the given workspace. The first build will have
    /// an empty digest cache, so every file is treated as new (no invalidation
    /// needed on the first build).
    pub fn new(workspace: impl AsRef<Path>) -> anyhow::Result<Self> {
        let process_host = ProcessHostOwner::native();
        let runtime =
            WorkspaceRuntime::new(workspace.as_ref().to_path_buf(), process_host.clone())?;
        Ok(Self::from_runtime(
            runtime,
            None,
            #[cfg(test)]
            Some(process_host),
        ))
    }

    fn from_runtime(
        runtime: WorkspaceRuntime,
        native_support_worker: Option<NativeSupportWorker>,
        #[cfg(test)] process_host_for_test: Option<std::sync::Arc<ProcessHostOwner>>,
    ) -> Self {
        Self {
            workspace: runtime.workspace().to_path_buf(),
            #[cfg(test)]
            process_host_for_test,
            runtime,
            native_support_worker,
            observations: FilesystemObservationAdapter::default(),
            #[cfg(test)]
            forwarded_bzlmod_inputs: Vec::new(),
            #[cfg(test)]
            forwarded_repository_environments: Vec::new(),
            #[cfg(test)]
            forwarded_archive_distdirs: Vec::new(),
        }
    }
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Run one build: observe files, inject one DICE batch, evaluate packages, analyze
    /// targets, and (if REAPI execute mode) execute actions. Returns the JSON
    /// evidence line for stderr.
    pub fn build(
        &mut self,
        targets: &[TargetPattern],
        remote: &RemoteConfig,
        argv: &[String],
    ) -> BuildResult {
        self.build_with_bzlmod_inputs(
            targets,
            remote,
            argv,
            BzlmodCommandPolicyKey::from_flags(None, false).expect("default bzlmod policy"),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
                .expect("default bzlmod environment policy"),
            LockfileMode::Update,
            Vec::new(),
            CommandConfigurationOverlay::default(),
        )
    }

    pub fn build_with_bzlmod_inputs(
        &mut self,
        targets: &[TargetPattern],
        remote: &RemoteConfig,
        argv: &[String],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> BuildResult {
        self.build_with_repository_environment(
            targets,
            remote,
            argv,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
            configuration_overlay,
        )
    }

    pub fn build_with_repository_environment(
        &mut self,
        targets: &[TargetPattern],
        remote: &RemoteConfig,
        argv: &[String],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> BuildResult {
        self.build_with_repository_environment_and_distdirs(
            targets,
            remote,
            argv,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
            ArchiveDistdirPolicy::default(),
        )
    }

    pub(crate) fn build_with_repository_environment_and_distdirs(
        &mut self,
        targets: &[TargetPattern],
        remote: &RemoteConfig,
        argv: &[String],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        archive_distdirs: ArchiveDistdirPolicy,
    ) -> BuildResult {
        self.build_or_run_with_bzlmod_inputs(
            targets,
            remote,
            argv,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
            archive_distdirs,
            false,
        )
        .0
    }

    pub fn run_with_bzlmod_inputs(
        &mut self,
        targets: &[TargetPattern],
        remote: &RemoteConfig,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
    ) -> (BuildResult, Option<PathBuf>) {
        self.run_with_repository_environment(
            targets,
            remote,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
        )
    }

    pub fn run_with_repository_environment(
        &mut self,
        targets: &[TargetPattern],
        remote: &RemoteConfig,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
    ) -> (BuildResult, Option<PathBuf>) {
        self.build_or_run_with_bzlmod_inputs(
            targets,
            remote,
            &[],
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            CommandConfigurationOverlay::default(),
            ArchiveDistdirPolicy::default(),
            true,
        )
    }

    fn build_or_run_with_bzlmod_inputs(
        &mut self,
        targets: &[TargetPattern],
        remote: &RemoteConfig,
        argv: &[String],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        archive_distdirs: ArchiveDistdirPolicy,
        run: bool,
    ) -> (BuildResult, Option<PathBuf>) {
        let invalidated = match self.observations.observe(&self.workspace) {
            Ok(observations) => observations,
            Err(error) => {
                return (
                    BuildResult::error("build_runtime_error", &error.to_string()),
                    None,
                );
            }
        };
        #[cfg(test)]
        self.forwarded_bzlmod_inputs.push(
            crate::server::BzlmodRequestInputs::from_normalized_with_registry_urls(
                &command_policy,
                &environment_policy,
                &lockfile_mode,
                &registry_urls,
            ),
        );
        #[cfg(test)]
        self.forwarded_repository_environments
            .push(repository_environment.clone());
        #[cfg(test)]
        if !archive_distdirs.paths().is_empty() {
            self.forwarded_archive_distdirs
                .push(archive_distdirs.clone());
        }
        if !run && remote.mode() == RemoteMode::Execute {
            let transport = match ActionChainReapiTransport::new_with_verified_worker(
                remote.clone(),
                self.native_support_worker.as_ref(),
            ) {
                Ok(transport) => transport,
                Err(error) => {
                    return (
                        BuildResult::error_with_invalidated(
                            "build_runtime_error",
                            &error.to_string(),
                            invalidated,
                        ),
                        None,
                    );
                }
            };
            let accepted = match self
                .runtime
                .execute_and_publish_requested_actions_with_repository_environment_and_distdirs(
                    targets,
                    command_policy,
                    environment_policy,
                    lockfile_mode,
                    &registry_urls,
                    repository_environment,
                    configuration_overlay,
                    archive_distdirs,
                    &transport,
                ) {
                Ok(accepted) => accepted,
                Err(error) => {
                    return (
                        BuildResult::error_with_invalidated(
                            "build_runtime_error",
                            &error.to_string(),
                            invalidated,
                        ),
                        None,
                    );
                }
            };
            let published = accepted
                .project(|terminal| match terminal {
                    Err(error) => error.project_build_error(|kind, message| {
                        build_error_json(kind, message, invalidated)
                    }),
                    Ok(result) => match slug_reapi_v2::requested_build_success_json(
                        result,
                        "daemon",
                        Some(invalidated),
                    ) {
                        Ok(json) => TerminalOutput::new(0, String::new(), json),
                        Err(error) => TerminalOutput::new(
                            2,
                            String::new(),
                            build_error_json(
                                "build_runtime_error",
                                &error.to_string(),
                                invalidated,
                            ),
                        ),
                    },
                })
                .publish();
            let (_, exit_code, stdout, stderr) = published.into_parts();
            return (
                BuildResult {
                    exit_code,
                    stdout,
                    stderr,
                    invalidated_files: invalidated,
                },
                None,
            );
        }
        let accepted = match self
            .runtime
            .build_command_with_repository_environment_and_distdirs(
                targets,
                command_policy,
                environment_policy,
                lockfile_mode,
                &registry_urls,
                repository_environment,
                configuration_overlay,
                archive_distdirs,
            ) {
            Ok(accepted) => accepted,
            Err(error) => {
                return (
                    BuildResult::error_with_invalidated(
                        "build_runtime_error",
                        &error.to_string(),
                        invalidated,
                    ),
                    None,
                );
            }
        };
        let launch_path = std::cell::RefCell::new(None);
        let published = accepted
            .project(|terminal| match terminal.as_ref() {
                Err(error) if !run => error.project_build_error(|kind, message| {
                    build_error_json(kind, message, invalidated)
                }),
                Err(error) => {
                    let (kind, exit_code) = error.terminal_error();
                    TerminalOutput::new(
                        exit_code,
                        String::new(),
                        build_error_json(kind, &error.to_string(), invalidated),
                    )
                }
                Ok(evaluation) => {
                    if evaluation.is_observed_exported_source() {
                        return TerminalOutput::new(
                            0,
                            String::new(),
                            format!(
                                "{{\"success\":true,\"command\":\"build\",\"target_count\":1,\"loaded_package_count\":1,\"analyzed_target_count\":0,\"declared_action_count\":0,\"runtime_mode\":\"daemon\",\"invalidated_files\":{invalidated},\"completed_boundary\":\"dice_exported_source_file\"}}\n"
                            ),
                        );
                    }
                    let analyzed_target_count = evaluation.analyzed_target_count();
                    let declared_action_count = evaluation.declared_action_count();
                    if remote.mode() == RemoteMode::Execute {
                        let (outcome, path) = crate::reapi::run_reapi_executable(
                            &self.workspace,
                            evaluation,
                            remote,
                            "daemon",
                            invalidated,
                        );
                        launch_path.replace(path);
                        TerminalOutput::from_bytes(outcome.exit_code, String::new(), outcome.stderr)
                    } else {
                        let argv_json = argv
                            .iter()
                            .map(|arg| {
                                let arg = redact_build_arg(arg);
                                format!("\"{}\"", json_escape(arg))
                            })
                            .collect::<Vec<_>>()
                            .join(",");
                        let completed_boundary = if analyzed_target_count == 0 {
                            "dice_starlark_package_loading"
                        } else {
                            "dice_starlark_rule_analysis"
                        };
                        TerminalOutput::new(
                            2,
                            String::new(),
                            format!(
                                "{{\"error\":\"analysis_not_implemented\",\"command\":\"build\",\"argv\":[{}],\"target_count\":{},\"loaded_package_count\":{},\"analyzed_target_count\":{},\"declared_action_count\":{},\"runtime_mode\":\"daemon\",\"invalidated_files\":{},\"completed_boundary\":\"{}\"}}\n",
                                argv_json,
                                targets.len(),
                                evaluation.loaded_package_count(),
                                analyzed_target_count,
                                declared_action_count,
                                invalidated,
                                completed_boundary,
                            ),
                        )
                    }
                }
            })
            .publish();
        let (_terminal, exit_code, stdout, stderr) = published.into_parts();
        (
            BuildResult {
                exit_code,
                stdout,
                stderr,
                invalidated_files: invalidated,
            },
            launch_path.into_inner(),
        )
    }

    /// Run one loading query against the same retained runtime and observation
    /// adapter used by builds.
    pub fn query(&mut self, expression: &str, order: QueryOrder) -> QueryResult {
        self.query_with_policy(expression, order, QueryPolicy::default())
    }

    pub fn query_with_policy(
        &mut self,
        expression: &str,
        order: QueryOrder,
        policy: QueryPolicy,
    ) -> QueryResult {
        self.query_with_output_and_policy(expression, order, "text", true, policy)
    }

    /// Output selection formats the retained query result only. It does not
    /// create another DICE transaction or evaluate the expression again.
    pub fn query_with_output(
        &mut self,
        expression: &str,
        order: QueryOrder,
        output_format: &str,
        graph_factored: bool,
    ) -> QueryResult {
        self.query_with_output_and_policy(
            expression,
            order,
            output_format,
            graph_factored,
            QueryPolicy::default(),
        )
    }

    pub fn query_with_output_and_policy(
        &mut self,
        expression: &str,
        order: QueryOrder,
        output_format: &str,
        graph_factored: bool,
        policy: QueryPolicy,
    ) -> QueryResult {
        self.query_with_output_policy_and_bzlmod_inputs(
            expression,
            order,
            output_format,
            graph_factored,
            policy,
            BzlmodCommandPolicyKey::from_flags(None, false).expect("default bzlmod policy"),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
                .expect("default bzlmod environment policy"),
            LockfileMode::Update,
            Vec::new(),
        )
    }

    pub fn query_with_output_policy_and_bzlmod_inputs(
        &mut self,
        expression: &str,
        order: QueryOrder,
        output_format: &str,
        graph_factored: bool,
        policy: QueryPolicy,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
    ) -> QueryResult {
        self.query_with_repository_environment(
            expression,
            order,
            output_format,
            graph_factored,
            policy,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
        )
    }

    pub fn query_with_repository_environment(
        &mut self,
        expression: &str,
        order: QueryOrder,
        output_format: &str,
        graph_factored: bool,
        policy: QueryPolicy,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
    ) -> QueryResult {
        self.query_with_repository_environment_and_distdirs(
            expression,
            order,
            output_format,
            graph_factored,
            false,
            policy,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            &[],
            None,
        )
    }

    pub(crate) fn query_with_repository_environment_and_distdirs(
        &mut self,
        expression: &str,
        order: QueryOrder,
        output_format: &str,
        graph_factored: bool,
        slug_graph_receipt: bool,
        policy: QueryPolicy,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        raw_distdirs: &[String],
        repository_cache: Option<&str>,
    ) -> QueryResult {
        let completion = match (output_format, slug_graph_receipt) {
            ("text" | "label" | "graph" | "package", false) => QueryOutputCompletion::Standard,
            ("text" | "label" | "graph" | "package", true) => {
                QueryOutputCompletion::BootstrapDepsReceipt
            }
            ("label_kind", false) => QueryOutputCompletion::LabelKind,
            ("label_kind", true) => {
                return QueryResult::error(
                    2,
                    "--output=label_kind is incompatible with the loading graph receipt",
                );
            }
            (other, _) => {
                return QueryResult::error(
                    2,
                    &format!("output format '{other}' is not supported by loading query"),
                );
            }
        };
        let archive_distdirs = match ArchiveDistdirPolicy::from_request_with_cache(
            &self.workspace,
            raw_distdirs,
            repository_cache,
        ) {
            Ok(policy) => policy,
            Err(error) => return QueryResult::error(2, &error),
        };
        #[cfg(test)]
        self.forwarded_archive_distdirs
            .push(archive_distdirs.clone());
        let invalidated = match self.observations.observe(&self.workspace) {
            Ok(observations) => observations,
            Err(error) => {
                return QueryResult::error(7, &error.to_string());
            }
        };
        #[cfg(test)]
        self.forwarded_bzlmod_inputs.push(
            crate::server::BzlmodRequestInputs::from_normalized_with_registry_urls(
                &command_policy,
                &environment_policy,
                &lockfile_mode,
                &registry_urls,
            ),
        );
        #[cfg(test)]
        self.forwarded_repository_environments
            .push(repository_environment.clone());
        let accepted = match self
            .runtime
            .query_command_with_repository_environment_and_distdirs(
                expression,
                order,
                policy,
                command_policy,
                environment_policy,
                lockfile_mode,
                &registry_urls,
                repository_environment,
                completion,
                archive_distdirs,
            ) {
            Ok(accepted) => accepted,
            Err(error) => return QueryResult::query_error(&error, invalidated),
        };
        let published = accepted
            .project(|terminal| match terminal.as_ref() {
                Ok(output) => {
                    let stderr = if slug_graph_receipt {
                        output.loading_graph_receipt_stderr()
                    } else {
                        String::new()
                    };
                    let stdout = match output_format {
                        "text" | "label" => output.stdout(),
                        "graph" => output.graph_stdout(graph_factored, order.is_full()),
                        "label_kind" => output.label_kind_stdout(),
                        "package" => output.package_stdout(),
                        _ => unreachable!("output format was validated before evaluation"),
                    };
                    TerminalOutput::new(0, stdout, stderr)
                }
                Err(error) => TerminalOutput::new(
                    error.exit_code,
                    String::new(),
                    query_error_json(error, invalidated),
                ),
            })
            .publish();
        let (_terminal, exit_code, stdout, stderr) = published.into_parts();
        QueryResult {
            exit_code,
            stdout,
            stderr,
            invalidated_files: invalidated,
        }
    }

    pub fn cquery_with_bzlmod_inputs(
        &mut self,
        expression: &str,
        include_implicit: bool,
        include_tool: bool,
        output: crate::server::CqueryOutput,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> QueryResult {
        self.cquery_with_repository_environment(
            expression,
            include_implicit,
            include_tool,
            output,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
            configuration_overlay,
        )
    }

    pub fn cquery_with_repository_environment(
        &mut self,
        expression: &str,
        include_implicit: bool,
        include_tool: bool,
        output: crate::server::CqueryOutput,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> QueryResult {
        self.cquery_with_repository_environment_and_distdirs(
            expression,
            include_implicit,
            include_tool,
            output,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
            &[],
            None,
        )
    }

    pub fn cquery_with_repository_environment_and_distdirs(
        &mut self,
        expression: &str,
        include_implicit: bool,
        include_tool: bool,
        output: crate::server::CqueryOutput,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        raw_distdirs: &[String],
        repository_cache: Option<&str>,
    ) -> QueryResult {
        self.cquery_with_receipt_option(
            expression,
            include_implicit,
            include_tool,
            output,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
            raw_distdirs,
            repository_cache,
            false,
        )
    }

    pub(crate) fn cquery_with_receipt_option(
        &mut self,
        expression: &str,
        include_implicit: bool,
        include_tool: bool,
        output: crate::server::CqueryOutput,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        raw_distdirs: &[String],
        repository_cache: Option<&str>,
        slug_graph_receipt: bool,
    ) -> QueryResult {
        if slug_graph_receipt {
            if let Err(error) = self.runtime.require_cquery_bootstrap_graph_receipt(
                expression,
                include_implicit,
                include_tool,
            ) {
                return cquery_error_result_for_terminal(&error, 0);
            }
        }
        if let crate::server::CqueryOutput::StarlarkFile { name, source } = &output {
            if let Err(error) = validate_cquery_starlark_source(name, source) {
                return cquery_error_result(&error, 0);
            }
        }
        let archive_distdirs = match ArchiveDistdirPolicy::from_request_with_cache(
            &self.workspace,
            raw_distdirs,
            repository_cache,
        ) {
            Ok(policy) => policy,
            Err(error) => return cquery_error_result(&error, 0),
        };
        #[cfg(test)]
        self.forwarded_archive_distdirs
            .push(archive_distdirs.clone());
        let invalidated = match self.observations.observe(&self.workspace) {
            Ok(observations) => observations,
            Err(error) => return cquery_error_result(&error.to_string(), 0),
        };
        #[cfg(test)]
        self.forwarded_bzlmod_inputs.push(
            crate::server::BzlmodRequestInputs::from_normalized_with_registry_urls(
                &command_policy,
                &environment_policy,
                &lockfile_mode,
                &registry_urls,
            ),
        );
        #[cfg(test)]
        self.forwarded_repository_environments
            .push(repository_environment.clone());
        let accepted = match self
            .runtime
            .cquery_command_with_repository_environment_and_distdirs(
                expression,
                include_implicit,
                include_tool,
                command_policy,
                environment_policy,
                lockfile_mode,
                &registry_urls,
                repository_environment,
                configuration_overlay,
                archive_distdirs,
            ) {
            Ok(accepted) => accepted,
            Err(error) => return cquery_error_result_for_terminal(&error, invalidated),
        };
        let formatter = matches!(&output, crate::server::CqueryOutput::StarlarkFile { .. });
        let projected = accepted.project(|terminal| match terminal.as_ref() {
            Ok(evaluation) => match output {
                crate::server::CqueryOutput::Label => {
                    TerminalOutput::new(0, evaluation.label_stdout(), String::new())
                }
                crate::server::CqueryOutput::LabelKind => match evaluation.label_kind_stdout() {
                    Ok(stdout) => TerminalOutput::new(0, stdout, String::new()),
                    Err(error) => TerminalOutput::new(
                        error.exit_code(),
                        String::new(),
                        cquery_error_json(&error, invalidated),
                    ),
                },
                crate::server::CqueryOutput::StarlarkLabel => {
                    TerminalOutput::new(0, evaluation.starlark_label_stdout(), String::new())
                }
                crate::server::CqueryOutput::StarlarkFile { name, source } => {
                    format_cquery_starlark_file(evaluation, &name, &source)
                }
                crate::server::CqueryOutput::Graph => {
                    let stderr = if slug_graph_receipt {
                        match evaluation.bootstrap_graph_receipt_stderr() {
                            Ok(stderr) => stderr,
                            Err(error) => {
                                return TerminalOutput::new(
                                    error.exit_code(),
                                    String::new(),
                                    cquery_error_json(&error, invalidated),
                                );
                            }
                        }
                    } else {
                        String::new()
                    };
                    TerminalOutput::new(0, evaluation.graph_stdout(), stderr)
                }
            },
            Err(error) => match error.missing_stderr() {
                Some(stderr) => TerminalOutput::new(error.exit_code(), String::new(), stderr),
                None => TerminalOutput::new(
                    error.exit_code(),
                    String::new(),
                    cquery_error_json(error, invalidated),
                ),
            },
        });
        let published = if formatter {
            publish_cquery_starlark_file(projected)
        } else {
            projected.publish()
        };
        let (_terminal, exit_code, stdout, stderr) = published.into_parts();
        QueryResult {
            exit_code,
            stdout,
            stderr,
            invalidated_files: invalidated,
        }
    }

    pub fn aquery_with_bzlmod_inputs(
        &mut self,
        target: &TargetPattern,
        scope: AqueryScope,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
    ) -> QueryResult {
        self.aquery_with_repository_environment(
            target,
            scope,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
        )
    }

    pub fn aquery_with_repository_environment(
        &mut self,
        target: &TargetPattern,
        scope: AqueryScope,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
    ) -> QueryResult {
        self.aquery_with_selection_and_distdirs(
            target,
            scope,
            slug_core_v2::runtime::AqueryTextOptions::default(),
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            CommandConfigurationOverlay::default(),
            &[],
            None,
            false,
        )
    }

    pub(crate) fn aquery_with_selection_and_distdirs(
        &mut self,
        target: &TargetPattern,
        scope: AqueryScope,
        text_options: slug_core_v2::runtime::AqueryTextOptions<'_>,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: Vec<String>,
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        raw_distdirs: &[String],
        repository_cache: Option<&str>,
        slug_graph_receipt: bool,
    ) -> QueryResult {
        for occurrence in configuration_overlay.iter() {
            match occurrence {
                CommandConfigurationOccurrence::Native {
                    option: NativeCommandOption::CompilationMode,
                    raw_value: Some(_),
                    negated: false,
                } => {}
                CommandConfigurationOccurrence::Starlark {
                    apparent_label,
                    raw_value,
                    negated,
                } => {
                    if let Err(error) =
                        CommandConfigurationOccurrence::validate_apparent_starlark_flag(
                            apparent_label,
                            raw_value.as_deref(),
                            *negated,
                        )
                    {
                        return aquery_error_result(2, &error, 0);
                    }
                }
                _ => {
                    return aquery_error_result(
                        2,
                        "aquery accepts only Starlark build-setting and compilation-mode overrides",
                        0,
                    );
                }
            }
        }
        let archive_distdirs = match ArchiveDistdirPolicy::from_request_with_cache(
            &self.workspace,
            raw_distdirs,
            repository_cache,
        ) {
            Ok(policy) => policy,
            Err(error) => return aquery_error_result(2, &error, 0),
        };
        #[cfg(test)]
        self.forwarded_archive_distdirs
            .push(archive_distdirs.clone());
        let invalidated = match self.observations.observe(&self.workspace) {
            Ok(observations) => observations,
            Err(error) => return aquery_error_result(2, &error.to_string(), 0),
        };
        #[cfg(test)]
        self.forwarded_bzlmod_inputs.push(
            crate::server::BzlmodRequestInputs::from_normalized_with_registry_urls(
                &command_policy,
                &environment_policy,
                &lockfile_mode,
                &registry_urls,
            ),
        );
        #[cfg(test)]
        self.forwarded_repository_environments
            .push(repository_environment.clone());
        let accepted = match self
            .runtime
            .prepare_aquery_terminal(
                target,
                scope,
                text_options,
                command_policy,
                environment_policy,
                lockfile_mode,
                &registry_urls,
                repository_environment,
                configuration_overlay,
                archive_distdirs,
                slug_graph_receipt,
            ) {
            Ok(accepted) => accepted,
            Err(error) => {
                let (_, exit_code) = error.terminal_error();
                return aquery_error_result(exit_code, &error.to_string(), invalidated);
            }
        };
        let published = accepted
            .project(|terminal| match terminal.render_terminal() {
                Ok((stdout, stderr)) => TerminalOutput::new(0, stdout, stderr),
                Err(error) => {
                    let (_, exit_code) = error.terminal_error();
                    TerminalOutput::new(
                        exit_code,
                        String::new(),
                        aquery_error_json(&error.to_string(), invalidated),
                    )
                }
            })
            .publish();
        let (_terminal, exit_code, stdout, stderr) = published.into_parts();
        QueryResult {
            exit_code,
            stdout,
            stderr,
            invalidated_files: invalidated,
        }
    }

    #[cfg(test)]
    fn take_forwarded_bzlmod_inputs_for_test(&mut self) -> Vec<crate::server::BzlmodRequestInputs> {
        std::mem::take(&mut self.forwarded_bzlmod_inputs)
    }

    #[cfg(test)]
    fn take_forwarded_archive_distdirs_for_test(&mut self) -> Vec<ArchiveDistdirPolicy> {
        std::mem::take(&mut self.forwarded_archive_distdirs)
    }

    #[cfg(test)]
    fn take_forwarded_repository_environments_for_test(
        &mut self,
    ) -> Vec<slug_bzlmod_v2::RepositoryEnvironmentSnapshot> {
        std::mem::take(&mut self.forwarded_repository_environments)
    }
}

fn redact_build_arg(arg: &str) -> &str {
    if arg.starts_with("--repo_env=") {
        "--repo_env=<redacted>"
    } else if arg.starts_with("--remote_header=") {
        "--remote_header=<redacted>"
    } else {
        arg
    }
}

fn query_error_message(error: &slug_query_v2::QueryError) -> String {
    let mut message = error.to_string();
    if error.needs_evaluation_context() {
        message.push_str("\nEvaluation of query");
    }
    message
}

fn query_error_json(error: &slug_query_v2::QueryError, invalidated_files: usize) -> String {
    format!(
        "{{\"error\":\"{}\",\"command\":\"query\",\"message\":\"{}\",\"runtime_mode\":\"daemon\",\"invalidated_files\":{invalidated_files}}}\n",
        error.error_kind(),
        json_escape(&query_error_message(error)),
    )
}

fn cquery_error_json(
    error: &slug_core_v2::runtime::CqueryCommandError,
    invalidated_files: usize,
) -> String {
    format!(
        "{{\"error\":\"cquery_runtime_error\",\"command\":\"cquery\",\"message\":\"{}\",\"runtime_mode\":\"daemon\",\"invalidated_files\":{invalidated_files}}}\n",
        json_escape(&error.to_string()),
    )
}

/// Result of a daemon build request.
#[derive(Debug, Clone)]
pub struct BuildResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: Vec<u8>,
    pub invalidated_files: usize,
}

fn build_error_json(kind: &str, message: &str, invalidated_files: usize) -> String {
    format!(
        "{{\"error\":\"{}\",\"command\":\"build\",\"message\":\"{}\",\"runtime_mode\":\"daemon\",\"invalidated_files\":{invalidated_files}}}\n",
        kind,
        json_escape(message),
    )
}

impl BuildResult {
    fn error(kind: &str, message: &str) -> Self {
        Self::error_with_invalidated(kind, message, 0)
    }

    fn error_with_invalidated(kind: &str, message: &str, invalidated_files: usize) -> Self {
        Self {
            exit_code: 2,
            stdout: String::new(),
            stderr: build_error_json(kind, message, invalidated_files).into_bytes(),
            invalidated_files,
        }
    }
}

/// Result of a daemon query request.
#[derive(Debug, Clone)]
pub struct QueryResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: Vec<u8>,
    pub invalidated_files: usize,
}

fn aquery_error_json(message: &str, invalidated_files: usize) -> String {
    format!(
        "{{\"error\":\"aquery_runtime_error\",\"command\":\"aquery\",\"message\":\"{}\",\"runtime_mode\":\"daemon\",\"invalidated_files\":{invalidated_files}}}\n",
        json_escape(message),
    )
}

fn aquery_error_result(exit_code: i32, message: &str, invalidated_files: usize) -> QueryResult {
    QueryResult {
        exit_code,
        stdout: String::new(),
        stderr: aquery_error_json(message, invalidated_files).into_bytes(),
        invalidated_files,
    }
}

fn cquery_error_result(message: &str, invalidated_files: usize) -> QueryResult {
    QueryResult {
        exit_code: 2,
        stdout: String::new(),
        stderr: format!(
            "{{\"error\":\"cquery_runtime_error\",\"command\":\"cquery\",\"message\":\"{}\",\"runtime_mode\":\"daemon\",\"invalidated_files\":{invalidated_files}}}\n",
            json_escape(message),
        ).into_bytes(),
        invalidated_files,
    }
}

fn cquery_error_result_for_terminal(
    error: &slug_core_v2::runtime::CqueryCommandError,
    invalidated_files: usize,
) -> QueryResult {
    match error.missing_stderr() {
        Some(stderr) => QueryResult {
            exit_code: error.exit_code(),
            stdout: String::new(),
            stderr: stderr.into_bytes(),
            invalidated_files,
        },
        None => QueryResult {
            exit_code: error.exit_code(),
            stdout: String::new(),
            stderr: cquery_error_json(error, invalidated_files).into_bytes(),
            invalidated_files,
        },
    }
}

impl QueryResult {
    fn error(exit_code: i32, message: &str) -> Self {
        Self {
            exit_code,
            stdout: String::new(),
            stderr: format!(
                "{{\"error\":\"query_runtime_error\",\"command\":\"query\",\"message\":\"{}\",\"runtime_mode\":\"daemon\",\"invalidated_files\":0}}\n",
                json_escape(message),
            ).into_bytes(),
            invalidated_files: 0,
        }
    }

    fn query_error(error: &slug_query_v2::QueryError, invalidated_files: usize) -> Self {
        Self {
            exit_code: error.exit_code,
            stdout: String::new(),
            stderr: query_error_json(error, invalidated_files).into_bytes(),
            invalidated_files,
        }
    }
}

mod reapi;
pub use reapi::ReapiBuildOutcome;
pub use reapi::run_reapi_executable;
mod server;

pub use server::AqueryRequest;
pub use server::BuildRequest;
pub use server::BuildResponse;
pub use server::BzlmodRequestInputs;
pub use server::CqueryOutput;
pub use server::CqueryRequest;
pub use server::DaemonRequest;
pub use server::DaemonResponse;
#[cfg(target_os = "linux")]
pub use server::ManagedDaemonConnection;
#[cfg(target_os = "linux")]
pub use server::ManagedStartupProfile;
#[cfg(target_os = "linux")]
pub use server::ManagedWorkspace;
pub use server::QueryRequest;
pub use server::RUN_ENVIRONMENT_TO_CLEAR;
pub use server::RemoteRequest;
pub use server::RepositoryEnvironmentRequestInputs;
pub use server::RepositoryEnvironmentWireEntry;
pub use server::RunLaunchPlan;
pub use server::pid_path;
pub use server::send_aquery_request;
pub use server::send_build_request;
pub use server::send_cquery_request;
pub use server::send_query_request;
pub use server::send_run_request;
pub use server::send_shutdown;
pub use server::serve;
#[cfg(target_os = "linux")]
pub use server::serve_managed_listener;
pub use server::socket_path;

#[cfg(test)]
mod tests;
