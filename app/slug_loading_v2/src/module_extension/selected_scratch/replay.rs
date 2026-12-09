//! Private process checkpoint and replay input for live Core attempts.
use slug_bzlmod_v2::MAX_SELECTED_SCRATCH_PROCESSES;
use slug_bzlmod_v2::SelectedLabelSourceRecipe;
use slug_bzlmod_v2::SelectedScratchProcessResult;
use slug_workspace_v2::FileContentDigest;

use super::*;
use crate::module_extension::guest_namespace::GuestNamespaceNodeKind;
use crate::module_extension::guest_namespace::GuestNamespaceOperation;
use crate::module_extension::guest_namespace::ObservedGuestNamespaceFacts;

#[derive(Debug, Allocative)]
struct Record {
    previous: Option<SelectedExtensionReplay>,
    facts: ObservedGuestNamespaceFacts,
    result: SelectedScratchProcessResult,
}

/// One immutable, contiguous command transcript. Each node owns the full
/// admitted namespace and shares earlier nodes and captured bodies.
#[doc(hidden)]
#[derive(Debug, Clone, Allocative, Dupe)]
pub struct SelectedExtensionReplay(BudgetedImageBlock<Record>);
impl SelectedExtensionReplay {
    /// Core calls this after validating its live native command scope.
    pub fn append(
        previous: Option<&Self>,
        facts: ObservedGuestNamespaceFacts,
        result: SelectedScratchProcessResult,
        resources: &SelectedScratchResources,
    ) -> Result<Self, SelectedScratchPrefixError> {
        let observed = facts.profile().tool_sources().prefix();
        let prefix = result.prefix();
        if observed.0.get().origin.mode() != CheckpointMode::Private
            || !facts.same_resources(resources)
            || !prefix.same_resources(resources)
            || observed.prefix() != prefix
            || prefix.process_index() >= MAX_SELECTED_SCRATCH_PROCESSES
            || prefix.process_index() != previous.map_or(0, Self::completed)
            || prefix.predecessor() != previous.map(Self::result)
            || previous.is_some_and(|p| !p.same_resources(resources))
        {
            return Err(SelectedScratchPrefixError::operational());
        }
        Ok(Self(
            resources
                .descriptor_budget()
                .try_reserve(0)
                .and_then(|credit| {
                    credit.freeze(Record {
                        previous: previous.map(Dupe::dupe),
                        facts,
                        result,
                    })
                })
                .map_err(|_| SelectedScratchPrefixError::operational())?,
        ))
    }

    pub fn completed(&self) -> usize {
        self.result().prefix().process_index() + 1
    }

    #[doc(hidden)]
    pub fn was_prepared_with(&self, facts: &ObservedGuestNamespaceFacts) -> bool {
        self.0.get().facts.same_instance(facts)
    }

    pub fn result(&self) -> &SelectedScratchProcessResult {
        &self.0.get().result
    }

    pub(super) fn for_owner(&self, key: &HostSelectedExtensionOwnerPureKey) -> bool {
        self.result().prefix().owner() == &key.owner
            && self.result().prefix().workspace().normalized_ref() == &key.workspace
    }

    pub(super) fn completion_key(
        &self,
        key: &HostSelectedExtensionOwnerPureKey,
    ) -> HostSelectedExtensionScratchPrefixKey {
        HostSelectedExtensionScratchPrefixKey {
            workspace: key.workspace.dupe(),
            owner: key.owner.clone(),
            policy: *self.result().prefix().policy(),
            process_index: self.completed() as u8,
            mode: CheckpointMode::Private,
        }
    }

    pub(super) fn observed(&self) -> &ObservedSelectedExtensionScratchPrefix {
        self.0.get().facts.profile().tool_sources().prefix()
    }

    pub(super) fn root_file_digest(
        &self,
        event_index: usize,
        recipe: &SelectedLabelSourceRecipe,
        path: &ImageChargedPath,
    ) -> Option<FileContentDigest> {
        let selection = self
            .observed()
            .label_sources()
            .iter()
            .find(|label| label.event_index() == event_index)?
            .selection();
        if selection.recipe() != recipe
            || selection.selected_file() != path
            || !recipe.label().package().repo().is_root()
            || selection.image_key().namespace() != PathObservationNamespace::Host
        {
            return None;
        }
        let spelling = path.as_path().to_str()?;
        let node = self
            .0
            .get()
            .facts
            .lookup(spelling, GuestNamespaceOperation::ReadRegular)
            .ok()?;
        match node.kind() {
            GuestNamespaceNodeKind::RegularFile(digest) if node.path() == spelling => Some(digest),
            _ => None,
        }
    }

    pub(super) fn at(&self, index: usize) -> Option<&Self> {
        let mut current = self;
        while current.completed() > index + 1 {
            current = current.0.get().previous.as_ref()?;
        }
        (current.completed() == index + 1).then_some(current)
    }

    fn same_resources(&self, resources: &SelectedScratchResources) -> bool {
        self.0.same_budget(resources.descriptor_budget())
            && self.observed().same_resources(resources)
    }

