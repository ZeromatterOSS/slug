//! Optional BUILD continuation proof from immutable operands and glob results.
//! Every hit replays glob traversal in the current DICE context. Quiet Query
//! can then reuse a validated data-only graph under the same allowance.

use std::any::Any;
use std::any::TypeId;
use std::hash::DefaultHasher;
use std::hash::Hash;
use std::hash::Hasher;
use std::sync::Mutex;

use slug_bzlmod_v2::WeakGeneratedRepositoryMapping;
use slug_workspace_v2::BudgetedImageBlock;
use slug_workspace_v2::ImageDescriptorBudget;
use slug_workspace_v2::ImageDescriptorReservation;
use starlark::environment::WeakFrozenModuleIdentity;
use starlark_map::Hashed;

use super::*;

// Separate from mandatory Source and the existing 8 MiB extension replay bank.
const MEMO_BYTES: usize = 512 * 1024;
const SLOTS: usize = 1024;
const MAX_ROWS: usize = 64;
const QUERY_PROBATION_SLOTS: usize = 256;
const QUERY_ENTRY_PEAK_BYTES: usize = MAX_RETAINED_ENTRY + ADDRESS_BYTES;
const MAX_QUERY_RETRY_DELAY: u16 = 512;
const MAX_RETAINED_ENTRY: usize = 128 * 1024;
const ADDRESS_SLOTS: usize = 2048;
const ADDRESS_BYTES: usize = ADDRESS_SLOTS * std::mem::size_of::<*const ()>();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub(crate) enum AdmissionRefusal {
    Shape,
    Slot,
    Budget,
    FullBody,
    Allocation,
    Cached,
    Busy,
    Retired,
}

impl AdmissionRefusal {
    pub(crate) const COUNT: usize = Self::Retired as usize + 1;
}

#[derive(Debug, Allocative)]
pub(crate) struct BuildGlobPrefixMemo {
    budget: ImageDescriptorBudget,
    rows: Mutex<Option<Slots>>,
}

#[derive(Debug, Allocative)]
struct Slots {
    rows: Vec<Option<BudgetedImageBlock<Prefix>>>,
    // These inline tables are paid by the memo block.
    refused: [u64; SLOTS.div_ceil(64)],
    // An intrinsic miss costs at most one measurement per physical slot.
    // Budget and allocation pressure use the separate retry policy.
    graph_shape_refused: [u64; SLOTS.div_ceil(64)],
    measuring: [u64; SLOTS.div_ceil(64)],
    query_accesses: u32,
    has_query_graph: bool,
    query_heat: [QueryHeat; SLOTS],
    query_probation: [QueryProbation; QUERY_PROBATION_SLOTS],
    _credit: ImageDescriptorReservation,
}

#[derive(Debug, Default, Clone, Copy, Allocative)]
struct QueryHeat(u32);

impl QueryHeat {
    // The epoch is the saturating u32 access count divided by SLOTS.
    fn new(epoch: u32, count: u8) -> Self {
        Self((epoch << 8) | u32::from(count))
    }

    fn score(self, epoch: u32) -> u8 {
        (self.0 as u8)
            .checked_shr(epoch.saturating_sub(self.0 >> 8))
            .unwrap_or(0)
    }

    fn touch(&mut self, epoch: u32) -> u8 {
        let count = self.score(epoch).saturating_add(1);
        *self = Self::new(epoch, count);
        count
    }
}

#[derive(Debug, Default, Clone, Copy, Allocative)]
struct QueryProbation {
    // This is only admission metadata. Actual reuse still checks the whole
    // Prefix, all current glob results, and the exact projection identity.
    fingerprint: u64,
    heat: QueryHeat,
    required_free: u32,
    delay: u16,
    wait: u16,
}

impl QueryProbation {
    fn score(&mut self, fingerprint: u64, epoch: u32, free: usize) -> Option<u8> {
        if self.fingerprint != fingerprint {
            *self = Self {
                fingerprint,
                ..Self::default()
            };
        }
        let score = self.heat.touch(epoch);
        if self.wait != 0 && (self.required_free == 0 || free < self.required_free as usize) {
            self.wait -= 1;
            return None;
        }
        Some(score)
    }

    fn refuse(&mut self, required_free: usize) {
        self.required_free = u32::try_from(required_free).unwrap_or(u32::MAX);
        self.delay = (self.delay * 2).clamp(2, MAX_QUERY_RETRY_DELAY);
        self.wait = self.delay;
    }

