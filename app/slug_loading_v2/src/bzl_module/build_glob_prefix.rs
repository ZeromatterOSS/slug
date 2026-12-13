//! Optional BUILD continuation proof. Retains only immutable operands and
//! successful glob results. Every hit replays traversal through the current DICE
//! context and runs the terminal BUILD attempt normally.

use std::sync::Mutex;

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
    // Inline storage paid by the memo block. Lookup uses the existing row
    // even if a replacement failed or is being measured.
    refused: [u64; SLOTS.div_ceil(64)],
    measuring: [u64; SLOTS.div_ceil(64)],
    _credit: ImageDescriptorReservation,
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
    mapping: Arc<RunfilesRepositoryMapping>,
    loads: Vec<LoadOccurrence>,
    pub(super) requests: Vec<(HostGlobLoadingRequest, HostGlobPrepared)>,
}

#[derive(Debug, Allocative)]
struct LoadOccurrence {
    raw: String,
    module: WeakFrozenModuleIdentity,
    call_sources: Arc<[BzlModuleSourceProvenance]>,
}

impl Prefix {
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
            && self.mapping.as_ref() == mapping
            && self.loads.len() == input.loaded_modules.len()
            && self.loads.iter().zip(input.loaded_modules.iter()).all(|(saved, (raw, current))| {
                saved.raw == raw
                    && saved.module.matches(&current.module)
                    && saved.call_sources == current.manifest.reachable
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
                    measuring: [0; SLOTS.div_ceil(64)],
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

    pub(super) fn remember(
        &self,
        input: &HostPackageAttemptInput<'_>,
        mapping: &Arc<RunfilesRepositoryMapping>,
        prepared: &SmallMap<HostGlobLoadingRequest, HostGlobPrepared>,
    ) -> Result<(), AdmissionRefusal> {
        use AdmissionRefusal::*;

        let index = Self::slot(&input.package_identifier);
        let (word, mask) = (index / 64, 1u64 << (index % 64));
        {
            let mut rows = self.rows.lock().expect("BUILD glob prefix memo poisoned");
            let slots = rows.as_mut().ok_or(Retired)?;
            if slots.rows[index]
                .as_ref()
                .is_some_and(|old| old.get().package != input.package_identifier)
            {
                return Err(Slot);
            }
            if slots.refused[word] & mask != 0 {
                return Err(Cached);
            }
            if slots.measuring[word] & mask != 0 {
                return Err(Busy);
            }
            slots.measuring[word] |= mask;
        }
        // All work is synchronous and outside the lock. Do not retain the
        // offered operands or evict an existing row on any failed attempt.
        let candidate = self.measure_candidate(input, mapping, prepared);
        let replaced = {
            let mut rows = self.rows.lock().expect("BUILD glob prefix memo poisoned");
            let slots = rows.as_mut().ok_or(Retired)?;
            slots.measuring[word] &= !mask;
            match candidate {
                Ok(candidate) => slots.rows[index].replace(candidate),
                Err(refused) => {
                    slots.refused[word] |= mask;
                    return Err(refused);
                }
            }
        };
        drop(replaced);
        Ok(())
    }

    fn measure_candidate(
        &self,
        input: &HostPackageAttemptInput<'_>,
        mapping: &Arc<RunfilesRepositoryMapping>,
        prepared: &SmallMap<HostGlobLoadingRequest, HostGlobPrepared>,
    ) -> Result<BudgetedImageBlock<Prefix>, AdmissionRefusal> {
        use AdmissionRefusal::*;

        if prepared.is_empty()
            || prepared.len() > MAX_ROWS
            || input.loaded_modules.len() > MAX_ROWS
            || prepared.values().any(|outcome| outcome.is_err())
        {
            return Err(Shape);
        }
        // Prepay the shallow allocations before copying. Shared input/result
        // owners still belong to this live driver until the final admission.
        // Both row counts have already been checked against MAX_ROWS.
        let rows =
            prepared.len() * std::mem::size_of::<(HostGlobLoadingRequest, HostGlobPrepared)>();
        let loads = input.loaded_modules.len() * std::mem::size_of::<LoadOccurrence>();
        let shallow = [
            rows,
            loads,
            input.package_dir.as_os_str().len(),
            input.build_file.as_os_str().len(),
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
            loads.push(LoadOccurrence {
                raw: raw.to_owned(),
                module: module.module.weak_identity().ok_or(Shape)?,
                call_sources: module.manifest.reachable.dupe(),
            });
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
            mapping: mapping.dupe(),
            loads,
            requests,
        };
        // The scratch debit is live while the meter reads the body. Only
        // credit already held for this candidate augments the free headroom.
        let retainable = self
            .budget
            .limit_bytes()
            .saturating_sub(self.budget.used_bytes())
            .saturating_add(credit.charged_bytes())
            .min(MAX_RETAINED_ENTRY);
        let bytes =
            allocative::size_of_reachable_up_to(&candidate, retainable, 1 << 15, &mut addresses)
                .ok_or(FullBody)?;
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
