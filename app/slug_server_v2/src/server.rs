/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file or the Apache-License, Version 2.0 found in the
 * LICENSE-APACHE file in the root directory of this source tree. You may
 * select, at your option, one of the above-listed licenses.
 */

//! Unix-socket server for the slug daemon. The CLI connects, sends a JSON
//! build request, and receives a JSON build response. The daemon process
//! persists across requests so DICE state survives between builds.

use std::fmt;
use std::io::Write;
use std::os::unix::net::UnixListener;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use serde::Deserialize;
use serde::Serialize;
use slug_bzlmod_v2::BzlmodCommandPolicyKey;
use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
use slug_bzlmod_v2::LockfileMode;
use slug_bzlmod_v2::RepositoryEnvironmentEntry;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_bzlmod_v2::YankedVersionPolicy;
use slug_configuration_v2::CommandConfigurationOverlay;
use slug_identity_v2::TargetPattern;
use slug_query_v2::AqueryMnemonicFilter;
use slug_query_v2::AqueryScope;
use slug_reapi_v2::RemoteConfig;

use crate::Daemon;

/// A build request sent by the CLI client over the socket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildRequest {
    pub targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub distdirs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_cache: Option<String>,
    #[serde(default)]
    pub configuration_overlay: CommandConfigurationOverlay,
    #[serde(default)]
    pub remote: RemoteRequest,
    #[serde(default)]
    pub bzlmod: BzlmodRequestInputs,
    #[serde(default)]
    pub repository_environment: RepositoryEnvironmentRequestInputs,
}

/// Lossless remote policy on the local command protocol.
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RemoteRequest {
    pub executor: Option<String>,
    pub cache: Option<String>,
    pub instance_name: Option<String>,
    pub headers: std::collections::BTreeMap<String, String>,
    pub timeout_seconds: Option<u64>,
    pub retry_attempts: Option<u32>,
    pub default_exec_properties: std::collections::BTreeMap<String, String>,
}

impl std::fmt::Debug for RemoteRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteRequest")
            .field("executor", &self.executor)
            .field("cache", &self.cache)
            .field("instance_name", &self.instance_name)
            .field("headers", &"<redacted>")
            .field("timeout_seconds", &self.timeout_seconds)
            .field("retry_attempts", &self.retry_attempts)
            .field("default_exec_properties", &self.default_exec_properties)
            .finish()
    }
}

impl From<&RemoteConfig> for RemoteRequest {
    fn from(config: &RemoteConfig) -> Self {
        Self {
            executor: config.executor.clone(),
            cache: config.cache.clone(),
            instance_name: config.instance_name.clone(),
            headers: config.headers.clone(),
            timeout_seconds: config.timeout_seconds,
            retry_attempts: config.retry_attempts,
            default_exec_properties: config.default_exec_properties.clone(),
        }
    }
}

impl RemoteRequest {
    pub fn to_config(&self) -> RemoteConfig {
        RemoteConfig {
            executor: self.executor.clone(),
            cache: self.cache.clone(),
            instance_name: self.instance_name.clone(),
            headers: self.headers.clone(),
            timeout_seconds: self.timeout_seconds,
            retry_attempts: self.retry_attempts,
            default_exec_properties: self.default_exec_properties.clone(),
        }
    }
}

