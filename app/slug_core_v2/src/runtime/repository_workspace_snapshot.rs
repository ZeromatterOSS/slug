//! Actual complete-tree capture for closed native progress. This child of the
//! physical-root owner borrows its authenticated FD; no native authority or
//! resource-bearing value enters DICE. All external writers must be quiescent.

use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use compact_str::CompactString;
use slug_bzlmod_v2::RepositoryWorkspaceEntry;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_bzlmod_v2::RepositoryWorkspaceResult;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;

use super::body_coverage::AcceptedBodyComparison;
use super::body_coverage::NativeBodyAdmission;
use super::body_coverage::NativeBodyCandidates;
use super::body_coverage::NativeBodyLedger;
use super::progress::command::ArchiveWriteOrigin;
use super::view_comparison::CommandComparisonWorkspace;
use super::view_comparison::WorkspaceDecoderCredit;
use super::view_comparison::WorkspaceDecoders;
use super::*;
use crate::runtime::repository_root_io::RootedFrame;
use crate::runtime::repository_root_io::RootedReadDrain;

#[path = "repository_workspace_snapshot/body_recovery.rs"]
pub(super) mod body_recovery;
#[path = "repository_workspace_snapshot/packed.rs"]
mod packed;

/// Borrowed through complete capture from one successful trusted operation.
/// A positive continuity claim still requires an actual framed read to EOF.
pub(super) struct SnapshotWriteProof<'a> {
    origin: &'a ArchiveWriteOrigin,
    footprint: WriteFootprint<'a>,
}

