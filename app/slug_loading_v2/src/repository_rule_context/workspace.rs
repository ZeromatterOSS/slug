//! Pure prefix replay for the general original repository-rule route.
use slug_bzlmod_v2::REPOSITORY_WORKSPACE_FILE_FRONTIER_BYTES;
use slug_bzlmod_v2::REPOSITORY_WORKSPACE_FILE_FRONTIER_LIMIT;
use slug_bzlmod_v2::RepositoryMaterializationEpochEntry;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryWorkspaceArgument;
use slug_bzlmod_v2::RepositoryWorkspaceBody;
use slug_bzlmod_v2::RepositoryWorkspaceEnvironmentValue;
use slug_bzlmod_v2::RepositoryWorkspaceError;
use slug_bzlmod_v2::RepositoryWorkspaceExecute;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceReadView;
use slug_bzlmod_v2::RepositoryWorkspaceReadViewManifest;
use slug_bzlmod_v2::RepositoryWorkspaceRealization;
use slug_bzlmod_v2::RepositoryWorkspaceReservation;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceResult;
use slug_bzlmod_v2::RepositoryWorkspaceState;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::ResolvedPathState;

use super::*;

#[path = "workspace/symlink.rs"]
mod symlink;
pub(super) use symlink::create as symlink;

#[path = "workspace/body_text.rs"]
mod body_text;
pub(super) use body_text::latin1_text as body_latin1_text;
pub(super) use body_text::template_input;

#[path = "workspace/bindings.rs"]
pub(crate) mod bindings;
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(super) struct WorkspaceInput {
    observed: Arc<slug_bzlmod_v2::RepositoryWorkspaceTranscriptObservation>,
    bindings: bindings::PreparedRepositoryWorkspaceBindings,
}
impl WorkspaceInput {
    pub(super) fn new(
        observed: Arc<slug_bzlmod_v2::RepositoryWorkspaceTranscriptObservation>,
        demand: RepositoryWorkspaceReservationDemand,
    ) -> Result<Self, RepositoryRuleInvocationError> {
        let transcript = observed
            .transcript()
            .ok_or(RepositoryRuleInvocationError::WorkspaceReplay)?;
        if !demand.matches(transcript.reservation())
            || observed.context().workspace() != transcript.reservation().workspace()
            || observed.context().limits() != transcript.reservation().limits()
        {
            return Err(RepositoryRuleInvocationError::WorkspaceReplay);
        }
        Ok(Self {
            observed,
            bindings: SmallMap::new(),
        })
    }
    pub(super) fn context(&self) -> &Arc<slug_bzlmod_v2::RepositoryWorkspaceContext> {
        self.observed.context()
    }
    pub(super) fn with_bindings(
        mut self,
        bindings: bindings::PreparedRepositoryWorkspaceBindings,
    ) -> Self {
        self.bindings = bindings;
        self
    }
}
#[derive(Debug, Allocative)]
struct PendingFileWrites {
    first: Arc<slug_bzlmod_v2::RepositoryWorkspaceRequest>,
    tail: Vec<RepositoryWorkspaceOperation>,
    bytes: usize,
}

#[cfg(test)]
#[derive(Debug, Default, PartialEq, Eq, Allocative)]
pub(super) struct ConsumedInputs {
    pub(super) label_paths: PreparedRepositoryLabelPaths,
    pub(super) label_reads: PreparedRepositoryLabelSources,
    pub(super) host_reads: SmallMap<NormalizedAbsolutePath, Arc<[u8]>>,
    pub(super) host_paths: PreparedRepositoryHostPaths,
    #[allocative(skip)]
    pub(super) which_candidates: PreparedRepositoryWhichCandidates,
}

