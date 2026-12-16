//! Inactive, borrowed materialization observer. The caller authenticates the
//! exact live root/anchor association and retains sealed or exclusive quiescent
//! backing throughout this call. An anchor is spelling, never native authority.
//! No registry lookup, ambient path opening, FD, or native lease enters DICE.
//!
//! The source bank covers modeled owned buffers and temporary File wrappers.
//! The caller separately owns actual descriptor/kernel resources (at most three
//! temporary descriptors per RootIo call); these credits are not an FD quota or
//! a kernel-memory/RSS claim. Incoming demand owners are already producer-paid.

#[cfg(test)]
use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::RepositoryWorkspaceMode;
use slug_workspace_v2::MaterializationPathAnchor;

use super::*;
use crate::runtime::dice::source_service::HOST_FILE_OBJECT_BYTES;
use crate::runtime::dice::source_service::SourceBufferReservation;
use crate::runtime::dice::source_service::SourceBufferSite;
use crate::runtime::dice::source_service::SourceCounter;
use crate::runtime::dice::source_service::read_open_regular_file_after_attempt;
use crate::runtime::repository_io::physical_roots::PhysicalObservationOutput;
use crate::runtime::repository_physical_root::PendingArchiveDigestReceipts;
use crate::runtime::repository_physical_root::RootedObservationReadPhase;
use crate::runtime::repository_physical_root::SealedGeneralObservation;
use crate::runtime::repository_physical_root::source::SealedSourceObservation;
use crate::runtime::repository_root_io::DIRECTORY_READ_BUFFER_BYTES;
use crate::runtime::repository_root_io::FILE_READ_BUFFER_BYTES;
use crate::runtime::repository_root_io::MIN_FILE_READ_BUFFER_BYTES;
use crate::runtime::repository_root_io::PATH_CONTROL_BYTES;
use crate::runtime::repository_root_io::RootIo;
use crate::runtime::repository_root_io::RootedFrame;
use crate::runtime::repository_root_io::unchanged;

mod owned;
pub(in crate::runtime) use owned::ArchiveDigestReceipt;

const MAX_DEMANDS: usize = 131_072;
const MAX_PATH_STORAGE: usize = 4 * 1024 * 1024;
const MAX_DIRECTORY_ENTRIES: usize = 131_072;
const MAX_DIRECTORY_NAMES: usize = 4 * 1024 * 1024;
const PATH_LIMIT: usize = 4096;
const NATIVE_CONTROL_CREDIT: usize = PATH_CONTROL_BYTES;
const ROOTED_BATCH_MAP_GROWTH_BYTES: usize = 4096;
#[cfg(test)]
const NATIVE_CREDIT: usize = NATIVE_CONTROL_CREDIT + FILE_READ_BUFFER_BYTES;

#[derive(Debug)]
pub(in crate::runtime) enum RootedObservationError {
    UnauthorizedDemand(usize),
    DuplicateDemand,
    Bound,
    Unstable,
    Inactive,
    RootIo(io::Error),
    SourceService(SourceServiceError),
    Epoch(PathObservationEpochError),
}

impl From<SourceServiceError> for RootedObservationError {
    fn from(error: SourceServiceError) -> Self {
        Self::SourceService(error)
    }
}

fn check(
    scope: &SourceServiceScope,
    active: &dyn Fn() -> bool,
) -> Result<(), RootedObservationError> {
    scope.check()?;
    if !active() {
        return Err(RootedObservationError::Inactive);
    }
    Ok(())
}

fn add(a: usize, b: usize) -> Result<usize, RootedObservationError> {
    a.checked_add(b).ok_or(RootedObservationError::Bound)
}

fn array<T>(count: usize) -> Result<usize, RootedObservationError> {
    count
        .checked_mul(std::mem::size_of::<T>())
        .and_then(|bytes| bytes.checked_add(2 * std::mem::size_of::<usize>()))
        .ok_or(RootedObservationError::Bound)
}

#[track_caller]
fn reserve(
    scope: &Arc<SourceServiceScope>,
    bytes: usize,
    site: SourceBufferSite,
) -> Result<SourceBufferReservation, RootedObservationError> {
    Ok(scope.reserve_buffer_at(bytes, site)?)
}

fn with_file_read_buffer<T>(
    scope: &Arc<SourceServiceScope>,
    read: impl FnOnce(&mut [u8]) -> T,
) -> Result<T, RootedObservationError> {
    let site = SourceBufferSite::RootedObservationRead;
    let _credit = match scope.try_reserve_buffer(FILE_READ_BUFFER_BYTES) {
        Ok(credit) => credit,
        Err(SourceServiceError::RetainedBytes { .. }) => {
            let _credit = reserve(scope, MIN_FILE_READ_BUFFER_BYTES, site)?;
            return Ok(read_in_buffer::<MIN_FILE_READ_BUFFER_BYTES, T>(read));
        }
        Err(SourceServiceError::BufferLimit) => reserve(scope, FILE_READ_BUFFER_BYTES, site)?,
        Err(error) => return Err(error.into()),
    };
    Ok(read_in_buffer::<FILE_READ_BUFFER_BYTES, T>(read))
}