/// A loading query request sent over the same daemon protocol.
#[derive(Debug, Serialize, Deserialize)]
pub struct QueryRequest {
    pub expression: String,
    pub order_output: String,
    #[serde(default = "default_query_output")]
    pub output: String,
    #[serde(default = "default_graph_factored")]
    pub graph_factored: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub slug_graph_receipt: bool,
    #[serde(default)]
    pub strict_test_suite: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub distdirs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_cache: Option<String>,
    #[serde(default)]
    pub bzlmod: BzlmodRequestInputs,
    #[serde(default)]
    pub repository_environment: RepositoryEnvironmentRequestInputs,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AqueryRequest {
    pub expression: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_file_write_contents: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub slug_graph_receipt: bool,
    #[serde(default, skip_serializing_if = "CommandConfigurationOverlay::is_empty")]
    pub configuration_overlay: CommandConfigurationOverlay,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub distdirs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_cache: Option<String>,
    #[serde(default)]
    pub bzlmod: BzlmodRequestInputs,
    #[serde(default)]
    pub repository_environment: RepositoryEnvironmentRequestInputs,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CqueryRequest {
    pub expression: String,
    #[serde(default = "default_true")]
    pub include_implicit: bool,
    #[serde(default = "default_true")]
    pub include_tool: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub slug_graph_receipt: bool,
    pub output: CqueryOutput,
    #[serde(default)]
    pub configuration_overlay: CommandConfigurationOverlay,
    #[serde(default)]
    pub bzlmod: BzlmodRequestInputs,
    #[serde(default)]
    pub repository_environment: RepositoryEnvironmentRequestInputs,
    #[serde(default)]
    pub distdirs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_cache: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryEnvironmentWireEntry {
    pub name: String,
    pub value: String,
}

impl fmt::Debug for RepositoryEnvironmentWireEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepositoryEnvironmentWireEntry")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryEnvironmentRequestInputs {
    pub entries: Vec<RepositoryEnvironmentWireEntry>,
}

impl fmt::Debug for RepositoryEnvironmentRequestInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepositoryEnvironmentRequestInputs")
            .field("entries", &self.entries)
            .finish()
    }
}

impl RepositoryEnvironmentRequestInputs {
    pub fn from_normalized(snapshot: &RepositoryEnvironmentSnapshot) -> Self {
        Self {
            entries: snapshot
                .iter()
                .map(|entry| RepositoryEnvironmentWireEntry {
                    name: entry.name().to_owned(),
                    value: entry.value().to_string(),
                })
                .collect(),
        }
    }

    fn normalize(&self) -> Result<RepositoryEnvironmentSnapshot, String> {
        RepositoryEnvironmentSnapshot::from_canonical(std::sync::Arc::from(
            self.entries
                .iter()
                .map(|entry| {
                    RepositoryEnvironmentEntry::new(
                        entry.name.clone(),
                        std::sync::Arc::<str>::from(entry.value.as_str()),
                    )
                })
                .collect::<Vec<_>>(),
        ))
        .map_err(|error| error.to_string())
    }
}

/// The complete daemon-wire output surface admitted by configured query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CqueryOutput {
    Label,
    LabelKind,
    StarlarkLabel,
    StarlarkFile { name: String, source: String },
    Graph,
}

/// Stable primitive wire representation for one bzlmod request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BzlmodRequestInputs {
    #[serde(default)]
    pub command_allow_yanked_versions: Option<String>,
    #[serde(default)]
    pub ignore_dev_dependency: bool,
    #[serde(default)]
    pub command_module_overrides: Vec<(String, String)>,
    #[serde(default)]
    pub environment_allow_yanked_versions: Option<String>,
    #[serde(default = "default_lockfile_mode")]
    pub lockfile_mode: String,
    #[serde(default)]
    pub registry_urls: Vec<String>,
}

impl Default for BzlmodRequestInputs {
    fn default() -> Self {
        Self {
            command_allow_yanked_versions: None,
            ignore_dev_dependency: false,
            command_module_overrides: Vec::new(),
            environment_allow_yanked_versions: None,
            lockfile_mode: default_lockfile_mode(),
            registry_urls: Vec::new(),
        }
    }
}

impl BzlmodRequestInputs {
    pub fn from_normalized(
        command: &BzlmodCommandPolicyKey,
        environment: &BzlmodEnvironmentPolicyKey,
        mode: &LockfileMode,
    ) -> Self {
        Self {
            command_allow_yanked_versions: canonical_yanked_policy(
                command.yanked_versions_policy(),
            ),
            ignore_dev_dependency: command.ignore_dev_dependency(),
            command_module_overrides: command
                .module_overrides()
                .map(|(name, path)| (name.to_owned(), path.display().to_string()))
                .collect(),
            environment_allow_yanked_versions: canonical_yanked_policy(
                environment.yanked_versions_policy(),
            ),
            lockfile_mode: mode.as_str().to_owned(),
            registry_urls: Vec::new(),
        }
    }

    pub fn from_normalized_with_registry_urls(
        command: &BzlmodCommandPolicyKey,
        environment: &BzlmodEnvironmentPolicyKey,
        mode: &LockfileMode,
        registry_urls: &[String],
    ) -> Self {
        let mut inputs = Self::from_normalized(command, environment, mode);
        inputs.registry_urls = registry_urls.to_vec();
        inputs
    }

