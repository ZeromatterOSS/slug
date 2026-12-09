/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::any::Any;
use std::future::Future;
use std::ops::Deref;
use std::ops::DerefMut;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use allocative::Allocative;
use derivative::Derivative;
use dice_error::DiceError;
use dice_error::DiceResult;
use dice_error::result::CancellableResult;
use dice_error::result::CancellationReason;
use dice_futures::owning_future::OwningFuture;
use dupe::Dupe;
use futures::FutureExt;
use futures::TryFutureExt;
use futures::future::BoxFuture;
use itertools::Either;
use parking_lot::Mutex;
use typed_arena::Arena;

use crate::ActivationClosure;
use crate::ActivationClosureError;
use crate::ActivationKind;
use crate::DiceLiveContextId;
use crate::DiceNodeId;
use crate::DiceTransactionUpdater;
use crate::DynKey;
use crate::LinearRecomputeDiceComputations;
use crate::RootActivation;
use crate::UserCycleDetectorGuard;
use crate::api::activation_tracker::ActivationData;
use crate::api::computations::DiceComputations;
use crate::api::data::DiceData;
use crate::api::invalidation_tracking::DiceKeyTrackedInvalidationPaths;
use crate::api::key::Key;
use crate::api::projection::ProjectionKey;
use crate::api::user_data::UserComputationData;
use crate::ctx::DiceComputationsImpl;
use crate::ctx::LinearRecomputeDiceComputationsImpl;
use crate::impls::cache::DiceTaskRef;
use crate::impls::cache::SharedCache;
use crate::impls::core::graph::types::VersionedGraphKey;
use crate::impls::core::state::CoreStateHandle;
use crate::impls::core::state::VerifiedDependencyMatches;
use crate::impls::core::state::VerifiedGraphMatch;
use crate::impls::core::versions::VersionEpoch;
use crate::impls::deps::RecordedDeps;
use crate::impls::deps::RecordingDepsTracker;
use crate::impls::dice::Dice;
use crate::impls::dice_log;
use crate::impls::evaluator::AsyncEvaluator;
use crate::impls::evaluator::SyncEvaluator;
use crate::impls::events::DiceEventDispatcher;
use crate::impls::key::CowDiceKeyHashed;
use crate::impls::key::DiceKey;
use crate::impls::key::ParentKey;
use crate::impls::opaque::OpaqueValueModern;
use crate::impls::task::PreviouslyCancelledTask;
use crate::impls::task::inline_dice_task;
use crate::impls::task::promise::DicePromise;
use crate::impls::task::sync_dice_task;
use crate::impls::transaction::ActiveTransactionGuard;
use crate::impls::transaction::TransactionUpdater;
use crate::impls::user_cycle::KeyComputingUserCycleDetectorData;
use crate::impls::user_cycle::UserCycleDetectorData;
use crate::impls::value::DiceComputedValue;
use crate::impls::value::MaybeValidDiceValue;
use crate::impls::value::TrackedInvalidationPaths;
use crate::impls::worker::DiceTaskWorker;
use crate::impls::worker::project_for_key;
use crate::impls::worker::state::ActivationInfo;
use crate::transaction_update::DiceTransactionUpdaterImpl;
use crate::versions::VersionNumber;

/// Context that is the base for which all requests start from
#[derive(Allocative)]
pub(crate) struct BaseComputeCtx {
    // we need to give off references of `DiceComputation` so hold this for now, but really once we
    // get rid of the enum, we just hold onto the base data directly and do some ref casts
    data: DiceComputations<'static>,
    live_version_guard: ActiveTransactionGuard,
}

impl Clone for BaseComputeCtx {
    fn clone(&self) -> Self {
        BaseComputeCtx::clone_for(&self.data.0.0, self.live_version_guard.dupe())
    }
}

impl Dupe for BaseComputeCtx {}

impl BaseComputeCtx {
    pub(crate) fn new(
        per_live_version_ctx: SharedLiveTransactionCtx,
        user_data: Arc<UserComputationData>,
        dice: Arc<Dice>,
        live_version_guard: ActiveTransactionGuard,
    ) -> Self {
        let root_request_ordinal = Arc::new(AtomicU64::new(0));
        Self {
            data: DiceComputations(DiceComputationsImpl(ModernComputeCtx::new_root(
                ParentKey::None,
                KeyComputingUserCycleDetectorData::Untracked,
                AsyncEvaluator {
                    per_live_version_ctx,
                    user_data,
                    dice,
                },
                root_request_ordinal,
            ))),
            live_version_guard,
        }
    }

    fn clone_for(
        modern: &ModernComputeCtx<'_>,
        live_version_guard: ActiveTransactionGuard,
    ) -> BaseComputeCtx {
        Self {
            data: DiceComputations(DiceComputationsImpl(ModernComputeCtx::new_root(
                ParentKey::None,
                KeyComputingUserCycleDetectorData::Untracked,
                modern.ctx_data().async_evaluator.clone(),
                modern
                    .ctx_data()
                    .root_request_ordinal
                    .as_ref()
                    .expect("base context has a root ordinal")
                    .clone(),
            ))),
            live_version_guard,
        }
    }

    pub(crate) fn get_version(&self) -> VersionNumber {
        self.data.0.get_version()
    }

    pub(crate) fn live_context_id(&self) -> DiceLiveContextId {
        self.data.0.0.live_context_id()
    }

    pub(crate) fn into_updater(self) -> DiceTransactionUpdater {
        DiceTransactionUpdater(DiceTransactionUpdaterImpl(self.data.0.0.into_updater()))
    }