#[derive(Debug, Allocative)]
pub(super) struct WorkspaceReplay {
    input: WorkspaceInput,
    transcript: RepositoryWorkspaceTranscript,
    index: usize,
    pending_files: Option<PendingFileWrites>,
    state: Arc<RepositoryWorkspaceState>,
    directory_result_bytes: usize,
    declarations:
        SmallMap<slug_identity_v2::CanonicalRepoName, RepositoryMaterializationEpochEntry>,
    sources: SmallMap<
        slug_identity_v2::CanonicalRepoName,
        slug_bzlmod_v2::RepositorySourceSnapshotState,
    >,
    #[cfg(test)]
    pub(super) consumed_inputs: ConsumedInputs,
    #[allocative(skip)]
    pub(super) error: Option<RepositoryRuleInvocationError>,
}
impl WorkspaceReplay {
    pub(super) fn new(input: &WorkspaceInput) -> Self {
        let transcript = input
            .observed
            .transcript()
            .expect("validated workspace input")
            .clone();
        Self {
            state: transcript.initial().clone(),
            transcript,
            input: input.clone(),
            index: 0,
            pending_files: None,
            directory_result_bytes: 0,
            declarations: SmallMap::new(),
            sources: SmallMap::new(),
            #[cfg(test)]
            consumed_inputs: ConsumedInputs::default(),
            error: None,
        }
    }
    pub(super) fn reservation(&self) -> &Arc<RepositoryWorkspaceReservation> {
        self.transcript.reservation()
    }
    pub(super) fn file(
        &mut self,
        path: CompactString,
        content: &[u8],
        mode: u16,
    ) -> Result<bool, RepositoryRuleInvocationError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if let Some(pending) = &mut self.pending_files {
            let bytes = pending.bytes.saturating_add(content.len());
            if bytes > REPOSITORY_WORKSPACE_FILE_FRONTIER_BYTES
                || pending.tail.len() == REPOSITORY_WORKSPACE_FILE_FRONTIER_LIMIT - 1
            {
                return self.flush_files().map(|()| false);
            }
            pending.bytes = bytes;
            pending.tail.push(RepositoryWorkspaceOperation::File {
                path,
                body: Arc::<[u8]>::from(content).into(),
                mode,
            });
            return Ok(true);
        }
        // A replay can borrow the recorded body after checking the exact
        // operand bytes. The ordinary request and predecessor checks still run.
        let record = self.transcript.records().get(self.index);
        let recorded_body = record.and_then(|record| {
            let RepositoryWorkspaceOperation::File {
                path: recorded_path,
                body,
                mode: recorded_mode,
            } = record.request().operation()
            else {
                return None;
            };
            (*recorded_mode == mode && recorded_path == &path && body.equals_slice(content))
                .then_some(body)
        });
        #[cfg(feature = "native-probe-observer")]
        if recorded_body.is_some() {
            REPLAY_FILE_BODIES[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            REPLAY_FILE_BODIES[1].fetch_add(content.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        let body = recorded_body.map_or_else(|| Arc::<[u8]>::from(content).into(), Dupe::dupe);
        let operation = RepositoryWorkspaceOperation::File { path, body, mode };
        if record.is_some() || content.len() > REPOSITORY_WORKSPACE_FILE_FRONTIER_BYTES {
            return self.replay(operation).map(|_| false);
        }
        let first = self.request(operation)?;
        self.pending_files = Some(PendingFileWrites {
            first,
            tail: Vec::new(),
            bytes: content.len(),
        });
        Ok(true)
    }

    pub(super) fn flush_files(&mut self) -> Result<(), RepositoryRuleInvocationError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if let Some(files) = self.pending_files.take() {
            return Err(RepositoryRuleInvocationError::WorkspaceNeed(
                self.demand(files.first, files.tail)?,
            ));
        }
        Ok(())
    }

    fn request(
        &self,
        operation: RepositoryWorkspaceOperation,
    ) -> Result<Arc<slug_bzlmod_v2::RepositoryWorkspaceRequest>, RepositoryRuleInvocationError>
    {
        let request = self
            .transcript
            .request_at(self.index, operation)
            .map_err(RepositoryRuleInvocationError::Workspace)?;
        if request.predecessor() != &self.state {
            return Err(RepositoryRuleInvocationError::WorkspaceReplay);
        }
        Ok(Arc::new(request))
    }

    fn demand(
        &self,
        request: Arc<slug_bzlmod_v2::RepositoryWorkspaceRequest>,
        tail: Vec<RepositoryWorkspaceOperation>,
    ) -> Result<Arc<RepositoryWorkspaceOperationDemand>, RepositoryRuleInvocationError> {
        if self.input.observed.is_published() {
            return Err(RepositoryRuleInvocationError::WorkspaceReplay);
        }
        let demand = RepositoryWorkspaceOperationDemand::new_with_source_context(
            request,
            self.declarations
                .values()
                .cloned()
                .collect::<Vec<_>>()
                .into(),
            self.sources.values().cloned().collect::<Vec<_>>().into(),
            self.input.observed.context(),
        )
        .map_err(RepositoryRuleInvocationError::Workspace)?
        .with_file_tail(tail);
        Ok(Arc::new(demand))
    }

    pub(super) fn replay(
        &mut self,
        operation: RepositoryWorkspaceOperation,
    ) -> Result<RepositoryWorkspaceResult, RepositoryRuleInvocationError> {
        self.flush_files()?;
        let request = self.request(operation)?;
        let Some(record) = self.transcript.records().get(self.index) else {
            return Err(RepositoryRuleInvocationError::WorkspaceNeed(
                self.demand(request, Vec::new())?,
            ));
        };
        if record.request() != request.as_ref() {
            return Err(RepositoryRuleInvocationError::WorkspaceReplay);
        }
        self.state = record.next().clone();
        self.index += 1;
        Ok(record.result().clone())
    }
    pub(super) fn finish(
        &self,
    ) -> Result<RepositoryWorkspaceRealization, RepositoryRuleInvocationError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        self.transcript
            .realize(self.index)
            .map_err(RepositoryRuleInvocationError::Workspace)
    }
    fn declare(
        &mut self,
        path: &HostRepositoryLabelPathValue,
        repository: Option<&slug_identity_v2::CanonicalRepoName>,
    ) -> Result<(), RepositoryRuleInvocationError> {
        let instance = match path.namespace() {
            PathObservationNamespace::Materialization(instance)
                if instance == self.reservation().instance() =>
            {
                if !path
                    .path()
                    .as_path()
                    .starts_with(self.reservation().display_root().as_path())
                    || repository.is_some_and(|repo| repo != self.reservation().repository())
                {
                    return Err(RepositoryRuleInvocationError::WorkspaceReplay);
                }
                return Ok(());
            }
            PathObservationNamespace::Materialization(instance) => Some(instance),
            PathObservationNamespace::Host => None,
        };
        let Some(repository) = repository else {
            return if instance.is_none() {
                Ok(())
            } else {
                Err(RepositoryRuleInvocationError::WorkspaceUnsupported)
            };
        };
        self.flush_files()?;
        let binding = self
            .input
            .bindings
            .get(repository)
            .ok_or(RepositoryRuleInvocationError::WorkspaceReplay)?;
        if binding.repository() != repository {
            return Err(RepositoryRuleInvocationError::WorkspaceReplay);
        }
        binding.validate_path(
            self.reservation().workspace(),
            self.reservation().lease(),
            self.input.observed.context().request_lease(),
            path,
        )?;
        if let bindings::RepositoryWorkspaceSourceBinding::Source(source) = binding {
            if self.declarations.contains_key(repository) {
                return Err(RepositoryRuleInvocationError::WorkspaceReplay);
            }
            if let Some(previous) = self.sources.get(repository) {
                if previous != source {
                    return Err(RepositoryRuleInvocationError::WorkspaceReplay);
                }
            } else {
                if self.declarations.len() + self.sources.len() == 128 {
                    return Err(RepositoryRuleInvocationError::ExecuteLimit);
                }
                self.sources.insert(repository.clone(), source.clone());
            }
            return Ok(());
        }
        let bindings::RepositoryWorkspaceSourceBinding::Materialized(entry) = binding else {
            unreachable!()
        };
        if self.sources.contains_key(repository) {
            return Err(RepositoryRuleInvocationError::WorkspaceReplay);
        }
        if let Some(previous) = self.declarations.get(&entry.request.id.canonical_repo) {
            if previous != entry {
                return Err(RepositoryRuleInvocationError::WorkspaceReplay);
            }
        } else {
            if self.declarations.len() + self.sources.len() == 128 {
                return Err(RepositoryRuleInvocationError::ExecuteLimit);
            }
            self.declarations
                .insert(entry.request.id.canonical_repo.clone(), entry.clone());
        }
        Ok(())
    }
    fn manifest(
        &self,
    ) -> Result<RepositoryWorkspaceReadViewManifest, RepositoryRuleInvocationError> {
        let mut views = Vec::with_capacity(self.declarations.len() + self.sources.len());
        for source in self.sources.values() {
            views.push(
                RepositoryWorkspaceReadView::from_source(source.clone())
                    .map_err(RepositoryRuleInvocationError::Workspace)?,
            );
        }
        for entry in self.declarations.values() {
            let RepositoryMaterializationKind::GeneralWorkspace(realization) = &entry.request.kind
            else {
                return Err(RepositoryRuleInvocationError::WorkspaceUnsupported);
            };
            entry
                .request
                .validate_general_workspace_binding()
                .map_err(RepositoryRuleInvocationError::Workspace)?;
            views.push(
                RepositoryWorkspaceReadView::new(
                    entry.request.repo_spec.clone(),
                    realization.final_state().clone(),
                )
                .map_err(RepositoryRuleInvocationError::Workspace)?,
            );
        }
        RepositoryWorkspaceReadViewManifest::new(self.reservation(), views)
            .map_err(RepositoryRuleInvocationError::Workspace)
    }
}
pub(super) fn register(
    state: &RepositoryRuleInvocationState,
    path: &HostRepositoryLabelPathValue,
    repository: Option<&slug_identity_v2::CanonicalRepoName>,
) -> Result<(), RepositoryRuleInvocationError> {
    if let Some(replay) = &state.workspace {
        replay
            .lock()
            .expect("workspace replay poisoned")
            .declare(path, repository)?;
    }
    Ok(())
}
pub(super) fn file_barrier(
    state: &RepositoryRuleInvocationState,
) -> Result<(), RepositoryRuleInvocationError> {
    match &state.workspace {
        Some(replay) => replay
            .lock()
            .expect("workspace replay poisoned")
            .flush_files(),
        None => Ok(()),
    }
}
pub(super) fn replay(
    state: &RepositoryRuleInvocationState,
    operation: RepositoryWorkspaceOperation,
) -> anyhow::Result<RepositoryWorkspaceResult> {
    state
        .workspace
        .as_ref()
        .ok_or_else(|| state.fail(RepositoryRuleInvocationError::WorkspaceReplay))?
        .lock()
        .expect("workspace replay poisoned")
        .replay(operation)
        .map_err(|error| state.fail(error))
}

