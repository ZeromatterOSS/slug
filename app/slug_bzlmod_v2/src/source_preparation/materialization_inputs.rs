//! Versioned active result associations published by the native workset owner.
use dice::DiceTransactionUpdater;
use starlark_map::small_set::SmallSet;

use super::*;
use crate::versioned_input;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(super) struct RepositoryMaterializationResultInputModeKey(NormalizedAbsolutePath);

impl RepositoryMaterializationResultInputModeKey {
    pub(super) async fn scoped(
        ctx: &mut DiceComputations<'_>,
        workspace: &NormalizedAbsolutePath,
    ) -> anyhow::Result<bool> {
        Ok(ctx.compute(&Self(workspace.dupe())).await?)
    }
}

impl fmt::Display for RepositoryMaterializationResultInputModeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "materialization-result-input-mode:{}", self.0)
    }
}

#[async_trait]
impl Key for RepositoryMaterializationResultInputModeKey {
    type Value = bool;

    async fn compute(&self, _: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        false
    }

    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        a == b
    }
}

type MaterializationSlot = Option<Arc<RepositoryMaterializationEpochEntry>>;
type MaterializationSlotResult = versioned_input::VersionedInput<MaterializationSlot>;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(super) struct RepositoryMaterializationResultInputKey(
    pub(super) RepositoryMaterializationRequestId,
);

impl fmt::Display for RepositoryMaterializationResultInputKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "materialization-result-input:{}", self.0.canonical_repo)
    }
}

impl RepositoryMaterializationResultInputKey {
    pub(super) async fn observe(
        ctx: &mut DiceComputations<'_>,
        id: &RepositoryMaterializationRequestId,
    ) -> anyhow::Result<MaterializationSlot> {
        versioned_input::observe(&Self(id.clone()), ctx).await
    }
}

#[async_trait]
impl Key for RepositoryMaterializationResultInputKey {
    type Value = MaterializationSlotResult;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _: &CancellationContext,
    ) -> MaterializationSlotResult {
        versioned_input::historical(self, ctx, None).await
    }

    fn equality(a: &MaterializationSlotResult, b: &MaterializationSlotResult) -> bool {
        versioned_input::equality(a, b)
    }

    fn validity(value: &MaterializationSlotResult) -> bool {
        value.is_ok()
    }
}

impl RepositoryMaterializationResultEpoch {
    #[doc(hidden)]
    pub fn active_repositories(&self) -> impl ExactSizeIterator<Item = &CanonicalRepoName> {
        self.entries.keys()
    }

    /// Stage the current workset and tombstones together. `staged` belongs to
    /// this workspace's native command and includes its prior accepted slots.
    #[doc(hidden)]
    pub fn inject_active_inputs(
        &self,
        updater: &mut DiceTransactionUpdater,
        staged: &mut SmallSet<CanonicalRepoName>,
    ) -> anyhow::Result<()> {
        self.stage_active_slots(updater, staged, None)?;
        updater.changed_to([(
            RepositoryMaterializationResultInputModeKey(self.workspace.dupe()),
            true,
        )])?;
        Ok(())
    }

    /// Stage changes from a confirmed scoped publication by the same command.
    /// Keep every claimed slot in `staged` so full recovery can revoke it.
    #[doc(hidden)]
    pub fn inject_active_input_delta(
        &self,
        updater: &mut DiceTransactionUpdater,
        staged: &mut SmallSet<CanonicalRepoName>,
        committed: &Self,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            committed.workspace == self.workspace,
            "foreign materialization baseline"
        );
        if Arc::ptr_eq(&committed.entries, &self.entries) {
            return Ok(());
        }
        self.stage_active_slots(updater, staged, Some(committed))
    }

    fn stage_active_slots(
        &self,
        updater: &mut DiceTransactionUpdater,
        staged: &mut SmallSet<CanonicalRepoName>,
        committed: Option<&Self>,
    ) -> anyhow::Result<()> {
        staged.extend(self.active_repositories().cloned());
        let updates = staged.iter().filter_map(|repository| {
            let desired = self.entries.get(repository);
            if committed.is_some_and(|epoch| epoch.entries.get(repository) == desired) {
                return None;
            }
            let id = RepositoryMaterializationRequestId {
                workspace: self.workspace.dupe(),
                canonical_repo: repository.clone(),
            };
            Some((
                RepositoryMaterializationResultInputKey(id),
                desired.cloned(),
            ))
        });
        versioned_input::stage(updater, updates)
    }
}
