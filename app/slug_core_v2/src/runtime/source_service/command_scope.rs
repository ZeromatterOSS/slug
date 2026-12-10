//! Fresh command acquisition control on the existing native retention bank.
//! The bank is shared across commands; a fresh scope never creates a new budget.
use super::*;
use crate::runtime::repository_physical_root::RepositoryRootResources;
use crate::runtime::repository_physical_root::ResourceCredit;

/// Remaining cumulative work for a single request. A successor takes the
/// unused amounts after its predecessor loses acquisition authority.
#[derive(Clone, Copy)]
pub(in crate::runtime) struct SourceWorkBudget([u64; SourceCounter::ALL.len()]);

impl From<SourceServiceLimits> for SourceWorkBudget {
    fn from(limits: SourceServiceLimits) -> Self {
        Self(SourceCounter::ALL.map(|counter| limits.maximum(counter)))
    }
}

impl SourceWorkBudget {
    /// Cumulative allowance carried across the protected cquery writer stages.
    pub(in crate::runtime) fn staged_cquery_qualification() -> Self {
        let mut work = Self::from(SourceServiceLimits::default());
        work.0[SourceCounter::SourceAttempts as usize] = 512;
        work.0[SourceCounter::DecodedBytes as usize] = 6 << 30;
        work.0[SourceCounter::WrittenBytes as usize] = 6 << 30;
        work
    }

    pub(super) fn remaining(&self, counter: SourceCounter) -> u64 {
        self.0[counter as usize]
    }

    #[cfg(test)]
    pub(in crate::runtime) fn with_limit(
        mut self,
        counter: SourceCounter,
        limit: std::num::NonZeroU64,
    ) -> Self {
        self.0[counter as usize] = limit.get();
        self
    }

    fn debit(&mut self, counters: &mut SourceServiceCounters) -> Result<(), SourceServiceError> {
        for (counter, remaining) in SourceCounter::ALL.into_iter().zip(&mut self.0) {
            *remaining = remaining
                .checked_sub(*counters.slot(counter))
                .ok_or(SourceServiceError::Overflow(counter))?;
        }
        Ok(())
    }
}

pub(super) struct CommandScope {
    pub(super) resources: Arc<RepositoryRootResources>,
    pub(super) work: SourceWorkBudget,
    pub(super) clock: SourceCommandClock,
    pub(super) retired_stages: u64,
    retired_source_attempts: u64,
    // The scope payload and bank reference retire before their control credit.
    _control: ResourceCredit,
}