/// List the current accepted prefix. The complete snapshot already owns the
/// names and link destinations, so a listing adds no native read or replay row.
pub(super) fn readdir<'v>(
    state: &RepositoryRuleInvocationState,
    value: Value<'v>,
    watch: &str,
    heap: Heap<'v>,
) -> anyhow::Result<Value<'v>> {
    let unsupported = || state.fail(RepositoryRuleInvocationError::WorkspaceUnsupported);
    let Some(RepositoryStarlarkPath::Workspace {
        absolute,
        relative,
        replay,
    }) = RepositoryStarlarkPath::from_value(value)
    else {
        return Err(unsupported());
    };
    if !state
        .workspace
        .as_ref()
        .is_some_and(|active| Arc::ptr_eq(active, replay))
    {
        return Err(unsupported());
    }
    let mut active = replay.lock().expect("workspace replay poisoned");
    active.flush_files().map_err(|error| state.fail(error))?;
    let prefix = active.state.clone();
    let reservation = prefix.reservation();
    let limit = reservation.limits().metadata_bytes();
    let checked = |bytes| {
        (bytes <= limit)
            .then_some(())
            .ok_or(RepositoryWorkspaceError::RetentionLimit)
    };
    let workspace_error = |error| state.fail(RepositoryRuleInvocationError::Workspace(error));
    checked(
        prefix
            .resolution_anchor_storage_bytes()
            .map_err(workspace_error)?,
    )
    .map_err(workspace_error)?;
    let resolved = prefix
        .resolve_path_with_work(relative, |_| Ok(()), checked)
        .map_err(workspace_error)?
        .map_err(workspace_error)?;
    if !matches!(resolved.state(), ResolvedPathState::Present(stat) if stat.kind() == PathNodeKind::Directory)
    {
        anyhow::bail!(
            "can't readdir(), not a directory: {}",
            absolute.as_path().display()
        );
    }
    if resolved.content_origin().namespace()
        != PathObservationNamespace::Materialization(reservation.instance())
    {
        return Err(unsupported());
    }
    match watch {
        "auto" | "no" => {}
        "yes" => anyhow::bail!(
            "can't watch a path inside the repository being fetched: {}",
            absolute.as_path().display()
        ),
        _ => anyhow::bail!("invalid watch mode: {watch}"),
    }
    let directory = resolved
        .real_path()
        .as_path()
        .strip_prefix(reservation.display_root().as_path())
        .ok()
        .and_then(Path::to_str)
        .ok_or_else(unsupported)?;
    let entry_prefix = if directory.is_empty() {
        CompactString::default()
    } else {
        compact_str::format_compact!("{directory}/")
    };
    let entries = prefix.entries();
    let start = entries.partition_point(|entry| entry.path() < entry_prefix.as_str());
    let children = entries[start..]
        .iter()
        .map_while(|entry| entry.path().strip_prefix(entry_prefix.as_str()))
        .filter(|name| !name.is_empty() && !name.contains('/'));
    // Preflight the list and its path owners before allocating. The attempt
    // keeps the objects until its Starlark heap retires.
    let retention = || workspace_error(RepositoryWorkspaceError::RetentionLimit);
    let mut remaining = limit
        .checked_sub(active.directory_result_bytes)
        .and_then(|bytes| bytes.checked_sub(std::mem::size_of::<Vec<Value>>()))
        .ok_or_else(retention)?;
    let mut count = 0;
    for name in children.clone() {
        let absolute_len = absolute.as_path().as_os_str().len() + 1 + name.len();
        if absolute_len > 4096 {
            return Err(state.fail(RepositoryRuleInvocationError::PathArgument));
        }
        let bytes = 4 * (absolute_len + relative.len() + 1 + name.len())
            + std::mem::size_of::<RepositoryStarlarkPath>()
            + 16 * std::mem::size_of::<usize>();
        remaining = remaining.checked_sub(bytes).ok_or_else(retention)?;
        count += 1;
    }
    active.directory_result_bytes = limit - remaining;
    drop(active);

    let mut values = Vec::with_capacity(count);
    for name in children {
        let absolute = NormalizedAbsolutePath::new(absolute.as_path().join(name))
            .map_err(|_| state.fail(RepositoryRuleInvocationError::PathArgument))?;
        let relative = if relative.is_empty() {
            CompactString::new(name)
        } else {
            compact_str::format_compact!("{relative}/{name}")
        };
        values.push(heap.alloc_simple(RepositoryStarlarkPath::Workspace {
            absolute,
            relative,
            replay: replay.clone(),
        }));
    }
    Ok(heap.alloc(AllocList(values)))
}

