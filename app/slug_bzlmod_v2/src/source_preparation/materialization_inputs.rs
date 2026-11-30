//! Versioned active result associations published by the native workset owner.
use dice::DiceTransactionUpdater;
use starlark_map::small_set::SmallSet;

use super::*;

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
type MaterializationSlotResult = Result<MaterializationSlot, Arc<anyhow::Error>>;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct MaterializationSlotPublishedKey(RepositoryMaterializationRequestId);

impl fmt::Display for MaterializationSlotPublishedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "materialization-slot-published:{}",
            self.0.canonical_repo
        )
    }
}

#[async_trait]
impl Key for MaterializationSlotPublishedKey {
    type Value = bool;

    async fn compute(&self, _: &mut DiceComputations, _: &CancellationContext) -> bool {
        false
    }

    fn equality(a: &bool, b: &bool) -> bool {
        a == b
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct MaterializationSlotHistoryKey(RepositoryMaterializationRequestId);

impl fmt::Display for MaterializationSlotHistoryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "materialization-slot-history:{}", self.0.canonical_repo)
    }
}

impl InjectedKey for MaterializationSlotHistoryKey {
    type Value = MaterializationSlot;

    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        a == b
    }
}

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
        ctx.compute(&Self(id.clone()))
            .await?
            .map_err(|error| anyhow::anyhow!(error))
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
        // Direct slot updates serve current reads. The per-slot marker stays
        // true after the first publication, including explicit tombstones.
        // This lets cold reads distinguish a historical value from an unset
        // slot while keeping dependencies local to this repository.
        let published = ctx
            .compute(&MaterializationSlotPublishedKey(self.0.clone()))
            .await
            .map_err(|error| Arc::new(error.into()))?;
        if !published {
            return Ok(None);
        }
        ctx.compute(&MaterializationSlotHistoryKey(self.0.clone()))
            .await
            .map_err(|error| Arc::new(error.into()))
    }

    fn equality(a: &MaterializationSlotResult, b: &MaterializationSlotResult) -> bool {
        matches!((a, b), (Ok(a), Ok(b)) if a == b)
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
        let mut direct = Vec::new();
        let mut historical = Vec::new();
        let mut published = Vec::new();
        for repository in staged.iter() {
            let desired = self.entries.get(repository);
            if committed.is_some_and(|epoch| epoch.entries.get(repository) == desired) {
                continue;
            }
            let id = RepositoryMaterializationRequestId {
                workspace: self.workspace.dupe(),
                canonical_repo: repository.clone(),
            };
            direct.push((
                RepositoryMaterializationResultInputKey(id.clone()),
                Ok(desired.cloned()),
            ));
            historical.push((MaterializationSlotHistoryKey(id.clone()), desired.cloned()));
            published.push((MaterializationSlotPublishedKey(id), true));
        }
        updater.changed_to(direct)?;
        updater.changed_to(historical)?;
        updater.changed_to(published)?;
        Ok(())
    }
}
