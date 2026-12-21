/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::num::NonZeroI32;
use std::path::Path;

use prost::Message;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ActionSpec;
use slug_core_v2::runtime::CompletedActionFailure;
use slug_core_v2::runtime::ResolvedFileWriteSemanticView;
use slug_reapi_cache_v2::CacheClient;
use slug_reapi_cache_v2::CacheError;
use slug_reapi_cache_v2::TransferPolicy;

use crate::action_cache::ActionResult;
use crate::action_cache::ArtifactSymlinkExpectation;
use crate::action_cache::validate_artifact_symlink_result;
use crate::cas::GeneratedOutput;
use crate::command::ReapiActionIdentity;
use crate::command::ReapiCommand;
use crate::command::digest_to_proto;
use crate::config::RemoteConfig;
use crate::digest::ReapiDigest;
use crate::evidence::ExecutionEvidence;
use crate::input_tree::InputTreeEntryKind;
use crate::input_tree::ReapiBlob;
use crate::input_tree::ReapiInputTree;
use crate::proto;

const FILE_WRITE_CONTENT_PATH: &str = "__slug_filewrite__/content";
const FILE_WRITE_RESERVED_SEGMENT: &str = "__slug_filewrite__";

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct FileWriteReapiPlan {
    command: ReapiCommand,
    input_tree: ReapiInputTree,
    identity: ReapiActionIdentity,
}

impl FileWriteReapiPlan {
    pub fn from_resolved(
        view: &ResolvedFileWriteSemanticView<'_>,
        remote_defaults: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let selected_properties = view
            .platform_fact()
            .exec_properties
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect::<BTreeMap<_, _>>();
        let platform_properties =
            effective_platform_properties(selected_properties, remote_defaults);
        Self::from_action(view.action().spec(), platform_properties)
    }

    /// The caller must select this action through Core's validated prerequisite plan.
    pub(crate) fn from_chain_action(
        action: &slug_analysis_v2::ConfiguredAction,
        remote_defaults: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let context = action.context();
        if context.execution_platform().is_none() || context.raw_platform_fact().is_none() {
            return Err("FileWrite REAPI plan requires a selected execution platform".into());
        }
        let fact = context
            .platform_fact()
            .ok_or("FileWrite REAPI plan requires platform facts")?;
        let properties = fact
            .exec_properties
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        Self::from_action(
            action,
            effective_platform_properties(properties, remote_defaults),
        )
    }

    fn from_action(
        action: &ActionSpec,
        platform_properties: BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let (content, is_executable) = match action.kind() {
            ActionKind::Write {
                content,
                is_executable,
            } => (content.as_bytes(), *is_executable),
            _ => return Err("FileWrite REAPI plan requires a FileWrite action".to_owned()),
        };
        let [output] = action.outputs() else {
            return Err("FileWrite REAPI plan requires exactly one output".to_owned());
        };
        if output.kind() != ActionOutputKind::File {
            return Err("FileWrite REAPI plan requires one file output".to_owned());
        }
        if output.root_relative_path().split('/').next() == Some(FILE_WRITE_RESERVED_SEGMENT) {
            return Err(format!(
                "FileWrite output uses reserved REAPI input namespace: {}",
                output.path()
            ));
        }
        let input_tree = ReapiInputTree::from_inline_file(
            FILE_WRITE_CONTENT_PATH,
            content,
            InputTreeEntryKind::FileWriteContent,
        )
        .map_err(|error| error.to_string())?;
        let command = ReapiCommand::file_write(output.path(), is_executable, platform_properties);
        let identity = ReapiActionIdentity::new(&command, input_tree.root_digest().clone(), None);
        Ok(Self {
            command,
            input_tree,
            identity,
        })
    }

    pub fn command(&self) -> &ReapiCommand {
        &self.command
    }

    pub fn input_tree(&self) -> &ReapiInputTree {
        &self.input_tree
    }

    pub fn identity(&self) -> &ReapiActionIdentity {
        &self.identity
    }
}

fn effective_platform_properties(
    selected: BTreeMap<String, String>,
    remote_defaults: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    if selected.is_empty() {
        remote_defaults.clone()
    } else {
        selected
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct RemoteExecutionResult {
    pub action_digest: ReapiDigest,
    pub platform_properties: BTreeMap<String, String>,
    pub result: ActionResult,
    pub output_blobs: BTreeMap<String, Vec<u8>>,
    pub evidence: ExecutionEvidence,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum RemoteExecutionError {
    MissingExecutor,
    InputTree(String),
    Command(String),
    Transport(String),
    Protocol(String),
    MissingBlobData {
        digest: ReapiDigest,
    },
    MissingCasBlob {
        digest: ReapiDigest,
        message: String,
    },
    OutputPath {
        path: String,
    },
    OutputDigest {
        path: String,
        expected: ReapiDigest,
        actual: ReapiDigest,
    },
    Io {
        path: String,
        error: String,
    },
}

impl std::fmt::Display for RemoteExecutionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingExecutor => write!(f, "--remote_executor is required for REAPI execution"),
            Self::InputTree(error) => write!(f, "invalid REAPI input tree: {error}"),
            Self::Command(error) => write!(f, "cannot lower action for REAPI: {error}"),
            Self::Transport(error) => write!(f, "REAPI transport error: {error}"),
            Self::Protocol(error) => write!(f, "REAPI protocol error: {error}"),
            Self::MissingBlobData { digest } => {
                write!(
                    f,
                    "REAPI CAS is missing input {digest}, but Slug has no bytes to upload"
                )
            }
            Self::MissingCasBlob { digest, message } => {
                write!(f, "REAPI CAS status 5: missing blob {digest}: {message}")
            }
            Self::OutputPath { path } => write!(f, "unsafe REAPI output path: {path}"),
            Self::OutputDigest {
                path,
                expected,
                actual,
            } => write!(
                f,
                "REAPI output digest mismatch for {path}: expected {expected}, got {actual}"
            ),
            Self::Io { path, error } => write!(f, "cannot materialize {path}: {error}"),
        }
    }
}

impl std::error::Error for RemoteExecutionError {}

pub async fn execute_action(
    config: &RemoteConfig,
    action: &ActionSpec,
) -> Result<RemoteExecutionResult, RemoteExecutionError> {
    let mut command = ReapiCommand::for_execution(action).map_err(RemoteExecutionError::Command)?;
    for (name, value) in &config.default_exec_properties {
        command
            .platform_properties
            .entry(name.clone())
            .or_insert_with(|| value.clone());
    }
    let input_tree = ReapiInputTree::from_action(action)
        .map_err(|error| RemoteExecutionError::InputTree(error.to_string()))?;
    let identity = ReapiActionIdentity::new(
        &command,
        input_tree.root_digest().clone(),
        config.timeout_seconds,
    );
    let inline_output_files = action
        .outputs()
        .iter()
        .filter(|output| output.kind() == ActionOutputKind::File)
        .map(|output| output.path().to_owned())
        .collect();
    execute_prepared(config, command, input_tree, identity, inline_output_files).await
}

pub async fn execute_file_write(
    config: &RemoteConfig,
    view: &ResolvedFileWriteSemanticView<'_>,
) -> Result<RemoteExecutionResult, RemoteExecutionError> {
    let plan = FileWriteReapiPlan::from_resolved(view, &config.default_exec_properties)
        .map_err(RemoteExecutionError::Command)?;
    let inline_output_files = plan.command.output_files.clone();
    execute_prepared(
        config,
        plan.command,
        plan.input_tree,
        plan.identity,
        inline_output_files,
    )
    .await
}

