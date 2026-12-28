//! Closed actual archive acquisition→rooted extraction handoff. The existing
//! admitted Host/HTTP source policy is unchanged; source acquisition is not newly
//! confined. Workspace mutation uses only the selected RootIo descriptor route.
//! Kernel sealing closes the compressed capture before rooted extraction.

use std::cell::Cell;
use std::fs::Metadata;

use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_bzlmod_v2::RepositoryWorkspaceResult;

use super::compressed_capture::CompressedCapture;
use super::compressed_capture::SealedCompressedInput;
use super::progress::command::ArchiveWriteOrigin;
use super::*;
use crate::runtime::ArchiveDistdirPolicy;
#[cfg(all(test, feature = "native-probe-observer"))]
use crate::runtime::probe_observer::capture;
#[cfg(all(test, feature = "native-probe-observer"))]
use crate::runtime::probe_observer::workspace_progress::Stage;
use crate::runtime::repository_archive_http::CAPTURE_LIMIT;
use crate::runtime::repository_archive_http::verify_scoped_archive;
use crate::runtime::repository_generated_archive::DECODE_CONTROL;

#[path = "repository_workspace_archive_replay.rs"]
mod replay;
pub(in crate::runtime) use replay::ArchiveReplay;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) use replay::ReplayHistorySnapshot;

#[cfg(all(
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) fn xz_archive_retained_sample(
    request: &RepositoryWorkspaceRequest,
    resources: &Arc<RepositoryRootResources>,
    scope: &SourceServiceScope,
) -> Option<usize> {
    let bank = scope.bootstrap_graph_archive_bank()?;
    let RepositoryWorkspaceOperation::Archive(archive) = request.operation() else {
        return None;
    };
    (Arc::ptr_eq(bank, resources)
        && archive.format() == slug_bzlmod_v2::GeneratedRepositoryArchiveFormat::TarXz
        && archive.expected_sha256().is_some())
        .then(|| bank.retained_descriptor_budget().used_bytes())
}

const CAPTURE_BYTES: u64 = CAPTURE_LIMIT;
const CHUNK_BYTES: usize = 64 * 1024;
const MAX_URLS: usize = 8;
const MAX_URL_BYTES: usize = 2048;
// Conservative acquisition pathname and SHA/stat/syscall scratch.
// Source-scope transport buffers/codec banks remain separately admitted.
const CAPTURE_SCRATCH: usize = CHUNK_BYTES + 2 * 4096 + 4 * std::mem::size_of::<Metadata>() + 1024;

/// Actual rooted regular-file opens on one exact, exclusively owned predecessor.
/// The archive producer returns this only after the complete mutation succeeds.
pub(super) struct ArchiveWriteReceipt {
    origin: ArchiveWriteOrigin,
    opened: Vec<Cell<u64>>,
    emissions: Option<archive_emission::ArchiveEmissions>,
    // Release the bitmap and receipt coverage after their owners retire.
    _credit: resources::ResourceCredit,
}

impl ArchiveWriteReceipt {
    pub(super) fn new(
        origin: ArchiveWriteOrigin,
        emissions: Option<archive_emission::ArchiveEmissions>,
        resources: &Arc<RepositoryRootResources>,
    ) -> Option<Self> {
        let entries = origin.entry_count();
        if entries > snapshot::ARCHIVE_ENTRY_LIMIT {
            return None;
        }
        let words = entries.div_ceil(u64::BITS as usize);
        let bytes = words
            .checked_mul(std::mem::size_of::<Cell<u64>>())?
            .checked_add(std::mem::size_of::<Self>() + 64)?;
        // No replay decoder lives here. Failure to obtain this optional
        // proof leaves capture to verify the actual rooted contents.
        let credit = resources.reserve_optional(bytes, 0, 0).ok()?;
        let mut opened = Vec::new();
        opened.try_reserve_exact(words).ok()?;
        if opened.capacity() > words {
            return None;
        }
        opened.resize_with(words, Cell::default);
        Some(Self {
            origin,
            opened,
            emissions,
            _credit: credit,
        })
    }