    fn admitted(&mut self) {
        self.required_free = 0;
        self.delay = 0;
        self.wait = 0;
    }
}

impl Slots {
    fn query_epoch(&self) -> u32 {
        self.query_accesses / SLOTS as u32
    }

    fn touch_query(&mut self) -> u32 {
        self.query_accesses = self.query_accesses.saturating_add(1);
        self.query_epoch()
    }

    fn probation_slot(&self, fingerprint: u64, epoch: u32) -> usize {
        // Offset independently of the package slot. A colder of the two
        // entries receives a foreign offer, so a scan cannot flush both.
        let first = (fingerprint % (QUERY_PROBATION_SLOTS as u64 / 2)) as usize * 2;
        let (left, right) = (
            &self.query_probation[first],
            &self.query_probation[first + 1],
        );
        if left.fingerprint == fingerprint {
            first
        } else if right.fingerprint == fingerprint
            || right.heat.score(epoch) < left.heat.score(epoch)
        {
            first + 1
        } else {
            first
        }
    }
}

#[derive(Debug, Allocative)]
pub(super) struct Prefix {
    package: PackageIdentifier,
    workspace: NormalizedAbsolutePath,
    logical_package_root: NormalizedAbsolutePath,
    package_dir: PathBuf,
    build_file: PathBuf,
    source: Arc<[u8]>,
    features: Arc<[CompactString]>,
    module_metadata: Option<(CompactString, CompactString)>,
    mapping: PrefixMapping,
    loads: Vec<LoadOccurrence>,
    pub(super) requests: Vec<(HostGlobLoadingRequest, HostGlobPrepared)>,
    terminal: Option<QueryTerminal>,
}

#[derive(Debug, Allocative)]
enum PrefixMapping {
    Generated {
        owner: WeakGeneratedRepositoryMapping,
        compact_group: Option<Box<str>>,
    },
    Owned(Arc<RunfilesRepositoryMapping>),
}

impl PrefixMapping {
    fn matches(&self, current: &RunfilesRepositoryMapping) -> bool {
        match self {
            Self::Generated {
                owner,
                compact_group,
            } => {
                compact_group.as_deref() == current.compact_group()
                    && owner.matches_ordered_entries(current.entries_owner())
            }
            Self::Owned(saved) => saved.as_ref() == current,
        }
    }
}

/// The concrete payload is projected before memo admission. The original
/// BUILD result, executable Starlark heaps, and observation epoch stay out.
pub(super) trait QueryGraphBody: Any + Allocative + fmt::Debug + Send + Sync {}
impl<T: Any + Allocative + fmt::Debug + Send + Sync> QueryGraphBody for T {}

#[derive(Debug, Allocative)]
struct QueryTerminal {
    projector: TypeId,
    apparent: Option<ApparentRepoName>,
    graph: Arc<dyn QueryGraphBody>,
}

type TerminalOffer<'a> = (
    TypeId,
    Option<&'a ApparentRepoName>,
    Arc<dyn QueryGraphBody>,
);

#[derive(Debug, Allocative)]
struct LoadOccurrence {
    raw: String,
    module: WeakFrozenModuleIdentity,
    // None denotes the raw manifest attached to the exact frozen module.
    retained_call_sources: Option<Arc<[BzlModuleSourceProvenance]>>,
}

impl LoadOccurrence {
    fn new(raw: &str, module: &FrozenBzlModule) -> Result<Self, AdmissionRefusal> {
        let identity = module
            .module
            .weak_identity()
            .ok_or(AdmissionRefusal::Shape)?;
        let attached = Self::attached_call_sources(module)
            .is_some_and(|sources| Arc::ptr_eq(sources, &module.manifest.reachable));
        Ok(Self {
            raw: raw.to_owned(),
            module: identity,
            retained_call_sources: (!attached).then(|| module.manifest.reachable.dupe()),
        })
    }

    fn attached_call_sources(
        module: &FrozenBzlModule,
    ) -> Option<&Arc<[BzlModuleSourceProvenance]>> {
        let data = module.module.client_data()?;
        Some(&crate::starlark_label::defining_module_source_manifest(data.to_value())?.reachable)
    }

    fn matches(&self, raw: &str, current: &FrozenBzlModule) -> bool {
        if self.raw != raw || !self.module.matches(&current.module) {
            return false;
        }
        // Only the newly admitted exact heap and module slot can lend these
        // immutable rows. Still check the current wrapper's ordered manifest.
        self.retained_call_sources
            .as_ref()
            .or_else(|| Self::attached_call_sources(current))
            .is_some_and(|expected| {
                Arc::ptr_eq(expected, &current.manifest.reachable)
                    || *expected == current.manifest.reachable
            })
    }
}

