//! Attempt-local generated input binding. Core owns ordering and freshness gates.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::Arc;

use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::ExpandedSpawnCommandLine;
use slug_build_api_v2::RunfilesSupportActionSpec;
use slug_core_v2::runtime::ActionChainCacheProbe;
use slug_core_v2::runtime::ActionChainStage;
use slug_core_v2::runtime::ActionChainTransport;
use slug_core_v2::runtime::CompletedActionFailure;
use slug_core_v2::runtime::NativeActionChainInputs;
use slug_core_v2::runtime::PreparedActionChainInputs;
use slug_core_v2::runtime::PreparedRunfilesAction;
use slug_reapi_cache_v2::CacheClient;
use slug_reapi_cache_v2::CacheError;
use slug_reapi_cache_v2::TransferPolicy;

use crate::executor::ActionCacheLookup;
use crate::executor::MetadataExecution;
use crate::executor::OutputExpectation;
use crate::executor::StagedExecution;
use crate::executor::cache_error;
use crate::executor::execute_staged_metadata;
use crate::executor::lookup_action_cache;
use crate::executor::tonic_endpoint;
use crate::output_tree::native_runfiles::RunfilesSymlinkExpectation;
use crate::source_spawn::expand_spawn_command_line;
use crate::source_spawn::spawn_command;
use crate::*;

mod artifact_symlink;
pub use artifact_symlink::ArtifactSymlinkResult;
use artifact_symlink::ArtifactSymlinkTemplate;
use artifact_symlink::PendingArtifactSymlink;

mod binding;
use binding::Binding;
use binding::BoundInputs;
use binding::validate_paths;

mod native_support_worker;
pub use native_support_worker::NativeSupportWorker;
mod output_staging;
pub(crate) use output_staging::bootstrap_output_commitment;
mod runfiles_manifest_worker;
use runfiles_manifest_worker::RunfilesManifestTemplate;
mod runfiles_symlink_worker;
use runfiles_symlink_worker::RunfilesSymlinkTreeTemplate;
mod runfiles_virtual_worker;
use runfiles_virtual_worker::VirtualRunfilesTemplate;
mod result;
pub use result::ActionChainStepResult;
pub use result::LocalManifestResult;

/// Immutable remote policy. Each Core attempt creates an independent session.
pub struct ActionChainReapiTransport {
    config: RemoteConfig,
    native_support_worker: Option<NativeSupportWorker>,
}

/// Remote and local outcomes in plan order, exposed only after native acceptance.
#[derive(Debug)]
pub struct ActionChainRemoteResult {
    results: Vec<ActionChainStepResult>,
    selected: Option<usize>,
}
impl ActionChainRemoteResult {
    pub fn results(&self) -> &[ActionChainStepResult] {
        &self.results
    }
    /// Requested forests have an ordered result table, but no single selected action.
    pub fn selected(&self) -> Option<&ActionChainStepResult> {
        self.selected.map(|index| &self.results[index])
    }
}

/// Opaque: neither old results nor caller-selected endpoints can be substituted.
pub struct ActionChainReapiSession {
    inputs: NativeActionChainInputs,
    config: RemoteConfig,
    templates: Vec<Template>,
    results: Vec<ActionChainStepResult>,
    cache: Arc<CacheClient>,
    channel: tonic::transport::Channel,
    identity: Arc<()>,
    #[cfg(test)]
    readback_probe: Option<ReadbackProbe>,
}

#[cfg(test)]
struct ReadbackProbe {
    digest: ReapiDigest,
    companion: ReapiDigest,
    cache: Arc<CacheClient>,
    worker_checks: Arc<std::sync::atomic::AtomicUsize>,
    source_uploads: Arc<std::sync::atomic::AtomicUsize>,
    client_retired: Arc<std::sync::Mutex<Option<ReadbackRetirement>>>,
}

#[cfg(test)]
struct ReadbackRetirement {
    at: std::time::Instant,
    verified: bool,
    opens_closed: bool,
}

#[cfg(test)]
struct ObserveReadDrop<'a> {
    receipt: &'a std::sync::Mutex<Option<ReadbackRetirement>>,
    inputs: &'a NativeActionChainInputs,
    verified: bool,
}

#[cfg(test)]
impl Drop for ObserveReadDrop<'_> {
    fn drop(&mut self) {
        let previous = self.receipt.lock().unwrap().replace(ReadbackRetirement {
            at: std::time::Instant::now(),
            verified: self.verified,
            opens_closed: matches!(self.inputs.open_source(0), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        });
        assert!(previous.is_none());
    }
}