async fn execute_prepared(
    config: &RemoteConfig,
    command: ReapiCommand,
    input_tree: ReapiInputTree,
    identity: ReapiActionIdentity,
    inline_output_files: Vec<String>,
) -> Result<RemoteExecutionResult, RemoteExecutionError> {
    let executor = config
        .executor
        .as_deref()
        .ok_or(RemoteExecutionError::MissingExecutor)?;
    let endpoint = tonic_endpoint(executor)?;
    let owned_blobs = owned_blobs(&command, &identity, &input_tree);

    let endpoint = tonic::transport::Endpoint::from_shared(endpoint)
        .map_err(|error| RemoteExecutionError::Transport(error.to_string()))?;
    let channel = crate::transport::connect(&endpoint)
        .await
        .map_err(|error| RemoteExecutionError::Transport(error.to_string()))?;
    let mut cache = CacheClient::new(
        channel.clone(),
        config.instance_name.clone().unwrap_or_default(),
        TransferPolicy::default(),
    )
    .map_err(cache_error)?;
    cache
        .apply_server_batch_limit()
        .await
        .map_err(cache_error)?;
    let requested = required_digests(&input_tree, &owned_blobs);
    let missing = cache.find_missing(&requested).await.map_err(cache_error)?;

    let blob_by_digest = owned_blobs
        .iter()
        .map(|blob| (blob.digest().clone(), blob))
        .collect::<BTreeMap<_, _>>();
    for digest in &missing {
        if !blob_by_digest.contains_key(digest) {
            return Err(RemoteExecutionError::MissingBlobData {
                digest: digest.clone(),
            });
        }
    }
    let uploads = missing
        .iter()
        .filter_map(|digest| blob_by_digest.get(digest).copied())
        .collect::<Vec<_>>();
    if !uploads.is_empty() {
        cache
            .upload_missing(
                &uploads
                    .iter()
                    .map(|blob| (*blob).clone())
                    .collect::<Vec<_>>(),
            )
            .await
            .map_err(cache_error)?;
    }

    let mut result = execute_staged(
        config,
        &command,
        &identity,
        &cache,
        channel,
        inline_output_files,
        uploads.iter().map(|blob| blob.digest().clone()).collect(),
    )
    .await?;
    // Preserve the existing FileWrite evidence convention. The source operation
    // returns bytes only and must not claim local materialization.
    for output in result.result.output_files() {
        result.evidence = result
            .evidence
            .record_materialized_output(output.digest().clone());
    }
    Ok(result)
}

/// Shared post-staging AC/Execute and verified regular-output path.
pub(crate) async fn execute_staged(
    config: &RemoteConfig,
    command: &ReapiCommand,
    identity: &ReapiActionIdentity,
    cache: &CacheClient,
    channel: tonic::transport::Channel,
    inline_output_files: Vec<String>,
    uploads: Vec<ReapiDigest>,
) -> Result<RemoteExecutionResult, RemoteExecutionError> {
    // Keep the verification state out of the caller's source execution future.
    let StagedExecution::Succeeded(result) = Box::pin(execute_staged_outputs(
        config,
        command,
        identity,
        cache,
        channel,
        inline_output_files,
        uploads,
        StagedOutputMode::RetainBytes,
    ))
    .await?
    else {
        unreachable!("only requested builds accept completed action failures")
    };
    Ok(result)
}

pub(crate) enum StagedExecution {
    Succeeded(RemoteExecutionResult),
    Failed(CompletedActionFailure),
}

/// A hit owns verified outputs. Orphaned output references require a fresh
/// execution even when the executor has access to the same Action Cache.
pub(crate) enum ActionCacheLookup {
    Hit(Box<RemoteExecutionResult>),
    Miss,
    Orphaned,
}

#[derive(Clone, Copy)]
pub(crate) enum OutputExpectation<'a> {
    Declared,
    ArtifactSymlink(&'a ArtifactSymlinkExpectation),
    ExactWorkerFile(&'a ReapiDigest),
    RunfilesSymlinkTree(
        &'a std::sync::Arc<crate::output_tree::native_runfiles::RunfilesSymlinkExpectation>,
    ),
}

pub(crate) struct MetadataExecution<'a> {
    pub(crate) requested: bool,
    pub(crate) action_cache: Option<ActionCacheLookup>,
    pub(crate) output_expectation: OutputExpectation<'a>,
}

enum StagedOutputMode<'a> {
    RetainBytes,
    Metadata(MetadataExecution<'a>),
}

/// The chain keeps verified scalar content in CAS rather than accumulating bytes.
pub(crate) async fn execute_staged_metadata(
    config: &RemoteConfig,
    command: &ReapiCommand,
    identity: &ReapiActionIdentity,
    cache: &CacheClient,
    channel: tonic::transport::Channel,
    uploads: Vec<ReapiDigest>,
    metadata: MetadataExecution<'_>,
) -> Result<StagedExecution, RemoteExecutionError> {
    execute_staged_outputs(
        config,
        command,
        identity,
        cache,
        channel,
        Vec::new(),
        uploads,
        StagedOutputMode::Metadata(metadata),
    )
    .await
}

async fn execute_staged_outputs(
    config: &RemoteConfig,
    command: &ReapiCommand,
    identity: &ReapiActionIdentity,
    cache: &CacheClient,
    channel: tonic::transport::Channel,
    inline_output_files: Vec<String>,
    uploads: Vec<ReapiDigest>,
    output_mode: StagedOutputMode<'_>,
) -> Result<StagedExecution, RemoteExecutionError> {
    let (retain_bytes, requested, action_cache, output_expectation) = match output_mode {
        StagedOutputMode::RetainBytes => (true, false, None, OutputExpectation::Declared),
        StagedOutputMode::Metadata(metadata) => (
            false,
            metadata.requested,
            metadata.action_cache,
            metadata.output_expectation,
        ),
    };
    let lookup = match action_cache {
        Some(lookup) => {
            validate_output_declaration(command, output_expectation)?;
            lookup
        }
        None => {
            lookup_action_cache(
                cache,
                command,
                identity,
                inline_output_files.clone(),
                retain_bytes,
                output_expectation,
            )
            .await?
        }
    };
    let skip_cache_lookup = match lookup {
        ActionCacheLookup::Hit(result) => {
            let mut result = *result;
            match (output_expectation, result.result.artifact_symlink()) {
                (OutputExpectation::Declared, None)
                    if result.result.native_symlink_tree().is_none() => {}
                (OutputExpectation::ArtifactSymlink(expected), Some(link))
                    if result.action_digest == identity.action_digest
                        && result.result.output_files().is_empty()
                        && result.result.output_directories().is_empty()
                        && result.result.native_symlink_tree().is_none()
                        && link.path() == expected.path()
                        && link.target() == expected.target() => {}
                (OutputExpectation::ExactWorkerFile(expected), None)
                    if result.action_digest == identity.action_digest
                        && result.result.output_directories().is_empty()
                        && result.result.native_symlink_tree().is_none() =>
                {
                    validate_exact_worker_file(command, result.result.output_files(), expected)?;
                }
                (OutputExpectation::ExactWorkerFile(_), _) => {
                    return Err(exact_worker_file_error());
                }
                (OutputExpectation::RunfilesSymlinkTree(expected), None)
                    if result.action_digest == identity.action_digest
                        && result.result.output_files().is_empty()
                        && result.result.output_directories().is_empty()
                        && result.result.has_native_symlink_layout(expected) => {}
                (OutputExpectation::RunfilesSymlinkTree(_), _) => {
                    return Err(RemoteExecutionError::Protocol(
                        "cached native SymlinkTree differs from its checked topology".to_owned(),
                    ));
                }
                _ => {
                    return Err(RemoteExecutionError::Protocol(
                        "cached REAPI output does not match the current artifact symlink expectation"
                            .to_owned(),
                    ));
                }
            }
            for blob in uploads {
                result.evidence = result.evidence.record_upload(blob);
            }
            return Ok(StagedExecution::Succeeded(result));
        }
        ActionCacheLookup::Miss => false,
        ActionCacheLookup::Orphaned => true,
    };
    let mut execution = proto::execution_client::ExecutionClient::new(channel);
    let (result, cached_result) = execute_through_server(
        &mut execution,
        config,
        identity,
        inline_output_files,
        skip_cache_lookup,
    )
    .await?;
    if skip_cache_lookup && cached_result {
        return Err(RemoteExecutionError::Protocol(
            "Execute returned a cached result after a cache bypass".to_owned(),
        ));
    }
    if let Some(exit_code) = NonZeroI32::new(result.exit_code) {
        if requested {
            return requested_action_failure(result, exit_code, cached_result, cache)
                .await
                .map(StagedExecution::Failed);
        }
        return Err(RemoteExecutionError::Protocol(format!(
            "remote action exited {}: {}",
            result.exit_code,
            String::from_utf8_lossy(&result.stderr_raw)
        )));
    }
    let verified =
        verify_action_outputs(cache, command, &result, retain_bytes, output_expectation).await?;
    Ok(StagedExecution::Succeeded(verified.finish(
        identity,
        command,
        cached_result,
        uploads,
    )))
}

