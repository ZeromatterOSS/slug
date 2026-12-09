/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::future::Future;
use std::ops::Deref;
use std::ops::DerefMut;

use allocative::Allocative;
use dice_error::DiceResult;
use dupe::Dupe;

use crate::ActivationClosure;
use crate::ActivationClosureError;
use crate::DiceLiveContextId;
use crate::DiceNodeId;
use crate::RootActivation;
use crate::api::computations::DiceComputations;
use crate::api::key::Key;
use crate::api::user_data::UserComputationData;
use crate::transaction::DiceTransactionImpl;
use crate::transaction_update::DiceTransactionUpdaterImpl;
use crate::versions::VersionNumber;

/// The struct for which we build transactions. This is where changes are recorded, and committed
/// to DICE, which returns the Transaction where we spawn computations.
#[derive(Allocative)]
#[repr(transparent)]
pub struct DiceTransactionUpdater(pub(crate) DiceTransactionUpdaterImpl);

impl DiceTransactionUpdater {
    pub fn existing_state(&self) -> impl Future<Output = DiceTransaction> {
        self.0.existing_state()
    }

    /// Records a set of `Key`s as changed so that they, and any dependents will
    /// be recomputed on the next set of requests at the next version.
    pub fn changed<K, I>(&mut self, changed: I) -> DiceResult<()>
    where
        K: Key,
        I: IntoIterator<Item = K> + Send + Sync + 'static,
    {
        self.0.changed(changed)
    }

    /// Records a set of `Key`s as changed to a particular value so that any
    /// dependents will be recomputed on the next set of requests. The
    /// `Key`s themselves will be update to the new value such that they
    /// will not need to be recomputed as long as they aren't recorded to be
    /// `changed` again (or invalidated by other means). Calling this method
    /// does not in anyway alter the types of the key such that they
    /// permanently becomes a special "inject value only" key.
    pub fn changed_to<K, I>(&mut self, changed: I) -> DiceResult<()>
    where
        K: Key,
        I: IntoIterator<Item = (K, K::Value)> + Send + Sync + 'static,
    {
        self.0.changed_to(changed)
    }

    /// Commit the changes registered via 'changed' and 'changed_to' to the current newest version.
    pub fn commit(self) -> impl Future<Output = DiceTransaction> {
        self.0.commit()
    }

    /// Commit the changes registered via 'changed' and 'changed_to' to the current newest version,
    /// replacing the user data with the given set
    pub fn commit_with_data(
        self,
        extra: UserComputationData,
    ) -> impl Future<Output = DiceTransaction> {
        self.0.commit_with_data(extra)
    }

    pub fn unstable_take(self) -> Self {
        Self(self.0.unstable_take())
    }
}

/// The base struct for which all computations start. This is clonable, and dupe, and can be
/// moved to different runtimes to start computations.
/// All computations on this transaction will see only changes at the most-up-to-date version at
/// the time of creation of this transaction.
///
/// This SHOULD NOT be ever stored by computations, or any results of computations.
#[derive(Allocative, Clone, Dupe)]
pub struct DiceTransaction(pub(crate) DiceTransactionImpl);

impl DiceTransaction {
    /// Returns whether the `DiceTransaction` is equivalent. Equivalent is defined as whether the
    /// two Transactions are based off the same underlying set of key states. That is, all
    /// injected keys are the same, and the same compute keys are dirtied, and that any computations
    /// that occur between the two transactions can be shared.
    pub fn equivalent<E>(&self, other: &E) -> bool
    where
        E: DiceEquivalent,
    {
        self.version_for_equivalence() == other.version_for_equivalence()
    }

    pub fn equality_token(&self) -> DiceEquality {
        DiceEquality(self.0.get_version())
    }

    pub fn version(&self) -> VersionNumber {
        self.0.get_version()
    }

    /// Identifies this transaction's live cache within its DICE engine.
    /// The copied token does not retain the transaction or cache and is not semantic equality.
    pub fn live_context_id(&self) -> DiceLiveContextId {
        self.0.live_context_id()
    }