pub(super) fn path(
    state: &RepositoryRuleInvocationState,
    input: &str,
) -> Result<RepositoryStarlarkPath, RepositoryRuleInvocationError> {
    let replay = state
        .workspace
        .as_ref()
        .ok_or(RepositoryRuleInvocationError::WorkspaceReplay)?;
    let root = replay
        .lock()
        .expect("workspace replay poisoned")
        .reservation()
        .display_root()
        .clone();
    let absolute = if Path::new(input).is_absolute() {
        NormalizedAbsolutePath::new(input)
            .map_err(|_| RepositoryRuleInvocationError::PathArgument)?
    } else {
        NormalizedAbsolutePath::new(root.as_path().join(input))
            .map_err(|_| RepositoryRuleInvocationError::PathArgument)?
    };
    let relative = absolute
        .as_path()
        .strip_prefix(root.as_path())
        .map_err(|_| RepositoryRuleInvocationError::WorkspaceUnsupported)?;
    let relative = relative
        .to_str()
        .ok_or(RepositoryRuleInvocationError::PathArgument)?;
    if relative.len() + root.as_path().as_os_str().len() + 1 > 4096 {
        return Err(RepositoryRuleInvocationError::PathArgument);
    }
    let relative = CompactString::new(relative);
    Ok(RepositoryStarlarkPath::Workspace {
        absolute,
        relative,
        replay: replay.clone(),
    })
}
/// Own Labels resolve against the reserved root, without a terminal self-cycle.
pub(super) fn resolve_label(
    state: &RepositoryRuleInvocationState,
    address: &RepositoryLabelPathAddress,
) -> Result<HostRepositoryLabelPathValue, RepositoryRuleInvocationError> {
    let replay = state
        .workspace
        .as_ref()
        .ok_or(RepositoryRuleInvocationError::WorkspaceReplay)?;
    let selected = replay
        .lock()
        .expect("workspace replay poisoned")
        .reservation()
        .clone();
    if address.repo() == selected.repository() {
        let absolute = NormalizedAbsolutePath::new(
            selected
                .display_root()
                .as_path()
                .join(address.package().as_str())
                .join(address.target().as_str()),
        )
        .map_err(|_| RepositoryRuleInvocationError::PathArgument)?;
        if absolute.as_path().as_os_str().len() > 4096 {
            return Err(RepositoryRuleInvocationError::PathArgument);
        }
        return HostRepositoryLabelPathValue::new(
            absolute,
            PathObservationNamespace::Materialization(selected.instance()),
        )
        .map_err(|_| RepositoryRuleInvocationError::PathArgument);
    }
    let path = state
        .prepared_paths
        .get(address)
        .ok_or_else(|| RepositoryRuleInvocationError::LabelPathNeed(address.clone()))?;
    register(state, path, Some(address.repo()))?;
    #[cfg(test)]
    replay
        .lock()
        .expect("workspace replay poisoned")
        .consumed_inputs
        .label_paths
        .insert(address.clone(), path.clone());
    Ok(path.clone())
}
pub(super) fn own_relative(
    state: &RepositoryRuleInvocationState,
    value: Value<'_>,
) -> Result<CompactString, RepositoryRuleInvocationError> {
    if let Some(text) = value.unpack_str() {
        let RepositoryStarlarkPath::Workspace { relative, .. } = path(state, text)? else {
            unreachable!()
        };
        return Ok(relative);
    }
    if let Some(RepositoryStarlarkPath::Workspace {
        relative, replay, ..
    }) = RepositoryStarlarkPath::from_value(value)
    {
        if state
            .workspace
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, replay))
        {
            return Ok(relative.clone());
        }
    }
    if let Some(label) = StarlarkLabel::from_value(value) {
        let address = RepositoryLabelPathAddress::from_label(label.canonical());
        let resolved = resolve_label(state, &address)?;
        let instance = state
            .workspace
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .reservation()
            .instance();
        if resolved.namespace() != PathObservationNamespace::Materialization(instance) {
            return Err(RepositoryRuleInvocationError::WorkspaceUnsupported);
        }
        let own = path(state, resolved.path_str())?;
        if let RepositoryStarlarkPath::Workspace { relative, .. } = own {
            return Ok(relative);
        }
    }
    Err(RepositoryRuleInvocationError::PathArgument)
}
pub(super) fn read_bytes(
    state: &RepositoryRuleInvocationState,
    value: Value<'_>,
) -> anyhow::Result<(HostRepositoryLabelPathValue, RepositoryWorkspaceBody)> {
    #[cfg(test)]
    let workspace_replay = state.workspace.as_ref().expect("General workspace read");
    let own = match own_relative(state, value) {
        Ok(relative) => Some(relative),
        Err(
            RepositoryRuleInvocationError::WorkspaceUnsupported
            | RepositoryRuleInvocationError::PathArgument,
        ) => None,
        Err(error) => return Err(state.fail(error)),
    };
    if let Some(relative) = own {
        let selected = state
            .workspace
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .reservation()
            .clone();
        let resolved = HostRepositoryLabelPathValue::new(
            NormalizedAbsolutePath::new(selected.display_root().as_path().join(relative.as_str()))
                .map_err(|_| state.fail(RepositoryRuleInvocationError::PathArgument))?,
            PathObservationNamespace::Materialization(selected.instance()),
        )
        .map_err(|_| state.fail(RepositoryRuleInvocationError::PathArgument))?;
        return match replay(state, RepositoryWorkspaceOperation::Read(relative))? {
            RepositoryWorkspaceResult::Read(body) => Ok((resolved, body)),
            _ => Err(state.fail(RepositoryRuleInvocationError::WorkspaceReplay)),
        };
    }
    let host = if let Some(text) = value.unpack_str() {
        Path::new(text)
            .is_absolute()
            .then(|| NormalizedAbsolutePath::new(text).ok())
            .flatten()
    } else {
        match RepositoryStarlarkPath::from_value(value) {
            Some(RepositoryStarlarkPath::Host { path, .. }) => Some(path.clone()),
            Some(RepositoryStarlarkPath::Which(path)) => Some(path.path().clone()),
            _ => None,
        }
    };
    if let Some(path) = host {
        if path.as_path().starts_with("/__slug_repositories__") {
            return Err(state.fail(RepositoryRuleInvocationError::WorkspaceUnsupported));
        }
        let bytes = state
            .prepared_host_reads
            .get(&path)
            .ok_or_else(|| state.fail(RepositoryRuleInvocationError::HostReadNeed(path.clone())))?;
        let resolved = HostRepositoryLabelPathValue::new(path, PathObservationNamespace::Host)
            .map_err(|_| state.fail(RepositoryRuleInvocationError::PathArgument))?;
        #[cfg(test)]
        workspace_replay
            .lock()
            .expect("workspace replay poisoned")
            .consumed_inputs
            .host_reads
            .insert(resolved.path().clone(), bytes.clone());
        return Ok((resolved, bytes.clone().into()));
    }
    let address = if let Some(label) = StarlarkLabel::from_value(value) {
        RepositoryLabelPathAddress::from_label(label.canonical())
    } else if let Some(RepositoryStarlarkPath::Label { address, .. }) =
        RepositoryStarlarkPath::from_value(value)
    {
        address.clone()
    } else {
        return Err(state.fail(RepositoryRuleInvocationError::WorkspaceUnsupported));
    };
    let resolved = resolve_label(state, &address).map_err(|error| state.fail(error))?;
    let Some(body) = state.prepared_sources.get(&address) else {
        return Err(state.fail(RepositoryRuleInvocationError::RepositorySourceNeed(address)));
    };
    #[cfg(test)]
    workspace_replay
        .lock()
        .expect("workspace replay poisoned")
        .consumed_inputs
        .label_reads
        .insert(address, body.clone());
    Ok((resolved, body.clone().into()))
}
pub(super) fn execute<'v>(
    state: &RepositoryRuleInvocationState,
    context: &RepositoryRuleContext,
    arguments: Value<'v>,
    timeout: Value<'v>,
    environment: Value<'v>,
    quiet: bool,
    cwd: &str,
    heap: Heap<'v>,
) -> anyhow::Result<Value<'v>> {
    let values: Vec<_> = if let Some(list) = ListRef::from_value(arguments) {
        list.iter().collect()
    } else if let Some(tuple) = TupleRef::from_value(arguments) {
        tuple.iter().collect()
    } else {
        return Err(state.fail(RepositoryRuleInvocationError::ExecuteArgument));
    };
    if values.is_empty() {
        return Err(state.fail(RepositoryRuleInvocationError::ExecuteArgument));
    }
    if values.iter().any(|value| {
        value.unpack_str().is_none()
            && StarlarkLabel::from_value(*value).is_none()
            && RepositoryStarlarkPath::from_value(*value).is_none()
    }) {
        return Err(state.fail(RepositoryRuleInvocationError::ExecuteArgument));
    }
    let timeout = timeout
        .unpack_i32()
        .filter(|value| *value > 0)
        .ok_or_else(|| state.fail(RepositoryRuleInvocationError::ExecuteOptions))?;
    let environment = DictRef::from_value(environment)
        .ok_or_else(|| state.fail(RepositoryRuleInvocationError::ExecuteOptions))?;
    for (key, _) in environment.iter() {
        if key.unpack_str().is_none_or(|key| key.contains(['\0', '='])) {
            return Err(state.fail(RepositoryRuleInvocationError::ExecuteOptions));
        }
    }
    let mut overrides = SmallMap::new();
    for (key, value) in environment.iter() {
        let value = if value.is_none() {
            RepositoryWorkspaceEnvironmentValue::Remove
        } else {
            RepositoryWorkspaceEnvironmentValue::Override(
                value
                    .unpack_str()
                    .filter(|value| !value.contains('\0'))
                    .ok_or_else(|| state.fail(RepositoryRuleInvocationError::ExecuteOptions))?
                    .into(),
            )
        };
        overrides.insert(key.unpack_str().unwrap().into(), value);
    }
    let mut argv = Vec::with_capacity(values.len());
    for value in values {
        let argument = if let Some(text) = value.unpack_str() {
            RepositoryWorkspaceArgument::String(text.into())
        } else if let Some(label) = StarlarkLabel::from_value(value) {
            let address = RepositoryLabelPathAddress::from_label(label.canonical());
            let resolved = resolve_label(state, &address).map_err(|error| state.fail(error))?;
            RepositoryWorkspaceArgument::Label { address, resolved }
        } else if let Some(value) = RepositoryStarlarkPath::from_value(value) {
            let path = match value {
                RepositoryStarlarkPath::Label { address, path } => {
                    register(state, path, Some(address.repo()))
                        .map_err(|error| state.fail(error))?;
                    path.clone()
                }
                RepositoryStarlarkPath::Which(path) => path.clone(),
                RepositoryStarlarkPath::Host { path, .. } => {
                    HostRepositoryLabelPathValue::new(path.clone(), PathObservationNamespace::Host)
                        .map_err(|_| state.fail(RepositoryRuleInvocationError::ExecuteArgument))?
                }
                RepositoryStarlarkPath::Workspace {
                    absolute, replay, ..
                } => {
                    if !state
                        .workspace
                        .as_ref()
                        .is_some_and(|ours| Arc::ptr_eq(ours, replay))
                    {
                        return Err(state.fail(RepositoryRuleInvocationError::ExecuteArgument));
                    }
                    HostRepositoryLabelPathValue::new(
                        absolute.clone(),
                        PathObservationNamespace::Materialization(
                            replay.lock().unwrap().reservation().instance(),
                        ),
                    )
                    .map_err(|_| state.fail(RepositoryRuleInvocationError::ExecuteArgument))?
                }
                _ => return Err(state.fail(RepositoryRuleInvocationError::ExecuteArgument)),
            };
            RepositoryWorkspaceArgument::Path(path)
        } else {
            return Err(state.fail(RepositoryRuleInvocationError::ExecuteArgument));
        };
        if argument.text().contains('\0') {
            return Err(state.fail(RepositoryRuleInvocationError::ExecuteArgument));
        }
        argv.push(argument);
    }
    let RepositoryStarlarkPath::Workspace { absolute, .. } =
        path(state, cwd).map_err(|error| state.fail(error))?
    else {
        unreachable!()
    };
    let (reservation, manifest) = {
        let replay = state.workspace.as_ref().unwrap().lock().unwrap();
        (
            replay.reservation().clone(),
            replay.manifest().map_err(|error| state.fail(error))?,
        )
    };
    let cwd = HostRepositoryLabelPathValue::new(
        absolute,
        PathObservationNamespace::Materialization(reservation.instance()),
    )
    .map_err(|_| state.fail(RepositoryRuleInvocationError::ExecuteOptions))?;
    let operation = RepositoryWorkspaceExecute::new(
        argv.into(),
        context.snapshot.clone(),
        overrides,
        timeout,
        quiet,
        cwd,
        manifest,
    )
    .map_err(|error| state.fail(RepositoryRuleInvocationError::Workspace(error)))?;
    let operation_index = state.workspace.as_ref().unwrap().lock().unwrap().index;
    let result = match replay(state, RepositoryWorkspaceOperation::Execute(operation))? {
        RepositoryWorkspaceResult::Execute(result) => result,
        _ => return Err(state.fail(RepositoryRuleInvocationError::WorkspaceReplay)),
    };
    if !quiet {
        state.general_events.borrow_mut().push(
            slug_events_v2::EvaluationEvent::RepositoryExecuteOutput {
                command_lease: reservation.lease(),
                operation_index,
                stdout: result.stdout_arc().clone(),
                stderr: result.stderr_arc().clone(),
            },
        );
    }
    Ok(heap.alloc_simple(super::exec_result::ExecResult::new(result)))
}

#[cfg(feature = "native-probe-observer")]
static REPLAY_FILE_BODIES: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

#[cfg(feature = "native-probe-observer")]
pub fn replay_file_bodies_for_diagnostic() -> [u64; 2] {
    REPLAY_FILE_BODIES.each_ref().map(|row| row.load(std::sync::atomic::Ordering::Relaxed))
}