pub(crate) async fn lookup_action_cache(
    cache: &CacheClient,
    command: &ReapiCommand,
    identity: &ReapiActionIdentity,
    inline_output_files: Vec<String>,
    retain_bytes: bool,
    output_expectation: OutputExpectation<'_>,
) -> Result<ActionCacheLookup, RemoteExecutionError> {
    validate_output_declaration(command, output_expectation)?;
    let Some(result) = cache
        .get_action_result(&identity.action_digest, inline_output_files)
        .await
        .map_err(cache_error)?
    else {
        return Ok(ActionCacheLookup::Miss);
    };
    if result.exit_code != 0 {
        return Err(RemoteExecutionError::Protocol(
            "cached REAPI ActionResult has a nonzero exit code".to_owned(),
        ));
    }
    match verify_action_outputs(cache, command, &result, retain_bytes, output_expectation).await {
        Ok(verified) => Ok(ActionCacheLookup::Hit(Box::new(verified.finish(
            identity,
            command,
            true,
            Vec::new(),
        )))),
        Err(RemoteExecutionError::MissingCasBlob { .. }) => Ok(ActionCacheLookup::Orphaned),
        Err(error) => Err(error),
    }
}

fn validate_output_declaration(
    command: &ReapiCommand,
    expectation: OutputExpectation<'_>,
) -> Result<(), RemoteExecutionError> {
    let sole_file = match command.output_files.as_slice() {
        [file] if command.output_directories.is_empty() => Some(file.as_str()),
        _ => None,
    };
    match expectation {
        OutputExpectation::ArtifactSymlink(link) if sole_file != Some(link.path()) => {
            Err(RemoteExecutionError::Protocol(
                "REAPI artifact symlink must be the command's only declared output".to_owned(),
            ))
        }
        OutputExpectation::ExactWorkerFile(_) if sole_file.is_none() => {
            Err(RemoteExecutionError::Protocol(
                "REAPI worker file must be the command's only declared output".to_owned(),
            ))
        }
        OutputExpectation::RunfilesSymlinkTree(expected)
            if !command.output_files.is_empty()
                || !matches!(command.output_directories.as_slice(), [path] if path == &expected.root) =>
        {
            Err(RemoteExecutionError::Protocol(
                "native SymlinkTree must be the command's only declared directory".to_owned(),
            ))
        }
        _ => Ok(()),
    }
}

fn exact_worker_file_error() -> RemoteExecutionError {
    RemoteExecutionError::Protocol(
        "REAPI worker output differs from the exact expected file".into(),
    )
}

fn validate_exact_worker_file(
    command: &ReapiCommand,
    outputs: &[GeneratedOutput],
    expected: &ReapiDigest,
) -> Result<(), RemoteExecutionError> {
    if !matches!((command.output_files.as_slice(), outputs), ([path], [file])
        if file.path() == path.as_str() && file.digest() == expected && !file.is_executable())
    {
        return Err(exact_worker_file_error());
    }
    Ok(())
}

struct VerifiedActionOutputs {
    result: ActionResult,
    blobs: BTreeMap<String, Vec<u8>>,
}

impl VerifiedActionOutputs {
    fn finish(
        self,
        identity: &ReapiActionIdentity,
        command: &ReapiCommand,
        cached_result: bool,
        uploads: Vec<ReapiDigest>,
    ) -> RemoteExecutionResult {
        // The protocol does not identify the worker implementation. The
        // harness that selected the service owns backend-specific evidence.
        let mut evidence = ExecutionEvidence::reapi("remote").record_action();
        evidence = if cached_result {
            evidence.record_ac_hit()
        } else {
            evidence.record_ac_miss()
        };
        for blob in uploads {
            evidence = evidence.record_upload(blob);
        }
        RemoteExecutionResult {
            action_digest: identity.action_digest.clone(),
            result: self.result,
            output_blobs: self.blobs,
            platform_properties: command.platform_properties.clone(),
            evidence,
        }
    }
}

async fn verify_action_outputs(
    cache: &CacheClient,
    command: &ReapiCommand,
    result: &proto::ActionResult,
    retain_bytes: bool,
    output_expectation: OutputExpectation<'_>,
) -> Result<VerifiedActionOutputs, RemoteExecutionError> {
    let link = match output_expectation {
        OutputExpectation::ArtifactSymlink(expected) => Some(
            validate_artifact_symlink_result(result, expected.path(), expected.target())
                .map_err(|message| RemoteExecutionError::Protocol(message.to_owned()))?,
        ),
        OutputExpectation::Declared
        | OutputExpectation::ExactWorkerFile(_)
        | OutputExpectation::RunfilesSymlinkTree(_) => {
            validate_result_shape(result, command)?;
            None
        }
    };
    let outputs = result
        .output_files
        .iter()
        .map(|file| {
            let digest = file
                .digest
                .as_ref()
                .ok_or_else(|| {
                    RemoteExecutionError::Protocol(format!("output {} has no digest", file.path))
                })
                .and_then(digest_from_proto)?;
            Ok(GeneratedOutput::new(
                file.path.clone(),
                digest,
                file.is_executable,
            ))
        })
        .collect::<Result<Vec<_>, RemoteExecutionError>>()?;
    if let OutputExpectation::ExactWorkerFile(expected) = output_expectation {
        validate_exact_worker_file(command, &outputs, expected)?;
    }
    let blobs = fetch_outputs(cache, result, &outputs, retain_bytes).await?;
    let mut action_result = ActionResult::new(outputs);
    if let OutputExpectation::RunfilesSymlinkTree(expected) = output_expectation {
        let [directory] = result.output_directories.as_slice() else {
            return Err(RemoteExecutionError::Protocol(
                "native SymlinkTree requires one verified output directory".to_owned(),
            ));
        };
        let tree = crate::output_tree::native_runfiles::fetch_native_runfiles_tree(
            cache,
            directory,
            &expected.root,
            &expected.nodes,
        )
        .await?;
        action_result = action_result.with_native_symlink_tree(tree, expected.clone());
    } else {
        let directories =
            crate::output_tree::fetch_output_trees(cache, &result.output_directories).await?;
        action_result = action_result.with_output_directories(directories);
    }
    if let Some(link) = link {
        action_result = action_result.with_artifact_symlink(link);
    }
    if let Some(digest) = result.stdout_digest.as_ref() {
        action_result = action_result.with_stdout_digest(digest_from_proto(digest)?);
    }
    if let Some(digest) = result.stderr_digest.as_ref() {
        action_result = action_result.with_stderr_digest(digest_from_proto(digest)?);
    }
    Ok(VerifiedActionOutputs {
        result: action_result,
        blobs,
    })
}

