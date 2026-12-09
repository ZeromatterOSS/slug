//! Private synchronous recorder. Its method table never changes ordinary Pure.
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::SelectedLabelSourceRecipe;
use slug_bzlmod_v2::SelectedScratchOperandSpec;
use slug_bzlmod_v2::SelectedScratchPath;
use slug_bzlmod_v2::SelectedScratchPrefixBuilder;
use slug_bzlmod_v2::SelectedScratchProcessSpec;
use slug_bzlmod_v2::SelectedScratchRead;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;

use super::*;
use crate::module_extension::selected_path::PreparedSelectedLabelPath;
use crate::repository_rule_context::exec_result::ExecResult;
use crate::repository_rule_context::latin1_text;

// Covers the conversion and the copy into the evaluator's heap. Reservations
// last through the pass because the script may retain every returned value.
fn charge_text(
    credit: &mut ImageDescriptorReservation,
    bytes: &[u8],
) -> Result<(), SelectedScratchPrefixError> {
    let utf8 = bytes.len() + bytes.iter().filter(|byte| !byte.is_ascii()).count();
    let charge = utf8
        .checked_mul(3)
        .and_then(|size| size.checked_add(256))
        .ok_or_else(SelectedScratchPrefixError::operational)?;
    credit
        .try_grow(charge)
        .map_err(|_| SelectedScratchPrefixError::operational())
}

pub(super) struct DiscardPrint;
impl PrintHandler for DiscardPrint {
    fn println(&self, _: PrintLocation, _: &str) -> starlark::Result<()> {
        Ok(())
    }
}
#[derive(Debug, Allocative)]
pub(super) struct IssuedLabel {
    pub(super) event: SelectedScratchExternalPath,
    pub(super) recipe: SelectedLabelSourceRecipe,
    pub(super) spelling: ImageChargedPath,
    pub(super) process_input: bool,
}
pub(super) struct RecordedCheckpoint {
    pub(super) prefix: Option<SelectedScratchPrefix>,
    pub(super) execute_site: Option<ObservedExtensionExecuteSite>,
    pub(super) labels: BudgetedImageBlock<Vec<IssuedLabel>>,
}
#[derive(Debug, Allocative)]
struct RecorderState {
    builder: Option<SelectedScratchPrefixBuilder>,
    prefix: Option<SelectedScratchPrefix>,
    execute_site: Option<ObservedExtensionExecuteSite>,
    labels: Vec<IssuedLabel>,
    credit: Option<ImageDescriptorReservation>,
    text_credit: ImageDescriptorReservation,
    poison: Option<SelectedScratchPrefixError>,
    boundary: bool,
    used_scratch: bool,
    completed: usize,
    pending_read: Option<PathObservationDemand>,
}

