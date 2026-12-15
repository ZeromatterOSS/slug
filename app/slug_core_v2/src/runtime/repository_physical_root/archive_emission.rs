//! Archive body reuse depends on a credited prior producer and a fresh write
//! on the command's exclusively owned root. Snapshot IO still reads to EOF.

use std::cell::Cell;
use std::mem::size_of;
use std::num::NonZeroUsize;

use compact_str::CompactString;
use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
use slug_bzlmod_v2::GeneratedRepositoryArchiveOutput;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceResult;

use super::*;
use crate::runtime::repository_root_io::RootedFrame;

#[derive(Debug)]
pub(super) struct ArchiveEmissionOrigins {
    members: ArchiveEmissionMembers,
    inputs: Vec<PinnedArchiveInput>,
    _credit: ResourceCredit,
}

#[derive(Debug)]
enum ArchiveEmissionMembers {
    Single { bits: Vec<u64>, len: usize },
    Multiple(Vec<Option<NonZeroUsize>>),
}

impl ArchiveEmissionMembers {
    const WORD_BITS: usize = u64::BITS as usize;

    fn storage_bytes(entries: usize, inputs: usize) -> Option<usize> {
        if inputs == 1 {
            entries.div_ceil(Self::WORD_BITS).checked_mul(size_of::<u64>())
        } else {
            entries.checked_mul(size_of::<Option<NonZeroUsize>>())
        }
    }

    fn new(entries: usize, inputs: usize) -> Option<Self> {
        if inputs == 1 {
            let words = entries.div_ceil(Self::WORD_BITS);
            let mut bits = fixed_vector(words)?;
            bits.resize(words, 0);
            Some(Self::Single { bits, len: entries })
        } else {
            let mut members = fixed_vector(entries)?;
            members.resize(entries, None);
            Some(Self::Multiple(members))
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Single { len, .. } => *len,
            Self::Multiple(members) => members.len(),
        }
    }

    fn get(&self, index: usize) -> Option<NonZeroUsize> {
        match self {
            Self::Single { bits, .. } => {
                let word = bits.get(index / Self::WORD_BITS)?;
                (word & (1 << (index % Self::WORD_BITS)) != 0).then_some(NonZeroUsize::MIN)
            }
            Self::Multiple(members) => members.get(index).copied().flatten(),
        }
    }

    fn insert(&mut self, index: usize, input: NonZeroUsize) {
        match self {
            Self::Single { bits, len } => {
                debug_assert!(index < *len && input == NonZeroUsize::MIN);
                bits[index / Self::WORD_BITS] |= 1 << (index % Self::WORD_BITS);
            }
            Self::Multiple(members) => members[index] = Some(input),
        }
    }
}

#[derive(Debug)]
pub(super) struct PinnedArchiveInput {
    digest: [u8; 32],
    format: GeneratedRepositoryArchiveFormat,
    output: GeneratedRepositoryArchiveOutput,
    strip_prefix: CompactString,
}

impl PinnedArchiveInput {
    pub(super) fn new(
        archive: &GeneratedRepositoryArchiveEffect,
        digest: [u8; 32],
    ) -> Option<Self> {
        if archive.expected_sha256()? != digest {
            return None;
        }
        Some(Self {
            digest,
            format: archive.format(),
            output: archive.output(),
            strip_prefix: CompactString::try_new(archive.strip_prefix()).ok()?,
        })
    }

    pub(super) fn matches(
        &self,
        archive: &GeneratedRepositoryArchiveEffect,
        digest: [u8; 32],
    ) -> bool {
        self.digest == digest
            && self.format == archive.format()
            && self.output == archive.output()
            && self.strip_prefix.as_str() == archive.strip_prefix()
    }
}

fn pinned_archive<'a>(
    operation: &'a RepositoryWorkspaceOperation,
    result: &RepositoryWorkspaceResult,
) -> Option<(&'a GeneratedRepositoryArchiveEffect, [u8; 32])> {
    let RepositoryWorkspaceOperation::Archive(archive) = operation else {
        return None;
    };
    let RepositoryWorkspaceResult::Archive(digest) = result else {
        return None;
    };
    (archive.expected_sha256()? == *digest).then_some((archive, *digest))
}

impl ArchiveEmissionOrigins {
    pub(super) fn is_member(&self, input: NonZeroUsize, index: usize) -> bool {
        self.members.get(index) == Some(input)
    }

    pub(super) fn input(
        &self,
        archive: &GeneratedRepositoryArchiveEffect,
        digest: [u8; 32],
    ) -> Option<NonZeroUsize> {
        NonZeroUsize::new(
            self.inputs
                .iter()
                .position(|input| input.matches(archive, digest))?
                + 1,
        )
    }

