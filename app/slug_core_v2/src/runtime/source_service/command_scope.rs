//! Fresh command acquisition control on the existing native retention bank.
//! The bank is shared across commands; a fresh scope never creates a new budget.
#[cfg(test)]
use std::num::NonZeroUsize;

use super::*;
use crate::runtime::repository_physical_root::NativeResourceBank;
use crate::runtime::repository_physical_root::PhysicalRootError;
use crate::runtime::repository_physical_root::RepositoryRootResources;
use crate::runtime::repository_physical_root::ResourceCredit;

/// Remaining cumulative work for a single request. A successor takes the
/// unused amounts after its predecessor loses acquisition authority.
#[derive(Clone, Copy)]
pub(in crate::runtime) struct SourceWorkBudget([u64; SourceCounter::ALL.len()]);

impl InstalledCommandClock {
    pub(in crate::runtime) fn reports_archive_retained_bank(self) -> bool {
        matches!(self, Self::BootstrapGraph | Self::BootstrapConfiguredGraph)
    }
}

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

impl SourceServiceError {
    pub(super) fn from_retained_reservation(error: PhysicalRootError) -> Self {
        match error {
            PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                used,
                requested,
                limit,
            } => Self::RetainedBytes {
                used,
                requested,
                limit,
            },
            _ => Self::Allocation,
        }
    }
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

    /// Own the clock fixed by the installed command profile.
    pub(in crate::runtime) fn new_installed_command(
        workspace: NormalizedAbsolutePath,
        limits: SourceServiceLimits,
        work: SourceWorkBudget,
        resources: Arc<RepositoryRootResources>,
        profile: InstalledCommandClock,
    ) -> Result<Arc<Self>, SourceServiceError> {
        let clock = SourceCommandClock::Installed(profile);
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
            .map_err(SourceServiceError::from_retained_reservation)?;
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
        self.check_acquisition()?;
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

    pub(in crate::runtime) fn allows_action_source_lookahead(&self) -> bool {
        match self.command.as_ref().map(|command| command.clock) {
            Some(SourceCommandClock::Installed(
                InstalledCommandClock::BootstrapGraph | InstalledCommandClock::BootstrapConfiguredGraph,
            )) => false,
            Some(SourceCommandClock::Installed(profile)) => {
                profile.uses_terminal_clock() || cfg!(feature = "installed-cquery-diagnostic")
            }
            _ => false,
        }
    }

    pub(in crate::runtime) fn bootstrap_graph_archive_bank(
        &self,
    ) -> Option<&Arc<RepositoryRootResources>> {
        let command = self.command.as_ref()?;
        match command.clock {
            SourceCommandClock::Installed(clock) if clock.reports_archive_retained_bank() => {
                Some(&command.resources)
            }
            _ => None,
        }
    }

    pub(in crate::runtime) fn reports_loading_query_work(&self) -> bool {
        matches!(
            self.command.as_ref().map(|command| command.clock),
            Some(SourceCommandClock::Installed(InstalledCommandClock::BootstrapGraph))
        )
    }

    pub(in crate::runtime) fn reports_qualification_graph(&self) -> bool {
        match self.command.as_ref().map(|command| command.clock) {
            Some(SourceCommandClock::Installed(
                InstalledCommandClock::Cquery
                | InstalledCommandClock::BootstrapBuild
                | InstalledCommandClock::BootstrapGraph
                | InstalledCommandClock::BootstrapConfiguredGraph,
            )) => true,
            Some(SourceCommandClock::Installed(_)) => cfg!(feature = "installed-cquery-diagnostic"),
            _ => false,
        }
    }

    pub(in crate::runtime) fn bootstrap_build_writer_stage(&self) -> Option<u64> {
        let command = self.command.as_ref()?;
        matches!(
            command.clock,
            SourceCommandClock::Installed(InstalledCommandClock::BootstrapBuild)
        )
        .then_some(command.retired_stages)
    }

    pub(in crate::runtime) fn installed_cquery_progress(&self) -> Option<(u64, u64)> {
        let command = self.command.as_ref()?;
        if !matches!(command.clock, SourceCommandClock::Installed(_)) {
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
                    .map_err(SourceServiceError::from_retained_reservation)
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
            self.previous.check_acquisition_locked(&mut state)?;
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
    let seconds = if cfg!(feature = "installed-cquery-diagnostic") {
        1_200
    } else {
        54
    };
    assert_installed_clock_survives_writer_handoff(InstalledCommandClock::Cquery, seconds);
}

#[test]
fn installed_bootstrap_clock_survives_writer_handoff_without_resetting_work() {
    assert_installed_clock_survives_writer_handoff(InstalledCommandClock::BootstrapBuild, 2_400);
}

#[test]
fn installed_bootstrap_graph_clock_survives_writer_handoff_without_resetting_work() {
    assert_installed_clock_survives_writer_handoff(InstalledCommandClock::BootstrapGraph, 1_200);
}

#[test]
fn installed_bootstrap_configured_graph_clock_survives_writer_handoff_without_resetting_work() {
    assert_installed_clock_survives_writer_handoff(
        InstalledCommandClock::BootstrapConfiguredGraph,
        2_400,
    );
}

#[cfg(test)]
fn assert_installed_clock_survives_writer_handoff(profile: InstalledCommandClock, seconds: u64) {
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;

    let workspace = NormalizedAbsolutePath::new("/installed-cquery-clock").unwrap();
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(1 << 20, 16, 1).unwrap())
            .unwrap();
    let limits = SourceServiceLimits::default();
    let start = Instant::now();
    let scope = SourceServiceScope::new_installed_command(
        workspace.clone(),
        limits,
        SourceWorkBudget::staged_cquery_qualification(),
        resources.clone(),
        profile,
    )
    .unwrap();
    let diagnostic = cfg!(feature = "installed-cquery-diagnostic");
    let allows_lookahead = match profile {
        InstalledCommandClock::BootstrapBuild => true,
        InstalledCommandClock::BootstrapGraph | InstalledCommandClock::BootstrapConfiguredGraph => {
            false
        }
        _ => diagnostic,
    };
    let reports_graph = matches!(
        profile,
        InstalledCommandClock::Cquery
            | InstalledCommandClock::BootstrapBuild
            | InstalledCommandClock::BootstrapGraph
            | InstalledCommandClock::BootstrapConfiguredGraph
    ) || diagnostic;
    assert_eq!(scope.allows_action_source_lookahead(), allows_lookahead);
    assert_eq!(scope.reports_qualification_graph(), reports_graph);
    let bootstrap_build = matches!(profile, InstalledCommandClock::BootstrapBuild);
    assert_eq!(
        scope.bootstrap_build_writer_stage(),
        bootstrap_build.then_some(0)
    );
    let work = scope.work_deadline();
    let cleanup = scope.cleanup_deadline();
    let expected = Duration::from_secs(seconds);
    assert!((start + expected..=Instant::now() + expected).contains(&work));
    assert_eq!(cleanup - work, Duration::from_secs(3));
    let clock = SourceCommandClock::Installed(profile);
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
    let ordinary_work = Instant::now() + Duration::from_secs(27);
    let ordinary = SourceServiceScope::new_command(
        workspace.clone(),
        ordinary_work,
        ordinary_work + Duration::from_secs(3),
        limits,
        resources.clone(),
    )
    .unwrap();
    assert!(!ordinary.allows_action_source_lookahead());
    assert!(!ordinary.reports_qualification_graph());
    assert!(ordinary.bootstrap_build_writer_stage().is_none());
    assert!(ordinary.installed_cquery_progress().is_none());
    drop(ordinary);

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
    assert_eq!(successor.allows_action_source_lookahead(), allows_lookahead);
    assert_eq!(successor.reports_qualification_graph(), reports_graph);
    assert_eq!(
        successor.bootstrap_build_writer_stage(),
        bootstrap_build.then_some(1)
    );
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

#[tokio::test]
async fn terminal_source_permit_is_lexical_and_shares_the_preparation_bank() {
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;

    let workspace = NormalizedAbsolutePath::new("/terminal-clock").unwrap();
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(1 << 20, 16, 1).unwrap())
            .unwrap();
    let limits = SourceServiceLimits::default();
    let preparation = Instant::now() + Duration::from_millis(250);
    let cleanup = preparation + SourceCommandClock::CLEANUP;
    let scope_for = |clock| {
        SourceServiceScope::new_owned_command(
            workspace.clone(),
            preparation,
            cleanup,
            limits,
            SourceWorkBudget::staged_cquery_qualification().with_limit(
                SourceCounter::SourceAttempts,
                std::num::NonZeroU64::new(2).unwrap(),
            ),
            resources.clone(),
            clock,
        )
        .unwrap()
    };
    let ordinary = scope_for(SourceCommandClock::Default);
    assert!(matches!(
        ordinary.admit_terminal_with_work(Duration::from_secs(1)),
        Err(SourceServiceError::UnsupportedSourceOwner)
    ));
    for profile in [
        InstalledCommandClock::Cquery,
        InstalledCommandClock::BootstrapGraph,
        InstalledCommandClock::BootstrapConfiguredGraph,
    ] {
        let scope = scope_for(SourceCommandClock::Installed(profile));
        assert!(matches!(
            scope.admit_terminal_with_work(Duration::from_secs(1)),
            Err(SourceServiceError::UnsupportedSourceOwner)
        ));
    }
    let bootstrap_clock = SourceCommandClock::Installed(InstalledCommandClock::BootstrapBuild);
    let scope = scope_for(bootstrap_clock);
    let maximum = crate::runtime::MAX_BOOTSTRAP_ACTIONS;
    let actions = maximum + 1;
    assert!(matches!(
        scope.admit_terminal(NonZeroUsize::new(actions).unwrap()),
        Err(SourceServiceError::BootstrapActionPlanLimit { actions: rejected, maximum: bound })
            if rejected == actions && bound == maximum
    ));
    assert!(scope.check_acquisition().is_ok());
    let largest = scope_for(bootstrap_clock);
    let start = Instant::now();
    let largest_permit = largest
        .admit_terminal(NonZeroUsize::new(maximum).unwrap())
        .unwrap();
    let work = Duration::from_secs(4_396);
    assert!((start + work..=Instant::now() + work).contains(&largest_permit.work_deadline()));
    assert_eq!(
        largest_permit.cleanup_deadline() - largest_permit.work_deadline(),
        Duration::from_secs(3)
    );
    let late = scope_for(bootstrap_clock);
    let expired_terminal = scope_for(bootstrap_clock);
    let expired = expired_terminal
        .admit_terminal_with_work(Duration::ZERO)
        .unwrap();
    assert_eq!(
        expired.run_sync(|| expired_terminal.check()),
        Err(SourceServiceError::WorkDeadline)
    );
    assert_eq!(
        expired_terminal.first_error(),
        Some(SourceServiceError::WorkDeadline)
    );
    let (start, started) = tokio::sync::oneshot::channel();
    let raw_scope = scope.clone();
    let raw_wait = tokio::spawn(async move {
        raw_scope
            .during(Duration::from_secs(2), async {
                start.send(()).unwrap();
                std::future::pending::<Result<(), SourceServiceError>>().await
            })
            .await
    });
    started.await.unwrap();
    let pending = scope.prepare_successor_stage().unwrap();
    scope.charge(SourceCounter::SourceAttempts, 1).unwrap();
    let permit = scope
        .admit_terminal_with_work(Duration::from_secs(2))
        .unwrap();
    assert!(permit.belongs_to(&scope));
    assert!(!permit.belongs_to(&late));
    assert_eq!(
        permit.cleanup_deadline() - permit.work_deadline(),
        SourceCommandClock::CLEANUP
    );
    assert_eq!(scope.work_deadline(), preparation);
    assert!(scope.is_cancelled());
    assert!(scope.terminal_permit().is_none());
    assert_eq!(scope.check(), Err(SourceServiceError::AcquisitionClosed));
    assert_eq!(scope.first_error(), None);

    tokio::time::sleep_until(preparation.into()).await;
    assert_eq!(
        raw_wait.await.unwrap(),
        Err(SourceServiceError::AcquisitionClosed)
    );
    assert_eq!(scope.first_error(), None);
    assert!(matches!(
        late.admit_terminal_with_work(Duration::from_secs(2)),
        Err(SourceServiceError::WorkDeadline)
    ));
    permit
        .run(async {
            assert_eq!(scope.work_deadline(), permit.work_deadline());
            assert_eq!(scope.cleanup_deadline(), permit.cleanup_deadline());
            assert!(!scope.is_cancelled());
            assert!(late.terminal_permit().is_none());
            let captured = scope.terminal_permit().unwrap();
            assert!(matches!(
                pending.activate(),
                Err(SourceServiceError::AcquisitionClosed)
            ));
            assert!(matches!(
                scope.prepare_successor_stage(),
                Err(SourceServiceError::AcquisitionClosed)
            ));
            assert!(matches!(
                scope.admit_terminal_with_work(Duration::from_secs(2)),
                Err(SourceServiceError::AcquisitionClosed)
            ));
            assert_eq!(
                scope.check_network(),
                Err(SourceServiceError::AcquisitionClosed)
            );
            assert_eq!(
                scope.check_closed_export(),
                Err(SourceServiceError::AcquisitionClosed)
            );
            for counter in [
                SourceCounter::RegistryAttempts,
                SourceCounter::RegistryBytes,
                SourceCounter::TransferBytes,
                SourceCounter::WrittenBytes,
            ] {
                assert_eq!(
                    scope.charge(counter, 1),
                    Err(SourceServiceError::AcquisitionClosed)
                );
            }
            let cross_thread = scope.clone();
            tokio::task::spawn_blocking(move || {
                assert_eq!(
                    cross_thread.check(),
                    Err(SourceServiceError::AcquisitionClosed)
                );
                captured.run_sync(|| cross_thread.check()).unwrap();
            })
            .await
            .unwrap();
            scope
                .during(Duration::from_secs(1), async { Ok(()) })
                .await
                .unwrap();
            assert_eq!(scope.first_error(), None);
            scope.charge(SourceCounter::SourceAttempts, 1).unwrap();
            assert_eq!(scope.snapshot().source_attempts, 2);
            assert_eq!(
                scope.charge(SourceCounter::SourceAttempts, 1),
                Err(SourceServiceError::Limit(SourceCounter::SourceAttempts))
            );
            scope.during_cleanup(async { Ok(()) }).await.unwrap();
        })
        .await;
    assert!(scope.terminal_permit().is_none());
    assert_eq!(
        scope.during_cleanup(async { Ok(()) }).await,
        Err(SourceServiceError::AcquisitionClosed)
    );
}

#[cfg(test)]
#[path = "command_scope_tests.rs"]
mod tests;