    pub(crate) fn as_computations(&self) -> &DiceComputations<'static> {
        &self.data
    }

    pub(crate) fn as_computations_mut(&mut self) -> &mut DiceComputations<'static> {
        &mut self.data
    }

    pub(crate) fn activation_closure(
        &self,
        roots: Vec<DiceNodeId>,
    ) -> impl Future<Output = Result<ActivationClosure, ActivationClosureError>> + use<> {
        self.data
            .0
            .0
            .ctx_data()
            .async_evaluator
            .dice
            .state_handle
            .activation_closure(self.get_version(), roots, None)
    }

    pub(crate) fn activation_node_diagnostic(
        &self,
        node: DiceNodeId,
    ) -> Option<(&'static str, &'static str)> {
        let evaluator = &self.data.0.0.ctx_data().async_evaluator;
        if node.engine() != evaluator.dice.state_handle.engine_id() {
            return None;
        }
        let key = DiceKey { index: node.node() };
        let key_type = evaluator.dice.key_index.try_get(key)?.key_type_name();
        let state = match evaluator.per_live_version_ctx.cache.get_finished(key) {
            Some(Ok(value)) if !value.value().validity().is_transient() => "persistent",
            Some(Ok(value)) if value.value().activation_deps().is_some() => "retained-transient",
            Some(Ok(_)) => "unretained-transient",
            Some(Err(_)) => "cancelled",
            None => "no-completed-value",
        };
        Some((key_type, state))
    }

    pub(crate) async fn activation_closure_with_transient_root(
        &self,
        completion: RootActivation,
        expected_live_context: DiceLiveContextId,
    ) -> Result<ActivationClosure, ActivationClosureError> {
        self.activation_closure_with_completed_roots(
            vec![(completion, true)],
            expected_live_context,
        )
        .await
    }

    pub(crate) async fn activation_closure_with_completed_roots(
        &self,
        roots: Vec<(RootActivation, bool)>,
        expected_live_context: DiceLiveContextId,
    ) -> Result<ActivationClosure, ActivationClosureError> {
        let evaluator = &self.data.0.0.ctx_data().async_evaluator;
        let state = &evaluator.dice.state_handle;
        let version = self.get_version();
        let mut nodes = Vec::with_capacity(roots.len());
        let mut transient_roots = Vec::with_capacity(roots.len());
        for (ordinal, (completion, is_transient)) in roots.into_iter().enumerate() {
            let node = completion.node();
            if node.engine() != state.engine_id() {
                return Err(ActivationClosureError::ForeignEngine { node });
            }
            if u64::try_from(ordinal).ok() != Some(completion.ordinal())
                || completion.version() != version
                || completion.live_context() != expected_live_context
                || expected_live_context != self.live_context_id()
            {
                return Err(ActivationClosureError::NotVerified { node, version });
            }
            nodes.push(node);
            transient_roots.push(is_transient);
        }

        state
            .activation_closure(
                version,
                nodes,
                Some((
                    evaluator.per_live_version_ctx.version_epoch,
                    transient_roots,
                )),
            )
            .await
    }

    #[cfg(test)]
    pub(crate) fn activation_history_len(
        &self,
        node: DiceNodeId,
    ) -> impl Future<Output = usize> + use<> {
        self.data
            .0
            .0
            .ctx_data()
            .async_evaluator
            .dice
            .state_handle
            .activation_history_len(node)
    }

    #[cfg(test)]
    pub(crate) fn remove_activation_history(
        &self,
        node: DiceNodeId,
    ) -> impl Future<Output = ()> + use<> {
        self.data
            .0
            .0
            .ctx_data()
            .async_evaluator
            .dice
            .state_handle
            .remove_activation_history(node)
    }
}

impl Deref for BaseComputeCtx {
    type Target = ModernComputeCtx<'static>;

    fn deref(&self) -> &Self::Target {
        &self.data.0.0
    }
}

impl DerefMut for BaseComputeCtx {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.data.0.0
    }
}

