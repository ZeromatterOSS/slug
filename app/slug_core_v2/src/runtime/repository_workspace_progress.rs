//! Closed, consuming deterministic mutation of one inactive general workspace.
//! Trusted setup must exclude all other writers. There is no process-result
//! injection seam: archive capture uses its closed verified native owner;
//! Execute enters only through the separate whole-command process owner. Every error
//! retires this entire generation, including partial writes.
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_bzlmod_v2::RepositoryWorkspaceResult;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;

use super::body_coverage::AcceptedBodyComparison;
use super::body_coverage::NativeBodyCandidates;
use super::body_coverage::NativeBodyLedger;
use super::snapshot::CreditedWorkspaceTranscript;
use super::view_comparison::CommandComparisonWorkspace;
use super::view_comparison::WorkspaceDecoderCredit;
use super::view_comparison::WorkspaceDecoders;
use super::*;
#[cfg(all(test, feature = "native-probe-observer"))]
use crate::runtime::probe_observer::capture;
#[cfg(all(test, feature = "native-probe-observer"))]
use crate::runtime::probe_observer::workspace_progress::Stage;
use crate::runtime::repository_filesystem_progress::deletion::DeleteWork;
use crate::runtime::repository_root_io::WriteMode;

fn writes_filesystem(operation: &RepositoryWorkspaceOperation) -> bool {
    match operation {
        RepositoryWorkspaceOperation::File { .. }
        | RepositoryWorkspaceOperation::Template { .. }
        | RepositoryWorkspaceOperation::Symlink { .. }
        | RepositoryWorkspaceOperation::Delete(_)
        | RepositoryWorkspaceOperation::Archive(_) => true,
        RepositoryWorkspaceOperation::Read(_)
        | RepositoryWorkspaceOperation::Exists(_)
        | RepositoryWorkspaceOperation::Execute(_) => false,
    }
}

fn filesystem_request_already_replayed(
    transcript: &RepositoryWorkspaceTranscript,
    request: &RepositoryWorkspaceRequest,
    resources: &Arc<RepositoryRootResources>,
    scope: &SourceServiceScope,
    workspace: Option<&mut CommandComparisonWorkspace>,
) -> Result<bool, PhysicalRootError> {
    if transcript.is_exact_next_request(request) {
        return Ok(false);
    }
    // Foreign owners or replayed records can compare independently allocated
    // bodies. This workspace retires before mutation and snapshot admission.
    let _working = WorkspaceDecoderCredit::admit_inline_comparison(workspace, resources)
        .map_err(|error| {
            error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SemanticWorking)
        })?;
    transcript
        .replay(request)
        .map(|record| record.is_some())
        .map_err(PhysicalRootError::Protocol)
}

/// Structural equality alone cannot witness shared transcript allocations.
fn same_transcript_allocations(
    left: &RepositoryWorkspaceTranscript,
    right: &RepositoryWorkspaceTranscript,
) -> bool {
    Arc::ptr_eq(left.reservation(), right.reservation())
        && Arc::ptr_eq(left.initial(), right.initial())
        && std::ptr::eq(left.records(), right.records())
        && left.retention() == right.retention()
}

struct IncomingOperation {
    request: RepositoryWorkspaceRequest,
    candidates: NativeBodyCandidates,
}
impl IncomingOperation {
    fn cover(&mut self, active: &dyn Fn() -> bool) -> Result<(), PhysicalRootError> {
        self.request.try_visit_body_allocations(&mut |body| {
            self.candidates.retain(body, active).map(|_| ())
        })
    }
}

enum CompletedWrites {
    Archive(archive::ArchiveWriteReceipt),
    Filesystem(command::ArchiveWriteOrigin),
}

pub(super) struct RepositoryWorkspaceProgress {
    builder: RepositoryPhysicalRootBuilder,
    transcript: CreditedWorkspaceTranscript,
    delete_work: DeleteWork,
    decoded: u64,
    scope: Arc<SourceServiceScope>,
    link_sources: Option<Arc<SourceLinkSet>>,
    // Retire actual descriptors and transcript allocations before control credit.
    _control: resources::ResourceCredit,
}
impl RepositoryWorkspaceProgress {
    #[cfg(test)]
    pub(super) fn new(
        builder: RepositoryPhysicalRootBuilder,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        let body_ledger =
            NativeBodyLedger::new(&builder.resources, scope, &builder.reservation, active)?;
        Self::from_empty_root(builder, body_ledger, scope, active)
    }