#[cfg(test)]
impl ReadbackProbe {
    async fn verify_required(
        &self,
        cache: &CacheClient,
        inputs: &NativeActionChainInputs,
        required: &BTreeSet<ReapiDigest>,
    ) -> Result<(), RemoteExecutionError> {
        let mut before = required.clone();
        let mut after = before.split_off(&self.digest);
        assert!(after.remove(&self.digest));
        cache
            .verify_required_blobs(&before, || inputs.check_active())
            .await
            .map_err(cache_error)?;
        inputs.check_active().map_err(|e| protocol(e.to_string()))?;
        assert!(self.companion < self.digest);
        let pair = BTreeSet::from([self.companion.clone(), self.digest.clone()]);
        let activity = inputs.readback_activity();
        let worker_checks = self.worker_checks.clone();
        let check = move || {
            if std::thread::current().name() == Some("slug-cas-read") {
                worker_checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            activity()
        };
        // Tuple fields drop in order, including on cancellation.
        let mut read = (
            Box::pin(
                self.cache
                    .verify_required_blobs_with_worker(&pair, check, |bytes| {
                        inputs.try_reserve_readback_worker(bytes)
                    }),
            ),
            ObserveReadDrop {
                receipt: &self.client_retired,
                inputs,
                verified: false,
            },
        );
        let result = read.0.as_mut().await;
        read.1.verified = result.is_ok();
        drop(read);
        result.map_err(cache_error)?;
        cache
            .verify_required_blobs(&after, || inputs.check_active())
            .await
            .map_err(cache_error)
    }
}
pub struct StagedChainAction {
    session: Arc<()>,
    index: usize,
    payload: StagedPayload,
}
impl StagedChainAction {
    fn validate(
        &self,
        session: &ActionChainReapiSession,
        index: usize,
    ) -> Result<(), RemoteExecutionError> {
        if index != session.results.len()
            || index != self.index
            || !Arc::ptr_eq(&session.identity, &self.session)
        {
            return Err(protocol(
                "staged action belongs to another chain attempt or step",
            ));
        }
        Ok(())
    }
}

enum StagedPayload {
    CacheLookup(Box<LookupAction>),
    Remote {
        command: ReapiCommand,
        identity: ReapiActionIdentity,
        uploaded: Vec<ReapiDigest>,
        action_cache: Option<ActionCacheLookup>,
        completion: Option<Box<NativeSupportCompletion>>,
    },
    Local(ActionChainStepResult),
}

enum Template {
    ArtifactSymlink(ArtifactSymlinkTemplate),
    RunfilesManifest(RunfilesManifestTemplate),
    RunfilesSymlinkTree(RunfilesSymlinkTreeTemplate),
    VirtualRunfilesTree(VirtualRunfilesTemplate),
    Runfiles(ActionChainStepResult),
    Write(FileWriteReapiPlan),
    Spawn {
        command: ReapiCommand,
        expanded: ExpandedSpawnCommandLine,
        inputs: Vec<Binding>,
    },
}
struct BoundAction {
    command: ReapiCommand,
    tree: ReapiInputTree,
    sources: BTreeMap<ReapiDigest, usize>,
    generated: BTreeSet<ReapiDigest>,
    local: BTreeMap<ReapiDigest, Arc<[u8]>>,
}
/// Bound identity and input descriptions for one probe. Native reader handles
/// and CAS upload buffers are acquired only when execution needs them.
struct LookupAction {
    bound: BoundAction,
    identity: ReapiActionIdentity,
    completion: Option<Box<NativeSupportCompletion>>,
}

enum NativeSupportCompletion {
    Alias(PendingArtifactSymlink),
    Manifest(ReapiDigest),
    SymlinkTree {
        expected: Arc<RunfilesSymlinkExpectation>,
        manifest: LocalManifestResult,
    },
    RunfilesTree {
        output: ActionOutput,
        expected: ReapiDigest,
    },
}

impl NativeSupportCompletion {
    fn alias(&self) -> Option<&PendingArtifactSymlink> {
        match self {
            Self::Alias(alias) => Some(alias),
            Self::Manifest(_) | Self::SymlinkTree { .. } | Self::RunfilesTree { .. } => None,
        }
    }

    fn output_expectation(&self) -> OutputExpectation<'_> {
        match self {
            Self::Alias(alias) => OutputExpectation::ArtifactSymlink(&alias.expected),
            Self::Manifest(expected) | Self::RunfilesTree { expected, .. } => {
                OutputExpectation::ExactWorkerFile(expected)
            }
            Self::SymlinkTree { expected, .. } => OutputExpectation::RunfilesSymlinkTree(expected),
        }
    }