    /// Reads the dependency-first activation closure for ordered roots at this transaction's
    /// exact version. This never computes keys.
    pub async fn activation_closure(
        &self,
        roots: impl IntoIterator<Item = DiceNodeId>,
    ) -> Result<ActivationClosure, ActivationClosureError> {
        let response = self.0.activation_closure(roots.into_iter().collect()).await;
        let _keep_transaction_guard_live = &self.0;
        response
    }

    /// Reads the activation closure of the first and only completed root in a tracked request.
    ///
    /// The caller supplies the activation from its tracked request's transient `root_completed`
    /// callback and the live context of its committed transaction. DICE checks the root's
    /// ordinal, context and completed value. Marked transient dependencies must have completed
    /// receipts in that same live cache. This never computes keys or waits for tasks.
    pub async fn activation_closure_with_transient_root(
        &self,
        completion: RootActivation,
        expected_live_context: DiceLiveContextId,
    ) -> Result<ActivationClosure, ActivationClosureError> {
        self.0
            .activation_closure_with_transient_root(completion, expected_live_context)
            .await
    }

    /// Reads the exact-version activation closure of a tracked request's completed roots.
    ///
    /// Supply every `(activation, is_transient)` pair from `ActivationTracker::root_completed`
    /// in root ordinal order, including repeated requests for the same node. DICE verifies
    /// that the receipts belong to the expected live context. Persistent roots and their
    /// dependencies require graph verification. Transient roots require retained, completed
    /// values in that exact live cache. This never computes keys or waits for tasks.
    pub async fn activation_closure_with_completed_roots(
        &self,
        roots: impl IntoIterator<Item = (RootActivation, bool)>,
        expected_live_context: DiceLiveContextId,
    ) -> Result<ActivationClosure, ActivationClosureError> {
        self.0
            .activation_closure_with_completed_roots(
                roots.into_iter().collect(),
                expected_live_context,
            )
            .await
    }

    /// Returns the key type and completed-cache state of a node in this engine.
    /// This observation never computes the node or establishes activation provenance.
    #[doc(hidden)]
    pub fn activation_node_diagnostic(
        &self,
        node: DiceNodeId,
    ) -> Option<(&'static str, &'static str)> {
        self.0.activation_node_diagnostic(node)
    }

    #[cfg(test)]
    pub(crate) async fn activation_history_len(&self, node: DiceNodeId) -> usize {
        self.0.activation_history_len(node).await
    }

    #[cfg(test)]
    pub(crate) async fn remove_activation_history(&self, node: DiceNodeId) {
        self.0.remove_activation_history(node).await
    }

    /// Creates an Updater to record changes to DICE that upon committing, creates a new transaction
    /// that keeps the same set of user data. This is equivalent to `Dice::updater_with_user_data(data)`
    /// where the `data` is taken from the current Transaction.
    pub fn into_updater(self) -> DiceTransactionUpdater {
        self.0.into_updater()
    }
}

#[derive(Allocative, Eq, PartialEq, Copy, Clone, derive_more::Display)]
#[repr(transparent)]
pub struct DiceEquality(VersionNumber);

mod private {
    use super::*;

    pub trait Sealed {}

    impl Sealed for DiceTransaction {}

    impl Sealed for DiceEquality {}
}

pub trait DiceEquivalent: private::Sealed {
    fn version_for_equivalence(&self) -> DiceEquality;
}

impl DiceEquivalent for DiceTransaction {
    fn version_for_equivalence(&self) -> DiceEquality {
        self.equality_token()
    }
}

impl DiceEquivalent for DiceEquality {
    fn version_for_equivalence(&self) -> DiceEquality {
        *self
    }
}

impl Deref for DiceTransaction {
    type Target = DiceComputations<'static>;

    fn deref(&self) -> &Self::Target {
        self.0.as_computations()
    }
}

impl DerefMut for DiceTransaction {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_computations_mut()
    }
}