impl ModernComputeCtx<'_> {
    pub(crate) fn live_context_id(&self) -> DiceLiveContextId {
        self.ctx_data().live_context_id()
    }

    /// Gets all the result of of the given computation key.
    /// recorded as dependencies of the current computation for which this
    /// context is for.
    pub(crate) fn compute<'a, K>(
        &'a mut self,
        key: &K,
    ) -> impl Future<Output = DiceResult<<K as Key>::Value>> + use<'a, K>
    where
        K: Key,
    {
        self.compute_cancellable(key).map_err(DiceError::cancelled)
    }

    pub(crate) fn compute_cancellable<'a, K>(
        &'a mut self,
        key: &K,
    ) -> impl Future<Output = CancellableResult<K::Value>> + use<'a, K>
    where
        K: Key,
    {
        let (ctx_data, dep_trackers) = self.unpack();
        ctx_data.compute_opaque(key).map_ok(move |(key, computed)| {
            let (value, invalidation_paths) = computed.into_parts();
            Self::record_value::<K>(dep_trackers, key, value, invalidation_paths)
        })
    }

    /// Compute "opaque" value where the value is only accessible via projections.
    /// Projections allow accessing derived results from the "opaque" value,
    /// where the dependency of reading a projection is the projection value rather
    /// than the entire opaque value.
    pub(crate) fn compute_opaque<'a, K>(
        &'a self,
        key: &K,
    ) -> impl Future<Output = DiceResult<OpaqueValueModern<K>>> + use<'a, K>
    where
        K: Key,
    {
        Self::compute_opaque_impl(self.ctx_data(), key)
    }

    fn compute_opaque_impl<K>(
        ctx_data: &CoreCtx,
        key: &K,
    ) -> impl Future<Output = DiceResult<OpaqueValueModern<K>>> + use<K>
    where
        K: Key,
    {
        let live_context = ctx_data.live_context_id();
        ctx_data.compute_opaque(key).map(move |result| {
            let (key, computed) = result.map_err(DiceError::cancelled)?;
            let (value, invalidation_paths) = computed.into_parts();
            Ok(OpaqueValueModern::new(
                live_context,
                key,
                value,
                invalidation_paths,
            ))
        })
    }

    /// Computes all the given tasks in parallel, returning an unordered Stream
    pub(crate) fn compute_many<'a, Computes, F, T>(
        &'a mut self,
        computes: Computes,
    ) -> Vec<impl Future<Output = T> + use<'a, Computes, F, T>>
    where
        Computes: IntoIterator<Item = F>,
        F: for<'x> FnOnce(&'x mut DiceComputations<'a>) -> BoxFuture<'x, T> + Send,
    {
        let iter = computes.into_iter();
        let parallel = self.parallel_builder(iter.size_hint().0);
        iter.map(|func| parallel.compute(func)).collect()
    }

    pub(crate) fn compute2<'a, Compute1, T, Compute2, U>(
        &'a mut self,
        compute1: Compute1,
        compute2: Compute2,
    ) -> (
        impl Future<Output = T> + use<'a, Compute1, T, Compute2, U>,
        impl Future<Output = U> + use<'a, Compute1, T, Compute2, U>,
    )
    where
        Compute1: for<'x> FnOnce(&'x mut DiceComputations<'a>) -> BoxFuture<'x, T> + Send,
        Compute2: for<'x> FnOnce(&'x mut DiceComputations<'a>) -> BoxFuture<'x, U> + Send,
    {
        let parallel = self.parallel_builder(2);
        (parallel.compute(compute1), parallel.compute(compute2))
    }

    pub(crate) fn compute3<'a, Compute1, T, Compute2, U, Compute3, V>(
        &'a mut self,
        compute1: Compute1,
        compute2: Compute2,
        compute3: Compute3,
    ) -> (
        impl Future<Output = T> + use<'a, Compute1, T, Compute2, U, Compute3, V>,
        impl Future<Output = U> + use<'a, Compute1, T, Compute2, U, Compute3, V>,
        impl Future<Output = V> + use<'a, Compute1, T, Compute2, U, Compute3, V>,
    )
    where
        Compute1: for<'x> FnOnce(&'x mut DiceComputations<'a>) -> BoxFuture<'x, T> + Send,
        Compute2: for<'x> FnOnce(&'x mut DiceComputations<'a>) -> BoxFuture<'x, U> + Send,
        Compute3: for<'x> FnOnce(&'x mut DiceComputations<'a>) -> BoxFuture<'x, V> + Send,
    {
        let parallel = self.parallel_builder(3);

        (
            parallel.compute(compute1),
            parallel.compute(compute2),
            parallel.compute(compute3),
        )
    }

    pub(crate) fn with_linear_recompute<'a, Func, Fut, T>(
        &'a mut self,
        func: Func,
    ) -> impl Future<Output = T> + use<'a, Func, Fut, T>
    where
        Func: FnOnce(LinearRecomputeDiceComputations<'a>) -> Fut,
        Fut: Future<Output = T>,
    {
        let (ctx_data, self_dep_trackers) = self.unpack();
        let dep_trackers = Arc::new(Mutex::new(RecordingDepsTracker::new(
            // TODO(cjhopman): if inspected during the with_linear_recompute, this will be missing some invalidation paths.
            TrackedInvalidationPaths::clean(),
        )));
        let fut = func(LinearRecomputeDiceComputations(
            LinearRecomputeDiceComputationsImpl(LinearRecomputeModern {
                ctx_data,
                dep_trackers: dep_trackers.dupe(),
            }),
        ));

        fut.map(move |v| {
            let mut self_dep_trackers = self_dep_trackers.lock();
            let dep_trackers = Arc::into_inner(dep_trackers)
                .unwrap()
                .into_inner()
                .collect_deps();
            let validity = dep_trackers.deps_validity;
            for k in dep_trackers.deps.iter_keys() {
                self_dep_trackers.record(k, validity, TrackedInvalidationPaths::clean())
            }
            self_dep_trackers.update_invalidation_paths(dep_trackers.invalidation_paths.dupe());
            v
        })
    }

    pub(crate) fn opaque_into_value<K: Key>(
        &mut self,
        opaque: OpaqueValueModern<K>,
    ) -> DiceResult<K::Value> {
        let (ctx, deps) = self.unpack();
        ctx.check_opaque_context(opaque.live_context)?;
        Ok(Self::record_value::<K>(
            deps,
            opaque.derive_from_key,
            opaque.derive_from,
            opaque.invalidation_paths,
        ))
    }

    fn record_value<K: Key>(
        deps: DepsTrackerHolder,
        key: DiceKey,
        value: MaybeValidDiceValue,
        invalidation_paths: TrackedInvalidationPaths,
    ) -> K::Value {
        deps.lock()
            .record(key, value.validity(), invalidation_paths);

        value
            .downcast_maybe_transient::<K::Value>()
            .expect("type mismatch")
            .dupe()
    }

    pub(crate) fn get_invalidation_paths(&mut self) -> DiceKeyTrackedInvalidationPaths {
        let (normal, high) = {
            let mut dep_trackers = self.dep_trackers();
            let paths = dep_trackers.invalidation_paths();
            (paths.get_normal(), paths.get_high())
        };
        DiceKeyTrackedInvalidationPaths::new(
            self.ctx_data().async_evaluator.dice.dupe(),
            normal,
            high,
        )
    }
}