impl RecorderState {
    fn active_builder(&mut self) -> anyhow::Result<&mut SelectedScratchPrefixBuilder> {
        if self.poison.is_some() || self.boundary {
            anyhow::bail!("private preparation recorder refused");
        }
        self.builder
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("private preparation recorder unavailable"))
    }

    fn use_label(
        &mut self,
        event: &SelectedScratchExternalPath,
    ) -> Result<(), SelectedScratchPrefixError> {
        let index = self
            .labels
            .binary_search_by_key(&event.event_index(), |label| label.event.event_index())
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        self.labels[index].process_input = true;
        Ok(())
    }
}
#[derive(Debug, Allocative)]
pub(super) struct CheckpointRecorder {
    state: Mutex<RecorderState>,
    inherited: RepositoryEnvironmentSnapshot,
    policy: SelectedScratchPolicy,
    replay: Option<SelectedExtensionReplay>,
    ordinary: bool,
    // Recorder/environment allocations outlive a transferred label block.
    _fixed_credit: ImageDescriptorReservation,
}
impl CheckpointRecorder {
    pub(super) fn new(
        key: &HostSelectedExtensionScratchPrefixKey,
        resources: &SelectedScratchResources,
        inherited: &RepositoryEnvironmentSnapshot,
        replay: Option<&SelectedExtensionReplay>,
    ) -> Result<Arc<Self>, SelectedScratchPrefixError> {
        let env_bytes = inherited
            .iter()
            .try_fold(
                std::mem::size_of::<Self>() + 2 * std::mem::size_of::<usize>(),
                |n, e| {
                    n.checked_add(e.name().len())?
                        .checked_add(e.value().len())?
                        .checked_add(std::mem::size_of_val(e))
                },
            )
            .ok_or_else(SelectedScratchPrefixError::operational)?;
        let fixed_credit = resources
            .descriptor_budget()
            .try_reserve(env_bytes)
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        let credit = resources
            .descriptor_budget()
            .try_reserve(0)
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        let workspace =
            ImageChargedPath::pin_existing(key.workspace.dupe(), resources.descriptor_budget())
                .map_err(|_| SelectedScratchPrefixError::operational())?;
        let builder = SelectedScratchPrefixBuilder::new(
            workspace,
            key.owner.clone(),
            key.policy.clone(),
            resources,
        )?;
        Ok(Arc::new(Self {
            state: Mutex::new(RecorderState {
                builder: Some(builder),
                prefix: None,
                execute_site: None,
                labels: Vec::new(),
                credit: Some(credit),
                text_credit: resources
                    .descriptor_budget()
                    .try_reserve(0)
                    .map_err(|_| SelectedScratchPrefixError::operational())?,
                poison: None,
                boundary: false,
                used_scratch: false,
                completed: 0,
                pending_read: None,
            }),
            inherited: inherited.clone(),
            policy: key.policy.clone(),
            ordinary: key.is_ordinary(),
            replay: replay.map(Dupe::dupe),
            _fixed_credit: fixed_credit,
        }))
    }
    fn poison(&self, error: SelectedScratchPrefixError) {
        if let Ok(mut state) = self.state.lock() {
            if state.poison.is_none() {
                state.poison = Some(error);
            }
        }
    }
    fn unsupported(&self) -> anyhow::Error {
        self.poison(SelectedScratchPrefixError::unsupported());
        anyhow::anyhow!("unsupported private source preparation operation")
    }
    fn charge_read_text(&self, bytes: &[u8]) -> anyhow::Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("private preparation recorder unavailable"))?;
        if charge_text(&mut state.text_credit, bytes).is_err() {
            state.poison = Some(SelectedScratchPrefixError::operational());
            anyhow::bail!("scratch read text exceeds the descriptor budget");
        }
        Ok(())
    }

    fn replayed_record(&self) -> anyhow::Result<Option<&SelectedExtensionReplay>> {
        let state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("private preparation recorder unavailable"))?;
        Ok(self.replay.as_ref().and_then(|replay| {
            let index = state.completed.checked_sub(1)?;
            if state.boundary || state.poison.is_some() {
                return None;
            }
            replay.at(index)
        }))
    }

    pub(super) fn pending_read(
        &self,
    ) -> Result<Option<PathObservationDemand>, SelectedScratchPrefixError> {
        self.state
            .lock()
            .map(|mut state| state.pending_read.take())
            .map_err(|_| SelectedScratchPrefixError::operational())
    }

    fn with_builder<T>(
        &self,
        f: impl FnOnce(&mut SelectedScratchPrefixBuilder) -> Result<T, SelectedScratchError>,
    ) -> anyhow::Result<T> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("private preparation recorder unavailable"))?;
        let result = f(state.active_builder()?);
        state.used_scratch = true;
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                state.poison = Some(error.into());
                anyhow::bail!("private preparation operation refused")
            }
        }
    }
    fn label(
        &self,
        prepared: &PreparedSelectedLabelPath,
    ) -> anyhow::Result<SelectedScratchExternalPath> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("private preparation recorder unavailable"))?;
        if state.poison.is_some() || state.boundary {
            anyhow::bail!("private preparation recorder refused");
        }
        let result = (|| -> Result<SelectedScratchExternalPath, SelectedScratchPrefixError> {
            let event = state
                .builder
                .as_mut()
                .ok_or_else(SelectedScratchPrefixError::operational)?
                .record_external_path(
                    prepared
                        .path()
                        .as_path()
                        .to_str()
                        .ok_or_else(SelectedScratchPrefixError::unsupported)?,
                )?;
            if state.labels.len() == state.labels.capacity() {
                let capacity = state
                    .labels
                    .capacity()
                    .max(1)
                    .checked_mul(2)
                    .ok_or_else(SelectedScratchPrefixError::operational)?;
                let bytes = capacity
                    .checked_add(state.labels.capacity())
                    .and_then(|n| n.checked_mul(std::mem::size_of::<IssuedLabel>()))
                    .ok_or_else(SelectedScratchPrefixError::operational)?;
                state
                    .credit
                    .as_mut()
                    .ok_or_else(SelectedScratchPrefixError::operational)?
                    .try_grow(bytes)
                    .map_err(|_| SelectedScratchPrefixError::operational())?;
                let additional = capacity - state.labels.len();
                state
                    .labels
                    .try_reserve_exact(additional)
                    .map_err(|_| SelectedScratchPrefixError::operational())?;
            }
            state.labels.push(IssuedLabel {
                event: event.dupe(),
                recipe: prepared.recipe().dupe(),
                spelling: prepared.path().dupe(),
                process_input: false,
            });
            Ok(event)
        })();
        match result {
            Ok(event) => Ok(event),
            Err(error) => {
                state.poison = Some(error);
                anyhow::bail!("private Label source recording refused")
            }
        }
    }
    pub(super) fn take(
        &self,
        failed: bool,
        mode: EvaluationMode<'_>,
    ) -> Result<RecordedCheckpoint, SelectedScratchPrefixError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        if let Some(error) = &state.poison {
            return Err(error.clone());
        }
        let expected = self
            .replay
            .as_ref()
            .map_or(0, SelectedExtensionReplay::completed);
        let reached = failed && state.boundary;
        let valid = match mode {
            EvaluationMode::Checkpoint
            | EvaluationMode::Discover {
                checkpoint_only: true,
                ..
            } => reached,
            EvaluationMode::ReplayTerminal => !state.boundary && expected != 0,
            // An unmaterialized scratch path cannot enter a terminal RepoSpec.
            EvaluationMode::Discover {
                checkpoint_only: false,
                ..
            } => reached || !state.boundary && (expected != 0 || !state.used_scratch || failed),
        };
        if state.completed != expected || !valid {
            return Err(if self.replay.is_some() {
                ReplayError::UnreachedCheckpoint.into()
            } else {
                SelectedScratchPrefixError::unsupported()
            });
        }
        let prefix = state.prefix.take();
        let execute_site = state.execute_site.take();
        let labels = std::mem::take(&mut state.labels);
        let credit = state
            .credit
            .take()
            .ok_or_else(SelectedScratchPrefixError::operational)?;
        let labels = credit
            .freeze(labels)
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        Ok(RecordedCheckpoint {
            prefix,
            execute_site,
            labels,
        })
    }
}