enum WriteFootprint<'a> {
    ReadOnly,
    Leaf(&'a str),
    Subtree(&'a str),
    Opened(&'a archive::ArchiveWriteReceipt),
}

impl<'a> SnapshotWriteProof<'a> {
    pub(super) fn archive(receipt: &'a archive::ArchiveWriteReceipt) -> Self {
        Self {
            origin: receipt.origin(),
            footprint: WriteFootprint::Opened(receipt),
        }
    }

    pub(super) fn filesystem(
        origin: &'a ArchiveWriteOrigin,
        request: &'a RepositoryWorkspaceRequest,
        result: &RepositoryWorkspaceResult,
    ) -> Option<Self> {
        use RepositoryWorkspaceOperation as Operation;
        use RepositoryWorkspaceResult as Effect;
        if !origin.is_for_request(request) {
            return None;
        }
        let footprint = match (request.operation(), result) {
            (
                Operation::File { path, .. }
                | Operation::Template { path, .. }
                | Operation::Symlink { path, .. },
                Effect::Unit,
            ) => WriteFootprint::Leaf(path.as_str()),
            (Operation::Delete(path), Effect::Delete(true)) => {
                WriteFootprint::Subtree(path.as_str())
            }
            (Operation::Read(_), Effect::Read(_))
            | (Operation::Exists(_), Effect::Exists(_))
            | (Operation::Delete(_), Effect::Delete(false)) => WriteFootprint::ReadOnly,
            _ => return None,
        };
        Some(Self { origin, footprint })
    }

    fn untouched(&self, index: usize, path: &str) -> bool {
        match self.footprint {
            WriteFootprint::ReadOnly => true,
            WriteFootprint::Leaf(touched) => path != touched,
            WriteFootprint::Subtree(touched) => {
                !touched.is_empty()
                    && path != touched
                    && !path
                        .strip_prefix(touched)
                        .is_some_and(|suffix| suffix.starts_with('/'))
            }
            WriteFootprint::Opened(receipt) => receipt.untouched(index),
        }
    }
}

/// Entries/bodies precede their credit on destruction. No uncredited owned
/// entries accessor exists; protocol completion prepays its successor first.
#[derive(Debug)]
pub(super) struct CapturedWorkspaceSnapshot<'prior> {
    entries: Vec<RepositoryWorkspaceEntry>,
    mode: RepositoryWorkspaceMode,
    prior: &'prior RepositoryWorkspaceState,
    resources: Arc<RepositoryRootResources>,
    scope: Arc<SourceServiceScope>,
    body_candidates: Option<NativeBodyCandidates>,
    credit: resources::ResourceCredit,
}

/// Native progress retains this owner; only its immutable transcript projects
/// into DICE. Parent progress may transfer these fields together after admission.
#[derive(Debug)]
pub(super) struct CreditedWorkspaceTranscript {
    pub(super) transcript: RepositoryWorkspaceTranscript,
    pub(super) dependencies: Option<Arc<NativeReadViewDependencies>>,
    pub(super) body_ledger: Option<Arc<NativeBodyLedger>>,
    pub(super) completion_scratch_bytes: usize,
    pub(super) credit: resources::ResourceCredit,
}
impl CreditedWorkspaceTranscript {
    pub(super) fn transcript(&self) -> &RepositoryWorkspaceTranscript {
        &self.transcript
    }
}
impl CapturedWorkspaceSnapshot<'_> {
    pub(super) fn entries(&self) -> &[RepositoryWorkspaceEntry] {
        &self.entries
    }
    pub(super) fn mode(&self) -> RepositoryWorkspaceMode {
        self.mode
    }

    pub(super) fn complete(
        self,
        transcript: &RepositoryWorkspaceTranscript,
        request: RepositoryWorkspaceRequest,
        result: RepositoryWorkspaceResult,
    ) -> Result<CreditedWorkspaceTranscript, PhysicalRootError> {
        self.complete_with_dependencies(transcript, request, result, None)
    }
    pub(super) fn complete_with_dependencies(
        self,
        transcript: &RepositoryWorkspaceTranscript,
        request: RepositoryWorkspaceRequest,
        result: RepositoryWorkspaceResult,
        dependencies: Option<Arc<NativeReadViewDependencies>>,
    ) -> Result<CreditedWorkspaceTranscript, PhysicalRootError> {
        self.complete_active(transcript, request, result, dependencies, &|| true)
    }
    pub(super) fn with_body_candidates(mut self, candidates: NativeBodyCandidates) -> Self {
        self.body_candidates = Some(candidates);
        self
    }
    pub(super) fn complete_active(
        self,
        transcript: &RepositoryWorkspaceTranscript,
        request: RepositoryWorkspaceRequest,
        result: RepositoryWorkspaceResult,
        dependencies: Option<Arc<NativeReadViewDependencies>>,
        active: &dyn Fn() -> bool,
    ) -> Result<CreditedWorkspaceTranscript, PhysicalRootError> {
        self.complete_with_previous_credit(
            transcript,
            request,
            result,
            dependencies,
            active,
            None,
            None,
            |_| Ok(()),
        )
    }

    /// `previous_credit` belongs to this exact transcript's native progress.
    /// Leave it fully owned by the caller until the successor and its last
    /// validation are complete. A caller must immediately replace that progress.
    /// `validate` may inspect body identities and stored bytes without decoding.
    pub(super) fn complete_with_previous_credit(
        self,
        transcript: &RepositoryWorkspaceTranscript,
        request: RepositoryWorkspaceRequest,
        result: RepositoryWorkspaceResult,
        dependencies: Option<Arc<NativeReadViewDependencies>>,
        active: &dyn Fn() -> bool,
        previous_credit: Option<&mut resources::ResourceCredit>,
        workspace: Option<&mut CommandComparisonWorkspace>,
        validate: impl FnOnce(&mut RepositoryWorkspaceTranscript) -> Result<(), PhysicalRootError>,
    ) -> Result<CreditedWorkspaceTranscript, PhysicalRootError> {
        // Raw incoming/entry owners retire before candidate credits on EVERY
        // early return. Consumed producer arguments retire before this guard.
        struct Input<'prior, 'working> {
            request: Option<RepositoryWorkspaceRequest>,
            result: Option<RepositoryWorkspaceResult>,
            snapshot: CapturedWorkspaceSnapshot<'prior>,
            // Last field: graph/payload owners always retire before this workspace.
            body_working: Option<WorkspaceDecoderCredit<'working>>,
        }
        let mut input = Input {
            request: Some(request),
            result: Some(result),
            snapshot: self,
            body_working: None,
        };
        let request = input.request.as_ref().unwrap();
        let result = input.result.as_ref().unwrap();
        let snapshot = &mut input.snapshot;
        if transcript.reservation().as_ref() != snapshot.prior.reservation().as_ref()
            || request.reservation().as_ref() != snapshot.prior.reservation().as_ref()
        {
            return Err(PhysicalRootError::Reservation);
        }
        // Coverage authentication is body-free and must precede ANY discounted
        // forecast or decoder admission, even if the predecessor is also foreign.
        if let Some(candidates) = snapshot.body_candidates.as_ref() {
            candidates.ledger().check_request_origin(
                &snapshot.resources,
                &snapshot.scope,
                transcript.reservation(),
                active,
            )?;
        }
        // Preserve the existing body-free reservation refusal before admission,
        // then pay independent predecessor/pool collision decoding through completion.
        input.body_working = Some(
            WorkspaceDecoderCredit::admit(workspace, &snapshot.resources, WorkspaceDecoders::Pair)
                .map_err(|error| {
                    error.at_workspace_allocation(
                        &snapshot.scope,
                        WorkspaceAllocationPhase::CompletionWorking,
                    )
                })?,
        );
        if transcript.current().as_ref() != snapshot.prior
            || request.predecessor().as_ref() != snapshot.prior
        {
            return Err(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
            ));
        }
        let body_ledger = if let Some(candidates) = snapshot.body_candidates.as_mut() {
            transcript.try_visit_completion_body_allocations(
                request,
                result,
                &snapshot.entries,
                &mut |body| candidates.retain(body, active).map(|_| ()),
            )?;
            Some(candidates.ledger().clone())
        } else {
            None
        };
        let (storage, scratch) = if body_ledger.is_some() {
            transcript.completion_body_covered_storage_parts(
                request,
                result,
                snapshot.mode,
                &snapshot.entries,
            )
        } else {
            transcript.completion_storage_parts(request, result, snapshot.mode, &snapshot.entries)
        }
        .map_err(PhysicalRootError::Protocol)?;
        let forecast = match &dependencies {
            Some(deps) => {
                if !deps.covers_transcript(transcript) || !deps.covers_request(request) {
                    return Err(PhysicalRootError::Reservation);
                }
                storage.owned_bytes()
            }
            None => storage.total_bytes().map_err(PhysicalRootError::Protocol)?,
        };
        let reused = if let Some(previous) = previous_credit.as_ref() {
            if !std::ptr::eq(transcript.current().as_ref(), snapshot.prior)
                || !previous.uses_retained_bank(&snapshot.resources)
            {
                return Err(PhysicalRootError::Reservation);
            }
            let shared = transcript
                .shared_completion_history_bytes()
                .map_err(PhysicalRootError::Protocol)?;
            let old_history = add(
                transcript.retention().metadata_bytes(),
                std::mem::size_of::<CreditedWorkspaceTranscript>(),
            )?;
            if previous.bytes.charged_bytes() < old_history {
                return Err(PhysicalRootError::Resource);
            }
            shared
        } else {
            0
        };
        let incremental = forecast
            .checked_sub(reused)
            .ok_or(PhysicalRootError::Resource)?;
        let new_storage = add(
            incremental,
            std::mem::size_of::<CreditedWorkspaceTranscript>(),
        )?;
        #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
        let scratch_pressure = retained_pressure_test::before_scratch(&snapshot.resources, scratch);
        let completion_scratch = snapshot.resources.reserve(scratch, 0, 0).map_err(|error| {
            error.at_workspace_allocation(&snapshot.scope, WorkspaceAllocationPhase::CompletionScratch)
        })?;
        let entries = std::mem::take(&mut input.snapshot.entries);
        let prepared = transcript
            .prepare_completion(
                input.request.take().unwrap(),
                input.result.take().unwrap(),
                input.snapshot.mode,
                entries,
            )
            .map_err(PhysicalRootError::Protocol)?;
        // Preparation retired its lookup tables and decoders. A command loan
        // stays exclusive while the standalone working reservation retires.
        drop(completion_scratch);
        #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
        drop(scratch_pressure);
        if matches!(
            input.body_working.as_ref(),
            Some(WorkspaceDecoderCredit::Owned { .. })
        ) {
            drop(input.body_working.take());
        }
        let snapshot = &input.snapshot;
        #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
        let _pressure = retained_pressure_test::before_retained(&snapshot.resources, new_storage);
        let control = std::mem::size_of::<CapturedWorkspaceSnapshot>();
        let bridge = if prepared.finish_without_source_comparison()
            && snapshot.credit.uses_retained_bank(&snapshot.resources)
        {
            let borrowed = input
                .body_working
                .as_ref()
                .map_or(0, WorkspaceDecoderCredit::borrowed_retained_bytes);
            let captured = snapshot
                .credit
                .bytes
                .charged_bytes()
                .saturating_sub(control);
            borrowed.min(captured).min(new_storage)
        } else {
            0
        };
        // The idle decoder loan prepays overlap through finish. Capture still
        // covers its moving owners and maintains independent candidate leases.
        #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
        let projected_pressure = retained_pressure_test::before_projected_retained(
            &snapshot.resources,
            new_storage - bridge,
        );
        let mut permanent = snapshot.resources.reserve(new_storage - bridge, 0, 0).map_err(|error| {
            error.at_workspace_allocation(&snapshot.scope, WorkspaceAllocationPhase::SnapshotRetained)
        })?;
        let mut completed = prepared.finish().map_err(PhysicalRootError::Protocol)?;
        #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
        drop(projected_pressure);
        if previous_credit.is_some() && !transcript.shares_completed_history(&completed) {
            return Err(PhysicalRootError::Reservation);
        }
        if bridge != 0 {
            // The input Vec has retired. Replace the bridge with capture
            // credit before releasing the loan. Candidate leases stay live.
            let capture = &mut input.snapshot.credit;
            let debit = capture.split_retained_bytes(bridge)?;
            if let Err((_, debit)) = permanent.bytes.try_absorb(debit) {
                capture
                    .bytes
                    .try_absorb(debit)
                    .expect("restore exact capture split");
                return Err(PhysicalRootError::Resource);
            }
            capture.shrink_retained_to(control)?;
        }
        drop(input.body_working.take());
        if let Some(ledger) = &body_ledger {
            // Completed transcript is a local declared AFTER the still-armed
            // input guard, so refusal drops all canonical raw owners first.
            ledger.commit_canonical(
                input.snapshot.body_candidates.as_mut().unwrap(),
                |visit| completed.try_visit_body_allocations(&mut |body| visit(body)),
                active,
            )?;
        }
        validate(&mut completed)?;
        if let Some(previous) = previous_credit {
            let shared = previous.split_retained_bytes(reused)?;
            if let Err((_, shared)) = permanent.bytes.try_absorb(shared) {
                // Both reservations from the split still fit their original
                // donor. Preserve the caller's complete ownership on refusal.
                previous
                    .bytes
                    .try_absorb(shared)
                    .expect("restore exact history split");
                return Err(PhysicalRootError::Resource);
            }
        }
        Ok(CreditedWorkspaceTranscript {
            transcript: completed,
            dependencies,
            body_ledger,
            completion_scratch_bytes: scratch,
            credit: permanent,
        })
    }
}