#[inline(never)]
fn read_in_buffer<const N: usize, T>(read: impl FnOnce(&mut [u8]) -> T) -> T {
    read(&mut [0; N])
}

fn vector<T>(count: usize) -> Result<Vec<T>, RootedObservationError> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(count)
        .map_err(|_| RootedObservationError::Bound)?;
    if result.capacity() > count {
        return Err(RootedObservationError::Bound);
    }
    Ok(result)
}

fn relative<'a>(
    anchor: &MaterializationPathAnchor,
    demand: &'a PathObservationDemand,
    index: usize,
) -> Result<&'a Path, RootedObservationError> {
    if demand.namespace() != anchor.namespace()
        || !matches!(anchor.namespace(), PathObservationNamespace::Materialization(id) if id.value() != 0)
        || demand.path().as_path().as_os_str().len() > PATH_LIMIT
        || !matches!(
            demand.operation(),
            PathObservationOperation::Lstat
                | PathObservationOperation::ReadLink
                | PathObservationOperation::DirectoryEntries
                | PathObservationOperation::FileBytes
                | PathObservationOperation::FileDigest
        )
    {
        return Err(RootedObservationError::UnauthorizedDemand(index));
    }
    let relative = demand
        .path()
        .as_path()
        .strip_prefix(anchor.root().as_path())
        .map_err(|_| RootedObservationError::UnauthorizedDemand(index))?;
    let bytes = relative.as_os_str().as_bytes();
    if bytes.contains(&0)
        || (!bytes.is_empty()
            && (bytes.split(|b| *b == b'/').count() > 2048
                || bytes.split(|b| *b == b'/').any(|name| {
                    name.is_empty() || name == b"." || name == b".." || name.len() > 255
                })))
    {
        return Err(RootedObservationError::UnauthorizedDemand(index));
    }
    Ok(relative)
}

/// Pure batch authorization and retained-path bounds, shared by the registry
/// before any mixed Host/materialization IO. Duplicate admission remains with
/// the caller's prepaid sorted/index batch.
pub(in crate::runtime) fn validate_rooted_demands(
    anchor: &MaterializationPathAnchor,
    demands: &[PathObservationDemand],
) -> Result<usize, RootedObservationError> {
    if demands.len() > MAX_DEMANDS || anchor.root().as_path().as_os_str().len() > PATH_LIMIT {
        return Err(RootedObservationError::Bound);
    }
    let mut paths = anchor
        .root()
        .retained_storage_bytes()
        .ok_or(RootedObservationError::Bound)?;
    for (index, demand) in demands.iter().enumerate() {
        relative(anchor, demand, index)?;
        paths = add(
            paths,
            demand
                .path()
                .retained_storage_bytes()
                .ok_or(RootedObservationError::Bound)?,
        )?;
        if paths > MAX_PATH_STORAGE {
            return Err(RootedObservationError::Bound);
        }
    }
    Ok(paths)
}

/// Caller must authenticate the full current selected root/anchor association,
/// not merely match display path text. All batch membership/duplicate/buffer
/// checks precede filesystem IO. Immutable results retain no authority/credits.
#[cfg(test)]
fn observe_rooted(
    root: &RootIo<'_>,
    anchor: &MaterializationPathAnchor,
    demands: &[PathObservationDemand],
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<PathObservationEpoch, RootedObservationError> {
    observe_rooted_at(root, anchor, demands, scope, active, "rooted-test")
}

pub(in crate::runtime) fn observe_rooted_at(
    root: &RootIo<'_>,
    anchor: &MaterializationPathAnchor,
    demands: &[PathObservationDemand],
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    lane: &'static str,
) -> Result<PathObservationEpoch, RootedObservationError> {
    observe_batch(
        root, anchor, demands, scope, active, None, None, None, lane, None, None,
    )
}

/// A separate closed entrypoint: generic RootIo callers cannot supply modeled
/// bodies or suppress acquisition charges. The carrier owns the exact root,
/// canonical State borrow and original scope/activity binding together.
pub(in crate::runtime) fn observe_sealed_general(
    owner: &SealedGeneralObservation<'_>,
    demands: &[PathObservationDemand],
    tracking: Option<(
        &mut PendingArchiveDigestReceipts<'_>,
        Option<&PathObservationEpoch>,
    )>,
    output: Option<PhysicalObservationOutput<'_>>,
    loan: Option<&RootedObservationReadPhase<'_>>,
) -> Result<PathObservationEpoch, RootedObservationError> {
    let lane = general_observation_lane(owner, &tracking)?;
    observe_batch(
        owner.io(),
        owner.anchor(),
        demands,
        owner.scope(),
        owner.active(),
        Some(owner),
        tracking,
        None,
        lane,
        output,
        loan,
    )
}

fn general_observation_lane(
    owner: &SealedGeneralObservation<'_>,
    tracking: &Option<(
        &mut PendingArchiveDigestReceipts<'_>,
        Option<&PathObservationEpoch>,
    )>,
) -> Result<&'static str, RootedObservationError> {
    if tracking
        .as_ref()
        .is_some_and(|(pending, _)| !owner.owns_digest_receipts(pending))
    {
        return Err(RootedObservationError::RootIo(io::Error::new(
            io::ErrorKind::InvalidInput,
            "foreign frozen file receipt owner",
        )));
    }
    Ok(match (owner.workspace_mode(), tracking.is_some()) {
        (RepositoryWorkspaceMode::Archive, true) => "frozen-archive",
        (RepositoryWorkspaceMode::Archive, false) => "untracked-archive",
        (RepositoryWorkspaceMode::Process, true) => "frozen-process",
        (RepositoryWorkspaceMode::Process, false) => "sealed-process",
    })
}

