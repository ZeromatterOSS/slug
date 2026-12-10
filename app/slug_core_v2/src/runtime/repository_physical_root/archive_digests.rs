//! Optional scalar receipts for exact entries of the committed frozen Archive.

use std::fmt;
use std::mem::size_of;
use std::path::Path;

use slug_workspace_v2::FileContentDigest;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;

use super::*;
use crate::runtime::path_observation::rooted::ArchiveDigestReceipt;
use crate::runtime::repository_root_io::RootedFrame;

// This bounds optional acceleration, not observation admission. Rows beyond
// this limit or unavailable native credit use the ordinary full read.
const MAX_ROWS: usize = 1024;

#[derive(Clone, Copy)]
pub(super) enum ArchiveFileEvidence {
    Sealed(ArchiveFileFrame),
    Observed(ArchiveDigestReceipt),
}

#[derive(Default)]
pub(super) struct ArchiveDigestReceipts {
    rows: Vec<(usize, ArchiveFileEvidence)>,
    // The actual allocation retires before its bank reservation.
    credit: Option<ResourceCredit>,
}

impl fmt::Debug for ArchiveDigestReceipts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArchiveDigestReceipts")
            .field("len", &self.rows.len())
            .finish()
    }
}

impl ArchiveDigestReceipts {
    fn get(&self, entry: usize) -> Option<ArchiveFileEvidence> {
        self.index(entry).ok().map(|index| self.rows[index].1)
    }

    fn index(&self, entry: usize) -> Result<usize, usize> {
        self.rows.binary_search_by_key(&entry, |(index, _)| *index)
    }

    pub(super) fn insert(
        &mut self,
        entry: usize,
        evidence: ArchiveFileEvidence,
        resources: &Arc<RepositoryRootResources>,
    ) {
        let index = match self.index(entry) {
            Ok(index) => {
                if matches!(self.rows[index].1, ArchiveFileEvidence::Sealed(_))
                    && matches!(evidence, ArchiveFileEvidence::Observed(_))
                {
                    self.rows[index].1 = evidence;
                }
                return;
            }
            Err(index) => index,
        };
        if self.rows.len() == self.rows.capacity() && !self.grow(resources) {
            return;
        }
        self.rows.insert(index, (entry, evidence));
    }

    fn grow(&mut self, resources: &Arc<RepositoryRootResources>) -> bool {
        let capacity = (self.rows.capacity() * 2).clamp(8, MAX_ROWS);
        if capacity <= self.rows.capacity() {
            return false;
        }
        // Hold the previous credit while the replacement allocates/moves.
        let bytes = capacity * size_of::<(usize, ArchiveFileEvidence)>() + 64;
        let Ok(credit) = resources.reserve(bytes, 0, 0) else {
            return false;
        };
        // Allocate separately so allocator over-reservation can safely fall
        // back while preserving the already admitted rows and their credit.
        let mut rows = Vec::new();
        if rows.try_reserve_exact(capacity).is_err() || rows.capacity() != capacity {
            return false;
        }
        rows.append(&mut self.rows);
        self.rows = rows;
        self.credit = Some(credit);
        true
    }
}

impl RepositoryPhysicalRoot {
    /// Only an exact regular member of this sealed, read-only backing can
    /// lend the digest from its consuming seal or a later framed observation.
    pub(in crate::runtime) fn archive_image_digest(
        &self,
        relative: &Path,
        current: &libc::stat,
    ) -> Option<FileContentDigest> {
        if self.mode != RepositoryWorkspaceMode::Archive
            || self.frozen_archive_quota.is_none()
            || !self.state.source_bindings().is_empty()
        {
            return None;
        }
        let (entry, body, _) = self.canonical_file(relative.to_str()?)?;
        if body.raw_arc().is_some() {
            return None;
        }
        let evidence = self.archive_digests.lock().ok()?.get(entry)?;
        let digest = match evidence {
            ArchiveFileEvidence::Sealed(frame) if frame.matches(current) => frame.digest(),
            ArchiveFileEvidence::Observed(receipt)
                if receipt.matches_file(receipt.digest(), current) =>
            {
                receipt.digest()
            }
            _ => return None,
        };
        mount_lease::readonly::validate_flags(self.validated_backing_flags().ok()?).ok()?;
        Some(digest)
    }

