/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::sync::Arc as SharedArc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use allocative::Allocative;
use derivative::Derivative;
use dice_error::result::CancellableResult;
use dupe::Dupe;
use futures::Future;
use gazebo::variants::VariantName;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot::Receiver;
use tokio::sync::oneshot::Sender;
use tokio::sync::oneshot::{self};

use crate::ActivationClosure;
use crate::ActivationClosureError;
use crate::DiceLiveContextId;
use crate::DiceNodeId;
use crate::HashMap;
use crate::api::key::InvalidationSourcePriority;
use crate::api::storage_type::StorageType;
use crate::arc::Arc;
use crate::impls::core::graph::introspection::VersionedGraphIntrospectable;
use crate::impls::core::graph::types::VersionedGraphKey;
use crate::impls::core::graph::types::VersionedGraphResult;
use crate::impls::core::graph::types::VersionedGraphResultMismatch;
use crate::impls::core::internals::CoreState;
use crate::impls::core::processor::StateProcessor;
use crate::impls::core::versions::VersionEpoch;
use crate::impls::core::versions::introspection::VersionIntrospectable;
use crate::impls::ctx::SharedLiveTransactionCtx;
use crate::impls::deps::graph::SeriesParallelDeps;
use crate::impls::key::DiceKey;
use crate::impls::key::ParentKey;
use crate::impls::task::dice::TerminationObserver;
use crate::impls::transaction::ActiveTransactionGuard;
use crate::impls::transaction::ChangeType;
use crate::impls::value::DiceComputedValue;
use crate::impls::value::DiceValidValue;
use crate::impls::value::TrackedInvalidationPaths;
use crate::metrics::Metrics;
use crate::versions::VersionNumber;

pub(crate) const MAX_VERIFIED_DEPENDENCIES: usize = 128;

/// Bounded snapshot of graph matches for a single parent's previous dependency traversal.
#[derive(Allocative)]
pub(crate) struct VerifiedDependencyMatches {
    context: DiceLiveContextId,
    parent: ParentKey,
    matches: HashMap<DiceKey, VerifiedGraphMatch>,
}

impl VerifiedDependencyMatches {
    pub(crate) fn get(
        &self,
        context: DiceLiveContextId,
        parent: ParentKey,
        key: DiceKey,
    ) -> Option<&VerifiedGraphMatch> {
        if self.context == context && self.parent == parent {
            self.matches.get(&key)
        } else {
            None
        }
    }
}

#[derive(Allocative, Debug)]
pub(crate) struct VerifiedGraphMatch {
    pub(crate) value: DiceComputedValue,
    pub(crate) dependencies: Arc<SeriesParallelDeps>,
}

/// A handle to the core state that allows sending requests
#[derive(Clone)]
pub(crate) struct CoreStateHandle {
    channel: SharedArc<CoreStateChannel>,
    engine: u64,
    // should this handle hold onto the thread and terminate it when all of Dice is dropped?
}

pub(super) struct CoreStateChannel {
    tx: UnboundedSender<StateRequest>,
    pending_graph_clears: AtomicUsize,
}

impl CoreStateChannel {
    pub(super) fn graph_cleared(&self) {
        self.pending_graph_clears.fetch_sub(1, Ordering::AcqRel);
    }
}

impl CoreStateHandle {
    pub(super) fn new(tx: UnboundedSender<StateRequest>, engine: u64) -> Self {
        Self {
            channel: SharedArc::new(CoreStateChannel {
                tx,
                pending_graph_clears: AtomicUsize::new(0),
            }),
            engine,
        }
    }

    pub(crate) fn node_id(&self, key: DiceKey) -> DiceNodeId {
        DiceNodeId::new(self.engine, key.index)
    }

    pub(crate) fn engine_id(&self) -> u64 {
        self.engine
    }

    fn request(&self, message: StateRequest) {
        self.channel.tx.send(message).expect("dice runner died");
    }

    fn call<T>(
        &self,
        message: StateRequest,
        recv: Receiver<T>,
    ) -> impl Future<Output = T> + use<T> {
        self.request(message);
        futures::FutureExt::map(recv, |v| v.unwrap())
    }

    /// Updates the core state with the given set of changes. The new VersionNumber is returned
    pub(crate) fn update_state(
        &self,
        changes: Vec<(DiceKey, ChangeType, InvalidationSourcePriority)>,
    ) -> impl Future<Output = VersionNumber> + use<> {
        let (resp, recv) = oneshot::channel();
        self.call(StateRequest::UpdateState { changes, resp }, recv)
    }