fn observe_execute_site(
    eval: &Evaluator<'_, '_, '_>,
    credit: &mut ImageDescriptorReservation,
) -> Result<ObservedExtensionExecuteSite, SelectedScratchPrefixError> {
    let span = eval
        .call_stack_top_location()
        .ok_or_else(SelectedScratchPrefixError::operational)?;
    let source = RepositoryRuleInvocationState::source_provenance_for_call(eval, span.filename())
        .map_err(|_| SelectedScratchPrefixError::operational())?;
    let start = span.span.begin().get();
    // The evaluator locates native calls at the zero-width opening paren.
    let end = start
        .checked_add(1)
        .ok_or_else(SelectedScratchPrefixError::operational)?;
    let text = span.file.source();
    let digest: [u8; 32] = Sha256::digest(text.as_bytes()).into();
    if span.span.end().get() != start
        || digest != source.source_digest
        || text.get(start as usize..end as usize) != Some("(")
    {
        return Err(SelectedScratchPrefixError::operational());
    }
    credit
        .try_grow(source.identity.label.retained_text_bytes())
        .map_err(|_| SelectedScratchPrefixError::operational())?;
    Ok(ObservedExtensionExecuteSite {
        label: source.identity.label.clone(),
        source_digest: digest,
        start,
        end,
    })
}

