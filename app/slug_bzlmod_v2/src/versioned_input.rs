//! Per-key injected history for inputs with a computed unpublished value.
use std::fmt;
use std::sync::Arc;

use allocative::Allocative;
use async_trait::async_trait;
use dice::DiceComputations;
use dice::DiceTransactionUpdater;
use dice::InjectedKey;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;

pub(crate) type VersionedInput<V> = Result<V, Arc<anyhow::Error>>;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct PublishedInput<K>(K);

impl<K: Key> fmt::Display for PublishedInput<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "published:{}", self.0)
    }
}

#[async_trait]
impl<K: Key> Key for PublishedInput<K> {
    type Value = bool;

    async fn compute(&self, _: &mut DiceComputations, _: &CancellationContext) -> bool {
        false
    }

    fn equality(a: &bool, b: &bool) -> bool {
        a == b
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct InputHistory<K>(K);

impl<K: Key> fmt::Display for InputHistory<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "history:{}", self.0)
    }
}

impl<K: Key> InjectedKey for InputHistory<K> {
    type Value = K::Value;

    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        K::equality(a, b)
    }
}

pub(crate) fn stage<K, V>(
    updater: &mut DiceTransactionUpdater,
    updates: impl IntoIterator<Item = (K, V)>,
) -> anyhow::Result<()>
where
    K: Key<Value = VersionedInput<V>>,
    V: Dupe + Send + Sync + 'static,
{
    let mut direct = Vec::new();
    let mut history = Vec::new();
    let mut published = Vec::new();
    for (key, value) in updates {
        direct.push((key.clone(), Ok(value.dupe())));
        history.push((InputHistory(key.clone()), Ok(value)));
        published.push((PublishedInput(key), true));
    }
    updater.changed_to(direct)?;
    updater.changed_to(history)?;
    updater.changed_to(published)?;
    Ok(())
}

/// Direct updates serve ordinary reads. A cold compute uses the exact input
/// at its revision, with the caller's default before the first publication.
/// Explicit tombstones are published values and keep the marker set.
pub(crate) async fn historical<K, V>(
    key: &K,
    ctx: &mut DiceComputations<'_>,
    unpublished: V,
) -> VersionedInput<V>
where
    K: Key<Value = VersionedInput<V>>,
{
    let published = ctx
        .compute(&PublishedInput(key.clone()))
        .await
        .map_err(|error| Arc::new(error.into()))?;
    if !published {
        return Ok(unpublished);
    }
    ctx.compute(&InputHistory(key.clone()))
        .await
        .map_err(|error| Arc::new(error.into()))?
}

pub(crate) async fn observe<K, V>(key: &K, ctx: &mut DiceComputations<'_>) -> anyhow::Result<V>
where
    K: Key<Value = VersionedInput<V>>,
{
    ctx.compute(key)
        .await?
        .map_err(|error| anyhow::anyhow!(error))
}

pub(crate) fn equality<V: PartialEq>(a: &VersionedInput<V>, b: &VersionedInput<V>) -> bool {
    matches!((a, b), (Ok(a), Ok(b)) if a == b)
}