async fn requested_action_failure(
    result: proto::ActionResult,
    exit_code: NonZeroI32,
    cached_result: bool,
    cache: &CacheClient,
) -> Result<CompletedActionFailure, RemoteExecutionError> {
    let protocol = |message: &str| RemoteExecutionError::Protocol(message.to_owned());
    if cached_result {
        return Err(protocol(
            "cached REAPI ActionResult has a nonzero exit code",
        ));
    }
    // The Build output path supports raw stderr and text stdout. The admitted
    // failed-action terminal needs empty stdout to preserve both stream order
    // and byte identity.
    if !result.stdout_raw.is_empty() {
        return Err(protocol(
            "completed remote action has unsupported nonempty stdout",
        ));
    }
    if let Some(digest) = result
        .stdout_digest
        .as_ref()
        .map(diagnostic_digest)
        .transpose()?
    {
        if digest.size_bytes() != 0 {
            return Err(protocol(
                "completed remote action has unsupported nonempty stdout",
            ));
        }
        if digest != ReapiDigest::of_bytes(b"") {
            return Err(protocol("completed remote action stdout digest mismatch"));
        }
    }

    let limit = CompletedActionFailure::MAX_STDERR_BYTES;
    let mut stderr = result.stderr_raw;
    let too_large = || {
        RemoteExecutionError::Protocol(format!(
            "completed remote action stderr exceeds the {limit}-byte limit"
        ))
    };
    if stderr.len() > limit {
        return Err(too_large());
    }
    if let Some(digest) = result
        .stderr_digest
        .as_ref()
        .map(diagnostic_digest)
        .transpose()?
    {
        if digest.size_bytes() > limit as u64 {
            return Err(too_large());
        }
        if !stderr.is_empty() || digest.size_bytes() == 0 {
            if ReapiDigest::of_bytes(&stderr) != digest {
                return Err(protocol("completed remote action stderr digest mismatch"));
            }
        } else {
            stderr
                .try_reserve_exact(digest.size_bytes() as usize)
                .map_err(|error| {
                    RemoteExecutionError::Protocol(format!(
                        "reserving completed remote action stderr: {error}"
                    ))
                })?;
            // The CAS reader verifies size, SHA-256, and end of stream. Its
            // sink never receives more than the preadmitted digest size.
            cache
                .read_blob_verified(&digest, |chunk| {
                    stderr.extend_from_slice(chunk);
                    Ok(())
                })
                .await
                .map_err(cache_error)?;
        }
    }
    CompletedActionFailure::new(exit_code, stderr).ok_or_else(too_large)
}

fn diagnostic_digest(digest: &proto::Digest) -> Result<ReapiDigest, RemoteExecutionError> {
    // Bound the hash before a validating conversion can clone or format it.
    if digest.hash.len() != 64 || digest.size_bytes < 0 {
        return Err(RemoteExecutionError::Protocol(
            "invalid completed remote action diagnostic digest".to_owned(),
        ));
    }
    digest_from_proto(digest)
}

/// Execute an action through the Execution server (AC miss path). Returns the
/// ActionResult and whether the server reported a cached result.
async fn execute_through_server(
    execution: &mut proto::execution_client::ExecutionClient<tonic::transport::Channel>,
    config: &RemoteConfig,
    identity: &ReapiActionIdentity,
    inline_output_files: Vec<String>,
    skip_cache_lookup: bool,
) -> Result<(proto::ActionResult, bool), RemoteExecutionError> {
    let mut operations = execution
        .execute(proto::ExecuteRequest {
            instance_name: config.instance_name.clone().unwrap_or_default(),
            skip_cache_lookup,
            action_digest: Some(digest_to_proto(&identity.action_digest)),
            inline_stdout: true,
            inline_stderr: true,
            inline_output_files,
            ..Default::default()
        })
        .await
        .map_err(|error| RemoteExecutionError::Transport(error.to_string()))?
        .into_inner();
    let operation = loop {
        let operation = operations
            .message()
            .await
            .map_err(|error| RemoteExecutionError::Transport(error.to_string()))?
            .ok_or_else(|| {
                RemoteExecutionError::Protocol(
                    "Execution stream ended before completion".to_owned(),
                )
            })?;
        if operation.done {
            break operation;
        }
    };
    completed_execute_result(decode_execute_response(operation)?)
}

fn completed_execute_result(
    response: proto::ExecuteResponse,
) -> Result<(proto::ActionResult, bool), RemoteExecutionError> {
    if let Some(status) = &response.status
        && status.code != 0
    {
        return Err(RemoteExecutionError::Protocol(status.message.clone()));
    }
    let result = response.result.ok_or_else(|| {
        RemoteExecutionError::Protocol("completed Execute response omitted ActionResult".to_owned())
    })?;
    Ok((result, response.cached_result))
}

pub fn materialize_outputs(
    output_root: &Path,
    execution: &RemoteExecutionResult,
) -> Result<(), RemoteExecutionError> {
    materialize_output_files(output_root, execution, |output| Ok(output.path()))
}

/// Materialize an exact declared regular-output set beneath its configured bin
/// root. Remote exec paths never become workspace-relative write authority.
pub fn materialize_configured_outputs(
    workspace: &Path,
    declarations: &[ActionOutput],
    execution: &RemoteExecutionResult,
) -> Result<(), RemoteExecutionError> {
    let Some(first) = declarations.first() else {
        return Err(RemoteExecutionError::Protocol(
            "configured materialization requires outputs".into(),
        ));
    };
    let mut expected = BTreeMap::new();
    for output in declarations {
        if output.metadata() == slug_build_api_v2::ActionOutputMetadata::Constant {
            return Err(RemoteExecutionError::Protocol(
                "constant-metadata output materialization is not admitted".into(),
            ));
        }
        slug_build_api_v2::actions::registry::validate_output(output).map_err(|_| {
            RemoteExecutionError::OutputPath {
                path: output.root_relative_path().to_owned(),
            }
        })?;
        if output.root() != first.root()
            || output.kind() != ActionOutputKind::File
            || expected
                .insert(output.path(), output.root_relative_path())
                .is_some()
        {
            return Err(RemoteExecutionError::Protocol(
                "invalid configured output declaration set".into(),
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for output in execution.result.output_files() {
        if !expected.contains_key(output.path()) || !seen.insert(output.path()) {
            return Err(RemoteExecutionError::Protocol(
                "remote output differs from configured declarations".into(),
            ));
        }
    }
    if seen.len() != expected.len() || !execution.result.output_directories().is_empty() {
        return Err(RemoteExecutionError::Protocol(
            "remote output schema differs from configured declarations".into(),
        ));
    }
    let root = slug_core_v2::runtime::configured_output_root(workspace, first.root());
    materialize_output_files(&root, execution, |output| {
        Ok(*expected
            .get(output.path())
            .expect("complete result schema checked"))
    })
}

fn materialize_output_files<'a>(
    output_root: &Path,
    execution: &'a RemoteExecutionResult,
    relative_path: impl Fn(&'a GeneratedOutput) -> Result<&'a str, RemoteExecutionError>,
) -> Result<(), RemoteExecutionError> {
    if !execution.result.output_directories().is_empty() {
        return Err(RemoteExecutionError::Protocol(
            "output tree materialization is not admitted".into(),
        ));
    }
    for output in execution.result.output_files() {
        let path = safe_output_path(output_root, relative_path(output)?)?;
        let data = execution.output_blobs.get(output.path()).ok_or_else(|| {
            RemoteExecutionError::Protocol(format!("missing downloaded output {}", output.path()))
        })?;
        let actual = ReapiDigest::of_bytes(data);
        if actual != *output.digest() {
            return Err(RemoteExecutionError::OutputDigest {
                path: output.path().to_owned(),
                expected: output.digest().clone(),
                actual,
            });
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| RemoteExecutionError::Io {
                path: parent.display().to_string(),
                error: error.to_string(),
            })?;
        }
        // Remove any stale output from a previous build. The previous build
        // may have left the file read-only (mode 0o555), which would cause
        // the write below to fail with EACCES on a same-daemon rebuild.
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, data).map_err(|error| RemoteExecutionError::Io {
            path: path.display().to_string(),
            error: error.to_string(),
        })?;
        // Bazel marks action outputs read-only with mode 0555; match that so
        // manifest comparison against the Bazel oracle is byte-for-byte.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, PermissionsExt::from_mode(0o555)).map_err(|error| {
                RemoteExecutionError::Io {
                    path: path.display().to_string(),
                    error: error.to_string(),
                }
            })?;
        }
    }
    Ok(())
}

