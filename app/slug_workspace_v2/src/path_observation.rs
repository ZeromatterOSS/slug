/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License found in the LICENSE-APACHE file in the root directory of this
 * source tree. You may select the license that applies to you.
 */

use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use allocative::Allocative;
use allocative::Key as AllocativeKey;
use allocative::Visitor;
use async_trait::async_trait;
use dice::Demand;
use dice::DiceComputations;
use dice::InjectedKey;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;
use starlark_map::StarlarkHasher;
use starlark_map::sorted_map::SortedMap;

use crate::AnchoredResolvedPathKey;
use crate::BudgetedImageBlock;
use crate::ImageDescriptorBudget;
use crate::ImageDescriptorBudgetError;
use crate::ImageDescriptorReservation;
use crate::MaterializationPathAnchor;

mod union;
pub use union::PathObservationAccumulator;

#[cfg(test)]
mod demand_hash_tests;

#[cfg(test)]
mod shared_path_order_tests;

#[cfg(test)]
mod retention_tests;

/// A structural path computation result.
///
/// `Need` is transient scheduling state. It deliberately has no Rust equality:
/// callers must use [`PathOutcome::complete_eq`] at DICE equality boundaries.
#[derive(Debug, Clone, Allocative, Dupe)]
pub enum PathOutcome<T> {
    Complete(T),
    Need(NeedPathObservations),
}

pub type PathResult<T, E> = PathOutcome<Result<T, E>>;

impl<T> PathOutcome<T> {
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> PathOutcome<U> {
        match self {
            Self::Complete(value) => PathOutcome::Complete(f(value)),
            Self::Need(need) => PathOutcome::Need(need),
        }
    }

    pub fn and_then<U>(self, f: impl FnOnce(T) -> PathOutcome<U>) -> PathOutcome<U> {
        match self {
            Self::Complete(value) => f(value),
            Self::Need(need) => PathOutcome::Need(need),
        }
    }

    pub fn is_complete(&self) -> bool {
        matches!(self, Self::Complete(_))
    }

    pub fn complete_eq(&self, other: &Self) -> bool
    where
        T: PartialEq,
    {
        match (self, other) {
            (Self::Complete(left), Self::Complete(right)) => left == right,
            (Self::Complete(_), Self::Need(_))
            | (Self::Need(_), Self::Complete(_))
            | (Self::Need(_), Self::Need(_)) => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmptyPathObservationNeed;

impl fmt::Display for EmptyPathObservationNeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("path observation demand set must not be empty")
    }
}

impl std::error::Error for EmptyPathObservationNeed {}

/// A nonempty, sorted, duplicate-free set of missing observations.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct NeedPathObservations {
    demands: Arc<[PathObservationDemand]>,
    file_read: Option<Arc<FileReadProgress>>,
}

/// One path reader's pending route. This schedules work against
/// the existing path input cells and carries no filesystem authority.
#[doc(hidden)]
#[derive(Debug, PartialEq, Eq, Allocative)]
pub struct FileReadProgress {
    route: FileReadRoute,
    terminal: PathContinuationRead,
    first_missing: PathObservationDemand,
    storage_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative)]
pub(crate) enum PathContinuationRead {
    Metadata,
    FileBytes,
    DirectoryEntries,
}

#[derive(Debug, PartialEq, Eq, Allocative)]
enum FileReadRoute {
    Anchored {
        route: AnchoredResolvedPathKey,
        requires_general_workspace: bool,
    },
    CheckoutFile(NormalizedAbsolutePath),
    Materialized {
        namespace: PathObservationNamespace,
        path: NormalizedAbsolutePath,
    },
}

impl FileReadProgress {
    pub fn namespace(&self) -> PathObservationNamespace {
        match &self.route {
            FileReadRoute::Anchored { route, .. } => route.anchor().namespace(),
            FileReadRoute::CheckoutFile(_) => PathObservationNamespace::Host,
            FileReadRoute::Materialized { namespace, .. } => *namespace,
        }
    }

    pub fn logical_path(&self) -> &NormalizedAbsolutePath {
        match &self.route {
            FileReadRoute::Anchored { route, .. } => route.logical_path(),
            FileReadRoute::CheckoutFile(_) => self.first_missing.path(),
            FileReadRoute::Materialized { path, .. } => path,
        }
    }

    pub fn anchor(&self) -> Option<&MaterializationPathAnchor> {
        match &self.route {
            FileReadRoute::Anchored { route, .. } => Some(route.anchor()),
            FileReadRoute::CheckoutFile(_) | FileReadRoute::Materialized { .. } => None,
        }
    }

    #[doc(hidden)]
    pub fn checkout_file_root(&self) -> Option<&NormalizedAbsolutePath> {
        match &self.route {
            FileReadRoute::CheckoutFile(workspace) => Some(workspace),
            _ => None,
        }
    }

    #[doc(hidden)]
    pub fn requires_general_workspace(&self) -> bool {
        matches!(
            &self.route,
            FileReadRoute::Anchored {
                requires_general_workspace: true,
                ..
            }
        )
    }

    pub fn terminal_operation(&self) -> Option<PathObservationOperation> {
        match self.terminal {
            PathContinuationRead::Metadata => None,
            PathContinuationRead::FileBytes => Some(PathObservationOperation::FileBytes),
            PathContinuationRead::DirectoryEntries => {
                Some(PathObservationOperation::DirectoryEntries)
            }
        }
    }

    pub fn first_missing(&self) -> &PathObservationDemand {
        &self.first_missing
    }
}

impl NeedPathObservations {
    pub fn singleton(demand: PathObservationDemand) -> Self {
        Self {
            demands: Arc::from([demand]),
            file_read: None,
        }
    }

    pub fn try_from_iter(
        demands: impl IntoIterator<Item = PathObservationDemand>,
    ) -> Result<Self, EmptyPathObservationNeed> {
        let mut demands = demands.into_iter().collect::<Vec<_>>();
        demands.sort_unstable();
        demands.dedup();
        if demands.is_empty() {
            return Err(EmptyPathObservationNeed);
        }
        Ok(Self {
            demands: demands.into(),
            file_read: None,
        })
    }

    pub fn demands(&self) -> &[PathObservationDemand] {
        &self.demands
    }

    pub(crate) fn with_anchored_read(
        self,
        route: &AnchoredResolvedPathKey,
        terminal: PathContinuationRead,
    ) -> Self {
        let anchor = route.anchor();
        let [demand] = self.demands() else {
            return self;
        };
        if !demand.path().as_path().starts_with(anchor.root().as_path())
            || (terminal == PathContinuationRead::Metadata && route.logical_path() == anchor.root())
        {
            return self;
        }
        let requires_general_workspace = !anchor.source_anchors().is_empty();
        let route = if requires_general_workspace {
            if terminal != PathContinuationRead::FileBytes {
                return self;
            }
            route.own_root_read_prefix()
        } else {
            route.dupe()
        };
        self.with_read(
            FileReadRoute::Anchored {
                route,
                requires_general_workspace,
            },
            terminal,
        )
    }

    pub(crate) fn with_materialized_file_read(
        self,
        namespace: PathObservationNamespace,
        path: &NormalizedAbsolutePath,
    ) -> Self {
        if !matches!(namespace, PathObservationNamespace::Materialization(_)) {
            return self;
        }
        self.with_read(
            FileReadRoute::Materialized {
                namespace,
                path: path.dupe(),
            },
            PathContinuationRead::FileBytes,
        )
    }

    /// Preserve an already selected checkout source reader's exact pending
    /// leaf. The intent alone grants no permission to open a Host path.
    #[doc(hidden)]
    pub fn with_checkout_file_read(
        self,
        workspace: &NormalizedAbsolutePath,
        path: &NormalizedAbsolutePath,
    ) -> Self {
        let [demand] = self.demands() else {
            return self;
        };
        if demand.operation() != PathObservationOperation::Lstat
            || demand.path() != path
            || workspace == path
            || !path.as_path().starts_with(workspace.as_path())
        {
            return self;
        }
        self.with_read(
            FileReadRoute::CheckoutFile(workspace.dupe()),
            PathContinuationRead::FileBytes,
        )
    }

    fn with_read(mut self, route: FileReadRoute, terminal: PathContinuationRead) -> Self {
        // The immediate resolver frontier has one exact missing leaf or parent
        // operation. An anchored continuation never retains a Source table.
        let [demand] = self.demands() else {
            return self;
        };
        if !matches!(
            demand.operation(),
            PathObservationOperation::Lstat | PathObservationOperation::ReadLink
        ) {
            return self;
        }
        let mut read = FileReadProgress {
            route,
            terminal,
            first_missing: demand.dupe(),
            storage_bytes: 0,
        };
        if read.namespace() != demand.namespace() {
            return self;
        }
        let storage_bytes = || {
            let root_bytes = match &read.route {
                FileReadRoute::Anchored { route, .. } => {
                    route.anchor().root().retained_storage_bytes()?
                }
                FileReadRoute::CheckoutFile(workspace) => workspace.retained_storage_bytes()?,
                FileReadRoute::Materialized { .. } => 0,
            };
            (std::mem::size_of::<FileReadProgress>() + 2 * std::mem::size_of::<usize>())
                .checked_add(root_bytes)?
                .checked_add(read.logical_path().retained_storage_bytes()?)?
                .checked_add(demand.path().retained_storage_bytes()?)
        };
        if let Some(storage_bytes) = storage_bytes().filter(|size| *size <= 16 * 1024) {
            read.storage_bytes = storage_bytes;
            self.file_read = Some(Arc::new(read));
        }
        self
    }

    #[doc(hidden)]
    pub fn file_read(&self) -> Option<&FileReadProgress> {
        self.file_read.as_deref()
    }

    #[doc(hidden)]
    pub fn file_read_storage_bytes(&self) -> usize {
        self.file_read().map_or(0, |read| read.storage_bytes)
    }

    pub fn union(&self, other: &Self) -> Self {
        if Arc::ptr_eq(&self.demands, &other.demands) {
            return self.dupe();
        }

        // Consume the covered prefix. A fully covered frontier needs no new slice.
        let mut left = self.demands.as_ref();
        let mut right = other.demands.as_ref();
        while let (Some((current, remaining)), Some(incoming)) = (left.split_first(), right.first())
        {
            match current.cmp(incoming) {
                Ordering::Less => left = remaining,
                Ordering::Equal => {
                    left = remaining;
                    right = &right[1..];
                }
                Ordering::Greater => break,
            }
        }
        let Some((first_new, remaining_right)) = right.split_first() else {
            return self.dupe();
        };
        let prefix_len = self.demands.len() - left.len();
        let mut merged = Vec::with_capacity(self.demands.len() + right.len());
        merged.extend(self.demands[..prefix_len].iter().map(Dupe::dupe));
        merged.push(first_new.dupe());

        let mut left = left.iter();
        let mut right = remaining_right.iter();
        let mut left_value = left.next();
        let mut right_value = right.next();
        while let (Some(left_demand), Some(right_demand)) = (left_value, right_value) {
            match left_demand.cmp(right_demand) {
                Ordering::Less => {
                    merged.push(left_demand.dupe());
                    left_value = left.next();
                }
                Ordering::Equal => {
                    merged.push(left_demand.dupe());
                    left_value = left.next();
                    right_value = right.next();
                }
                Ordering::Greater => {
                    merged.push(right_demand.dupe());
                    right_value = right.next();
                }
            }
        }
        merged.extend(left_value.into_iter().chain(left).map(Dupe::dupe));
        merged.extend(right_value.into_iter().chain(right).map(Dupe::dupe));
        Self {
            demands: merged.into(),
            // Later lookahead may discover independent metadata, but only
            // the leading frontier grants permission to continue to content.
            file_read: self.file_read.dupe(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathNormalizationError {
    path: PathBuf,
}

impl PathNormalizationError {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl fmt::Display for PathNormalizationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "path observation identity must be absolute: {:?}",
            self.path
        )
    }
}

impl std::error::Error for PathNormalizationError {}

/// A lexically normalized absolute OS-native path.
///
/// Construction performs no filesystem IO. Parent traversal clamps at the
/// filesystem root, not at a workspace or repository boundary.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct NormalizedAbsolutePath {
    path: Arc<PathBuf>,
}

impl Ord for NormalizedAbsolutePath {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        let Self { path } = self;
        let Self { path: other_path } = other;
        if Arc::ptr_eq(path, other_path) {
            return Ordering::Equal;
        }
        #[cfg(test)]
        record_path_order_fallback_for_test();
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;

            compare_unix_path_bytes(
                path.as_os_str().as_bytes(),
                other_path.as_os_str().as_bytes(),
            )
        }
        #[cfg(not(unix))]
        path.as_ref().cmp(other_path.as_ref())
    }
}