#[derive(Clone, Copy)]
struct Limits {
    entries: usize,
    names: usize,
    bodies: u64,
    depth: usize,
}
pub(super) const ARCHIVE_ENTRY_LIMIT: usize = 131_072;
impl Limits {
    fn for_mode(mode: RepositoryWorkspaceMode) -> Self {
        match mode {
            RepositoryWorkspaceMode::Archive => Self {
                entries: ARCHIVE_ENTRY_LIMIT,
                names: 4 * 1024 * 1024,
                bodies: 1024 * 1024 * 1024,
                depth: 2048,
            },
            RepositoryWorkspaceMode::Process => Self {
                entries: 8192,
                names: 1024 * 1024,
                bodies: 64 * 1024 * 1024,
                depth: 64,
            },
        }
    }
}

enum Node {
    Directory(std::ops::Range<usize>),
    File(Option<RepositoryWorkspaceBody>),
    Link(Option<CompactString>),
}
struct Row {
    path: CompactString,
    frame: RootedFrame,
    node: Node,
}

pub(super) fn capture<'prior>(
    builder: &RepositoryPhysicalRootBuilder,
    prior: &'prior RepositoryWorkspaceState,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<CapturedWorkspaceSnapshot<'prior>, PhysicalRootError> {
    let sources = SourceLinkSet::empty(&builder.resources, scope, active)?;
    capture_with_sources(builder, prior, sources, scope, active)
}
pub(super) fn capture_with_sources<'prior>(
    builder: &RepositoryPhysicalRootBuilder,
    prior: &'prior RepositoryWorkspaceState,
    sources: Arc<SourceLinkSet>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<CapturedWorkspaceSnapshot<'prior>, PhysicalRootError> {
    capture_builder(builder, prior, sources, None, scope, active, None, None)
}
pub(super) fn capture_with_candidates<'prior>(
    builder: &RepositoryPhysicalRootBuilder,
    prior: &'prior RepositoryWorkspaceState,
    sources: Arc<SourceLinkSet>,
    candidates: &mut NativeBodyCandidates,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    write_proof: Option<&SnapshotWriteProof<'_>>,
    accepted: Option<&mut AcceptedBodyComparison<'_>>,
) -> Result<CapturedWorkspaceSnapshot<'prior>, PhysicalRootError> {
    candidates
        .ledger()
        .check_origin(&builder.resources, scope, &builder.reservation, active)?;
    capture_builder(
        builder,
        prior,
        sources,
        Some(candidates),
        scope,
        active,
        write_proof,
        accepted,
    )
}
fn admit_capture_working(
    resources: &Arc<RepositoryRootResources>,
    scope: &SourceServiceScope,
) -> Result<ResourceCredit, PhysicalRootError> {
    resources
        .reserve(IO_SCRATCH, 3, 0)
        .map_err(|error| {
            error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SnapshotCaptureWorking)
        })
}