    fn normalize(
        &self,
    ) -> Result<
        (
            BzlmodCommandPolicyKey,
            BzlmodEnvironmentPolicyKey,
            LockfileMode,
            Vec<String>,
        ),
        String,
    > {
        Ok((
            BzlmodCommandPolicyKey::from_normalized_module_overrides(
                self.command_allow_yanked_versions.as_deref(),
                self.ignore_dev_dependency,
                self.command_module_overrides.clone(),
            )?,
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(
                self.environment_allow_yanked_versions.as_deref(),
            )?,
            LockfileMode::from_bazel_flag_value(&self.lockfile_mode)?,
            self.registry_urls.clone(),
        ))
    }
}

fn canonical_yanked_policy(policy: &YankedVersionPolicy) -> Option<String> {
    match policy {
        YankedVersionPolicy::Reject => None,
        YankedVersionPolicy::AllowAll => Some("all".to_owned()),
        YankedVersionPolicy::AllowList(allowed) => Some(
            allowed
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(","),
        ),
    }
}

fn default_lockfile_mode() -> String {
    "update".to_owned()
}

fn default_query_output() -> String {
    "text".to_owned()
}

const fn default_graph_factored() -> bool {
    true
}

const fn default_true() -> bool {
    true
}

pub const RUN_ENVIRONMENT_TO_CLEAR: [&str; 5] = [
    "JAVA_RUNFILES",
    "RUNFILES_DIR",
    "RUNFILES_MANIFEST_FILE",
    "RUNFILES_MANIFEST_ONLY",
    "TEST_SRCDIR",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLaunchPlan {
    pub executable_path: String,
    pub working_directory: String,
    pub environment_to_clear: Vec<String>,
}

/// Tagged command request. The envelope is deliberately small; query syntax
/// remains raw until the retained runtime parses it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "snake_case")]
pub enum DaemonRequest {
    Build(BuildRequest),
    Run(BuildRequest),
    Query(QueryRequest),
    Aquery(AqueryRequest),
    Cquery(CqueryRequest),
}

/// Common response envelope for all daemon commands.
#[derive(Debug, Serialize, Deserialize)]
pub struct DaemonResponse {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: Vec<u8>,
    pub invalidated_files: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_launch_plan: Option<RunLaunchPlan>,
}

pub type BuildResponse = DaemonResponse;

#[cfg(test)]
mod formatter_input_tests;
mod frame;
mod request_decode;
use request_decode::RequestDecodeError;
use request_decode::decode_request;
#[cfg(target_os = "linux")]
mod managed_workspace;
#[cfg(target_os = "linux")]
pub use managed_workspace::ManagedDaemonConnection;
#[cfg(target_os = "linux")]
pub use managed_workspace::ManagedStartupProfile;
#[cfg(target_os = "linux")]
pub use managed_workspace::ManagedWorkspace;

/// Run the daemon server on the given Unix socket path. Blocks until a
/// `shutdown` request is received or the process is killed.
pub fn serve(socket_path: impl AsRef<Path>, workspace: impl AsRef<Path>) -> anyhow::Result<()> {
    let daemon = Daemon::new(workspace)?;
    serve_daemon(socket_path.as_ref(), daemon)
}

fn serve_daemon(socket_path: &Path, daemon: Daemon) -> anyhow::Result<()> {
    let _ = std::fs::remove_file(socket_path);
    let listener = UnixListener::bind(socket_path)
        .with_context(|| format!("binding daemon socket {}", socket_path.display()))?;
    serve_listener(
        listener,
        socket_path,
        daemon,
        #[cfg(target_os = "linux")]
        None,
    )
}

/// Serve a listener published by its generation owner, which retires its path.
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub fn serve_managed_listener(
    listener: UnixListener,
    socket_path: &Path,
    runtime: slug_core_v2::runtime::WorkspaceRuntime,
    workspace: ManagedWorkspace,
) -> anyhow::Result<()> {
    workspace.require_runtime_workspace(runtime.workspace())?;
    let daemon = Daemon::from_runtime(
        runtime,
        workspace.native_support_worker().cloned(),
        #[cfg(test)]
        None,
    );
    serve_listener(listener, socket_path, daemon, Some(&workspace))
}

fn serve_listener(
    listener: UnixListener,
    socket_path: &Path,
    mut daemon: Daemon,
    #[cfg(target_os = "linux")] binding: Option<&ManagedWorkspace>,
) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    let unlink_on_shutdown = binding.is_none();
    #[cfg(not(target_os = "linux"))]
    let unlink_on_shutdown = true;
    eprintln!(
        "{{\"daemon\":\"started\",\"socket\":\"{}\"}}",
        socket_path.display()
    );
    for stream in listener.incoming() {
        let mut stream = stream.context("accepting daemon connection")?;
        #[cfg(target_os = "linux")]
        let line = if let Some(workspace) = binding {
            match workspace.admit(&mut stream) {
                Ok(managed_workspace::Ingress::Shutdown) => {
                    eprintln!("{{\"daemon\":\"shutdown\"}}");
                    return Ok(());
                }
                Ok(managed_workspace::Ingress::Request(deadline)) => {
                    managed_workspace::read_request(&mut stream, deadline)
                }
                Ok(managed_workspace::Ingress::Closed) | Err(_) => continue,
            }
        } else {
            read_line(&mut stream)
        };
        #[cfg(not(target_os = "linux"))]
        let line = read_line(&mut stream);
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                eprintln!("{{\"daemon\":\"read_error\",\"message\":\"{error}\"}}");
                continue;
            }
        };
        if line == "shutdown" {
            if unlink_on_shutdown {
                let _ = std::fs::remove_file(socket_path);
            }
            eprintln!("{{\"daemon\":\"shutdown\"}}");
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        let response = binding
            .and_then(ManagedWorkspace::stale_response)
            .unwrap_or_else(|| handle_request(&mut daemon, &line));
        #[cfg(not(target_os = "linux"))]
        let response = handle_request(&mut daemon, &line);
        let Ok(json) = frame::response(&response, frame::MAX_FRAME_BYTES) else {
            continue;
        };
        if stream.write_all(&json).is_err() {
            // Client disconnected; the single-frame connection is retired.
        }
    }
    Ok(())
}