impl<'a> From<ModernComputeCtx<'a>> for DiceComputations<'a> {
    fn from(value: ModernComputeCtx<'a>) -> Self {
        DiceComputations(DiceComputationsImpl(value))
    }
}

pub(crate) struct LinearRecomputeModern<'a> {
    ctx_data: &'a CoreCtx,
    dep_trackers: Arc<Mutex<RecordingDepsTracker>>,
}

impl LinearRecomputeModern<'_> {
    pub(crate) fn get(&self) -> DiceComputations<'_> {
        DiceComputations(DiceComputationsImpl(ModernComputeCtx::Linear {
            ctx_data: self.ctx_data,
            dep_trackers: &self.dep_trackers,
        }))
    }
}

/// This is used to create the ctx for each individual parallel compute (from compute_many/compute_join/compute2/etc).
///
/// For the Normal case, each parallel ctx will be expected to record its deps into a RecordedDeps allocated in the arena.
///
/// For the Linear case, each parallel ctx will record deps into the shared RecordingDepsTracker.
pub(crate) enum ModernComputeCtxParallelBuilder<'a> {
    Normal {
        ctx_data: &'a CoreCtx,
        tracker_arena: &'a Arena<RecordedDeps>,
        invalidation_paths: &'a TrackedInvalidationPaths,
    },
    Linear {
        ctx_data: &'a CoreCtx,
        dep_trackers: &'a Mutex<RecordingDepsTracker>,
    },
}
impl<'a> ModernComputeCtxParallelBuilder<'a> {
    fn compute<F, T>(&self, func: F) -> impl Future<Output = T> + use<'a, F, T>
    where
        F: for<'x> FnOnce(&'x mut DiceComputations<'a>) -> BoxFuture<'x, T> + Send,
    {
        match self {
            ModernComputeCtxParallelBuilder::Normal {
                ctx_data,
                tracker_arena,
                invalidation_paths,
            } => OwningFuture::new(
                (
                    tracker_arena.alloc(RecordedDeps::new()),
                    ModernComputeCtx::Parallel {
                        ctx_data,
                        dep_trackers: RecordingDepsTracker::new((*invalidation_paths).dupe()),
                    }
                    .into(),
                ),
                |(_, ctx)| func(ctx),
            )
            .map_taking_data(|v, (this_deps, ctx)| match ctx.0.0 {
                ModernComputeCtx::Parallel { dep_trackers, .. } => {
                    *this_deps = dep_trackers.collect_deps();
                    v
                }
                _ => unreachable!(),
            })
            .left_future(),
            ModernComputeCtxParallelBuilder::Linear {
                ctx_data,
                dep_trackers,
            } => OwningFuture::new(
                ModernComputeCtx::Linear {
                    ctx_data,
                    dep_trackers,
                }
                .into(),
                func,
            )
            .right_future(),
        }
    }
}

/// Context given to the `compute` function of a `Key`.
#[derive(Allocative)]
pub(crate) enum ModernComputeCtx<'a> {
    /// The initial ctx for a key computation.
    Owned {
        ctx_data: CoreCtx,
        dep_trackers: RecordingDepsTracker,
    },
    /// The ctx within a compute_many/compute_join/try_compute_join.
    Parallel {
        #[allocative(skip)]
        ctx_data: &'a CoreCtx,
        #[allocative(skip)]
        dep_trackers: RecordingDepsTracker,
    },
    /// The ctx within a with_linear_recompute.
    Linear {
        #[allocative(skip)]
        ctx_data: &'a CoreCtx,
        #[allocative(skip)]
        dep_trackers: &'a Mutex<RecordingDepsTracker>,
    },
}

#[derive(Allocative)]
pub(crate) struct CoreCtx {
    async_evaluator: AsyncEvaluator,
    verified_matches: Option<Arc<VerifiedDependencyMatches>>,
    parent_key: ParentKey,
    #[allocative(skip)]
    cycles: KeyComputingUserCycleDetectorData,
    // data for the entire compute of a Key, including parallel computes
    #[allocative(skip)]
    evaluation_data: Mutex<EvaluationData>,
    #[allocative(skip)]
    root_request_ordinal: Option<Arc<AtomicU64>>,
}

impl ModernComputeCtx<'static> {
    fn into_owned(self) -> (CoreCtx, RecordingDepsTracker) {
        match self {
            ModernComputeCtx::Owned {
                ctx_data,
                dep_trackers,
            } => (ctx_data, dep_trackers),
            _ => unreachable!(),
        }
    }
    pub(crate) fn finalize(
        self,
    ) -> (
        RecordedDeps,
        EvaluationData,
        KeyComputingUserCycleDetectorData,
    ) {
        let (data, dep_trackers) = self.into_owned();
        (
            dep_trackers.collect_deps(),
            data.evaluation_data.into_inner(),
            data.cycles,
        )
    }

    pub(crate) fn into_updater(self) -> TransactionUpdater {
        self.into_owned().0.into_updater()
    }
}

struct DepsTrackerHolder<'a>(Either<&'a mut RecordingDepsTracker, &'a Mutex<RecordingDepsTracker>>);
impl<'a> DepsTrackerHolder<'a> {
    fn lock(self) -> impl DerefMut<Target = RecordingDepsTracker> {
        self.0.map_right(|v| v.lock())
    }
}