fn capture_builder<'prior>(
    builder: &RepositoryPhysicalRootBuilder,
    prior: &'prior RepositoryWorkspaceState,
    sources: Arc<SourceLinkSet>,
    candidates: Option<&mut NativeBodyCandidates>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    write_proof: Option<&SnapshotWriteProof<'_>>,
    accepted: Option<&mut AcceptedBodyComparison<'_>>,
) -> Result<CapturedWorkspaceSnapshot<'prior>, PhysicalRootError> {
    check(scope, active)?;
    if prior.reservation().as_ref() != builder.reservation.as_ref() {
        return Err(PhysicalRootError::Reservation);
    }
    if write_proof.is_some_and(|proof| !proof.origin.matches(builder, prior, scope)) {
        return Err(PhysicalRootError::Reservation);
    }
    if prior.mode() == RepositoryWorkspaceMode::Process
        && builder.mode != RepositoryWorkspaceMode::Process
    {
        return Err(PhysicalRootError::Mode);
    }
    let _scratch = admit_capture_working(&builder.resources, scope)?;
    builder.check_writable_backing()?;
    let drain = if write_proof.is_some() || accepted.is_some() {
        builder
            .resources
            .reserve_optional(0, 1, 0)
            .ok()
            .and_then(|credit| RootedReadDrain::open().ok().map(|sink| (sink, credit)))
    } else {
        None
    };
    let io = RootIo::new(&builder.file, io_limits(builder.mode, &builder.reservation))?;
    let io = match &drain {
        Some((sink, _)) => io.with_read_drain(sink),
        None => io,
    };
    let captured = capture_at_with_sources(
        &io,
        &builder.reservation,
        builder.mode,
        prior,
        &builder.resources,
        scope,
        active,
        Limits::for_mode(builder.mode),
        Some(&sources),
        candidates,
        write_proof,
        accepted,
    )?;
    builder.check_writable_backing()?;
    check(scope, active)?;
    Ok(captured)
}