pub(crate) fn handle_request(daemon: &mut Daemon, request_json: &str) -> DaemonResponse {
    let request = match decode_request(request_json) {
        Ok(req) => req,
        Err(RequestDecodeError::FormatterInput(message)) => {
            let result = crate::cquery_error_result(message, 0);
            return DaemonResponse {
                exit_code: result.exit_code,
                stdout: result.stdout,
                stderr: result.stderr,
                invalidated_files: result.invalidated_files,
                run_launch_plan: None,
            };
        }
        Err(RequestDecodeError::Malformed) => {
            return DaemonResponse {
                exit_code: 2,
                stdout: String::new(),
                stderr:
                    "{\"error\":\"daemon_parse_error\",\"message\":\"malformed daemon request\"}\n"
                        .to_owned()
                        .into_bytes(),
                invalidated_files: 0,
                run_launch_plan: None,
            };
        }
    };
    match request {
        DaemonRequest::Build(request) => {
            if request.targets.is_empty() {
                return build_request_error("build requires at least one target");
            }
            let targets = match request
                .targets
                .iter()
                .map(|target| TargetPattern::parse(target))
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(targets) => targets,
                Err(error) => return build_request_error(&error.to_string()),
            };
            let (command_policy, environment_policy, lockfile_mode, registry_urls) =
                match request.bzlmod.normalize() {
                    Ok(inputs) => inputs,
                    Err(error) => return malformed_bzlmod_response(error),
                };
            let repository_environment = match request.repository_environment.normalize() {
                Ok(inputs) => inputs,
                Err(error) => return malformed_repository_environment_response(error),
            };
            let archive_distdirs =
                match slug_core_v2::runtime::ArchiveDistdirPolicy::from_request_with_cache(
                    daemon.workspace(),
                    &request.distdirs,
                    request.repository_cache.as_deref(),
                ) {
                    Ok(policy) => policy,
                    Err(error) => return build_request_error(&error),
                };
            let remote = build_remote_config(&request);
            let result = daemon.build_with_repository_environment_and_distdirs(
                &targets,
                &remote,
                &[],
                command_policy,
                environment_policy,
                lockfile_mode,
                registry_urls,
                repository_environment,
                request.configuration_overlay.clone(),
                archive_distdirs,
            );
            DaemonResponse {
                exit_code: result.exit_code,
                stdout: result.stdout,
                stderr: result.stderr,
                invalidated_files: result.invalidated_files,
                run_launch_plan: None,
            }
        }
        DaemonRequest::Run(request) => {
            let (command_policy, environment_policy, lockfile_mode, registry_urls) =
                match request.bzlmod.normalize() {
                    Ok(inputs) => inputs,
                    Err(error) => return malformed_bzlmod_response(error),
                };
            let repository_environment = match request.repository_environment.normalize() {
                Ok(inputs) => inputs,
                Err(error) => return malformed_repository_environment_response(error),
            };
            let [target] = request.targets.as_slice() else {
                return run_request_error("run requires exactly one target");
            };
            let target = match TargetPattern::parse(target) {
                Ok(TargetPattern::Single(label)) if label.repo().is_root() => {
                    TargetPattern::Single(label)
                }
                _ => return run_request_error("run requires one main-repository target"),
            };
            if !request.configuration_overlay.is_empty() {
                return run_request_error("run command configuration is unsupported");
            }
            if !request.distdirs.is_empty() {
                return run_request_error("run does not support --distdir");
            }
            if request
                .repository_cache
                .as_ref()
                .is_some_and(|path| !path.is_empty())
            {
                return run_request_error("run does not support --repository_cache");
            }
            let remote = build_remote_config(&request);
            let (result, executable) = daemon.run_with_repository_environment(
                &[target],
                &remote,
                command_policy,
                environment_policy,
                lockfile_mode,
                registry_urls,
                repository_environment,
            );
            let run_launch_plan = executable.map(|path| RunLaunchPlan {
                executable_path: path.display().to_string(),
                working_directory: daemon.workspace().display().to_string(),
                environment_to_clear: RUN_ENVIRONMENT_TO_CLEAR
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect(),
            });
            if result.exit_code == 0 && run_launch_plan.is_none() {
                return run_request_error("successful run build omitted launch authorization");
            }
            DaemonResponse {
                exit_code: result.exit_code,
                stdout: result.stdout,
                stderr: result.stderr,
                invalidated_files: result.invalidated_files,
                run_launch_plan,
            }
        }
        DaemonRequest::Query(request) => {
            let (command_policy, environment_policy, lockfile_mode, registry_urls) =
                match request.bzlmod.normalize() {
                    Ok(inputs) => inputs,
                    Err(error) => return malformed_bzlmod_response(error),
                };
            let repository_environment = match request.repository_environment.normalize() {
                Ok(inputs) => inputs,
                Err(error) => return malformed_repository_environment_response(error),
            };
            let order = match slug_query_v2::QueryOrder::parse(&request.order_output) {
                Ok(order) => order,
                Err(error) => {
                    return DaemonResponse {
                        exit_code: error.exit_code,
                        stdout: String::new(),
                        stderr: format!("{{\"error\":\"query_error\",\"message\":\"{}\"}}", error)
                            .into_bytes(),
                        invalidated_files: 0,
                        run_launch_plan: None,
                    };
                }
            };
            let result = daemon.query_with_repository_environment_and_distdirs(
                &request.expression,
                order,
                &request.output,
                request.graph_factored,
                request.slug_graph_receipt,
                slug_query_v2::QueryPolicy {
                    strict_test_suite: request.strict_test_suite,
                },
                command_policy,
                environment_policy,
                lockfile_mode,
                registry_urls,
                repository_environment,
                &request.distdirs,
                request.repository_cache.as_deref(),
            );
            DaemonResponse {
                exit_code: result.exit_code,
                stdout: result.stdout,
                stderr: result.stderr,
                invalidated_files: result.invalidated_files,
                run_launch_plan: None,
            }
        }
        DaemonRequest::Aquery(request) => {
            let (command_policy, environment_policy, lockfile_mode, registry_urls) =
                match request.bzlmod.normalize() {
                    Ok(inputs) => inputs,
                    Err(error) => return malformed_bzlmod_response(error),
                };
            let repository_environment = match request.repository_environment.normalize() {
                Ok(inputs) => inputs,
                Err(error) => return malformed_repository_environment_response(error),
            };
            let (target, scope, mnemonic_filter) =
                match validate_aquery_expression(&request.expression) {
                    Ok(validated) => validated,
                    Err(error) => {
                        return DaemonResponse {
                            exit_code: 2,
                            stdout: String::new(),
                            stderr: format!(
                                "{{\"error\":\"aquery_request_error\",\"message\":\"{}\"}}",
                                slug_core_v2::error::json_escape(&error)
                            )
                            .into_bytes(),
                            invalidated_files: 0,
                            run_launch_plan: None,
                        };
                    }
                };
            let result = daemon.aquery_with_selection_and_distdirs(
                &target,
                scope,
                slug_core_v2::runtime::AqueryTextOptions {
                    mnemonic_filter: mnemonic_filter.as_ref(),
                    include_file_write_contents: request.include_file_write_contents,
                },
                command_policy,
                environment_policy,
                lockfile_mode,
                registry_urls,
                repository_environment,
                request.configuration_overlay,
                &request.distdirs,
                request.repository_cache.as_deref(),
                request.slug_graph_receipt,
            );
            DaemonResponse {
                exit_code: result.exit_code,
                stdout: result.stdout,
                stderr: result.stderr,
                invalidated_files: result.invalidated_files,
                run_launch_plan: None,
            }
        }
        DaemonRequest::Cquery(request) => {
            let (command_policy, environment_policy, lockfile_mode, registry_urls) =
                match request.bzlmod.normalize() {
                    Ok(inputs) => inputs,
                    Err(error) => return malformed_bzlmod_response(error),
                };
            let repository_environment = match request.repository_environment.normalize() {
                Ok(inputs) => inputs,
                Err(error) => return malformed_repository_environment_response(error),
            };
            if let Err(error) = validate_cquery_expression(
                &request.expression,
                request.include_implicit,
                &request.output,
                request.slug_graph_receipt,
            ) {
                return DaemonResponse {
                    exit_code: 2,
                    stdout: String::new(),
                    stderr: format!(
                        "{{\"error\":\"cquery_request_error\",\"message\":\"{}\"}}",
                        slug_core_v2::error::json_escape(&error)
                    )
                    .into_bytes(),
                    invalidated_files: 0,
                    run_launch_plan: None,
                };
            }
            let result = daemon.cquery_with_receipt_option(
                &request.expression,
                request.include_implicit,
                request.include_tool,
                request.output,
                command_policy,
                environment_policy,
                lockfile_mode,
                registry_urls,
                repository_environment,
                request.configuration_overlay.clone(),
                &request.distdirs,
                request.repository_cache.as_deref(),
                request.slug_graph_receipt,
            );
            DaemonResponse {
                exit_code: result.exit_code,
                stdout: result.stdout,
                stderr: result.stderr,
                invalidated_files: result.invalidated_files,
                run_launch_plan: None,
            }
        }
    }
}