impl Prefix {
    pub(super) fn query_graph<T: QueryGraphBody>(
        &self,
        projector: TypeId,
        apparent: Option<&ApparentRepoName>,
    ) -> Option<Arc<T>> {
        let terminal = self.terminal.as_ref()?;
        if terminal.projector != projector || terminal.apparent.as_ref() != apparent {
            return None;
        }
        let graph: Arc<dyn Any + Send + Sync> = terminal.graph.dupe();
        Arc::downcast(graph).ok()
    }

    fn matches(
        &self,
        input: &HostPackageAttemptInput<'_>,
        mapping: &RunfilesRepositoryMapping,
    ) -> bool {
        self.package == input.package_identifier
            && self.package.package() == &input.package
            && self.workspace == input.workspace
            && self.logical_package_root == input.logical_package_root
            // Source names and the resulting package retain the exact spelling.
            && self.package_dir.as_os_str() == input.package_dir.as_os_str()
            && self.build_file.as_os_str() == input.build_file.as_os_str()
            && (Arc::ptr_eq(&self.source, &input.source) || self.source == input.source)
            && self.features == input.repository_features
            && self.module_metadata == input.associated_module_metadata
            && self.mapping.matches(mapping)
            && self.loads.len() == input.loaded_modules.len()
            && self.loads.iter().zip(input.loaded_modules.iter()).all(|(saved, (raw, current))| {
                saved.matches(raw, current)
            })
    }
}

impl BuildGlobPrefixMemo {
    pub(crate) fn new() -> Option<BudgetedImageBlock<Self>> {
        let budget = ImageDescriptorBudget::new(MEMO_BYTES);
        let bank_storage = allocative::size_of_reachable_up_to(
            &budget,
            MEMO_BYTES,
            64,
            &mut [std::ptr::null(); 8],
        )?;
        let control = budget.try_reserve(bank_storage).ok()?;
        let charged =
            SLOTS.checked_mul(std::mem::size_of::<Option<BudgetedImageBlock<Prefix>>>())?;
        let mut credit = budget.try_reserve(charged).ok()?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(SLOTS).ok()?;
        let over = rows.capacity().saturating_sub(SLOTS);
        credit
            .try_grow(over.checked_mul(std::mem::size_of::<Option<BudgetedImageBlock<Prefix>>>())?)
            .ok()?;
        rows.resize_with(SLOTS, || None);
        control
            .freeze(Self {
                budget,
                rows: Mutex::new(Some(Slots {
                    rows,
                    refused: [0; SLOTS.div_ceil(64)],
                    graph_shape_refused: [0; SLOTS.div_ceil(64)],
                    measuring: [0; SLOTS.div_ceil(64)],
                    query_accesses: 0,
                    has_query_graph: false,
                    query_heat: [QueryHeat::default(); SLOTS],
                    query_probation: [QueryProbation::default(); QUERY_PROBATION_SLOTS],
                    _credit: credit,
                })),
            })
            .ok()
    }

    #[cfg(test)]
    pub(crate) fn usage(&self) -> usize {
        self.budget.used_bytes()
    }

    #[cfg(test)]
    pub(crate) fn limit_measurement_for_test(
        &self,
        after_scratch: usize,
    ) -> ImageDescriptorReservation {
        self.budget
            .try_reserve(self.budget.limit_bytes() - self.usage() - ADDRESS_BYTES - after_scratch)
            .unwrap()
    }

    #[cfg(test)]
    pub(crate) fn bare_body_bytes_for_test(&self, package: &PackageIdentifier) -> Option<usize> {
        let prefix = self.rows.lock().unwrap().as_ref()?.rows[Self::slot(package)]
            .as_ref()?
            .dupe();
        assert_eq!(&prefix.get().package, package);
        assert!(prefix.get().terminal.is_none());
        let mut addresses = [std::ptr::null(); ADDRESS_SLOTS];
        allocative::size_of_reachable_up_to(
            prefix.get(),
            MAX_RETAINED_ENTRY,
            1 << 15,
            &mut addresses,
        )
    }

    pub(crate) fn retire(&self) {
        let retired = self
            .rows
            .lock()
            .expect("BUILD glob prefix memo poisoned")
            .take();
        drop(retired);
    }