impl ModernComputeCtx<'_> {
    pub(crate) fn new(
        parent_key: ParentKey,
        cycles: KeyComputingUserCycleDetectorData,
        async_evaluator: AsyncEvaluator,
        verified_matches: Option<Arc<VerifiedDependencyMatches>>,
    ) -> ModernComputeCtx<'static> {
        Self::new_inner(parent_key, cycles, async_evaluator, None, verified_matches)
    }

    fn new_root(
        parent_key: ParentKey,
        cycles: KeyComputingUserCycleDetectorData,
        async_evaluator: AsyncEvaluator,
        root_request_ordinal: Arc<AtomicU64>,
    ) -> ModernComputeCtx<'static> {
        Self::new_inner(
            parent_key,
            cycles,
            async_evaluator,
            Some(root_request_ordinal),
            None,
        )
    }

    fn new_inner(
        parent_key: ParentKey,
        cycles: KeyComputingUserCycleDetectorData,
        async_evaluator: AsyncEvaluator,
        root_request_ordinal: Option<Arc<AtomicU64>>,
        verified_matches: Option<Arc<VerifiedDependencyMatches>>,
    ) -> ModernComputeCtx<'static> {
        ModernComputeCtx::Owned {
            dep_trackers: RecordingDepsTracker::new(TrackedInvalidationPaths::clean()),
            ctx_data: CoreCtx {
                async_evaluator,
                verified_matches,
                parent_key,
                cycles,
                evaluation_data: Mutex::new(EvaluationData::none()),
                root_request_ordinal,
            },
        }
    }

    fn parallel_builder(&mut self, size_hint: usize) -> ModernComputeCtxParallelBuilder<'_> {
        match self {
            ModernComputeCtx::Owned {
                ctx_data,
                dep_trackers,
            } => {
                let (tracker_arena, invalidation_paths) = dep_trackers.push_parallel(size_hint);
                ModernComputeCtxParallelBuilder::Normal {
                    ctx_data,
                    tracker_arena,
                    invalidation_paths,
                }
            }
            ModernComputeCtx::Parallel {
                ctx_data,
                dep_trackers,
            } => {
                let (tracker_arena, invalidation_paths) = dep_trackers.push_parallel(size_hint);
                ModernComputeCtxParallelBuilder::Normal {
                    ctx_data,
                    tracker_arena,
                    invalidation_paths,
                }
            }
            ModernComputeCtx::Linear {
                ctx_data,
                dep_trackers,
            } => ModernComputeCtxParallelBuilder::Linear {
                ctx_data,
                dep_trackers,
            },
        }
    }

    fn ctx_data(&self) -> &CoreCtx {
        match self {
            ModernComputeCtx::Owned { ctx_data, .. } => ctx_data,
            ModernComputeCtx::Parallel { ctx_data, .. } => ctx_data,
            ModernComputeCtx::Linear { ctx_data, .. } => ctx_data,
        }
    }

    fn unpack(&mut self) -> (&CoreCtx, DepsTrackerHolder<'_>) {
        match self {
            ModernComputeCtx::Owned {
                ctx_data,
                dep_trackers,
            } => (ctx_data, DepsTrackerHolder(Either::Left(dep_trackers))),
            ModernComputeCtx::Parallel {
                ctx_data,
                dep_trackers,
            } => (
                ctx_data,
                DepsTrackerHolder(Either::Left(&mut *dep_trackers)),
            ),
            ModernComputeCtx::Linear {
                ctx_data,
                dep_trackers,
            } => (ctx_data, DepsTrackerHolder(Either::Right(dep_trackers))),
        }
    }

    /// Compute "projection" based on deriving value
    pub(crate) fn projection<K: Key, P: ProjectionKey<DeriveFromKey = K>>(
        &mut self,
        derive_from: &OpaqueValueModern<K>,
        key: &P,
    ) -> DiceResult<P::Value> {
        let (ctx_data, dep_trackers) = self.unpack();
        ctx_data.project(key, derive_from, dep_trackers)
    }

    /// Data that is static per the entire lifetime of Dice. These data are initialized at the
    /// time that Dice is initialized via the constructor.
    pub(crate) fn global_data(&self) -> &DiceData {
        self.ctx_data().global_data()
    }

    /// Data that is static for the lifetime of the current request context. This lifetime is
    /// the lifetime of the top-level `DiceComputation` used for all requests.
    /// The data is also specific to each request context, so multiple concurrent requests can
    /// each have their own individual data.
    pub(crate) fn per_transaction_data(&self) -> &UserComputationData {
        self.ctx_data().per_transaction_data()
    }

    pub(crate) fn get_version(&self) -> VersionNumber {
        self.ctx_data().get_version()
    }

    #[allow(unused)] // used in test
    pub(super) fn dep_trackers(&mut self) -> impl DerefMut<Target = RecordingDepsTracker> {
        self.unpack().1.lock()
    }

    pub(crate) fn store_evaluation_data<T: Send + Sync + 'static>(
        &self,
        value: T,
    ) -> DiceResult<()> {
        self.ctx_data().store_evaluation_data(value)
    }

    pub(crate) fn cycle_guard<T: UserCycleDetectorGuard>(&self) -> DiceResult<Option<Arc<T>>> {
        self.ctx_data().cycle_guard()
    }
}

impl CoreCtx {
    fn live_context_id(&self) -> DiceLiveContextId {
        self.async_evaluator
            .per_live_version_ctx
            .live_context_id(self.async_evaluator.dice.state_handle.engine_id())
    }

    fn check_opaque_context(&self, live_context: DiceLiveContextId) -> DiceResult<()> {
        if live_context == self.live_context_id() {
            Ok(())
        } else {
            Err(DiceError::foreign_opaque_value())
        }
    }

