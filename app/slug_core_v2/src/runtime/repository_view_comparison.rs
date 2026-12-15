//! Exact, cancellable comparison of foreign immutable workspace observations.
//! Pointer pairs only route a phase-local memo; a miss proves complete logical equality.
use std::collections::HashMap;
use std::hash::Hash;

use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::RepositorySourceSnapshotState;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceReadViewStateRef;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
use starlark_map::StarlarkHasherBuilder;

use super::*;

const MAX_PAIRS: usize = 131_072;
type StateKey = (u8, usize, usize);
enum ComparedState {
    Workspace {
        _state: Arc<RepositoryWorkspaceState>,
    },
    Source {
        _state: RepositorySourceSnapshotState,
    },
}
type BodyKey = (
    RepositoryWorkspaceBodyAllocation,
    RepositoryWorkspaceBodyAllocation,
);
type StateValue = (ComparedState, ComparedState, bool);
type BodyValue = (RepositoryWorkspaceBody, RepositoryWorkspaceBody, bool);
type Memo<K, V> = HashMap<K, V, StarlarkHasherBuilder>;

fn memo_allocation_bound<K, V>(capacity: usize) -> Result<usize, PhysicalRootError> {
    capacity
        .checked_mul(4 * (std::mem::size_of::<(K, V)>() + 1))
        .ok_or(PhysicalRootError::Resource)
}

fn reserve_memo_slot<K: Eq + Hash, V>(
    memo: &mut Memo<K, V>,
    capacity: &mut usize,
    credit: &mut ResourceCredit,
) -> Result<(), PhysicalRootError> {
    if memo.len() >= MAX_PAIRS {
        return Err(PhysicalRootError::Resource);
    }
    if memo.len() < memo.capacity() {
        return Ok(());
    }
    let next = capacity
        .checked_mul(2)
        .ok_or(PhysicalRootError::Resource)?
        .max(16)
        .max(memo.len() + 1)
        .min(MAX_PAIRS);
    let old_bytes = memo_allocation_bound::<K, V>(*capacity)?;
    let new_bytes = memo_allocation_bound::<K, V>(next)?;
    let retained_before = credit.bytes.charged_bytes();
    let retained_after = add(
        retained_before
            .checked_sub(old_bytes)
            .ok_or(PhysicalRootError::Resource)?,
        new_bytes,
    )?;
    // HashMap may hold the old and new tables during allocation. The other
    // memo and the decoding buffers already have their own live coverage.
    credit.grow_bytes(new_bytes)?;
    if memo.try_reserve(next - memo.len()).is_err() {
        credit.shrink_retained_to(retained_before)?;
        return Err(PhysicalRootError::Resource);
    }
    if memo.capacity() > next * 4 {
        return Err(PhysicalRootError::Resource);
    }
    credit.shrink_retained_to(retained_after)?;
    *capacity = next;
    Ok(())
}

fn compare_source_state_rows(
    left: &RepositorySourceSnapshotState,
    right: &RepositorySourceSnapshotState,
    check: impl Fn() -> Result<(), PhysicalRootError>,
) -> Result<bool, PhysicalRootError> {
    let mut equal =
        left.reservation() == right.reservation() && left.entries().len() == right.entries().len();
    if equal {
        for (a, b) in left.entries().iter().zip(right.entries()) {
            check()?;
            if a != b {
                equal = false;
                break;
            }
        }
    }
    check()?;
    Ok(equal)
}

struct NativeComparisonCoverage {
    _bodies: NativeBodyCandidates,
    _dependencies: Arc<NativeReadViewDependencies>,
    _credit: ResourceCredit,
}

/// Pairwise decoder credit owned by the exclusive workspace writer.
pub(super) struct CommandComparisonWorkspace {
    credit: ResourceCredit,
    phase: ComparisonPhase,
}

#[derive(Clone, Copy)]
enum ComparisonPhase {
    Ready,
    Parked,
    ParkedLoan,
    Physical { restore_ready: bool },
}

/// A synchronous borrow. An idle writer only pays while this guard lives.
#[repr(transparent)]
pub(super) struct CommandComparisonLoan<'a>(&'a mut CommandComparisonWorkspace);

const _: () = {
    type Guard = Option<CommandComparisonLoan<'static>>;
    type Pointer = Option<&'static mut CommandComparisonWorkspace>;
    assert!(std::mem::size_of::<Guard>() == std::mem::size_of::<Pointer>());
    assert!(std::mem::align_of::<Guard>() == std::mem::align_of::<Pointer>());
};

impl Drop for CommandComparisonLoan<'_> {
    fn drop(&mut self) {
        let workspace = &mut *self.0;
        if matches!(workspace.phase, ComparisonPhase::ParkedLoan) {
            // Zero is within every reservation. Returning credit allocates
            // nothing and cannot be refused by the bank.
            workspace
                .credit
                .bytes
                .shrink_to(0)
                .expect("zero fits the retained comparison reservation");
            workspace.phase = ComparisonPhase::Parked;
        }
    }
}

pub(super) enum WorkspaceDecoders {
    None,
    Single,
    InlineSingle,
    InlinePair,
    Pair,
}