pub(in crate::runtime) fn compare_sealed_general(
    owner: &SealedGeneralObservation<'_>,
    demands: &[PathObservationDemand],
    tracking: Option<(
        &mut PendingArchiveDigestReceipts<'_>,
        Option<&PathObservationEpoch>,
    )>,
    certificate: &PathObservationEpoch,
) -> Result<bool, RootedObservationError> {
    let lane = general_observation_lane(owner, &tracking)?;
    compare_sorted_batch(
        owner.io(),
        owner.anchor(),
        demands,
        owner.scope(),
        owner.active(),
        Some(owner),
        tracking,
        certificate,
        lane,
    )
}

#[allow(clippy::too_many_arguments)]
fn compare_sorted_batch(
    root: &RootIo<'_>,
    anchor: &MaterializationPathAnchor,
    demands: &[PathObservationDemand],
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    owner: Option<&SealedGeneralObservation<'_>>,
    mut tracking: Option<(
        &mut PendingArchiveDigestReceipts<'_>,
        Option<&PathObservationEpoch>,
    )>,
    certificate: &PathObservationEpoch,
    lane: &'static str,
) -> Result<bool, RootedObservationError> {
    check(scope, active)?;
    validate_rooted_demands(anchor, demands)?;
    if !demands.is_sorted() {
        return Err(RootedObservationError::Bound);
    }
    if demands.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(RootedObservationError::DuplicateDemand);
    }
    for (index, demand) in demands.iter().enumerate() {
        if certificate.get(demand).is_none() {
            return Err(RootedObservationError::UnauthorizedDemand(index));
        }
    }

    // The authenticated demand slice and certificate remain borrowed. Only
    // this row's result and payload debit can coexist with ordinary RootIo.
    let row_control = std::mem::size_of::<PathObservationResult>()
        + 2 * std::mem::size_of::<Option<SourceBufferReservation>>()
        + 4 * std::mem::size_of::<usize>();
    let _control =
        scope.reserve_rooted_observation_io(add(NATIVE_CONTROL_CREDIT, row_control)?, None)?;
    let mut unchanged = true;
    for (index, demand) in demands.iter().enumerate() {
        check(scope, active)?;
        let path = relative(anchor, demand, index)?;
        let expected = certificate
            .get(demand)
            .ok_or(RootedObservationError::UnauthorizedDemand(index))?;
        // Drop the observation before releasing either possible payload owner.
        let mut payload = None;
        let mut file_payload = None;
        let actual = observe_row(
            root,
            path,
            demand,
            scope,
            active,
            owner,
            &mut tracking,
            None,
            &mut |credit| {
                // DirectoryEntries and ReadLink each publish one payload.
                if payload.is_some() {
                    return Err(RootedObservationError::Bound);
                }
                payload = Some(credit);
                Ok(())
            },
            Some(&mut file_payload),
            lane,
        )?;
        check(scope, active)?;
        // A mismatch never suppresses later validation, I/O or refusals.
        unchanged &= actual == **expected;
    }
    check(scope, active)?;
    Ok(unchanged)
}

pub(in crate::runtime) fn observe_sealed_source(
    owner: &SealedSourceObservation<'_>,
    demands: &[PathObservationDemand],
) -> Result<PathObservationEpoch, RootedObservationError> {
    observe_batch(
        owner.io(),
        owner.anchor(),
        demands,
        owner.scope(),
        owner.active(),
        None,
        None,
        Some(owner),
        "captured-source",
        None,
        None,
    )
}

/// Scratch from the same layout used to allocate this batch's vectors.
pub(in crate::runtime) struct RootedReadBatchScratch {
    actual: usize,
    unallocated: usize,
}