impl SourceServiceScope {
    pub(in crate::runtime) fn new_command(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
        resources: Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, SourceServiceError> {
        Self::new_command_with_work_budget(
            workspace,
            work_deadline,
            cleanup_deadline,
            limits,
            limits.into(),
            resources,
        )
    }

    pub(in crate::runtime) fn new_command_with_work_budget(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
        work: SourceWorkBudget,
        resources: Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, SourceServiceError> {
        Self::new_owned_command(
            workspace,
            work_deadline,
            cleanup_deadline,
            limits,
            work,
            resources,
            SourceCommandClock::Default,
        )
    }

    /// Own the installed cquery clock fixed by the build profile.
    pub(in crate::runtime) fn new_installed_cquery_command(
        workspace: NormalizedAbsolutePath,
        limits: SourceServiceLimits,
        work: SourceWorkBudget,
        resources: Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, SourceServiceError> {
        let clock = SourceCommandClock::InstalledCqueryQualification;
        let work_deadline = Instant::now() + clock.work();
        Self::new_owned_command(
            workspace,
            work_deadline,
            work_deadline + SourceCommandClock::CLEANUP,
            limits,
            work,
            resources,
            clock,
        )
    }

    fn new_owned_command(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
        work: SourceWorkBudget,
        resources: Arc<RepositoryRootResources>,
        clock: SourceCommandClock,
    ) -> Result<Arc<Self>, SourceServiceError> {
        Self::validate(work_deadline, cleanup_deadline, limits, clock)?;
        let bytes = command_control_bytes(&workspace)?;
        // Keep the allowance armed before Scope Arc/watch construction begins.
        let control = resources
            .reserve(bytes, 0, 0)
            .map_err(|_| SourceServiceError::Allocation)?;
        let mut scope =
            Self::new_with_clock(workspace, work_deadline, cleanup_deadline, limits, clock)?;
        Arc::get_mut(&mut scope)
            .expect("new command scope is uniquely owned")
            .command = Some(CommandScope {
            resources,
            work,
            clock,
            retired_stages: 0,
            retired_source_attempts: 0,
            _control: control,
        });
        Ok(scope)
    }
    pub(in crate::runtime) fn prepare_successor_stage(
        &self,
    ) -> Result<PendingSourceStage<'_>, SourceServiceError> {
        let command = self
            .command
            .as_ref()
            .ok_or(SourceServiceError::ForeignScope)?;
        self.check()?;
        let scope = Self::new_owned_command(
            self.workspace.clone(),
            self.work_deadline,
            self.cleanup_deadline,
            self.limits,
            command.work,
            command.resources.clone(),
            command.clock,
        )?;
        Ok(PendingSourceStage {
            previous: self,
            scope,
        })
    }

    pub(in crate::runtime) fn command_resources(&self) -> Option<&Arc<RepositoryRootResources>> {
        self.command.as_ref().map(|command| &command.resources)
    }

    pub(in crate::runtime) fn installed_cquery_progress(&self) -> Option<(u64, u64)> {
        let command = self.command.as_ref()?;
        if !matches!(
            command.clock,
            SourceCommandClock::InstalledCqueryQualification
        ) {
            return None;
        }
        Some((
            command.retired_stages,
            command.retired_source_attempts + self.snapshot().source_attempts,
        ))
    }

    #[cfg(all(test, feature = "native-probe-observer"))]
    pub(in crate::runtime) fn source_attempt_budget_at_refusal(&self) -> Option<(u64, u64, u64)> {
        let command = self.command.as_ref()?;
        let state = self.state();
        let counter = SourceCounter::SourceAttempts;
        (state.first == Some(SourceServiceError::Limit(counter))).then_some((
            state.counters.source_attempts,
            self.limits.maximum(counter),
            command.work.remaining(counter),
        ))
    }

    pub(super) fn reserve_command_bytes(
        &self,
        bytes: usize,
    ) -> Result<Option<ResourceCredit>, SourceServiceError> {
        self.command
            .as_ref()
            .map(|command| {
                command
                    .resources
                    .reserve(bytes, 0, 0)
                    .map_err(|_| SourceServiceError::Allocation)
            })
            .transpose()
    }
}

/// Prepaid successor whose scope stays private until the exact previous
/// scope is retired and its charge counters are final.
pub(in crate::runtime) struct PendingSourceStage<'a> {
    previous: &'a SourceServiceScope,
    scope: Arc<SourceServiceScope>,
}

impl PendingSourceStage<'_> {
    pub(in crate::runtime) fn activate(
        mut self,
    ) -> Result<Arc<SourceServiceScope>, SourceServiceError> {
        let successor = Arc::get_mut(&mut self.scope)
            .expect("pending stage is uniquely owned")
            .command
            .as_mut()
            .expect("pending stage has a bank");
        {
            let mut state = self.previous.state();
            self.previous.check_locked(&mut state, false)?;
            successor.work.debit(&mut state.counters)?;
            let previous = self.previous.command.as_ref().expect("staged native scope");
            successor.retired_stages = previous.retired_stages + 1;
            successor.retired_source_attempts =
                previous.retired_source_attempts + state.counters.source_attempts;
            SourceServiceScope::poison_locked(
                &mut state,
                SourceServiceError::Cancelled,
                SourceTimeoutOrigin::unattributed(),
            );
        }
        self.previous.cancelled.send_replace(true);
        Ok(self.scope)
    }
}