impl WorkspaceDecoders {
    fn bytes(self) -> usize {
        match self {
            Self::None => 0,
            Self::Single => RepositoryWorkspaceBody::decode_scratch_bytes(),
            Self::InlineSingle => RepositoryWorkspaceBody::inline_range_comparison_scratch_bytes(),
            Self::InlinePair => RepositoryWorkspaceBody::inline_comparison_scratch_bytes(),
            Self::Pair => comparison_working_bytes(),
        }
    }
}

pub(super) enum WorkspaceDecoderCredit<'a> {
    Owned { _credit: ResourceCredit },
    Borrowed { _loan: CommandComparisonLoan<'a> },
}

impl<'a> WorkspaceDecoderCredit<'a> {
    /// Synchronous work can borrow the exclusive command allowance.
    /// Standalone operations pay for their simultaneous decoders.
    pub(super) fn admit(
        workspace: Option<&'a mut CommandComparisonWorkspace>,
        resources: &Arc<RepositoryRootResources>,
        decoders: WorkspaceDecoders,
    ) -> Result<Self, PhysicalRootError> {
        if let Some(workspace) = workspace {
            return Ok(Self::Borrowed {
                _loan: workspace.loan_for(resources, decoders)?,
            });
        }
        Ok(Self::Owned {
            _credit: resources.reserve(decoders.bytes(), 0, 0)?,
        })
    }

    /// Replay and completion use only inline body comparisons. Narrow a parked
    /// writer's loan while preserving Ready and standalone admission.
    pub(super) fn admit_inline_comparison(
        workspace: Option<&'a mut CommandComparisonWorkspace>,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Self, PhysicalRootError> {
        let decoders = if workspace.is_some() {
            WorkspaceDecoders::InlinePair
        } else {
            WorkspaceDecoders::Pair
        };
        Self::admit(workspace, resources, decoders)
    }

    pub(super) fn borrowed_retained_bytes(&self) -> usize {
        match self {
            Self::Owned { .. } => 0,
            Self::Borrowed { _loan } => _loan.0.credit.bytes.charged_bytes(),
        }
    }
}

#[must_use = "complete the physical phase before using command comparisons"]
pub(super) struct WorkspacePhysicalPhase<'a> {
    workspace: &'a mut CommandComparisonWorkspace,
    resources: &'a Arc<RepositoryRootResources>,
}

impl WorkspacePhysicalPhase<'_> {
    pub(super) fn finish(self) -> Result<(), PhysicalRootError> {
        // The consuming command resumes only after synchronous physical
        // work or a reaped helper retires. Restore its previous credit state.
        self.workspace.resume(self.resources)
    }
}

impl CommandComparisonWorkspace {
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn replay_credit(
        &self,
        bank: &RepositoryRootResources,
    ) -> Option<(&'static str, usize)> {
        if !self.credit.uses_retained_bank(bank) {
            return None;
        }
        let phase = match self.phase {
            ComparisonPhase::Ready => "ready",
            ComparisonPhase::Parked => "parked",
            ComparisonPhase::ParkedLoan => "loan",
            ComparisonPhase::Physical {
                restore_ready: true,
            } => "physical_ready",
            ComparisonPhase::Physical {
                restore_ready: false,
            } => "physical_parked",
        };
        Some((phase, self.credit.bytes.charged_bytes()))
    }

    pub(super) fn new(resources: &Arc<RepositoryRootResources>) -> Result<Self, PhysicalRootError> {
        Ok(Self {
            credit: resources.reserve(comparison_working_bytes(), 0, 0)?,
            phase: ComparisonPhase::Ready,
        })
    }

    #[cfg(any(test, all(target_arch = "x86_64", target_pointer_width = "64")))]
    pub(super) fn new_parked(
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Self, PhysicalRootError> {
        Ok(Self {
            credit: resources.reserve(0, 0, 0)?,
            phase: ComparisonPhase::Parked,
        })
    }

    pub(super) fn ready(
        &self,
        resources: &RepositoryRootResources,
    ) -> Result<bool, PhysicalRootError> {
        if !self.credit.uses_retained_bank(resources) {
            return Err(PhysicalRootError::Reservation);
        }
        match self.phase {
            ComparisonPhase::Ready
                if self.credit.bytes.charged_bytes() == comparison_working_bytes() =>
            {
                Ok(true)
            }
            ComparisonPhase::Parked if self.credit.bytes.charged_bytes() == 0 => Ok(false),
            _ => Err(PhysicalRootError::Reservation),
        }
    }

    /// An authorized replay retains no data under this decoder allowance.
    /// A subsequent comparison still makes its own admission before decoding.
    #[cfg(any(test, all(target_arch = "x86_64", target_pointer_width = "64")))]
    pub(super) fn park_after_replay(
        &mut self,
        resources: &RepositoryRootResources,
    ) -> Result<(), PhysicalRootError> {
        if self.ready(resources)? {
            self.credit.shrink_retained_to(0)?;
            self.phase = ComparisonPhase::Parked;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn loan(
        &mut self,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<CommandComparisonLoan<'_>, PhysicalRootError> {
        self.loan_for(resources, WorkspaceDecoders::Pair)
    }

    pub(super) fn loan_for(
        &mut self,
        resources: &Arc<RepositoryRootResources>,
        decoders: WorkspaceDecoders,
    ) -> Result<CommandComparisonLoan<'_>, PhysicalRootError> {
        let ready = self.ready(resources)?;
        let bytes = decoders.bytes();
        if !ready && bytes != 0 {
            self.credit = resources.reserve(bytes, 0, 0)?;
            self.phase = ComparisonPhase::ParkedLoan;
        }
        // A zero-byte borrow still owns the exclusive phase and bank check.
        Ok(CommandComparisonLoan(self))
    }

    pub(super) fn physical_phase<'a>(
        &'a mut self,
        resources: &'a Arc<RepositoryRootResources>,
    ) -> Result<WorkspacePhysicalPhase<'a>, PhysicalRootError> {
        let restore_ready = self.ready(resources)?;
        if restore_ready {
            self.credit.shrink_retained_to(0)?;
        }
        self.phase = ComparisonPhase::Physical { restore_ready };
        Ok(WorkspacePhysicalPhase { workspace: self, resources })
    }