#[cfg(unix)]
#[inline]
fn compare_unix_path_bytes(left: &[u8], right: &[u8]) -> Ordering {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    const WORD_BYTES: usize = std::mem::size_of::<u64>();
    let shared_len = left.len().min(right.len());
    let (left_words, left_tail) = left[..shared_len].as_chunks::<WORD_BYTES>();
    let (right_words, right_tail) = right[..shared_len].as_chunks::<WORD_BYTES>();
    let different_word = left_words.iter().zip(right_words).position(|(a, b)| a != b);
    let matched = if let Some(index) = different_word {
        let differing_bits =
            u64::from_le_bytes(left_words[index]) ^ u64::from_le_bytes(right_words[index]);
        index * WORD_BYTES + (differing_bits.trailing_zeros() / u8::BITS) as usize
    } else {
        let matched_tail = left_tail
            .iter()
            .zip(right_tail)
            .position(|(a, b)| a != b)
            .unwrap_or(left_tail.len());
        shared_len - left_tail.len() + matched_tail
    };

    match (left.get(matched), right.get(matched)) {
        (None, None) => Ordering::Equal,
        (Some(&a), Some(&b)) if !matches!(a, b'/' | b'.') && !matches!(b, b'/' | b'.') => a.cmp(&b),
        _ => {
            // Discard only shared, complete components. Keep the separator
            // so a dot in either suffix has interior absolute-path semantics.
            let boundary = left[..matched]
                .iter()
                .rposition(|&byte| byte == b'/')
                .unwrap_or(0);
            Path::new(OsStr::from_bytes(&left[boundary..]))
                .cmp(Path::new(OsStr::from_bytes(&right[boundary..])))
        }
    }
}

impl PartialOrd for NormalizedAbsolutePath {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// Test-local work evidence only. Sample synchronously on one thread, outside
// DICE awaits; this is neither a process-wide probe nor retained path state.
#[cfg(test)]
std::thread_local! {
    static PATH_ORDER_FALLBACKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn record_path_order_fallback_for_test() {
    PATH_ORDER_FALLBACKS.with(|count| count.set(count.get().saturating_add(1)));
}

#[cfg(test)]
fn reset_path_order_fallbacks_for_test() {
    PATH_ORDER_FALLBACKS.with(|count| count.set(0));
}

#[cfg(test)]
fn path_order_fallbacks_for_test() -> usize {
    PATH_ORDER_FALLBACKS.with(std::cell::Cell::get)
}

impl NormalizedAbsolutePath {
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, PathNormalizationError> {
        let path = path.into();
        if !path.is_absolute() {
            return Err(PathNormalizationError { path });
        }

        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;

            let bytes = path.as_os_str().as_bytes();
            // Components skips redundant separators and dots. Check the raw
            // spelling before retaining the caller's buffer as canonical.
            if bytes == b"/"
                || bytes[1..]
                    .split(|&byte| byte == b'/')
                    .all(|part| !matches!(part, b"" | b"." | b".."))
            {
                // A boxed path discards any spare capacity from the caller.
                let path = path.into_boxed_path().into_path_buf();
                return Ok(Self {
                    path: Arc::new(path),
                });
            }
        }

        let mut normalized = PathBuf::new();
        let mut normal_component_count = 0usize;
        for component in path.components() {
            match component {
                Component::Prefix(_) | Component::RootDir => {
                    normalized.push(component.as_os_str());
                }
                Component::CurDir => {}
                Component::ParentDir => {
                    if normal_component_count != 0 {
                        let popped = normalized.pop();
                        debug_assert!(popped);
                        normal_component_count -= 1;
                    }
                }
                Component::Normal(component) => {
                    normalized.push(component);
                    normal_component_count += 1;
                }
            }
        }
        debug_assert!(normalized.is_absolute());
        Ok(Self {
            path: Arc::new(normalized),
        })
    }

    // Image joins already own a validated normalized parent and one valid
    // directory component. Move that credited buffer without normalizing into
    // an additional, uncharged allocation.
    pub(crate) fn from_normalized_owned(path: PathBuf) -> Self {
        assert!(path.is_absolute());
        assert!(path.components().all(|part| matches!(
            part,
            Component::Prefix(_) | Component::RootDir | Component::Normal(_)
        )));
        Self {
            path: Arc::new(path),
        }
    }

    pub(crate) fn retained_capacity_bytes(&self) -> usize {
        self.path.capacity()
    }

    /// Borrowed complete backing bound for retaining this shared path owner.
    /// Includes Arc counters, PathBuf and spare OS-string capacity; no allocation.
    #[doc(hidden)]
    pub fn retained_storage_bytes(&self) -> Option<usize> {
        (2 * std::mem::size_of::<usize>())
            .checked_add(std::mem::size_of::<PathBuf>())?
            .checked_add(self.retained_capacity_bytes())
    }

    pub fn as_path(&self) -> &Path {
        self.path.as_path()
    }
}

#[cfg(test)]
mod repository_workspace_storage_tests {
    use super::*;

    #[test]
    fn normalized_path_storage_counts_owner_and_actual_spare_capacity() {
        let mut owned = PathBuf::with_capacity(64);
        owned.push(if cfg!(windows) { r"C:\a\b\c" } else { "/a/b/c" });
        let path = NormalizedAbsolutePath::from_normalized_owned(owned);
        assert_eq!(
            path.retained_storage_bytes(),
            Some(
                2 * std::mem::size_of::<usize>()
                    + std::mem::size_of::<PathBuf>()
                    + path.path.capacity()
            )
        );
        assert!(path.path.capacity() > path.as_path().as_os_str().len());
    }

    #[cfg(unix)]
    #[test]
    fn canonical_unix_paths_keep_their_compact_input_buffers() {
        use std::os::unix::ffi::OsStringExt;

        for spelling in [b"/".as_slice(), b"/repo/.git/..leaf", b"/repo/\xff\\file"] {
            let input = PathBuf::from(OsString::from_vec(spelling.to_vec()));
            let buffer = input.as_os_str().as_encoded_bytes().as_ptr();
            let path = NormalizedAbsolutePath::new(input).unwrap();
            let retained = path.as_path().as_os_str().as_encoded_bytes();
            assert_eq!(retained, spelling);
            assert_eq!(retained.as_ptr(), buffer);
            assert_eq!(path.retained_capacity_bytes(), spelling.len());
        }

        let mut oversized = PathBuf::with_capacity(4096);
        oversized.push("/repo/file");
        let path = NormalizedAbsolutePath::new(oversized).unwrap();
        assert_eq!(path.as_path().as_os_str(), "/repo/file");
        assert_eq!(path.retained_capacity_bytes(), "/repo/file".len());
    }

    #[cfg(unix)]
    #[test]
    fn unix_path_aliases_still_publish_canonical_bytes() {
        for (input, expected) in [
            ("///", "/"),
            ("//repo///file/", "/repo/file"),
            ("/repo/./work/../file", "/repo/file"),
            ("/../../repo/file", "/repo/file"),
        ] {
            let path = NormalizedAbsolutePath::new(input).unwrap();
            assert_eq!(
                path.as_path().as_os_str().as_encoded_bytes(),
                expected.as_bytes()
            );
        }
    }
}

impl fmt::Display for NormalizedAbsolutePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.as_path())
    }
}

/// An operational materialization incarnation. The allocating runtime owns its
/// lifetime and uniqueness; this type has no process-global allocator.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative, Dupe
)]
pub struct PathObservationInstanceId {
    value: u64,
}

impl PathObservationInstanceId {
    pub const fn new(value: u64) -> Self {
        Self { value }
    }

    pub const fn value(self) -> u64 {
        self.value
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative, Dupe
)]
pub enum PathObservationNamespace {
    Host,
    Materialization(PathObservationInstanceId),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative, Dupe)]
pub enum PathObservationOperation {
    InputImage(crate::ImageObservationRequest),
    Lstat,
    ReadLink,
    FileBytes,
    FileDigest,
    DirectoryEntries,
    WindowsLongPath,
    WindowsOptionPathLongName,
    DirectoryTraversal,
}

// Keep the public operation order. Variant payloads compare in the same order
// as the original operation and its separate Windows and image fields.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Allocative, Dupe)]
enum PathObservationKind {
    InputImage(ChargedImagePathObservation),
    Lstat,
    ReadLink,
    FileBytes,
    FileDigest,
    DirectoryEntries,
    WindowsLongPath(Arc<[u16]>),
    WindowsOptionPathLongName(Arc<[u16]>),
    DirectoryTraversal,
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Allocative)]
struct ImagePathObservation {
    request: crate::ImageObservationRequest,
    path: crate::ImageChargedPath,
}

#[derive(Clone, PartialEq, Eq, Allocative, Dupe)]
struct ChargedImagePathObservation(BudgetedImageBlock<ImagePathObservation>);

impl Ord for ChargedImagePathObservation {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.get().cmp(other.0.get())
    }
}

impl PartialOrd for ChargedImagePathObservation {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// One exact operation requested from the outside-DICE observer.
#[derive(Clone, Allocative, Dupe)]
pub struct PathObservationDemand {
    namespace: PathObservationNamespace,
    path: NormalizedAbsolutePath,
    kind: PathObservationKind,
    cached_hash: u64,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<PathObservationDemand>() <= 56);

impl PartialEq for PathObservationDemand {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.structural_fields() == other.structural_fields()
    }
}

impl Eq for PathObservationDemand {}

impl Ord for PathObservationDemand {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.structural_fields().cmp(&other.structural_fields())
    }
}

impl PartialOrd for PathObservationDemand {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Debug for PathObservationDemand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PathObservationDemand")
            .field("namespace", &self.namespace)
            .field("path", &self.path)
            .field("operation", &self.operation())
            .field("windows_long_path_input", &self.windows_long_path_input())
            .field("image_path", &self.image_path())
            .finish()
    }
}

impl Hash for PathObservationDemand {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.cached_hash.hash(state);
    }
}

impl PathObservationDemand {
    fn structural_fields(
        &self,
    ) -> (
        PathObservationNamespace,
        &NormalizedAbsolutePath,
        &PathObservationKind,
    ) {
        let Self {
            namespace,
            path,
            kind,
            cached_hash: _,
        } = self;
        (*namespace, path, kind)
    }

    /// Physical custody only, after the caller validates semantic agreement.
    /// Equal paths or image budgets can still own independent reservations.
    fn same_retention_owners(&self, other: &Self) -> bool {
        self.namespace == other.namespace
            && Arc::ptr_eq(&self.path.path, &other.path.path)
            && match (&self.kind, &other.kind) {
                (PathObservationKind::InputImage(left), PathObservationKind::InputImage(right)) => {
                    let left = left.0.get();
                    let right = right.0.get();
                    std::ptr::eq(left, right)
                        && left.request.same_retention_owners(&right.request)
                        && left.path.same_retention_owner(&right.path)
                }
                (
                    PathObservationKind::WindowsLongPath(left),
                    PathObservationKind::WindowsLongPath(right),
                )
                | (
                    PathObservationKind::WindowsOptionPathLongName(left),
                    PathObservationKind::WindowsOptionPathLongName(right),
                ) => Arc::ptr_eq(left, right),
                (left, right) => left == right,
            }
    }

    fn from_kind(
        namespace: PathObservationNamespace,
        path: NormalizedAbsolutePath,
        kind: PathObservationKind,
    ) -> Self {
        let mut demand = Self {
            namespace,
            path,
            kind,
            cached_hash: 0,
        };
        // Keep the established routing hash stream as storage changes.
        let mut hasher = StarlarkHasher::new();
        demand.namespace.hash(&mut hasher);
        demand.path.hash(&mut hasher);
        demand.operation().hash(&mut hasher);
        demand.windows_long_path_input().hash(&mut hasher);
        demand.image_path().hash(&mut hasher);
        demand.cached_hash = hasher.finish();
        demand
    }

    pub fn new(
        namespace: PathObservationNamespace,
        path: NormalizedAbsolutePath,
        operation: PathObservationOperation,
    ) -> Self {
        let kind = match operation {
            PathObservationOperation::Lstat => PathObservationKind::Lstat,
            PathObservationOperation::ReadLink => PathObservationKind::ReadLink,
            PathObservationOperation::FileBytes => PathObservationKind::FileBytes,
            PathObservationOperation::FileDigest => PathObservationKind::FileDigest,
            PathObservationOperation::DirectoryEntries => PathObservationKind::DirectoryEntries,
            PathObservationOperation::DirectoryTraversal => {
                assert!(
                    namespace == PathObservationNamespace::Host,
                    "directory traversal observations require the Host namespace"
                );
                PathObservationKind::DirectoryTraversal
            }
            PathObservationOperation::InputImage(_)
            | PathObservationOperation::WindowsLongPath
            | PathObservationOperation::WindowsOptionPathLongName => {
                panic!(
                    "Windows UTF-16 operations require their dedicated Host demand constructors"
                );
            }
        };
        Self::from_kind(namespace, path, kind)
    }

    /// Requests Windows short-name expansion while retaining the exact raw
    /// UTF-16 spelling independently from the normalized observation identity.
    pub fn windows_long_path(
        path: NormalizedAbsolutePath,
        windows_long_path_input: Arc<[u16]>,
    ) -> Self {
        Self::from_kind(
            PathObservationNamespace::Host,
            path,
            PathObservationKind::WindowsLongPath(windows_long_path_input),
        )
    }