fn validate_aquery_expression(
    expression: &str,
) -> Result<(TargetPattern, AqueryScope, Option<AqueryMnemonicFilter>), String> {
    let expression =
        slug_query_v2::QueryExpression::parse(expression).map_err(|error| error.to_string())?;
    let spec =
        slug_query_v2::aquery_expression_spec(&expression).map_err(|error| error.to_string())?;
    let target = TargetPattern::parse(spec.target())?;
    if !matches!(
        &target,
        TargetPattern::Single(label) if label.repo().is_root()
    ) {
        return Err("aquery accepts only a main-repository literal target label".to_owned());
    }
    let mnemonic_filter = spec
        .compile_mnemonic_filter()
        .map_err(|error| error.to_string())?;
    Ok((target, spec.scope(), mnemonic_filter))
}
fn validate_cquery_expression(
    expression: &str,
    include_implicit: bool,
    output: &CqueryOutput,
    slug_graph_receipt: bool,
) -> Result<(), String> {
    if slug_graph_receipt && !matches!(output, CqueryOutput::Graph) {
        return Err("--slug_graph_receipt requires --output=graph".to_owned());
    }
    let expression =
        slug_query_v2::QueryExpression::parse(expression).map_err(|error| error.to_string())?;
    slug_query_v2::validate_cquery_query(&expression).map_err(|error| error.to_string())?;
    if expression.cquery_preactivation_deps_spec().is_some() && include_implicit {
        return Err("deps() requires --noimplicit_deps in this cquery".to_owned());
    }
    if matches!(output, CqueryOutput::Graph) {
        let Some(_) = expression.cquery_preactivation_deps_spec() else {
            return Err("graph output requires a top-level deps() cquery expression".to_owned());
        };
        if include_implicit {
            return Err("graph output requires --noimplicit_deps".to_owned());
        }
    }
    for literal in slug_query_v2::cquery_literals(&expression)
        .into_iter()
        .chain(expression.cquery_rdeps_seed())
    {
        let target = TargetPattern::parse(literal)?;
        if !matches!(target, TargetPattern::Single(ref label) if label.repo().is_root()) {
            return Err("cquery accepts only root literal target labels".to_owned());
        }
    }
    Ok(())
}