    /// Gets the current version number
    pub(crate) fn current_version(&self) -> impl Future<Output = VersionNumber> + use<> {
        let (resp, recv) = oneshot::channel();
        self.call(StateRequest::CurrentVersion { resp }, recv)
    }

    /// Obtains the shared state ctx at the given version
    pub(crate) fn ctx_at_version(
        &self,
        version: VersionNumber,
        guard: ActiveTransactionGuard,
    ) -> impl Future<Output = (SharedLiveTransactionCtx, ActiveTransactionGuard)> + use<> {
        let (resp, recv) = oneshot::channel();
        self.call(
            StateRequest::CtxAtVersion {
                version,
                guard,
                resp,
            },
            recv,
        )
    }

    /// Report that a computation context at a version has been dropped
    pub(crate) fn drop_ctx_at_version(&self, version: VersionNumber) {
        self.request(StateRequest::DropCtxAtVersion { version })
    }

    /// Lookup the state of a key
    pub(crate) fn lookup_key(
        &self,
        key: VersionedGraphKey,
        include_activation_dependencies: bool,
    ) -> impl Future<Output = (VersionedGraphResult, Option<Arc<SeriesParallelDeps>>)> + use<> {
        let (resp, recv) = oneshot::channel();
        self.call(
            StateRequest::LookupKey {
                key,
                include_activation_dependencies,
                resp,
            },
            recv,
        )
    }

    pub(crate) async fn verified_dependency_matches(
        &self,
        version: VersionNumber,
        epoch: VersionEpoch,
        parent: DiceKey,
        keys: Vec<DiceKey>,
    ) -> Option<VerifiedDependencyMatches> {
        let (resp, recv) = oneshot::channel();
        let matches = self
            .call(
                StateRequest::VerifiedDependencyMatches {
                    version,
                    epoch,
                    keys,
                    resp,
                },
                recv,
            )
            .await;
        (!matches.is_empty()).then(|| VerifiedDependencyMatches {
            context: DiceLiveContextId::new(self.engine, version, epoch),
            parent: ParentKey::Some(parent),
            matches,
        })
    }

    /// Queue exact-version provenance before making a consumed match visible in the live cache.
    pub(crate) fn record_consumed_match(
        &self,
        key: VersionedGraphKey,
        epoch: VersionEpoch,
        dependencies: Arc<SeriesParallelDeps>,
    ) {
        self.request(StateRequest::RecordConsumedMatch {
            key,
            epoch,
            dependencies,
        });
    }

    pub(crate) fn activation_dependencies(
        &self,
        version: VersionNumber,
        key: DiceKey,
    ) -> impl Future<Output = Option<Arc<SeriesParallelDeps>>> + use<> {
        let (resp, recv) = oneshot::channel();
        self.call(
            StateRequest::ActivationDependencies { version, key, resp },
            recv,
        )
    }

    pub(crate) fn activation_closure(
        &self,
        version: VersionNumber,
        roots: Vec<DiceNodeId>,
        completed_root_modes: Option<(VersionEpoch, Vec<bool>)>,
    ) -> impl Future<Output = Result<ActivationClosure, ActivationClosureError>> + use<> {
        let (resp, recv) = oneshot::channel();
        self.call(
            StateRequest::ActivationClosure {
                version,
                roots,
                completed_root_modes,
                resp,
            },
            recv,
        )
    }

    #[cfg(test)]
    pub(crate) fn activation_history_len(
        &self,
        node: DiceNodeId,
    ) -> impl Future<Output = usize> + use<> {
        assert_eq!(node.engine(), self.engine);
        let (resp, recv) = oneshot::channel();
        self.call(
            StateRequest::ActivationHistoryLen {
                key: DiceKey { index: node.node() },
                resp,
            },
            recv,
        )
    }

    #[cfg(test)]
    pub(crate) fn remove_activation_history(
        &self,
        node: DiceNodeId,
    ) -> impl Future<Output = ()> + use<> {
        assert_eq!(node.engine(), self.engine);
        let (resp, recv) = oneshot::channel();
        self.call(
            StateRequest::RemoveActivationHistory {
                key: DiceKey { index: node.node() },
                resp,
            },
            recv,
        )
    }

    /// Report that a value has been computed
    pub(crate) fn update_computed(
        &self,
        key: VersionedGraphKey,
        epoch: VersionEpoch,
        storage: StorageType,
        value: DiceValidValue,
        deps: Arc<SeriesParallelDeps>,
        invalidation_paths: TrackedInvalidationPaths,
    ) -> impl Future<Output = CancellableResult<DiceComputedValue>> + use<> {
        let (resp, recv) = oneshot::channel();
        self.call(
            StateRequest::UpdateComputed {
                key,
                epoch,
                storage,
                value,
                deps,
                invalidation_paths,
                resp,
            },
            recv,
        )
    }