    /// Requests the pre-lexical long-name branch used by Windows option-path
    /// conversion. The result distinguishes native resolution from Bazel's
    /// caught-`IOException` fallback.
    pub fn windows_option_path_long_name(
        path: NormalizedAbsolutePath,
        windows_long_path_input: Arc<[u16]>,
    ) -> Self {
        Self::from_kind(
            PathObservationNamespace::Host,
            path,
            PathObservationKind::WindowsOptionPathLongName(windows_long_path_input),
        )
    }

    pub fn input_image(
        namespace: PathObservationNamespace,
        path: crate::ImageChargedPath,
        request: crate::ImageObservationRequest,
    ) -> Result<Self, crate::ImageDescriptorBudgetError> {
        let budget = path.budget();
        if !request.same_budget(budget)
            || !path
                .as_path()
                .starts_with(request.scope_anchor_root().as_path())
        {
            return Err(crate::ImageDescriptorBudgetError::ForeignBudget);
        }
        let image = budget
            .try_reserve(0)?
            .freeze(ImagePathObservation { request, path })?;
        Ok(Self::from_kind(
            namespace,
            image.get().path.normalized(),
            PathObservationKind::InputImage(ChargedImagePathObservation(image)),
        ))
    }

    pub fn image_path(&self) -> Option<&crate::ImageChargedPath> {
        match &self.kind {
            PathObservationKind::InputImage(image) => Some(&image.0.get().path),
            _ => None,
        }
    }

    pub const fn namespace(&self) -> PathObservationNamespace {
        self.namespace
    }

    pub fn path(&self) -> &NormalizedAbsolutePath {
        &self.path
    }

    pub fn operation(&self) -> PathObservationOperation {
        match &self.kind {
            PathObservationKind::InputImage(image) => {
                PathObservationOperation::InputImage(image.0.get().request.dupe())
            }
            PathObservationKind::Lstat => PathObservationOperation::Lstat,
            PathObservationKind::ReadLink => PathObservationOperation::ReadLink,
            PathObservationKind::FileBytes => PathObservationOperation::FileBytes,
            PathObservationKind::FileDigest => PathObservationOperation::FileDigest,
            PathObservationKind::DirectoryEntries => PathObservationOperation::DirectoryEntries,
            PathObservationKind::WindowsLongPath(_) => PathObservationOperation::WindowsLongPath,
            PathObservationKind::WindowsOptionPathLongName(_) => {
                PathObservationOperation::WindowsOptionPathLongName
            }
            PathObservationKind::DirectoryTraversal => PathObservationOperation::DirectoryTraversal,
        }
    }

    pub fn windows_long_path_input(&self) -> Option<&[u16]> {
        match &self.kind {
            PathObservationKind::WindowsLongPath(input)
            | PathObservationKind::WindowsOptionPathLongName(input) => Some(input),
            _ => None,
        }
    }
}

/// Stable owned classification of an OS I/O error. `raw_os_error` on
/// [`PathObservationError::Io`] retains platform detail for `Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
pub enum PathIoErrorKind {
    NotFound,
    PermissionDenied,
    ConnectionRefused,
    ConnectionReset,
    HostUnreachable,
    NetworkUnreachable,
    ConnectionAborted,
    NotConnected,
    AddrInUse,
    AddrNotAvailable,
    NetworkDown,
    BrokenPipe,
    AlreadyExists,
    WouldBlock,
    NotADirectory,
    IsADirectory,
    DirectoryNotEmpty,
    ReadOnlyFilesystem,
    StaleNetworkFileHandle,
    InvalidInput,
    InvalidData,
    TimedOut,
    WriteZero,
    StorageFull,
    NotSeekable,
    QuotaExceeded,
    FileTooLarge,
    ResourceBusy,
    ExecutableFileBusy,
    Deadlock,
    CrossesDevices,
    TooManyLinks,
    InvalidFilename,
    ArgumentListTooLong,
    Interrupted,
    Unsupported,
    UnexpectedEof,
    OutOfMemory,
    Other,
}

impl From<std::io::ErrorKind> for PathIoErrorKind {
    fn from(kind: std::io::ErrorKind) -> Self {
        match kind {
            std::io::ErrorKind::NotFound => Self::NotFound,
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            std::io::ErrorKind::ConnectionRefused => Self::ConnectionRefused,
            std::io::ErrorKind::ConnectionReset => Self::ConnectionReset,
            std::io::ErrorKind::HostUnreachable => Self::HostUnreachable,
            std::io::ErrorKind::NetworkUnreachable => Self::NetworkUnreachable,
            std::io::ErrorKind::ConnectionAborted => Self::ConnectionAborted,
            std::io::ErrorKind::NotConnected => Self::NotConnected,
            std::io::ErrorKind::AddrInUse => Self::AddrInUse,
            std::io::ErrorKind::AddrNotAvailable => Self::AddrNotAvailable,
            std::io::ErrorKind::NetworkDown => Self::NetworkDown,
            std::io::ErrorKind::BrokenPipe => Self::BrokenPipe,
            std::io::ErrorKind::AlreadyExists => Self::AlreadyExists,
            std::io::ErrorKind::WouldBlock => Self::WouldBlock,
            std::io::ErrorKind::NotADirectory => Self::NotADirectory,
            std::io::ErrorKind::IsADirectory => Self::IsADirectory,
            std::io::ErrorKind::DirectoryNotEmpty => Self::DirectoryNotEmpty,
            std::io::ErrorKind::ReadOnlyFilesystem => Self::ReadOnlyFilesystem,
            std::io::ErrorKind::StaleNetworkFileHandle => Self::StaleNetworkFileHandle,
            std::io::ErrorKind::InvalidInput => Self::InvalidInput,
            std::io::ErrorKind::InvalidData => Self::InvalidData,
            std::io::ErrorKind::TimedOut => Self::TimedOut,
            std::io::ErrorKind::WriteZero => Self::WriteZero,
            std::io::ErrorKind::StorageFull => Self::StorageFull,
            std::io::ErrorKind::NotSeekable => Self::NotSeekable,
            std::io::ErrorKind::QuotaExceeded => Self::QuotaExceeded,
            std::io::ErrorKind::FileTooLarge => Self::FileTooLarge,
            std::io::ErrorKind::ResourceBusy => Self::ResourceBusy,
            std::io::ErrorKind::ExecutableFileBusy => Self::ExecutableFileBusy,
            std::io::ErrorKind::Deadlock => Self::Deadlock,
            std::io::ErrorKind::CrossesDevices => Self::CrossesDevices,
            std::io::ErrorKind::TooManyLinks => Self::TooManyLinks,
            std::io::ErrorKind::InvalidFilename => Self::InvalidFilename,
            std::io::ErrorKind::ArgumentListTooLong => Self::ArgumentListTooLong,
            std::io::ErrorKind::Interrupted => Self::Interrupted,
            std::io::ErrorKind::Unsupported => Self::Unsupported,
            std::io::ErrorKind::UnexpectedEof => Self::UnexpectedEof,
            std::io::ErrorKind::OutOfMemory => Self::OutOfMemory,
            _ => Self::Other,
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative, Dupe
)]
pub enum PathNodeKind {
    RegularFile,
    Directory,
    Symlink,
    SpecialFile,
}

/// The no-follow metadata retained from Bazel 9.2's `FileStatus` surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative, Dupe)]
pub struct PathLstat {
    kind: PathNodeKind,
    size: i64,
    mtime_millis: i64,
    ctime_millis: i64,
    node_id: i64,
    permissions: i32,
}

impl PathLstat {
    pub const fn new(
        kind: PathNodeKind,
        size: i64,
        mtime_millis: i64,
        ctime_millis: i64,
        node_id: i64,
        permissions: i32,
    ) -> Self {
        Self {
            kind,
            size,
            mtime_millis,
            ctime_millis,
            node_id,
            permissions,
        }
    }

    pub const fn kind(self) -> PathNodeKind {
        self.kind
    }

    pub const fn size(self) -> i64 {
        self.size
    }

    pub const fn mtime_millis(self) -> i64 {
        self.mtime_millis
    }

    pub const fn ctime_millis(self) -> i64 {
        self.ctime_millis
    }

    pub const fn node_id(self) -> i64 {
        self.node_id
    }

    /// POSIX mode bits, or `-1` when unavailable, matching Bazel `FileStatus`.
    pub const fn permissions(self) -> i32 {
        self.permissions
    }
}

/// Immutable engine capability for Host descriptor-backed directory traversal.
#[derive(Debug, Default, Clone, Copy, Allocative, Dupe)]
pub struct DirectoryTraversalCapability;

impl DirectoryTraversalCapability {
    pub const fn new() -> Self {
        Self
    }
}

/// Descriptor identity and effective search access for a Host parent directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative, Dupe)]
pub struct DirectoryTraversalWitness {
    device: u64,
    inode: u64,
    mount_id: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    searchable: bool,
}

const _: () = assert!(std::mem::size_of::<DirectoryTraversalWitness>() <= 40);

impl DirectoryTraversalWitness {
    pub const fn new(
        device: u64,
        inode: u64,
        mode: u32,
        uid: u32,
        gid: u32,
        mount_id: u64,
        searchable: bool,
    ) -> Self {
        Self {
            device,
            inode,
            mount_id,
            mode,
            uid,
            gid,
            searchable,
        }
    }
}

/// The Host parent traversal fact, including exact no-follow fallback metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative, Dupe)]
pub enum DirectoryTraversalObservation {
    Directory(DirectoryTraversalWitness),
    ExactLstat(PathLstat),
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub enum PathObservationError {
    Io {
        kind: PathIoErrorKind,
        raw_os_error: Option<i32>,
    },
    NotALink,
    WrongKind {
        expected: PathNodeKind,
        actual: PathNodeKind,
    },
    InconsistentState {
        states: BudgetedImageBlock<(Option<PathLstat>, Option<PathLstat>)>,
    },
}

impl PathObservationError {
    pub fn inconsistent_state(
        before: Option<PathLstat>,
        after: Option<PathLstat>,
        reservation: &mut ImageDescriptorReservation,
    ) -> Result<Self, ImageDescriptorBudgetError> {
        // Freeze prepays the rare heap allocation before it exists. Hold the
        // same bank credit through every clone, including error projections
        // that outlive the original observation.
        let credit = reservation.try_split_off(0)?;
        Ok(Self::InconsistentState {
            states: credit.freeze((before, after))?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub enum PathOperationResult<T> {
    Present(T),
    Missing,
    Error(PathObservationError),
}

impl<T> PathOperationResult<T> {
    pub(crate) fn has_foreign_error_credit(&self, budget: &ImageDescriptorBudget) -> bool {
        matches!(
            self,
            Self::Error(PathObservationError::InconsistentState { states })
                if !states.same_budget(budget)
        )
    }
}

/// The source-visible branch of a Windows option-path long-name lookup.
///
/// `Resolved` is the exact UTF-16 spelling returned by the native resolver
/// after its extended-prefix/slash transformation but before lexical path
/// normalization. Bazel catches `IOException` and instead keeps the caller's
/// raw input, represented here by the distinct fallback value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative, Dupe)]
pub enum WindowsOptionPathLongNameOutcome {
    Resolved(Arc<[u16]>),
    IOExceptionFallback,
}

/// One validated raw directory entry name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PathDirectoryName {
    name: OsString,
}

impl PathDirectoryName {
    pub fn new(name: impl Into<OsString>) -> Result<Self, InvalidPathDirectoryName> {
        let name = name.into();
        let mut components = Path::new(&name).components();
        if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
            return Err(InvalidPathDirectoryName { name });
        }
        Ok(Self { name })
    }

    pub fn as_os_str(&self) -> &OsStr {
        &self.name
    }
}

impl Allocative for PathDirectoryName {
    fn visit<'a, 'b: 'a>(&self, visitor: &'a mut Visitor<'b>) {
        let mut visitor = visitor.enter_self_sized::<Self>();
        if self.name.capacity() != 0 {
            {
                let mut allocation = visitor
                    .enter_unique(AllocativeKey::new("ptr"), std::mem::size_of::<*const u8>());
                let len = self.name.as_os_str().len();
                allocation.visit_simple(AllocativeKey::new("name"), len);
                allocation.visit_simple(
                    AllocativeKey::new("unused_capacity"),
                    self.name.capacity() - len,
                );
                allocation.exit();
            }
        }
        visitor.exit();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidPathDirectoryName {
    name: OsString,
}

impl InvalidPathDirectoryName {
    pub fn name(&self) -> &OsStr {
        &self.name
    }
}

impl fmt::Display for InvalidPathDirectoryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "directory observation name must be one normal OS-native component: {:?}",
            self.name
        )
    }
}

impl std::error::Error for InvalidPathDirectoryName {}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative, Dupe
)]
pub enum PathDirectoryEntryKind {
    File,
    Directory,
    Symlink,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct PathDirectoryEntry {
    name: PathDirectoryName,
    kind: PathDirectoryEntryKind,
}

impl PathDirectoryEntry {
    pub fn new(name: PathDirectoryName, kind: PathDirectoryEntryKind) -> Self {
        Self { name, kind }
    }

    pub fn name(&self) -> &PathDirectoryName {
        &self.name
    }

