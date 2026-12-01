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

#[derive(Debug)]
pub(super) struct ArchiveEmissionOrigins {
    members: Vec<Option<NonZeroUsize>>,
    inputs: Vec<PinnedArchiveInput>,
    _credit: ResourceCredit,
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
    pub(super) fn member(
        &self,
        state: &RepositoryWorkspaceState,
        input: NonZeroUsize,
        path: &str,
    ) -> Option<usize> {
        let index = state
            .entries()
            .binary_search_by(|entry| entry.path().cmp(path))
            .ok()?;
        (self.members.get(index) == Some(&Some(input))).then_some(index)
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
        let entries = realization.final_state().entries();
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
        let bytes = entries
            .len()
            .checked_mul(size_of::<Option<NonZeroUsize>>())?
            .checked_add(count.checked_mul(size_of::<PinnedArchiveInput>())?)?
            .checked_add(prefix_bytes)?
            .checked_add(128)?;
        let credit = resources.reserve_optional(bytes, 0, 0).ok()?;
        let mut members = fixed_vector(entries.len())?;
        members.resize(entries.len(), None);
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
                let Ok(index) =
                    entries.binary_search_by(|final_entry| final_entry.path().cmp(entry.path()))
                else {
                    continue;
                };
                let final_entry = &entries[index];
                if members[index].is_some()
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
                members[index] = NonZeroUsize::new(input + 1);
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
    frames: Vec<Cell<Option<libc::stat>>>,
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
            .checked_mul(size_of::<Cell<Option<libc::stat>>>())?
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
        if let Some(index) = self.member(path) {
            self.frames[index].set(nix::sys::stat::fstat(file).ok());
        }
    }

    pub(super) fn covers(
        &self,
        prior: &Arc<RepositoryPhysicalRoot>,
        path: &str,
        framed: &libc::stat,
    ) -> bool {
        Arc::ptr_eq(prior, &self.prior)
            && self.member(path).is_some_and(|index| {
                self.frames[index]
                    .get()
                    .is_some_and(|written| seal::unchanged(&written, framed))
            })
    }

    fn member(&self, path: &str) -> Option<usize> {
        self.prior
            .archive_emission_origins
            .as_ref()?
            .member(self.prior.state(), self.input, path)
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