#[derive(Debug, ProvidesStaticType, NoSerialize, Allocative)]
pub(in crate::module_extension) struct CheckpointContext {
    pub(crate) base: InvocationContext,
    recorder: Arc<CheckpointRecorder>,
    observations: PathObservationEpoch,
}
impl CheckpointContext {
    pub(in crate::module_extension) fn receiver<'v>(value: Value<'v>) -> Option<&'v Self> {
        Self::from_value(value)
            .or_else(|| RecordingContext::from_value(value).map(|context| &context.0))
    }

    pub(super) fn new(
        base: InvocationContext,
        recorder: Arc<CheckpointRecorder>,
        observations: PathObservationEpoch,
    ) -> Self {
        Self {
            base,
            recorder,
            observations,
        }
    }
    pub(crate) fn watch_replayed_path(&self, spelling: &str) -> anyhow::Result<()> {
        // A generator may return the spelling of a file it received as an
        // issued Label. Reuse the same Label watch and its host observation.
        let selection = self
            .recorder
            .replayed_record()?
            .and_then(|record| {
                record
                    .observed()
                    .label_sources()
                    .iter()
                    .map(SelectedScratchLabelSource::selection)
                    .find(|source| {
                        source.recipe().transforms().is_empty()
                            && source.recipe().label().package().repo().is_root()
                            && source.selected_file().as_path().to_str() == Some(spelling)
                    })
            })
            .ok_or_else(|| self.recorder.unsupported())?;
        self.base
            .selected_watch
            .as_ref()
            .ok_or_else(|| self.recorder.unsupported())?
            .call(selection.recipe().label())
    }

    fn read_replayed_label(&self, path: &LabelPathValue) -> anyhow::Result<&[u8]> {
        if !Arc::ptr_eq(&path.recorder, &self.recorder) {
            return Err(self.recorder.unsupported());
        }
        let expected = self
            .recorder
            .replayed_record()?
            .and_then(|record| {
                record.root_file_digest(
                    path.event.event_index(),
                    path.prepared.recipe(),
                    path.prepared.path(),
                )
            })
            .ok_or_else(|| self.recorder.unsupported())?;
        let demand = PathObservationDemand::new(
            PathObservationNamespace::Host,
            path.prepared.path().normalized_ref().dupe(),
            PathObservationOperation::FileBytes,
        );
        let Some(row) = self.observations.get(&demand) else {
            self.recorder
                .state
                .lock()
                .map_err(|_| anyhow::anyhow!("private preparation recorder unavailable"))?
                .pending_read = Some(demand);
            anyhow::bail!("replayed Label read requires file bytes");
        };
        if let PathObservationResult::FileBytes(PathOperationResult::Present(bytes)) = row.as_ref()
            && bytes.len() as u64 == expected.size_bytes()
            && Sha256::digest(bytes).as_slice() == expected.sha256()
        {
            return Ok(bytes);
        }
        self.recorder.poison(ReplayError::ChangedInvocation.into());
        anyhow::bail!("replayed Label bytes changed since the process ran")
    }

    pub(crate) fn path<'v>(
        &self,
        path: Value<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        if let Some(literal) = path.unpack_str() {
            let path = self
                .recorder
                .with_builder(|builder| builder.path(literal))?;
            return Ok(eval.heap().alloc_simple(ScratchPathValue {
                path,
                recorder: self.recorder.clone(),
            }));
        }
        if let Some(path) = ScratchPathValue::from_value(path) {
            if !Arc::ptr_eq(&path.recorder, &self.recorder) {
                return Err(self.recorder.unsupported());
            }
            return Ok(eval.heap().alloc_simple(ScratchPathValue {
                path: path.path.dupe(),
                recorder: self.recorder.clone(),
            }));
        }
        let label = StarlarkLabel::from_value(path).ok_or_else(|| self.recorder.unsupported())?;
        let selected = self
            .base
            .selected_path
            .as_ref()
            .ok_or_else(|| self.recorder.unsupported())?;
        let prepared = selected.call(label.canonical())?;
        let event = self.recorder.label(&prepared)?;
        Ok(eval.heap().alloc_simple(LabelPathValue {
            prepared,
            event,
            recorder: self.recorder.clone(),
        }))
    }
    fn output(&self, path: Value) -> anyhow::Result<SelectedScratchPath> {
        if let Some(path) = ScratchPathValue::from_value(path) {
            if Arc::ptr_eq(&path.recorder, &self.recorder) {
                return Ok(path.path.dupe());
            }
        }
        if let Some(path) = path.unpack_str() {
            return self.recorder.with_builder(|builder| builder.path(path));
        }
        Err(self.recorder.unsupported())
    }
    pub(crate) fn download<'v>(
        &self,
        url: &str,
        output: Value<'v>,
        sha256: &str,
        executable: bool,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let path = self.output(output)?;
        let download = self
            .base
            .selected_download
            .as_ref()
            .ok_or_else(|| self.recorder.unsupported())?;
        let relative = selected_scratch_relative(path.relative())?;
        let request = Arc::new(SelectedExtensionDownloadRequest::new(
            download.workspace.dupe(),
            download.selected_owner.clone(),
            relative,
            url,
            selected_download_sha256(sha256)?,
            executable,
        )?);
        if let Err(error) = download.call(request.clone()) {
            if download.need().is_ok_and(|need| need.is_none()) {
                self.recorder
                    .poison(SelectedScratchPrefixError::unsupported());
            }
            return Err(error);
        }
        let verified = download
            .ready
            .as_ref()
            .ok_or_else(|| self.recorder.unsupported())?;
        self.recorder
            .with_builder(|builder| builder.download(&path, verified))?;
        let heap = eval.heap();
        Ok(heap.alloc(AllocStruct([
            ("success", heap.alloc(true)),
            ("sha256", heap.alloc(request.sha256_hex())),
            ("integrity", heap.alloc(request.sha256_sri())),
        ])))
    }
}
impl fmt::Display for CheckpointContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<private_source_preparation_ctx>")
    }
}
starlark::starlark_simple_value!(CheckpointContext);
#[starlark_value(type = "private_source_preparation_ctx")]
impl<'v> StarlarkValue<'v> for CheckpointContext {
    fn get_attr(&self, name: &str, heap: Heap<'v>) -> Option<Value<'v>> {
        let result = self.base.get_attr(name, heap);
        if result.is_none() {
            self.recorder
                .poison(SelectedScratchPrefixError::unsupported());
        }
        result
    }
    fn get_methods() -> Option<&'static Methods> {
        static METHODS: MethodsStatic = MethodsStatic::new();
        METHODS.methods(checkpoint_methods)
    }
}
fn checkpoint_methods(builder: &mut MethodsBuilder) {
    invocation_context_methods(builder);
    checkpoint_extra_methods(builder);
}