    /// Compute "opaque" value where the value is only accessible via projections.
    /// Projections allow accessing derived results from the "opaque" value,
    /// where the dependency of reading a projection is the projection value rather
    /// than the entire opaque value.
    pub(crate) fn compute_opaque<K>(
        &self,
        key: &K,
    ) -> impl Future<Output = CancellableResult<(DiceKey, DiceComputedValue)>> + use<K>
    where
        K: Key,
    {
        let dice_key = self
            .async_evaluator
            .dice
            .key_index
            .index(CowDiceKeyHashed::key_ref(key));
        let activation = self.notify_root(dice_key);

        self.async_evaluator
            .per_live_version_ctx
            .compute_opaque_with_root(
                dice_key,
                self.parent_key,
                &self.async_evaluator,
                self.cycles
                    .subrequest(dice_key, &self.async_evaluator.dice.key_index),
                activation,
                self.verified_matches.as_deref(),
            )
            .map_ok(move |res| (dice_key, res))
    }

    /// Compute "projection" based on deriving value
    fn project<B: Key, K: ProjectionKey<DeriveFromKey = B>>(
        &self,
        key: &K,
        base: &OpaqueValueModern<B>,
        dep_trackers: DepsTrackerHolder,
    ) -> DiceResult<K::Value> {
        self.check_opaque_context(base.live_context)?;
        let dice_key = self
            .async_evaluator
            .dice
            .key_index
            .index(CowDiceKeyHashed::proj_ref(base.derive_from_key, key));
        let activation = self.notify_root(dice_key);

        let (r, cache_hit) = self
            .async_evaluator
            .per_live_version_ctx
            .compute_projection(
                dice_key,
                self.parent_key,
                self.async_evaluator.dice.state_handle.dupe(),
                SyncEvaluator::new(
                    self.async_evaluator.user_data.dupe(),
                    self.async_evaluator.dice.dupe(),
                    base.derive_from.dupe(),
                    base.invalidation_paths.dupe(),
                ),
                DiceEventDispatcher::new(
                    self.async_evaluator.user_data.tracker.dupe(),
                    self.async_evaluator.dice.dupe(),
                ),
            )
            .map_err(DiceError::cancelled)?;

        if cache_hit && self.async_evaluator.tracks_cached_rich_activation(dice_key) {
            if let Some(activation_info) = ActivationInfo::new_rich(
                &self.async_evaluator.dice.key_index,
                &self.async_evaluator.dice.state_handle,
                &self.async_evaluator.user_data.activation_tracker,
                self.get_version(),
                dice_key,
                std::iter::once(base.derive_from_key),
                ActivationKind::Reused,
            ) {
                activation_info.notify_rich_only();
            }
        }

        dep_trackers.lock().record(
            dice_key,
            r.value().validity(),
            r.invalidation_paths().dupe(),
        );

        if let Some(activation) = activation {
            self.async_evaluator
                .user_data
                .activation_tracker
                .as_ref()
                .unwrap()
                .root_completed(
                    DynKey::ref_cast(self.async_evaluator.dice.key_index.get(dice_key)),
                    activation,
                    r.value().validity().is_transient(),
                );
        }

        Ok(r.value()
            .downcast_maybe_transient::<K::Value>()
            .expect("Type mismatch when computing key")
            .dupe())
    }

    /// Data that is static per the entire lifetime of Dice. These data are initialized at the
    /// time that Dice is initialized via the constructor.
    pub(crate) fn global_data(&self) -> &DiceData {
        &self.async_evaluator.dice.global_data
    }

    /// Data that is static for the lifetime of the current request context. This lifetime is
    /// the lifetime of the top-level `DiceComputation` used for all requests.
    /// The data is also specific to each request context, so multiple concurrent requests can
    /// each have their own individual data.
    pub(crate) fn per_transaction_data(&self) -> &UserComputationData {
        &self.async_evaluator.user_data
    }

    pub(crate) fn get_version(&self) -> VersionNumber {
        self.async_evaluator.per_live_version_ctx.get_version()
    }

    pub(crate) fn into_updater(self) -> TransactionUpdater {
        TransactionUpdater::new(
            self.async_evaluator.dice.dupe(),
            self.async_evaluator.user_data.dupe(),
        )
    }

    pub(crate) fn store_evaluation_data<T: Send + Sync + 'static>(
        &self,
        value: T,
    ) -> DiceResult<()> {
        let mut evaluation_data = self.evaluation_data.lock();
        if evaluation_data.0.is_some() {
            return Err(DiceError::duplicate_activation_data());
        }
        evaluation_data.0 = Some(Box::new(value) as _);
        Ok(())
    }

    pub(crate) fn cycle_guard<T: UserCycleDetectorGuard>(&self) -> DiceResult<Option<Arc<T>>> {
        self.cycles.cycle_guard()
    }

    fn notify_root(&self, key: DiceKey) -> Option<RootActivation> {
        let root_request_ordinal = self.root_request_ordinal.as_ref()?;
        let activation_tracker = self.async_evaluator.user_data.activation_tracker.as_ref()?;
        let ordinal = root_request_ordinal
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                next.checked_add(1)
            })
            .expect("transaction root request ordinal exhausted");
        let state = &self.async_evaluator.dice.state_handle;
        let activation = RootActivation::new(
            state.node_id(key),
            self.get_version(),
            ordinal,
            self.live_context_id(),
        );
        activation_tracker.root_activated(
            DynKey::ref_cast(self.async_evaluator.dice.key_index.get(key)),
            activation,
        );
        Some(activation)
    }
}

