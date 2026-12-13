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

#[derive(Debug, Allocative)]
pub(crate) struct BuildGlobPrefixMemo {
    budget: ImageDescriptorBudget,
    rows: Mutex<Option<Slots>>,
}

#[derive(Debug, Allocative)]
struct Slots {
    rows: Vec<Option<BudgetedImageBlock<Prefix>>>,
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
            && self.loads.iter().zip(input.loaded_modules).all(|(saved, (raw, current))| {
                saved.raw == *raw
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
    pub(crate) fn exhaust_for_test(&self) -> ImageDescriptorReservation {
        self.budget
            .try_reserve(self.budget.limit_bytes() - self.usage())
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
            && validate_direct_bzl_load_visibilities(
                &input.package_identifier,
                input.loaded_modules,
            )
            .is_ok())
        .then_some(candidate)
    }

    pub(super) fn remember(
        &self,
        input: &HostPackageAttemptInput<'_>,
        mapping: &Arc<RunfilesRepositoryMapping>,
        prepared: &SmallMap<HostGlobLoadingRequest, HostGlobPrepared>,
    ) -> Option<()> {
        if prepared.is_empty()
            || prepared.len() > MAX_ROWS
            || input.loaded_modules.len() > MAX_ROWS
            || prepared.values().any(|outcome| outcome.is_err())
        {
            return None;
        }
        let index = Self::slot(&input.package_identifier);
        let can_replace = |slots: &Slots| {
            slots.rows[index]
                .as_ref()
                .is_none_or(|old| old.get().package == input.package_identifier)
        };
        if !can_replace(
            self.rows
                .lock()
                .expect("BUILD glob prefix memo poisoned")
                .as_ref()?,
        ) {
            return None;
        }
        // Prepay the shallow allocations before copying. Shared input/result
        // owners still belong to this live driver until the final admission.
        let shallow = input
            .package_dir
            .as_os_str()
            .len()
            .checked_add(input.build_file.as_os_str().len())?
            .checked_add(prepared.len().checked_mul(std::mem::size_of::<(
                HostGlobLoadingRequest,
                HostGlobPrepared,
            )>())?)?
            .checked_add(
                input
                    .loaded_modules
                    .len()
                    .checked_mul(std::mem::size_of::<LoadOccurrence>())?,
            )?;
        let shallow = input
            .loaded_modules
            .iter()
            .try_fold(shallow, |size, (raw, _)| size.checked_add(raw.len()))?;
        let shallow = if let Some((name, version)) = &input.associated_module_metadata {
            shallow
                .checked_add(name.len())?
                .checked_add(version.len())?
        } else {
            shallow
        };
        if shallow > MAX_RETAINED_ENTRY {
            return None;
        }
        let mut credit = self.budget.try_reserve(shallow).ok()?;
        // Keep the measurement table outside the charged prefix and its loop.
        let mut address_credit = self
            .budget
            .try_reserve(ADDRESS_SLOTS * std::mem::size_of::<*const ()>())
            .ok()?;
        let mut addresses = Vec::new();
        addresses.try_reserve_exact(ADDRESS_SLOTS).ok()?;
        address_credit
            .try_grow((addresses.capacity() - ADDRESS_SLOTS) * std::mem::size_of::<*const ()>())
            .ok()?;
        addresses.resize(ADDRESS_SLOTS, std::ptr::null());
        let mut loads = Vec::new();
        loads.try_reserve_exact(input.loaded_modules.len()).ok()?;
        let mut requests = Vec::new();
        requests.try_reserve_exact(prepared.len()).ok()?;
        let extra_load = (loads.capacity() - input.loaded_modules.len())
            .checked_mul(std::mem::size_of::<LoadOccurrence>())?;
        let extra_request = (requests.capacity() - prepared.len()).checked_mul(
            std::mem::size_of::<(HostGlobLoadingRequest, HostGlobPrepared)>(),
        )?;
        credit
            .try_grow(extra_load.checked_add(extra_request)?)
            .ok()?;
        for (raw, module) in input.loaded_modules {
            loads.push(LoadOccurrence {
                raw: raw.clone(),
                module: module.module.weak_identity()?,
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
        let bytes = allocative::size_of_reachable_up_to(
            &candidate,
            MAX_RETAINED_ENTRY,
            1 << 15,
            &mut addresses,
        )?;
        drop(addresses);
        drop(address_credit);
        if let Some(additional) = bytes.checked_sub(credit.charged_bytes()) {
            credit.try_grow(additional).ok()?;
        } else {
            credit.shrink_to(bytes).ok()?;
        }
        let candidate = credit.freeze(candidate).ok()?;
        let replaced = {
            let mut rows = self.rows.lock().expect("BUILD glob prefix memo poisoned");
            let slots = rows.as_mut().filter(|slots| can_replace(slots))?;
            slots.rows[index].replace(candidate)
        };
        drop(replaced);
        Some(())
    }
}