    /// Report that a value has been verified to be unchanged due to its deps
    pub(crate) fn update_mismatch_as_unchanged(
        &self,
        key: VersionedGraphKey,
        epoch: VersionEpoch,
        storage: StorageType,
        previous: VersionedGraphResultMismatch,
        invalidation_paths: TrackedInvalidationPaths,
    ) -> impl Future<Output = CancellableResult<DiceComputedValue>> + use<> {
        let (resp, recv) = oneshot::channel();
        self.call(
            StateRequest::UpdateMismatchAsUnchanged {
                key,
                epoch,
                storage,
                previous,
                resp,
                invalidation_paths,
            },
            recv,
        )
    }

    /// Get all the tasks pending cancellation
    pub(crate) fn get_tasks_pending_cancellation(
        &self,
    ) -> impl Future<Output = Vec<TerminationObserver>> + use<> {
        let (resp, recv) = oneshot::channel();
        self.call(StateRequest::GetTasksPendingCancellation { resp }, recv)
    }

    pub(crate) fn observe_processor_retirement(&self) -> std::sync::mpsc::Receiver<()> {
        let (observer, retired) = std::sync::mpsc::sync_channel(1);
        self.request(StateRequest::ObserveProcessorRetirement { observer });
        retired
    }

    pub(crate) fn graph_clear_pending(&self) -> bool {
        self.channel.pending_graph_clears.load(Ordering::Acquire) != 0
    }

    /// For unstable take
    pub(crate) fn unstable_drop_everything(&self) {
        // A batched match must respect a clear already queued ahead of its
        // consumption, even while the processor is still handling other work.
        self.channel
            .pending_graph_clears
            .fetch_add(1, Ordering::AcqRel);
        self.request(StateRequest::UnstableDropEverything {
            channel: self.channel.dupe(),
        });
    }

    /// Collect metrics
    pub(crate) fn metrics(&self) -> Metrics {
        let (resp, recv) = oneshot::channel();
        self.request(StateRequest::Metrics { resp });

        // Modern dice can just run on a blocking runtime and block waiting for the channel.
        // This is safe since the processing dice thread is dedicated, and never awaits any other tasks.
        tokio::task::block_in_place(|| recv.blocking_recv().unwrap())
    }

    /// Collects the introspectable dice state
    pub(crate) fn introspection(&self) -> (VersionedGraphIntrospectable, VersionIntrospectable) {
        let (resp, recv) = oneshot::channel();

        self.request(StateRequest::Introspection { resp });

        // Modern dice can just run on a blocking runtime and block waiting for the channel.
        // This is safe since the processing dice thread is dedicated, and never awaits any other tasks.
        tokio::task::block_in_place(|| recv.blocking_recv().unwrap())
    }
}

impl Allocative for CoreStateHandle {
    fn visit<'a, 'b: 'a>(&self, visitor: &'a mut allocative::Visitor<'b>) {
        let mut visitor = visitor.enter_self_sized::<Self>();

        let (resp, recv) = oneshot::channel();
        self.request(StateRequest::MakeAvailableForAllocative { resp });

        let (state, complete_tx) = tokio::task::block_in_place(|| recv.blocking_recv().unwrap());

        // FIXME(JakobDegen): Ideally we'd correctly report the fact that this is shared, but there's
        // no easy identifier to use
        Allocative::visit(&state, &mut visitor);

        drop(state);
        drop(complete_tx);
    }
}

impl Dupe for CoreStateHandle {}

/// Start processing state
pub(crate) fn init_state() -> CoreStateHandle {
    StateProcessor::spawn()
}