    fn slot(package: &PackageIdentifier) -> usize {
        Hashed::new(package).hash().get() as usize % SLOTS
    }

    pub(super) fn find(
        &self,
        input: &HostPackageAttemptInput<'_>,
        mapping: &RunfilesRepositoryMapping,
    ) -> Option<BudgetedImageBlock<Prefix>> {
        let candidate = self
            .rows
            .lock()
            .expect("BUILD glob prefix memo poisoned")
            .as_ref()?
            .rows[Self::slot(&input.package_identifier)]
        .as_ref()?
        .dupe();
        // Compare and check visibility outside the lock. A miss still follows
        // normal parse/visibility ordering, including any input error.
        (candidate.get().matches(input, mapping)
            && validate_module_bzl_load_visibilities(
                &input.package_identifier,
                input.loaded_modules.modules(),
            )
            .is_ok())
        .then_some(candidate)
    }

    pub(super) fn record_query_graph_hit(&self, matched: &BudgetedImageBlock<Prefix>) {
        let index = Self::slot(&matched.get().package);
        let mut rows = self.rows.lock().expect("BUILD glob prefix memo poisoned");
        let Some(slots) = rows.as_mut() else { return };
        if slots.rows[index]
            .as_ref()
            .is_some_and(|row| std::ptr::eq(row.get(), matched.get()))
        {
            let epoch = slots.touch_query();
            slots.query_heat[index].touch(epoch);
        }
    }

    fn free_bytes(&self) -> usize {
        self.budget.limit_bytes() - self.budget.used_bytes()
    }

    fn make_terminal_room(&self, target: usize, heat: u8, requested: usize) -> bool {
        if heat < 2 {
            return false;
        }
        let mut rows = self.rows.lock().expect("BUILD glob prefix memo poisoned");
        let Some(slots) = rows.as_mut() else {
            return false;
        };
        let shortfall = requested.saturating_sub(self.free_bytes());
        if shortfall == 0 {
            return true;
        }
        let mut selected = [0u64; SLOTS.div_ceil(64)];
        let mut reclaimed = 0;
        let epoch = slots.query_epoch();
        for (index, row) in slots.rows.iter().enumerate() {
            let word = index / 64;
            let mask = 1u64 << (index % 64);
            if index != target
                && slots.measuring[word] & mask == 0
                && slots.query_heat[index].score(epoch) < heat
                && let Some(row) = row
                && row.get().terminal.is_some()
                && row.is_only_owner()
            {
                selected[word] |= mask;
                reclaimed += row.charged_bytes();
                if reclaimed >= shortfall {
                    break;
                }
            }
        }
        if reclaimed < shortfall {
            return false;
        }
        // Readers cannot take another borrow between the uniqueness check and
        // removal. The candidate subsequently debits the actual bank.
        for (word, mut bits) in selected.into_iter().enumerate() {
            while bits != 0 {
                let index = word * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                drop(slots.rows[index].take());
                slots.query_heat[index] = QueryHeat::default();
            }
        }
        self.free_bytes() >= requested
    }

    pub(super) fn remember(
        &self,
        input: &HostPackageAttemptInput<'_>,
        mapping: &Arc<RunfilesRepositoryMapping>,
        prepared: &SmallMap<HostGlobLoadingRequest, HostGlobPrepared>,
    ) -> Result<(), AdmissionRefusal> {
        self.remember_slot(input, mapping, prepared, None, true, |_| {})
            .map(|_| ())
    }

    pub(super) fn remember_query_graph<T: QueryGraphBody>(
        &self,
        input: &HostPackageAttemptInput<'_>,
        mapping: &Arc<RunfilesRepositoryMapping>,
        prepared: &SmallMap<HostGlobLoadingRequest, HostGlobPrepared>,
        projector: TypeId,
        apparent: Option<&ApparentRepoName>,
        graph: Arc<T>,
        remember_bare: bool,
        observe_measurement: impl FnOnce(Result<(), AdmissionRefusal>),
    ) -> Result<bool, AdmissionRefusal> {
        self.remember_slot(
            input,
            mapping,
            prepared,
            Some((projector, apparent, graph)),
            remember_bare,
            observe_measurement,
        )
    }