    fn complete(
        self,
        mut result: RemoteExecutionResult,
    ) -> Result<ActionChainStepResult, RemoteExecutionError> {
        match self {
            Self::Alias(alias) => alias.complete(result),
            Self::Manifest(expected) => {
                if !matches!(result.result.output_files(), [file] if file.digest() == &expected && !file.is_executable())
                {
                    return Err(protocol(
                        "worker runfiles manifest differs from its retained recipe",
                    ));
                }
                Ok(ActionChainStepResult::Remote(result))
            }
            Self::SymlinkTree { manifest, expected } => {
                if !result.result.has_native_symlink_layout(&expected) {
                    return Err(protocol(
                        "native SymlinkTree result lacks verified topology",
                    ));
                }
                result.result.retire_native_symlink_layout();
                Ok(ActionChainStepResult::NativeSymlinkTree {
                    manifest,
                    receipt: Box::new(result),
                })
            }
            Self::RunfilesTree { output, expected } => {
                if !matches!(result.result.output_files(), [file]
                    if file.path() == runfiles_virtual_worker::RECEIPT_PATH
                        && file.digest() == &expected && !file.is_executable())
                {
                    return Err(protocol(
                        "worker RunfilesTree differs from its bound inputs",
                    ));
                }
                Ok(ActionChainStepResult::NativeRunfilesTree {
                    output,
                    receipt: Box::new(result),
                })
            }
        }
    }
}

impl LookupAction {
    fn new(bound: BoundAction, completion: Option<Box<NativeSupportCompletion>>) -> Self {
        let identity =
            ReapiActionIdentity::new(&bound.command, bound.tree.root_digest().clone(), None);
        Self {
            bound,
            identity,
            completion,
        }
    }

    fn finish(
        self,
        uploaded: Vec<ReapiDigest>,
        action_cache: Option<ActionCacheLookup>,
    ) -> StagedPayload {
        StagedPayload::Remote {
            command: self.bound.command,
            identity: self.identity,
            uploaded,
            action_cache,
            completion: self.completion,
        }
    }
}

fn command_error(value: impl ToString) -> RemoteExecutionError {
    RemoteExecutionError::Command(value.to_string())
}
fn protocol(value: impl Into<String>) -> RemoteExecutionError {
    RemoteExecutionError::Protocol(value.into())
}

impl ActionChainReapiTransport {
    pub fn new(config: RemoteConfig) -> Result<Self, RemoteExecutionError> {
        Self::new_with_verified_worker(config, None)
    }

    /// Select a worker already verified and retained by the installed startup.
    #[doc(hidden)]
    pub fn new_with_verified_worker(
        config: RemoteConfig,
        worker: Option<&NativeSupportWorker>,
    ) -> Result<Self, RemoteExecutionError> {
        // Share the established policy allowlist, without opening a connection.
        SourceReapiTransport::new(config.clone())?;
        Ok(Self {
            config,
            native_support_worker: worker.cloned(),
        })
    }

    /// Admit the exact worker tool selected by an installed qualification.
    #[doc(hidden)]
    pub fn with_native_support_worker(
        config: RemoteConfig,
        image: Vec<u8>,
        expected: &ReapiDigest,
    ) -> Result<Self, RemoteExecutionError> {
        let mut transport = Self::new(config)?;
        transport.native_support_worker = Some(NativeSupportWorker::from_pinned_image(
            std::borrow::Cow::Owned(image),
            expected,
        )?);
        Ok(transport)
    }
}