/// Core state is accessed via message passing to a single threaded processor
#[derive(Derivative, VariantName)]
#[derivative(Debug)]
pub(super) enum StateRequest {
    /// Updates the core state with the given set of changes. The new VersionNumber that should be
    /// used is sent back via the channel provided
    UpdateState {
        changes: Vec<(DiceKey, ChangeType, InvalidationSourcePriority)>,
        resp: Sender<VersionNumber>,
    },
    /// Gets the current version number
    CurrentVersion { resp: Sender<VersionNumber> },
    /// Obtains the shared state ctx at the given version
    CtxAtVersion {
        version: VersionNumber,
        guard: ActiveTransactionGuard,
        resp: Sender<(SharedLiveTransactionCtx, ActiveTransactionGuard)>,
    },
    /// Report that a computation context at a version has been dropped
    DropCtxAtVersion { version: VersionNumber },
    /// Lookup the state of a key
    LookupKey {
        key: VersionedGraphKey,
        include_activation_dependencies: bool,
        resp: Sender<(VersionedGraphResult, Option<Arc<SeriesParallelDeps>>)>,
    },
    VerifiedDependencyMatches {
        version: VersionNumber,
        epoch: VersionEpoch,
        keys: Vec<DiceKey>,
        resp: Sender<HashMap<DiceKey, VerifiedGraphMatch>>,
    },
    RecordConsumedMatch {
        key: VersionedGraphKey,
        epoch: VersionEpoch,
        dependencies: Arc<SeriesParallelDeps>,
    },
    ActivationDependencies {
        version: VersionNumber,
        key: DiceKey,
        resp: Sender<Option<Arc<SeriesParallelDeps>>>,
    },
    ActivationClosure {
        version: VersionNumber,
        roots: Vec<DiceNodeId>,
        completed_root_modes: Option<(VersionEpoch, Vec<bool>)>,
        resp: Sender<Result<ActivationClosure, ActivationClosureError>>,
    },
    #[cfg(test)]
    ActivationHistoryLen { key: DiceKey, resp: Sender<usize> },
    #[cfg(test)]
    RemoveActivationHistory { key: DiceKey, resp: Sender<()> },
    /// Report that a value has been computed
    UpdateComputed {
        key: VersionedGraphKey,
        epoch: VersionEpoch,
        /// The storage selection for the key,
        storage: StorageType,
        /// The newly computed value
        value: DiceValidValue,
        /// The deps accessed during the computation of newly computed value
        deps: Arc<SeriesParallelDeps>,
        invalidation_paths: TrackedInvalidationPaths,
        /// Response of the new value to use. This could be a different instance that is `Eq` to the
        /// given computed value if the state already stores an instance of value that is equal.
        resp: Sender<CancellableResult<DiceComputedValue>>,
    },
    /// Report that a value has been verified to be unchanged due to its deps
    UpdateMismatchAsUnchanged {
        key: VersionedGraphKey,
        epoch: VersionEpoch,
        /// The storage selection for the key,
        storage: StorageType,
        /// The previous value sent for verification
        previous: VersionedGraphResultMismatch,
        invalidation_paths: TrackedInvalidationPaths,
        /// Response of the new value to use. This could be a different instance that is `Eq` to the
        /// given computed value if the state already stores an instance of value that is equal.
        resp: Sender<CancellableResult<DiceComputedValue>>,
    },
    /// Get all the tasks pending cancellation
    GetTasksPendingCancellation {
        #[derivative(Debug = "ignore")]
        resp: Sender<Vec<TerminationObserver>>,
    },
    /// Notify the observer after the processor drops its core state.
    ObserveProcessorRetirement {
        #[derivative(Debug = "ignore")]
        observer: std::sync::mpsc::SyncSender<()>,
    },
    /// For unstable take
    UnstableDropEverything {
        #[derivative(Debug = "ignore")]
        channel: SharedArc<CoreStateChannel>,
    },
    /// Collect metrics
    Metrics { resp: Sender<Metrics> },
    /// Collects the introspectable dice state
    Introspection {
        #[derivative(Debug = "ignore")]
        resp: Sender<(VersionedGraphIntrospectable, VersionIntrospectable)>,
    },
    /// Makes the dice state available temporarily to be able to run allocative
    ///
    /// Although the `CoreState` is in an `Arc`, this is only to convince the compiler that this is
    /// safe, and it should actually be understood as being a `&'a CoreState`, where `'a` is the
    /// lifetime that starts when the response is sent, and ends when the provided sender is
    /// dropped. Failing to drop all references to the `Arc` by then will cause a panic.
    MakeAvailableForAllocative {
        #[derivative(Debug = "ignore")]
        resp: Sender<(std::sync::Arc<CoreState>, Sender<std::convert::Infallible>)>,
    },
}

#[cfg(test)]
mod tests {
    use tokio::sync::oneshot;

    use super::StateRequest;
    use super::init_state;

    #[tokio::test]
    async fn queued_graph_clear_fences_batch_consumption() {
        let state = init_state();
        let (resp, recv) = oneshot::channel();
        let (snapshot, release) = state
            .call(StateRequest::MakeAvailableForAllocative { resp }, recv)
            .await;
        drop(snapshot);

        state.unstable_drop_everything();
        state.unstable_drop_everything();
        assert!(state.graph_clear_pending());

        drop(release);
        state.current_version().await;
        assert!(!state.graph_clear_pending());
    }
}
