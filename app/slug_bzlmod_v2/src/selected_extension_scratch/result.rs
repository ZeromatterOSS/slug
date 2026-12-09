use std::mem::size_of;

use allocative::Allocative;
use compact_str::CompactString;
use dupe::Dupe;
use slug_workspace_v2::BudgetedImageBlock;

use super::SelectedScratchBlob;
use super::SelectedScratchError;
use super::SelectedScratchLimit;
use super::SelectedScratchPrefix;
use super::types::check_relative;

pub const REPOSITORY_EXECUTE_STREAM_BYTES: usize = 1 << 20;

pub enum SelectedScratchCapturedBytes {
    Owned(Vec<u8>),
    Sealed(SelectedScratchBlob),
}

pub struct SelectedScratchCapturedEntry {
    pub path: CompactString,
    pub mode: u32,
    pub bytes: Option<SelectedScratchCapturedBytes>,
}

#[derive(Debug, Eq, PartialEq, Allocative)]
pub struct SelectedScratchResultEntry {
    path: CompactString,
    mode: u32,
    blob: Option<SelectedScratchBlob>,
}
impl SelectedScratchResultEntry {
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn mode(&self) -> u32 {
        self.mode
    }
    pub fn blob(&self) -> Option<&SelectedScratchBlob> {
        self.blob.as_ref()
    }
}

#[derive(Debug, Eq, PartialEq, Allocative)]
struct ProcessResult {
    prefix: SelectedScratchPrefix,
    code: u8,
    stdout: SelectedScratchBlob,
    stderr: SelectedScratchBlob,
    entries: Vec<SelectedScratchResultEntry>,
    occurrence_bytes: usize,
    descriptor_bytes: usize,
}

/// Immutable data from a complete tree capture. Native provenance belongs to
/// Core's observation owner and is independent of this value's equality.
#[derive(Clone, Debug, Eq, PartialEq, Allocative, Dupe)]
pub struct SelectedScratchProcessResult(BudgetedImageBlock<ProcessResult>);