    fn record_open(&self, path: &str) {
        if let Some(index) = self.origin.prior_index(path) {
            let bits = u64::BITS as usize;
            let word = &self.opened[index / bits];
            word.set(word.get() | (1 << (index % bits)));
        }
    }

    pub(super) fn emissions(&self) -> Option<&archive_emission::ArchiveEmissions> {
        self.emissions.as_ref()
    }

    pub(super) fn origin(&self) -> &ArchiveWriteOrigin {
        &self.origin
    }

    pub(super) fn untouched(&self, index: usize) -> bool {
        let bits = u64::BITS as usize;
        self.opened
            .get(index / bits)
            .is_some_and(|word| word.get() & (1 << (index % bits)) == 0)
    }
}

impl crate::runtime::repository_generated_archive::RootedArchiveWrites for ArchiveWriteReceipt {
    fn opened(&self, path: &str) {
        self.record_open(path);
    }

    fn completed(&self, path: &str, file: &File) {
        if let Some(emissions) = self.emissions() {
            emissions.record(path, file);
        }
    }
}

/// A current complete source proof attached to either its sealed compressed
/// capture or the already verified conversion of those exact bytes.
pub(super) struct VerifiedWorkspaceArchiveCapture<'request> {
    capture: ArchiveInput,
    request: &'request RepositoryWorkspaceRequest,
    resources: Arc<RepositoryRootResources>,
    scope: Arc<SourceServiceScope>,
}

enum ArchiveInput {
    Compressed(CompressedCapture),
    Replayed {
        digest: [u8; 32],
        tar: Arc<replay::StoredDecodedTar>,
        watched: bool,
        decode_credit: resources::ResourceCredit,
        read: replay::ReplayReadAdmission,
    },
}

impl ArchiveInput {
    fn digest(&self) -> [u8; 32] {
        match self {
            Self::Compressed(capture) => capture.digest(),
            Self::Replayed { digest, .. } => *digest,
        }
    }

    #[cfg(test)]
    fn verified_file(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<&File, PhysicalRootError> {
        match self {
            Self::Compressed(capture) => capture.verified_file(scope, active),
            Self::Replayed { .. } => Err(PhysicalRootError::UnsupportedOperation),
        }
    }
}
impl std::fmt::Debug for VerifiedWorkspaceArchiveCapture<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifiedWorkspaceArchiveCapture")
            .field("index", &self.request.index())
            .finish_non_exhaustive()
    }
}

fn checked_archive(
    request: &RepositoryWorkspaceRequest,
) -> Result<&GeneratedRepositoryArchiveEffect, PhysicalRootError> {
    let RepositoryWorkspaceOperation::Archive(archive) = request.operation() else {
        return Err(PhysicalRootError::UnsupportedOperation);
    };
    if archive.urls().is_empty()
        || archive.urls().len() > MAX_URLS
        || archive.urls().iter().any(|url| url.len() > MAX_URL_BYTES)
    {
        return Err(PhysicalRootError::Resource);
    }
    Ok(archive)
}