/// Context that is shared for all current live computations of the same version.
#[derive(Allocative, Derivative, Dupe, Clone)]
#[derivative(Debug)]
pub(crate) struct SharedLiveTransactionCtx {
    version: VersionNumber,
    version_epoch: VersionEpoch,
    #[derivative(Debug = "ignore")]
    cache: SharedCache,
}

#[allow(clippy::manual_async_fn, unused)]
impl SharedLiveTransactionCtx {
    pub(crate) fn new(v: VersionNumber, version_epoch: VersionEpoch, cache: SharedCache) -> Self {
        Self {
            version: v,
            version_epoch,
            cache,
        }
    }

    /// Compute "opaque" value where the value is only accessible via projections.
    /// Projections allow accessing derived results from the "opaque" value,
    /// where the dependency of reading a projection is the projection value rather
    /// than the entire opaque value.
    pub(crate) fn compute_opaque(
        &self,
        key: DiceKey,
        parent_key: ParentKey,
        eval: &AsyncEvaluator,
        cycles: UserCycleDetectorData,
        verified_matches: Option<&VerifiedDependencyMatches>,
    ) -> impl Future<Output = CancellableResult<DiceComputedValue>> + use<> {
        self.compute_opaque_with_root(key, parent_key, eval, cycles, None, verified_matches)
    }

    fn compute_opaque_with_root(
        &self,
        key: DiceKey,
        parent_key: ParentKey,
        eval: &AsyncEvaluator,
        cycles: UserCycleDetectorData,
        root: Option<RootActivation>,
        verified_matches: Option<&VerifiedDependencyMatches>,
    ) -> impl Future<Output = CancellableResult<DiceComputedValue>> + use<> {
        let mut cache_hit = false;
        let res: CancellableResult<DicePromise> = match self.cache.get(key) {
            DiceTaskRef::Computed(result) => {
                cache_hit = true;
                Ok(DicePromise::ready(result))
            }
            DiceTaskRef::Occupied(mut occupied) => {
                match occupied.get().depended_on_by(parent_key) {
                    Ok(promise) => {
                        debug!(msg = "shared state is waiting on existing task", k = ?key, v = ?self.version, v_epoch = ?self.version_epoch);
                        Ok(promise)
                    }
                    Err(_reason) => {
                        debug!(msg = "shared state has a cancelled task, spawning new one", k = ?key, v = ?self.version, v_epoch = ?self.version_epoch);

                        let eval = eval.dupe();
                        let events = DiceEventDispatcher::new(
                            eval.user_data.tracker.dupe(),
                            eval.dice.dupe(),
                        );

                        take_mut::take(occupied.get_mut(), |previous| {
                            DiceTaskWorker::spawn(
                                key,
                                self.version_epoch,
                                eval,
                                cycles,
                                events,
                                Some(PreviouslyCancelledTask { previous }),
                            )
                        });

                        // While we wouldn't have canceled the task, it could've already finished with a canceled result.
                        occupied.get().depended_on_by(parent_key)
                    }
                }
            }
            DiceTaskRef::Vacant(vacant) => {
                let matched = verified_matches.and_then(|batch| {
                    let state = &eval.dice.state_handle;
                    if state.graph_clear_pending() || self.cache.graph_cleared() {
                        return None;
                    }
                    batch.get(self.live_context_id(state.engine_id()), parent_key, key)
                });
                if let Some(matched) = matched {
                    let (task, completion) = inline_dice_task(key);
                    // Joiners use the same task. Release the shard before calling the tracker.
                    drop(vacant.insert(task));
                    completion
                        .finish(self.consume_verified_match(key, eval, matched))
                        .map(DicePromise::ready)
                } else {
                    debug!(msg = "shared state is empty, spawning new task", k = ?key, v = ?self.version, v_epoch = ?self.version_epoch);

                    let eval = eval.dupe();
                    let events =
                        DiceEventDispatcher::new(eval.user_data.tracker.dupe(), eval.dice.dupe());

                    let task =
                        DiceTaskWorker::spawn(key, self.version_epoch, eval, cycles, events, None);

                    // While we wouldn't have canceled the task, it could've already finished with a canceled result.
                    let result = task.depended_on_by(parent_key);
                    if result.is_ok() {
                        vacant.insert(task);
                    }
                    result
                }
            }
            DiceTaskRef::TransactionCancelled => Err(CancellationReason::TransactionCancelled),
        };

        let future = match res {
            Ok(v) => v.left_future(),
            Err(reason) => {
                let v = self.version;
                let v_epoch = self.version_epoch;
                async move {
                    debug!(msg = "computing shared state is cancelled", k = ?key, v = ?v, v_epoch = ?v_epoch);
                    tokio::task::yield_now().await;
                    Err(reason)
                }
                    .right_future()
            }
        };
        let tracks_rich_activations = cache_hit && eval.tracks_cached_rich_activation(key);
        // Keep root-only callback state inside the existing boxed instrumentation
        // branch. Ordinary nested computes retain their unboxed future layout.
        if tracks_rich_activations || root.is_some() {
            let version = self.version;
            let dice = eval.dice.dupe();
            let state = eval.dice.state_handle.dupe();
            let activation_tracker = eval.user_data.activation_tracker.dupe();
            async move {
                let result = future.await;
                if result.is_ok() && tracks_rich_activations {
                    if let Some(dependencies) = state.activation_dependencies(version, key).await {
                        if let Some(activation_info) = ActivationInfo::new_rich(
                            &dice.key_index,
                            &state,
                            &activation_tracker,
                            version,
                            key,
                            dependencies.iter_keys(),
                            ActivationKind::Reused,
                        ) {
                            activation_info.notify_rich_only();
                        }
                    }
                }
                if let (Ok(value), Some(root), Some(tracker)) = (&result, root, &activation_tracker)
                {
                    tracker.root_completed(
                        DynKey::ref_cast(dice.key_index.get(key)),
                        root,
                        value.value().validity().is_transient(),
                    );
                }
                result
            }
            .boxed()
            .right_future()
        } else {
            future.left_future()
        }
    }