fn command_control_bytes(workspace: &NormalizedAbsolutePath) -> Result<usize, SourceServiceError> {
    let allocation = std::alloc::Layout::new::<[usize; 2]>()
        .extend(std::alloc::Layout::new::<SourceServiceScope>())
        .map_err(|_| SourceServiceError::Allocation)?
        .0
        .pad_to_align()
        .size();
    // Pinned Tokio 1.53.1 watch::Shared<bool> is one Arc containing a RwLock,
    // state/ref-count atomics, eight Notify shards and one sender Notify.
    // Sixteen Notify/usize slots conservatively include that fixed control and
    // its Arc/alignment. Waiter futures retain their own enclosing IO owners.
    let watch = 16 * std::mem::size_of::<tokio::sync::Notify>()
        + std::mem::size_of::<std::sync::RwLock<bool>>()
        + 16 * std::mem::size_of::<usize>();
    allocation
        .checked_add(watch)
        .and_then(|bytes| bytes.checked_add(workspace.retained_storage_bytes()?))
        .ok_or(SourceServiceError::Allocation)
}

#[test]
fn installed_cquery_clock_survives_writer_handoff_without_resetting_work() {
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;

    let workspace = NormalizedAbsolutePath::new("/installed-cquery-clock").unwrap();
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(1 << 20, 16, 1).unwrap())
            .unwrap();
    let limits = SourceServiceLimits::default();
    let start = Instant::now();
    let scope = SourceServiceScope::new_installed_cquery_command(
        workspace.clone(),
        limits,
        SourceWorkBudget::staged_cquery_qualification(),
        resources.clone(),
    )
    .unwrap();
    let work = scope.work_deadline();
    let cleanup = scope.cleanup_deadline();
    let expected = if cfg!(feature = "installed-cquery-diagnostic") {
        Duration::from_secs(1_200)
    } else {
        Duration::from_secs(54)
    };
    assert!((start + expected..=Instant::now() + expected).contains(&work));
    assert_eq!(cleanup - work, Duration::from_secs(3));
    let clock = SourceCommandClock::InstalledCqueryQualification;
    let overshoot = Instant::now() + expected + Duration::from_secs(1);
    assert!(matches!(
        SourceServiceScope::new_with_clock(
            workspace.clone(),
            overshoot,
            overshoot + Duration::from_secs(3),
            limits,
            clock,
        ),
        Err(SourceServiceError::InvalidLimits)
    ));
    assert!(matches!(
        SourceServiceScope::new_with_clock(
            workspace.clone(),
            work,
            cleanup + Duration::from_secs(1),
            limits,
            clock,
        ),
        Err(SourceServiceError::InvalidLimits)
    ));
    let ordinary_overshoot = Instant::now() + Duration::from_secs(28);
    let ordinary_cleanup = ordinary_overshoot + Duration::from_secs(3);
    assert!(matches!(
        SourceServiceScope::new_command(
            workspace.clone(),
            ordinary_overshoot,
            ordinary_cleanup,
            limits,
            resources,
        ),
        Err(SourceServiceError::InvalidLimits)
    ));
    assert!(matches!(
        SourceServiceScope::for_repository_helper(workspace, ordinary_overshoot, ordinary_cleanup),
        Err(SourceServiceError::InvalidLimits)
    ));

    scope.charge(SourceCounter::SourceAttempts, 8).unwrap();
    let successor = scope.prepare_successor_stage().unwrap().activate().unwrap();
    assert_eq!(successor.work_deadline(), work);
    assert_eq!(successor.cleanup_deadline(), cleanup);
    assert_eq!(successor.limits().source_attempts, limits.source_attempts);
    assert_eq!(successor.installed_cquery_progress(), Some((1, 8)));
    assert_eq!(
        successor
            .command
            .as_ref()
            .unwrap()
            .work
            .remaining(SourceCounter::SourceAttempts),
        504
    );
    assert_eq!(scope.check(), Err(SourceServiceError::Cancelled));
}

#[cfg(test)]
#[path = "command_scope_tests.rs"]
mod tests;