// RootIO-only seam for focused sampler tests. It is never a physical factory or
// production Host fallback. Caller has already reserved the native scratch/FDs.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn capture_at<'prior>(
    io: &RootIo<'_>,
    reservation: &RepositoryWorkspaceReservation,
    mode: RepositoryWorkspaceMode,
    prior: &'prior RepositoryWorkspaceState,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    limits: Limits,
) -> Result<CapturedWorkspaceSnapshot<'prior>, PhysicalRootError> {
    capture_at_with_sources(
        io,
        reservation,
        mode,
        prior,
        resources,
        scope,
        active,
        limits,
        None,
        None,
        None,
        None,
    )
}
#[allow(clippy::too_many_arguments)]
fn capture_at_with_sources<'prior>(
    io: &RootIo<'_>,
    reservation: &RepositoryWorkspaceReservation,
    mode: RepositoryWorkspaceMode,
    prior: &'prior RepositoryWorkspaceState,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    limits: Limits,
    sources: Option<&SourceLinkSet>,
    mut candidates: Option<&mut NativeBodyCandidates>,
    write_proof: Option<&SnapshotWriteProof<'_>>,
    mut accepted: Option<&mut AcceptedBodyComparison<'_>>,
) -> Result<CapturedWorkspaceSnapshot<'prior>, PhysicalRootError> {
    check(scope, active)?;
    if prior.reservation().as_ref() != reservation {
        return Err(PhysicalRootError::Reservation);
    }
    let row_error = |error: PhysicalRootError| {
        error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SnapshotCaptureRows)
    };
    let metadata_error = |error: PhysicalRootError| {
        error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SnapshotCaptureMetadata)
    };
    const CAPTURE_CONTROL_BYTES: usize = 1024;
    let mut credit = resources
        .reserve(
            std::mem::size_of::<CapturedWorkspaceSnapshot>() + CAPTURE_CONTROL_BYTES,
            0,
            0,
        )
        .map_err(metadata_error)?;
    // Keep sampler control prepaid until capture returns. Entries, names and
    // body owners keep their separate charges in the returned snapshot.
    let capture_control = credit
        .split_retained_bytes(CAPTURE_CONTROL_BYTES)
        .map_err(metadata_error)?;
    let mut capture = CapturedWorkspaceSnapshot {
        entries: Vec::new(),
        mode,
        prior,
        resources: resources.clone(),
        scope: scope.clone(),
        body_candidates: None,
        credit,
    };
    // The frame table is temporary. Names and body payloads can move to
    // entries, so their credit stays with the snapshot on every path.
    let mut row_credit = resources.reserve(0, 0, 0).map_err(row_error)?;
    let mut rows = Vec::new();
    let root = io.root_stat()?;
    grow(&mut row_credit, &mut rows, limits.entries).map_err(row_error)?;
    rows.push(Row {
        path: "".into(),
        frame: RootedFrame::from(&root),
        node: node(&root)?,
    });
    let mut names = 0usize;
    let mut name_slack = 0;
    let mut bodies = 0u64;
    let mut cursor = 0;
    let mut path_scratch = [0u8; 4096];
    let mut link_scratch = [0u8; 4097];
    while cursor < rows.len() {
        check(scope, active)?;
        let index = cursor;
        cursor += 1;
        let length = rows[index].path.len();
        path_scratch[..length].copy_from_slice(rows[index].path.as_bytes());
        let text = std::str::from_utf8(&path_scratch[..length])
            .expect("only validated Unicode paths retained");
        let path = Path::new(text);
        let framed = rows[index].frame;
        match &rows[index].node {
            Node::Directory(_) => {
                let first_child = rows.len();
                let running = || active() && scope.check().is_ok();
                let mut visitor_error = None;
                let mut child_scratch = [0u8; 4096];
                let listed = io.read_framed_directory(path, &framed, &running, |name, stat| {
                    let result = (|| {
                        check(scope, active)?;
                        let slash = usize::from(!text.is_empty());
                        let child_len = add(add(text.len(), slash)?, name.as_bytes().len())?;
                        let absolute = add(
                            reservation.display_root().as_path().as_os_str().len(),
                            add(1, child_len)?,
                        )?;
                        if rows.len() == limits.entries || child_len > 4096 || absolute > 4096 {
                            return Err(PhysicalRootError::Snapshot);
                        }
                        names = add(names, child_len)?;
                        if names > limits.names {
                            return Err(PhysicalRootError::Snapshot);
                        }
                        child_scratch[..text.len()].copy_from_slice(text.as_bytes());
                        if slash != 0 {
                            child_scratch[text.len()] = b'/';
                        }
                        child_scratch[text.len() + slash..child_len]
                            .copy_from_slice(name.as_bytes());
                        let child = std::str::from_utf8(&child_scratch[..child_len])
                            .map_err(|_| PhysicalRootError::Snapshot)?;
                        if child.split('/').count() > limits.depth {
                            return Err(PhysicalRootError::Snapshot);
                        }
                        let node = node(stat)?;
                        grow(&mut row_credit, &mut rows, limits.entries).map_err(row_error)?;
                        let path = capture_name(child, &mut capture.credit, &mut name_slack)
                            .map_err(metadata_error)?;
                        rows.push(Row {
                            path,
                            frame: RootedFrame::from(stat),
                            node,
                        });
                        Ok(())
                    })();
                    match result {
                        Ok(()) => Ok(()),
                        Err(error) => {
                            visitor_error = Some(error);
                            Err(io::Error::other("workspace capture directory refused"))
                        }
                    }
                });
                if let Some(error) = visitor_error {
                    return Err(error);
                }
                check(scope, active)?;
                if !listed? {
                    return Err(PhysicalRootError::Snapshot);
                }
                let after_children = rows.len();
                rows[index].node = Node::Directory(first_child..after_children);
            }
            Node::File(_) => {
                let size = u64::try_from(framed.size).map_err(|_| PhysicalRootError::Snapshot)?;
                bodies = bodies
                    .checked_add(size)
                    .filter(|sum| *sum <= limits.bodies)
                    .ok_or(PhysicalRootError::Snapshot)?;
                let body = capture_body_covered(
                    io,
                    path,
                    &framed,
                    prior,
                    &mut capture.credit,
                    resources,
                    candidates.as_deref_mut(),
                    write_proof,
                    accepted.as_deref_mut(),
                    scope,
                    active,
                )
                .map_err(|error| {
                    error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SnapshotCaptureBody)
                })?;
                rows[index].node = Node::File(Some(body));
            }
            Node::Link(_) => {
                let target = io
                    .read_framed_link(path, &framed, &mut link_scratch)?
                    .ok_or(PhysicalRootError::Snapshot)?;
                check(scope, active)?;
                let target =
                    std::str::from_utf8(target).map_err(|_| PhysicalRootError::Snapshot)?;
                match sources {
                    Some(sources) => {
                        sources.classify(reservation, text, target)?;
                    }
                    None => valid_link(reservation, text, target)?,
                }
                names = add(names, target.len())?;
                if names > limits.names {
                    return Err(PhysicalRootError::Snapshot);
                }
                let retained = capture_name(target, &mut capture.credit, &mut name_slack)
                    .map_err(metadata_error)?;
                rows[index].node = Node::Link(Some(retained));
            }
        }
    }
    // Recheck every discovered name on the quiescent writer after capture.
    // Directory rows identify their immediate children in discovery order.
    check(scope, active)?;
    if !rows[0].frame.matches(&io.root_stat()?) {
        return Err(PhysicalRootError::Snapshot);
    }
    for row in &rows {
        let Node::Directory(children) = &row.node else {
            continue;
        };
        let children = &rows[children.clone()];
        // The two directory walks replace at least three separate name walks.
        if children.len() >= 3 {
            let checked = io.verify_framed_children(
                Path::new(row.path.as_str()),
                &row.frame,
                children
                    .iter()
                    .map(|child| (Path::new(child.path.as_str()), &child.frame)),
                &|| active() && scope.check().is_ok(),
            );
            check(scope, active)?;
            if !checked? {
                return Err(PhysicalRootError::Snapshot);
            }
        } else {
            for child in children {
                check(scope, active)?;
                if !child
                    .frame
                    .matches(&io.lstat(Path::new(child.path.as_str()))?)
                {
                    return Err(PhysicalRootError::Snapshot);
                }
            }
        }
    }
    let bytes = rows
        .len()
        .checked_mul(std::mem::size_of::<RepositoryWorkspaceEntry>())
        .and_then(|n| n.checked_add(64))
        .ok_or(PhysicalRootError::Resource)?;
    capture.credit.grow_bytes(bytes).map_err(|error| {
        error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SnapshotCaptureEntries)
    })?;
    capture
        .entries
        .try_reserve_exact(rows.len())
        .map_err(|_| PhysicalRootError::Resource)?;
    if capture.entries.capacity() > rows.len() {
        return Err(PhysicalRootError::Resource);
    }
    for row in rows {
        let node = match row.node {
            Node::Directory(_) => RepositoryWorkspaceNode::Directory,
            Node::File(Some(body)) => RepositoryWorkspaceNode::File(body),
            Node::Link(Some(target)) => RepositoryWorkspaceNode::Link(target),
            _ => return Err(PhysicalRootError::Snapshot),
        };
        capture.entries.push(
            RepositoryWorkspaceEntry::new(row.path, (row.frame.mode & 0o7777) as u16, node)
                .map_err(PhysicalRootError::Protocol)?,
        );
    }
    drop(row_credit);
    capture
        .entries
        .sort_unstable_by(|a, b| a.path().cmp(b.path()));
    check(scope, active)?;
    // The names moved into entries without reallocating. Keep their verified
    // capacity, and release only the unused construction allowance once.
    let retained = capture
        .credit
        .bytes
        .charged_bytes()
        .checked_sub(name_slack)
        .ok_or(PhysicalRootError::Resource)?;
    capture.credit.shrink_retained_to(retained).map_err(metadata_error)?;
    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    retained_pressure_test::capture_retired(capture_control.charged_bytes());
    drop(capture_control);
    Ok(capture)
}

