//! Byte custody for the native materialization projection. No physical authority.
use std::alloc::Layout;
use std::ffi::OsString;
use std::ops::Deref;

use RepositoryMaterializationResultEpochError as Error;
use slug_workspace_v2::ImageDescriptorBudget;
use slug_workspace_v2::ImageDescriptorReservation;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;

use super::*;

pub(super) type MaterializationRow = Arc<MaterializationOwner<RepositoryMaterializationEpochEntry>>;
pub(super) type MaterializationEntries = SmallMap<CanonicalRepoName, MaterializationRow>;

/// Rows can outlive both maps via a DICE slot, projection or retained inventory.
#[doc(hidden)]
#[derive(Allocative)]
pub struct MaterializationOwner<T> {
    pub(super) value: T,
    #[allocative(skip)]
    credit: Option<ImageDescriptorReservation>,
}
impl<T> MaterializationOwner<T> {
    pub(super) fn unmetered(value: T) -> Arc<Self> {
        Arc::new(Self {
            value,
            credit: None,
        })
    }

    fn admitted(value: T, credit: ImageDescriptorReservation) -> Arc<Self> {
        Arc::new(Self {
            value,
            credit: Some(credit),
        })
    }

    fn charged_to(&self, bank: &ImageDescriptorBudget) -> bool {
        self.credit
            .as_ref()
            .is_some_and(|credit| credit.same_budget(bank))
    }

    #[cfg(test)]
    pub(super) fn charge_for_test(&self) -> usize {
        self.credit.as_ref().unwrap().charged_bytes()
    }
}
impl<T> Deref for MaterializationOwner<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}
impl<T> AsRef<T> for MaterializationOwner<T> {
    fn as_ref(&self) -> &T {
        &self.value
    }
}
impl<T: fmt::Debug> fmt::Debug for MaterializationOwner<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.value, f)
    }
}
impl<T: PartialEq> PartialEq for MaterializationOwner<T> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}
impl<T: Eq> Eq for MaterializationOwner<T> {}

fn owner_bytes<T>() -> Result<usize, Error> {
    let (layout, _) = Layout::new::<[usize; 2]>()
        .extend(Layout::new::<MaterializationOwner<T>>())
        .map_err(|_| Error::RetainedOutputLimit)?;
    Ok(layout.pad_to_align().size())
}

fn split(
    credit: &mut ImageDescriptorReservation,
    bytes: usize,
) -> Result<ImageDescriptorReservation, Error> {
    credit
        .try_split_off(bytes)
        .map_err(|_| Error::RetainedOutputLimit)
}

fn row_bytes(entry: &RepositoryMaterializationEpochEntry) -> Result<usize, Error> {
    use RepositoryMaterializationResult as R;
    let body = match &entry.result {
        R::Success(RepositoryMaterializationSuccess::Immutable {
            generation_root, ..
        }) => generation_root.as_os_str().len(),
        R::Success(RepositoryMaterializationSuccess::Local) => 0,
        R::SpecError(message)
        | R::TransportError { message, .. }
        | R::MaterializationError { message, .. } => {
            // compact_str 0.8.2 clones only heap strings, via a fresh constructor.
            let inline = std::mem::size_of::<CompactString>();
            let word = std::mem::size_of::<usize>();
            let len = message.len();
            if !message.is_heap_allocated() || len <= inline {
                0
            } else {
                let capacity = len.max(inline + word);
                if cfg!(target_pointer_width = "32") && capacity > (1 << 24) - 2 {
                    // The 32-bit heap-capacity layout adds an aligned usize.
                    capacity
                        .checked_add(word)
                        .and_then(|bytes| bytes.checked_next_multiple_of(word))
                        .ok_or(Error::RetainedOutputLimit)?
                } else {
                    capacity
                }
            }
        }
    };
    owner_bytes::<RepositoryMaterializationEpochEntry>()?
        .checked_add(body)
        .ok_or(Error::RetainedOutputLimit)
}

fn copy_result(
    result: &RepositoryMaterializationResult,
) -> Result<RepositoryMaterializationResult, Error> {
    use RepositoryMaterializationSuccess::Immutable;
    let RepositoryMaterializationResult::Success(Immutable {
        source_identity,
        generation_root,
        observation_instance,
        path_policy,
    }) = result
    else {
        return Ok(result.clone());
    };
    let bytes = generation_root.as_os_str().len();
    let mut path = OsString::new();
    path.try_reserve_exact(bytes)
        .map_err(|_| Error::RetainedOutputLimit)?;
    if path.capacity() != bytes {
        return Err(Error::RetainedOutputLimit);
    }
    path.push(generation_root.as_os_str());
    Ok(RepositoryMaterializationResult::Success(Immutable {
        source_identity: source_identity.clone(),
        generation_root: path.into(),
        observation_instance: *observation_instance,
        path_policy: *path_policy,
    }))
}

type RankedRow<'a> = (usize, &'a RepositoryMaterializationEpochEntry);