/// Confirm the present ordered source through EOF without retaining a copy.
/// A retained representation proves the transform, never current authorization.
fn verify_pinned_input(
    archive: &GeneratedRepositoryArchiveEffect,
    digest: [u8; 32],
    runtime: &tokio::runtime::Runtime,
    distdirs: &ArchiveDistdirPolicy,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(), PhysicalRootError> {
    if archive.expected_sha256() != Some(digest) {
        return Err(PhysicalRootError::Reservation);
    }
    if let Err(error) = verify_scoped_archive(
        archive.urls(),
        digest,
        "generated archive",
        runtime,
        active,
        scope,
        distdirs,
    ) {
        check(scope, active)?;
        return Err(PhysicalRootError::Mutation(error));
    }
    check(scope, active)
}

pub(super) fn first_pinned_archive(
    request: &RepositoryWorkspaceRequest,
) -> Result<&GeneratedRepositoryArchiveEffect, PhysicalRootError> {
    let archive = checked_archive(request)?;
    let prior = request.predecessor();
    if request.index() != 0
        || prior.mode() != RepositoryWorkspaceMode::Archive
        || prior.entries().len() != 1
        || !prior.source_bindings().is_empty()
        || !prior.entry("").is_some_and(|root| {
            root.mode() == 0o755 && matches!(root.node(), RepositoryWorkspaceNode::Directory)
        })
        || archive.expected_sha256().is_none()
    {
        return Err(PhysicalRootError::Reservation);
    }
    Ok(archive)
}

/// A verified first Archive carried through initialization of an empty lower.
/// The replay pin and reader permit remain valid while decode scratch is idle.
#[repr(transparent)]
pub(super) struct FirstArchiveCapture<'request>(VerifiedWorkspaceArchiveCapture<'request>);

/// Result of writing a complete first Archive into a verified empty root.
/// The physical owner must still seal the backing before authorizing reuse.
pub(super) struct FirstArchiveProjection {
    input: archive_emission::PinnedArchiveInput,
    outcome: ArchiveProjectionOutcome,
    command_lease: u64,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    _credit: resources::ResourceCredit,
}

/// The native lower setup owns this provisional recording until reap and
/// attestation. On any refusal the writer drops without publishing its stream.
pub(super) struct PendingArchiveProjection<'replay> {
    projection: FirstArchiveProjection,
    recording: Option<replay::Writer<'replay>>,
}

impl PendingArchiveProjection<'_> {
    pub(super) fn finish(self) -> FirstArchiveProjection {
        if let Some(writer) = self.recording {
            writer.publish(self.projection.outcome.sha256);
        }
        self.projection
    }
}

#[derive(Clone, Copy)]
pub(super) struct ArchiveProjectionOutcome {
    pub(super) sha256: [u8; 32],
    pub(super) decoded_bytes: u64,
}

impl FirstArchiveProjection {
    pub(super) fn outcome(&self) -> ArchiveProjectionOutcome {
        self.outcome
    }