    /// Begins only with the actual empty Archive root. A caller cannot import
    /// fabricated launch history or resume an unrelated physical generation.
    pub(super) fn from_empty_root(
        builder: RepositoryPhysicalRootBuilder,
        body_ledger: Arc<NativeBodyLedger>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        if !matches!(builder.mount, RepositoryMount::Tmpfs) {
            return Err(PhysicalRootError::Mode);
        }
        Self::initial(builder, body_ledger, None, scope, active)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn complete_first_projection(
        builder: RepositoryPhysicalRootBuilder,
        body_ledger: Arc<NativeBodyLedger>,
        request: RepositoryWorkspaceRequest,
        outcome: archive::ArchiveProjectionOutcome,
        sources: Arc<SourceLinkSet>,
        comparison: Option<&mut AcceptedBodyComparison<'_>>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        workspace: &mut CommandComparisonWorkspace,
    ) -> Result<Self, PhysicalRootError> {
        let effect = archive::first_pinned_archive(&request)?;
        if !matches!(builder.mount, RepositoryMount::ArchiveOverlay(_))
            || effect.expected_sha256() != Some(outcome.sha256)
        {
            return Err(PhysicalRootError::Reservation);
        }
        // The projected seed checks the bound descriptors and admits only
        // empty predecessor metadata. Reuse the comparison credit during
        // that physical phase and restore it before any snapshot/body work.
        let resources = builder.resources.clone();
        let verification = workspace.physical_phase(&resources)?;
        let mut progress = Self::initial(builder, body_ledger, Some(&request), scope, active)?;
        verification.finish().map_err(|error| {
            error.at_workspace_allocation(
                scope,
                WorkspaceAllocationPhase::InitialRootVerificationDecoderRestore,
            )
        })?;
        let request = progress
            .transcript()
            .bind_next_request(request)
            .map_err(PhysicalRootError::Protocol)?
            .ok_or(PhysicalRootError::Reservation)?;
        progress.admit_link_sources(sources)?;
        progress.decoded = outcome.decoded_bytes;
        let mut incoming = IncomingOperation {
            request,
            candidates: progress.body_ledger().candidates()?,
        };
        incoming.cover(active)?;
        progress.complete_snapshot(
            incoming,
            RepositoryWorkspaceResult::Archive(outcome.sha256),
            scope,
            active,
            None,
            comparison,
            Some(workspace),
        )
    }

    fn initial(
        builder: RepositoryPhysicalRootBuilder,
        body_ledger: Arc<NativeBodyLedger>,
        projected: Option<&RepositoryWorkspaceRequest>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        builder.check_origin(scope, active)?;
        body_ledger.check_origin(&builder.resources, scope, &builder.reservation, active)?;
        if builder.mode != RepositoryWorkspaceMode::Archive {
            return Err(PhysicalRootError::Mode);
        }
        let control = builder
            .resources
            .reserve(std::mem::size_of::<Self>(), 0, 0)?;
        // A projected predecessor was already bound to its archive. An empty
        // seed also enumerates its directory to prove the root-only state.
        let scratch_bytes = if projected.is_some() {
            IO_METADATA_SCRATCH
        } else {
            IO_DIRECTORY_SCRATCH
        };
        let scratch = builder
            .resources
            .reserve(scratch_bytes, 3, 0)
            .map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::InitialRootVerification,
                )
            })?;
        builder.check_writable_backing()?;
        let io = RootIo::new(&builder.file, io_limits(builder.mode, &builder.reservation))?;
        let root_mode = match projected {
            Some(request) => request
                .predecessor()
                .entry("")
                .ok_or(PhysicalRootError::Reservation)?
                .mode(),
            None => (io.root_stat()?.st_mode & 0o7777) as u16,
        };
        let bytes =
            RepositoryWorkspaceTranscript::initial_storage_bytes(&builder.reservation, root_mode)
                .map_err(PhysicalRootError::Protocol)?;
        let credit = builder.resources.reserve(
            add(bytes, std::mem::size_of::<CreditedWorkspaceTranscript>())?,
            0,
            0,
        )?;
        let transcript = RepositoryWorkspaceTranscript::new(builder.reservation.clone(), root_mode)
            .map_err(PhysicalRootError::Protocol)?;
        if projected.is_none() {
            seal::verify(&io, transcript.current(), scope, active)?;
        }
        builder.check_writable_backing()?;
        drop(scratch);
        Ok(Self {
            builder,
            transcript: CreditedWorkspaceTranscript {
                transcript,
                dependencies: None,
                body_ledger: Some(body_ledger),
                completion_scratch_bytes: 0,
                credit,
            },
            delete_work: DeleteWork::default(),
            decoded: 0,
            scope: scope.clone(),
            link_sources: None,
            _control: control,
        })
    }

    pub(super) fn body_ledger(&self) -> &Arc<NativeBodyLedger> {
        self.transcript
            .body_ledger
            .as_ref()
            .expect("native progress has body coverage")
    }

    pub(super) fn builder(&self) -> &RepositoryPhysicalRootBuilder {
        &self.builder
    }

    pub(super) fn transcript(&self) -> &RepositoryWorkspaceTranscript {
        self.transcript.transcript()
    }

    pub(super) fn completion_scratch_bytes(&self) -> usize {
        self.transcript.completion_scratch_bytes
    }

    fn check_scope(&self, supplied: &Arc<SourceServiceScope>) -> Result<(), PhysicalRootError> {
        crate::runtime::repository_io::source_service::check_identity(
            Some(&self.scope),
            Some(supplied),
        )
        .map_err(PhysicalRootError::SourceService)
    }

    /// Captures and decodes the declared archive before sampling the same actual
    /// root. Exact prefix replay performs no acquisition or decoded-byte charge.
    /// Existing explicit Host source acquisition policy remains separate from
    /// exclusively rooted workspace mutation.
    pub(super) fn apply_archive(
        self,
        request: RepositoryWorkspaceRequest,
        runtime: &tokio::runtime::Runtime,
        distdirs: &crate::runtime::ArchiveDistdirPolicy,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        self.check_scope(scope)?;
        check(scope, active)?;
        // Keep the raw request ahead of candidate destruction even if staging
        // refuses before capture or mutation.
        let candidates = self.body_ledger().candidates()?;
        self.apply_archive_with_candidates(
            request, candidates, runtime, distdirs, scope, active, None, None, None,
        )
    }
    pub(super) fn apply_archive_with_candidates(
        mut self,
        request: RepositoryWorkspaceRequest,
        candidates: NativeBodyCandidates,
        runtime: &tokio::runtime::Runtime,
        distdirs: &crate::runtime::ArchiveDistdirPolicy,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        write_origin: Option<command::ArchiveWriteOrigin>,
        accepted: Option<&mut AcceptedBodyComparison<'_>>,
        mut workspace: Option<&mut CommandComparisonWorkspace>,
    ) -> Result<Self, PhysicalRootError> {
        let mut incoming = IncomingOperation {
            request,
            candidates,
        };
        self.check_scope(scope)?;
        check(scope, active)?;
        incoming.candidates.ledger().check_origin(
            &self.builder.resources,
            scope,
            &self.builder.reservation,
            active,
        )?;
        incoming.cover(active)?;
        if self.link_sources.is_none() {
            let sources = SourceLinkSet::empty(&self.builder.resources, scope, active)?;
            self.admit_link_sources(sources)?;
        }
        // Replay can compare independently allocated predecessor bodies.
        // The exclusive decoder loan ends before acquisition or rooted capture.
        let replayed = {
            let _working = WorkspaceDecoderCredit::admit_inline_comparison(
                workspace.as_deref_mut(),
                &self.builder.resources,
            )
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SemanticWorking)
            })?;
            self.transcript()
                .replay(&incoming.request)
                .map_err(PhysicalRootError::Protocol)?
                .is_some()
        };
        if replayed {
            return Ok(self);
        }
        self.builder
            .check_archive_write_capacity(incoming.request.operation())?;
        #[cfg(all(
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let before_capture = archive::xz_archive_retained_sample(
            &incoming.request,
            &self.builder.resources,
            scope,
        );
        let capture = archive::VerifiedWorkspaceArchiveCapture::capture(
            &incoming.request,
            &self.builder.resources,
            runtime,
            distdirs,
            scope,
            active,
        )?;
        let extracted = capture.extract(
            &self.builder,
            &mut self.decoded,
            scope,
            active,
            write_origin,
            accepted.as_deref(),
        );
        #[cfg(all(
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let extracted =
            extracted.map_err(|error| error.with_xz_archive_before_capture(before_capture));
        let (result, writes) = extracted?;
        self.complete_snapshot(
            incoming,
            result,
            scope,
            active,
            writes.map(CompletedWrites::Archive),
            accepted,
            workspace,
        )
    }

    fn complete_snapshot(
        mut self,
        incoming: IncomingOperation,
        result: RepositoryWorkspaceResult,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        writes: Option<CompletedWrites>,
        mut accepted: Option<&mut AcceptedBodyComparison<'_>>,
        mut workspace: Option<&mut CommandComparisonWorkspace>,
    ) -> Result<Self, PhysicalRootError> {
        #[cfg(all(test, feature = "native-probe-observer"))]
        let archive_observer = matches!(&result, RepositoryWorkspaceResult::Archive(_))
            .then(capture)
            .flatten();
        #[cfg(all(test, feature = "native-probe-observer"))]
        let archive_span = archive_observer
            .as_ref()
            .and_then(|observer| observer.workspace_progress_span(Stage::ArchiveSnapshot));
        // Result (which can own a newly captured body) precedes incoming
        // candidates, including capture refusal before completion is entered.
        struct CompletionInput {
            result: RepositoryWorkspaceResult,
            incoming: IncomingOperation,
        }
        let mut input = CompletionInput { result, incoming };
        check(scope, active)?;
        // Capture consumes the operation-local wrapper. The transcript owns
        // the source dependencies that completion still needs.
        let sources = match self.link_sources.take() {
            Some(sources) => sources,
            None => SourceLinkSet::empty(&self.builder.resources, scope, active)?,
        };
        #[cfg(all(test, feature = "native-probe-observer"))]
        use crate::runtime::probe_observer::snapshot_work::Phase;
        #[cfg(all(test, feature = "native-probe-observer"))]
        use crate::runtime::probe_observer::snapshot_work::span;
        #[cfg(all(test, feature = "native-probe-observer"))]
        let capture = span(Phase::Capture, 0);
        let write_proof = match &writes {
            Some(CompletedWrites::Archive(receipt)) => {
                Some(snapshot::SnapshotWriteProof::archive(receipt))
            }
            Some(CompletedWrites::Filesystem(origin)) => snapshot::SnapshotWriteProof::filesystem(
                origin,
                &input.incoming.request,
                &input.result,
            ),
            None => None,
        };
        let transcript = &self.transcript.transcript;
        // Capture admits its own decoder for any actual packed comparison.
        // Rearm the command comparison workspace after rooted reads and
        // frame working storage retire.
        let capture_phase = workspace
            .as_deref_mut()
            .map(|workspace| workspace.physical_phase(&self.builder.resources))
            .transpose()?;
        let snapshot = snapshot::capture_with_candidates(
            &self.builder,
            transcript.current(),
            sources,
            &mut input.incoming.candidates,
            scope,
            active,
            write_proof.as_ref(),
            accepted.as_deref_mut(),
        )
        .map_err(|error| {
            error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SnapshotCapture)
        })?;
        // Capture's write witness stays live through the final backing check.
        // Its bitmap and credit retire before restoring command comparisons.
        drop(writes);
        #[cfg(all(test, feature = "native-probe-observer"))]
        drop(capture);
        if let Some(phase) = capture_phase {
            phase.finish().map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::SnapshotCaptureDecoderRestore,
                )
            })?;
        }
        #[cfg(all(test, feature = "native-probe-observer"))]
        let record = span(Phase::Record, 0);
        let next = snapshot
            .with_body_candidates(input.incoming.candidates)
            .complete_with_previous_credit(
                transcript,
                input.incoming.request,
                input.result,
                self.transcript.dependencies.clone(),
                active,
                Some(&mut self.transcript.credit),
                workspace,
                |completed| {
                    if let Some(accepted) = accepted {
                        accepted.reuse_archive_content_identity(completed, scope, active)?;
                    }
                    Ok(())
                },
            )?;
        // `next` now covers every shared immutable allocation. The prior
        // table and control remain separately covered until this assignment.
        self.transcript = next;
        #[cfg(all(test, feature = "native-probe-observer"))]
        drop(record);
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(archive_span) = archive_span {
            archive_span.finish();
        }
        Ok(self)
    }

    pub(super) fn complete_snapshot_covered(
        mut self,
        request: Arc<CoveredWorkspaceRequest>,
        result: RepositoryWorkspaceResult,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        workspace: &mut CommandComparisonWorkspace,
    ) -> Result<Self, PhysicalRootError> {
        let dependencies = if let Some(prior) = &self.transcript.dependencies {
            prior.merge(request.dependencies().owners(), &self.builder.resources)?
        } else {
            request.dependencies().clone()
        };
        if !dependencies.covers_transcript(self.transcript()) {
            return Err(PhysicalRootError::Reservation);
        }
        self.transcript.dependencies = Some(dependencies);
        let views = match request.operation() {
            RepositoryWorkspaceOperation::Execute(execute) => execute.read_views().views(),
            _ => return Err(PhysicalRootError::UnsupportedOperation),
        };
        self.link_sources = Some(SourceLinkSet::from_views(
            request.dependencies(),
            views,
            request.request().reservation().request_lease(),
            &self.builder.resources,
            scope,
            active,
        )?);
        let mut incoming = IncomingOperation {
            request: request.request().clone(),
            candidates: self.body_ledger().candidates()?,
        };
        if let Some(bodies) = request.body_candidates() {
            incoming.candidates.absorb(bodies, active)?;
        }
        incoming.cover(active)?;
        self.complete_snapshot(incoming, result, scope, active, None, None, Some(workspace))
    }
    pub(super) fn admit_link_sources(
        &mut self,
        sources: Arc<SourceLinkSet>,
    ) -> Result<(), PhysicalRootError> {
        if !sources
            .dependencies()
            .covers_state(self.transcript().current())
        {
            return Err(PhysicalRootError::Reservation);
        }
        let deps = match &self.transcript.dependencies {
            Some(old) => old.merge(sources.dependencies().owners(), &self.builder.resources)?,
            None => sources.dependencies().clone(),
        };
        self.transcript.dependencies = Some(deps);
        self.link_sources = Some(sources);
        Ok(())
    }

    /// Incoming operation/argv/source storage is producer-credited already.
    /// Exact completed requests replay without rewinding the actual current tree.
    /// All refusal, cancellation and partial mutation paths consume this owner.
    pub(super) fn apply(
        self,
        request: RepositoryWorkspaceRequest,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        self.check_scope(scope)?;
        check(scope, active)?;
        let candidates = self.body_ledger().candidates()?;
        self.apply_with_candidates(request, candidates, scope, active, None, None, None)
    }
    pub(super) fn apply_with_candidates(
        mut self,
        request: RepositoryWorkspaceRequest,
        candidates: NativeBodyCandidates,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        write_origin: Option<command::ArchiveWriteOrigin>,
        accepted: Option<&mut AcceptedBodyComparison<'_>>,
        mut workspace: Option<&mut CommandComparisonWorkspace>,
    ) -> Result<Self, PhysicalRootError> {
        let mut incoming = IncomingOperation {
            request,
            candidates,
        };
        self.check_scope(scope)?;
        check(scope, active)?;
        incoming.candidates.ledger().check_origin(
            &self.builder.resources,
            scope,
            &self.builder.reservation,
            active,
        )?;
        incoming.cover(active)?;
        if self.link_sources.is_none() {
            let sources = SourceLinkSet::empty(&self.builder.resources, scope, active)?;
            self.admit_link_sources(sources)?;
        }
        if filesystem_request_already_replayed(
            self.transcript(),
            &incoming.request,
            &self.builder.resources,
            scope,
            workspace.as_deref_mut(),
        )? {
            return Ok(self);
        }
        #[cfg(all(test, feature = "native-probe-observer"))]
        let observer = capture();
        #[cfg(all(test, feature = "native-probe-observer"))]
        let span = |stage| {
            observer
                .as_ref()
                .and_then(|observer| observer.workspace_progress_span(stage))
        };
        #[cfg(all(test, feature = "native-probe-observer"))]
        let operation = span(Stage::FilesystemOperation);
        // Replay has settled. Delete needs no decoder while its writable
        // backing, rooted traversal and mutation plan are live.
        let (delete_phase, mutation_workspace) = if matches!(
            incoming.request.operation(),
            RepositoryWorkspaceOperation::Delete(_)
        ) {
            let phase = workspace
                .as_deref_mut()
                .map(|workspace| workspace.physical_phase(&self.builder.resources))
                .transpose()?;
            (phase, None)
        } else {
            (None, workspace.as_deref_mut())
        };
        let mut captured_read = None;
        let result = {
            let mut scratch = self
                .builder
                .resources
                .reserve(IO_METADATA_SCRATCH, 3, 0)
                .map_err(|error| {
                    error.at_workspace_allocation(scope, WorkspaceAllocationPhase::OperationIo)
                })?;
            self.builder.check_writable_backing()?;
            if writes_filesystem(incoming.request.operation()) {
                self.builder
                    .check_archive_write_capacity(incoming.request.operation())?;
            }
            let io = RootIo::new(
                &self.builder.file,
                io_limits(self.builder.mode, &self.builder.reservation),
            )?;
            let running = || active() && scope.check().is_ok();
            match incoming.request.operation() {
                RepositoryWorkspaceOperation::File { path, body, mode }
                | RepositoryWorkspaceOperation::Template {
                    path, body, mode, ..
                } => {
                    // This streams the emitted body without reading a
                    // Template source or comparing either history operand.
                    let raw = body.raw_arc();
                    let decoders = if raw.is_some() {
                        WorkspaceDecoders::None
                    } else {
                        WorkspaceDecoders::Single
                    };
                    let _decode = WorkspaceDecoderCredit::admit(
                        mutation_workspace,
                        &self.builder.resources,
                        decoders,
                    )
                    .map_err(|error| {
                        error.at_workspace_allocation(
                            scope,
                            WorkspaceAllocationPhase::OperationWriteDecode,
                        )
                    })?;
                    let path = Path::new(path.as_str());
                    if let Some(parent) = path.parent() {
                        io.ensure_directory(parent, 0o777)?;
                    }
                    if let Some(raw) = raw {
                        io.write_file(
                            path,
                            raw,
                            *mode as u32,
                            WriteMode::ReplaceRegular,
                            &running,
                        )?;
                    } else {
                        io.write_file_chunks(
                            path,
                            body.len() as u64,
                            *mode as u32,
                            WriteMode::ReplaceRegular,
                            &running,
                            |visit| body.try_for_each_chunk(&mut |chunk| visit(chunk)),
                        )?;
                    }
                    RepositoryWorkspaceResult::Unit
                }
                RepositoryWorkspaceOperation::Read(path) => {
                    let sources = self
                        .link_sources
                        .as_ref()
                        .ok_or(PhysicalRootError::Reservation)?;
                    let read = routed::RouteRoots::new(
                        &self.builder.file,
                        self.transcript().current(),
                        sources,
                        &self.builder.resources,
                        scope,
                        active,
                    )
                    .read_with_body_candidates(path, &mut incoming.candidates)?;
                    let result = read.result();
                    captured_read = Some(read);
                    result
                }
                RepositoryWorkspaceOperation::Exists(path) => {
                    let sources = self
                        .link_sources
                        .as_ref()
                        .ok_or(PhysicalRootError::Reservation)?;
                    let exists = routed::RouteRoots::new(
                        &self.builder.file,
                        self.transcript().current(),
                        sources,
                        &self.builder.resources,
                        scope,
                        active,
                    )
                    .exists(path)?;
                    RepositoryWorkspaceResult::Exists(exists)
                }
                RepositoryWorkspaceOperation::Delete(path) => {
                    // The writable backing preflight has ended. Deletion owns
                    // the traversal scratch while this guard keeps the RootIo
                    // control and three native descriptor credits live.
                    scratch.shrink_retained_to(std::mem::size_of_val(&io))?;
                    let removed =
                        crate::runtime::repository_filesystem_progress::deletion::delete_at(
                            &io,
                            path,
                            &mut self.delete_work,
                            &running,
                            Some(scope),
                        )
                        .map_err(|error| {
                            let error = PhysicalRootError::Mutation(error);
                            if scope.reports_qualification_graph()
                                && matches!(scope.first_error(), Some(SourceServiceError::RetainedBytes { .. }))
                            {
                                error.with_source_cause(scope)
                            } else {
                                error
                            }
                        })?;
                    RepositoryWorkspaceResult::Delete(removed)
                }
                RepositoryWorkspaceOperation::Symlink { path, target, .. } => {
                    let sources = self
                        .link_sources
                        .as_ref()
                        .ok_or(PhysicalRootError::Reservation)?;
                    let proof =
                        sources.validate_absolute(&self.builder.reservation, path, target)?;
                    let path = Path::new(path.as_str());
                    if let Some(parent) = path.parent() {
                        io.ensure_directory(parent, 0o777)?;
                    }
                    io.symlink_validated_absolute(path, &proof)?;
                    RepositoryWorkspaceResult::Unit
                }
                RepositoryWorkspaceOperation::Archive(_)
                | RepositoryWorkspaceOperation::Execute(_) => {
                    return Err(PhysicalRootError::UnsupportedOperation);
                }
            }
        };
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(operation) = operation {
            operation.finish();
        }
        if let Some(phase) = delete_phase {
            check(scope, active)?;
            phase.finish().map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::OperationDecoderRestore,
                )
            })?;
        }
        #[cfg(all(test, feature = "native-probe-observer"))]
        let snapshot = span(Stage::FilesystemSnapshot);
        let completed = self.complete_snapshot(
            incoming,
            result,
            scope,
            active,
            write_origin.map(CompletedWrites::Filesystem),
            accepted,
            workspace,
        );
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(snapshot) = snapshot
            && completed.is_ok()
        {
            snapshot.finish();
        }
        drop(captured_read);
        completed
    }

    /// Exact immutable history equality, including the inline retention facts.
    /// The pointer checks are local proofs against this owned progress only.
    fn shares_transcript(&self, other: &RepositoryWorkspaceTranscript) -> bool {
        same_transcript_allocations(self.transcript(), other)
    }

    /// Metadata already paid by live native progress. Only an exact immutable
    /// alias in the same bank can use this proof.
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn shared_epoch_metadata_bytes(
        &self,
        other: &RepositoryWorkspaceTranscript,
        resources: &RepositoryRootResources,
    ) -> Option<usize> {
        let bytes = other.retention().metadata_bytes();
        (self.shares_transcript(other)
            && self.transcript.credit.covers_retained_bytes(resources, bytes))
        .then_some(bytes)
    }

    pub(super) fn shared_transcript_owned_bytes(
        &self,
        other: &RepositoryWorkspaceTranscript,
    ) -> Result<Option<usize>, PhysicalRootError> {
        if !self.shares_transcript(other) {
            return Ok(None);
        }
        let bytes = self
            .transcript()
            .body_covered_storage_partition()
            .map_err(PhysicalRootError::Protocol)?
            .owned_bytes();
        if bytes > self.transcript.credit.bytes.charged_bytes() {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(Some(bytes))
    }

    pub(super) fn transfer_transcript_bytes(
        &mut self,
        target: &mut ResourceCredit,
    ) -> Result<(), PhysicalRootError> {
        let mut empty = self.builder.resources.reserve_optional(0, 0, 0)?;
        std::mem::swap(&mut empty.bytes, &mut self.transcript.credit.bytes);
        if let Err((_, bytes)) = target.bytes.try_absorb(empty.bytes) {
            self.transcript.credit.bytes = bytes;
            return Err(PhysicalRootError::Resource);
        }
        Ok(())
    }

    pub(super) fn seal_shared_realization(
        self,
        realization: &RepositoryWorkspaceRealization,
        final_state_storage: Option<seal::FinalizedStateStorage>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        workspace: &mut CommandComparisonWorkspace,
    ) -> Result<Arc<RepositoryPhysicalRoot>, PhysicalRootError> {
        self.check_scope(scope)?;
        check(scope, active)?;
        if !self.shares_transcript(realization.transcript()) {
            return Err(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
            ));
        }
        // The caller has transferred the charged history into its retained
        // request. The shared final state needs no separate construction.
        let (deps, final_bodies) = self.seal_inputs(realization, active)?;
        self.builder.seal_with_body_coverage(
            realization,
            deps,
            final_bodies,
            final_state_storage,
            scope,
            active,
            Some(workspace),
        )
    }

    pub(super) fn seal_realization(
        self,
        realization: &RepositoryWorkspaceRealization,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        mut workspace: Option<&mut CommandComparisonWorkspace>,
    ) -> Result<Arc<RepositoryPhysicalRoot>, PhysicalRootError> {
        self.check_scope(scope)?;
        let resources = &self.builder.resources;
        let mut comparison = match workspace.as_deref_mut() {
            Some(workspace) => {
                ViewComparison::with_command_workspace(resources, scope, active, workspace)?
            }
            None => ViewComparison::new(resources, scope, active)?,
        };
        if !comparison.transcript_equal(self.transcript(), realization.transcript())? {
            return Err(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
            ));
        }
        self.check_scope(scope)?;
        let _realization_credit = self.realization_credit()?;
        let _terminal_credit = if Arc::ptr_eq(
            realization.transcript().current(),
            self.transcript().current(),
        ) {
            None
        } else {
            let bytes = realization
                .terminal_state_copy_storage_bytes()
                .map_err(PhysicalRootError::Protocol)?;
            Some(self.builder.resources.reserve(bytes, 0, 0)?)
        };
        // Preserve any existing SHA while selecting the native allocation graph.
        // Keep decoder working credit through canonicalized_for's full Eq.
        let canonical = realization
            .canonicalized_for(self.transcript())
            .map_err(PhysicalRootError::Protocol)?;
        drop(comparison);
        self.seal_canonical(canonical, _realization_credit, scope, active, workspace)
    }

    pub(super) fn seal(
        self,
        consumed_records: usize,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Arc<RepositoryPhysicalRoot>, PhysicalRootError> {
        self.check_scope(scope)?;
        let _realization_credit = self.realization_credit()?;
        let realization = self
            .transcript()
            .realize_for_seal(consumed_records)
            .map_err(PhysicalRootError::Protocol)?;
        self.seal_canonical(realization, _realization_credit, scope, active, None)
    }

    fn realization_credit(&self) -> Result<ResourceCredit, PhysicalRootError> {
        // The old complete transcript guard remains armed throughout this
        // borrowed clone. Prepay only its additional realization/cache storage.
        let full = self
            .transcript()
            .realization_body_covered_storage_partition()
            .map_err(PhysicalRootError::Protocol)?;
        let existing = self
            .transcript()
            .body_covered_storage_partition()
            .map_err(PhysicalRootError::Protocol)?;
        let (full, existing) = if let Some(deps) = &self.transcript.dependencies {
            if !deps.covers_transcript(self.transcript()) {
                return Err(PhysicalRootError::Reservation);
            }
            (full.owned_bytes(), existing.owned_bytes())
        } else {
            (
                full.total_bytes().map_err(PhysicalRootError::Protocol)?,
                existing
                    .total_bytes()
                    .map_err(PhysicalRootError::Protocol)?,
            )
        };
        self.builder.resources.reserve(
            full.checked_sub(existing)
                .ok_or(PhysicalRootError::Resource)?,
            0,
            0,
        )
    }

    fn seal_canonical(
        self,
        realization: RepositoryWorkspaceRealization,
        realization_credit: ResourceCredit,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        workspace: Option<&mut CommandComparisonWorkspace>,
    ) -> Result<Arc<RepositoryPhysicalRoot>, PhysicalRootError> {
        struct SealInput {
            // The realization borrows full historical allocations through its
            // transcript. Retire it before the progress graph and its credits.
            realization: RepositoryWorkspaceRealization,
            progress: RepositoryWorkspaceProgress,
            _credit: ResourceCredit,
        }
        let input = SealInput {
            realization,
            progress: self,
            _credit: realization_credit,
        };
        let (deps, final_bodies) = input.progress.seal_inputs(&input.realization, active)?;
        input.progress.builder.seal_with_body_coverage(
            &input.realization,
            deps,
            final_bodies,
            None,
            scope,
            active,
            workspace,
        )
    }

    fn seal_inputs(
        &self,
        realization: &RepositoryWorkspaceRealization,
        active: &dyn Fn() -> bool,
    ) -> Result<
        (
            Arc<NativeReadViewDependencies>,
            super::body_coverage::NativeBodySet,
        ),
        PhysicalRootError,
    > {
        let deps = match &self.transcript.dependencies {
            Some(deps) => deps.clone(),
            None => NativeReadViewDependencies::empty(&self.builder.resources, 0).map_err(|error| {
                error.at_workspace_allocation(
                    &self.scope,
                    WorkspaceAllocationPhase::FinalizationDependencies,
                )
            })?,
        };
        let bodies = realization
            .final_state()
            .entries()
            .iter()
            .filter_map(|entry| match entry.node() {
                RepositoryWorkspaceNode::File(body) => Some(body),
                _ => None,
            });
        let final_bodies = self
            .body_ledger()
            .final_set(bodies, active)
            .map_err(|error| {
                error.at_workspace_allocation(
                    &self.scope,
                    WorkspaceAllocationPhase::FinalizationBodyCoverage,
                )
            })?;
        Ok((deps, final_bodies))
    }
}

#[cfg(test)]
#[path = "repository_workspace_progress/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "repository_workspace_progress/archive_tests.rs"]
mod archive_tests;

#[path = "repository_workspace_command.rs"]
pub(super) mod command;
