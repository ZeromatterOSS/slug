//! Process checkpoint and replay input for live Core attempts.
use std::sync::Mutex;
use std::sync::Weak;

use slug_bzlmod_v2::HostGeneratedRepositoryMappingEntries;
use slug_bzlmod_v2::MAX_SELECTED_SCRATCH_PROCESSES;
use slug_bzlmod_v2::SelectedLabelSourceRecipe;
use slug_bzlmod_v2::SelectedScratchProcessResult;
use slug_identity_v2::CanonicalRepoName;
use slug_workspace_v2::FileContentDigest;

use super::*;
use crate::bzl_module::build_glob_prefix::BuildGlobPrefixMemo;
use crate::module_extension::guest_namespace::GuestNamespaceNodeKind;
use crate::module_extension::guest_namespace::GuestNamespaceOperation;
use crate::module_extension::guest_namespace::ObservedGuestNamespaceFacts;
use crate::module_extension_repository_validation::OwnerCertificateResult;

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
        let origin = &observed.0.get().origin;
        let exact_call = match origin {
            CheckpointOrigin::Private => {
                observed.prefix() == prefix && prefix.predecessor() == previous.map(Self::result)
            }
            CheckpointOrigin::Ordinary(origin) => {
                origin.0.allows_result(&result)
                    && observed.prefix().same_instance(prefix)
                    && Self::matches_predecessor(previous, prefix)
            }
        };
        if !facts.same_resources(resources)
            || !prefix.same_resources(resources)
            || !exact_call
            || prefix.process_index() >= MAX_SELECTED_SCRATCH_PROCESSES
            || prefix.process_index() != previous.map_or(0, Self::completed)
            || previous.is_some_and(|p| {
                !p.same_resources(resources) || &p.observed().0.get().origin != origin
            })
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

    fn matches_predecessor(previous: Option<&Self>, prefix: &SelectedScratchPrefix) -> bool {
        match (previous, prefix.predecessor()) {
            (Some(record), Some(predecessor)) => record.result().same_instance(predecessor),
            (None, None) => true,
            _ => false,
        }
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

/// Immutable authority for the current stage of an ordinary command.
#[derive(Debug, Clone, Allocative)]
pub struct SelectedExtensionDiscovery {
    pub(super) workspace: NormalizedAbsolutePath,
    pub(super) policy: slug_bzlmod_v2::SelectedScratchPolicy,
    pub(super) origin: SelectedExtensionCommandOrigin,
    generation: usize,
    histories: Option<BudgetedImageBlock<Vec<SelectedExtensionReplay>>>,
}

impl SelectedExtensionDiscovery {
    pub(super) fn purpose(&self) -> &DiscoveryPurpose {
        &self.origin.0
    }

    // The admission names one owner. Once we have a record, retain that
    // exact owner across the handoff, including its full extension identity.
    pub(super) fn selects_owner(&self, owner: &HostSelectedExtensionOwner) -> bool {
        match self.purpose() {
            DiscoveryPurpose::ScratchChildPair(name)
            | DiscoveryPurpose::ScratchChildOwner(name) => {
                owner.unique_name() == name
                    && self
                        .histories()
                        .first()
                        .is_none_or(|record| record.result().prefix().owner().as_ref() == owner)
            }
            _ => true,
        }
    }

    fn histories(&self) -> &[SelectedExtensionReplay] {
        self.histories
            .as_ref()
            .map_or(&[], |rows| rows.get().as_slice())
    }

    fn owner_slot(&self, owner: &HostSelectedExtensionOwner) -> Option<usize> {
        self.histories()
            .iter()
            .position(|history| history.result().prefix().owner().as_ref() == owner)
    }

    fn history(&self, owner: &HostSelectedExtensionOwner) -> Option<&SelectedExtensionReplay> {
        self.owner_slot(owner).map(|slot| &self.histories()[slot])
    }

    pub(super) fn completed(&self, owner: &HostSelectedExtensionOwner) -> usize {
        self.history(owner)
            .map_or(0, SelectedExtensionReplay::completed)
    }

    pub(super) fn matches_predecessor(&self, prefix: &SelectedScratchPrefix) -> bool {
        let prior = prefix.process_index().checked_sub(1).and_then(|index| {
            self.history(prefix.owner())
                .and_then(|history| history.at(index))
        });
        (prefix.process_index() == 0 || prior.is_some())
            && SelectedExtensionReplay::matches_predecessor(prior, prefix)
    }
}

#[derive(Debug, Allocative)]
pub(super) enum DiscoveryPurpose {
    Ordinary,
    ProbeScratchChild,
    PrepareScratchChild,
    ScratchChildPair(CanonicalRepoName),
    ScratchChildOwner(CanonicalRepoName),
}

impl DiscoveryPurpose {
    pub(super) fn is_pair(&self) -> bool {
        matches!(self, Self::ScratchChildPair(_) | Self::ScratchChildOwner(_))
    }

    fn allows_result(&self, result: &SelectedScratchProcessResult) -> bool {
        match self {
            Self::Ordinary => true,
            Self::ProbeScratchChild | Self::PrepareScratchChild => false,
            Self::ScratchChildPair(owner) | Self::ScratchChildOwner(owner) => {
                let prefix = result.prefix();
                let allowed = match (prefix.process_index(), prefix.predecessor()) {
                    (0, None) => true,
                    (1, Some(first)) => {
                        matches!(self, Self::ScratchChildOwner(_))
                            && first.prefix().owner() == prefix.owner()
                    }
                    _ => false,
                };
                prefix.owner().unique_name() == owner
                    && allowed
                    && result.return_code() == 0
                    && result.stdout().is_empty()
                    && result.stderr().is_empty()
            }
        }
    }
}

/// Keep the immutable purpose with the command identity so a prepared
/// checkpoint cannot acquire replay authority after discovery has retired.
#[derive(Debug, Clone, Allocative, Dupe)]
pub(super) struct SelectedExtensionCommandOrigin(Arc<DiscoveryPurpose>);

impl PartialEq for SelectedExtensionCommandOrigin {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for SelectedExtensionCommandOrigin {}

/// Optional command-local mapping reuse and live-stage result reuse.
#[doc(hidden)]
#[derive(Debug, Clone, Allocative, Dupe)]
pub struct SelectedExtensionReplayMemo(
    BudgetedImageBlock<ReplayMemo>,
    Option<BudgetedImageBlock<BuildGlobPrefixMemo>>,
);

/// Disjoint local work intervals of authorized ordinary replay observations.
#[doc(hidden)]
#[derive(Debug, Default, Clone, Copy, Allocative)]
pub struct SelectedExtensionReplayObservationWork {
    /// Observations that left the key after authorizing a completed predecessor.
    pub observations: usize,
    /// Local Starlark setup, evaluation, and collection of returned values.
    pub evaluator: SelectedExtensionReplayWorkTiming,
    /// Locally merged read and issued-label frontiers, excluding dependency work.
    pub frontier_merge: SelectedExtensionReplayWorkTiming,
    /// Construction of the terminal owner result after evaluation.
    pub owner_finish: SelectedExtensionReplayWorkTiming,
    /// Exact pure-result comparison and optional memo admission.
    pub pure_memo: SelectedExtensionReplayWorkTiming,
}

#[doc(hidden)]
#[derive(Debug, Default, Clone, Copy, Allocative)]
pub struct SelectedExtensionReplayWorkTiming {
    pub count: usize,
    pub elapsed: Duration,
}

impl SelectedExtensionReplayWorkTiming {
    fn add(&mut self, other: Self) {
        self.count = self.count.saturating_add(other.count);
        self.elapsed = self.elapsed.saturating_add(other.elapsed);
    }
}

pub(super) struct ReplayObservationMeter {
    memo: Option<SelectedExtensionReplayMemo>,
    work: SelectedExtensionReplayObservationWork,
}

impl ReplayObservationMeter {
    pub(super) fn new(memo: Option<SelectedExtensionReplayMemo>) -> Self {
        Self {
            memo,
            work: SelectedExtensionReplayObservationWork::default(),
        }
    }

    pub(super) fn measure<T>(
        &mut self,
        timing: impl FnOnce(
            &mut SelectedExtensionReplayObservationWork,
        ) -> &mut SelectedExtensionReplayWorkTiming,
        operation: impl FnOnce() -> T,
    ) -> T {
        let started = self.memo.is_some().then(Instant::now);
        let result = operation();
        if let Some(started) = started {
            timing(&mut self.work).add(SelectedExtensionReplayWorkTiming {
                count: 1,
                elapsed: started.elapsed(),
            });
        }
        result
    }
}

impl Drop for ReplayObservationMeter {
    fn drop(&mut self) {
        if let Some(memo) = &self.memo
            && let Ok(mut state) = memo.0.get().state.lock()
        {
            let total = &mut state.observation_work;
            total.observations = total.observations.saturating_add(1);
            total.evaluator.add(self.work.evaluator);
            total.frontier_merge.add(self.work.frontier_merge);
            total.owner_finish.add(self.work.owner_finish);
            total.pure_memo.add(self.work.pure_memo);
        }
    }
}

#[derive(Debug, Allocative)]
struct ReplayMemo {
    resources: SelectedScratchResources,
    budget: ImageDescriptorBudget,
    state: Mutex<MemoState>,
}

#[derive(Debug, Default, Allocative)]
struct MemoState {
    retired: bool,
    stage: Option<MemoStage>,
    generated_mappings: GeneratedMappingMemo,
    admitted: usize,
    pure_reused: usize,
    certificate_hits: usize,
    eligible: usize,
    measurement_refused: usize,
    reservation_refused: usize,
    observation_work: SelectedExtensionReplayObservationWork,
}

// A single candidate per bucket bounds comparison work. A collision keeps
// the incoming mapping independent.
const GENERATED_MAPPING_BUCKETS: usize = 64;

#[derive(Debug, Allocative)]
struct GeneratedMappingCandidate {
    fingerprint: u64,
    mapping: HostGeneratedRepositoryMappingEntries,
    _credit: ImageDescriptorReservation,
}

#[derive(Debug, Default, Allocative)]
enum GeneratedMappingMemo {
    #[default]
    Uninitialized,
    Refused,
    Admitted {
        rows: Vec<Option<GeneratedMappingCandidate>>,
        _credit: ImageDescriptorReservation,
    },
}

#[derive(Debug, Allocative)]
struct MemoStage {
    origin: SelectedExtensionCommandOrigin,
    generation: usize,
    #[allocative(skip)]
    authority: Weak<SelectedExtensionDiscovery>,
    #[allocative(skip)]
    deadline: Instant,
    slots: Option<MemoSlots>,
}

#[derive(Debug, Allocative)]
enum MemoSlots {
    Refused,
    Admitted {
        rows: Vec<MemoSlot>,
        _credit: ImageDescriptorReservation,
    },
}

#[derive(Debug, Allocative)]
enum MemoSlot {
    Available,
    Measuring,
    Refused,
    Admitted {
        pure: BudgetedImageBlock<MemoPure>,
        certificate: Option<BudgetedImageBlock<OwnerCertificateResult>>,
        certificate_attempted: bool,
    },
}

#[derive(Debug, Allocative)]
struct MemoPure {
    value: OwnerPureResult,
    environment: RepositoryEnvironmentSnapshot,
}

#[derive(Clone, Copy)]
enum MemoRefusal {
    Measurement,
    Reservation,
}

impl SelectedExtensionReplayMemo {
    pub fn new(resources: &SelectedScratchResources, capacity: usize) -> Option<Self> {
        Self::new_inner(resources, capacity, false)
    }

    /// Add a separately bounded optional BUILD continuation owner. Neither
    /// the original replay allowance nor any source bank pays for this table.
    #[doc(hidden)]
    pub fn new_with_build_glob_prefix(
        resources: &SelectedScratchResources,
        capacity: usize,
    ) -> Option<Self> {
        Self::new_inner(resources, capacity, true)
    }

    fn new_inner(
        resources: &SelectedScratchResources,
        capacity: usize,
        use_build_glob_prefix: bool,
    ) -> Option<Self> {
        let budget = ImageDescriptorBudget::new(capacity);
        let build_glob_prefix = use_build_glob_prefix
            .then(BuildGlobPrefixMemo::new)
            .flatten();
        Some(Self(
            budget
                .try_reserve(0)
                .ok()?
                .freeze(ReplayMemo {
                    resources: resources.dupe(),
                    budget,
                    state: Mutex::new(MemoState::default()),
                })
                .ok()?,
            build_glob_prefix,
        ))
    }

    pub(crate) fn build_glob_prefix(&self) -> Option<&BuildGlobPrefixMemo> {
        self.1.as_ref().map(BudgetedImageBlock::get)
    }

    /// Borrow from the optional extension replay bank owned by this command.
    /// The source service and BUILD result memo retain their separate banks.
    #[doc(hidden)]
    pub fn reserve_query_path_cursor(
        &self,
        bytes: usize,
    ) -> Option<slug_workspace_v2::ImageDescriptorReservation> {
        self.build_glob_prefix()?;
        let memo = self.0.get();
        let state = memo.state.lock().expect("replay memo poisoned");
        if state.retired {
            return None;
        }
        memo.budget.try_reserve(bytes).ok()
    }

    /// Check optional cursor headroom without reserving bytes or raising the
    /// measured peak. Actual cursor growth still takes reservation credit.
    #[doc(hidden)]
    pub fn query_path_cursor_has_room(&self, bytes: usize) -> bool {
        let memo = self.0.get();
        let state = memo.state.lock().expect("replay memo poisoned");
        self.build_glob_prefix().is_some()
            && !state.retired
            && memo
                .budget
                .limit_bytes()
                .saturating_sub(memo.budget.used_bytes())
                >= bytes
    }

    pub fn retire(&self) {
        if let Some(prefix) = self.build_glob_prefix() {
            prefix.retire();
        }
        let (stage, mappings) = {
            let mut state = self.0.get().state.lock().expect("replay memo poisoned");
            state.retired = true;
            (
                state.stage.take(),
                std::mem::take(&mut state.generated_mappings),
            )
        };
        drop((stage, mappings));
    }

    pub fn counts(&self) -> (usize, usize) {
        let state = self.0.get().state.lock().expect("replay memo poisoned");
        (state.admitted, state.pure_reused)
    }

    pub fn certificate_hits(&self) -> usize {
        self.0
            .get()
            .state
            .lock()
            .expect("replay memo poisoned")
            .certificate_hits
    }

    pub fn observation_work(&self) -> SelectedExtensionReplayObservationWork {
        self.0
            .get()
            .state
            .lock()
            .expect("replay memo poisoned")
            .observation_work
    }

    /// Current and peak credit in this command's isolated memo budget.
    pub fn descriptor_usage(&self) -> (usize, usize) {
        let budget = &self.0.get().budget;
        (budget.used_bytes(), budget.peak_reserved_bytes())
    }

    pub fn admission_counts(&self) -> (usize, usize, usize) {
        let state = self.0.get().state.lock().expect("replay memo poisoned");
        (
            state.eligible,
            state.measurement_refused,
            state.reservation_refused,
        )
    }

    pub(super) fn same_resources(&self, resources: &SelectedScratchResources) -> bool {
        self.0.get().resources.same_instance(resources)
    }

    pub(super) fn intern_pure(
        &self,
        key: &HostSelectedExtensionScratchPrefixKey,
        authority: &Arc<SelectedExtensionDiscovery>,
        value: &OwnerPureResult,
        environment: &RepositoryEnvironmentSnapshot,
        deadline: Instant,
        active: impl Fn() -> bool,
    ) -> Option<OwnerPureResult> {
        let index = authority.owner_slot(key.owner())?;
        if value.is_err()
            || key.process_index() == 0
            || key.process_index() != authority.completed(key.owner())
            || !active()
        {
            return None;
        }
        let obsolete = {
            let mut state = self.0.get().state.lock().expect("replay memo poisoned");
            if state.retired {
                return None;
            }
            state.eligible = state.eligible.saturating_add(1);
            match state.stage.as_ref() {
                Some(stage) if stage.matches(authority, deadline) => None,
                Some(stage)
                    if stage.origin != authority.origin
                        || stage.generation >= authority.generation =>
                {
                    return None;
                }
                _ => state.stage.replace(MemoStage {
                    origin: authority.origin.dupe(),
                    generation: authority.generation,
                    authority: Arc::downgrade(authority),
                    deadline,
                    slots: None,
                }),
            }
        };
        drop(obsolete);
        let previous = {
            let mut state = self.0.get().state.lock().expect("replay memo poisoned");
            let stage = state
                .stage
                .as_mut()
                .filter(|stage| stage.matches(authority, deadline))?;
            if stage.slots.is_none() {
                stage.slots = Some(
                    self.reserve_slots(authority.histories().len())
                        .unwrap_or(MemoSlots::Refused),
                );
                if matches!(stage.slots, Some(MemoSlots::Refused)) {
                    state.reservation_refused = state.reservation_refused.saturating_add(1);
                    return None;
                }
            }
            match stage.rows_mut()?.get_mut(index)? {
                slot @ MemoSlot::Available => {
                    *slot = MemoSlot::Measuring;
                    None
                }
                MemoSlot::Admitted { pure, .. } => Some(pure.dupe()),
                MemoSlot::Measuring | MemoSlot::Refused => return None,
            }
        };
        if let Some(previous) = previous {
            let previous = previous.get();
            if &previous.environment != environment
                || previous.value.as_ref() != value.as_ref()
                || !active()
            {
                return None;
            }
            let mut state = self.0.get().state.lock().expect("replay memo poisoned");
            state
                .stage
                .as_ref()
                .filter(|stage| stage.matches(authority, deadline))?;
            state.pure_reused = state.pure_reused.saturating_add(1);
            return Some(previous.value.dupe());
        }

        let admitted = self.reserve_pure(MemoPure {
            value: value.dupe(),
            environment: environment.dupe(),
        });
        let mut state = self.0.get().state.lock().expect("replay memo poisoned");
        let stage = state
            .stage
            .as_mut()
            .filter(|stage| stage.matches(authority, deadline))?;
        if !active() {
            return None;
        }
        let slot = &mut stage.rows_mut()?[index];
        match admitted {
            Ok(pure) => {
                *slot = MemoSlot::Admitted {
                    pure,
                    certificate: None,
                    certificate_attempted: false,
                };
                state.admitted = state.admitted.saturating_add(1);
            }
            Err(refusal) => {
                *slot = MemoSlot::Refused;
                match refusal {
                    MemoRefusal::Measurement => {
                        state.measurement_refused = state.measurement_refused.saturating_add(1)
                    }
                    MemoRefusal::Reservation => {
                        state.reservation_refused = state.reservation_refused.saturating_add(1)
                    }
                }
            }
        }
        None
    }

    fn reserve_slots(&self, count: usize) -> Option<MemoSlots> {
        let bytes = count.checked_mul(std::mem::size_of::<MemoSlot>())?;
        let credit = self.0.get().budget.try_reserve(bytes).ok()?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(count).ok()?;
        rows.resize_with(count, || MemoSlot::Available);
        Some(MemoSlots::Admitted {
            rows,
            _credit: credit,
        })
    }

    fn reserve_pure(&self, value: MemoPure) -> Result<BudgetedImageBlock<MemoPure>, MemoRefusal> {
        const ADDRESS_SLOTS: usize = 1 << 16;
        const ADDRESS_TABLE_BYTES: usize = ADDRESS_SLOTS * std::mem::size_of::<*const ()>();
        let budget = &self.0.get().budget;
        let bytes = {
            let scratch = budget
                .try_reserve(ADDRESS_TABLE_BYTES)
                .map_err(|_| MemoRefusal::Reservation)?;
            let mut addresses = Vec::new();
            addresses
                .try_reserve_exact(ADDRESS_SLOTS)
                .map_err(|_| MemoRefusal::Reservation)?;
            addresses.resize(ADDRESS_SLOTS, std::ptr::null());
            let retainable = budget
                .limit_bytes()
                .saturating_sub(budget.used_bytes().saturating_sub(scratch.charged_bytes()));
            allocative::size_of_reachable_up_to(&value, retainable, 1 << 20, &mut addresses)
                .ok_or(MemoRefusal::Measurement)?
        };
        budget
            .try_reserve(bytes)
            .and_then(|credit| credit.freeze(value))
            .map_err(|_| MemoRefusal::Reservation)
    }

    pub(crate) fn cached_certificate(
        &self,
        owner: &HostSelectedExtensionOwner,
        pure: &OwnerPureResult,
    ) -> Option<OwnerCertificateResult> {
        let mut state = self.0.get().state.lock().expect("replay memo poisoned");
        let MemoSlot::Admitted {
            certificate: Some(certificate),
            ..
        } = state.stage.as_mut()?.slot_mut(owner, pure)?
        else {
            return None;
        };
        let result = certificate.get().dupe();
        state.certificate_hits = state.certificate_hits.saturating_add(1);
        Some(result)
    }

    pub(crate) fn shared_generated_mapping(
        &self,
        mapping: &HostGeneratedRepositoryMappingEntries,
    ) -> Option<HostGeneratedRepositoryMappingEntries> {
        let (fingerprint, bytes) = mapping.ordered_fingerprint_and_retained_bytes()?;
        let prior = {
            let memo = self.0.get();
            let mut state = memo.state.lock().expect("replay memo poisoned");
            if state.retired {
                return None;
            }
            if matches!(
                state.generated_mappings,
                GeneratedMappingMemo::Uninitialized
            ) {
                state.generated_mappings = self
                    .reserve_generated_mapping_rows()
                    .unwrap_or(GeneratedMappingMemo::Refused);
            }
            let GeneratedMappingMemo::Admitted { rows, .. } = &mut state.generated_mappings else {
                return None;
            };
            let slot = &mut rows[fingerprint as usize % GENERATED_MAPPING_BUCKETS];
            match slot {
                Some(prior) if prior.fingerprint == fingerprint => prior.mapping.clone(),
                Some(_) => return None,
                None => {
                    let credit = memo.budget.try_reserve(bytes).ok()?;
                    *slot = Some(GeneratedMappingCandidate {
                        fingerprint,
                        mapping: mapping.clone(),
                        _credit: credit,
                    });
                    return None;
                }
            }
        };
        prior.same_ordered_entries(mapping).then_some(prior)
    }

    fn reserve_generated_mapping_rows(&self) -> Option<GeneratedMappingMemo> {
        let bytes =
            GENERATED_MAPPING_BUCKETS * std::mem::size_of::<Option<GeneratedMappingCandidate>>();
        let credit = self.0.get().budget.try_reserve(bytes).ok()?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(GENERATED_MAPPING_BUCKETS).ok()?;
        rows.resize_with(GENERATED_MAPPING_BUCKETS, || None);
        Some(GeneratedMappingMemo::Admitted {
            rows,
            _credit: credit,
        })
    }

    pub(crate) fn remember_certificate(
        &self,
        owner: &HostSelectedExtensionOwner,
        pure: &OwnerPureResult,
        certificate: &OwnerCertificateResult,
        retained_bytes: impl FnOnce() -> Option<usize>,
    ) {
        {
            let mut state = self.0.get().state.lock().expect("replay memo poisoned");
            let Some(MemoSlot::Admitted {
                certificate_attempted,
                ..
            }) = state
                .stage
                .as_mut()
                .and_then(|stage| stage.slot_mut(owner, pure))
            else {
                return;
            };
            if std::mem::replace(certificate_attempted, true) {
                return;
            }
        }
        let Some(bytes) = retained_bytes() else {
            return;
        };
        let budget = &self.0.get().budget;
        let Ok(value) = budget
            .try_reserve(bytes)
            .and_then(|credit| credit.freeze(certificate.dupe()))
        else {
            return;
        };
        let mut state = self.0.get().state.lock().expect("replay memo poisoned");
        if let Some(MemoSlot::Admitted { certificate, .. }) = state
            .stage
            .as_mut()
            .and_then(|stage| stage.slot_mut(owner, pure))
        {
            *certificate = Some(value);
        }
    }
}

impl MemoStage {
    fn matches(&self, authority: &SelectedExtensionDiscovery, deadline: Instant) -> bool {
        self.deadline == deadline
            && Instant::now() < deadline
            && std::ptr::eq(self.authority.as_ptr(), authority)
    }

    fn rows_mut(&mut self) -> Option<&mut [MemoSlot]> {
        match self.slots.as_mut()? {
            MemoSlots::Refused => None,
            MemoSlots::Admitted { rows, .. } => Some(rows),
        }
    }

    fn slot_mut(
        &mut self,
        owner: &HostSelectedExtensionOwner,
        pure: &OwnerPureResult,
    ) -> Option<&mut MemoSlot> {
        if Instant::now() >= self.deadline {
            return None;
        }
        let index = self.authority.upgrade()?.owner_slot(owner)?;
        let slot = self.rows_mut()?.get_mut(index)?;
        let MemoSlot::Admitted { pure: prior, .. } = &*slot else {
            return None;
        };
        Arc::ptr_eq(&prior.get().value, pure).then_some(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_mapping_memo_reuses_exact_rows_and_releases_credit() {
        fn mapping(rows: [(&str, &str); 2]) -> HostGeneratedRepositoryMappingEntries {
            rows.into_iter()
                .map(|(apparent, canonical)| {
                    (
                        slug_identity_v2::ApparentRepoName::new(apparent).unwrap(),
                        slug_identity_v2::CanonicalRepoName::new(canonical).unwrap(),
                    )
                })
                .collect::<starlark_map::small_map::SmallMap<_, _>>()
                .into()
        }

        let rows = [("a", "tools+a"), ("b", "tools+b")];
        let resources = SelectedScratchResources::new(
            slug_bzlmod_v2::SelectedScratchPayloadBudget::new(0),
            ImageDescriptorBudget::new(0),
        );
        let memo = SelectedExtensionReplayMemo::new(&resources, 65536).unwrap();
        let shell = memo.descriptor_usage().0;
        let first = mapping(rows);
        let second = mapping(rows);
        assert!(!std::ptr::eq(first.as_ref(), second.as_ref()));
        assert!(memo.shared_generated_mapping(&first).is_none());
        let admitted = memo.descriptor_usage().0;
        assert!(admitted > shell);

        memo.0.get().state.lock().unwrap().stage = Some(MemoStage {
            origin: SelectedExtensionCommandOrigin(Arc::new(DiscoveryPurpose::Ordinary)),
            generation: 2,
            authority: Weak::new(),
            deadline: Instant::now(),
            slots: None,
        });
        let shared = memo.shared_generated_mapping(&second).unwrap();
        assert!(std::ptr::eq(first.as_ref(), shared.as_ref()));
        assert_eq!(memo.descriptor_usage().0, admitted);

        let reordered = mapping([rows[1], rows[0]]);
        let changed = mapping([rows[0], ("b", "tools+c")]);
        assert!(!first.same_ordered_entries(&reordered));
        assert!(!first.same_ordered_entries(&changed));
        let fingerprint = first.ordered_fingerprint_and_retained_bytes().unwrap().0;
        {
            let mut state = memo.0.get().state.lock().unwrap();
            let GeneratedMappingMemo::Admitted { rows, .. } = &mut state.generated_mappings else {
                panic!("expected the admitted mapping table");
            };
            // Force a fingerprint collision between equal unordered maps.
            rows[fingerprint as usize % GENERATED_MAPPING_BUCKETS]
                .as_mut()
                .unwrap()
                .mapping = reordered;
        }
        assert!(memo.shared_generated_mapping(&second).is_none());
        memo.retire();
        assert!(memo.shared_generated_mapping(&second).is_none());
        assert_eq!(memo.descriptor_usage().0, shell);

        let exact = SelectedExtensionReplayMemo::new(&resources, admitted).unwrap();
        assert!(exact.shared_generated_mapping(&first).is_none());
        assert!(exact.shared_generated_mapping(&second).is_some());
        assert_eq!(exact.descriptor_usage().0, admitted);
        exact.retire();
        assert_eq!(exact.descriptor_usage().0, shell);

        let limited = SelectedExtensionReplayMemo::new(&resources, admitted - 1).unwrap();
        assert!(limited.shared_generated_mapping(&first).is_none());
        assert!(limited.shared_generated_mapping(&second).is_none());
        assert!(limited.descriptor_usage().0 < admitted);
    }

    #[test]
    fn replay_observation_work_publishes_once_after_an_early_return() {
        let resources = SelectedScratchResources::new(
            slug_bzlmod_v2::SelectedScratchPayloadBudget::new(0),
            ImageDescriptorBudget::new(4096),
        );
        let memo = SelectedExtensionReplayMemo::new(&resources, 4096).unwrap();
        let usage = memo.descriptor_usage();
        let refused = (|| {
            let mut work = ReplayObservationMeter::new(Some(memo.dupe()));
            work.measure(|work| &mut work.evaluator, || ());
            work.measure(|work| &mut work.evaluator, || ());
            assert_eq!(memo.observation_work().observations, 0);
            work.measure(|work| &mut work.frontier_merge, || Err::<(), _>(()))?;
            Ok::<(), ()>(())
        })();
        assert_eq!(refused, Err(()));
        memo.retire();
        let work = memo.observation_work();
        assert_eq!(work.observations, 1);
        assert_eq!(work.evaluator.count, 2);
        assert_eq!(work.frontier_merge.count, 1);
        assert_eq!(work.owner_finish.count, 0);
        assert_eq!(work.pure_memo.count, 0);
        assert_eq!(memo.descriptor_usage(), usage);
    }

    #[test]
    fn replay_memo_budget_is_isolated_and_released() {
        let source_budget = ImageDescriptorBudget::new(4096);
        let resources = SelectedScratchResources::new(
            slug_bzlmod_v2::SelectedScratchPayloadBudget::new(0),
            source_budget.dupe(),
        );
        let _source_credit = source_budget.try_reserve(4095).unwrap();
        let memo = SelectedExtensionReplayMemo::new(&resources, 4096).unwrap();
        let clone = memo.dupe();
        let memo_budget = memo.0.get().budget.dupe();
        let shell = memo.0.charged_bytes();
        assert_eq!(memo.descriptor_usage(), (shell, shell));
        let slots = memo.reserve_slots(1).unwrap();
        memo.0.get().state.lock().unwrap().stage = Some(MemoStage {
            origin: SelectedExtensionCommandOrigin(Arc::new(DiscoveryPurpose::Ordinary)),
            generation: 0,
            authority: Weak::new(),
            deadline: Instant::now(),
            slots: Some(slots),
        });
        let admitted = shell + std::mem::size_of::<MemoSlot>();
        assert_eq!(clone.descriptor_usage(), (admitted, admitted));
        let _final_source_credit = source_budget.try_reserve(1).unwrap();
        assert_eq!(source_budget.used_bytes(), source_budget.limit_bytes());
        assert!(memo.reserve_slots(4096).is_none());

        memo.retire();
        assert_eq!(clone.descriptor_usage(), (shell, admitted));
        drop(memo);
        drop(clone);
        assert_eq!(memo_budget.used_bytes(), 0);
        assert_eq!(memo_budget.peak_reserved_bytes(), admitted);
        assert_eq!(source_budget.used_bytes(), source_budget.limit_bytes());
    }
    #[test]
    fn query_cursor_credit_is_optional_and_stays_paid_through_memo_retirement() {
        let source = ImageDescriptorBudget::new(16);
        let resources = SelectedScratchResources::new(
            slug_bzlmod_v2::SelectedScratchPayloadBudget::new(0),
            source.dupe(),
        );
        let _mandatory = source.try_reserve(15).unwrap();
        let memo =
            SelectedExtensionReplayMemo::new_with_build_glob_prefix(&resources, 4096).unwrap();
        let shell = memo.descriptor_usage().0;
        let build_prefix = memo.build_glob_prefix().unwrap();
        let build_prefix_bytes = build_prefix.usage();
        let cursor = memo.reserve_query_path_cursor(4096 - shell).unwrap();
        assert!(memo.reserve_query_path_cursor(1).is_none());
        assert_eq!(memo.descriptor_usage().0, 4096);
        assert_eq!(build_prefix.usage(), build_prefix_bytes);
        let _final_mandatory_byte = source.try_reserve(1).unwrap();
        assert_eq!(source.used_bytes(), 16);

        memo.retire();
        assert!(memo.reserve_query_path_cursor(0).is_none());
        assert_eq!(memo.descriptor_usage().0, 4096);
        drop(cursor);
        assert_eq!(memo.descriptor_usage().0, shell);
        assert_eq!(source.used_bytes(), 16);
    }
}

impl SelectedExtensionProcessInput {
    pub fn discover(
        workspace: NormalizedAbsolutePath,
        policy: slug_bzlmod_v2::SelectedScratchPolicy,
    ) -> Self {
        Self::discovery(workspace, policy, DiscoveryPurpose::Ordinary)
    }

    /// Keep ordinary pure evaluation. A missing scratch get_child may only
    /// produce a first checkpoint for refusal by the owning command.
    pub fn probe_scratch_child(workspace: NormalizedAbsolutePath) -> Self {
        Self::discovery(
            workspace,
            SelectedScratchPolicy::plain(),
            DiscoveryPurpose::ProbeScratchChild,
        )
    }

    pub fn probes_scratch_child(&self) -> bool {
        matches!(self, Self::Discover(d) if matches!(d.purpose(), DiscoveryPurpose::ProbeScratchChild))
    }

    /// Start a fresh pure-first command that may prepare its first scratch
    /// child checkpoint. It cannot extend a probe or record a process result.
    #[doc(hidden)]
    pub fn prepare_scratch_child(workspace: NormalizedAbsolutePath) -> Self {
        Self::discovery(
            workspace,
            SelectedScratchPolicy::plain(),
            DiscoveryPurpose::PrepareScratchChild,
        )
    }

    #[doc(hidden)]
    pub fn prepares_scratch_child(&self) -> bool {
        matches!(self, Self::Discover(d) if matches!(d.purpose(), DiscoveryPurpose::PrepareScratchChild))
    }

    /// Discover one owner's first scratch child call and, after Core admits
    /// its silent success, the immediate successor. No terminal or third call.
    #[doc(hidden)]
    pub fn scratch_child_pair(workspace: NormalizedAbsolutePath, owner: CanonicalRepoName) -> Self {
        Self::discovery(
            workspace,
            SelectedScratchPolicy::plain(),
            DiscoveryPurpose::ScratchChildPair(owner),
        )
    }

    #[doc(hidden)]
    pub fn is_scratch_child_pair(&self) -> bool {
        matches!(self, Self::Discover(d) if d.purpose().is_pair())
    }

    /// A fresh admission to revalidate one owner's terminal after its two
    /// exact silent successes. A launch-only pair cannot acquire this purpose.
    #[doc(hidden)]
    pub fn scratch_child_owner(
        workspace: NormalizedAbsolutePath,
        owner: CanonicalRepoName,
    ) -> Self {
        Self::discovery(
            workspace,
            SelectedScratchPolicy::plain(),
            DiscoveryPurpose::ScratchChildOwner(owner),
        )
    }

    #[doc(hidden)]
    pub fn is_scratch_child_owner(&self) -> bool {
        matches!(self, Self::Discover(d) if matches!(d.purpose(), DiscoveryPurpose::ScratchChildOwner(_)))
    }

    fn discovery(
        workspace: NormalizedAbsolutePath,
        policy: SelectedScratchPolicy,
        purpose: DiscoveryPurpose,
    ) -> Self {
        Self::Discover(Arc::new(SelectedExtensionDiscovery {
            workspace,
            policy,
            origin: SelectedExtensionCommandOrigin(Arc::new(purpose)),
            generation: 0,
            histories: None,
        }))
    }

    #[doc(hidden)]
    pub fn has_ordinary_replay(&self) -> bool {
        matches!(self, Self::Discover(discovery) if !discovery.histories().is_empty())
    }

    /// Borrow the current owner's replay for an already claimed ordinary checkpoint.
    /// The caller supplies the claim from its active command scope.
    #[doc(hidden)]
    pub fn ordinary_predecessor(
        &self,
        observed: &ObservedSelectedExtensionScratchPrefix,
        resources: &SelectedScratchResources,
    ) -> Result<Option<&SelectedExtensionReplay>, SelectedScratchPrefixError> {
        let Self::Discover(discovery) = self else {
            return Err(ReplayError::Inactive.into());
        };
        if matches!(discovery.purpose(), DiscoveryPurpose::ProbeScratchChild) {
            return Err(ReplayError::Inactive.into());
        }
        let key = observed.checkpoint_key();
        let previous = discovery.history(key.owner());
        if key.workspace() != &discovery.workspace
            || key.policy() != &discovery.policy
            || !discovery.selects_owner(key.owner())
            || key.process_index() >= MAX_SELECTED_SCRATCH_PROCESSES
            || key.process_index() != previous.map_or(0, SelectedExtensionReplay::completed)
            || !observed.matches_key(&key)
            || !observed.matches_discovery(discovery)
            || !SelectedExtensionReplay::matches_predecessor(previous, observed.prefix())
            || !observed.same_resources(resources)
            || discovery
                .histories
                .as_ref()
                .is_some_and(|histories| !histories.same_budget(resources.descriptor_budget()))
            || previous.is_some_and(|previous| !previous.same_resources(resources))
        {
            return Err(ReplayError::Foreign.into());
        }
        Ok(previous)
    }

    #[doc(hidden)]
    pub fn advance_ordinary(
        &self,
        next: &SelectedExtensionReplay,
        resources: &SelectedScratchResources,
    ) -> Result<Self, SelectedScratchPrefixError> {
        let Self::Discover(discovery) = self else {
            return Err(ReplayError::Inactive.into());
        };
        let prefix = next.result().prefix();
        if !discovery.purpose().allows_result(next.result())
            || !discovery.selects_owner(prefix.owner())
            || discovery.purpose().is_pair() && discovery.generation != prefix.process_index()
        {
            return Err(ReplayError::Inactive.into());
        }
        if prefix.workspace().normalized_ref() != &discovery.workspace
            || prefix.policy() != &discovery.policy
            || !next.observed().matches_discovery(discovery)
            || !next.same_resources(resources)
            || discovery
                .histories
                .as_ref()
                .is_some_and(|histories| !histories.same_budget(resources.descriptor_budget()))
        {
            return Err(ReplayError::Foreign.into());
        }
        let slot = discovery.owner_slot(prefix.owner());
        let prior = discovery.histories();
        match (slot.map(|slot| &prior[slot]), &next.0.get().previous) {
            (Some(current), Some(previous)) if current.same_instance(previous) => {}
            (None, None) => {}
            _ => return Err(ReplayError::Foreign.into()),
        }
        let len = prior
            .len()
            .checked_add(usize::from(slot.is_none()))
            .ok_or_else(SelectedScratchPrefixError::operational)?;
        let bytes = len
            .checked_mul(std::mem::size_of::<SelectedExtensionReplay>())
            .ok_or_else(SelectedScratchPrefixError::operational)?;
        let credit = resources
            .descriptor_budget()
            .try_reserve(bytes)
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        let mut histories = Vec::new();
        histories
            .try_reserve_exact(len)
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        histories.extend(prior.iter().map(Dupe::dupe));
        if let Some(slot) = slot {
            histories[slot] = next.dupe();
        } else {
            histories.push(next.dupe());
        }
        let mut stage = discovery.as_ref().clone();
        stage.generation = stage
            .generation
            .checked_add(1)
            .ok_or_else(SelectedScratchPrefixError::operational)?;
        stage.histories = Some(
            credit
                .freeze(histories)
                .map_err(|_| SelectedScratchPrefixError::operational())?,
        );
        Ok(Self::Discover(Arc::new(stage)))
    }

    pub(super) fn for_owner(&self, key: &HostSelectedExtensionOwnerPureKey) -> bool {
        match self {
            Self::First(first) => {
                first.workspace() == &key.workspace && first.owner() == &key.owner
            }
            Self::Replay(replay) => replay.for_owner(key),
            Self::Discover(discovery) => {
                discovery.workspace == key.workspace
                    && match discovery.purpose() {
                        // A changed identity under the admitted name must still
                        // go through live authentication and be refused there.
                        DiscoveryPurpose::ScratchChildOwner(name) => {
                            key.owner.unique_name() == name
                        }
                        _ => discovery.selects_owner(&key.owner),
                    }
            }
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
        || epoch.observed().0.get().origin.mode() != CheckpointMode::Private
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
    ordinary: Option<&SelectedExtensionDiscovery>,
) -> Result<SourcePreparationOutcome<Option<SelectedExtensionReplay>>, SelectedScratchPrefixError> {
    if key.process_index == 0 {
        return Ok(SourcePreparationOutcome::Complete(None));
    }
    let epoch = match ordinary {
        Some(discovery) => discovery
            .history(&key.owner)
            .ok_or(ReplayError::Foreign)?
            .dupe(),
        None => live(ctx, key, resources).await?,
    };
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
    let result = match ordinary {
        Some(discovery) => super::observe_ordinary_at(ctx, &previous, discovery).await?,
        None => crate::dependency_cycle::compute_selected_scratch_prefix(ctx, &previous).await?,
    };
    let observed = match result {
        SourcePreparationOutcome::Need(need) => return Ok(SourcePreparationOutcome::Need(need)),
        SourcePreparationOutcome::Complete(result) => result?,
    };
    if &observed != record.observed() {
        return Err(ReplayError::ChangedInvocation.into());
    }
    Ok(SourcePreparationOutcome::Complete(Some(record.dupe())))
}
