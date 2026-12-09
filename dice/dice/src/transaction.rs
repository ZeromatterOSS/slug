/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use allocative::Allocative;
use dupe::Dupe;

use crate::ActivationClosure;
use crate::ActivationClosureError;
use crate::DiceComputations;
use crate::DiceLiveContextId;
use crate::DiceNodeId;
use crate::DiceTransactionUpdater;
use crate::RootActivation;
use crate::impls::ctx::BaseComputeCtx;
use crate::versions::VersionNumber;

#[derive(Allocative)]
pub(crate) struct DiceTransactionImpl(pub(crate) BaseComputeCtx);

impl Clone for DiceTransactionImpl {
    fn clone(&self) -> Self {
        DiceTransactionImpl(self.0.clone())
    }
}

impl Dupe for DiceTransactionImpl {}

impl DiceTransactionImpl {
    pub(crate) fn get_version(&self) -> VersionNumber {
        self.0.get_version()
    }

    pub(crate) fn live_context_id(&self) -> DiceLiveContextId {
        self.0.live_context_id()
    }

    pub(crate) fn into_updater(self) -> DiceTransactionUpdater {
        self.0.into_updater()
    }

    pub(crate) fn activation_closure(
        &self,
        roots: Vec<DiceNodeId>,
    ) -> impl std::future::Future<Output = Result<ActivationClosure, ActivationClosureError>> + use<>
    {
        self.0.activation_closure(roots)
    }

    pub(crate) async fn activation_closure_with_transient_root(
        &self,
        completion: RootActivation,
        expected_live_context: DiceLiveContextId,
    ) -> Result<ActivationClosure, ActivationClosureError> {
        self.0
            .activation_closure_with_transient_root(completion, expected_live_context)
            .await
    }

    pub(crate) async fn activation_closure_with_completed_roots(
        &self,
        roots: Vec<(RootActivation, bool)>,
        expected_live_context: DiceLiveContextId,
    ) -> Result<ActivationClosure, ActivationClosureError> {
        self.0
            .activation_closure_with_completed_roots(roots, expected_live_context)
            .await
    }

    pub(crate) fn activation_node_diagnostic(
        &self,
        node: DiceNodeId,
    ) -> Option<(&'static str, &'static str)> {
        self.0.activation_node_diagnostic(node)
    }

    #[cfg(test)]
    pub(crate) fn activation_history_len(
        &self,
        node: DiceNodeId,
    ) -> impl std::future::Future<Output = usize> + use<> {
        self.0.activation_history_len(node)
    }

    #[cfg(test)]
    pub(crate) fn remove_activation_history(
        &self,
        node: DiceNodeId,
    ) -> impl std::future::Future<Output = ()> + use<> {
        self.0.remove_activation_history(node)
    }

    pub(crate) fn as_computations(&self) -> &DiceComputations<'static> {
        self.0.as_computations()
    }

    pub(crate) fn as_computations_mut(&mut self) -> &mut DiceComputations<'static> {
        self.0.as_computations_mut()
    }
}