impl Template {
    /// Pure whole-chain preflight, before a channel or action can be started.
    fn prepare(
        inputs: &PreparedActionChainInputs,
        defaults: &BTreeMap<String, String>,
        args_context: &dyn slug_build_api_v2::ArgsDirectoryContext,
        native_support_worker: Option<&ReapiBlob>,
    ) -> Result<Vec<Self>, RemoteExecutionError> {
        let plan = inputs.plan().map_err(command_error)?;
        // Expand every Spawn before constructing digest or input-tree state.
        let expanded = plan
            .actions()
            .iter()
            .map(|step| {
                let action = step.action();
                action
                    .spawn_spec()
                    .map(|_| expand_spawn_command_line(action, args_context))
                    .transpose()
                    .map_err(command_error)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let sources = inputs
            .sources()
            .enumerate()
            .map(|(index, source)| {
                let hash = source
                    .digest()
                    .sha256()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                let digest =
                    ReapiDigest::new(hash, source.digest().size_bytes()).map_err(command_error)?;
                Ok((
                    AnalysisArtifact::Source(source.label().clone()),
                    (index, digest),
                ))
            })
            .collect::<Result<std::collections::HashMap<_, _>, RemoteExecutionError>>()?;
        plan.actions()
            .iter()
            .zip(expanded)
            .enumerate()
            .map(|(index, (step, expanded))| {
                let action = step.action();
                if let Some(spec) = action.runfiles_support_spec()
                    && let Some(runfiles) = inputs
                        .prepare_runfiles_action(action)
                        .map_err(command_error)?
                {
                    if let Some(worker) = native_support_worker
                        && matches!(
                            spec,
                            RunfilesSupportActionSpec::RepoMappingManifest { .. }
                                | RunfilesSupportActionSpec::SourceSymlinkManifest { .. }
                        )
                    {
                        let PreparedRunfilesAction::Manifest { output, bytes } = &runfiles else {
                            return Err(protocol(
                                "native runfiles manifest lacks its retained projection",
                            ));
                        };
                        if !step.inputs().is_empty() {
                            return Err(protocol(
                                "native runfiles manifest has unexpected declared inputs",
                            ));
                        }
                        return RunfilesManifestTemplate::prepare(
                            inputs, index, action, spec, output, bytes, worker, defaults,
                        )
                        .map(Self::RunfilesManifest);
                    }
                    if let Some(worker) = native_support_worker
                        && let RunfilesSupportActionSpec::SymlinkTree { support, .. } = spec
                    {
                        let PreparedRunfilesAction::SymlinkTree { output, bytes } = runfiles else {
                            return Err(protocol("native SymlinkTree lacks its retained manifest"));
                        };
                        let [input] = step.inputs() else {
                            return Err(protocol("native SymlinkTree requires one declared input"));
                        };
                        if input.artifact() != &support.input_manifest {
                            return Err(protocol(
                                "native SymlinkTree has the wrong manifest input",
                            ));
                        }
                        return RunfilesSymlinkTreeTemplate::prepare(
                            inputs,
                            index,
                            LocalManifestResult::new(output, bytes),
                            Binding::prepare(input, &sources, &plan)?,
                            worker,
                            defaults,
                        )
                        .map(Self::RunfilesSymlinkTree);
                    }
                    if let Some(worker) = native_support_worker
                        && let PreparedRunfilesAction::RunfilesTree { output } = &runfiles
                    {
                        return VirtualRunfilesTemplate::prepare(
                            &plan, index, output, &sources, worker, defaults,
                        )
                        .map(Self::VirtualRunfilesTree);
                    }
                    return Ok(Self::Runfiles(ActionChainStepResult::from_runfiles(
                        runfiles,
                    )));
                }
                if let Some(alias) = inputs
                    .prepare_artifact_symlink(action)
                    .map_err(command_error)?
                {
                    let [target] = step.inputs() else {
                        return Err(protocol(
                            "artifact symlink requires exactly one planned input",
                        ));
                    };
                    if target.artifact() != alias.input() {
                        return Err(protocol("artifact symlink differs from its planned target"));
                    }
                    let binding = Binding::prepare(target, &sources, &plan)?;
                    let mut entries = Vec::new();
                    let mut directories = Vec::new();
                    binding.preflight(&mut entries, &mut directories);
                    ReapiInputTree::from_entries_and_directories(entries, directories)
                        .map_err(command_error)?;
                    let alias = ArtifactSymlinkTemplate::new(alias, binding);
                    let alias = match native_support_worker {
                        Some(worker) => alias.with_worker(worker, action.context(), defaults)?,
                        None => alias,
                    };
                    return Ok(Self::ArtifactSymlink(alias));
                }
                let Some(_spawn) = action.spawn_spec() else {
                    return FileWriteReapiPlan::from_chain_action(action, defaults)
                        .map(Self::Write)
                        .map_err(command_error);
                };
                let expanded = expanded.expect("typed Spawn was expanded during preflight");
                let mut command = spawn_command(action, defaults).map_err(command_error)?;
                command.argv = expanded.argv().to_vec();
                let bindings = step
                    .inputs()
                    .iter()
                    .map(|input| Binding::prepare(input, &sources, &plan))
                    .collect::<Result<Vec<_>, RemoteExecutionError>>()?;
                validate_namespaces(&bindings, &expanded, &command)?;
                // Validate canonical input/param paths before any upstream action runs.
                let mut entries = Vec::new();
                let mut directories = command.output_directories.clone();
                for binding in &bindings {
                    binding.preflight(&mut entries, &mut directories);
                }
                ReapiInputTree::from_entries_and_directories(entries, directories)
                    .and_then(|tree| tree.with_spawn_param_files_executable(&expanded, true))
                    .map_err(command_error)?;
                Ok(Self::Spawn {
                    command,
                    expanded,
                    inputs: bindings,
                })
            })
            .collect()
    }

    fn bind(&self, results: &[ActionChainStepResult]) -> Result<BoundAction, RemoteExecutionError> {
        let Self::Spawn {
            command,
            expanded,
            inputs,
        } = self
        else {
            let Self::Write(plan) = self else {
                return Err(protocol("local metadata step has no remote input tree"));
            };
            return Ok(BoundAction {
                command: plan.command().clone(),
                tree: plan.input_tree().clone(),
                sources: BTreeMap::new(),
                generated: BTreeSet::new(),
                local: BTreeMap::new(),
            });
        };
        let mut bound = BoundInputs {
            directories: command.output_directories.clone(),
            ..Default::default()
        };
        for binding in inputs {
            bound.add(binding, results)?;
        }
        let tree = ReapiInputTree::from_entries_and_directories(bound.files, bound.directories)
            .and_then(|tree| tree.with_spawn_param_files_executable(expanded, true))
            .map_err(command_error)?;
        Ok(BoundAction {
            command: command.clone(),
            tree,
            sources: bound.sources,
            generated: bound.generated,
            local: bound.local,
        })
    }
}

fn input_entry(path: &str, digest: ReapiDigest) -> ReapiInputTreeEntry {
    ReapiInputTreeEntry::new(path, digest, InputTreeEntryKind::Input).with_executable(true)
}

fn validate_namespaces(
    inputs: &[Binding],
    expanded: &ExpandedSpawnCommandLine,
    command: &ReapiCommand,
) -> Result<(), RemoteExecutionError> {
    let paths = inputs
        .iter()
        .map(Binding::path)
        .chain(expanded.param_files().iter().map(|file| file.path()))
        .chain(
            command
                .output_files
                .iter()
                .chain(&command.output_directories)
                .map(String::as_str),
        );
    // Reserve whole-tree namespaces before generated children are known.
    validate_paths(paths)
}

impl ActionChainTransport for ActionChainReapiTransport {
    type Session = ActionChainReapiSession;
    type Staged = StagedChainAction;
    type Output = ActionChainRemoteResult;
    type Error = RemoteExecutionError;

    async fn start(
        &self,
        inputs: NativeActionChainInputs,
        args_context: &dyn slug_build_api_v2::ArgsDirectoryContext,
    ) -> Result<Self::Session, Self::Error> {
        let native_scope = inputs.clone();
        native_scope
            .run_while_active(async move {
                inputs.check_active().map_err(|e| protocol(e.to_string()))?;
                let templates = Template::prepare(
                    &inputs,
                    &self.config.default_exec_properties,
                    args_context,
                    self.native_support_worker
                        .as_ref()
                        .map(NativeSupportWorker::blob),
                )?;
                let endpoint =
                    tonic_endpoint(self.config.executor.as_deref().expect("validated executor"))?;
                let endpoint = tonic::transport::Endpoint::from_shared(endpoint)
                    .map_err(|error| RemoteExecutionError::Transport(error.to_string()))?;
                let remote = templates.iter().any(|template| match template {
                    Template::Runfiles(_) => false,
                    Template::ArtifactSymlink(alias) => alias.uses_worker(),
                    Template::RunfilesManifest(_)
                    | Template::RunfilesSymlinkTree(_)
                    | Template::VirtualRunfilesTree(_)
                    | Template::Write(_)
                    | Template::Spawn { .. } => true,
                });
                let channel = if remote {
                    crate::transport::connect(&endpoint)
                        .await
                        .map_err(|error| RemoteExecutionError::Transport(error.to_string()))?
                } else {
                    endpoint.connect_lazy()
                };
                let mut cache = CacheClient::new(
                    channel.clone(),
                    self.config.instance_name.clone().unwrap_or_default(),
                    TransferPolicy::default(),
                )
                .map_err(cache_error)?;
                if remote {
                    cache
                        .apply_server_batch_limit()
                        .await
                        .map_err(cache_error)?;
                }
                inputs.check_active().map_err(|e| protocol(e.to_string()))?;
                Ok(ActionChainReapiSession {
                    inputs,
                    config: self.config.clone(),
                    templates,
                    results: Vec::new(),
                    cache: Arc::new(cache),
                    channel,
                    identity: Arc::new(()),
                    #[cfg(test)]
                    readback_probe: None,
                })
            })
            .await
            .map_err(|e| protocol(e.to_string()))?
    }

    async fn stage(
        &self,
        session: &mut Self::Session,
        index: usize,
    ) -> Result<Self::Staged, Self::Error> {
        let native_scope = session.inputs.clone();
        native_scope
            .run_while_active(async move {
                let mut staged = Self::prepare_step(session, index).await?;
                if let StagedPayload::CacheLookup(action) = staged.payload {
                    let uploaded = Box::pin(Self::stage_input_cas(session, &action)).await?;
                    staged.payload = action.finish(uploaded, None);
                }
                Ok(staged)
            })
            .await
            .map_err(|e| protocol(e.to_string()))?
    }

    async fn stage_for_execution(
        &self,
        session: &mut Self::Session,
        index: usize,
    ) -> Result<ActionChainStage<Self::Staged>, Self::Error> {
        let native_scope = session.inputs.clone();
        let staged = native_scope
            .run_while_active(Self::prepare_step(session, index))
            .await
            .map_err(|e| protocol(e.to_string()))??;
        if matches!(&staged.payload, StagedPayload::Local(_)) {
            // Stage has already verified any CAS-backed alias input. Commit
            // the local result through the existing ordinal/custody fence.
            self.execute(session, index, staged).await?;
            Ok(ActionChainStage::CompletedLocally)
        } else {
            Ok(ActionChainStage::RequiresExecute(staged))
        }
    }

    async fn probe_action_cache(
        &self,
        session: &mut Self::Session,
        index: usize,
        mut staged: Self::Staged,
    ) -> Result<ActionChainCacheProbe<Self::Staged>, Self::Error> {
        let native_scope = session.inputs.clone();
        native_scope
            .run_while_active(async move {
                staged.validate(session, index)?;
                let (command, identity, completion) = match &staged.payload {
                    StagedPayload::CacheLookup(action) => (
                        &action.bound.command,
                        &action.identity,
                        action.completion.as_deref(),
                    ),
                    StagedPayload::Remote {
                        command,
                        identity,
                        action_cache: None,
                        completion,
                        ..
                    } => (command, identity, completion.as_deref()),
                    StagedPayload::Remote { .. } => {
                        return Err(protocol("staged action cache was already probed"));
                    }
                    StagedPayload::Local(_) => return Ok(ActionChainCacheProbe::Deferred(staged)),
                };
                let alias = completion.and_then(NativeSupportCompletion::alias);
                let action_cache = Box::pin(lookup_action_cache(
                    &session.cache,
                    command,
                    identity,
                    Vec::new(),
                    false,
                    completion.map_or(
                        OutputExpectation::Declared,
                        NativeSupportCompletion::output_expectation,
                    ),
                ))
                .await?;
                let hit = matches!(&action_cache, ActionCacheLookup::Hit(_));
                if hit && let Some(alias) = alias {
                    alias.verify_generated_target(session).await?;
                }
                staged.payload = match staged.payload {
                    StagedPayload::CacheLookup(action) => {
                        let uploaded = if hit {
                            Vec::new()
                        } else {
                            // Core rechecks the source certificate after this
                            // input transfer and before the miss can execute.
                            // Keep the transfer state separate from the
                            // enclosing command future. Hits allocate none
                            // of the upload or readback state.
                            Box::pin(Self::stage_input_cas(session, &action)).await?
                        };
                        action.finish(uploaded, Some(action_cache))
                    }
                    StagedPayload::Remote {
                        command,
                        identity,
                        uploaded,
                        completion,
                        ..
                    } => StagedPayload::Remote {
                        command,
                        identity,
                        uploaded,
                        action_cache: Some(action_cache),
                        completion,
                    },
                    StagedPayload::Local(_) => unreachable!("local stages have no cache probe"),
                };
                if hit {
                    Ok(ActionChainCacheProbe::Hit(staged))
                } else {
                    Ok(ActionChainCacheProbe::Miss(staged))
                }
            })
            .await
            .map_err(|e| protocol(e.to_string()))?
    }

    async fn execute(
        &self,
        session: &mut Self::Session,
        index: usize,
        staged: Self::Staged,
    ) -> Result<(), Self::Error> {
        if Self::execute_step(session, index, staged, false)
            .await?
            .is_some()
        {
            unreachable!("only requested builds accept completed action failures");
        }
        Ok(())
    }

    async fn execute_requested(
        &self,
        session: &mut Self::Session,
        index: usize,
        staged: Self::Staged,
    ) -> Result<Option<CompletedActionFailure>, Self::Error> {
        Self::execute_step(session, index, staged, true).await
    }

    async fn finish(&self, session: Self::Session) -> Result<Self::Output, Self::Error> {
        let native_scope = session.inputs.clone();
        native_scope
            .run_while_active(async move {
                session
                    .inputs
                    .check_active()
                    .map_err(|e| protocol(e.to_string()))?;
                if session.results.len() != session.templates.len() || session.results.is_empty() {
                    return Err(protocol("chain did not complete every prerequisite"));
                }
                Ok(ActionChainRemoteResult {
                    selected: session
                        .inputs
                        .plan()
                        .map_err(command_error)?
                        .selected_action()
                        .map(|_| session.results.len() - 1),
                    results: session.results,
                })
            })
            .await
            .map_err(|e| protocol(e.to_string()))?
    }
}

impl ActionChainReapiTransport {
    async fn prepare_step(
        session: &ActionChainReapiSession,
        index: usize,
    ) -> Result<StagedChainAction, RemoteExecutionError> {
        session
            .inputs
            .check_active()
            .map_err(|e| protocol(e.to_string()))?;
        if index != session.results.len() {
            return Err(protocol("chain staging is out of order"));
        }
        let template = session
            .templates
            .get(index)
            .ok_or_else(|| protocol("unknown chain step"))?;
        let payload = match template {
            Template::Runfiles(result) => StagedPayload::Local(result.clone()),
            Template::RunfilesManifest(mapping) => {
                StagedPayload::CacheLookup(Box::new(mapping.bind()))
            }
            Template::RunfilesSymlinkTree(tree) => {
                StagedPayload::CacheLookup(Box::new(tree.bind(&session.results)?))
            }
            Template::VirtualRunfilesTree(tree) => {
                StagedPayload::CacheLookup(Box::new(tree.bind(&session.results)?))
            }
            Template::ArtifactSymlink(alias) if alias.uses_worker() => {
                let (bound, alias) = alias.bind_worker(&session.results)?;
                StagedPayload::CacheLookup(Box::new(LookupAction::new(
                    bound,
                    Some(Box::new(NativeSupportCompletion::Alias(alias))),
                )))
            }
            Template::ArtifactSymlink(alias) => {
                StagedPayload::Local(artifact_symlink::stage(alias, session).await?)
            }
            Template::Write(_) | Template::Spawn { .. } => {
                let bound = template.bind(&session.results)?;
                StagedPayload::CacheLookup(Box::new(LookupAction::new(bound, None)))
            }
        };
        Ok(StagedChainAction {
            session: session.identity.clone(),
            index,
            payload,
        })
    }

    async fn stage_input_cas(
        session: &ActionChainReapiSession,
        action: &LookupAction,
    ) -> Result<Vec<ReapiDigest>, RemoteExecutionError> {
        session
            .inputs
            .check_active()
            .map_err(|e| protocol(e.to_string()))?;
        let LookupAction {
            bound, identity, ..
        } = action;
        let blobs = bound
            .tree
            .directory_blobs()
            .iter()
            .chain(bound.tree.inline_blobs())
            .cloned()
            .chain([
                ReapiBlob::from_bytes(bound.command.serialized()),
                ReapiBlob::from_bytes(identity.action_bytes().to_vec()),
            ])
            .map(|blob| (blob.digest().clone(), blob))
            .collect::<BTreeMap<_, _>>();
        let required = bound
            .tree
            .entries()
            .iter()
            .map(|entry| entry.digest().clone())
            .chain(blobs.keys().cloned())
            .collect();
        let missing = session
            .cache
            .find_missing(&required)
            .await
            .map_err(cache_error)?;
        // Check CAS-only provenance first, even when the digest also has local bytes.
        session
            .inputs
            .check_active()
            .map_err(|e| protocol(e.to_string()))?;
        for digest in &missing {
            session
                .inputs
                .check_active()
                .map_err(|e| protocol(e.to_string()))?;
            if bound.generated.contains(digest) {
                return Err(RemoteExecutionError::MissingBlobData {
                    digest: digest.clone(),
                });
            }
        }
        session
            .inputs
            .check_active()
            .map_err(|e| protocol(e.to_string()))?;
        let mut remaining = missing.iter().peekable();
        while let Some(digest) = remaining.next() {
            session
                .inputs
                .check_active()
                .map_err(|e| protocol(e.to_string()))?;
            if let Some(blob) = blobs.get(digest) {
                let mut inline = [blob; CacheClient::MAX_INLINE_UPLOAD_BLOBS];
                let mut count = 1;
                while count < inline.len() {
                    let Some(blob) = remaining.peek().and_then(|digest| blobs.get(*digest)) else {
                        break;
                    };
                    inline[count] = blob;
                    count += 1;
                    let _ = remaining.next();
                }
                session
                    .cache
                    .upload_missing_checked(&inline[..count], || {
                        session
                            .inputs
                            .check_active()
                            .map_err(|error| CacheError::Source(error.to_string()))
                    })
                    .await
                    .map_err(cache_error)?;
            } else if let Some(bytes) = bound.local.get(digest) {
                session
                    .cache
                    .upload_reader_verified(digest, std::io::Cursor::new(bytes.clone()))
                    .await
                    .map_err(cache_error)?;
            } else if let Some(index) = bound.sources.get(digest) {
                let file = session
                    .inputs
                    .open_source(*index)
                    .map_err(|error| protocol(error.to_string()))?;
                session
                    .cache
                    .upload_reader_verified(digest, file.into_async())
                    .await
                    .map_err(cache_error)?;
                #[cfg(test)]
                if let Some(probe) = session
                    .readback_probe
                    .as_ref()
                    .filter(|probe| &probe.digest == digest)
                {
                    probe
                        .source_uploads
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            } else {
                return Err(RemoteExecutionError::MissingBlobData {
                    digest: digest.clone(),
                });
            }
        }
        session
            .inputs
            .with_drained_source_readers(async {
                #[cfg(test)]
                if let Some(probe) = &session.readback_probe {
                    return probe
                        .verify_required(&session.cache, &session.inputs, &required)
                        .await;
                }
                session
                    .cache
                    .verify_required_blobs_with_worker(
                        &required,
                        session.inputs.readback_activity(),
                        |bytes| session.inputs.try_reserve_readback_worker(bytes),
                    )
                    .await
                    .map_err(cache_error)
            })
            .await
            .map_err(|e| protocol(e.to_string()))??;
        session
            .inputs
            .check_active()
            .map_err(|e| protocol(e.to_string()))?;
        Ok(missing.into_iter().collect())
    }

    async fn execute_step(
        session: &mut ActionChainReapiSession,
        index: usize,
        staged: StagedChainAction,
        requested: bool,
    ) -> Result<Option<CompletedActionFailure>, RemoteExecutionError> {
        let native_scope = session.inputs.clone();
        native_scope
            .run_while_active(async move {
                session
                    .inputs
                    .check_active()
                    .map_err(|e| protocol(e.to_string()))?;
                staged.validate(session, index)?;
                let result = match staged.payload {
                    StagedPayload::Local(result) => result,
                    StagedPayload::CacheLookup(_) => {
                        return Err(protocol("remote cache lookup stage was not probed"));
                    }
                    StagedPayload::Remote {
                        command,
                        identity,
                        uploaded,
                        action_cache,
                        completion,
                    } => {
                        match execute_staged_metadata(
                            &session.config,
                            &command,
                            &identity,
                            &session.cache,
                            session.channel.clone(),
                            uploaded,
                            MetadataExecution {
                                requested,
                                action_cache,
                                output_expectation: completion.as_deref().map_or(
                                    OutputExpectation::Declared,
                                    NativeSupportCompletion::output_expectation,
                                ),
                            },
                        )
                        .await?
                        {
                            StagedExecution::Succeeded(result) => match completion {
                                Some(completion) => completion.complete(result)?,
                                None => ActionChainStepResult::Remote(result),
                            },
                            StagedExecution::Failed(failure) => {
                                // run_while_active rechecks the original
                                // scope as this result crosses back to Core.
                                return Ok(Some(failure));
                            }
                        }
                    }
                };
                session
                    .inputs
                    .check_active()
                    .map_err(|e| protocol(e.to_string()))?;
                session.results.push(result);
                Ok(None)
            })
            .await
            .map_err(|e| protocol(e.to_string()))?
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod requested_tests;

#[cfg(test)]
mod local_results_tests;

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod runfiles_tests;

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod files_to_run_tests;

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod artifact_symlink_tests;

#[cfg(all(test, target_os = "linux"))]
mod bootstrap_action_witness;

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod original_repository_tests;

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod readback_endpoint;

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod readback_retirement_tests;

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod source_snapshot_tests;