    fn resume(
        &mut self,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<(), PhysicalRootError> {
        let ComparisonPhase::Physical { restore_ready } = self.phase else {
            return Err(PhysicalRootError::Reservation);
        };
        if !self.credit.uses_retained_bank(resources) || self.credit.bytes.charged_bytes() != 0 {
            return Err(PhysicalRootError::Reservation);
        }
        if restore_ready {
            *self = Self::new(resources)?;
        } else {
            self.phase = ComparisonPhase::Parked;
        }
        Ok(())
    }
}

fn comparison_working_bytes() -> usize {
    2 * RepositoryWorkspaceBody::decode_scratch_bytes()
}

pub(in crate::runtime) struct ViewComparison<'a> {
    states: Memo<StateKey, StateValue>,
    bodies: Memo<BodyKey, BodyValue>,
    state_capacity: usize,
    body_capacity: usize,
    scope: &'a SourceServiceScope,
    active: &'a dyn Fn() -> bool,
    #[cfg(test)]
    compared_bytes: usize,
    // Memo payloads above retire before incoming graph/control coverage. The
    // caller can retain this memo after a frontier-validation call returns.
    coverage: Vec<NativeComparisonCoverage>,
    credit: ResourceCredit,
    _command_workspace: Option<CommandComparisonLoan<'a>>,
}
impl<'a> ViewComparison<'a> {
    pub(in crate::runtime) const fn control_bytes() -> usize {
        std::mem::size_of::<Self>() + 256
    }

    pub(in crate::runtime) fn new(
        resources: &Arc<RepositoryRootResources>,
        scope: &'a SourceServiceScope,
        active: &'a dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        Self::admit(resources, scope, active, None)
    }

    pub(super) fn with_command_workspace(
        resources: &Arc<RepositoryRootResources>,
        scope: &'a SourceServiceScope,
        active: &'a dyn Fn() -> bool,
        workspace: &'a mut CommandComparisonWorkspace,
    ) -> Result<Self, PhysicalRootError> {
        Self::admit(resources, scope, active, Some(workspace))
    }