/// The ordinary module receiver with command-owned scratch recording enabled.
#[derive(Debug, ProvidesStaticType, NoSerialize, Allocative)]
pub(super) struct RecordingContext(pub(super) CheckpointContext);

impl fmt::Display for RecordingContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0.base, f)
    }
}
starlark::starlark_simple_value!(RecordingContext);

#[starlark_value(type = "module_ctx")]
impl<'v> StarlarkValue<'v> for RecordingContext {
    fn get_attr(&self, name: &str, heap: Heap<'v>) -> Option<Value<'v>> {
        self.0.base.get_attr(name, heap)
    }

    fn get_methods() -> Option<&'static Methods> {
        CheckpointContext::get_methods()
    }
}

#[derive(Debug, Clone, ProvidesStaticType, NoSerialize, Allocative)]
struct ScratchPathValue {
    path: SelectedScratchPath,
    recorder: Arc<CheckpointRecorder>,
}
impl fmt::Display for ScratchPathValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.path.guest_spelling())
    }
}
starlark::starlark_simple_value!(ScratchPathValue);
#[starlark_value(type = "private_scratch_path")]
impl<'v> StarlarkValue<'v> for ScratchPathValue {
    fn get_attr(&self, name: &str, heap: Heap<'v>) -> Option<Value<'v>> {
        if name != "dirname" {
            self.recorder
                .poison(SelectedScratchPrefixError::unsupported());
            return None;
        }
        match self
            .recorder
            .with_builder(|builder| builder.parent(&self.path))
        {
            Ok(path) => Some(heap.alloc_simple(Self {
                path,
                recorder: self.recorder.clone(),
            })),
            Err(_) => None,
        }
    }
    fn get_methods() -> Option<&'static Methods> {
        static METHODS: MethodsStatic = MethodsStatic::new();
        METHODS.methods(scratch_path_methods)
    }
}
#[starlark_module]
fn scratch_path_methods(builder: &mut MethodsBuilder) {
    fn get_child<'v>(
        this: Value<'v>,
        #[starlark(require = pos)] child: &str,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let this = ScratchPathValue::from_value(this)
            .ok_or_else(|| anyhow::anyhow!("invalid private path receiver"))?;
        let path = this
            .recorder
            .with_builder(|builder| builder.child(&this.path, child))?;
        Ok(eval.heap().alloc_simple(ScratchPathValue {
            path,
            recorder: this.recorder.clone(),
        }))
    }
}
#[derive(Debug, Clone, ProvidesStaticType, NoSerialize, Allocative)]
struct LabelPathValue {
    prepared: PreparedSelectedLabelPath,
    event: SelectedScratchExternalPath,
    recorder: Arc<CheckpointRecorder>,
}
impl LabelPathValue {
    fn derive(&self, child: Option<&str>) -> anyhow::Result<Self> {
        let prepared = match self.prepared.derive(child) {
            Ok(value) => value,
            Err(error) => {
                self.recorder.poison(error.into());
                anyhow::bail!("private Label derivation refused")
            }
        };
        let event = self.recorder.label(&prepared)?;
        Ok(Self {
            prepared,
            event,
            recorder: self.recorder.clone(),
        })
    }
}
impl fmt::Display for LabelPathValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.prepared.path().as_path().display().fmt(f)
    }
}
starlark::starlark_simple_value!(LabelPathValue);
#[starlark_value(type = "private_label_path")]
impl<'v> StarlarkValue<'v> for LabelPathValue {
    fn collect_repr(&self, collector: &mut String) {
        // Once text leaves the typed path, its later use may be opaque to
        // Loading. Keep the exact candidate for the process source planner.
        if let Ok(mut state) = self.recorder.state.lock()
            && !state.boundary
            && state.poison.is_none()
            && let Err(error) = state.use_label(&self.event)
        {
            state.poison = Some(error);
        }
        collector.push_str(self.event.spelling());
    }