impl SelectedScratchProcessResult {
    pub fn capture(
        prefix: SelectedScratchPrefix,
        code: i32,
        stdout: &[u8],
        stderr: &[u8],
        entries: impl ExactSizeIterator<Item = SelectedScratchCapturedEntry>,
    ) -> Result<Self, SelectedScratchError> {
        let code = u8::try_from(code).map_err(|_| SelectedScratchError::InvalidArgument)?;
        let resources = prefix.resources();
        let limits = prefix.policy().limits();
        let count = entries.len();
        if count == 0 {
            return Err(SelectedScratchError::WrongKind);
        }
        if count > limits.max_entries {
            return Err(SelectedScratchError::LimitExceeded(
                SelectedScratchLimit::Entries,
            ));
        }
        let mut occurrence_bytes = prefix.occurrence_bytes();
        for stream in [stdout, stderr] {
            if stream.len() > REPOSITORY_EXECUTE_STREAM_BYTES {
                return Err(SelectedScratchError::LimitExceeded(
                    SelectedScratchLimit::OutputBytes,
                ));
            }
            account(
                &mut occurrence_bytes,
                stream.len(),
                limits.max_occurrence_bytes,
                SelectedScratchLimit::OccurrenceBytes,
            )?;
        }
        let stdout = SelectedScratchBlob::copy(stdout, resources)?;
        let stderr = SelectedScratchBlob::copy(stderr, resources)?;
        let mut descriptor_bytes = prefix.descriptor_bytes();
        let mut reservation = resources
            .descriptor_budget()
            .try_reserve(count * size_of::<SelectedScratchResultEntry>())?;
        let mut tree: Vec<SelectedScratchResultEntry> = Vec::new();
        tree.try_reserve_exact(count)
            .map_err(|_| SelectedScratchError::Allocation)?;
        if tree.capacity() > count {
            return Err(SelectedScratchError::Allocation);
        }
        for SelectedScratchCapturedEntry { path, mode, bytes } in entries {
            check_relative(limits, &path)?;
            if tree.len() == count || mode & !0o7777 != 0 {
                return Err(SelectedScratchError::InvalidArgument);
            }
            if tree.is_empty() {
                if !path.is_empty() || bytes.is_some() {
                    return Err(SelectedScratchError::WrongKind);
                }
            } else {
                if tree.last().is_some_and(|last| last.path >= path) {
                    return Err(SelectedScratchError::InvalidPath);
                }
                let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
                if lookup(&tree, parent).is_none_or(|entry| entry.blob.is_some()) {
                    return Err(SelectedScratchError::WrongKind);
                }
            }
            account(
                &mut descriptor_bytes,
                path.len(),
                limits.max_descriptor_bytes,
                SelectedScratchLimit::DescriptorBytes,
            )?;
            if path.is_heap_allocated() {
                reservation.try_grow(path.capacity())?;
            }
            let blob = if let Some(bytes) = bytes {
                let len = match &bytes {
                    SelectedScratchCapturedBytes::Owned(bytes) => bytes.len(),
                    SelectedScratchCapturedBytes::Sealed(blob) => blob.bytes().len(),
                };
                if len > limits.max_file_bytes {
                    return Err(SelectedScratchError::LimitExceeded(
                        SelectedScratchLimit::FileBytes,
                    ));
                }
                account(
                    &mut occurrence_bytes,
                    len,
                    limits.max_occurrence_bytes,
                    SelectedScratchLimit::OccurrenceBytes,
                )?;
                Some(match bytes {
                    SelectedScratchCapturedBytes::Owned(bytes) => {
                        SelectedScratchBlob::retain(bytes, resources)?
                    }
                    SelectedScratchCapturedBytes::Sealed(blob)
                        if blob.same_resources(resources) =>
                    {
                        blob
                    }
                    SelectedScratchCapturedBytes::Sealed(_) => {
                        return Err(SelectedScratchError::ForeignResources);
                    }
                })
            } else {
                None
            };
            tree.push(SelectedScratchResultEntry { path, mode, blob });
        }
        if tree.len() != count {
            return Err(SelectedScratchError::InvalidArgument);
        }
        Ok(Self(reservation.freeze(ProcessResult {
            prefix,
            code,
            stdout,
            stderr,
            entries: tree,
            occurrence_bytes,
            descriptor_bytes,
        })?))
    }

    pub fn prefix(&self) -> &SelectedScratchPrefix {
        &self.0.get().prefix
    }

    #[doc(hidden)]
    pub fn same_instance(&self, other: &Self) -> bool {
        std::ptr::eq(self.0.get(), other.0.get())
    }

    pub fn return_code(&self) -> i32 {
        self.0.get().code.into()
    }
    pub fn stdout(&self) -> &[u8] {
        self.0.get().stdout.bytes()
    }
    pub fn stderr(&self) -> &[u8] {
        self.0.get().stderr.bytes()
    }
    pub fn entries(&self) -> &[SelectedScratchResultEntry] {
        &self.0.get().entries
    }
    pub fn entry(&self, path: &str) -> Option<&SelectedScratchResultEntry> {
        lookup(self.entries(), path)
    }
    pub fn occurrence_bytes(&self) -> usize {
        self.0.get().occurrence_bytes
    }
    pub fn descriptor_bytes(&self) -> usize {
        self.0.get().descriptor_bytes
    }
}

fn lookup<'a>(
    entries: &'a [SelectedScratchResultEntry],
    path: &str,
) -> Option<&'a SelectedScratchResultEntry> {
    let index = entries
        .binary_search_by(|entry| entry.path().cmp(path))
        .ok()?;
    entries.get(index)
}

fn account(
    bytes: &mut usize,
    additional: usize,
    limit: usize,
    kind: SelectedScratchLimit,
) -> Result<(), SelectedScratchError> {
    *bytes = bytes
        .checked_add(additional)
        .filter(|total| *total <= limit)
        .ok_or(SelectedScratchError::LimitExceeded(kind))?;
    Ok(())
}