    pub const fn kind(&self) -> PathDirectoryEntryKind {
        self.kind
    }
}

/// Raw OS-native direct directory entries, stably sorted by name only.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct PathDirectoryEntries {
    entries: Arc<[PathDirectoryEntry]>,
}

impl PathDirectoryEntries {
    pub fn new(entries: impl IntoIterator<Item = PathDirectoryEntry>) -> Self {
        let mut entries = entries.into_iter().collect::<Vec<_>>();
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        Self {
            entries: entries.into(),
        }
    }

    pub fn entries(&self) -> &[PathDirectoryEntry] {
        &self.entries
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub enum PathObservationResult {
    InputImage(crate::ImageObservationResult),
    Lstat(PathOperationResult<PathLstat>),
    ReadLink(PathOperationResult<Arc<PathBuf>>),
    FileBytes(PathOperationResult<Arc<[u8]>>),
    FileDigest(PathOperationResult<crate::FileContentDigest>),
    DirectoryEntries(PathOperationResult<PathDirectoryEntries>),
    WindowsLongPath(Arc<[u16]>),
    WindowsOptionPathLongName(WindowsOptionPathLongNameOutcome),
    DirectoryTraversal(PathOperationResult<DirectoryTraversalObservation>),
}

impl PathObservationResult {
    pub fn operation(&self) -> PathObservationOperation {
        match self {
            Self::InputImage(result) => {
                PathObservationOperation::InputImage(result.request().dupe())
            }
            Self::Lstat(_) => PathObservationOperation::Lstat,
            Self::ReadLink(_) => PathObservationOperation::ReadLink,
            Self::FileBytes(_) => PathObservationOperation::FileBytes,
            Self::FileDigest(_) => PathObservationOperation::FileDigest,
            Self::DirectoryEntries(_) => PathObservationOperation::DirectoryEntries,
            Self::WindowsLongPath(_) => PathObservationOperation::WindowsLongPath,
            Self::WindowsOptionPathLongName(_) => {
                PathObservationOperation::WindowsOptionPathLongName
            }
            Self::DirectoryTraversal(_) => PathObservationOperation::DirectoryTraversal,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub enum PathObservationEpochError {
    DuplicateDemand(PathObservationDemand),
    ConflictingDemand(PathObservationDemand),
    InputImagePathMismatch(PathObservationDemand),
    OperationMismatch {
        demand: PathObservationDemand,
        result_operation: PathObservationOperation,
    },
}

impl fmt::Display for PathObservationEpochError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateDemand(demand) => write!(
                f,
                "duplicate path observation demand for {:?} ({:?})",
                demand.path(),
                demand.operation()
            ),
            Self::ConflictingDemand(demand) => write!(
                f,
                "conflicting path observations for {:?} ({:?})",
                demand.path(),
                demand.operation()
            ),
            Self::InputImagePathMismatch(demand) => write!(
                f,
                "image result path does not match demanded {:?}",
                demand.path()
            ),
            Self::OperationMismatch {
                demand,
                result_operation,
            } => write!(
                f,
                "path observation operation mismatch for {:?}: demanded {:?}, observed {:?}",
                demand.path(),
                demand.operation(),
                result_operation
            ),
        }
    }
}

impl std::error::Error for PathObservationEpochError {}

/// The exact immutable operational observations injected for one attempt.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct PathObservationEpoch {
    observations: Arc<SortedMap<PathObservationDemand, Arc<PathObservationResult>>>,
}

impl PathObservationEpoch {
    pub fn empty() -> Self {
        Self {
            observations: Arc::new(SortedMap::new()),
        }
    }

    pub fn new(
        observations: impl IntoIterator<Item = (PathObservationDemand, PathObservationResult)>,
    ) -> Result<Self, PathObservationEpochError> {
        let mut observations = observations.into_iter().collect::<Vec<_>>();
        observations.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        for pair in observations.windows(2) {
            if pair[0].0 == pair[1].0 {
                return Err(PathObservationEpochError::DuplicateDemand(pair[0].0.dupe()));
            }
        }
        for (demand, result) in &observations {
            if let PathObservationResult::InputImage(image) = result {
                if image.issued_path().as_path() != demand.path().as_path() {
                    return Err(PathObservationEpochError::InputImagePathMismatch(
                        demand.dupe(),
                    ));
                }
            }
            if demand.operation() != result.operation() {
                return Err(PathObservationEpochError::OperationMismatch {
                    demand: demand.dupe(),
                    result_operation: result.operation(),
                });
            }
        }
        Ok(Self {
            observations: Arc::new(
                observations
                    .into_iter()
                    .map(|(demand, result)| (demand, Arc::new(result)))
                    .collect(),
            ),
        })
    }

    #[doc(hidden)]
    pub fn from_shared(
        observations: impl IntoIterator<Item = (PathObservationDemand, Arc<PathObservationResult>)>,
    ) -> Result<Self, PathObservationEpochError> {
        let observations = Self::compact_shared(observations.into_iter().collect())?;
        Ok(Self {
            observations: Arc::new(observations.into_iter().collect()),
        })
    }

    /// Publish an already ordered map without replacing its row storage.
    #[doc(hidden)]
    pub fn from_presorted_shared(
        observations: SortedMap<PathObservationDemand, Arc<PathObservationResult>>,
    ) -> Result<Self, PathObservationEpochError> {
        for (demand, result) in &observations {
            Self::validate_shared_row(demand, result)?;
        }
        Ok(Self {
            observations: Arc::new(observations),
        })
    }

    fn validate_shared_row(
        demand: &PathObservationDemand,
        result: &PathObservationResult,
    ) -> Result<(), PathObservationEpochError> {
        if let PathObservationResult::InputImage(image) = result {
            if image.issued_path().as_path() != demand.path().as_path() {
                return Err(PathObservationEpochError::InputImagePathMismatch(
                    demand.dupe(),
                ));
            }
        }
        if demand.operation() != result.operation() {
            return Err(PathObservationEpochError::OperationMismatch {
                demand: demand.dupe(),
                result_operation: result.operation(),
            });
        }
        Ok(())
    }

    fn compact_shared(
        mut observations: Vec<(PathObservationDemand, Arc<PathObservationResult>)>,
    ) -> Result<Vec<(PathObservationDemand, Arc<PathObservationResult>)>, PathObservationEpochError>
    {
        observations.sort_by(|(left, _), (right, _)| left.cmp(right));
        let mut retained = 0;
        for index in 0..observations.len() {
            let (demand, result) = &observations[index];
            Self::validate_shared_row(demand, result)?;
            if retained != 0 && observations[retained - 1].0 == *demand {
                if observations[retained - 1].1.as_ref() != result.as_ref() {
                    return Err(PathObservationEpochError::ConflictingDemand(demand.dupe()));
                }
            } else {
                // The destination was already processed; future sorted rows stay untouched.
                observations.swap(retained, index);
                retained += 1;
            }
        }
        observations.truncate(retained);
        Ok(observations)
    }

    pub fn observations(&self) -> &SortedMap<PathObservationDemand, Arc<PathObservationResult>> {
        &self.observations
    }

    pub fn get(&self, demand: &PathObservationDemand) -> Option<&Arc<PathObservationResult>> {
        self.observations.get(demand)
    }

    #[doc(hidden)]
    pub fn shares_observations(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.observations, &other.observations)
    }
}

/// The singleton injected owner for the operational path epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct PathObservationEpochKey;

impl fmt::Display for PathObservationEpochKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("path-observation-epoch")
    }
}

impl InjectedKey for PathObservationEpochKey {
    type Value = PathObservationEpoch;

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }
}

// This count is an in-memory scheduling choice, not persisted identity. It
// bounds injected-key overhead while distributing the current bootstrap
// closure's path demands finely enough that unrelated additions stay cold.
const PATH_OBSERVATION_SHARD_COUNT: usize = 64;

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct PathObservationShardKey(u8);

impl PathObservationShardKey {
    fn for_demand(demand: &PathObservationDemand) -> Self {
        let mut hasher = DefaultHasher::new();
        demand.hash(&mut hasher);
        Self((hasher.finish() as usize % PATH_OBSERVATION_SHARD_COUNT) as u8)
    }
}

impl fmt::Display for PathObservationShardKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "path-observation-shard:{}", self.0)
    }
}

impl InjectedKey for PathObservationShardKey {
    type Value = PathObservationEpoch;

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }
}

#[doc(hidden)]
pub fn path_observation_shards(
    epoch: &PathObservationEpoch,
) -> Vec<(PathObservationShardKey, PathObservationEpoch)> {
    let mut shards = (0..PATH_OBSERVATION_SHARD_COUNT)
        .map(|_| Vec::new())
        .collect::<Vec<_>>();
    for (demand, result) in epoch.observations() {
        shards[usize::from(PathObservationShardKey::for_demand(demand).0)]
            .push((demand.dupe(), result.dupe()));
    }
    shards
        .into_iter()
        .enumerate()
        .map(|(index, entries)| {
            (
                PathObservationShardKey(index as u8),
                PathObservationEpoch::from_shared(entries)
                    .expect("a partition of a valid path epoch remains valid"),
            )
        })
        .collect()
}

/// Explicit semantic transport selection. Uninstalled mode preserves legacy fixtures.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
pub enum PathObservationInputMode {
    LegacyEpoch,
    PerDemand,
}
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct PathObservationInputModeKey;
impl fmt::Display for PathObservationInputModeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("path-observation-input-mode")
    }
}
impl InjectedKey for PathObservationInputModeKey {
    type Value = PathObservationInputMode;
    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        a == b
    }
}
// A successful ordinary dependency even when the raw injected mode has not
// been installed. Publishers supply their mode here too, so first installation
// invalidates absent-mode fallback and equal publications need no forced compute.
// Historical recomputation still reads the original versioned injected mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
pub(crate) struct PathObservationInputModeProjectionKey;
impl fmt::Display for PathObservationInputModeProjectionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("path-observation-input-mode-projection")
    }
}
#[async_trait]
impl Key for PathObservationInputModeProjectionKey {
    type Value = PathObservationInputMode;
    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        ctx.compute(&PathObservationInputModeKey)
            .await
            .unwrap_or(PathObservationInputMode::LegacyEpoch)
    }
    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        a == b
    }
}
/// Raw input for one exact demand, never a cumulative epoch or payload-bearing key.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct PathObservationInputKey(PathObservationDemand);
impl PathObservationInputKey {
    pub fn new(demand: PathObservationDemand) -> Self {
        Self(demand)
    }
    pub fn demand(&self) -> &PathObservationDemand {
        &self.0
    }
}
impl fmt::Display for PathObservationInputKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "path-observation-input:{:?}:{:?}:{:?}",
            self.0.namespace(),
            self.0.path().as_path(),
            self.0.operation()
        )
    }
}
impl InjectedKey for PathObservationInputKey {
    type Value = Option<Arc<PathObservationResult>>;
    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        a == b
    }
}
#[doc(hidden)]
#[derive(Debug)]
pub enum PathObservationInputInjectionError {
    InvalidEpoch(PathObservationEpochError),
    Injection,
}
impl fmt::Display for PathObservationInputInjectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("path observation input injection failed")
    }
}
impl std::error::Error for PathObservationInputInjectionError {}
fn validate_path_input(
    demand: &PathObservationDemand,
    result: &PathObservationResult,
) -> Result<(), PathObservationInputInjectionError> {
    if let PathObservationResult::InputImage(image) = result {
        if image.issued_path().as_path() != demand.path().as_path() {
            return Err(PathObservationInputInjectionError::InvalidEpoch(
                PathObservationEpochError::InputImagePathMismatch(demand.dupe()),
            ));
        }
    }
    if demand.operation() != result.operation() {
        return Err(PathObservationInputInjectionError::InvalidEpoch(
            PathObservationEpochError::OperationMismatch {
                demand: demand.dupe(),
                result_operation: result.operation(),
            },
        ));
    }
    Ok(())
}

/// Inject one complete desired workset and revoke every known removed demand in
/// the same updater. `known` must include all prior committed/provisional cells.
/// This transports observed raw inputs; it performs no IO or source authorization.
#[doc(hidden)]
pub fn inject_path_observation_inputs(
    updater: &mut dice::DiceTransactionUpdater,
    desired: &PathObservationEpoch,
    known: impl IntoIterator<Item = PathObservationDemand>,
) -> Result<(), PathObservationInputInjectionError> {
    // Epoch constructors enforce these invariants. Recheck the whole supplied
    // workset before mutating the updater, without constructing another map.
    for (demand, result) in desired.observations() {
        validate_path_input(demand, result)?;
    }
    let mut updates = desired
        .observations()
        .iter()
        .map(|(d, r)| (d.dupe(), Some(r.dupe())))
        .collect::<Vec<_>>();
    updates.extend(
        known
            .into_iter()
            .filter(|d| desired.get(d).is_none())
            .map(|d| (d, None)),
    );
    updates.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    updates.dedup_by(|a, b| a.0 == b.0);
    let updates = updates
        .into_iter()
        .map(|(d, r)| (PathObservationInputKey::new(d), r))
        .collect::<Vec<_>>();
    updater
        .changed_to(updates)
        .map_err(|_| PathObservationInputInjectionError::Injection)?;
    updater
        .changed_to([(
            PathObservationInputModeKey,
            PathObservationInputMode::PerDemand,
        )])
        .map_err(|_| PathObservationInputInjectionError::Injection)?;
    updater
        .changed_to([(
            PathObservationInputModeProjectionKey,
            PathObservationInputMode::PerDemand,
        )])
        .map_err(|_| PathObservationInputInjectionError::Injection)
}

