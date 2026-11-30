//! Private replay input injected only for a live Core preparation attempt.
use slug_bzlmod_v2::MAX_SELECTED_SCRATCH_PROCESSES;
use slug_bzlmod_v2::SelectedScratchProcessResult;

use super::*;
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
        if !facts.same_resources(resources)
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
        }
    }

    fn observed(&self) -> &ObservedSelectedExtensionScratchPrefix {
        self.0.get().facts.profile().tool_sources().prefix()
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
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct SelectedExtensionReplayKey(NormalizedAbsolutePath);
impl SelectedExtensionReplayKey {
    pub fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self(workspace)
    }
}
impl fmt::Display for SelectedExtensionReplayKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "selected-extension-replay:{}", self.0)
    }
}
// Optional command input with a tracked default. A cold ordinary computation
// can be reused until activation changes this input, including the first time.
#[async_trait]
impl Key for SelectedExtensionReplayKey {
    type Value = Option<SelectedExtensionReplay>;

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
    let epoch = ctx
        .per_transaction_data()
        .data
        .get::<SelectedExtensionReplay>()
        .map_err(|_| ReplayError::Inactive)?
        .dupe();
    let injected = ctx
        .compute(&SelectedExtensionReplayKey::new(key.workspace.dupe()))
        .await
        .map_err(|_| ReplayError::Inactive)?;
    if !injected
        .as_ref()
        .is_some_and(|other| other.same_instance(&epoch))
        || !epoch.same_resources(resources)
        || epoch.completed() < key.process_index()
    {
        return Err(ReplayError::Foreign.into());
    }
    Ok(epoch)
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