pub fn verify_materialized_run_executable(
    workspace: &Path,
    view: &slug_core_v2::runtime::ResolvedRunSemanticView<'_>,
) -> Result<std::path::PathBuf, RemoteExecutionError> {
    let output = view.file_write().action().output();
    if output.path() != view.executable() {
        return Err(RemoteExecutionError::Command(
            "run executable differs from its declared output".into(),
        ));
    }
    let root = slug_core_v2::runtime::configured_output_root(workspace, output.root());
    if !root.is_absolute() {
        return Err(RemoteExecutionError::OutputPath {
            path: root.display().to_string(),
        });
    }
    let root_metadata =
        std::fs::symlink_metadata(&root).map_err(|error| RemoteExecutionError::Io {
            path: root.display().to_string(),
            error: error.to_string(),
        })?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(RemoteExecutionError::OutputPath {
            path: root.display().to_string(),
        });
    }
    let path = safe_output_path(&root, output.root_relative_path())?;
    let segments = output.root_relative_path().split('/').collect::<Vec<_>>();
    let mut current = root;
    for (index, segment) in segments.iter().enumerate() {
        current.push(segment);
        let metadata =
            std::fs::symlink_metadata(&current).map_err(|error| RemoteExecutionError::Io {
                path: current.display().to_string(),
                error: error.to_string(),
            })?;
        if metadata.file_type().is_symlink() {
            return Err(RemoteExecutionError::OutputPath {
                path: current.display().to_string(),
            });
        }
        let final_entry = index + 1 == segments.len();
        if (!final_entry && !metadata.is_dir()) || (final_entry && !metadata.is_file()) {
            return Err(RemoteExecutionError::OutputPath {
                path: current.display().to_string(),
            });
        }
        #[cfg(unix)]
        if final_entry {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return Err(RemoteExecutionError::OutputPath {
                    path: current.display().to_string(),
                });
            }
        }
    }
    Ok(path)
}

pub(crate) fn tonic_endpoint(value: &str) -> Result<String, RemoteExecutionError> {
    let endpoint = value
        .strip_prefix("grpc://")
        .map(|rest| format!("http://{rest}"))
        .or_else(|| {
            value
                .strip_prefix("grpcs://")
                .map(|rest| format!("https://{rest}"))
        })
        .unwrap_or_else(|| value.to_owned());
    tonic::transport::Endpoint::from_shared(endpoint.clone())
        .map_err(|error| RemoteExecutionError::Transport(error.to_string()))?;
    Ok(endpoint)
}

fn owned_blobs(
    command: &ReapiCommand,
    identity: &ReapiActionIdentity,
    input_tree: &ReapiInputTree,
) -> Vec<ReapiBlob> {
    let mut blobs = input_tree.directory_blobs().to_vec();
    blobs.extend_from_slice(input_tree.inline_blobs());
    blobs.push(ReapiBlob::from_bytes(command.serialized()));
    blobs.push(ReapiBlob::from_bytes(identity.action_bytes().to_vec()));
    blobs
}

pub(crate) fn required_digests(
    input_tree: &ReapiInputTree,
    owned: &[ReapiBlob],
) -> BTreeSet<ReapiDigest> {
    let mut digests = owned
        .iter()
        .map(|blob| blob.digest().clone())
        .collect::<BTreeSet<_>>();
    digests.extend(
        input_tree
            .entries()
            .iter()
            .map(|entry| entry.digest().clone()),
    );
    digests
}

pub(crate) fn digest_from_proto(
    digest: &proto::Digest,
) -> Result<ReapiDigest, RemoteExecutionError> {
    let size_bytes: u64 = digest.size_bytes.try_into().map_err(|_| {
        RemoteExecutionError::Protocol(format!("negative digest size for {}", digest.hash))
    })?;
    ReapiDigest::new(digest.hash.clone(), size_bytes).map_err(RemoteExecutionError::Protocol)
}

fn decode_execute_response(
    operation: proto::google::longrunning::Operation,
) -> Result<proto::ExecuteResponse, RemoteExecutionError> {
    match operation.result {
        Some(proto::google::longrunning::operation::Result::Error(status)) => {
            Err(RemoteExecutionError::Protocol(status.message))
        }
        Some(proto::google::longrunning::operation::Result::Response(response)) => {
            const EXECUTE_RESPONSE: &str = "build.bazel.remote.execution.v2.ExecuteResponse";
            if !response
                .type_url
                .rsplit_once('/')
                .is_some_and(|(_, name)| name == EXECUTE_RESPONSE)
            {
                return Err(RemoteExecutionError::Protocol(
                    "completed Execute operation response has the wrong type".to_owned(),
                ));
            }
            proto::ExecuteResponse::decode(response.value.as_slice())
                .map_err(|error| RemoteExecutionError::Protocol(error.to_string()))
        }
        None => Err(RemoteExecutionError::Protocol(
            "completed Execute operation has no response".to_owned(),
        )),
    }
}

pub(crate) fn cache_error(error: CacheError) -> RemoteExecutionError {
    match error {
        CacheError::Transport(status) => RemoteExecutionError::Transport(status.to_string()),
        CacheError::MissingBlob { digest, message } => {
            RemoteExecutionError::MissingCasBlob { digest, message }
        }
        other => RemoteExecutionError::Protocol(other.to_string()),
    }
}

#[allow(deprecated)]
pub(crate) fn validate_result_shape(
    result: &proto::ActionResult,
    command: &ReapiCommand,
) -> Result<(), RemoteExecutionError> {
    if !result.output_symlinks.is_empty()
        || !result.output_file_symlinks.is_empty()
        || !result.output_directory_symlinks.is_empty()
    {
        return Err(RemoteExecutionError::Protocol(
            "unsupported REAPI output directory or symlink".to_owned(),
        ));
    }
    for (expected, actual) in [
        (
            &command.output_files,
            result
                .output_files
                .iter()
                .map(|file| &file.path)
                .collect::<Vec<_>>(),
        ),
        (
            &command.output_directories,
            result
                .output_directories
                .iter()
                .map(|directory| &directory.path)
                .collect::<Vec<_>>(),
        ),
    ] {
        let unique = actual.iter().copied().collect::<BTreeSet<_>>();
        if unique.len() != actual.len() || unique != expected.iter().collect() {
            return Err(RemoteExecutionError::Protocol(
                "ActionResult output paths or types differ from requested outputs".into(),
            ));
        }
    }
    if result
        .output_files
        .iter()
        .any(|output| output.node_properties.is_some())
    {
        return Err(RemoteExecutionError::Protocol(
            "ActionResult output has unsupported node properties".to_owned(),
        ));
    }
    Ok(())
}

async fn fetch_outputs(
    cache: &CacheClient,
    result: &proto::ActionResult,
    outputs: &[GeneratedOutput],
    retain_bytes: bool,
) -> Result<BTreeMap<String, Vec<u8>>, RemoteExecutionError> {
    let mut output_blobs = BTreeMap::new();
    for (output, verified) in result.output_files.iter().zip(outputs) {
        let digest = verified.digest();
        if !output.contents.is_empty() {
            digest.verify_bytes(&output.contents).map_err(|actual| {
                RemoteExecutionError::OutputDigest {
                    path: output.path.clone(),
                    expected: digest.clone(),
                    actual,
                }
            })?;
            if retain_bytes {
                output_blobs.insert(output.path.clone(), output.contents.clone());
            } else {
                cache
                    .read_blob_verified(digest, |_| Ok(()))
                    .await
                    .map_err(cache_error)?;
            }
        } else {
            let mut scratch = Vec::new();
            cache
                .read_blob_verified(digest, |chunk| {
                    if retain_bytes {
                        scratch.extend_from_slice(chunk);
                    }
                    Ok(())
                })
                .await
                .map_err(cache_error)?;
            if retain_bytes {
                output_blobs.insert(output.path.clone(), scratch);
            }
        }
    }
    Ok(output_blobs)
}

fn safe_output_path(
    root: &Path,
    relative: &str,
) -> Result<std::path::PathBuf, RemoteExecutionError> {
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.ends_with('/')
        || relative
            .split('/')
            .any(|segment| segment.is_empty() || matches!(segment, "." | ".."))
    {
        return Err(RemoteExecutionError::OutputPath {
            path: relative.to_owned(),
        });
    }
    Ok(root.join(relative))
}

#[cfg(test)]
mod tests {
    use prost::Message;
    use slug_build_api_v2::ActionOutput;

    use super::*;