    pub(super) fn verify_current(
        &self,
        request: &RepositoryWorkspaceRequest,
        runtime: &tokio::runtime::Runtime,
        distdirs: &ArchiveDistdirPolicy,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<bool, PhysicalRootError> {
        if !Arc::ptr_eq(&self.scope, scope) {
            return Err(PhysicalRootError::SourceService(
                SourceServiceError::ForeignScope,
            ));
        }
        check(scope, active)?;
        let archive = first_pinned_archive(request)?;
        if request.reservation().workspace() != scope.workspace()
            || request.reservation().lease() != self.command_lease
        {
            return Err(PhysicalRootError::Reservation);
        }
        let digest = archive
            .expected_sha256()
            .ok_or(PhysicalRootError::Reservation)?;
        if !self.input.matches(archive, digest) {
            return Ok(false);
        }
        let _transport = self.resources.reserve(CAPTURE_SCRATCH, 8, 0)?;
        verify_pinned_input(archive, digest, runtime, distdirs, scope, active)?;
        Ok(true)
    }
}

impl<'request> VerifiedWorkspaceArchiveCapture<'request> {
    /// Incoming request owners are producer-credited and stay borrowed. The
    /// Archive intent—not a tool/source/caller profile—selects capture semantics.
    pub(super) fn capture(
        request: &'request RepositoryWorkspaceRequest,
        resources: &Arc<RepositoryRootResources>,
        runtime: &tokio::runtime::Runtime,
        distdirs: &ArchiveDistdirPolicy,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        #[cfg(all(test, feature = "native-probe-observer"))]
        let observer = capture();
        #[cfg(all(test, feature = "native-probe-observer"))]
        let span = |stage| {
            observer
                .as_ref()
                .and_then(|observer| observer.workspace_progress_span(stage))
        };
        #[cfg(all(test, feature = "native-probe-observer"))]
        let capture_span = span(Stage::ArchiveCapture);
        check(scope, active)?;
        let archive = checked_archive(request)?;
        // Eight conservative acquisition slots include capture/source/control
        // peaks. The 128 MiB compressed file is charged to the backing bank.
        let capture_bytes = add(std::mem::size_of::<Self>(), CAPTURE_SCRATCH)?;
        let mut credit = resources.reserve(capture_bytes, 8, 0)?;

        if let Some(digest) = archive.expected_sha256()
            && let Some((tar, watched)) =
                replay_for(resources, archive).and_then(|owner| owner.get(&digest))
            && let Ok(decode) = resources.reserve_optional(
                add(
                    add(IO_SCRATCH, DECODE_CONTROL)?,
                    std::mem::size_of::<Self>(),
                )?,
                4,
                0,
            )
        {
            #[cfg(all(test, feature = "native-probe-observer"))]
            let verification = span(Stage::ArchiveVerifyCapture);
            verify_pinned_input(archive, digest, runtime, distdirs, scope, active)?;
            #[cfg(all(test, feature = "native-probe-observer"))]
            if let Some(verification) = verification {
                verification.finish();
            }
            // Verify-only returned without an open acquisition descriptor
            // or scratch. The decode credit covers the replay owner itself.
            drop(credit);
            if let Ok(read) = tar.admit_reader(resources, scope) {
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let Some(capture_span) = capture_span {
                    capture_span.finish();
                }
                return Ok(Self {
                    capture: ArchiveInput::Replayed {
                        digest,
                        tar,
                        watched,
                        decode_credit: decode,
                        read,
                    },
                    request,
                    resources: resources.clone(),
                    scope: scope.clone(),
                });
            }
            // Failed optional admission leaves no reader. Retire its decode
            // credit and pin before the ordinary capture admits fresh I/O.
            drop((decode, tar));
            check(scope, active)?;
            credit = resources.reserve(capture_bytes, 8, 0)?;
        }
        let storage_credit = resources.reserve(0, 0, CAPTURE_BYTES)?;
        let captured = {
            #[cfg(all(test, feature = "native-probe-observer"))]
            let acquisition = span(Stage::ArchiveAcquire);
            let captured = SealedCompressedInput::acquire(
                archive.urls(),
                archive.expected_sha256(),
                "generated archive",
                runtime,
                active,
                scope,
                distdirs,
                #[cfg(all(test, feature = "native-probe-observer"))]
                observer.as_deref(),
            );
            #[cfg(all(test, feature = "native-probe-observer"))]
            if let Some(acquisition) = acquisition
                && captured.is_ok()
            {
                acquisition.finish();
            }
            captured
        };
        let capture = match captured {
            Ok(capture) => capture,
            Err(error @ PhysicalRootError::Mutation(_)) => {
                check(scope, active)?;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        // The acquisition scratch is gone. The sealed descriptor remains
        // charged, and later frame checks and extraction own separate scratch.
        let capture = capture
            .into_capture(active, credit, storage_credit)?
            .retain_control_bytes(std::mem::size_of::<Self>())?;
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(capture_span) = capture_span {
            capture_span.finish();
        }
        Ok(Self {
            capture: ArchiveInput::Compressed(capture),
            request,
            resources: resources.clone(),
            scope: scope.clone(),
        })
    }

    pub(super) fn extract(
        self,
        builder: &RepositoryPhysicalRootBuilder,
        aggregate_decoded: &mut u64,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        write_origin: Option<ArchiveWriteOrigin>,
        accepted: Option<&AcceptedBodyComparison<'_>>,
    ) -> Result<(RepositoryWorkspaceResult, Option<ArchiveWriteReceipt>), PhysicalRootError> {
        self.check_scope(scope, active)?;
        if self.request.reservation().as_ref() != builder.reservation.as_ref() {
            return Err(PhysicalRootError::Reservation);
        }
        if !Arc::ptr_eq(&self.resources, &builder.resources) {
            return Err(PhysicalRootError::Resource);
        }
        let _decode = self.reserve_decode()?;
        builder.check_writable_backing()?;
        let receipt = if let Some(origin) = write_origin {
            if !origin.is_for_request(self.request)
                || !origin.matches(builder, self.request.predecessor(), scope)
            {
                return Err(PhysicalRootError::Reservation);
            }
            let emissions = accepted.and_then(|accepted| {
                accepted.archive_emissions(self.archive(), self.capture.digest())
            });
            ArchiveWriteReceipt::new(origin, emissions, &self.resources)
        } else {
            None
        };
        let io = RootIo::new(&builder.file, io_limits(builder.mode, &builder.reservation))?;
        let archive_replay = self.replay_owner();
        let (result, writer) = self.extract_at(
            &io,
            aggregate_decoded,
            scope,
            active,
            receipt.as_ref().map(|receipt| {
                receipt as &dyn crate::runtime::repository_generated_archive::RootedArchiveWrites
            }),
            archive_replay.as_deref(),
        )?;
        builder.check_writable_backing()?;
        self.check_scope(scope, active)?;
        let digest = self.capture.digest();
        drop(self.capture);
        check(scope, active)?;
        if let Some(writer) = writer {
            writer.publish(digest);
        }
        Ok((result, receipt))
    }

    fn reserve_decode_scratch(&self) -> Result<resources::ResourceCredit, PhysicalRootError> {
        self.resources
            .reserve(add(IO_SCRATCH, DECODE_CONTROL)?, 4, 0)
            .map_err(|error| {
                error.at_workspace_allocation(&self.scope, WorkspaceAllocationPhase::ArchiveDecode)
            })
    }

    fn reserve_decode(&self) -> Result<Option<resources::ResourceCredit>, PhysicalRootError> {
        match &self.capture {
            ArchiveInput::Compressed(_) => self.reserve_decode_scratch().map(Some),
            ArchiveInput::Replayed { .. } => Ok(None),
        }
    }

    pub(super) fn for_first_projection(
        mut self,
    ) -> Result<FirstArchiveCapture<'request>, PhysicalRootError> {
        first_pinned_archive(self.request)?;
        if let ArchiveInput::Replayed { decode_credit, .. } = &mut self.capture {
            // This verified input carries no live TAR parser destinations or
            // decode FDs. Its exact replay pin and separately paid reader
            // permit survive while the native initializer prepares a root.
            decode_credit.shrink_retained_to(std::mem::size_of::<Self>())?;
            decode_credit.retain_descriptor_slots(0)?;
        }
        Ok(FirstArchiveCapture(self))
    }

    pub(super) fn replay_owner(&self) -> Option<Arc<ArchiveReplay>> {
        replay_for(&self.resources, self.archive())
    }

    fn archive(&self) -> &GeneratedRepositoryArchiveEffect {
        match self.request.operation() {
            RepositoryWorkspaceOperation::Archive(archive) => archive,
            _ => unreachable!("only Archive producer constructs this owner"),
        }
    }
    fn check_scope(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        if !Arc::ptr_eq(&self.scope, scope) {
            return Err(PhysicalRootError::SourceService(
                SourceServiceError::ForeignScope,
            ));
        }
        check(scope, active)
    }
    fn extract_at<'replay>(
        &self,
        root: &RootIo<'_>,
        aggregate_decoded: &mut u64,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        writes: Option<&dyn crate::runtime::repository_generated_archive::RootedArchiveWrites>,
        replay: Option<&'replay ArchiveReplay>,
    ) -> Result<(RepositoryWorkspaceResult, Option<replay::Writer<'replay>>), PhysicalRootError>
    {
        #[cfg(all(test, feature = "native-probe-observer"))]
        let observer = capture();
        #[cfg(all(test, feature = "native-probe-observer"))]
        let extract_span = observer
            .as_ref()
            .and_then(|observer| observer.workspace_progress_span(Stage::ArchiveExtract));
        self.check_scope(scope, active)?;
        if replay.is_some_and(|owner| !owner.belongs_to(&self.resources)) {
            return Err(PhysicalRootError::Resource);
        }
        use crate::runtime::repository_generated_archive as generated;
        let late_hit;
        let (file, tar, compressed_bytes) = match &self.capture {
            ArchiveInput::Compressed(capture) => {
                let file = capture.verified_file(scope, active)?;
                let replayed = replay.and_then(|owner| owner.get(&capture.digest()));
                let already_parked = replayed.is_some();
                late_hit = replayed.and_then(|(tar, watched)| {
                    let admission = tar.admit_reader(&self.resources, scope).ok()?;
                    Some((tar, watched, admission))
                });
                let admitted = late_hit
                    .as_ref()
                    .map(|(tar, watched, admission)| (tar.as_ref(), *watched, admission));
                let input = if self.archive().expected_sha256() == Some(capture.digest()) {
                    generated::GeneratedArchiveCapture::pinned(
                        file,
                        #[cfg(all(
                            target_os = "linux",
                            target_arch = "x86_64",
                            target_pointer_width = "64"
                        ))]
                        capture.len(),
                    )
                } else {
                    file.into()
                };
                (Some(input), admitted, (!already_parked).then(|| capture.len()))
            }
            ArchiveInput::Replayed {
                tar, watched, read, ..
            } => (None, Some((tar.as_ref(), *watched, read)), None),
        };
        let digest = self.capture.digest();
        let watched_hit = tar.is_some_and(|(_, watched, _)| watched);
        let running = || active() && scope.check().is_ok();
        let mut writer = None;
        #[cfg(all(
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let mut before_extract = None;
        let result = if let Some((tar, _, admission)) = tar {
            generated::extract_replayed_archive_at(
                tar.reader(admission)?,
                root,
                self.archive().strip_prefix(),
                &running,
                aggregate_decoded,
                Some(scope),
                writes,
                admission.parser(),
            )
        } else {
            writer = replay
                .zip(compressed_bytes)
                .and_then(|(owner, compressed_bytes)| {
                    let observed = scope.installed_cquery_progress().map(|_| digest);
                    owner.record(compressed_bytes, observed)
                });
            let recording = writer.is_some();
            let mut record = |bytes: &[u8]| {
                if let Some(writer) = &mut writer {
                    writer.record(bytes);
                }
            };
            #[cfg(all(
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            {
                before_extract = xz_archive_retained_sample(self.request, &self.resources, scope);
            }
            generated::extract_generated_archive_at(
                file.expect("the decoder requires a verified compressed capture"),
                root,
                self.archive().strip_prefix(),
                self.archive().format(),
                &running,
                aggregate_decoded,
                Some(scope),
                writes,
                recording.then_some(&mut record as &mut dyn FnMut(&[u8])),
            )
        };
        result.map_err(|error| {
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            let xz_library_retained = error.xz_library_retained;
            let error = PhysicalRootError::Mutation(error).with_source_cause(scope);
            // The decoder reports only its own first-error claim. Preserve
            // the final selected cause if the operation returns another error.
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            if let PhysicalRootError::SourceService(cause) = &error
                && xz_library_retained == Some(*cause)
                && scope.installed_cquery_progress().is_some()
                && let ArchiveInput::Compressed(capture) = &self.capture
            {
                let replay_history = replay.map_or(ReplayHistorySnapshot::Unavailable, |owner| {
                    owner.history_snapshot(digest)
                });
                let replay = match (replay.is_some(), compressed_bytes, writer.is_some()) {
                    (false, _, _) => "unavailable",
                    (true, None, _) => "parked_reader_refused",
                    (true, Some(_), false) => "miss",
                    (true, Some(_), true) => "miss_recording",
                };
                return PhysicalRootError::XzArchiveRetained(XzArchiveRetainedError {
                    error: *cause,
                    archive_sha256: digest,
                    ordinal: self.request.index(),
                    compressed_bytes: capture.len(),
                    replay,
                    replay_history,
                    bank_phases: before_extract.map(|bytes| {
                        Box::new(xz_retained_diagnostic::XzArchiveRetainedPhases::new(bytes))
                    }),
                });
            }
            error
        })?;
        self.check_scope(scope, active)?;
        if let ArchiveInput::Compressed(capture) = &self.capture {
            capture.verified_file(scope, active)?;
        }
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(extract_span) = extract_span {
            extract_span.finish();
        }
        if watched_hit && let Some(owner) = replay {
            owner.record_hit(digest);
        }
        Ok((RepositoryWorkspaceResult::Archive(digest), writer))
    }
}