    fn get_attr(&self, name: &str, heap: Heap<'v>) -> Option<Value<'v>> {
        if name != "dirname" {
            self.recorder
                .poison(SelectedScratchPrefixError::unsupported());
            return None;
        }
        self.derive(None).ok().map(|path| heap.alloc_simple(path))
    }
    fn get_methods() -> Option<&'static Methods> {
        static METHODS: MethodsStatic = MethodsStatic::new();
        METHODS.methods(label_path_methods)
    }
}
#[starlark_module]
fn label_path_methods(builder: &mut MethodsBuilder) {
    fn get_child<'v>(
        this: Value<'v>,
        #[starlark(require = pos)] child: &str,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let this = LabelPathValue::from_value(this)
            .ok_or_else(|| anyhow::anyhow!("invalid private Label receiver"))?;
        Ok(eval.heap().alloc_simple(this.derive(Some(child))?))
    }
}

#[starlark_module]
fn checkpoint_extra_methods(builder: &mut MethodsBuilder) {
    fn report_progress<'v>(
        this: Value<'v>,
        #[starlark(require = pos, default = "")] status: &str,
    ) -> anyhow::Result<Value<'v>> {
        let this = CheckpointContext::receiver(this)
            .ok_or_else(|| anyhow::anyhow!("invalid private context receiver"))?;
        // Progress is transient UI state. Speculative evaluation and replay
        // have no live progress sink and may repeat the same call.
        let _ = status;
        this.recorder
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("private preparation recorder unavailable"))?
            .active_builder()?;
        Ok(Value::new_none())
    }

    fn file<'v>(
        this: Value<'v>,
        #[starlark(require = pos)] path: Value<'v>,
        #[starlark(default = "")] content: &str,
        #[starlark(require = named, default = true)] executable: bool,
    ) -> anyhow::Result<Value<'v>> {
        let this = CheckpointContext::receiver(this)
            .ok_or_else(|| anyhow::anyhow!("invalid private context receiver"))?;
        let path = this.output(path)?;
        this.recorder
            .with_builder(|builder| builder.file(&path, content.as_bytes(), executable))?;
        Ok(Value::new_none())
    }
    fn read<'v>(
        this: Value<'v>,
        #[starlark(require = pos)] path: Value<'v>,
        #[starlark(require = named, default = "auto")] watch: &str,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let this = CheckpointContext::receiver(this)
            .ok_or_else(|| anyhow::anyhow!("invalid private context receiver"))?;
        if !matches!(watch, "auto" | "no") {
            return Err(this.recorder.unsupported());
        }
        if let Some(path) = LabelPathValue::from_value(path) {
            if watch != "auto" {
                return Err(this.recorder.unsupported());
            }
            let bytes = this.read_replayed_label(path)?;
            this.recorder.charge_read_text(bytes)?;
            return Ok(eval.heap().alloc(latin1_text(bytes)));
        }
        let path = this.output(path)?;
        match this.recorder.with_builder(|builder| builder.read(&path))? {
            SelectedScratchRead::File(blob) => {
                this.recorder.charge_read_text(blob.bytes())?;
                Ok(eval.heap().alloc(latin1_text(blob.bytes())))
            }
            SelectedScratchRead::Directory => anyhow::bail!("scratch read requires a regular file"),
            SelectedScratchRead::NotDirectory => anyhow::bail!("scratch read parent is a file"),
            SelectedScratchRead::Missing => anyhow::bail!("scratch file does not exist"),
        }
    }
    fn execute<'v>(
        this: Value<'v>,
        #[starlark(require = pos)] arguments: Value<'v>,
        #[starlark(require = named, default = 600)] timeout: i64,
        #[starlark(require = named)] environment: Option<Value<'v>>,
        #[starlark(require = named, default = true)] quiet: bool,
        #[starlark(require = named, default = "")] working_directory: &str,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let this = CheckpointContext::receiver(this)
            .ok_or_else(|| anyhow::anyhow!("invalid private context receiver"))?;
        let argument_values = if let Some(list) = ListRef::from_value(arguments) {
            list.content()
        } else if let Some(tuple) = TupleRef::from_value(arguments) {
            tuple.content()
        } else {
            return Err(this.recorder.unsupported());
        };
        let environment = environment.filter(|value| !value.is_none());
        let environment = environment
            .map(|value| DictRef::from_value(value).ok_or_else(|| this.recorder.unsupported()))
            .transpose()?;
        let mut state = this
            .recorder
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("private preparation recorder unavailable"))?;
        if state.boundary || state.poison.is_some() {
            anyhow::bail!("private preparation recorder refused");
        }
        let result = (|| -> Result<Option<slug_bzlmod_v2::SelectedScratchProcessResult>, SelectedScratchPrefixError> {
            let limits = this.recorder.policy.limits();
            if argument_values.len() > limits.max_argv_entries
                || environment.as_ref().map_or(0, |e| e.len()) > limits.max_environment_entries
            {
                return Err(SelectedScratchPrefixError::unsupported());
            }
            let bytes = argument_values
                .len()
                .checked_mul(std::mem::size_of::<SelectedScratchOperandSpec<'_>>())
                .and_then(|n| {
                    n.checked_add(
                        environment.as_ref().map_or(0, |e| e.len())
                            * std::mem::size_of::<(&str, Option<&str>)>(),
                    )
                })
                .ok_or_else(SelectedScratchPrefixError::operational)?;
            let _temporary = state
                .credit
                .as_mut()
                .ok_or_else(SelectedScratchPrefixError::operational)?;
            _temporary
                .try_grow(bytes)
                .map_err(|_| SelectedScratchPrefixError::operational())?;
            let mut argv = Vec::new();
            argv.try_reserve_exact(argument_values.len())
                .map_err(|_| SelectedScratchPrefixError::operational())?;
            for value in argument_values {
                let operand = if let Some(literal) = value.unpack_str() {
                    SelectedScratchOperandSpec::Literal(literal)
                } else if let Some(path) = ScratchPathValue::from_value(*value) {
                    if !Arc::ptr_eq(&path.recorder, &this.recorder) {
                        return Err(SelectedScratchPrefixError::unsupported());
                    }
                    SelectedScratchOperandSpec::Scratch(&path.path)
                } else if let Some(path) = LabelPathValue::from_value(*value) {
                    if !Arc::ptr_eq(&path.recorder, &this.recorder) {
                        return Err(SelectedScratchPrefixError::unsupported());
                    }
                    state.use_label(&path.event)?;
                    SelectedScratchOperandSpec::ExternalPath(&path.event)
                } else {
                    return Err(SelectedScratchPrefixError::unsupported());
                };
                argv.push(operand);
            }
            let mut env = Vec::new();
            env.try_reserve_exact(environment.as_ref().map_or(0, |e| e.len()))
                .map_err(|_| SelectedScratchPrefixError::operational())?;
            if let Some(environment) = &environment {
                for (name, value) in environment.iter() {
                    let name = name
                        .unpack_str()
                        .ok_or_else(SelectedScratchPrefixError::unsupported)?;
                    let value = if value.is_none() {
                        None
                    } else {
                        Some(
                            value
                                .unpack_str()
                                .ok_or_else(SelectedScratchPrefixError::unsupported)?,
                        )
                    };
                    env.push((name, value));
                }
            }
            let mut builder = state
                .builder
                .take()
                .ok_or_else(SelectedScratchPrefixError::operational)?;
            let cwd_path;
            let cwd = if working_directory.is_empty() {
                "/__slug_module"
            } else if working_directory.starts_with("/__slug_module") {
                working_directory
            } else {
                cwd_path = builder.path(working_directory)?;
                cwd_path.guest_spelling()
            };
            let prefix = builder.finish(
                SelectedScratchProcessSpec {
                    arguments: &argv,
                    cwd,
                    environment: &env,
                    timeout_seconds: u64::try_from(timeout)
                        .map_err(|_| SelectedScratchPrefixError::unsupported())?,
                    quiet,
                },
                &this.recorder.inherited,
            )?;
            let execute_site = this.recorder.ordinary
                .then(|| observe_execute_site(eval, &mut state.text_credit))
                .transpose()?;
            if let Some(record) = this.recorder.replay.as_ref().and_then(|replay| replay.at(state.completed)) {
                if record.observed().execute_site() != execute_site.as_ref() {
                    return Err(ReplayError::ChangedCall.into());
                }
                let result = record.result();
                charge_text(&mut state.text_credit, result.stdout())?;
                charge_text(&mut state.text_credit, result.stderr())?;
                state.builder = Some(SelectedScratchPrefixBuilder::resume(&prefix, result.dupe())
                    .map_err(|error| match error {
                            SelectedScratchError::ForeignOrigin | SelectedScratchError::ForeignResources => ReplayError::ChangedCall.into(),
                            error => SelectedScratchPrefixError::from(error),
                        })?);
                state.completed += 1;
                return Ok(Some(result.dupe()));
            }
            state.prefix = Some(prefix);
            state.execute_site = execute_site;
            state.boundary = true;
            Ok(None)
        })();
        match result {
            Ok(Some(result)) => {
                drop(state);
                Ok(eval.heap().alloc_simple(ExecResult::selected(result)))
            }
            Ok(None) => anyhow::bail!("private process checkpoint boundary"),
            Err(error) => {
                state.poison = Some(error);
                anyhow::bail!("private process checkpoint refused")
            }
        }
    }
}