/// Update the exact cells that differ from a confirmed per-demand publication.
/// The caller owns the committed baseline and its publication mode.
#[doc(hidden)]
pub fn inject_path_observation_input_delta(
    updater: &mut dice::DiceTransactionUpdater,
    committed: &PathObservationEpoch,
    desired: &PathObservationEpoch,
    mut record_staged: impl FnMut(&PathObservationDemand),
) -> Result<(), PathObservationInputInjectionError> {
    if committed.shares_observations(desired) {
        return Ok(());
    }

    use std::cmp::Ordering;
    let mut previous = committed.observations().iter().peekable();
    let mut desired = desired.observations().iter().peekable();
    let mut updates = Vec::new();
    loop {
        let order = match (previous.peek(), desired.peek()) {
            (Some((old, _)), Some((new, _))) => old.cmp(new),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => break,
        };
        let (demand, result) = match order {
            Ordering::Less => (previous.next().unwrap().0, None),
            Ordering::Greater => {
                let (demand, value) = desired.next().unwrap();
                (demand, Some(value))
            }
            Ordering::Equal => {
                let (_, old_value) = previous.next().unwrap();
                let (demand, value) = desired.next().unwrap();
                if old_value == value {
                    continue;
                }
                (demand, Some(value))
            }
        };
        if let Some(result) = result {
            validate_path_input(demand, result)?;
            record_staged(demand);
        }
        updates.push((PathObservationInputKey::new(demand.dupe()), result.cloned()));
    }
    updater
        .changed_to(updates)
        .map_err(|_| PathObservationInputInjectionError::Injection)
}

/// Stage only the validated rows added by an exact union with a confirmed
/// per-demand epoch. The native publisher owns that proof and rebase.
#[doc(hidden)]
pub fn inject_added_path_observation_inputs(
    updater: &mut dice::DiceTransactionUpdater,
    desired: &PathObservationEpoch,
    added: &[PathObservationDemand],
) -> Result<(), PathObservationInputInjectionError> {
    let mut updates = Vec::with_capacity(added.len());
    for demand in added {
        let result = desired
            .get(demand)
            .ok_or(PathObservationInputInjectionError::Injection)?;
        validate_path_input(demand, result)?;
        updates.push((
            PathObservationInputKey::new(demand.dupe()),
            Some(result.dupe()),
        ));
    }
    updater
        .changed_to(updates)
        .map_err(|_| PathObservationInputInjectionError::Injection)
}

/// The transient DICE projection for one exact observation demand.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct PathObservationKey {
    demand: PathObservationDemand,
}

impl PathObservationKey {
    pub fn new(demand: PathObservationDemand) -> Self {
        Self { demand }
    }

    pub fn demand(&self) -> &PathObservationDemand {
        &self.demand
    }
}

impl fmt::Display for PathObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "path-observation:{:?}:{:?}:{:?}",
            self.demand.namespace(),
            self.demand.path().as_path(),
            self.demand.operation()
        )
    }
}