struct ProjectionStorage {
    count: usize,
    scratch: usize,
    map: usize,
    peak: usize,
}
impl ProjectionStorage {
    fn quote<'a>(
        mut entries: impl Iterator<Item = &'a RepositoryMaterializationEpochEntry>,
        previous: Option<&RepositoryMaterializationResultEpoch>,
        bank: &ImageDescriptorBudget,
    ) -> Result<Self, Error> {
        let (count, upper) = entries.size_hint();
        if upper != Some(count) {
            return Err(Error::RetainedOutputLimit);
        }
        let scratch = Layout::array::<RankedRow<'a>>(count)
            .map_err(|_| Error::RetainedOutputLimit)?
            .size();
        let map_owner = owner_bytes::<MaterializationEntries>()?;
        let map = MaterializationEntries::storage_bytes_for_capacity(count)
            .and_then(|bytes| bytes.checked_add(map_owner))
            .ok_or(Error::RetainedOutputLimit)?;
        let mut peak = scratch.checked_add(map).ok_or(Error::RetainedOutputLimit)?;
        for _ in 0..count {
            let entry = entries.next().ok_or(Error::RetainedOutputLimit)?;
            let shared =
                RepositoryMaterializationResultEpoch::shared_projection_row(previous, entry);
            if !shared.is_some_and(|row| row.charged_to(bank)) {
                peak = peak
                    .checked_add(row_bytes(entry)?)
                    .ok_or(Error::RetainedOutputLimit)?;
            }
        }
        if entries.next().is_some() {
            return Err(Error::RetainedOutputLimit);
        }
        Ok(Self {
            count,
            scratch,
            map,
            peak,
        })
    }
}

impl RepositoryMaterializationResultEpoch {
    /// Pay the construction peak before allocating. Each fresh row and the
    /// new map hold their own reservation after temporary sorter storage retires.
    #[doc(hidden)]
    pub fn project_entries_admitted<'a, E>(
        workspace: NormalizedAbsolutePath,
        entries: impl Iterator<Item = &'a RepositoryMaterializationEpochEntry> + Clone,
        previous: Option<&Self>,
        bank: &ImageDescriptorBudget,
        admit: impl FnOnce(usize) -> Result<ImageDescriptorReservation, E>,
    ) -> Result<Result<Self, Error>, E> {
        let previous = previous.filter(|prior| prior.workspace == workspace);
        let quote = match ProjectionStorage::quote(entries.clone(), previous, bank) {
            Ok(quote) => quote,
            Err(error) => return Ok(Err(error)),
        };
        let mut credit = admit(quote.peak)?;
        if !credit.same_budget(bank) || credit.charged_bytes() != quote.peak {
            return Ok(Err(Error::InvalidRetainedOutput));
        }
        Ok(Self::project_with_storage(
            workspace,
            entries,
            previous,
            bank,
            quote,
            &mut credit,
        ))
    }

    fn project_with_storage<'a>(
        workspace: NormalizedAbsolutePath,
        mut entries: impl Iterator<Item = &'a RepositoryMaterializationEpochEntry>,
        previous: Option<&Self>,
        bank: &ImageDescriptorBudget,
        quote: ProjectionStorage,
        credit: &mut ImageDescriptorReservation,
    ) -> Result<Self, Error> {
        let _scratch = split(credit, quote.scratch)?;
        let mut ranked = Vec::<RankedRow<'a>>::new();
        ranked
            .try_reserve_exact(quote.count)
            .map_err(|_| Error::RetainedOutputLimit)?;
        if ranked.capacity() != quote.count {
            return Err(Error::RetainedOutputLimit);
        }
        ranked.extend(entries.by_ref().take(quote.count).enumerate());
        if ranked.len() != quote.count || entries.next().is_some() {
            return Err(Error::RetainedOutputLimit);
        }
        // Preserve stable duplicate/error order with an in-place sort.
        ranked.sort_unstable_by(|(li, left), (ri, right)| {
            left.request
                .id
                .canonical_repo
                .cmp(&right.request.id.canonical_repo)
                .then_with(|| li.cmp(ri))
        });

        let map_credit = split(credit, quote.map)?;
        let mut last: Option<&RepositoryMaterializationEpochEntry> = None;
        let rows = ranked.into_iter().map(|(_, entry)| {
            let shared = Self::shared_projection_row(previous, entry);
            Self::validate_projection_row(&workspace, entry, shared.is_some())?;
            let repo = &entry.request.id.canonical_repo;
            if let Some(prior) = last.filter(|prior| &prior.request.id.canonical_repo == repo) {
                return Err(Self::projection_duplicate(prior, entry));
            }
            last = Some(entry);
            let row = if let Some(row) = shared.filter(|row| row.charged_to(bank)) {
                row.clone()
            } else {
                let row_credit = split(credit, row_bytes(entry)?)?;
                MaterializationOwner::admitted(
                    RepositoryMaterializationEpochEntry {
                        request: entry.request.clone(),
                        result: copy_result(&entry.result)?,
                    },
                    row_credit,
                )
            };
            Ok((Hashed::new(repo.clone()), row))
        });
        let mut backing = quote
            .map
            .checked_sub(owner_bytes::<MaterializationEntries>()?)
            .ok_or(Error::RetainedOutputLimit)?;
        let map = MaterializationEntries::try_from_unique_hashed_fallible_rows(
            quote.count,
            rows,
            |_, bytes| {
                backing = backing.checked_sub(bytes).ok_or(Error::RetainedOutputLimit)?;
                Ok(())
            },
        )
        .map_err(|error| match error {
            BoundedMapError::Operation(error) => error,
            _ => Error::RetainedOutputLimit,
        })?;
        if backing != 0 || credit.charged_bytes() != 0 {
            return Err(Error::RetainedOutputLimit);
        }
        Ok(Self {
            workspace,
            entries: MaterializationOwner::admitted(map, map_credit),
            retained_generated: None,
        })
    }
}