    pub(super) fn from_sealed(
        realization: &RepositoryWorkspaceRealization,
        resources: &Arc<RepositoryRootResources>,
    ) -> Option<Self> {
        let state = realization.final_state();
        let entries = state.entries();
        let records = realization.transcript().records();
        let (count, prefix_bytes) =
            records
                .iter()
                .try_fold((0usize, 0usize), |totals, record| {
                    match pinned_archive(record.request().operation(), record.result()) {
                        Some((archive, _)) => Some((
                            totals.0.checked_add(1)?,
                            totals.1.checked_add(archive.strip_prefix().len())?,
                        )),
                        None => Some(totals),
                    }
                })?;
        if count == 0 {
            return None;
        }
        let bytes = ArchiveEmissionMembers::storage_bytes(entries.len(), count)?
            .checked_add(count.checked_mul(size_of::<PinnedArchiveInput>())?)?
            .checked_add(prefix_bytes)?
            .checked_add(size_of::<Self>().max(128))?;
        let credit = resources.reserve_optional(bytes, 0, 0).ok()?;
        let mut members = ArchiveEmissionMembers::new(entries.len(), count)?;
        let mut inputs = fixed_vector(count)?;

        for record in records.iter().rev() {
            let Some((archive, digest)) =
                pinned_archive(record.request().operation(), record.result())
            else {
                continue;
            };
            let before = record.request().predecessor();
            let after = record.next();
            if after.entries().len() <= before.entries().len() {
                continue;
            }
            let mut input = inputs
                .iter()
                .position(|known: &PinnedArchiveInput| known.matches(archive, digest));
            for entry in after.entries() {
                let RepositoryWorkspaceNode::File(body) = entry.node() else {
                    continue;
                };
                if before.entry(entry.path()).is_some() {
                    continue;
                }
                let Some(index) = state.entry_index(entry.path()) else {
                    continue;
                };
                let final_entry = &entries[index];
                if members.get(index).is_some()
                    || final_entry.mode() != entry.mode()
                    || !matches!(final_entry.node(), RepositoryWorkspaceNode::File(final_body) if final_body.ptr_eq(body))
                {
                    continue;
                }
                let input = match input {
                    Some(input) => input,
                    None => {
                        let next = inputs.len();
                        inputs.push(PinnedArchiveInput::new(archive, digest)?);
                        input = Some(next);
                        next
                    }
                };
                members.insert(index, NonZeroUsize::new(input + 1)?);
            }
        }
        (!inputs.is_empty()).then_some(Self {
            members,
            inputs,
            _credit: credit,
        })
    }
}

/// Produced by the scoped rooted writer after the final metadata update.
/// The exact originating allocation lives through use of all recorded frames.
pub(super) struct ArchiveEmissions {
    frames: Vec<Cell<Option<RootedFrame>>>,
    prior: Arc<RepositoryPhysicalRoot>,
    input: NonZeroUsize,
    _credit: ResourceCredit,
}

impl ArchiveEmissions {
    pub(super) fn new(
        prior: &Arc<RepositoryPhysicalRoot>,
        archive: &GeneratedRepositoryArchiveEffect,
        digest: [u8; 32],
    ) -> Option<Self> {
        if archive.expected_sha256()? != digest {
            return None;
        }
        let origins = prior.archive_emission_origins.as_ref()?;
        let input = origins.input(archive, digest)?;
        let count = origins.members.len();
        let bytes = count
            .checked_mul(size_of::<Cell<Option<RootedFrame>>>())?
            .checked_add(64)?;
        let credit = prior.resources.reserve_optional(bytes, 0, 0).ok()?;
        let mut frames = fixed_vector(count)?;
        frames.resize_with(count, Cell::default);
        Some(Self {
            frames,
            prior: prior.clone(),
            input,
            _credit: credit,
        })
    }

    pub(super) fn record(&self, path: &str, file: &File) {
        if let Some(index) = self.prior.state().entry_index(path)
            && self
                .prior
                .archive_emission_origins
                .as_ref()
                .is_some_and(|origins| origins.is_member(self.input, index))
        {
            let written = nix::sys::stat::fstat(file)
                .ok()
                .map(|stat| RootedFrame::from(&stat));
            self.frames[index].set(written);
        }
    }

    /// The index must come from a path lookup on the supplied prior state.
    pub(super) fn covers(
        &self,
        prior: &Arc<RepositoryPhysicalRoot>,
        index: usize,
        framed: &RootedFrame,
    ) -> bool {
        Arc::ptr_eq(prior, &self.prior)
            && self
                .frames
                .get(index)
                .and_then(Cell::get)
                .is_some_and(|written| written == *framed)
    }
}

fn fixed_vector<T>(count: usize) -> Option<Vec<T>> {
    let mut rows = Vec::new();
    rows.try_reserve_exact(count).ok()?;
    (rows.capacity() == count).then_some(rows)
}

#[cfg(test)]
#[path = "archive_emission_tests.rs"]
mod tests;