fn run_request_error(message: &str) -> DaemonResponse {
    DaemonResponse {
        exit_code: 2,
        stdout: String::new(),
        stderr: format!(
            "{{\"error\":\"run_request_error\",\"message\":\"{}\"}}",
            slug_core_v2::error::json_escape(message),
        )
        .into_bytes(),
        invalidated_files: 0,
        run_launch_plan: None,
    }
}

fn build_request_error(message: &str) -> DaemonResponse {
    DaemonResponse {
        exit_code: 2,
        stdout: String::new(),
        stderr: super::build_error_json("build_request_error", message, 0).into_bytes(),
        invalidated_files: 0,
        run_launch_plan: None,
    }
}

fn malformed_bzlmod_response(error: String) -> DaemonResponse {
    DaemonResponse {
        exit_code: 2,
        stdout: String::new(),
        stderr: format!(
            "{{\"error\":\"bzlmod_request_error\",\"message\":\"{}\"}}",
            slug_core_v2::error::json_escape(&error)
        )
        .into_bytes(),
        invalidated_files: 0,
        run_launch_plan: None,
    }
}

fn malformed_repository_environment_response(error: String) -> DaemonResponse {
    DaemonResponse {
        exit_code: 2,
        stdout: String::new(),
        stderr: format!(
            "{{\"error\":\"repository_environment_request_error\",\"message\":\"{}\"}}",
            slug_core_v2::error::json_escape(&error)
        )
        .into_bytes(),
        invalidated_files: 0,
        run_launch_plan: None,
    }
}

