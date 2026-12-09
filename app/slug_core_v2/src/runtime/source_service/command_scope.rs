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
        Self::validate(work_deadline, cleanup_deadline, limits)?;
        let bytes = command_control_bytes(&workspace)?;
        // Keep the allowance armed before Scope Arc/watch construction begins.
        let control = resources
            .reserve(bytes, 0, 0)
            .map_err(|_| SourceServiceError::Allocation)?;
        let mut scope = Self::new(workspace, work_deadline, cleanup_deadline, limits)?;
        Arc::get_mut(&mut scope)
            .expect("new command scope is uniquely owned")
            .command = Some(CommandScope {
            resources,
            work,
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
        let scope = Self::new_command_with_work_budget(
            self.workspace.clone(),
            self.work_deadline,
            self.cleanup_deadline,
            self.limits,
            command.work,
            command.resources.clone(),
        )?;
        Ok(PendingSourceStage {
            previous: self,
            scope,
        })
    }

    pub(in crate::runtime) fn command_resources(&self) -> Option<&Arc<RepositoryRootResources>> {
        self.command.as_ref().map(|command| &command.resources)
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

#[cfg(test)]
#[path = "command_scope_tests.rs"]
mod tests;
