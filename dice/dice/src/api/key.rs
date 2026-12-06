/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::fmt::Debug;
use std::fmt::Display;
use std::future::Future;
use std::hash::Hash;

use allocative::Allocative;
use async_trait::async_trait;
use dice_error::result::CancellableResult;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;

use crate::Demand;
use crate::api::computations::DiceComputations;
use crate::api::storage_type::StorageType;
use crate::introspection::graph::short_type_name;

/// The computation Key that maps to a value. The key will be used as an index
/// for caching the computed values.
///
/// ## Cloning
/// The Key will need to be cloned. This occurs whenever the key is recomputed
/// and needs to be stored. During normal lookups, only a reference is needed.
///
/// The result also needs to be cloned whenever it is requested from DICE.
/// Cloning therefore should be cheap.
#[async_trait]
pub trait Key: Allocative + Debug + Display + Clone + Eq + Hash + Send + Sync + 'static {
    type Value: Allocative + Dupe + Send + Sync + 'static;

    /// Provides a short informative name for this key type.
    fn key_type_name() -> &'static str {
        short_type_name(std::any::type_name::<Self>())
    }

    /// Implement this method for a computation that always produces a value,
    /// or implement `compute_cancellable` to propagate dependency cancellation.
    async fn compute(
        &self,
        _ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        unreachable!("Key must implement compute or compute_cancellable")
    }

    /// Incomplete evaluation stays outside the key's value and is never cached.
    /// The default uses the existing boxed compute future without boxing again.
    fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        cancellations: &CancellationContext,
    ) -> impl Future<Output = CancellableResult<Self::Value>> + Send {
        async move { Ok(self.compute(ctx, cancellations).await) }
    }

    /// If computed value is equal to previously cached value,
    /// DICE won't invalidate graph nodes depending on this node.
    ///
    /// It is safe to return `false` from this function when values are equal,
    /// but returning `true` when values are not equal would result
    /// in inconsistent graph state.
    fn equality(x: &Self::Value, y: &Self::Value) -> bool;

    /// If the computed value is `false`, DICE will consider that result to be a transient value
    /// that won't be re-used on subsequent computations. It will, however, reuse that value for
    /// all on-going computations at the current version.
    ///
    /// The default here is true, but computations should override this if its expected that they
    /// may occasionally produce transient values.
    fn validity(_x: &Self::Value) -> bool {
        true
    }

    /// Retain this transient value's activation dependencies in the live
    /// transaction cache. Locally valid evaluations depending on it inherit retention.
    /// Called only when this key's own `validity` returned false.
    fn retain_transient_activation(_x: &Self::Value) -> bool {
        false
    }

    /// Read a bounded batch of verified matches from this key's previous dependencies.
    /// Requests still follow normal dependency order, and missing matches use ordinary lookup.
    fn batch_verified_dependencies(&self) -> bool {
        false
    }

    /// Allow an opted-in parent to batch this key's already verified graph match.
    fn allow_batched_verified_match(&self) -> bool {
        false
    }

    fn storage_type() -> StorageType {
        StorageType::Normal
    }

    /// Machinery to provide. Default implementation is no-op.
    ///
    /// Provided value can be obtained with [`DynKey`](crate::DynKey).
    fn provide<'a>(&'a self, demand: &mut Demand<'a>) {
        let _ignore = demand;
    }

    fn invalidation_source_priority() -> InvalidationSourcePriority {
        InvalidationSourcePriority::Normal
    }
}

/// Dice tracks up to two invalidation paths for each node, a normal priority and a
/// high priority one. The high priority one considers root invalidated Keys that have a High priority,
/// the normal priority one will consider both Normal and High. The InvalidationSourcePriority
/// is used only for the priority of the Key as a source of invalidation, all nodes participate
/// in both normal and high for propagating invalidations.
#[derive(Allocative, Debug, Clone, Copy, Dupe, PartialEq, Eq)]
pub enum InvalidationSourcePriority {
    /// The key will be ignored for invalidation source tracking.
    Ignored,
    /// The key can be an invalidation source only for the "normal" invalidation source path.
    Normal,
    /// The key can be an invalidation source for both the "normal" and "high" invalidation source paths.
    High,
}
