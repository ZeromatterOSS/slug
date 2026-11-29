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

use dice_error::result::CancellableResult;
use dice_error::result::CancellationReason;
use dice_futures::owning_future::OwningFuture;
use dice_futures::spawn::spawn_dropcancel;
use dice_futures::spawner::Spawner;
use dupe::Dupe;
use futures::FutureExt;
use futures::future::BoxFuture;

use crate::arc::Arc;
use crate::impls::key::DiceKey;
use crate::impls::task::dice::Cancellations;
use crate::impls::task::dice::DiceTask;
use crate::impls::task::dice::DiceTaskInternal;
use crate::impls::task::handle::DiceTaskHandle;
use crate::impls::value::DiceComputedValue;

pub(crate) mod dice;
pub(crate) mod handle;
pub(crate) mod promise;
mod state;

#[cfg(test)]
mod tests;

pub(crate) fn spawn_dice_task<S>(
    key: DiceKey,
    spawner: &dyn Spawner<S>,
    ctx: &S,
    f: impl for<'a, 'b> FnOnce(&'a mut DiceTaskHandle<'b>) -> BoxFuture<'a, Box<dyn Any + Send>> + Send,
) -> DiceTask {
    let internal = DiceTaskInternal::new(key);

    // detach the task, we'll cancel it explicitly if we want it canceled.
    // we don't observe the result via the future so we can just drop that.
    let (_fut, cancellation_handle) = spawn_dropcancel(
        {
            let internal = internal.dupe();
            |cancellations| {
                let handle = DiceTaskHandle::new(internal, cancellations);

                OwningFuture::new(handle, f).boxed()
            }
        },
        spawner,
        ctx,
    )
    .detach();

    DiceTask {
        internal,
        cancellations: Cancellations::new(cancellation_handle),
    }
}

/// Unsafe as this creates a Task that must be completed explicitly otherwise polling will never
/// complete.
pub(crate) unsafe fn sync_dice_task(key: DiceKey) -> DiceTask {
    let internal = DiceTaskInternal::new(key);

    DiceTask {
        internal,
        cancellations: Cancellations::not_cancellable(),
    }
}

/// Reserve a shared task whose result will be supplied in the caller's synchronous request.
/// Dropping the completion guard wakes waiters even if the activation tracker panics.
pub(crate) fn inline_dice_task(key: DiceKey) -> (DiceTask, InlineDiceTaskCompletion) {
    let task = unsafe {
        // SAFETY: the returned guard completes the task, including during unwinding.
        sync_dice_task(key)
    };
    let completion = InlineDiceTaskCompletion(Some(task.internal.dupe()));
    (task, completion)
}

pub(crate) struct InlineDiceTaskCompletion(Option<Arc<DiceTaskInternal>>);

impl InlineDiceTaskCompletion {
    pub(crate) fn finish(
        mut self,
        result: CancellableResult<DiceComputedValue>,
    ) -> CancellableResult<DiceComputedValue> {
        let internal = self.0.take().unwrap();
        match result {
            Ok(value) => internal.set_value(value),
            Err(reason) => {
                internal.report_terminated(reason);
                Err(reason)
            }
        }
    }
}

impl Drop for InlineDiceTaskCompletion {
    fn drop(&mut self) {
        if let Some(internal) = self.0.take() {
            internal.report_terminated(CancellationReason::HandleDropped);
        }
    }
}

pub(crate) struct PreviouslyCancelledTask {
    pub(crate) previous: DiceTask,
}