    fn remember_slot(
        &self,
        input: &HostPackageAttemptInput<'_>,
        mapping: &Arc<RunfilesRepositoryMapping>,
        prepared: &SmallMap<HostGlobLoadingRequest, HostGlobPrepared>,
        terminal: Option<TerminalOffer<'_>>,
        remember_bare: bool,
        observe_measurement: impl FnOnce(Result<(), AdmissionRefusal>),
    ) -> Result<bool, AdmissionRefusal> {
        use AdmissionRefusal::*;

        let index = Self::slot(&input.package_identifier);
        let (word, mask) = (index / 64, 1u64 << (index % 64));
        let terminal_key = terminal.as_ref().map(|(projector, apparent, _)| {
            let mut hash = DefaultHasher::new();
            input.package_identifier.hash(&mut hash);
            projector.hash(&mut hash);
            apparent.hash(&mut hash);
            hash.finish()
        });
        let (offer, remember_bare) = {
            let mut rows = self.rows.lock().expect("BUILD glob prefix memo poisoned");
            let slots = rows.as_mut().ok_or(Retired)?;
            if slots.measuring[word] & mask != 0 {
                return Err(Busy);
            }
            let old = slots.rows[index].as_ref().map(BudgetedImageBlock::get);
            let collides = old.is_some_and(|row| row.package != input.package_identifier);
            // A failed terminal upgrade must not displace an existing graph
            // with a bare proof. Ordinary bare rows keep their existing lane.
            let bare = remember_bare
                && !collides
                && slots.refused[word] & mask == 0
                && (terminal_key.is_none() || old.is_none_or(|row| row.terminal.is_none()));
            let collision_with_bare = collides && old.is_some_and(|row| row.terminal.is_none());
            let graph = terminal_key
                .map(|fingerprint| {
                    if collision_with_bare {
                        return Err(Slot);
                    }
                    if slots.graph_shape_refused[word] & mask != 0 {
                        return Err(Cached);
                    }
                    let epoch = slots.touch_query();
                    let probation = slots.probation_slot(fingerprint, epoch);
                    let free = self.free_bytes();
                    let entry = &mut slots.query_probation[probation];
                    let heat = entry.score(fingerprint, epoch, free).ok_or(Cached)?;
                    if heat < 2 && slots.has_query_graph && free < QUERY_ENTRY_PEAK_BYTES {
                        return Err(Cached);
                    }
                    if collides && (heat < 2 || slots.query_heat[index].score(epoch) >= heat) {
                        return Err(Slot);
                    }
                    Ok((fingerprint, probation, heat))
                })
                .transpose();
            let offer = match graph {
                Ok(offer) => offer,
                Err(_) if bare => None,
                Err(refused) => return Err(refused),
            };
            if offer.is_none() && !bare {
                return Err(if collides { Slot } else { Cached });
            }
            slots.measuring[word] |= mask;
            (offer, bare)
        };
        let mut required_free = 0;
        let mut room = |requested: usize, already_paid: usize| {
            if self.free_bytes() >= requested
                || offer.is_some_and(|(_, _, heat)| self.make_terminal_room(index, heat, requested))
            {
                true
            } else {
                required_free = required_free.max(requested.saturating_add(already_paid));
                false
            }
        };
        let offered = if offer.is_some() { terminal } else { None };
        let mut candidate = self.measure_candidate(input, mapping, prepared, offered, &mut room);
        if offer.is_some() {
            observe_measurement(candidate.as_ref().map(|_| ()).map_err(|refused| *refused));
        }
        let graph_refused = offer.is_some() && candidate.is_err();
        let graph_shape_refused =
            offer.is_some() && matches!(candidate.as_ref(), Err(Shape | FullBody));
        let offered_bare = offer.is_none() || graph_refused && remember_bare;
        if offer.is_some() && offered_bare {
            candidate = self.measure_candidate(input, mapping, prepared, None, &mut |_, _| false);
        }
        let replaced = {
            let mut rows = self.rows.lock().expect("BUILD glob prefix memo poisoned");
            let slots = rows.as_mut().ok_or(Retired)?;
            slots.measuring[word] &= !mask;
            if graph_shape_refused {
                slots.graph_shape_refused[word] |= mask;
            } else if let Some((fingerprint, index, _)) = offer {
                let entry = &mut slots.query_probation[index];
                if entry.fingerprint == fingerprint {
                    if graph_refused {
                        entry.refuse(required_free);
                    } else {
                        entry.admitted();
                    }
                }
            }
            match candidate {
                Ok(candidate) => {
                    let epoch = slots.query_epoch();
                    if let Some((_, _, heat)) = offer
                        && slots.rows[index]
                            .as_ref()
                            .is_some_and(|old| old.get().package != input.package_identifier)
                        && slots.query_heat[index].score(epoch) >= heat
                    {
                        return Err(Slot);
                    }
                    if offered_bare {
                        slots.query_heat[index] = QueryHeat::default();
                    } else {
                        slots.has_query_graph = true;
                        slots.query_heat[index] =
                            QueryHeat::new(epoch, offer.expect("terminal offer").2);
                    }
                    slots.rows[index].replace(candidate)
                }
                Err(refused) => {
                    if offered_bare {
                        slots.refused[word] |= mask;
                    }
                    return Err(refused);
                }
            }
        };
        drop(replaced);
        Ok(!offered_bare)
    }