    fn admit(
        resources: &Arc<RepositoryRootResources>,
        scope: &'a SourceServiceScope,
        active: &'a dyn Fn() -> bool,
        command_workspace: Option<&'a mut CommandComparisonWorkspace>,
    ) -> Result<Self, PhysicalRootError> {
        if let Some(workspace) = command_workspace.as_ref() {
            workspace.ready(resources)?;
        }
        check(scope, active)?;
        let command_workspace = command_workspace
            .map(|workspace| workspace.loan_for(resources, WorkspaceDecoders::InlinePair))
            .transpose()?;
        // Operation/Read-result equality may decode without calling body_equal.
        // The state's synchronous hashing and comparisons use inline blocks.
        let working = if command_workspace.is_some() {
            0
        } else {
            comparison_working_bytes()
        };
        let credit = resources.reserve(add(Self::control_bytes(), working)?, 0, 0)?;
        Ok(Self {
            states: Memo::default(),
            bodies: Memo::default(),
            state_capacity: 0,
            body_capacity: 0,
            scope,
            active,
            #[cfg(test)]
            compared_bytes: 0,
            coverage: Vec::new(),
            credit,
            _command_workspace: command_workspace,
        })
    }
    pub(super) fn prepare_workspace_coverage(&mut self) -> Result<(), PhysicalRootError> {
        self.check()?;
        if self.coverage.len() == self.coverage.capacity() {
            let next = self
                .coverage
                .capacity()
                .checked_mul(2)
                .ok_or(PhysicalRootError::Resource)?
                .max(4);
            let bytes = next
                .checked_mul(std::mem::size_of::<NativeComparisonCoverage>())
                .ok_or(PhysicalRootError::Resource)?;
            let old_bytes =
                self.coverage.capacity() * std::mem::size_of::<NativeComparisonCoverage>();
            let retained_before = self.credit.bytes.charged_bytes();
            let retained_after = add(
                retained_before
                    .checked_sub(old_bytes)
                    .ok_or(PhysicalRootError::Resource)?,
                bytes,
            )?;
            self.credit.grow_bytes(bytes)?;
            if self
                .coverage
                .try_reserve_exact(next - self.coverage.len())
                .is_err()
            {
                self.credit.shrink_retained_to(retained_before)?;
                return Err(PhysicalRootError::Resource);
            }
            if self.coverage.capacity() > next {
                return Err(PhysicalRootError::Resource);
            }
            self.credit.shrink_retained_to(retained_after)?;
        }
        Ok(())
    }
    /// Called only after prepare, before any memo retains the incoming graph.
    /// This handoff cannot fail and retire guards ahead of caller-held payloads.
    pub(super) fn hold_workspace_coverage(
        &mut self,
        bodies: NativeBodyCandidates,
        dependencies: Arc<NativeReadViewDependencies>,
        credit: ResourceCredit,
    ) {
        assert!(self.coverage.len() < self.coverage.capacity());
        self.coverage.push(NativeComparisonCoverage {
            _bodies: bodies,
            _dependencies: dependencies,
            _credit: credit,
        });
    }
    fn check(&self) -> Result<(), PhysicalRootError> {
        check(self.scope, self.active)
    }
    fn state_slot(&mut self) -> Result<(), PhysicalRootError> {
        reserve_memo_slot(&mut self.states, &mut self.state_capacity, &mut self.credit)
    }
    fn body_slot(&mut self) -> Result<(), PhysicalRootError> {
        reserve_memo_slot(&mut self.bodies, &mut self.body_capacity, &mut self.credit)
    }
    fn body_equal(
        &mut self,
        left: &RepositoryWorkspaceBody,
        right: &RepositoryWorkspaceBody,
    ) -> Result<bool, PhysicalRootError> {
        self.check()?;
        if left.ptr_eq(right) {
            return Ok(true);
        }
        let key = (left.allocation_identity(), right.allocation_identity());
        if let Some((_, _, equal)) = self.bodies.get(&key) {
            return Ok(*equal);
        }
        self.body_slot()?;
        let equal = left.try_eq_while(right, |_bytes| {
            self.check()?;
            #[cfg(test)]
            {
                self.compared_bytes += _bytes;
            }
            Ok::<_, PhysicalRootError>(())
        })?;
        self.check()?;
        self.bodies
            .insert(key, (left.clone(), right.clone(), equal));
        Ok(equal)
    }
    pub(in crate::runtime) fn state_equal(
        &mut self,
        left: &Arc<RepositoryWorkspaceState>,
        right: &Arc<RepositoryWorkspaceState>,
    ) -> Result<bool, PhysicalRootError> {
        self.check()?;
        if Arc::ptr_eq(left, right) {
            return Ok(true);
        }
        let key = (0, Arc::as_ptr(left) as usize, Arc::as_ptr(right) as usize);
        if let Some((_, _, equal)) = self.states.get(&key) {
            return Ok(*equal);
        }
        let mut equal = left.reservation() == right.reservation()
            && left.mode() == right.mode()
            && left.source_bindings().len() == right.source_bindings().len()
            && left.entries().len() == right.entries().len();
        if equal {
            for (a, b) in left.source_bindings().iter().zip(right.source_bindings()) {
                self.check()?;
                equal = match (a.source_state(), b.source_state()) {
                    (Some(a), Some(b)) => self.source_state_equal(a, b)?,
                    _ => false,
                };
                if !equal {
                    break;
                }
            }
        }
        if equal {
            for (a, b) in left.entries().iter().zip(right.entries()) {
                self.check()?;
                if a.path() != b.path() || a.mode() != b.mode() {
                    equal = false;
                    break;
                }
                equal = match (a.node(), b.node()) {
                    (RepositoryWorkspaceNode::Directory, RepositoryWorkspaceNode::Directory) => {
                        true
                    }
                    (RepositoryWorkspaceNode::File(a), RepositoryWorkspaceNode::File(b)) => {
                        self.body_equal(a, b)?
                    }
                    (RepositoryWorkspaceNode::Link(a), RepositoryWorkspaceNode::Link(b)) => a == b,
                    _ => false,
                };
                if !equal {
                    break;
                }
            }
        }
        // A nested Source comparison can consume the last free slot.
        self.state_slot()?;
        self.check()?;
        self.states.insert(
            key,
            (
                ComparedState::Workspace {
                    _state: left.clone(),
                },
                ComparedState::Workspace {
                    _state: right.clone(),
                },
                equal,
            ),
        );
        Ok(equal)
    }
    /// One borrowed comparison of captured Source state uses its SHA256/size
    /// identity and ordered metadata. It needs neither body decoding nor a memo.
    pub(in crate::runtime) fn source_state_equal_once(
        left: &RepositorySourceSnapshotState,
        right: &RepositorySourceSnapshotState,
        scope: &SourceServiceScope,
        active: &dyn Fn() -> bool,
    ) -> Result<bool, PhysicalRootError> {
        check(scope, active)?;
        if left.same_allocation(right) {
            return Ok(true);
        }
        compare_source_state_rows(left, right, || check(scope, active))
    }