#[async_trait]
impl Key for PathObservationKey {
    type Value = PathOutcome<Arc<PathObservationResult>>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        if let Some(path) = self.demand.image_path() {
            let Ok(budget) = ctx
                .per_transaction_data()
                .data
                .get::<crate::ImageDescriptorBudget>()
            else {
                return PathOutcome::Need(NeedPathObservations::singleton(self.demand.dupe()));
            };
            if !path.same_budget(budget) {
                return PathOutcome::Need(NeedPathObservations::singleton(self.demand.dupe()));
            }
        }
        let mode = match ctx.compute(&PathObservationInputModeProjectionKey).await {
            Ok(mode) => mode,
            Err(_) => {
                return PathOutcome::Need(NeedPathObservations::singleton(self.demand.dupe()));
            }
        };
        if mode == PathObservationInputMode::PerDemand {
            // An absent/revoked cell is authoritative scheduling absence. NEVER
            // resurrect a stale observation from legacy cumulative maps.
            return match ctx
                .compute(&PathObservationInputKey::new(self.demand.dupe()))
                .await
            {
                Ok(Some(result))
                    if result.operation() == self.demand.operation()
                        && match result.as_ref() {
                            PathObservationResult::InputImage(image) => {
                                image.issued_path().as_path() == self.demand.path().as_path()
                            }
                            _ => true,
                        } =>
                {
                    PathOutcome::Complete(result)
                }
                _ => PathOutcome::Need(NeedPathObservations::singleton(self.demand.dupe())),
            };
        }
        if let Ok(shard) = ctx
            .compute(&PathObservationShardKey::for_demand(&self.demand))
            .await
        {
            return match shard.get(&self.demand) {
                Some(result) => PathOutcome::Complete(result.dupe()),
                None => PathOutcome::Need(NeedPathObservations::singleton(self.demand.dupe())),
            };
        }
        let epoch = match ctx.compute(&PathObservationEpochKey).await {
            Ok(epoch) => epoch,
            Err(_) => {
                return PathOutcome::Need(NeedPathObservations::singleton(self.demand.dupe()));
            }
        };
        match epoch.get(&self.demand) {
            Some(result) => PathOutcome::Complete(result.dupe()),
            None => PathOutcome::Need(NeedPathObservations::singleton(self.demand.dupe())),
        }
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }

    fn provide<'a>(&'a self, demand: &mut Demand<'a>) {
        demand.provide_value_with(|| self.demand.dupe());
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    #[cfg(unix)]
    use std::ffi::OsString;
    use std::path::Path;
    #[cfg(unix)]
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    use dice::ActivationData;
    use dice::ActivationTracker;
    use dice::DetectCycles;
    use dice::Dice;
    use dice::DynKey;
    use dice::InjectedKey;
    use dice::Key;
    use dice::UserComputationData;
    use dupe::Dupe;

    use super::NeedPathObservations;
    use super::NormalizedAbsolutePath;
    use super::PathDirectoryEntries;
    use super::PathDirectoryEntry;
    use super::PathDirectoryEntryKind;
    use super::PathDirectoryName;
    use super::PathIoErrorKind;
    use super::PathLstat;
    use super::PathNodeKind;
    use super::PathObservationDemand;
    use super::PathObservationEpoch;
    use super::PathObservationEpochError;
    use super::PathObservationEpochKey;
    use super::PathObservationError;
    use super::PathObservationInstanceId;
    use super::PathObservationKey;
    use super::PathObservationNamespace;
    use super::PathObservationOperation;
    use super::PathObservationResult;
    use super::PathObservationShardKey;
    use super::PathOperationResult;
    use super::PathOutcome;
    use super::WindowsOptionPathLongNameOutcome;
    use super::path_observation_shards;

    fn path(value: &str) -> NormalizedAbsolutePath {
        NormalizedAbsolutePath::new(value).unwrap()
    }

    fn demand(
        namespace: PathObservationNamespace,
        value: &str,
        operation: PathObservationOperation,
    ) -> PathObservationDemand {
        PathObservationDemand::new(namespace, path(value), operation)
    }

    fn file_bytes(bytes: &'static [u8]) -> PathObservationResult {
        PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(bytes)))
    }

    #[test]
    fn path_observation_normalizes_lexically_and_clamps_only_at_root() {
        assert_eq!(
            path("/workspace/repo/../../outside/./file").as_path(),
            Path::new("/outside/file")
        );
        assert_eq!(path("/../../outside").as_path(), Path::new("/outside"));
        assert_eq!(path("/workspace/../..").as_path(), Path::new("/"));
        assert!(NormalizedAbsolutePath::new("relative/path").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn path_observation_preserves_windows_absolute_anchors() {
        assert_eq!(
            NormalizedAbsolutePath::new(r"C:\workspace\..\outside")
                .unwrap()
                .as_path(),
            Path::new(r"C:\outside")
        );
        assert_eq!(
            NormalizedAbsolutePath::new(r"\\server\share\workspace\..\outside")
                .unwrap()
                .as_path(),
            Path::new(r"\\server\share\outside")
        );
        assert_eq!(
            NormalizedAbsolutePath::new(r"\\?\C:\workspace\..\outside")
                .unwrap()
                .as_path(),
            Path::new(r"\\?\C:\outside")
        );
        assert!(NormalizedAbsolutePath::new(r"C:relative").is_err());
        assert!(NormalizedAbsolutePath::new(r"\root-relative").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn path_observation_preserves_non_utf8_path_link_and_directory_names() {
        use std::os::unix::ffi::OsStringExt;

        let mut absolute = OsString::from("/");
        absolute.push(OsString::from_vec(vec![b'a', 0xff]));
        let normalized = NormalizedAbsolutePath::new(PathBuf::from(absolute)).unwrap();
        assert_eq!(
            normalized.as_path().as_os_str().as_encoded_bytes(),
            &[b'/', b'a', 0xff]
        );

        let target = Arc::new(PathBuf::from(OsString::from_vec(vec![b'.', b'/', 0xfe])));
        let observed = PathObservationResult::ReadLink(PathOperationResult::Present(target.dupe()));
        let PathObservationResult::ReadLink(PathOperationResult::Present(actual)) = observed else {
            panic!("expected raw link target");
        };
        assert_eq!(actual.as_os_str().as_encoded_bytes(), &[b'.', b'/', 0xfe]);

        let name = PathDirectoryName::new(OsString::from_vec(vec![b'n', 0xfd])).unwrap();
        let entries = PathDirectoryEntries::new([PathDirectoryEntry::new(
            name,
            PathDirectoryEntryKind::Unknown,
        )]);
        assert_eq!(
            entries.entries()[0].name().as_os_str().as_encoded_bytes(),
            &[b'n', 0xfd]
        );
        assert_eq!(entries.entries()[0].kind(), PathDirectoryEntryKind::Unknown);
    }

    #[test]
    fn path_observation_demand_identity_includes_namespace_path_and_operation() {
        let host = demand(
            PathObservationNamespace::Host,
            "/workspace/file",
            PathObservationOperation::Lstat,
        );
        let materialized = demand(
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(1)),
            "/workspace/file",
            PathObservationOperation::Lstat,
        );
        let other_path = demand(
            PathObservationNamespace::Host,
            "/workspace/other",
            PathObservationOperation::Lstat,
        );
        let other_operation = demand(
            PathObservationNamespace::Host,
            "/workspace/file",
            PathObservationOperation::FileBytes,
        );
        assert_ne!(host, materialized);
        assert_ne!(host, other_path);
        assert_ne!(host, other_operation);
    }

    #[test]
    fn windows_long_path_demand_retains_lossless_input_in_identity() {
        let identity = path("/workspace/windows-long-path");
        let slash = PathObservationDemand::windows_long_path(
            identity.dupe(),
            Arc::from("C:/PROGRA~1/./tool".encode_utf16().collect::<Vec<_>>()),
        );
        let backslash = PathObservationDemand::windows_long_path(
            identity,
            Arc::from("C:\\PROGRA~1\\.\\tool".encode_utf16().collect::<Vec<_>>()),
        );

        assert_eq!(slash.namespace(), PathObservationNamespace::Host);
        assert_eq!(slash.operation(), PathObservationOperation::WindowsLongPath);
        assert_eq!(
            slash.windows_long_path_input(),
            Some(
                "C:/PROGRA~1/./tool"
                    .encode_utf16()
                    .collect::<Vec<_>>()
                    .as_slice()
            )
        );
        assert_ne!(slash, backslash);
        let mut ordered = [backslash, slash.dupe()];
        ordered.sort_unstable();
        assert_eq!(ordered[0], slash);
    }

    #[test]
    fn windows_option_path_long_name_demand_retains_raw_input_and_kind_in_identity() {
        let raw: Arc<[u16]> = Arc::from([
            b'C' as u16,
            b':' as u16,
            b'/' as u16,
            0xD800,
            b'~' as u16,
            b'1' as u16,
        ]);
        let option = PathObservationDemand::windows_option_path_long_name(
            path("/workspace/option-a"),
            raw.dupe(),
        );
        let other_path = PathObservationDemand::windows_option_path_long_name(
            path("/workspace/option-b"),
            raw.dupe(),
        );
        let other_spelling = PathObservationDemand::windows_option_path_long_name(
            path("/workspace/option-a"),
            Arc::from([
                b'C' as u16,
                b':' as u16,
                b'\\' as u16,
                0xD800,
                b'~' as u16,
                b'1' as u16,
            ]),
        );
        let existing = PathObservationDemand::windows_long_path(path("/workspace/option-a"), raw);

        assert_eq!(option.namespace(), PathObservationNamespace::Host);
        assert_eq!(
            option.operation(),
            PathObservationOperation::WindowsOptionPathLongName
        );
        assert_eq!(option.windows_long_path_input().unwrap()[3], 0xD800);
        assert_ne!(option, other_path);
        assert_ne!(option, other_spelling);
        assert_ne!(option, existing);
    }

    #[test]
    #[should_panic(
        expected = "Windows UTF-16 operations require their dedicated Host demand constructors"
    )]
    fn generic_demand_constructor_rejects_windows_utf16_operations() {
        let _ = PathObservationDemand::new(
            PathObservationNamespace::Host,
            path("/workspace/windows-long-path"),
            PathObservationOperation::WindowsLongPath,
        );
    }

    #[test]
    #[should_panic(
        expected = "Windows UTF-16 operations require their dedicated Host demand constructors"
    )]
    fn generic_demand_constructor_rejects_windows_option_path_long_name() {
        let _ = PathObservationDemand::new(
            PathObservationNamespace::Host,
            path("/workspace/windows-option-path"),
            PathObservationOperation::WindowsOptionPathLongName,
        );
    }

    #[test]
    fn path_observation_key_provides_exact_demand_through_dyn_key() {
        let expected = demand(
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(7)),
            "/generation/repository/MODULE.bazel",
            PathObservationOperation::FileBytes,
        );
        let key = DynKey::from_key(PathObservationKey::new(expected.dupe()));

        assert_eq!(key.request_value::<PathObservationDemand>(), Some(expected));
    }

    #[test]
    fn path_observation_need_is_nonempty_sorted_deduplicated_union() {
        let one = demand(
            PathObservationNamespace::Host,
            "/workspace/a",
            PathObservationOperation::FileBytes,
        );
        let two = demand(
            PathObservationNamespace::Host,
            "/workspace/b",
            PathObservationOperation::Lstat,
        );
        assert!(NeedPathObservations::try_from_iter([]).is_err());
        let left =
            NeedPathObservations::try_from_iter([two.dupe(), one.dupe(), two.dupe()]).unwrap();
        assert_eq!(left.demands(), &[one.dupe(), two.dupe()]);
        let right = NeedPathObservations::singleton(two);
        assert!(Arc::ptr_eq(&left.demands, &left.union(&right).demands));
        assert!(Arc::ptr_eq(&left.demands, &left.union(&left).demands));
        let between = demand(
            PathObservationNamespace::Host,
            "/workspace/ab",
            PathObservationOperation::Lstat,
        );
        let after = demand(
            PathObservationNamespace::Host,
            "/workspace/c",
            PathObservationOperation::Lstat,
        );
        let growth = NeedPathObservations::try_from_iter([
            one.dupe(),
            between.dupe(),
            right.demands()[0].dupe(),
            after.dupe(),
        ])
        .unwrap();
        assert_eq!(
            left.union(&growth).demands(),
            &[one, between, right.demands()[0].dupe(), after],
        );
    }

    #[test]
    fn path_observation_need_union_keeps_the_leading_file_read() {
        let namespace =
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(7));
        let directory = demand(
            namespace,
            "/generation/repository",
            PathObservationOperation::Lstat,
        );
        let primary = NeedPathObservations::singleton(directory.dupe())
            .with_materialized_file_read(namespace, &path("/generation/repository/a"));
        let sibling = NeedPathObservations::singleton(directory)
            .with_materialized_file_read(namespace, &path("/generation/repository/b"));
        let earlier = demand(
            namespace,
            "/generation/other",
            PathObservationOperation::Lstat,
        );
        let growth = NeedPathObservations::singleton(earlier.dupe()).union(&sibling);

        let covered = primary.union(&sibling);
        assert!(Arc::ptr_eq(&primary.demands, &covered.demands));
        let merged = primary.union(&growth);
        assert_eq!(merged.demands(), &[earlier, primary.demands()[0].dupe()]);
        for need in [&covered, &merged] {
            assert!(std::ptr::eq(
                need.file_read().unwrap(),
                primary.file_read().unwrap()
            ));
        }
        assert!(growth.union(&primary).file_read().is_none());
    }

    #[test]
    fn path_observation_outcome_maps_and_need_is_never_complete_equal() {
        let demand = demand(
            PathObservationNamespace::Host,
            "/workspace/file",
            PathObservationOperation::FileBytes,
        );
        let complete = PathOutcome::Complete(2u32);
        assert!(complete.complete_eq(&PathOutcome::Complete(2)));
        assert_eq!(
            match complete.map(|value| value + 1) {
                PathOutcome::Complete(value) => value,
                PathOutcome::Need(_) => panic!("complete became need"),
            },
            3
        );
        let need = PathOutcome::<u32>::Need(NeedPathObservations::singleton(demand));
        assert!(!need.is_complete());
        assert!(!need.complete_eq(&need));
        let still_need = need.and_then(|_| PathOutcome::Complete(4));
        assert!(matches!(still_need, PathOutcome::Need(_)));
    }

    #[test]
    fn path_observation_directory_entries_are_typed_stable_and_semantic() {
        let entry =
            |name, kind| PathDirectoryEntry::new(PathDirectoryName::new(name).unwrap(), kind);
        let entries = PathDirectoryEntries::new([
            entry("same", PathDirectoryEntryKind::Directory),
            entry("z", PathDirectoryEntryKind::Unknown),
            entry("same", PathDirectoryEntryKind::File),
            entry("a", PathDirectoryEntryKind::Symlink),
        ]);
        assert_eq!(
            entries
                .entries()
                .iter()
                .map(|entry| (entry.name().as_os_str(), entry.kind()))
                .collect::<Vec<_>>(),
            [
                (OsStr::new("a"), PathDirectoryEntryKind::Symlink),
                (OsStr::new("same"), PathDirectoryEntryKind::Directory),
                (OsStr::new("same"), PathDirectoryEntryKind::File),
                (OsStr::new("z"), PathDirectoryEntryKind::Unknown),
            ]
        );
        assert_eq!(
            entries,
            PathDirectoryEntries::new([
                entry("z", PathDirectoryEntryKind::Unknown),
                entry("same", PathDirectoryEntryKind::Directory),
                entry("a", PathDirectoryEntryKind::Symlink),
                entry("same", PathDirectoryEntryKind::File),
            ])
        );
        assert_ne!(
            PathDirectoryEntries::new([entry("same", PathDirectoryEntryKind::File)]),
            PathDirectoryEntries::new([entry("same", PathDirectoryEntryKind::Directory)])
        );
        assert_ne!(
            PathDirectoryEntries::new([entry("same", PathDirectoryEntryKind::Unknown)]),
            PathDirectoryEntries::new([entry("same", PathDirectoryEntryKind::File)])
        );
        assert!(PathDirectoryName::new("../bad").is_err());
    }

    #[test]
    fn path_observation_results_cover_operations_missing_and_errors() {
        let before = PathLstat::new(PathNodeKind::RegularFile, 4, 10, 11, 12, 0o755);
        let after = PathLstat::new(PathNodeKind::RegularFile, 5, 20, 21, 12, -1);
        assert_eq!(before.size(), 4);
        assert_eq!(before.mtime_millis(), 10);
        assert_eq!(before.ctime_millis(), 11);
        assert_eq!(before.node_id(), 12);
        assert_eq!(before.permissions(), 0o755);
        assert_eq!(after.permissions(), -1);
        assert_eq!(before.kind(), PathNodeKind::RegularFile);

        let io = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        let not_a_link = PathObservationError::NotALink;
        let wrong_kind = PathObservationError::WrongKind {
            expected: PathNodeKind::Directory,
            actual: PathNodeKind::RegularFile,
        };
        let budget = crate::ImageDescriptorBudget::new(4096);
        let mut credit = budget.try_reserve(0).unwrap();
        let inconsistent =
            PathObservationError::inconsistent_state(Some(before), Some(after), &mut credit)
                .unwrap();
        let bytes = budget.used_bytes();
        let PathObservationError::InconsistentState { states } = &inconsistent else {
            panic!("expected an inconsistent observation");
        };
        assert_eq!(*states.get(), (Some(before), Some(after)));
        assert_eq!(states.charged_bytes(), bytes);
        assert!(bytes > 0);
        let short = crate::ImageDescriptorBudget::new(bytes - 1);
        let mut short_credit = short.try_reserve(0).unwrap();
        assert_eq!(
            PathObservationError::inconsistent_state(Some(before), Some(after), &mut short_credit),
            Err(crate::ImageDescriptorBudgetError::ResourceLimit)
        );
        assert_eq!(short.used_bytes(), 0);
        let exact = crate::ImageDescriptorBudget::new(bytes);
        let mut exact_credit = exact.try_reserve(0).unwrap();
        let copy =
            PathObservationError::inconsistent_state(Some(before), Some(after), &mut exact_credit)
                .unwrap();
        assert_eq!(inconsistent, copy);
        let error_result = PathOperationResult::<()>::Error(copy.clone());
        assert!(!error_result.has_foreign_error_credit(&exact));
        assert!(error_result.has_foreign_error_credit(&budget));
        drop(error_result);
        let last = copy.clone();
        drop(copy);
        assert_eq!(exact.used_bytes(), bytes);
        drop(last);
        assert_eq!(exact.used_bytes(), 0);
        let results = [
            PathObservationResult::Lstat(PathOperationResult::Present(before)),
            PathObservationResult::ReadLink(PathOperationResult::Missing),
            PathObservationResult::FileBytes(PathOperationResult::Error(io.clone())),
            PathObservationResult::DirectoryEntries(PathOperationResult::Error(wrong_kind.clone())),
            PathObservationResult::WindowsLongPath(Arc::from(
                "C:/Program Files".encode_utf16().collect::<Vec<_>>(),
            )),
            PathObservationResult::WindowsOptionPathLongName(
                WindowsOptionPathLongNameOutcome::IOExceptionFallback,
            ),
        ];
        assert_eq!(
            results.map(|result| result.operation()),
            [
                PathObservationOperation::Lstat,
                PathObservationOperation::ReadLink,
                PathObservationOperation::FileBytes,
                PathObservationOperation::DirectoryEntries,
                PathObservationOperation::WindowsLongPath,
                PathObservationOperation::WindowsOptionPathLongName,
            ]
        );
        assert_ne!(io, wrong_kind);
        assert_eq!(not_a_link, PathObservationError::NotALink);
        assert_ne!(not_a_link, io);
        assert_ne!(not_a_link, wrong_kind);
        assert_ne!(not_a_link, inconsistent);
        assert_ne!(wrong_kind, inconsistent);
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        assert!(std::mem::size_of::<PathObservationResult>() <= 64);
        assert_eq!(
            PathIoErrorKind::from(std::io::ErrorKind::ConnectionReset),
            PathIoErrorKind::ConnectionReset
        );
        let not_a_directory = PathObservationError::Io {
            kind: PathIoErrorKind::from(std::io::ErrorKind::NotADirectory),
            raw_os_error: None,
        };
        let is_a_directory = PathObservationError::Io {
            kind: PathIoErrorKind::from(std::io::ErrorKind::IsADirectory),
            raw_os_error: None,
        };
        assert_ne!(not_a_directory, is_a_directory);
        assert_eq!(
            PathObservationResult::Lstat(PathOperationResult::Error(inconsistent)).operation(),
            PathObservationOperation::Lstat
        );
        assert_ne!(PathNodeKind::SpecialFile, PathNodeKind::RegularFile);
    }

    #[test]
    fn path_observation_epoch_rejects_duplicate_and_mismatched_operations() {
        let demand = demand(
            PathObservationNamespace::Host,
            "/workspace/file",
            PathObservationOperation::FileBytes,
        );
        assert!(matches!(
            PathObservationEpoch::new([
                (demand.dupe(), file_bytes(b"a")),
                (demand.dupe(), file_bytes(b"b")),
            ]),
            Err(PathObservationEpochError::DuplicateDemand(_))
        ));
        assert!(matches!(
            PathObservationEpoch::new([(
                demand,
                PathObservationResult::Lstat(PathOperationResult::Missing),
            )]),
            Err(PathObservationEpochError::OperationMismatch { .. })
        ));

        let option = PathObservationDemand::windows_option_path_long_name(
            path("/workspace/option"),
            Arc::from("C:/PROGRA~1".encode_utf16().collect::<Vec<_>>()),
        );
        assert!(matches!(
            PathObservationEpoch::new([
                (
                    option.dupe(),
                    PathObservationResult::WindowsOptionPathLongName(
                        WindowsOptionPathLongNameOutcome::IOExceptionFallback,
                    ),
                ),
                (
                    option.dupe(),
                    PathObservationResult::WindowsOptionPathLongName(
                        WindowsOptionPathLongNameOutcome::IOExceptionFallback,
                    ),
                ),
            ]),
            Err(PathObservationEpochError::DuplicateDemand(_))
        ));
        assert!(matches!(
            PathObservationEpoch::new([(
                option,
                PathObservationResult::WindowsLongPath(Arc::from(
                    "C:/Program Files".encode_utf16().collect::<Vec<_>>(),
                )),
            )]),
            Err(PathObservationEpochError::OperationMismatch { .. })
        ));
    }

    #[test]
    fn shared_epoch_coalesces_equal_arcs_and_rejects_conflicts() {
        let demand = demand(
            PathObservationNamespace::Host,
            "/workspace/file",
            PathObservationOperation::FileBytes,
        );
        let shared = Arc::new(file_bytes(b"same"));
        let epoch = PathObservationEpoch::from_shared([
            (demand.dupe(), shared.dupe()),
            (demand.dupe(), Arc::new(file_bytes(b"same"))),
        ])
        .unwrap();
        assert_eq!(epoch.observations().len(), 1);
        assert!(Arc::ptr_eq(epoch.get(&demand).unwrap(), &shared));

        assert!(matches!(
            PathObservationEpoch::from_shared([
                (demand.dupe(), shared),
                (demand.dupe(), Arc::new(file_bytes(b"changed"))),
            ]),
            Err(PathObservationEpochError::ConflictingDemand(_))
        ));
        assert!(matches!(
            PathObservationEpoch::from_shared([(
                demand,
                Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing)),
            )]),
            Err(PathObservationEpochError::OperationMismatch { .. })
        ));
    }

    #[test]
    fn shared_epoch_compaction_retains_source_buffer_and_first_arcs() {
        type Row = (PathObservationDemand, Arc<PathObservationResult>);
        let demands = (0..64)
            .map(|index| {
                demand(
                    PathObservationNamespace::Host,
                    &format!("/workspace/{index:02}"),
                    PathObservationOperation::Lstat,
                )
            })
            .collect::<Vec<_>>();
        let first = Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing));
        let equal = Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing));
        assert!(!Arc::ptr_eq(&first, &equal));
        let discarded = Arc::downgrade(&equal);
        let mut rows: Vec<Row> = Vec::with_capacity(8192);
        for round in 0..128 {
            for demand in demands.iter().rev() {
                rows.push((
                    demand.dupe(),
                    if round == 0 {
                        first.dupe()
                    } else {
                        equal.dupe()
                    },
                ));
            }
        }
        drop(equal);
        let pointer = rows.as_ptr();
        let capacity = rows.capacity();
        let compact = PathObservationEpoch::compact_shared(rows).unwrap();
        assert_eq!(compact.as_ptr(), pointer);
        assert_eq!(compact.capacity(), capacity);
        assert_eq!(compact.len(), demands.len());
        for ((actual, result), expected) in compact.iter().zip(&demands) {
            assert_eq!(actual, expected);
            assert!(Arc::ptr_eq(result, &first));
        }
        assert!(discarded.upgrade().is_none());
        eprintln!(
            "WP1089_SHARED_ROWS rows=8192 unique={} row_size={} row_align={} source_capacity={} removed_unique_capacity_bytes={}",
            compact.len(),
            std::mem::size_of::<Row>(),
            std::mem::align_of::<Row>(),
            capacity,
            8192 * std::mem::size_of::<Row>()
        );
        // The seam proves the collected Vec, not the final SortedMap's buffer, is retained.
        let epoch = PathObservationEpoch::from_shared(compact).unwrap();
        for demand in &demands {
            assert!(Arc::ptr_eq(epoch.get(demand).unwrap(), &first));
        }
    }

    #[test]
    fn shared_epoch_compaction_preserves_sorted_row_error_precedence() {
        let a = demand(
            PathObservationNamespace::Host,
            "/workspace/a",
            PathObservationOperation::Lstat,
        );
        let b = demand(
            PathObservationNamespace::Host,
            "/workspace/b",
            PathObservationOperation::Lstat,
        );
        let missing = Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing));
        let present = Arc::new(PathObservationResult::Lstat(PathOperationResult::Present(
            PathLstat::new(PathNodeKind::RegularFile, 0, 0, 0, 0, 0),
        )));
        let wrong_operation = Arc::new(PathObservationResult::FileBytes(
            PathOperationResult::Missing,
        ));
        let budget = crate::ImageDescriptorBudget::new(8192);
        let charged = |value| crate::ImageChargedPath::pin_existing(path(value), &budget).unwrap();
        let request = crate::ImageObservationRequest::new(
            charged("/workspace"),
            crate::ImageObservationOperation::Lstat,
        );
        let image = |value| {
            Arc::new(PathObservationResult::InputImage(
                crate::ImageObservationResult::new(
                    charged(value),
                    request.dupe(),
                    crate::ImageObservationData::Lstat(PathOperationResult::Missing),
                    budget.try_reserve(256).unwrap(),
                )
                .unwrap(),
            ))
        };
        let same_path_image = image("/workspace/a");
        let wrong_path_image = image("/workspace/b");
        // A row violating both image-path and operation checks wins before duplicate conflict.
        assert!(matches!(PathObservationEpoch::from_shared([
            (a.dupe(), missing.dupe()), (a.dupe(), wrong_path_image.dupe()),
        ]), Err(PathObservationEpochError::InputImagePathMismatch(found)) if found == a));
        assert!(matches!(PathObservationEpoch::from_shared([
            (a.dupe(), missing.dupe()), (a.dupe(), same_path_image),
        ]), Err(PathObservationEpochError::OperationMismatch { demand: found, result_operation })
            if found == a && result_operation == PathObservationOperation::InputImage(request.dupe())));
        assert!(matches!(PathObservationEpoch::from_shared([
            (a.dupe(), missing.dupe()), (a.dupe(), wrong_operation.dupe()),
        ]), Err(PathObservationEpochError::OperationMismatch { demand: found, result_operation: PathObservationOperation::FileBytes }) if found == a));
        // Original input order is reversed; the earliest stable-sorted invalid row still wins.
        assert!(matches!(PathObservationEpoch::from_shared([
            (b.dupe(), wrong_operation.dupe()), (a.dupe(), wrong_path_image.dupe()),
        ]), Err(PathObservationEpochError::InputImagePathMismatch(found)) if found == a));
        assert!(matches!(PathObservationEpoch::from_shared([
            (b.dupe(), wrong_path_image), (a.dupe(), missing.dupe()), (a.dupe(), present.dupe()),
        ]), Err(PathObservationEpochError::ConflictingDemand(found)) if found == a));
        assert!(matches!(PathObservationEpoch::from_shared([
            (b.dupe(), missing), (b, present), (a.dupe(), wrong_operation),
        ]), Err(PathObservationEpochError::OperationMismatch { demand: found, result_operation: PathObservationOperation::FileBytes }) if found == a));
    }

    #[tokio::test]
    async fn path_observation_dice_distinguishes_need_observed_missing_and_change() {
        let present = demand(
            PathObservationNamespace::Host,
            "/workspace/file",
            PathObservationOperation::FileBytes,
        );
        let absent_demand = demand(
            PathObservationNamespace::Host,
            "/workspace/other",
            PathObservationOperation::FileBytes,
        );

        let uninjected_dice = Dice::builder().build(DetectCycles::Enabled);
        let mut uninjected_transaction = uninjected_dice.updater().commit().await;
        let uninjected = uninjected_transaction
            .compute(&PathObservationKey::new(present.dupe()))
            .await
            .unwrap();
        let PathOutcome::Need(uninjected_need) = &uninjected else {
            panic!("an uninjected epoch must request the exact demand");
        };
        assert_eq!(uninjected_need.demands(), &[present.dupe()]);
        assert!(!PathObservationKey::validity(&uninjected));

        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        let epoch = PathObservationEpoch::new([(
            present.dupe(),
            PathObservationResult::FileBytes(PathOperationResult::Missing),
        )])
        .unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, epoch)])
            .unwrap();
        let mut transaction = updater.commit().await;

        let observed = transaction
            .compute(&PathObservationKey::new(present.dupe()))
            .await
            .unwrap();
        assert!(matches!(
            observed,
            PathOutcome::Complete(result)
                if matches!(
                    result.as_ref(),
                    PathObservationResult::FileBytes(PathOperationResult::Missing)
                )
        ));
        let needed = transaction
            .compute(&PathObservationKey::new(absent_demand))
            .await
            .unwrap();
        assert!(matches!(needed, PathOutcome::Need(_)));
        assert!(!PathObservationKey::validity(&needed));
        assert!(!PathObservationKey::equality(&needed, &needed));

        let mut updater = transaction.into_updater();
        updater
            .changed_to(vec![(
                PathObservationEpochKey,
                PathObservationEpoch::new([(present.dupe(), file_bytes(b"changed"))]).unwrap(),
            )])
            .unwrap();
        let mut transaction = updater.commit().await;
        let changed = transaction
            .compute(&PathObservationKey::new(present))
            .await
            .unwrap();
        assert!(matches!(
            changed,
            PathOutcome::Complete(result)
                if matches!(
                    result.as_ref(),
                    PathObservationResult::FileBytes(
                        PathOperationResult::Present(bytes)
                    ) if bytes.as_ref() == b"changed"
                )
        ));
    }

    #[derive(Default)]
    struct PathObservationEvaluationTracker {
        evaluations: AtomicUsize,
        mode_evaluations: AtomicUsize,
    }

    impl ActivationTracker for PathObservationEvaluationTracker {
        fn key_activated(
            &self,
            key: &DynKey,
            _dependencies: &mut dyn Iterator<Item = &DynKey>,
            activation: ActivationData,
        ) {
            if key.downcast_ref::<PathObservationKey>().is_some()
                && matches!(activation, ActivationData::Evaluated(_))
            {
                self.evaluations.fetch_add(1, Ordering::SeqCst);
            }
            if key
                .downcast_ref::<super::PathObservationInputModeProjectionKey>()
                .is_some()
                && matches!(activation, ActivationData::Evaluated(_))
            {
                self.mode_evaluations.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    #[tokio::test]
    async fn partitioned_epoch_add_change_remove_and_restore_preserve_exact_path_values() {
        let retained = demand(
            PathObservationNamespace::Host,
            "/workspace/retained",
            PathObservationOperation::FileBytes,
        );
        let added = demand(
            PathObservationNamespace::Host,
            "/workspace/added",
            PathObservationOperation::FileBytes,
        );
        let retained_result = file_bytes(b"retained");
        let added_result = file_bytes(b"added");
        assert_ne!(
            PathObservationShardKey::for_demand(&retained),
            PathObservationShardKey::for_demand(&added)
        );
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let tracker = Arc::new(PathObservationEvaluationTracker::default());
        let mut updater = dice.updater_with_data(UserComputationData {
            activation_tracker: Some(tracker.clone() as Arc<dyn ActivationTracker>),
            ..Default::default()
        });
        let first_epoch =
            PathObservationEpoch::new([(retained.dupe(), retained_result.clone())]).unwrap();
        updater
            .changed_to(path_observation_shards(&first_epoch))
            .unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, first_epoch)])
            .unwrap();
        let mut transaction = updater.commit().await;
        let first = transaction
            .compute(&PathObservationKey::new(retained.dupe()))
            .await
            .unwrap();
        assert!(matches!(
            first,
            PathOutcome::Complete(result) if result.as_ref() == &retained_result
        ));
        assert_eq!(tracker.evaluations.load(Ordering::SeqCst), 1);

        let mut updater = transaction.into_updater();
        let appended_epoch = PathObservationEpoch::new([
            (retained.dupe(), retained_result.clone()),
            (added.dupe(), added_result.clone()),
        ])
        .unwrap();
        updater
            .changed_to(path_observation_shards(&appended_epoch))
            .unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, appended_epoch)])
            .unwrap();
        let mut transaction = updater.commit().await;
        let retained_again = transaction
            .compute(&PathObservationKey::new(retained.dupe()))
            .await
            .unwrap();
        assert!(matches!(
            retained_again,
            PathOutcome::Complete(result) if result.as_ref() == &retained_result
        ));
        assert_eq!(tracker.evaluations.load(Ordering::SeqCst), 1);

        let added_value = transaction
            .compute(&PathObservationKey::new(added.dupe()))
            .await
            .unwrap();
        assert!(matches!(
            added_value,
            PathOutcome::Complete(result) if result.as_ref() == &added_result
        ));
        assert_eq!(tracker.evaluations.load(Ordering::SeqCst), 2);

        let changed_result = file_bytes(b"changed");
        let changed_epoch = PathObservationEpoch::new([
            (retained.dupe(), changed_result.clone()),
            (added.dupe(), added_result.clone()),
        ])
        .unwrap();
        let mut updater = transaction.into_updater();
        updater
            .changed_to(path_observation_shards(&changed_epoch))
            .unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, changed_epoch)])
            .unwrap();
        let mut transaction = updater.commit().await;
        let changed = transaction
            .compute(&PathObservationKey::new(retained.dupe()))
            .await
            .unwrap();
        assert!(matches!(
            changed,
            PathOutcome::Complete(result) if result.as_ref() == &changed_result
        ));

        let restored_epoch =
            PathObservationEpoch::new([(retained.dupe(), retained_result.clone())]).unwrap();
        let mut updater = transaction.into_updater();
        updater
            .changed_to(path_observation_shards(&restored_epoch))
            .unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, restored_epoch)])
            .unwrap();
        let mut transaction = updater.commit().await;
        let restored = transaction
            .compute(&PathObservationKey::new(retained.dupe()))
            .await
            .unwrap();
        assert!(matches!(
            restored,
            PathOutcome::Complete(result) if result.as_ref() == &retained_result
        ));
        let removed = transaction
            .compute(&PathObservationKey::new(added.dupe()))
            .await
            .unwrap();
        assert!(matches!(removed, PathOutcome::Need(_)));
        assert_eq!(tracker.evaluations.load(Ordering::SeqCst), 5);

        // Retain conflicting legacy state while the first real mode publication
        // replaces it. Equal bytes would conceal a missed first-install invalidation.
        assert_eq!(tracker.mode_evaluations.load(Ordering::SeqCst), 1);
        let stale = PathObservationEpoch::new([
            (retained.dupe(), retained_result),
            (added.dupe(), added_result.clone()),
        ])
        .unwrap();
        let own_a = Arc::new(file_bytes(b"per-demand-a"));
        let own_b = Arc::new(file_bytes(b"per-demand-b"));
        let sibling = Arc::new(added_result);
        let first = PathObservationEpoch::from_shared([(retained.dupe(), own_a.dupe())]).unwrap();
        let mut updater = transaction.into_updater();
        updater.changed_to(path_observation_shards(&stale)).unwrap();
        updater
            .changed_to([(PathObservationEpochKey, stale)])
            .unwrap();
        super::inject_path_observation_inputs(
            &mut updater,
            &first,
            [retained.dupe(), added.dupe()],
        )
        .unwrap();
        let mut transaction = updater.commit().await;
        let value = transaction
            .compute(&PathObservationKey::new(retained.dupe()))
            .await
            .unwrap();
        assert!(matches!(value, PathOutcome::Complete(ref result) if Arc::ptr_eq(result, &own_a)));
        assert_eq!(tracker.evaluations.load(Ordering::SeqCst), 6);
        assert_eq!(tracker.mode_evaluations.load(Ordering::SeqCst), 1);

        // Identical publication and unrelated append reuse the mode projection
        // and neither may evaluate the retained complete path again.
        let appended = PathObservationEpoch::from_shared([
            (retained.dupe(), own_a.dupe()),
            (added.dupe(), sibling.dupe()),
        ])
        .unwrap();
        for epoch in [&first, &appended] {
            let mut updater = transaction.into_updater();
            super::inject_path_observation_inputs(
                &mut updater,
                epoch,
                [retained.dupe(), added.dupe()],
            )
            .unwrap();
            transaction = updater.commit().await;
            let again = transaction
                .compute(&PathObservationKey::new(retained.dupe()))
                .await
                .unwrap();
            assert!(
                matches!(again, PathOutcome::Complete(ref result) if Arc::ptr_eq(result, &own_a))
            );
            assert_eq!(tracker.evaluations.load(Ordering::SeqCst), 6);
            assert_eq!(tracker.mode_evaluations.load(Ordering::SeqCst), 1);
        }
        let added_value = transaction
            .compute(&PathObservationKey::new(added.dupe()))
            .await
            .unwrap();
        assert!(
            matches!(added_value, PathOutcome::Complete(ref result) if Arc::ptr_eq(result, &sibling))
        );
        assert_eq!(tracker.evaluations.load(Ordering::SeqCst), 7);
        assert_eq!(tracker.mode_evaluations.load(Ordering::SeqCst), 1);

        for (own, expected_leaf) in [(&own_b, 8), (&own_a, 9)] {
            let epoch = PathObservationEpoch::from_shared([
                (retained.dupe(), own.dupe()),
                (added.dupe(), sibling.dupe()),
            ])
            .unwrap();
            let mut updater = transaction.into_updater();
            super::inject_path_observation_inputs(
                &mut updater,
                &epoch,
                [retained.dupe(), added.dupe()],
            )
            .unwrap();
            transaction = updater.commit().await;
            let value = transaction
                .compute(&PathObservationKey::new(retained.dupe()))
                .await
                .unwrap();
            assert!(matches!(value, PathOutcome::Complete(ref result) if Arc::ptr_eq(result, own)));
            assert_eq!(tracker.evaluations.load(Ordering::SeqCst), expected_leaf);
            assert_eq!(tracker.mode_evaluations.load(Ordering::SeqCst), 1);
        }
        let mut updater = transaction.into_updater();
        super::inject_path_observation_inputs(
            &mut updater,
            &first,
            [retained.dupe(), added.dupe()],
        )
        .unwrap();
        transaction = updater.commit().await;
        let own = transaction
            .compute(&PathObservationKey::new(retained.dupe()))
            .await
            .unwrap();
        assert!(matches!(own, PathOutcome::Complete(ref result) if Arc::ptr_eq(result, &own_a)));
        assert_eq!(tracker.evaluations.load(Ordering::SeqCst), 9);
        assert_eq!(tracker.mode_evaluations.load(Ordering::SeqCst), 1);
        let revoked = transaction
            .compute(&PathObservationKey::new(added.dupe()))
            .await
            .unwrap();
        assert!(
            matches!(revoked, PathOutcome::Need(ref need) if need.demands() == &[added.dupe()])
        );
        assert!(!PathObservationKey::validity(&revoked));
        assert!(!PathObservationKey::equality(&revoked, &revoked));
        assert_eq!(tracker.evaluations.load(Ordering::SeqCst), 10);
        let mut updater = transaction.into_updater();
        super::inject_path_observation_inputs(
            &mut updater,
            &appended,
            [retained.dupe(), added.dupe()],
        )
        .unwrap();
        transaction = updater.commit().await;
        let recovered = transaction
            .compute(&PathObservationKey::new(added.dupe()))
            .await
            .unwrap();
        assert!(
            matches!(recovered, PathOutcome::Complete(ref result) if Arc::ptr_eq(result, &sibling))
        );
        assert_eq!(tracker.evaluations.load(Ordering::SeqCst), 11);
        assert_eq!(tracker.mode_evaluations.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn directory_kind_transitions_are_complete_semantic_state() {
        let demand = demand(
            PathObservationNamespace::Host,
            "/workspace/directory",
            PathObservationOperation::DirectoryEntries,
        );
        let value = |kind| {
            PathObservationResult::DirectoryEntries(PathOperationResult::Present(
                PathDirectoryEntries::new([PathDirectoryEntry::new(
                    PathDirectoryName::new("same").unwrap(),
                    kind,
                )]),
            ))
        };
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        updater
            .changed_to(vec![(
                PathObservationEpochKey,
                PathObservationEpoch::empty(),
            )])
            .unwrap();
        let mut transaction = updater.commit().await;
        let needed = transaction
            .compute(&PathObservationKey::new(demand.dupe()))
            .await
            .unwrap();
        assert!(matches!(needed, PathOutcome::Need(_)));
        assert!(!PathObservationKey::validity(&needed));
        assert!(!PathObservationKey::equality(&needed, &needed));

        for kind in [
            PathDirectoryEntryKind::File,
            PathDirectoryEntryKind::Directory,
            PathDirectoryEntryKind::Unknown,
            PathDirectoryEntryKind::File,
        ] {
            let mut updater = transaction.into_updater();
            updater
                .changed_to(vec![(
                    PathObservationEpochKey,
                    PathObservationEpoch::new([(demand.dupe(), value(kind))]).unwrap(),
                )])
                .unwrap();
            transaction = updater.commit().await;
            let observed = transaction
                .compute(&PathObservationKey::new(demand.dupe()))
                .await
                .unwrap();
            assert!(matches!(
                observed,
                PathOutcome::Complete(result)
                    if matches!(
                        result.as_ref(),
                        PathObservationResult::DirectoryEntries(
                            PathOperationResult::Present(entries)
                        ) if entries.entries()[0].kind() == kind
                    )
            ));
        }
        let first = PathOutcome::Complete(Arc::new(value(PathDirectoryEntryKind::File)));
        let restored = PathOutcome::Complete(Arc::new(value(PathDirectoryEntryKind::File)));
        assert!(PathObservationKey::equality(&first, &restored));
    }

    #[tokio::test]
    async fn windows_long_path_dice_replays_a_b_a_and_need_remains_transient() {
        let input: Arc<[u16]> = Arc::from("C:/PROGRA~1".encode_utf16().collect::<Vec<_>>());
        let demand = PathObservationDemand::windows_long_path(path("/workspace/windows"), input);
        let a: Arc<[u16]> = Arc::from("C:/Program Files".encode_utf16().collect::<Vec<_>>());
        let b: Arc<[u16]> = Arc::from("C:/Programs".encode_utf16().collect::<Vec<_>>());
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        updater
            .changed_to(vec![(
                PathObservationEpochKey,
                PathObservationEpoch::empty(),
            )])
            .unwrap();
        let mut transaction = updater.commit().await;
        let needed = transaction
            .compute(&PathObservationKey::new(demand.dupe()))
            .await
            .unwrap();
        assert!(matches!(needed, PathOutcome::Need(_)));
        assert!(!PathObservationKey::validity(&needed));
        assert!(!PathObservationKey::equality(&needed, &needed));

        for expected in [a.dupe(), b, a] {
            let mut updater = transaction.into_updater();
            updater
                .changed_to(vec![(
                    PathObservationEpochKey,
                    PathObservationEpoch::new([(
                        demand.dupe(),
                        PathObservationResult::WindowsLongPath(expected.dupe()),
                    )])
                    .unwrap(),
                )])
                .unwrap();
            transaction = updater.commit().await;
            let observed = transaction
                .compute(&PathObservationKey::new(demand.dupe()))
                .await
                .unwrap();
            assert!(matches!(
                observed,
                PathOutcome::Complete(result)
                    if matches!(
                        result.as_ref(),
                        PathObservationResult::WindowsLongPath(actual)
                            if actual == &expected
                    )
            ));
        }
    }

    #[tokio::test]
    async fn windows_option_path_long_name_dice_replays_outcomes_without_collapsing_fallback() {
        let input: Arc<[u16]> = Arc::from("C:/PROGRA~1".encode_utf16().collect::<Vec<_>>());
        let demand = PathObservationDemand::windows_option_path_long_name(
            path("/workspace/windows-option"),
            input,
        );
        let a = WindowsOptionPathLongNameOutcome::Resolved(Arc::from(
            "C:/Program Files".encode_utf16().collect::<Vec<_>>(),
        ));
        let fallback = WindowsOptionPathLongNameOutcome::IOExceptionFallback;
        let b = WindowsOptionPathLongNameOutcome::Resolved(Arc::from(
            "C:/Programs".encode_utf16().collect::<Vec<_>>(),
        ));
        assert_ne!(a, fallback);
        let raw_equivalent = WindowsOptionPathLongNameOutcome::Resolved(Arc::from(
            "C:/PROGRA~1".encode_utf16().collect::<Vec<_>>(),
        ));
        // A successful lookup can retain an identical spelling. The later
        // lexical path is then equal to fallback, but the source branch is not.
        assert_ne!(raw_equivalent, fallback);
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        updater
            .changed_to(vec![(
                PathObservationEpochKey,
                PathObservationEpoch::empty(),
            )])
            .unwrap();
        let mut transaction = updater.commit().await;
        let needed = transaction
            .compute(&PathObservationKey::new(demand.dupe()))
            .await
            .unwrap();
        assert!(matches!(needed, PathOutcome::Need(_)));
        assert!(!PathObservationKey::validity(&needed));
        assert!(!PathObservationKey::equality(&needed, &needed));

        for expected in [a.dupe(), fallback, b, a] {
            let mut updater = transaction.into_updater();
            updater
                .changed_to(vec![(
                    PathObservationEpochKey,
                    PathObservationEpoch::new([(
                        demand.dupe(),
                        PathObservationResult::WindowsOptionPathLongName(expected.dupe()),
                    )])
                    .unwrap(),
                )])
                .unwrap();
            transaction = updater.commit().await;
            let observed = transaction
                .compute(&PathObservationKey::new(demand.dupe()))
                .await
                .unwrap();
            assert!(matches!(
                observed,
                PathOutcome::Complete(result)
                    if matches!(
                        result.as_ref(),
                        PathObservationResult::WindowsOptionPathLongName(actual) if actual == &expected
                    )
            ));
        }
    }

    #[test]
    fn path_observation_epoch_equality_is_exact_but_payload_can_be_semantically_equal() {
        let workspace = path("/workspace/file");
        let demand_for = |instance| {
            PathObservationDemand::new(
                PathObservationNamespace::Materialization(PathObservationInstanceId::new(instance)),
                workspace.dupe(),
                PathObservationOperation::FileBytes,
            )
        };
        let old_result = file_bytes(b"same");
        let new_result = file_bytes(b"same");
        let old = PathObservationEpoch::new([(demand_for(1), old_result.dupe())]).unwrap();
        let new = PathObservationEpoch::new([(demand_for(2), new_result.dupe())]).unwrap();
        assert!(!<PathObservationEpochKey as InjectedKey>::equality(
            &old, &new
        ));

        let old_payload = PathOutcome::Complete(Arc::new(old_result));
        let new_payload = PathOutcome::Complete(Arc::new(new_result));
        assert!(old_payload.complete_eq(&new_payload));
    }
}

#[cfg(test)]
mod memory_tests;