impl RootedReadBatchScratch {
    // The two Source reservations already quote their normal inline wrappers.
    // Prepay the additional phase, scratch descriptor and loan wrapper layout
    // before constructing the Read phase. This replaces part of the retired
    // fixed map growth debit in the command bank only.
    pub(in crate::runtime) const COMMAND_CONTROL_BYTES: usize = {
        let bytes = std::mem::size_of::<Option<RootedObservationReadPhase<'static>>>()
            + std::mem::size_of::<Option<(&RootedObservationReadPhase<'static>, Self)>>()
            + 2 * SourceServiceScope::rooted_read_reservation_delta_bytes();
        assert!(bytes < ROOTED_BATCH_MAP_GROWTH_BYTES);
        bytes
    };

    pub(in crate::runtime) fn actual(&self) -> usize {
        self.actual
    }

    pub(in crate::runtime) fn unallocated(&self) -> usize {
        self.unallocated
    }
}

#[allow(clippy::too_many_arguments)]
fn observe_batch(
    root: &RootIo<'_>,
    anchor: &MaterializationPathAnchor,
    demands: &[PathObservationDemand],
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    owner: Option<&SealedGeneralObservation<'_>>,
    mut tracking: Option<(
        &mut PendingArchiveDigestReceipts<'_>,
        Option<&PathObservationEpoch>,
    )>,
    source: Option<&SealedSourceObservation<'_>>,
    lane: &'static str,
    output: Option<PhysicalObservationOutput<'_>>,
    loan: Option<&RootedObservationReadPhase<'_>>,
) -> Result<PathObservationEpoch, RootedObservationError> {
    check(scope, active)?;
    let paths = validate_rooted_demands(anchor, demands)?;
    // The registry already sorts producer demands. Other callers can supply
    // unsorted rows, which need an index before writing the ordered map.
    // Result bodies keep their separate claims through publication.
    let rows = demands.len();
    let sorted = demands.is_sorted();
    let map = native_observation_map_bytes(rows).ok_or(RootedObservationError::Bound)?;
    let results = observation_arc_bytes::<PathObservationResult>()
        .and_then(|bytes| bytes.checked_mul(rows))
        .ok_or(RootedObservationError::Bound)?;
    let order_bytes = if sorted { 0 } else { array::<usize>(rows)? };
    let control = add(order_bytes, array::<SourceBufferReservation>(rows)?)?;
    let logical_control = add(control, ROOTED_BATCH_MAP_GROWTH_BYTES)?;
    let batch = add(paths, add(map, add(results, logical_control)?)?)?;
    let loan = loan.filter(|loan| loan.matches(scope));
    // Only a directory or a link can push a persistent payload credit.
    let payload_slots = if loan.is_some() {
        demands
            .iter()
            .filter(|demand| {
                matches!(
                    demand.operation(),
                    PathObservationOperation::ReadLink | PathObservationOperation::DirectoryEntries
                )
            })
            .count()
    } else {
        rows
    };
    let actual = add(
        order_bytes,
        array::<SourceBufferReservation>(payload_slots)?,
    )?;
    let read_scratch = loan.map(|loan| {
        (
            loan,
            RootedReadBatchScratch {
                actual,
                unallocated: logical_control - actual,
            },
        )
    });
    let _batch_credit = scope.reserve_rooted_batch_buffer(batch, demands, output, read_scratch)?;
    let mut order = Vec::new();
    if !sorted {
        order = vector::<usize>(rows)?;
        order.extend(0..rows);
        order.sort_unstable_by(|a, b| demands[*a].cmp(&demands[*b]));
    }
    let index_at = |position| if sorted { position } else { order[position] };
    if (1..rows).any(|position| demands[index_at(position - 1)] == demands[index_at(position)]) {
        return Err(RootedObservationError::DuplicateDemand);
    }
    // Error unwinding drops later locals first: retained result payloads must
    // close before their modeled live-bank credits can be reused elsewhere.
    let mut credits = vector(payload_slots)?;
    let mut observations = SmallMap::try_with_capacity_bounded(rows, &mut |_, bytes| {
        if bytes <= map {
            Ok(())
        } else {
            Err(RootedObservationError::Bound)
        }
    })
    .map_err(|_| RootedObservationError::Bound)?;
    let control_credit = scope.reserve_rooted_observation_io(NATIVE_CONTROL_CREDIT, loan)?;
    for position in 0..rows {
        let index = index_at(position);
        check(scope, active)?;
        let demand = &demands[index];
        let path = relative(anchor, demand, index)?;
        let result = observe_row(
            root,
            path,
            demand,
            scope,
            active,
            owner,
            &mut tracking,
            source,
            &mut |credit| {
                if credits.len() == credits.capacity() {
                    return Err(RootedObservationError::Bound);
                }
                credits.push(credit);
                Ok(())
            },
            None,
            lane,
        )?;
        check(scope, active)?;
        observations.insert_hashed_unique_unchecked(Hashed::new(demand.clone()), Arc::new(result));
    }
    drop(control_credit);
    check(scope, active)?;
    let epoch =
        PathObservationEpoch::from_presorted_shared(SortedMap::from_presorted(observations))
            .map_err(RootedObservationError::Epoch)?;
    check(scope, active)?;
    Ok(epoch)
}

#[allow(clippy::too_many_arguments)]
fn observe_row(
    root: &RootIo<'_>,
    path: &Path,
    demand: &PathObservationDemand,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    owner: Option<&SealedGeneralObservation<'_>>,
    tracking: &mut Option<(
        &mut PendingArchiveDigestReceipts<'_>,
        Option<&PathObservationEpoch>,
    )>,
    source: Option<&SealedSourceObservation<'_>>,
    retain_payload: &mut impl FnMut(SourceBufferReservation) -> Result<(), RootedObservationError>,
    file_payload: Option<&mut Option<SourceBufferReservation>>,
    lane: &'static str,
) -> Result<PathObservationResult, RootedObservationError> {
    let content = matches!(
        demand.operation(),
        PathObservationOperation::FileBytes | PathObservationOperation::FileDigest
    );
    // Classify from the actual sealed owner before any path IO. An eligible
    // verification error never retries as a capture. Every other content
    // request still charges before lstat, including missing/wrong-kind.
    let canonical = content
        .then(|| owner.and_then(|owner| owner.file(path)))
        .flatten();
    let result = if let Some((entry, body, mode)) = canonical {
        let previous = tracking
            .as_ref()
            .and_then(|(_, certificate)| certificate.and_then(|epoch| epoch.get(demand)));
        let frame = previous.and_then(|_| tracking.as_ref()?.0.certificate_frame(entry));
        let reused = if let (Some(previous), Some((digest, frame))) = (previous, frame) {
            reobserve_file_certificate(root, path, previous, digest, &frame, scope, active)?
        } else {
            None
        };
        if let Some(result) = reused {
            result
        } else {
            let sealed_frame = tracking
                .as_ref()
                .filter(|(_, certificate)| {
                    certificate.is_none()
                        && demand.operation() == PathObservationOperation::FileDigest
                })
                .and_then(|(pending, _)| pending.sealed_frame(entry));
            // A certified bytes demand without an existing witness can
            // earn one in its ordinary complete canonical-body read.
            let record_bytes_digest = previous.is_some() && frame.is_none();
            let (result, receipt) = owned::verify_with_frame(
                root,
                path,
                body,
                mode,
                demand.operation(),
                scope,
                active,
                sealed_frame,
                record_bytes_digest,
                lane,
                file_payload,
            )?;
            if let (Some((pending, _)), Some(receipt)) = (tracking, receipt) {
                pending.record(entry, receipt);
            }
            result
        }
    } else if let Some(result) = source
        .filter(|_| content)
        .map(|owner| reobserve_source_certificate(owner, path, demand))
        .transpose()?
        .flatten()
    {
        result
    } else {
        if content {
            scope.charge(SourceCounter::SourceAttempts, 1)?;
        }
        observe_one(
            root,
            path,
            demand.operation(),
            scope,
            active,
            retain_payload,
            file_payload,
            lane,
        )?
    };
    Ok(result)
}

fn reobserve_source_certificate(
    owner: &SealedSourceObservation<'_>,
    path: &Path,
    demand: &PathObservationDemand,
) -> Result<Option<PathObservationResult>, RootedObservationError> {
    let Some(previous) = owner.certificate().get(demand) else {
        return Ok(None);
    };
    let Some((digest, frame)) = owner.file(path) else {
        return Ok(None);
    };
    reobserve_file_certificate(
        owner.io(),
        path,
        previous,
        digest,
        frame,
        owner.scope(),
        owner.active(),
    )
}

fn reobserve_file_certificate(
    root: &RootIo<'_>,
    path: &Path,
    previous: &PathObservationResult,
    digest: FileContentDigest,
    frame: &RootedFrame,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<Option<PathObservationResult>, RootedObservationError> {
    if !certificate_content_matches(digest, previous, scope, active)? {
        return Ok(None);
    }
    owned::verify_prior_frame(root, path, frame, scope, active)?;
    Ok(Some(previous.clone()))
}

fn certificate_content_matches(
    manifest: FileContentDigest,
    previous: &PathObservationResult,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<bool, RootedObservationError> {
    Ok(match previous {
        PathObservationResult::FileDigest(PathOperationResult::Present(digest)) => {
            *digest == manifest
        }
        PathObservationResult::FileBytes(PathOperationResult::Present(bytes))
            if bytes.len() <= HOST_FILE_OBJECT_BYTES
                && bytes.len() as u64 == manifest.size_bytes() =>
        {
            let mut hash = Sha256::new();
            for chunk in bytes.chunks(64 * 1024) {
                check(scope, active)?;
                hash.update(chunk);
            }
            let actual: [u8; 32] = hash.finalize().into();
            actual == *manifest.sha256()
        }
        _ => false,
    })
}

fn kind(stat: &libc::stat) -> PathNodeKind {
    match stat.st_mode & libc::S_IFMT {
        libc::S_IFREG => PathNodeKind::RegularFile,
        libc::S_IFDIR => PathNodeKind::Directory,
        libc::S_IFLNK => PathNodeKind::Symlink,
        _ => PathNodeKind::SpecialFile,
    }
}

pub(super) fn lstat_value(stat: &libc::stat) -> PathLstat {
    PathLstat::new(
        kind(stat),
        stat.st_size,
        stat.st_mtime
            .wrapping_mul(1000)
            .wrapping_add(stat.st_mtime_nsec / 1_000_000),
        stat.st_ctime
            .wrapping_mul(1000)
            .wrapping_add(stat.st_ctime_nsec / 1_000_000),
        stat.st_ino as i64,
        (stat.st_mode & 0o777) as i32,
    )
}

fn io_result<T>(error: io::Error) -> Result<PathOperationResult<T>, RootedObservationError> {
    if matches!(
        error.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData
    ) || matches!(
        error.raw_os_error(),
        Some(libc::ESTALE | libc::EXDEV | libc::ELOOP)
    ) {
        return Err(RootedObservationError::RootIo(error));
    }
    Ok(if is_missing_error(&error) {
        PathOperationResult::Missing
    } else {
        PathOperationResult::Error(path_io_error(&error))
    })
}

fn wrong<T>(expected: PathNodeKind, actual: PathNodeKind) -> PathOperationResult<T> {
    PathOperationResult::Error(PathObservationError::WrongKind { expected, actual })
}

fn framed_io_result<T>(error: io::Error) -> Result<PathOperationResult<T>, RootedObservationError> {
    // Missing is an ordinary fact only at the initial lstat. Disappearance or
    // replacement after a correctly typed frame is an unstable native capture.
    if is_missing_error(&error) || error.kind() == io::ErrorKind::IsADirectory {
        return Err(RootedObservationError::Unstable);
    }
    io_result(error)
}

#[allow(clippy::too_many_arguments)]
fn observe_one(
    root: &RootIo<'_>,
    path: &Path,
    operation: PathObservationOperation,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    retain_payload: &mut impl FnMut(SourceBufferReservation) -> Result<(), RootedObservationError>,
    file_payload: Option<&mut Option<SourceBufferReservation>>,
    lane: &'static str,
) -> Result<PathObservationResult, RootedObservationError> {
    let stat = root.lstat(path);
    check(scope, active)?;
    macro_rules! with_stat {
        ($variant:ident, $expected:expr, $body:expr) => {{
            let value = match stat {
                Err(error) => io_result(error)?,
                Ok(before) if kind(&before) != $expected => wrong($expected, kind(&before)),
                Ok(before) => ($body)(before)?,
            };
            PathObservationResult::$variant(value)
        }};
    }
    Ok(match operation {
        PathObservationOperation::Lstat => PathObservationResult::Lstat(match stat {
            Ok(stat) => PathOperationResult::Present(lstat_value(&stat)),
            Err(error) => io_result(error)?,
        }),
        PathObservationOperation::ReadLink => {
            with_stat!(ReadLink, PathNodeKind::Symlink, |before| read_link(
                root,
                path,
                &before,
                scope,
                active,
                retain_payload
            ))
        }
        PathObservationOperation::DirectoryEntries => {
            with_stat!(DirectoryEntries, PathNodeKind::Directory, |before| {
                directory(root, path, &before, scope, active, retain_payload)
            })
        }
        PathObservationOperation::FileBytes => {
            with_stat!(FileBytes, PathNodeKind::RegularFile, |before| file_bytes(
                root,
                path,
                &before,
                scope,
                active,
                lane,
                file_payload
            ))
        }
        PathObservationOperation::FileDigest => {
            with_stat!(FileDigest, PathNodeKind::RegularFile, |before| digest(
                root, path, &before, scope, active, lane
            ))
        }
        _ => unreachable!("the complete batch was validated before IO"),
    })
}

fn read_link(
    root: &RootIo<'_>,
    path: &Path,
    before: &libc::stat,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    retain_payload: &mut impl FnMut(SourceBufferReservation) -> Result<(), RootedObservationError>,
) -> Result<PathOperationResult<Arc<PathBuf>>, RootedObservationError> {
    let _scratch = reserve(
        scope,
        PATH_LIMIT + 1,
        SourceBufferSite::RootedObservationLinkIo,
    )?;
    let mut scratch = [0u8; PATH_LIMIT + 1];
    let bytes = match root.read_link(path, &mut scratch) {
        Ok(bytes) => bytes,
        Err(error) => {
            check(scope, active)?;
            return framed_io_result(error);
        }
    };
    check(scope, active)?;
    retain_payload(reserve(
        scope,
        add(
            bytes.len(),
            std::mem::size_of::<PathBuf>() + 2 * std::mem::size_of::<usize>(),
        )?,
        SourceBufferSite::RootedObservationLink,
    )?)?;
    let target = Arc::new(PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec())));
    if !unchanged(
        before,
        &root.lstat(path).map_err(RootedObservationError::RootIo)?,
    ) {
        return Err(RootedObservationError::Unstable);
    }
    check(scope, active)?;
    Ok(PathOperationResult::Present(target))
}

fn directory(
    root: &RootIo<'_>,
    path: &Path,
    before: &libc::stat,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    retain_payload: &mut impl FnMut(SourceBufferReservation) -> Result<(), RootedObservationError>,
) -> Result<PathOperationResult<PathDirectoryEntries>, RootedObservationError> {
    let scratch = reserve(
        scope,
        DIRECTORY_READ_BUFFER_BYTES,
        SourceBufferSite::RootedObservationDirectoryIo,
    )?;
    let running = || active() && scope.check().is_ok();
    let mut count = 0usize;
    let mut names = 0usize;
    let mut overflow = false;
    let first = root.read_directory(path, &running, |name, _| {
        count = count.checked_add(1).unwrap_or(usize::MAX);
        names = names
            .checked_add(name.as_bytes().len())
            .unwrap_or(usize::MAX);
        if count > MAX_DIRECTORY_ENTRIES || names > MAX_DIRECTORY_NAMES {
            overflow = true;
            return Err(io::Error::other("rooted directory capture bound"));
        }
        Ok(())
    });
    check(scope, active)?;
    if overflow {
        return Err(RootedObservationError::Bound);
    }
    if let Err(error) = first {
        return framed_io_result(error);
    }
    // Capture one table and one copy of the names under the directory slab.
    // This credit moves from the Vec storage to the published slice.
    let bytes = add(array::<PathDirectoryEntry>(count)?, names)?;
    retain_payload(reserve(
        scope,
        bytes,
        SourceBufferSite::RootedObservationDirectory,
    )?)?;
    let mut entries = vector(count)?;
    let mut seen_names = 0usize;
    let mut changed = false;
    let second = root.read_directory(path, &running, |name, stat| {
        let length = name.as_bytes().len();
        if entries.len() >= count || length > names.saturating_sub(seen_names) {
            changed = true;
            return Err(io::Error::other("rooted directory changed between passes"));
        }
        seen_names += length;
        let name = PathDirectoryName::new(std::ffi::OsString::from_vec(name.as_bytes().to_vec()))
            .map_err(|_| io::Error::other("invalid rooted directory name"))?;
        let entry_kind = match kind(stat) {
            PathNodeKind::RegularFile => PathDirectoryEntryKind::File,
            PathNodeKind::Directory => PathDirectoryEntryKind::Directory,
            PathNodeKind::Symlink => PathDirectoryEntryKind::Symlink,
            PathNodeKind::SpecialFile => PathDirectoryEntryKind::Unknown,
        };
        entries.push(PathDirectoryEntry::new(name, entry_kind));
        Ok(())
    });
    drop(scratch);
    check(scope, active)?;
    if changed {
        return Err(RootedObservationError::Unstable);
    }
    if let Err(error) = second {
        return framed_io_result(error);
    }
    if entries.len() != count
        || seen_names != names
        || !unchanged(
            before,
            &root.lstat(path).map_err(RootedObservationError::RootIo)?,
        )
    {
        return Err(RootedObservationError::Unstable);
    }
    // Collection, stable sorting and Arc transfer can use additional entry
    // tables after enumeration. Names move between the tables.
    let _conversion = if count != 0 {
        let bytes = array::<PathDirectoryEntry>(count)?
            .checked_mul(3)
            .ok_or(RootedObservationError::Bound)?;
        Some(reserve(
            scope,
            bytes,
            SourceBufferSite::RootedObservationDirectory,
        )?)
    } else {
        None
    };
    Ok(PathOperationResult::Present(PathDirectoryEntries::new(
        entries,
    )))
}

fn metadata_matches(stat: &libc::stat, metadata: &std::fs::Metadata) -> bool {
    stat.st_dev == metadata.dev()
        && stat.st_ino == metadata.ino()
        && stat.st_mode == metadata.mode()
        && stat.st_nlink == metadata.nlink()
        && stat.st_size >= 0
        && stat.st_size as u64 == metadata.size()
        && stat.st_mtime == metadata.mtime()
        && stat.st_mtime_nsec == metadata.mtime_nsec()
        && stat.st_ctime == metadata.ctime()
        && stat.st_ctime_nsec == metadata.ctime_nsec()
}

fn file_bytes(
    root: &RootIo<'_>,
    path: &Path,
    before: &libc::stat,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    lane: &'static str,
    file_payload: Option<&mut Option<SourceBufferReservation>>,
) -> Result<PathOperationResult<Arc<[u8]>>, RootedObservationError> {
    root.admit_file_size(u64::try_from(before.st_size).map_err(|_| RootedObservationError::Bound)?)
        .map_err(RootedObservationError::RootIo)?;
    let input = match root.open_read_regular(path) {
        Ok(file) => file,
        Err(error) => {
            check(scope, active)?;
            return framed_io_result(error);
        }
    };
    check(scope, active)?;
    let expected = input.metadata().map_err(RootedObservationError::RootIo)?;
    if !metadata_matches(before, &expected) {
        return Err(RootedObservationError::Unstable);
    }
    let bytes =
        match read_open_regular_file_after_attempt(scope, input, &expected, lane, file_payload) {
            Ok(bytes) => bytes,
            Err(crate::runtime::dice::source_service::RegularFileError::Scope(error)) => {
                return Err(error.into());
            }
            Err(crate::runtime::dice::source_service::RegularFileError::Io { error, .. }) => {
                check(scope, active)?;
                return framed_io_result(error);
            }
            Err(_) => return Err(RootedObservationError::Unstable),
        };
    check(scope, active)?;
    if !unchanged(
        before,
        &root.lstat(path).map_err(RootedObservationError::RootIo)?,
    ) {
        return Err(RootedObservationError::Unstable);
    }
    Ok(PathOperationResult::Present(bytes))
}

fn digest(
    root: &RootIo<'_>,
    path: &Path,
    before: &libc::stat,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    lane: &'static str,
) -> Result<PathOperationResult<FileContentDigest>, RootedObservationError> {
    let mut charge_error = None;
    let mut read_bytes = 0u64;
    let running = || active() && scope.check().is_ok();
    let read = with_file_read_buffer(scope, |buffer| {
        root.read_file_with_buffer(path, &running, buffer, |chunk| {
            read_bytes = read_bytes.saturating_add(chunk.len() as u64);
            scope
                .charge_decoded_at(
                    chunk.len() as u64,
                    lane,
                    "fallback-file-digest",
                    before.st_size as u64,
                    read_bytes,
                )
                .map_err(|error| {
                    charge_error = Some(error);
                    io::Error::other("rooted digest cumulative source limit")
                })
        })
    })?;
    if let Some(error) = charge_error {
        return Err(error.into());
    }
    check(scope, active)?;
    let captured = match read {
        Ok(captured) => captured,
        Err(error) => return framed_io_result(error),
    };
    if !unchanged(before, &captured.metadata) {
        return Err(RootedObservationError::Unstable);
    }
    let digest = FileContentDigest::new(captured.digest, captured.metadata.st_size as u64)
        .ok_or(RootedObservationError::Bound)?;
    Ok(PathOperationResult::Present(digest))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod resolution_tests;

#[cfg(test)]
mod owned_tests;

#[cfg(test)]
#[test]
fn rooted_compare_admits_one_payload_and_preserves_later_refusal() {
    use std::fs;
    use std::os::unix::fs::symlink;

    use crate::runtime::dice::source_service::SourceServiceLimits;

    let fixture = tempfile::tempdir().unwrap();
    fs::write(fixture.path().join("a"), b"original").unwrap();
    fs::write(fixture.path().join("b"), b"second").unwrap();
    let descriptor = File::open(fixture.path()).unwrap();
    let root = RootIo::new(&descriptor, tests::limits()).unwrap();
    let anchor = tests::anchor(fixture.path(), 19);
    let first = tests::demand(&anchor, "a", PathObservationOperation::FileBytes);
    let second = tests::demand(&anchor, "b", PathObservationOperation::FileDigest);
    let demands = [first.clone(), second];
    let normal = tests::scope(SourceServiceLimits::default());
    let compare = |scope: &Arc<SourceServiceScope>,
                   demands: &[PathObservationDemand],
                   certificate: &PathObservationEpoch| {
        compare_sorted_batch(
            &root,
            &anchor,
            demands,
            scope,
            &|| true,
            None,
            None,
            certificate,
            "rooted-compare-test",
        )
    };
    let full = observe_rooted(&root, &anchor, &demands, &normal, &|| true).unwrap();
    assert!(compare(&normal, &demands, &full).unwrap());
    let partial = observe_rooted(&root, &anchor, &[first], &normal, &|| true).unwrap();
    assert!(matches!(
        compare(&normal, &demands, &partial),
        Err(RootedObservationError::UnauthorizedDemand(1))
    ));
    fs::write(fixture.path().join("a"), b"modified").unwrap();
    assert!(!compare(&normal, &demands, &full).unwrap());
    let short = tests::scope(SourceServiceLimits {
        source_attempts: 1,
        ..SourceServiceLimits::default()
    });
    assert!(matches!(
        compare(&short, &demands, &full),
        Err(RootedObservationError::SourceService(
            SourceServiceError::Limit(SourceCounter::SourceAttempts)
        ))
    ));
    assert_eq!(short.snapshot().live_buffer_bytes, 0);

    let target = "t".repeat(512);
    let links: Vec<_> = (0..32)
        .map(|index| {
            let name = format!("link-{index:02}");
            symlink(&target, fixture.path().join(&name)).unwrap();
            tests::demand(&anchor, &name, PathObservationOperation::ReadLink)
        })
        .collect();
    let certificate = observe_rooted(&root, &anchor, &links, &normal, &|| true).unwrap();
    let bytes = NATIVE_CONTROL_CREDIT
        + std::mem::size_of::<PathObservationResult>()
        + 2 * std::mem::size_of::<Option<SourceBufferReservation>>()
        + 4 * std::mem::size_of::<usize>()
        + PATH_LIMIT
        + 1
        + target.len()
        + std::mem::size_of::<PathBuf>()
        + 2 * std::mem::size_of::<usize>();
    let exact = tests::scope(SourceServiceLimits {
        live_buffer_bytes: bytes,
        ..SourceServiceLimits::default()
    });
    assert!(compare(&exact, &links, &certificate).unwrap());
    assert_eq!(exact.snapshot().live_buffer_bytes, 0);
    assert!(observe_rooted(&root, &anchor, &links, &exact, &|| true).is_err());
    let short = tests::scope(SourceServiceLimits {
        live_buffer_bytes: bytes - 1,
        ..SourceServiceLimits::default()
    });
    assert!(compare(&short, &links, &certificate).is_err());
    assert_eq!(short.snapshot().live_buffer_bytes, 0);
}