    /// Reuse an exact captured Source comparison within a larger view proof.
    pub(in crate::runtime) fn source_state_equal(
        &mut self,
        left: &RepositorySourceSnapshotState,
        right: &RepositorySourceSnapshotState,
    ) -> Result<bool, PhysicalRootError> {
        self.check()?;
        if left.same_allocation(right) {
            return Ok(true);
        }
        let key = (
            1,
            left.allocation_identity() as usize,
            right.allocation_identity() as usize,
        );
        if let Some((_, _, equal)) = self.states.get(&key) {
            return Ok(*equal);
        }
        self.state_slot()?;
        let equal = compare_source_state_rows(left, right, || self.check())?;
        self.states.insert(
            key,
            (
                ComparedState::Source {
                    _state: left.clone(),
                },
                ComparedState::Source {
                    _state: right.clone(),
                },
                equal,
            ),
        );
        Ok(equal)
    }
    pub(in crate::runtime) fn state_ref_equal(
        &mut self,
        left: RepositoryWorkspaceReadViewStateRef<'_>,
        right: RepositoryWorkspaceReadViewStateRef<'_>,
    ) -> Result<bool, PhysicalRootError> {
        self.check()?;
        match (left, right) {
            (
                RepositoryWorkspaceReadViewStateRef::Workspace(a),
                RepositoryWorkspaceReadViewStateRef::Workspace(b),
            ) => self.state_equal(a, b),
            (
                RepositoryWorkspaceReadViewStateRef::Source(a),
                RepositoryWorkspaceReadViewStateRef::Source(b),
            ) => self.source_state_equal(a, b),
            _ => Ok(false),
        }
    }
    pub(in crate::runtime) fn request_equal(
        &mut self,
        left: &RepositoryMaterializationRequest,
        right: &RepositoryMaterializationRequest,
    ) -> Result<bool, PhysicalRootError> {
        self.check()?;
        let equal = left.try_eq_with_states(right, &mut |a, b| self.state_ref_equal(a, b))?;
        self.check()?;
        Ok(equal)
    }
    pub(in crate::runtime) fn epoch_equal(
        &mut self,
        left: &slug_bzlmod_v2::RepositoryMaterializationResultEpoch,
        right: &slug_bzlmod_v2::RepositoryMaterializationResultEpoch,
    ) -> Result<bool, PhysicalRootError> {
        self.check()?;
        let equal = left.try_eq_with_states(right, &mut |a, b| self.state_ref_equal(a, b))?;
        self.check()?;
        Ok(equal)
    }
    pub(super) fn transcript_equal(
        &mut self,
        left: &RepositoryWorkspaceTranscript,
        right: &RepositoryWorkspaceTranscript,
    ) -> Result<bool, PhysicalRootError> {
        self.check()?;
        let equal = left.try_eq_with_states(right, &mut |a, b| self.state_ref_equal(a, b))?;
        self.check()?;
        Ok(equal)
    }
}