    fn same_instance(&self, other: &Self) -> bool {
        std::ptr::eq(self.0.get(), other.0.get())
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, Allocative, Dupe)]
pub enum SelectedExtensionProcessInput {
    First(Arc<HostSelectedExtensionScratchPrefixKey>),
    Replay(SelectedExtensionReplay),
    Discover(Arc<SelectedExtensionDiscovery>),
}

/// Command authority for observing the first process of a demanded owner.
#[derive(Debug, Allocative)]
pub struct SelectedExtensionDiscovery {
    pub(super) workspace: NormalizedAbsolutePath,
    pub(super) policy: slug_bzlmod_v2::SelectedScratchPolicy,
    pub(super) origin: SelectedExtensionCommandOrigin,
}

/// Provenance common to all preparation stages of one command.
#[derive(Debug, Clone, Allocative, Dupe)]
pub(super) struct SelectedExtensionCommandOrigin(Arc<()>);

impl PartialEq for SelectedExtensionCommandOrigin {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for SelectedExtensionCommandOrigin {}

impl SelectedExtensionProcessInput {
    pub fn discover(
        workspace: NormalizedAbsolutePath,
        policy: slug_bzlmod_v2::SelectedScratchPolicy,
    ) -> Self {
        Self::Discover(Arc::new(SelectedExtensionDiscovery {
            workspace,
            policy,
            origin: SelectedExtensionCommandOrigin(Arc::new(())),
        }))
    }

    pub(super) fn for_owner(&self, key: &HostSelectedExtensionOwnerPureKey) -> bool {
        match self {
            Self::First(first) => {
                first.workspace() == &key.workspace && first.owner() == &key.owner
            }
            Self::Replay(replay) => replay.for_owner(key),
            Self::Discover(discovery) => discovery.workspace == key.workspace,
        }
    }

    pub(super) fn same_instance(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::First(a), Self::First(b)) => Arc::ptr_eq(a, b),
            (Self::Replay(a), Self::Replay(b)) => a.same_instance(b),
            (Self::Discover(a), Self::Discover(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct SelectedExtensionProcessInputKey(NormalizedAbsolutePath);
impl SelectedExtensionProcessInputKey {
    pub fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self(workspace)
    }
}
impl fmt::Display for SelectedExtensionProcessInputKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "selected-extension-process-input:{}", self.0)
    }
}
// Optional command input with a tracked default. A cold ordinary computation
// can be reused until activation changes this input, including the first time.
#[async_trait]
impl Key for SelectedExtensionProcessInputKey {
    type Value = Option<SelectedExtensionProcessInput>;

    async fn compute(&self, _: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        None
    }

    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same_instance(b),
            _ => false,
        }
    }
}

pub(in crate::module_extension) async fn live(
    ctx: &mut DiceComputations<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
    resources: &SelectedScratchResources,
) -> Result<SelectedExtensionReplay, SelectedScratchPrefixError> {
    let input = ctx
        .per_transaction_data()
        .data
        .get::<SelectedExtensionProcessInput>()
        .map_err(|_| ReplayError::Inactive)?
        .dupe();
    let SelectedExtensionProcessInput::Replay(epoch) = &input else {
        return Err(ReplayError::Inactive.into());
    };
    let injected = ctx
        .compute(&SelectedExtensionProcessInputKey::new(key.workspace.dupe()))
        .await
        .map_err(|_| ReplayError::Inactive)?;
    if !injected
        .as_ref()
        .is_some_and(|other| other.same_instance(&input))
        || !epoch.same_resources(resources)
        || epoch.completed() < key.process_index()
    {
        return Err(ReplayError::Foreign.into());
    }
    Ok(epoch.dupe())
}

/// Recursively re-observe the preceding checkpoint in the current DICE graph.
/// Each call has a distinct key, and the first checkpoint needs no replay.
pub(super) async fn authorize(
    ctx: &mut DiceComputations<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
    resources: &SelectedScratchResources,
) -> Result<SourcePreparationOutcome<Option<SelectedExtensionReplay>>, SelectedScratchPrefixError> {
    if key.process_index == 0 {
        return Ok(SourcePreparationOutcome::Complete(None));
    }
    let epoch = live(ctx, key, resources).await?;
    let previous = HostSelectedExtensionScratchPrefixKey {
        process_index: key.process_index - 1,
        ..key.clone()
    };
    let record = epoch
        .at(previous.process_index())
        .filter(|record| {
            record.same_resources(resources) && record.observed().matches_key(&previous)
        })
        .ok_or(ReplayError::Foreign)?;
    let result = crate::dependency_cycle::compute_selected_scratch_prefix(ctx, &previous).await?;
    let observed = match result {
        SourcePreparationOutcome::Need(need) => return Ok(SourcePreparationOutcome::Need(need)),
        SourcePreparationOutcome::Complete(result) => result?,
    };
    if &observed != record.observed() {
        return Err(ReplayError::ChangedInvocation.into());
    }
    Ok(SourcePreparationOutcome::Complete(Some(record.dupe())))
}