fn capture_name(
    text: &str,
    credit: &mut resources::ResourceCredit,
    slack: &mut usize,
) -> Result<CompactString, PhysicalRootError> {
    let quote = add(text.len().checked_mul(2).ok_or(PhysicalRootError::Resource)?, 64)?;
    credit.grow_bytes(quote)?;
    let value = CompactString::try_new(text).map_err(|_| PhysicalRootError::Resource)?;
    // The pinned borrowed-string constructor uses inline storage or a byte
    // buffer of the reported capacity. Keep inline capacity and one word of
    // padding charged conservatively for the admitted, at most 4 KiB strings.
    let retained = add(value.capacity(), std::mem::size_of::<usize>())?;
    let excess = quote.checked_sub(retained).ok_or(PhysicalRootError::Resource)?;
    *slack = add(*slack, excess)?;
    Ok(value)
}

pub(super) fn grow<T>(
    credit: &mut resources::ResourceCredit,
    values: &mut Vec<T>,
    limit: usize,
) -> Result<(), PhysicalRootError> {
    let previous = values.capacity();
    if values.len() == previous {
        let capacity = previous
            .checked_mul(2)
            .ok_or(PhysicalRootError::Resource)?
            .max(4)
            .min(limit);
        if capacity <= values.len() {
            return Err(PhysicalRootError::Snapshot);
        }
        let table_bytes = |capacity: usize| {
            capacity
                .checked_mul(std::mem::size_of::<T>())
                .and_then(|n| n.checked_add(64))
                .ok_or(PhysicalRootError::Resource)
        };
        // Admit both allocations through reallocation. The old table is
        // gone after successful growth, even when its entries stay live.
        credit.grow_bytes(table_bytes(capacity)?)?;
        values
            .try_reserve_exact(capacity - values.len())
            .map_err(|_| PhysicalRootError::Resource)?;
        if values.capacity() > capacity {
            return Err(PhysicalRootError::Resource);
        }
        if previous != 0 {
            drop(credit.split_retained_bytes(table_bytes(previous)?)?);
        }
    }
    Ok(())
}
fn node(stat: &libc::stat) -> Result<Node, PhysicalRootError> {
    match stat.st_mode & libc::S_IFMT {
        libc::S_IFDIR => Ok(Node::Directory(0..0)),
        libc::S_IFREG if stat.st_nlink == 1 => Ok(Node::File(None)),
        libc::S_IFLNK => Ok(Node::Link(None)),
        _ => Err(PhysicalRootError::Snapshot),
    }
}
fn body_bytes(length: usize) -> Result<usize, PhysicalRootError> {
    let layout =
        std::alloc::Layout::array::<u8>(length).map_err(|_| PhysicalRootError::Resource)?;
    let (layout, _) = std::alloc::Layout::new::<[usize; 2]>()
        .extend(layout)
        .map_err(|_| PhysicalRootError::Resource)?;
    Ok(layout.pad_to_align().size())
}
#[cfg(test)]
fn capture_body(
    io: &RootIo<'_>,
    path: &Path,
    framed: &RootedFrame,
    prior: &RepositoryWorkspaceState,
    credit: &mut resources::ResourceCredit,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<RepositoryWorkspaceBody, PhysicalRootError> {
    capture_body_covered(
        io, path, framed, prior, credit, resources, None, None, None, scope, active,
    )
}
fn capture_body_covered(
    io: &RootIo<'_>,
    path: &Path,
    framed: &RootedFrame,
    prior: &RepositoryWorkspaceState,
    credit: &mut resources::ResourceCredit,
    resources: &Arc<RepositoryRootResources>,
    mut candidates: Option<&mut NativeBodyCandidates>,
    write_proof: Option<&SnapshotWriteProof<'_>>,
    accepted: Option<&mut AcceptedBodyComparison<'_>>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<RepositoryWorkspaceBody, PhysicalRootError> {
    let length = usize::try_from(framed.size).map_err(|_| PhysicalRootError::Snapshot)?;
    // Pure sampler retains its original full, conservative body forecast.
    if candidates.is_none() {
        credit.grow_bytes(body_bytes(length)?)?;
    }
    let running = || active() && scope.check().is_ok();
    let text = path.to_str().ok_or(PhysicalRootError::Snapshot)?;
    let previous = match write_proof {
        Some(proof) => proof
            .origin
            .prior_index(text)
            .map(|index| (prior.entries()[index].node(), proof.untouched(index, text))),
        None => prior.entry(text).map(|entry| (entry.node(), false)),
    };
    if let Some((RepositoryWorkspaceNode::File(old), untouched)) = previous
        && old.len() == length
    {
        let same = if untouched && old.raw_arc().is_none() {
            body_recovery::verify_framed_contents(io, path, framed, length, scope, active)?;
            true
        } else {
            #[cfg(all(test, feature = "native-probe-observer"))]
            let comparison = {
                use crate::runtime::probe_observer::snapshot_work::Phase;
                use crate::runtime::probe_observer::snapshot_work::span;
                span(Phase::PriorCompare, length)
            };
            let same = body_recovery::observed_equal_in_capture(
                io, path, framed, old, scope, active, resources, false,
            )?;
            #[cfg(all(test, feature = "native-probe-observer"))]
            drop(comparison);
            same
        };
        if same {
            if let Some(candidates) = candidates.as_deref_mut() {
                candidates.retain(old, active)?;
            }
            return Ok(old.clone());
        }
    }
    if let Some(candidates) = candidates {
        let local = match previous {
            Some((RepositoryWorkspaceNode::File(body), _)) => Some(body),
            _ => None,
        };
        let emissions = write_proof.and_then(|proof| match proof.footprint {
            WriteFootprint::Opened(receipt) => receipt.emissions(),
            _ => None,
        });
        if let Some(accepted) = accepted
            && let Some(body) = accepted.capture(
                candidates, io, path, framed, length, local, emissions, scope, active,
            )?
        {
            return Ok(body);
        }
        return packed::capture(io, path, framed, candidates, scope, active);
    }
    let mut body = Arc::<[u8]>::new_uninit_slice(length);
    let mut offset = 0usize;
    let captured = io.read_framed_file_contents(path, framed, &running, |chunk| {
        let end = offset
            .checked_add(chunk.len())
            .ok_or_else(|| io::Error::other("workspace capture overflow"))?;
        if end > length {
            return Err(io::Error::other("workspace capture grew"));
        }
        let slots = Arc::get_mut(&mut body).expect("unpublished snapshot body is unique");
        for (slot, byte) in slots[offset..end].iter_mut().zip(chunk) {
            slot.write(*byte);
        }
        offset = end;
        Ok(())
    });
    check(scope, active)?;
    if !captured? || offset != length {
        return Err(PhysicalRootError::Snapshot);
    }
    // SAFETY: every exact admitted slot was initialized once; actual EOF and
    // FD/name identity were checked by RootIo before this view can escape.
    let body = unsafe { body.assume_init() };
    Ok(RepositoryWorkspaceBody::from(body))
}
fn valid_link(
    reservation: &RepositoryWorkspaceReservation,
    path: &str,
    target: &str,
) -> Result<(), PhysicalRootError> {
    if target.is_empty() || target.len() > 4096 || target.contains(['\0', '\\']) {
        return Err(PhysicalRootError::Snapshot);
    }
    let root = reservation
        .display_root()
        .as_path()
        .to_str()
        .ok_or(PhysicalRootError::Snapshot)?;
    let relative = if target.starts_with('/') {
        let tail = target
            .strip_prefix(root)
            .ok_or(PhysicalRootError::Snapshot)?;
        if tail.is_empty() {
            ""
        } else {
            tail.strip_prefix('/').ok_or(PhysicalRootError::Snapshot)?
        }
    } else {
        target
    };
    let mut depth = if target.starts_with('/') {
        0
    } else {
        path.rsplit_once('/')
            .map_or(0, |(parent, _)| parent.split('/').count())
    };
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => depth = depth.checked_sub(1).ok_or(PhysicalRootError::Snapshot)?,
            _ => depth = depth.checked_add(1).ok_or(PhysicalRootError::Snapshot)?,
        }
    }
    Ok(())
}

#[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_workspace_snapshot/retained_pressure_test.rs"]
pub(super) mod retained_pressure_test;

#[cfg(test)]
#[path = "repository_workspace_snapshot/tests.rs"]
mod tests;