#[cfg(test)]
#[path = "repository_view_comparison/body_coverage_tests.rs"]
mod body_coverage_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn growth_retires_superseded_memo_credit_and_preserves_the_other_table() {
        let bank = super::super::tests::resources();
        let scope = super::super::tests::scope();
        let baseline = bank.snapshot().retained_bytes;
        let active = || true;
        {
            let mut comparison = ViewComparison::new(&bank, &scope, &active).unwrap();
            comparison.state_slot().unwrap();
            let other = bank.snapshot().retained_bytes;
            for ordinal in 0u32..256 {
                let bytes = ordinal.to_le_bytes().to_vec();
                let a: RepositoryWorkspaceBody = bytes.clone().into();
                let b: RepositoryWorkspaceBody = bytes.into();
                assert!(comparison.body_equal(&a, &b).unwrap());
            }
            assert_eq!(comparison.bodies.len(), 256);
            let memo =
                memo_allocation_bound::<BodyKey, BodyValue>(comparison.body_capacity).unwrap();
            assert_eq!(bank.snapshot().retained_bytes, other + memo);
        }
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }

    #[test]
    fn repeated_exact_body_pairs_are_compared_once_and_cancelled_hits_refuse() {
        let bank = super::super::tests::resources();
        let scope = super::super::tests::scope();
        let baseline = bank.snapshot().retained_bytes;
        let active = || true;
        {
            let mut comparison = ViewComparison::new(&bank, &scope, &active).unwrap();
            let a: RepositoryWorkspaceBody = vec![7; 128 * 1024].into();
            let b: RepositoryWorkspaceBody = vec![7; 128 * 1024].into();
            for _ in 0..128 {
                assert!(comparison.body_equal(&a, &b).unwrap());
            }
            assert_eq!(comparison.compared_bytes, a.len());
            assert_eq!(comparison.bodies.len(), 1);
            scope.cancel();
            assert!(matches!(
                comparison.body_equal(&a, &b),
                Err(PhysicalRootError::SourceService(
                    SourceServiceError::Cancelled
                ))
            ));
        }
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }
    #[test]
    fn body_comparison_checks_activity_between_chunks_and_refunds_failed_growth() {
        use std::cell::Cell;
        let bank = super::super::tests::resources();
        let scope = super::super::tests::scope();
        let baseline = bank.snapshot().retained_bytes;
        let polls = Cell::new(0usize);
        let active = || {
            let count = polls.get();
            polls.set(count + 1);
            count < 4
        };
        {
            let mut comparison = ViewComparison::new(&bank, &scope, &active).unwrap();
            let packed = || {
                let chunk = vec![7; 64 * 1024];
                let mut builder =
                    slug_bzlmod_v2::RepositoryWorkspaceBodyBuilder::new(4 * chunk.len()).unwrap();
                for _ in 0..4 {
                    builder.append(&chunk, &mut |_| Ok::<_, ()>(())).unwrap();
                }
                builder.finish().unwrap()
            };
            let (a, b) = (packed(), packed());
            assert!(matches!(
                comparison.body_equal(&a, &b),
                Err(PhysicalRootError::Inactive)
            ));
            assert!(comparison.compared_bytes < a.len());
            assert!(comparison.bodies.is_empty());
        }
        assert_eq!(bank.snapshot().retained_bytes, baseline);
        let working = 2 * RepositoryWorkspaceBody::decode_scratch_bytes();
        let tiny = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(working + 2048, 1, 1).unwrap(),
        )
        .unwrap();
        let initial = tiny.snapshot().retained_bytes;
        {
            let mut comparison = ViewComparison::new(&tiny, &scope, &|| true).unwrap();
            let admitted = tiny.snapshot().retained_bytes;
            assert_eq!(
                admitted,
                initial + working + std::mem::size_of::<ViewComparison<'_>>() + 256
            );
            let a: RepositoryWorkspaceBody = Arc::<[u8]>::from(b"a".as_slice()).into();
            let b: RepositoryWorkspaceBody = Arc::<[u8]>::from(b"a".as_slice()).into();
            assert!(matches!(
                comparison.body_equal(&a, &b),
                Err(error) if error.is_resource()
            ));
            assert!(comparison.bodies.is_empty());
            assert_eq!(tiny.snapshot().retained_bytes, admitted);
            assert_eq!(tiny.snapshot().peak_retained_bytes, admitted);
        }
        assert_eq!(tiny.snapshot().retained_bytes, initial);
    }
    #[test]
    fn prepaid_command_decoder_keeps_memo_admission_exact() {
        use slug_bzlmod_v2::REPOSITORY_WORKSPACE_BODY_CHUNK_BYTES;
        use slug_bzlmod_v2::RepositoryWorkspaceBodyBuilder;

        const LIMIT: usize = 2 * 1024 * 1024;
        let bank = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(LIMIT, 1, 1).unwrap(),
        )
        .unwrap();
        let scope = super::super::tests::scope();
        let baseline = bank.snapshot().retained_bytes;
        let mut workspace = CommandComparisonWorkspace::new(&bank).unwrap();
        let admitted = bank.snapshot().retained_bytes;
        let bytes = vec![7; 2 * REPOSITORY_WORKSPACE_BODY_CHUNK_BYTES];
        let mut builder = RepositoryWorkspaceBodyBuilder::new(bytes.len()).unwrap();
        for block in bytes.chunks(REPOSITORY_WORKSPACE_BODY_CHUNK_BYTES) {
            builder.append(block, &mut |_| Ok::<_, ()>(())).unwrap();
        }
        let packed = builder.finish().unwrap();
        assert!(packed.raw_arc().is_none());
        let raw = RepositoryWorkspaceBody::from(bytes);
        let room = std::mem::size_of::<ViewComparison<'_>>() + 256
            + memo_allocation_bound::<BodyKey, BodyValue>(16).unwrap();
        let pressure = bank.reserve(LIMIT - admitted - room, 0, 0).unwrap();
        let extra = bank.reserve(1, 0, 0).unwrap();
        {
            let mut comparison =
                ViewComparison::with_command_workspace(&bank, &scope, &|| true, &mut workspace)
                    .unwrap();
            assert!(matches!(
                comparison.body_equal(&packed, &raw),
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes, used, requested, limit,
                }) if used + requested == limit + 1
            ));
            assert!(comparison.bodies.is_empty());
        }
        drop(extra);
        assert!(matches!(
            ViewComparison::new(&bank, &scope, &|| true),
            Err(PhysicalRootError::ResourceLimit { .. })
        ));
        {
            let mut comparison =
                ViewComparison::with_command_workspace(&bank, &scope, &|| true, &mut workspace)
                    .unwrap();
            assert!(comparison.body_equal(&packed, &raw).unwrap());
            assert_eq!(comparison.compared_bytes, raw.len());
            assert_eq!(bank.snapshot().retained_bytes, LIMIT);
        }
        drop(pressure);
        assert_eq!(bank.snapshot().retained_bytes, admitted);
        drop(workspace);
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }

    #[test]
    fn parked_replay_comparison_credit_retires_with_each_decoder_loan() {
        const LIMIT: usize = 512 << 20;
        const FRONTIER_HEADROOM: usize = 29;
        const FRONTIER_QUOTE: usize = 708;
        let empty =
            RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 8, 1).unwrap())
                .unwrap();
        let baseline = empty.snapshot().retained_bytes;
        let full = empty.reserve(LIMIT - baseline, 0, 0).unwrap();
        let successor = CommandComparisonWorkspace::new_parked(&empty).unwrap();
        assert!(!successor.ready(&empty).unwrap());
        assert_eq!(empty.snapshot().retained_bytes, LIMIT);
        assert!(matches!(
            CommandComparisonWorkspace::new(&empty),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                ..
            })
        ));
        drop((successor, full));
        assert_eq!(empty.snapshot().retained_bytes, baseline);

        let decoder_bytes = comparison_working_bytes();
        assert_eq!(decoder_bytes, 582_688);

        for shortage in [0, 1] {
            let bank =
                RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 8, 1).unwrap())
                    .unwrap();
            let foreign = super::super::tests::resources();
            let baseline = bank.snapshot();
            let mut workspace = CommandComparisonWorkspace::new(&bank).unwrap();
            let pressure = bank
                .reserve(LIMIT - FRONTIER_HEADROOM - bank.snapshot().retained_bytes, 0, 0)
                .unwrap();
            let held = bank.snapshot();
            assert!(matches!(
                bank.reserve(FRONTIER_QUOTE, 0, 0),
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes,
                    used,
                    requested,
                    limit,
                }) if used + requested - limit == (FRONTIER_QUOTE - FRONTIER_HEADROOM) as u64
            ));
            assert!(matches!(
                workspace.park_after_replay(&foreign),
                Err(PhysicalRootError::Reservation)
            ));
            assert_eq!(bank.snapshot().retained_bytes, held.retained_bytes);

            workspace.park_after_replay(&bank).unwrap();
            workspace.park_after_replay(&bank).unwrap();
            let parked = bank.snapshot();
            assert_eq!(held.retained_bytes - parked.retained_bytes, decoder_bytes);
            assert_eq!(parked.native_fds, held.native_fds);
            assert_eq!(parked.backing_bytes, held.backing_bytes);
            assert!(matches!(
                workspace.loan(&foreign),
                Err(PhysicalRootError::Reservation)
            ));
            drop(bank.reserve(FRONTIER_QUOTE, 0, 0).unwrap());
            let phase = workspace.physical_phase(&bank).unwrap();
            assert!(matches!(
                phase.workspace.loan(&bank),
                Err(PhysicalRootError::Reservation)
            ));
            phase.finish().unwrap();
            assert_eq!(bank.snapshot().retained_bytes, parked.retained_bytes);

            let fitting = bank.reserve(FRONTIER_HEADROOM + shortage, 0, 0).unwrap();
            let before_loan = bank.snapshot().retained_bytes;
            if shortage == 0 {
                let loan = workspace.loan(&bank).unwrap();
                assert_eq!(bank.snapshot().retained_bytes, LIMIT);
                drop(loan);
            } else {
                assert!(matches!(
                    workspace.loan(&bank),
                    Err(PhysicalRootError::ResourceLimit {
                        bank: NativeResourceBank::RetainedBytes,
                        used,
                        requested,
                        limit,
                    }) if used + requested == limit + 1 && requested == decoder_bytes as u64
                ));
            }
            assert_eq!(bank.snapshot().retained_bytes, before_loan);
            drop(fitting);
            let loan = workspace.loan(&bank).unwrap();
            assert_eq!(bank.snapshot().retained_bytes, held.retained_bytes);
            drop(loan);
            assert_eq!(bank.snapshot().retained_bytes, parked.retained_bytes);

            // A failure after exact decoder admission must release the
            // temporary loan as the comparison constructor unwinds.
            let scope = super::super::tests::scope();
            let inline = RepositoryWorkspaceBody::inline_comparison_scratch_bytes();
            let only_decoder = bank
                .reserve(LIMIT - bank.snapshot().retained_bytes - inline, 0, 0)
                .unwrap();
            assert!(matches!(
                ViewComparison::with_command_workspace(&bank, &scope, &|| true, &mut workspace),
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes,
                    used,
                    requested,
                    limit,
                }) if used == limit && requested == ViewComparison::control_bytes() as u64
            ));
            assert_eq!(bank.snapshot().retained_bytes, LIMIT - inline);
            drop(only_decoder);
            drop((workspace, pressure));
            let retired = bank.snapshot();
            assert_eq!(retired.retained_bytes, baseline.retained_bytes);
            assert_eq!(retired.native_fds, baseline.native_fds);
            assert_eq!(retired.backing_bytes, baseline.backing_bytes);
        }
    }

    #[test]
    fn parked_write_decoder_quotes_preserve_exclusive_bank_and_phase() {
        const LIMIT: usize = 2 << 20;
        let bank =
            RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 4, 1).unwrap())
                .unwrap();
        let foreign = super::super::tests::resources();
        let baseline = bank.snapshot().retained_bytes;
        let mut workspace = CommandComparisonWorkspace::new_parked(&bank).unwrap();
        assert!(matches!(
            WorkspaceDecoderCredit::admit(Some(&mut workspace), &foreign, WorkspaceDecoders::None),
            Err(PhysicalRootError::Reservation)
        ));
        let phase = workspace.physical_phase(&bank).unwrap();
        assert!(matches!(
            WorkspaceDecoderCredit::admit(Some(&mut *phase.workspace), &bank, WorkspaceDecoders::None),
            Err(PhysicalRootError::Reservation)
        ));
        phase.finish().unwrap();

        let full = bank.reserve(LIMIT - baseline, 0, 0).unwrap();
        let zero =
            WorkspaceDecoderCredit::admit(Some(&mut workspace), &bank, WorkspaceDecoders::None)
                .unwrap();
        assert_eq!(zero.borrowed_retained_bytes(), 0);
        assert_eq!(bank.snapshot().retained_bytes, LIMIT);
        drop((zero, full));

        let single = RepositoryWorkspaceBody::decode_scratch_bytes();
        let fill = bank.reserve(LIMIT - baseline - single, 0, 0).unwrap();
        let extra = bank.reserve(1, 0, 0).unwrap();
        assert!(matches!(
            WorkspaceDecoderCredit::admit(Some(&mut workspace), &bank, WorkspaceDecoders::Single),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes, used, requested, limit,
            }) if used + requested == limit + 1 && requested == single as u64
        ));
        assert_eq!(bank.snapshot().retained_bytes, LIMIT - single + 1);
        drop(extra);
        assert!(matches!(
            workspace.loan(&bank),
            Err(PhysicalRootError::ResourceLimit { requested, .. })
                if requested == comparison_working_bytes() as u64
        ));
        let working =
            WorkspaceDecoderCredit::admit(Some(&mut workspace), &bank, WorkspaceDecoders::Single)
                .unwrap();
        assert_eq!(working.borrowed_retained_bytes(), single);
        assert_eq!(bank.snapshot().retained_bytes, LIMIT);
        drop(working);
        assert_eq!(bank.snapshot().retained_bytes, LIMIT - single);
        assert!(!workspace.ready(&bank).unwrap());
        drop((workspace, fill));
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }

    #[test]
    fn archive_seal_and_command_comparison_use_separate_phases() {
        check_physical_phase(407_625);
        check_physical_phase(374_130);
    }

    fn check_physical_phase(headroom: usize) {
        const LIMIT: usize = 512 * 1024 * 1024;
        const PHYSICAL_CONTROL: usize = 440_320;
        let bank =
            RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 50, 1).unwrap())
                .unwrap();
        let foreign = super::super::tests::resources();
        let initial = bank.snapshot().retained_bytes;
        let mut workspace = CommandComparisonWorkspace::new(&bank).unwrap();
        let fixed = bank
            .reserve(LIMIT - headroom - bank.snapshot().retained_bytes, 0, 0)
            .unwrap();

        assert!(matches!(
            bank.reserve(PHYSICAL_CONTROL, 50, 0),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                used,
                requested,
                limit,
            }) if used == (LIMIT - headroom) as u64
                && requested == PHYSICAL_CONTROL as u64
                && limit == LIMIT as u64
        ));
        assert!(matches!(
            workspace.loan(&foreign),
            Err(PhysicalRootError::Reservation)
        ));

        let phase = workspace.physical_phase(&bank).unwrap();
        assert!(matches!(
            phase.workspace.loan(&bank),
            Err(PhysicalRootError::Reservation)
        ));
        assert!(matches!(
            phase.workspace.resume(&foreign),
            Err(PhysicalRootError::Reservation)
        ));
        let worker = bank.reserve(PHYSICAL_CONTROL, 50, 0).unwrap();
        assert!(matches!(
            phase.workspace.resume(&bank),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                used,
                requested,
                limit,
            }) if used + requested == limit + (PHYSICAL_CONTROL - headroom) as u64
        ));
        assert!(matches!(
            phase.workspace.loan(&bank),
            Err(PhysicalRootError::Reservation)
        ));
        drop(worker);
        phase.finish().unwrap();
        workspace.loan(&bank).unwrap();
        assert_eq!(bank.snapshot().retained_bytes, LIMIT - headroom);
        assert_eq!(bank.snapshot().native_fds, 0);

        drop(fixed);
        drop(workspace);
        assert_eq!(bank.snapshot().retained_bytes, initial);
    }

    #[test]
    fn full_state_pairs_reuse_exact_body_proof_and_refuse_changed_metadata() {
        use slug_bzlmod_v2::RepositoryWorkspaceEntry;
        use slug_bzlmod_v2::RepositoryWorkspaceOperation;
        use slug_bzlmod_v2::RepositoryWorkspaceResult;
        let bank = super::super::tests::resources();
        let scope = super::super::tests::scope();
        let reservation = super::super::native_tests::reservation(
            std::path::Path::new("/workspace/compare"),
            3411,
        );
        let make = |mode| {
            let initial = RepositoryWorkspaceTranscript::new(reservation.clone(), 0o755).unwrap();
            let body: RepositoryWorkspaceBody = vec![8; 128 * 1024].into();
            let request = initial
                .request(RepositoryWorkspaceOperation::File {
                    path: "data".into(),
                    body: body.clone(),
                    mode,
                })
                .unwrap();
            initial
                .complete(
                    request,
                    RepositoryWorkspaceResult::Unit,
                    RepositoryWorkspaceMode::Archive,
                    vec![
                        RepositoryWorkspaceEntry::new(
                            "".into(),
                            0o755,
                            RepositoryWorkspaceNode::Directory,
                        )
                        .unwrap(),
                        RepositoryWorkspaceEntry::new(
                            "data".into(),
                            mode,
                            RepositoryWorkspaceNode::File(body),
                        )
                        .unwrap(),
                    ],
                )
                .unwrap()
                .current()
                .clone()
        };
        let a = make(0o644);
        let b = make(0o644);
        let changed = make(0o600);
        let baseline = bank.snapshot().retained_bytes;
        {
            let mut comparison = ViewComparison::new(&bank, &scope, &|| true).unwrap();
            for _ in 0..128 {
                assert!(comparison.state_equal(&a, &b).unwrap());
            }
            assert_eq!(comparison.states.len(), 1);
            assert_eq!(comparison.bodies.len(), 1);
            assert_eq!(comparison.compared_bytes, 128 * 1024);
            assert!(!comparison.state_equal(&a, &changed).unwrap());
            assert_eq!(comparison.compared_bytes, 128 * 1024);
        }
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }
}