fn build_remote_config(request: &BuildRequest) -> RemoteConfig {
    request.remote.to_config()
}

fn read_line(stream: &mut UnixStream) -> anyhow::Result<String> {
    frame::read_line(stream, frame::MAX_FRAME_BYTES)
}

/// Send a build request to a running daemon and return the response.
pub fn send_build_request(
    socket_path: &Path,
    request: &BuildRequest,
) -> anyhow::Result<BuildResponse> {
    let mut stream = UnixStream::connect(socket_path)
        .with_context(|| format!("connecting to daemon socket {}", socket_path.display()))?;
    let json = frame::encode(
        &DaemonRequest::Build(request.clone()),
        frame::MAX_FRAME_BYTES,
    )
    .context("serializing build request for daemon")?;
    stream
        .write_all(&json)
        .context("sending build request to daemon")?;
    let line = read_line(&mut stream)?;
    decode_response(&line, "build", false)
}
pub fn send_run_request(
    socket_path: &Path,
    request: &BuildRequest,
) -> anyhow::Result<DaemonResponse> {
    let mut stream = UnixStream::connect(socket_path)
        .with_context(|| format!("connecting to daemon socket {}", socket_path.display()))?;
    let json = frame::encode(&DaemonRequest::Run(request.clone()), frame::MAX_FRAME_BYTES)
        .context("serializing run request for daemon")?;
    stream
        .write_all(&json)
        .context("sending run request to daemon")?;
    let line = read_line(&mut stream)?;
    decode_response(&line, "run", true)
}