    fn consume_verified_match(
        &self,
        key: DiceKey,
        eval: &AsyncEvaluator,
        matched: &VerifiedGraphMatch,
    ) -> CancellableResult<DiceComputedValue> {
        if self.cache.is_cancelled() {
            return Err(CancellationReason::TransactionCancelled);
        }

        if self.cache.graph_cleared() {
            return Err(CancellationReason::Rejected);
        }

        // The batch captured the value and its provenance together. The vacant
        // slot gives this request sole ownership of publishing that result for
        // the live version, even if the graph has since advanced.
        let log_started = dice_log::now_if_enabled();
        let state = &eval.dice.state_handle;
        state.record_consumed_match(
            VersionedGraphKey::new(self.version, key),
            self.version_epoch,
            matched.dependencies.dupe(),
        );
        if let Some(activation_info) = ActivationInfo::new_rich(
            &eval.dice.key_index,
            state,
            &eval.user_data.activation_tracker,
            self.version,
            key,
            matched.dependencies.iter_keys(),
            ActivationKind::Reused,
        ) {
            activation_info.notify_rich_only();
        }
        if log_started.is_some() {
            dice_log::record(eval.dice.key_index.get(key), "hit", log_started);
        }
        Ok(matched.value.dupe())
    }

    /// Compute "projection" based on deriving value
    pub(crate) fn compute_projection(
        &self,
        key: DiceKey,
        parent_key: ParentKey,
        state: CoreStateHandle,
        eval: SyncEvaluator,
        events: DiceEventDispatcher,
    ) -> CancellableResult<(DiceComputedValue, bool)> {
        let mut cache_hit = false;
        let result = match self.cache.get(key) {
            DiceTaskRef::Computed(value) => {
                cache_hit = true;
                DicePromise::ready(value)
            }
            DiceTaskRef::Occupied(mut occupied) => {
                match occupied.get().depended_on_by(parent_key) {
                    Ok(promise) => promise,
                    Err(_reason) => {
                        let task = unsafe {
                            // SAFETY: task completed below by `IncrementalEngine::project_for_key`
                            sync_dice_task(key)
                        };

                        *occupied.get_mut() = task;

                        occupied.get().depended_on_by(parent_key)?
                    }
                }
            }
            DiceTaskRef::Vacant(vacant) => {
                let task = unsafe {
                    // SAFETY: task completed below by `IncrementalEngine::project_for_key`
                    sync_dice_task(key)
                };

                vacant.insert(task).value().depended_on_by(parent_key)?
            }
            DiceTaskRef::TransactionCancelled => {
                // for projection keys, these are cheap and synchronous computes that should never
                // be cancelled
                let task = unsafe {
                    // SAFETY: task completed below by `IncrementalEngine::project_for_key`
                    sync_dice_task(key)
                };

                task.depended_on_by(parent_key)?
            }
        };

        project_for_key(
            state,
            result,
            key,
            self.version,
            self.version_epoch,
            eval,
            events,
        )
        .map(|value| (value, cache_hit))
    }

    pub(crate) fn get_version(&self) -> VersionNumber {
        self.version
    }

    fn live_context_id(&self, engine: u64) -> DiceLiveContextId {
        DiceLiveContextId::new(engine, self.version, self.version_epoch)
    }
}

/// Opaque data that the key may have provided during evalution via store_evaluation_data.
pub(crate) struct EvaluationData(Option<Box<dyn Any + Send + Sync + 'static>>);

impl EvaluationData {
    pub(crate) fn none() -> Self {
        Self(None)
    }

    pub(crate) fn into_activation_data(self) -> ActivationData {
        ActivationData::Evaluated(self.0)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use crate::impls::cache::DiceTaskRef;
    use crate::impls::core::versions::VersionEpoch;
    use crate::impls::ctx::SharedLiveTransactionCtx;
    use crate::impls::key::DiceKey;
    use crate::impls::key::ParentKey;
    use crate::impls::task::promise::DiceSyncResult;
    use crate::impls::task::sync_dice_task;
    use crate::impls::value::DiceComputedValue;

    impl SharedLiveTransactionCtx {
        pub(crate) fn inject(&self, k: DiceKey, v: DiceComputedValue) {
            // TODO(cjhopman): We should delete this. tests using it are doing weird things and
            // causing the transaction cache to be out of sync with what is possible in real
            // execution and it makes things really difficult to reason about. These tests
            // should be constructing the states they want to test via valid interactions
            // with things.
            let task = unsafe {
                // SAFETY: completed immediately below
                sync_dice_task(k)
            };
            let _r = task
                .depended_on_by(ParentKey::None)
                .unwrap()
                .sync_get_or_complete(|| DiceSyncResult::testing(v));

            match self.cache.get(k) {
                DiceTaskRef::Computed(_) => panic!("cannot inject already computed task"),
                DiceTaskRef::Occupied(o) => {
                    o.replace_entry(task);
                }
                DiceTaskRef::Vacant(v) => {
                    v.insert(task);
                }
                DiceTaskRef::TransactionCancelled => panic!("transaction cancelled"),
            }
        }

        pub(crate) fn testing_get_epoch(&self) -> VersionEpoch {
            self.version_epoch
        }
    }
}