    fn measure_candidate(
        &self,
        input: &HostPackageAttemptInput<'_>,
        mapping: &Arc<RunfilesRepositoryMapping>,
        prepared: &SmallMap<HostGlobLoadingRequest, HostGlobPrepared>,
        terminal: Option<TerminalOffer<'_>>,
        room: &mut impl FnMut(usize, usize) -> bool,
    ) -> Result<BudgetedImageBlock<Prefix>, AdmissionRefusal> {
        use AdmissionRefusal::*;

        if (terminal.is_none() && prepared.is_empty())
            || prepared.len() > MAX_ROWS
            || input.loaded_modules.len() > MAX_ROWS
            || prepared.values().any(|outcome| outcome.is_err())
        {
            return Err(Shape);
        }
        // Prepay the shallow allocations before copying. Shared input/result
        // owners still belong to this live driver until the final admission.
        // Both row counts have already been checked against MAX_ROWS.
        let generated_mapping = input
            .canonical_repository_route
            .and_then(|route| route.weak_generated_mapping(mapping.entries_owner()));
        let group = generated_mapping.as_ref().and(mapping.compact_group());
        let rows =
            prepared.len() * std::mem::size_of::<(HostGlobLoadingRequest, HostGlobPrepared)>();
        let loads = input.loaded_modules.len() * std::mem::size_of::<LoadOccurrence>();
        let shallow = [
            rows,
            loads,
            group.map_or(0, str::len),
            input.package_dir.as_os_str().len(),
            input.build_file.as_os_str().len(),
            terminal
                .as_ref()
                .and_then(|(_, apparent, _)| *apparent)
                .map_or(0, |name| name.as_str().len()),
        ]
        .into_iter()
        .chain(input.loaded_modules.iter().map(|(raw, _)| raw.len()))
        .chain(
            input
                .associated_module_metadata
                .iter()
                .flat_map(|(name, version)| [name.len(), version.len()]),
        )
        .try_fold(0usize, usize::checked_add)
        .ok_or(Shape)?;
        if shallow > MAX_RETAINED_ENTRY {
            return Err(Shape);
        }
        let is_graph = terminal.is_some();
        if is_graph && !room(shallow.checked_add(ADDRESS_BYTES).ok_or(Shape)?, 0) {
            return Err(Budget);
        }
        let mut credit = self.budget.try_reserve(shallow).map_err(|_| Budget)?;
        // Keep the measurement table outside the charged prefix and its loop.
        let mut address_credit = self.budget.try_reserve(ADDRESS_BYTES).map_err(|_| Budget)?;
        let mut addresses = Vec::new();
        addresses
            .try_reserve_exact(ADDRESS_SLOTS)
            .map_err(|_| Allocation)?;
        address_credit
            .try_grow((addresses.capacity() - ADDRESS_SLOTS) * std::mem::size_of::<*const ()>())
            .map_err(|_| Budget)?;
        addresses.resize(ADDRESS_SLOTS, std::ptr::null());
        let mut loads = Vec::new();
        loads
            .try_reserve_exact(input.loaded_modules.len())
            .map_err(|_| Allocation)?;
        let mut requests = Vec::new();
        requests
            .try_reserve_exact(prepared.len())
            .map_err(|_| Allocation)?;
        let extra_load = (loads.capacity() - input.loaded_modules.len())
            .checked_mul(std::mem::size_of::<LoadOccurrence>())
            .ok_or(Shape)?;
        let extra_request = (requests.capacity() - prepared.len())
            .checked_mul(std::mem::size_of::<(
                HostGlobLoadingRequest,
                HostGlobPrepared,
            )>())
            .ok_or(Shape)?;
        credit
            .try_grow(extra_load.checked_add(extra_request).ok_or(Shape)?)
            .map_err(|_| Budget)?;
        for (raw, module) in input.loaded_modules.iter() {
            loads.push(LoadOccurrence::new(raw, module)?);
        }
        requests.extend(
            prepared
                .iter()
                .map(|(request, outcome)| (request.dupe(), outcome.dupe())),
        );
        let candidate = Prefix {
            package: input.package_identifier.clone(),
            workspace: input.workspace.dupe(),
            logical_package_root: input.logical_package_root.dupe(),
            package_dir: input.package_dir.clone(),
            build_file: input.build_file.clone(),
            source: input.source.dupe(),
            features: input.repository_features.dupe(),
            module_metadata: input.associated_module_metadata.clone(),
            mapping: match generated_mapping {
                Some(owner) => PrefixMapping::Generated {
                    owner,
                    compact_group: group.map(Box::from),
                },
                None => PrefixMapping::Owned(mapping.dupe()),
            },
            loads,
            requests,
            terminal: terminal.map(|(projector, apparent, graph)| QueryTerminal {
                projector,
                apparent: apparent.cloned(),
                graph,
            }),
        };
        // The scratch debit is live while the meter reads the body. Only
        // credit already held for this candidate augments the free headroom.
        let retainable = self
            .budget
            .limit_bytes()
            .saturating_sub(self.budget.used_bytes())
            .saturating_add(credit.charged_bytes())
            .min(MAX_RETAINED_ENTRY);
        // A first graph offer distinguishes immutable body shape from
        // current room. Its original scratch-inclusive limit still governs
        // admission, and the bounded census uses the same prepaid scratch.
        let measurement_limit = if candidate.terminal.is_some() {
            MAX_RETAINED_ENTRY
        } else {
            retainable
        };
        let bytes = allocative::size_of_reachable_up_to(
            &candidate,
            measurement_limit,
            1 << 15,
            &mut addresses,
        )
        .ok_or(FullBody)?;
        if is_graph {
            let additional = bytes.saturating_sub(credit.charged_bytes());
            if !room(
                additional,
                address_credit.charged_bytes() + credit.charged_bytes(),
            ) {
                return Err(Budget);
            }
            // Count the real full body and measurement table at the same
            // instant, with all retained old blocks still paid.
            credit.try_grow(additional).map_err(|_| Budget)?;
        } else if bytes > retainable {
            return Err(Budget);
        }
        drop(addresses);
        drop(address_credit);
        if let Some(additional) = bytes.checked_sub(credit.charged_bytes()) {
            credit.try_grow(additional).map_err(|_| Budget)?;
        } else {
            credit.shrink_to(bytes).map_err(|_| Budget)?;
        }
        credit.freeze(candidate).map_err(|_| Budget)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_pressure_keeps_hot_same_slot_and_borrowed_prefixes() {
        let memo = BuildGlobPrefixMemo::new().unwrap();
        let memo = memo.get();
        let mut rows = memo.rows.lock().unwrap();
        let slots = rows.as_mut().unwrap();
        for (index, name) in ["target", "borrowed", "cold", "other", "hot", "bare"]
            .into_iter()
            .enumerate()
        {
            let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
            let prefix = Prefix {
                package: PackageIdentifier::new(
                    CanonicalRepoName::root(),
                    PackagePath::parse(name).unwrap(),
                ),
                workspace: workspace.dupe(),
                logical_package_root: workspace,
                package_dir: PathBuf::from("/workspace"),
                build_file: PathBuf::from("/workspace/BUILD.bazel"),
                source: Arc::from([]),
                features: Arc::from([]),
                module_metadata: None,
                mapping: PrefixMapping::Owned(Arc::new(RunfilesRepositoryMapping::empty())),
                loads: Vec::new(),
                requests: Vec::new(),
                terminal: (name != "bare").then(|| QueryTerminal {
                    projector: TypeId::of::<()>(),
                    apparent: None,
                    graph: Arc::new(()),
                }),
            };
            slots.rows[index] = Some(
                memo.budget
                    .try_reserve(2048)
                    .unwrap()
                    .freeze(prefix)
                    .unwrap(),
            );
        }
        let borrowed = slots.rows[1].as_ref().unwrap().dupe();
        let released = slots.rows[2].as_ref().unwrap().charged_bytes();
        let protected = slots.rows[3].as_ref().unwrap().dupe();
        slots.query_heat[4] = QueryHeat::new(0, 3);
        drop(rows);
        let pressure = memo.budget.try_reserve(memo.free_bytes() - 1).unwrap();

        assert!(!memo.make_terminal_room(0, 2, released + 2));
        assert_eq!(memo.free_bytes(), 1);
        drop(protected);
        assert!(memo.make_terminal_room(0, 2, released + 1));
        assert_eq!(memo.free_bytes(), released + 1);
        let exact = memo.budget.try_reserve(released + 1).unwrap();
        assert!(memo.budget.try_reserve(1).is_err());
        let rows = memo.rows.lock().unwrap();
        let slots = rows.as_ref().unwrap();
        assert_eq!(
            slots.rows[..6]
                .iter()
                .map(Option::is_some)
                .collect::<Vec<_>>(),
            [true, true, false, true, true, true],
        );
        assert_eq!(borrowed.get().package.package().as_str(), "borrowed");
        drop((rows, exact, pressure, borrowed));
    }

    #[test]
    fn query_pressure_rearms_on_exact_headroom_without_polluting_foreign_offers() {
        let mut admission = QueryProbation::default();
        assert_eq!(admission.score(37, 0, 0), Some(1));
        admission.refuse(100);
        assert_eq!(admission.score(37, 0, 99), None);
        assert_eq!(admission.score(37, 0, 100), Some(3));
        admission.refuse(0);
        assert_eq!(admission.score(37, 0, 100), None);
        assert_eq!(admission.score(99, 0, 0), Some(1));
    }

    fn identity(name: &str) -> BzlModuleIdentity {
        BzlModuleIdentity {
            label: CanonicalLabel::parse(&format!("@@//pkg:{name}.bzl")).unwrap(),
            source: slug_build_api_v2::ModuleSourceOrigin::Workspace(
                format!("/workspace/pkg/{name}.bzl").into(),
            ),
            repository_mapping: Arc::from([]),
        }
    }

    fn frozen(manifest: BzlLoadManifest, attach: bool) -> FrozenBzlModule {
        let module = Module::new();
        module.set("marker", module.heap().alloc_str("original").to_value());
        if attach {
            crate::starlark_label::attach_defining_module_manifest(&module, &manifest).unwrap();
        }
        FrozenBzlModule {
            semantic_inputs: None,
            module: module.freeze().unwrap(),
            path: manifest.root.source.diagnostic_path().into_owned(),
            loads: Vec::new(),
            bzl_load_visibility: BzlEvaluationContext::from_identity(manifest.root.clone())
                .bzl_load_visibility(),
            manifest,
            retained_bzl_modules: Arc::from([]),
        }
    }

    #[test]
    fn attached_call_sources_are_borrowed_only_from_the_exact_frozen_module() {
        let child = frozen(
            BzlLoadManifest::new(
                identity("child"),
                [1; 32],
                std::iter::empty::<&FrozenBzlModule>(),
            ),
            true,
        );
        let original = frozen(
            BzlLoadManifest::new(identity("root"), [2; 32], [&child]),
            true,
        );
        let owner = Arc::downgrade(&original.manifest.reachable);
        let orig_count = owner.strong_count();
        let saved = LoadOccurrence::new(":root.bzl", &original).unwrap();
        assert!(saved.retained_call_sources.is_none());
        assert_eq!(owner.strong_count(), orig_count);

        let mut wrapper = original.clone();
        let mut rows = wrapper.manifest.reachable.to_vec();
        wrapper.manifest.reachable = rows.clone().into();
        assert!(!Arc::ptr_eq(
            &original.manifest.reachable,
            &wrapper.manifest.reachable
        ));
        assert!(saved.matches(":root.bzl", &wrapper));
        assert!(!saved.matches(":other.bzl", &wrapper));
        let foreign = frozen(wrapper.manifest.clone(), true);
        assert!(!saved.matches(":root.bzl", &foreign));

        rows.swap(0, 1);
        wrapper.manifest.reachable = rows.clone().into();
        assert!(!saved.matches(":root.bzl", &wrapper));
        rows.swap(0, 1);
        rows[1].source_digest = [9; 32];
        wrapper.manifest.reachable = rows.into();
        assert!(!saved.matches(":root.bzl", &wrapper));
        assert!(
            LoadOccurrence::new(":root.bzl", &wrapper)
                .unwrap()
                .retained_call_sources
                .is_some()
        );

        let unattached = frozen(original.manifest.clone(), false);
        let fallback = LoadOccurrence::new(":root.bzl", &unattached).unwrap();
        assert!(fallback.retained_call_sources.is_some());
        assert!(fallback.matches(":root.bzl", &unattached));
        drop((fallback, unattached, wrapper, original));
        assert_eq!(owner.strong_count(), 0);
        assert!(!saved.matches(":root.bzl", &foreign));
    }
}