/// Send a raw query request to a running daemon.
pub fn send_query_request(
    socket_path: &Path,
    request: &QueryRequest,
) -> anyhow::Result<DaemonResponse> {
    let mut stream = UnixStream::connect(socket_path)
        .with_context(|| format!("connecting to daemon socket {}", socket_path.display()))?;
    let json = frame::encode(
        &DaemonRequest::Query(QueryRequest {
            expression: request.expression.clone(),
            order_output: request.order_output.clone(),
            output: request.output.clone(),
            graph_factored: request.graph_factored,
            slug_graph_receipt: request.slug_graph_receipt,
            strict_test_suite: request.strict_test_suite,
            distdirs: request.distdirs.clone(),
            repository_cache: request.repository_cache.clone(),
            bzlmod: request.bzlmod.clone(),
            repository_environment: request.repository_environment.clone(),
        }),
        frame::MAX_FRAME_BYTES,
    )
    .context("serializing query request for daemon")?;
    stream
        .write_all(&json)
        .context("sending query request to daemon")?;
    let line = read_line(&mut stream)?;
    decode_response(&line, "query", false)
}

pub fn send_aquery_request(
    socket_path: &Path,
    request: &AqueryRequest,
) -> anyhow::Result<DaemonResponse> {
    let mut stream = UnixStream::connect(socket_path)
        .with_context(|| format!("connecting to daemon socket {}", socket_path.display()))?;
    let json = frame::encode(
        &DaemonRequest::Aquery(AqueryRequest {
            expression: request.expression.clone(),
            include_file_write_contents: request.include_file_write_contents,
            slug_graph_receipt: request.slug_graph_receipt,
            configuration_overlay: request.configuration_overlay.clone(),
            distdirs: request.distdirs.clone(),
            repository_cache: request.repository_cache.clone(),
            bzlmod: request.bzlmod.clone(),
            repository_environment: request.repository_environment.clone(),
        }),
        frame::MAX_FRAME_BYTES,
    )
    .context("serializing aquery request for daemon")?;
    stream
        .write_all(&json)
        .context("sending aquery request to daemon")?;
    let line = read_line(&mut stream)?;
    decode_response(&line, "aquery", false)
}

pub fn send_cquery_request(
    socket_path: &Path,
    request: &CqueryRequest,
) -> anyhow::Result<DaemonResponse> {
    let mut stream = UnixStream::connect(socket_path)
        .with_context(|| format!("connecting to daemon socket {}", socket_path.display()))?;
    let json = frame::encode(
        &DaemonRequest::Cquery(CqueryRequest {
            expression: request.expression.clone(),
            include_implicit: request.include_implicit,
            include_tool: request.include_tool,
            slug_graph_receipt: request.slug_graph_receipt,
            output: request.output.clone(),
            configuration_overlay: request.configuration_overlay.clone(),
            distdirs: request.distdirs.clone(),
            repository_cache: request.repository_cache.clone(),
            bzlmod: request.bzlmod.clone(),
            repository_environment: request.repository_environment.clone(),
        }),
        frame::MAX_FRAME_BYTES,
    )
    .context("serializing cquery request for daemon")?;
    stream
        .write_all(&json)
        .context("sending cquery request to daemon")?;
    let line = read_line(&mut stream)?;
    decode_response(&line, "cquery", false)
}

pub(crate) fn decode_response(
    line: &str,
    command: &str,
    allow_run_plan: bool,
) -> anyhow::Result<DaemonResponse> {
    let response: DaemonResponse = serde_json::from_str(line)
        .with_context(|| format!("deserializing daemon {command} response"))?;
    if !allow_run_plan && response.run_launch_plan.is_some() {
        anyhow::bail!("daemon {command} response included run launch authorization");
    }
    Ok(response)
}

/// Send a shutdown command to a running daemon.
pub fn send_shutdown(socket_path: &Path) -> anyhow::Result<()> {
    let mut stream = UnixStream::connect(socket_path)
        .with_context(|| format!("connecting to daemon socket {}", socket_path.display()))?;
    write!(stream, "shutdown\n").context("sending shutdown to daemon")?;
    Ok(())
}

/// The canonical socket path for a given output base directory.
pub fn socket_path(output_base: &Path) -> PathBuf {
    output_base.join("slugd.sock")
}

/// The canonical PID file path for a given output base directory.
pub fn pid_path(output_base: &Path) -> PathBuf {
    output_base.join("slugd.pid")
}