    /// The complete prior byte comparison also verifies the canonical body.
    pub(super) fn observed_archive_digest(&self, path: &str) -> Option<FileContentDigest> {
        let (entry, _, _) = self.canonical_file(path)?;
        Some(self.archive_digest_receipt(entry)?.digest())
    }

    pub(super) fn archive_digest_receipt(&self, entry: usize) -> Option<ArchiveDigestReceipt> {
        match self.archive_digests.lock().ok()?.get(entry)? {
            ArchiveFileEvidence::Observed(receipt) => Some(receipt),
            ArchiveFileEvidence::Sealed(_) => None,
        }
    }
}

/// This root borrow cannot escape a higher-level observation's ownership. Drop
/// unpublished rows on any failure; the mixed-batch caller decides when to adopt.
pub(in crate::runtime) struct PendingArchiveDigestReceipts<'root> {
    root: &'root RepositoryPhysicalRoot,
    receipts: ArchiveDigestReceipts,
}

impl<'root> PendingArchiveDigestReceipts<'root> {
    pub(super) fn new(root: &'root RepositoryPhysicalRoot) -> Self {
        Self {
            root,
            receipts: ArchiveDigestReceipts::default(),
        }
    }

    pub(super) fn belongs_to(&self, root: &RepositoryPhysicalRoot) -> bool {
        std::ptr::eq(self.root, root)
    }

    pub(in crate::runtime) fn matching(
        &self,
        entry: usize,
        demand: &PathObservationDemand,
        certificate: Option<&PathObservationEpoch>,
    ) -> Option<ArchiveDigestReceipt> {
        let PathObservationResult::FileDigest(PathOperationResult::Present(expected)) =
            certificate?.get(demand)?.as_ref()
        else {
            return None;
        };
        let receipt = self.root.archive_digest_receipt(entry)?;
        (receipt.digest() == *expected).then_some(receipt)
    }

    pub(in crate::runtime) fn record(&mut self, entry: usize, receipt: ArchiveDigestReceipt) {
        self.receipts.insert(
            entry,
            ArchiveFileEvidence::Observed(receipt),
            &self.root.resources,
        );
    }

    pub(in crate::runtime) fn sealed_frame(&self, entry: usize) -> Option<ArchiveFileFrame> {
        match self.root.archive_digests.lock().ok()?.get(entry)? {
            ArchiveFileEvidence::Sealed(frame) => Some(frame),
            ArchiveFileEvidence::Observed(_) => None,
        }
    }

    /// A full observation can replace seal evidence while retaining the exact
    /// owner, member, digest and rooted frame needed for certificate checks.
    pub(in crate::runtime) fn certificate_frame(
        &self,
        entry: usize,
    ) -> Option<(FileContentDigest, RootedFrame)> {
        Some(match self.root.archive_digests.lock().ok()?.get(entry)? {
            ArchiveFileEvidence::Sealed(frame) => (frame.digest(), frame.rooted_frame()),
            ArchiveFileEvidence::Observed(receipt) => (receipt.digest(), receipt.rooted_frame()),
        })
    }

    pub(super) fn publish(self, root: &RepositoryPhysicalRoot) {
        if !self.belongs_to(root) || self.receipts.rows.is_empty() {
            return;
        }
        let Ok(mut committed) = root.archive_digests.lock() else {
            return;
        };
        if committed.rows.is_empty() {
            *committed = self.receipts;
        } else {
            for &(entry, receipt) in &self.receipts.rows {
                committed.insert(entry, receipt, &root.resources);
            }
        }
    }
}
