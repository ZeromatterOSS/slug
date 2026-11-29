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

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(super) struct RepositoryMaterializationResultInputKey(
    pub(super) RepositoryMaterializationRequestId,
);

impl fmt::Display for RepositoryMaterializationResultInputKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "materialization-result-input:{}", self.0.canonical_repo)
    }
}

#[async_trait]
impl Key for RepositoryMaterializationResultInputKey {
    type Value = Option<Arc<RepositoryMaterializationEpochEntry>>;

    async fn compute(&self, _: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        None
    }

    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        a == b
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
        staged.extend(self.active_repositories().cloned());
        let values = staged
            .iter()
            .map(|repository| {
                let key =
                    RepositoryMaterializationResultInputKey(RepositoryMaterializationRequestId {
                        workspace: self.workspace.dupe(),
                        canonical_repo: repository.clone(),
                    });
                let value = self
                    .entry_for_repository(repository)
                    .map(|entry| Arc::new(entry.clone()));
                (key, value)
            })
            .collect::<Vec<_>>();
        updater.changed_to(values)?;
        updater.changed_to([(
            RepositoryMaterializationResultInputModeKey(self.workspace.dupe()),
            true,
        )])?;
        Ok(())
    }
}