impl FirstArchiveCapture<'_> {
    pub(super) fn seed_input(&self) -> ArchiveSeedInput {
        let capture = &self.0;
        let format = match &capture.capture {
            ArchiveInput::Compressed(_) => {
                ArchiveSeedFormat::Compressed(capture.archive().format())
            }
            ArchiveInput::Replayed { read, .. } => match read {
                replay::ReplayReadAdmission::Raw => ArchiveSeedFormat::ReplayRaw,
                replay::ReplayReadAdmission::Packed { .. } => {
                    ArchiveSeedFormat::ReplayPacked
                }
            },
        };
        ArchiveSeedInput {
            format,
            sha256: capture.capture.digest(),
            ordinal: capture.request.index(),
        }
    }

    pub(super) fn project_first_archive<'replay>(
        self,
        seed: &LayerSeedIo<'_>,
        replay: Option<&'replay ArchiveReplay>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<PendingArchiveProjection<'replay>, PhysicalRootError> {
        let Self(capture) = self;
        capture.check_scope(scope, active)?;
        if capture.request.reservation().workspace() != scope.workspace()
            || !seed.belongs_to(&capture.resources, scope)
            || seed.role != resources::SelectedLayerRole::ProjectedArchiveLower
        {
            return Err(PhysicalRootError::Reservation);
        }
        let archive = first_pinned_archive(capture.request)?;
        let digest = capture.capture.digest();
        let credit = capture.resources.reserve(
            add(
                std::mem::size_of::<FirstArchiveProjection>(),
                archive.strip_prefix().len(),
            )?,
            0,
            0,
        )?;
        let input = archive_emission::PinnedArchiveInput::new(archive, digest)
            .ok_or(PhysicalRootError::Reservation)?;
        // This seed owner already pays for the same root's verification and
        // write I/O. Prepay the additional decoder controls and preserve its
        // separate descriptor allowance before any rooted writes.
        let _decode = capture
            .resources
            .reserve(DECODE_CONTROL, 4, 0)
            .map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::ArchiveProjectionDecode,
                )
            })?;
        let io = RootIo::new(
            seed.root,
            io_limits(RepositoryWorkspaceMode::Archive, capture.request.reservation()),
        )?;
        seal::verify(&io, capture.request.predecessor(), scope, active)?;
        let mut decoded_bytes = 0;
        let (_, recording) =
            capture.extract_at(&io, &mut decoded_bytes, scope, active, None, replay)?;
        Ok(PendingArchiveProjection {
            projection: FirstArchiveProjection {
                input,
                outcome: ArchiveProjectionOutcome {
                    sha256: digest,
                    decoded_bytes,
                },
                command_lease: capture.request.reservation().lease(),
                scope: scope.clone(),
                resources: capture.resources.clone(),
                _credit: credit,
            },
            recording,
        })
    }
}

fn replay_for(
    resources: &Arc<RepositoryRootResources>,
    archive: &GeneratedRepositoryArchiveEffect,
) -> Option<Arc<ArchiveReplay>> {
    if archive.format() == slug_bzlmod_v2::GeneratedRepositoryArchiveFormat::TarXz
        && archive.expected_sha256().is_some()
    {
        return resources.archive_replay();
    }
    None
}

#[cfg(test)]
#[path = "repository_workspace_archive/tests.rs"]
mod tests;