    #[tokio::test]
    async fn verified_artifact_symlink_result_cannot_cross_output_expectations() {
        use crate::action_cache::ActionCacheStatus;

        let path = "pkg/link";
        let target = "../tool";
        let expectation = ArtifactSymlinkExpectation::new(path.into(), target.into());
        let other = ArtifactSymlinkExpectation::new(path.into(), "../other".into());
        let command = ReapiCommand::file_write(path, false, BTreeMap::new());
        let expectation = OutputExpectation::ArtifactSymlink(&expectation);
        let other = OutputExpectation::ArtifactSymlink(&other);
        assert!(validate_output_declaration(&command, expectation).is_ok());
        let wrong_output = ArtifactSymlinkExpectation::new("pkg/other".into(), target.into());
        assert!(
            validate_output_declaration(
                &command,
                OutputExpectation::ArtifactSymlink(&wrong_output)
            )
            .is_err()
        );
        let identity = ReapiActionIdentity::new(&command, ReapiDigest::of_bytes(b""), None);
        let wire = proto::ActionResult {
            output_symlinks: vec![proto::OutputSymlink {
                path: path.into(),
                target: target.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let channel = tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy();
        let cache =
            CacheClient::new(channel.clone(), String::new(), TransferPolicy::default()).unwrap();
        assert!(
            verify_action_outputs(&cache, &command, &wire, false, OutputExpectation::Declared)
                .await
                .is_err()
        );
        assert!(
            verify_action_outputs(&cache, &command, &wire, false, other)
                .await
                .is_err()
        );
        let verified = verify_action_outputs(&cache, &command, &wire, false, expectation)
            .await
            .unwrap();
        assert!(verified.blobs.is_empty());
        let proof = verified.result.artifact_symlink().unwrap();
        assert_eq!(proof.as_proto(), &wire.output_symlinks[0]);
        assert_eq!(
            verified
                .result
                .validate_local_outputs(&[GeneratedOutput::new(
                    path,
                    ReapiDigest::of_bytes(b"same-path file"),
                    false,
                )]),
            ActionCacheStatus::StaleLocal {
                missing_paths: vec![path.into()],
            }
        );

        let config = RemoteConfig::from_args(&[]).unwrap();
        let cached = verified.finish(&identity, &command, true, Vec::new());
        assert_eq!(cached.evidence.backend, "remote");
        for (expected, accepted) in [
            (expectation, true),
            (other, false),
            (OutputExpectation::Declared, false),
        ] {
            let result = execute_staged_metadata(
                &config,
                &command,
                &identity,
                &cache,
                channel.clone(),
                Vec::new(),
                MetadataExecution {
                    requested: false,
                    action_cache: Some(ActionCacheLookup::Hit(Box::new(cached.clone()))),
                    output_expectation: expected,
                },
            )
            .await;
            assert_eq!(result.is_ok(), accepted);
        }
    }

    #[tokio::test]
    async fn exact_worker_file_rejects_metadata_before_cas_and_on_preprobed_hit() {
        let path = "pkg/repo_mapping";
        let command = ReapiCommand::file_write(path, false, BTreeMap::new());
        let expected = ReapiDigest::of_bytes(b",name,canonical\n");
        let other = ReapiDigest::new(expected.hash().to_owned(), 1 << 30).unwrap();
        let channel = tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy();
        let cache =
            CacheClient::new(channel.clone(), String::new(), TransferPolicy::default()).unwrap();

        // This endpoint cannot supply the blob. The precise metadata error must
        // take precedence over any transport or missing-CAS error.
        for (digest, is_executable) in [(&other, false), (&expected, true)] {
            let wire = proto::ActionResult {
                output_files: vec![proto::OutputFile {
                    path: path.into(),
                    digest: Some(digest_to_proto(digest)),
                    is_executable,
                    ..Default::default()
                }],
                ..Default::default()
            };
            assert!(matches!(
                verify_action_outputs(
                    &cache, &command, &wire, false, OutputExpectation::ExactWorkerFile(&expected),
                ).await,
                Err(RemoteExecutionError::Protocol(message))
                    if message == "REAPI worker output differs from the exact expected file"
            ));
        }

        let identity = ReapiActionIdentity::new(&command, ReapiDigest::of_bytes(b""), None);
        let cached = VerifiedActionOutputs {
            result: ActionResult::new(vec![GeneratedOutput::new(path, expected.clone(), false)]),
            blobs: BTreeMap::new(),
        }
        .finish(&identity, &command, true, Vec::new());
        let config = RemoteConfig::from_args(&[]).unwrap();
        for (expected, accepted) in [(&expected, true), (&other, false)] {
            let result = execute_staged_metadata(
                &config,
                &command,
                &identity,
                &cache,
                channel.clone(),
                Vec::new(),
                MetadataExecution {
                    requested: false,
                    action_cache: Some(ActionCacheLookup::Hit(Box::new(cached.clone()))),
                    output_expectation: OutputExpectation::ExactWorkerFile(expected),
                },
            )
            .await;
            assert_eq!(result.is_ok(), accepted);
        }
    }

    #[test]
    fn requested_action_process_status_requires_completed_execute() {
        let result = proto::ActionResult {
            exit_code: 23,
            stderr_raw: b"process output".to_vec(),
            ..Default::default()
        };
        let response = proto::ExecuteResponse {
            result: Some(result.clone()),
            status: Some(proto::google::rpc::Status {
                code: 4,
                message: "deadline exceeded".to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(matches!(
            completed_execute_result(response),
            Err(RemoteExecutionError::Protocol(message)) if message == "deadline exceeded"
        ));
        assert!(matches!(
            completed_execute_result(proto::ExecuteResponse::default()),
            Err(RemoteExecutionError::Protocol(message)) if message.contains("omitted ActionResult")
        ));
        let response = proto::ExecuteResponse {
            result: Some(result),
            ..Default::default()
        };
        let operation = |type_url: &str| proto::google::longrunning::Operation {
            done: true,
            result: Some(proto::google::longrunning::operation::Result::Response(
                prost_types::Any {
                    type_url: type_url.to_owned(),
                    value: response.encode_to_vec(),
                },
            )),
            ..Default::default()
        };
        assert!(matches!(
            decode_execute_response(operation("type.googleapis.com/google.rpc.Status")),
            Err(RemoteExecutionError::Protocol(message)) if message.contains("wrong type")
        ));
        let decoded = decode_execute_response(operation(
            "https://types.example/build.bazel.remote.execution.v2.ExecuteResponse",
        ))
        .unwrap();
        let (completed, cached) = completed_execute_result(decoded).unwrap();
        assert_eq!(completed.exit_code, 23);
        assert!(!cached);
    }

    #[tokio::test]
    async fn requested_action_failure_stderr_is_exact_bounded_and_fresh() {
        let channel = tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy();
        let cache = CacheClient::new(channel, String::new(), TransferPolicy::default()).unwrap();
        let code = NonZeroI32::new(23).unwrap();
        let bytes = vec![0xff; CompletedActionFailure::MAX_STDERR_BYTES];
        let valid_digest = ReapiDigest::of_bytes(&bytes);
        let result = proto::ActionResult {
            exit_code: code.get(),
            stderr_digest: Some(digest_to_proto(&valid_digest)),
            stdout_digest: Some(digest_to_proto(&ReapiDigest::of_bytes(b""))),
            stderr_raw: bytes,
            ..Default::default()
        };
        let failure = requested_action_failure(result.clone(), code, false, &cache)
            .await
            .unwrap();
        assert_eq!(failure.exit_code(), 23);
        assert_eq!(failure.stderr(), result.stderr_raw);

        let check_protocol = |error: RemoteExecutionError, expected: &str| {
            assert!(
                matches!(error, RemoteExecutionError::Protocol(message) if message.contains(expected))
            );
        };
        check_protocol(
            requested_action_failure(result, code, true, &cache)
                .await
                .unwrap_err(),
            "cached REAPI ActionResult",
        );
        for (result, expected) in [
            (
                proto::ActionResult {
                    stderr_raw: vec![0xff; CompletedActionFailure::MAX_STDERR_BYTES + 1],
                    ..Default::default()
                },
                "byte limit",
            ),
            (
                proto::ActionResult {
                    stderr_digest: Some(digest_to_proto(
                        &ReapiDigest::new(valid_digest.hash(), valid_digest.size_bytes() + 1)
                            .unwrap(),
                    )),
                    ..Default::default()
                },
                "byte limit",
            ),
            (
                proto::ActionResult {
                    stderr_raw: vec![0xfe],
                    stderr_digest: Some(digest_to_proto(&ReapiDigest::of_bytes(&[0xff]))),
                    ..Default::default()
                },
                "stderr digest mismatch",
            ),
            (
                proto::ActionResult {
                    stdout_raw: b"stdout".to_vec(),
                    ..Default::default()
                },
                "nonempty stdout",
            ),
            (
                proto::ActionResult {
                    stdout_digest: Some(digest_to_proto(&ReapiDigest::of_bytes(b"stdout"))),
                    ..Default::default()
                },
                "nonempty stdout",
            ),
        ] {
            check_protocol(
                requested_action_failure(result, code, false, &cache)
                    .await
                    .unwrap_err(),
                expected,
            );
        }
    }

    #[test]
    fn configured_materialization_rejects_constant_metadata_before_writes() {
        let output = ActionOutput::new_constant(crate::test_roots::root(), "volatile.h");
        let execution = RemoteExecutionResult {
            action_digest: ReapiDigest::of_bytes(b"action"),
            platform_properties: Default::default(),
            result: ActionResult::new(vec![]),
            output_blobs: Default::default(),
            evidence: ExecutionEvidence::reapi("synthetic refusal input"),
        };
        // No directory may be opened or created: the descriptor is rejected
        // before examining remote content or mapping output paths.
        let error =
            materialize_configured_outputs(Path::new("/not-an-output-root"), &[output], &execution)
                .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("constant-metadata output materialization")
        );
    }

    fn write_action(content: &str, executable: bool, output: &str) -> ActionSpec {
        ActionSpec::new(
            ActionKind::Write {
                content: content.to_owned(),
                is_executable: executable,
            },
            "FileWrite",
            vec![ActionOutput::new(
                crate::test_roots::root(),
                output,
                ActionOutputKind::File,
            )],
        )
    }

    fn plan(
        content: &str,
        executable: bool,
        output: &str,
        properties: &[(&str, &str)],
    ) -> FileWriteReapiPlan {
        FileWriteReapiPlan::from_action(
            &write_action(content, executable, output),
            properties
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn file_write_plan_owns_canonical_nul_safe_reapi_objects() {
        let content = "quote'\n\0tail";
        let plan = plan(
            content,
            false,
            "pkg/out.txt",
            &[("container-image", "selected:v1")],
        );
        let hex = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        // Frozen FileWrite wire oracle, migrated to the explicit WP766 fixture root.
        // Command SHA-256 and Action bytes/digest were independently recomputed.
        assert_eq!(
            hex(&plan.command.serialized()),
            concat!(
                "0a0273680a022d630a256370202d2d202224312220222432222026262063686d6f642030343434202d2d2022",
                "2432220a0e736c75672d66696c6577726974650a1a5f5f736c75675f66696c6577726974655f5f2f636f6e74",
                "656e740a6562617a656c2d6f75742f736c75676366672d76322d666666653238363032633664333061646233",
                "6638626239653732616466636162616437373335323266356463366263336337313931363766363062316364",
                "34332f62696e2f706b672f6f75742e7478741a6562617a656c2d6f75742f736c75676366672d76322d666666",
                "6532383630326336643330616462336638626239653732616466636162616437373335323266356463366263",
                "33633731393136376636306231636434332f62696e2f706b672f6f75742e7478742a200a1e0a0f636f6e7461",
                "696e65722d696d616765120b73656c65637465643a76313a6562617a656c2d6f75742f736c75676366672d76",
                "322d666666653238363032633664333061646233663862623965373261646663616261643737333532326635",
                "646336626333633731393136376636306231636434332f62696e2f706b672f6f75742e747874",
            )
        );
        assert_eq!(
            plan.identity.command_digest.to_string(),
            "dc806673259e8d18ed2d4b4d5fe37719d52ee99475e01560c3749a95b862ccee/434"
        );
        let directories = plan.input_tree.directory_blobs();
        assert_eq!(
            directories[0].digest().to_string(),
            "194f7bf386517234dc45ca2d673cc8b2345a39dc8b1d96b6cd61fe8b9998031a/81"
        );
        assert_eq!(
            hex(directories[0].data()),
            concat!(
                "0a4f0a07636f6e74656e7412440a406262343734313136613463363330316231623565346436613861393463303366",
                "3665323534313137373439656334306337623531333161616138326535386538100c"
            )
        );
        assert_eq!(
            directories[1].digest().to_string(),
            "b11993b23ee57b023315bcf3cda89ed3b5a4545d72a491f645ec195dc19286e3/92"
        );
        assert_eq!(
            hex(directories[1].data()),
            concat!(
                "125a0a125f5f736c75675f66696c6577726974655f5f12440a403139346637626633383635313732333464633435",
                "63613264363733636338623233343561333964633862316439366236636436316665386239393938303331611051"
            )
        );
        assert_eq!(
            plan.identity.action_digest.to_string(),
            "e5a7f279be75fe0d34402188e85c66a1f2c86dfeabc1c1f5ff7e00ccf94a84cb/175"
        );
        assert_eq!(
            hex(plan.identity.action_bytes()),
            concat!(
                "0a450a4064633830363637333235396538643138656432643462346435666533373731396435326565393934",
                "37356530313536306333373439613935623836326363656510b20312440a4062313139393362323365653537",
                "6230323333313562636633636461383965643362356134353435643732613439316636343565633139356463",
                "31393238366533105c52200a1e0a0f636f6e7461696e65722d696d616765120b73656c65637465643a7631",
            )
        );

        assert_eq!(
            plan.command.argv,
            [
                "sh",
                "-c",
                "cp -- \"$1\" \"$2\" && chmod 0444 -- \"$2\"",
                "slug-filewrite",
                FILE_WRITE_CONTENT_PATH,
                &crate::test_roots::path("pkg/out.txt"),
            ]
        );
        assert!(plan.command.env.is_empty());
        assert!(!plan.command.argv.iter().any(|argument| argument == content));
        assert_eq!(plan.input_tree.entries().len(), 1);
        assert_eq!(
            plan.input_tree.entries()[0].kind(),
            InputTreeEntryKind::FileWriteContent
        );
        assert_eq!(plan.input_tree.inline_blobs()[0].data(), content.as_bytes());

        let command = proto::Command::decode(plan.command.serialized().as_slice()).unwrap();
        assert_eq!(
            command.output_files,
            [crate::test_roots::path("pkg/out.txt")]
        );
        assert_eq!(
            command.output_paths,
            [crate::test_roots::path("pkg/out.txt")]
        );
        assert!(command.output_directories.is_empty());
        assert_eq!(
            command.platform.unwrap().properties[0],
            proto::platform::Property {
                name: "container-image".to_owned(),
                value: "selected:v1".to_owned(),
            }
        );

        let directories = plan.input_tree.directory_blobs();
        let content_directory = proto::Directory::decode(directories[0].data()).unwrap();
        assert_eq!(content_directory.files[0].name, "content");
        assert!(!content_directory.files[0].is_executable);
        let root = proto::Directory::decode(directories.last().unwrap().data()).unwrap();
        assert_eq!(root.directories[0].name, FILE_WRITE_RESERVED_SEGMENT);
        assert_eq!(
            directories.last().unwrap().digest(),
            plan.input_tree.root_digest()
        );

        let action = proto::Action::decode(plan.identity.action_bytes()).unwrap();
        assert!(action.timeout.is_none());
        assert!(!action.do_not_cache);
        assert!(action.salt.is_empty());
        assert_eq!(
            action.command_digest.unwrap().hash,
            plan.identity.command_digest.hash()
        );
        assert_eq!(
            action.input_root_digest.unwrap().hash,
            plan.identity.input_root_digest.hash()
        );
    }

    #[test]
    fn file_write_plan_identity_discriminates_and_restores() {
        let baseline = plan("a", false, "pkg/out.txt", &[("cpu", "x86_64")]);
        for changed in [
            plan("b", false, "pkg/out.txt", &[("cpu", "x86_64")]),
            plan("a", true, "pkg/out.txt", &[("cpu", "x86_64")]),
            plan("a", false, "pkg/other.txt", &[("cpu", "x86_64")]),
            plan("a", false, "pkg/out.txt", &[("cpu", "arm64")]),
        ] {
            assert_ne!(
                changed.identity.action_digest,
                baseline.identity.action_digest
            );
        }
        let restored = plan("a", false, "pkg/out.txt", &[("cpu", "x86_64")]);
        assert_eq!(restored, baseline);
        assert!(restored.command.argv[2].contains("chmod 0444"));
        assert!(plan("a", true, "pkg/out.txt", &[]).command.argv[2].contains("chmod 0555"));
    }

    #[test]
    fn file_write_action_key_is_not_the_reapi_action_digest() {
        let oracle: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/v2_oracle/fixtures/action-query-identity-evidence/expected/oracle.json"
        ))
        .unwrap();
        let action_key = |name: &str| {
            let command = oracle["commands"]
                .as_array()
                .unwrap()
                .iter()
                .find(|command| command["name"] == name)
                .unwrap();
            let output = command["normalized_stdout"].as_str().unwrap();
            output.split_once("ActionKey: ").unwrap().1[..64].to_owned()
        };
        // Bazel's pinned FileWrite oracle keeps its ActionKey across an
        // output-path edit; the REAPI Command and Action encode that path.
        let bazel_a = action_key("baseline_c0_p0_content_a_path_a_text");
        let bazel_b = action_key("output_path_b_text");
        assert_eq!(bazel_a, bazel_b);
        let reapi_a = plan("content-A", false, "path-A.txt", &[])
            .identity
            .action_digest;
        let reapi_b = plan("content-A", false, "path-B.txt", &[])
            .identity
            .action_digest;
        assert_ne!(reapi_a, reapi_b);
        assert_ne!(reapi_a.hash(), bazel_a);
        assert_ne!(reapi_b.hash(), bazel_b);
    }

    #[test]
    fn selected_platform_properties_replace_defaults_as_a_whole() {
        let defaults = BTreeMap::from([
            ("container-image".to_owned(), "default:v1".to_owned()),
            ("default-only".to_owned(), "ignored".to_owned()),
        ]);
        let selected = BTreeMap::from([("container-image".to_owned(), "selected:v1".to_owned())]);
        assert_eq!(
            effective_platform_properties(selected.clone(), &defaults),
            selected
        );
        assert_eq!(
            effective_platform_properties(BTreeMap::new(), &defaults),
            defaults
        );
    }

    #[test]
    fn reserved_namespace_and_raw_file_write_fail_closed() {
        let action = write_action("content", false, "__slug_filewrite__/out.txt");
        assert!(
            FileWriteReapiPlan::from_action(&action, BTreeMap::new())
                .unwrap_err()
                .contains("reserved REAPI input namespace")
        );
        assert_eq!(
            ReapiCommand::for_execution(&write_action("content", false, "out.txt")).unwrap_err(),
            "raw FileWrite REAPI lowering is forbidden"
        );
    }

    #[test]
    fn transport_timeout_cannot_salt_file_write_action() {
        let first = RemoteConfig {
            executor: None,
            cache: None,
            instance_name: None,
            headers: BTreeMap::new(),
            timeout_seconds: Some(1),
            retry_attempts: None,
            default_exec_properties: BTreeMap::new(),
        };
        let second = RemoteConfig {
            timeout_seconds: Some(99),
            ..first.clone()
        };
        let action = write_action("content", false, "out.txt");
        let first_plan =
            FileWriteReapiPlan::from_action(&action, first.default_exec_properties).unwrap();
        let second_plan =
            FileWriteReapiPlan::from_action(&action, second.default_exec_properties).unwrap();
        assert_eq!(
            first_plan.identity.action_bytes(),
            second_plan.identity.action_bytes()
        );
        assert_eq!(
            first_plan.identity.action_digest,
            second_plan.identity.action_digest
        );
    }

    #[tokio::test]
    #[ignore = "requires SLUG_V2_NATIVELINK_ENDPOINT"]
    async fn nativelink_requested_action_failure_reads_verified_digest_stderr() {
        let endpoint = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT")
            .expect("SLUG_V2_NATIVELINK_ENDPOINT points at a local NativeLink server");
        let channel = tonic::transport::Endpoint::from_shared(tonic_endpoint(&endpoint).unwrap())
            .unwrap()
            .connect()
            .await
            .unwrap();
        let cache = CacheClient::new(channel, String::new(), TransferPolicy::default()).unwrap();
        let stderr = ReapiBlob::from_bytes(b"verified process stderr: \xff\n".to_vec());
        cache
            .upload_missing(std::slice::from_ref(&stderr))
            .await
            .unwrap();
        let code = NonZeroI32::new(23).unwrap();
        let failure = requested_action_failure(
            proto::ActionResult {
                exit_code: code.get(),
                stderr_digest: Some(digest_to_proto(stderr.digest())),
                ..Default::default()
            },
            code,
            false,
            &cache,
        )
        .await
        .unwrap();
        assert_eq!(failure.stderr(), stderr.data());
    }

    #[tokio::test]
    #[ignore = "requires SLUG_V2_NATIVELINK_ENDPOINT"]
    async fn nativelink_file_write_bytes_digest_and_materialized_mode_match_oracle() {
        let endpoint = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT")
            .expect("SLUG_V2_NATIVELINK_ENDPOINT points at a local NativeLink server");
        let config = RemoteConfig {
            executor: Some(endpoint),
            cache: None,
            instance_name: None,
            headers: BTreeMap::new(),
            timeout_seconds: Some(30),
            retry_attempts: None,
            default_exec_properties: BTreeMap::new(),
        };
        let content = b"hello from an action\n";
        let plan = plan(
            std::str::from_utf8(content).unwrap(),
            false,
            "pkg/write_file.txt",
            &[("container-image", "selected:v1")],
        );
        let inline_output_files = plan.command().output_files.clone();
        let execution = execute_prepared(
            &config,
            plan.command().clone(),
            plan.input_tree().clone(),
            plan.identity().clone(),
            inline_output_files,
        )
        .await
        .unwrap();

        assert_eq!(execution.evidence.ac_misses, 1);
        assert_eq!(execution.evidence.ac_hits, 0);
        let replay = execute_prepared(
            &config,
            plan.command().clone(),
            plan.input_tree().clone(),
            plan.identity().clone(),
            plan.command().output_files.clone(),
        )
        .await
        .unwrap();
        assert_eq!(replay.evidence.ac_hits, 1);
        assert_eq!(replay.evidence.ac_misses, 0);
        assert!(replay.evidence.uploaded_digests.is_empty());
        assert_eq!(replay.output_blobs, execution.output_blobs);

        let channel = tonic::transport::Endpoint::from_shared(
            tonic_endpoint(config.executor.as_ref().unwrap()).unwrap(),
        )
        .unwrap()
        .connect()
        .await
        .unwrap();
        let cache = CacheClient::new(
            channel,
            String::new(),
            TransferPolicy {
                max_batch_bytes: 1,
                chunk_bytes: 3,
            },
        )
        .unwrap();
        let streamed = ReapiBlob::from_bytes(b"tiny streamed CAS proof".to_vec());
        cache.upload_missing(&[streamed.clone()]).await.unwrap();
        let mut streamed_read = Vec::new();
        cache
            .read_blob_verified(streamed.digest(), |chunk| {
                streamed_read.extend_from_slice(chunk);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(streamed_read, streamed.data());

        let reader_bytes = b"verified reader CAS proof";
        let reader_digest = ReapiDigest::of_bytes(reader_bytes);
        cache
            .upload_reader_verified(&reader_digest, reader_bytes.as_slice())
            .await
            .unwrap();
        let mut reader_download = Vec::new();
        cache
            .read_blob_verified(&reader_digest, |chunk| {
                reader_download.extend_from_slice(chunk);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(reader_download, reader_bytes);

        assert_eq!(
            execution.output_blobs[&crate::test_roots::path("pkg/write_file.txt")],
            content
        );
        let expected_digest = ReapiDigest::of_bytes(content);
        assert_eq!(
            execution.result.output_files()[0].digest(),
            &expected_digest
        );
        assert_eq!(execution.evidence.materialized_outputs, [expected_digest]);

        let root =
            std::env::temp_dir().join(format!("slug-filewrite-nativelink-{}", std::process::id()));
        materialize_outputs(&root, &execution).unwrap();
        let output = root.join(crate::test_roots::path("pkg/write_file.txt"));
        assert_eq!(std::fs::read(&output).unwrap(), content);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&output).unwrap().permissions().mode() & 0o777,
                0o555
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
