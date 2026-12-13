/*
 * Copyright 2019 The Starlark in Rust Authors.
 * Copyright (c) Facebook, Inc. and its affiliates.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     https://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

use std::alloc::Layout;
use std::cell::Cell;
use std::cell::RefCell;
use std::cell::RefMut;
use std::cmp;
use std::fmt;
use std::fmt::Debug;
use std::fmt::Formatter;
use std::hash::Hash;
use std::hash::Hasher;
use std::marker::PhantomData;
use std::mem;
use std::mem::MaybeUninit;
use std::ops::Deref;
use std::ptr;
use std::sync::Arc;
use std::sync::Weak;
use std::sync::atomic::AtomicUsize;

use allocative::Allocative;
use bumpalo::Bump;
use dupe::Dupe;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_set::SmallSet;

use crate::cast;
use crate::cast::transmute;
use crate::collections::StarlarkHashValue;
use crate::eval::ExecutionBudget;
use crate::eval::ExecutionLimit;
use crate::eval::runtime::profile::instant::ProfilerInstant;
use crate::values::AllocFrozenValue;
use crate::values::AllocValue;
use crate::values::FrozenStringValue;
use crate::values::FrozenValueOfUnchecked;
use crate::values::FrozenValueTyped;
use crate::values::HeapSendable;
use crate::values::StarlarkValue;
use crate::values::StringValue;
use crate::values::Trace;
use crate::values::UnpackValue;
use crate::values::ValueOf;
use crate::values::ValueOfUnchecked;
use crate::values::ValueTyped;
use crate::values::layout::avalue::AValue;
use crate::values::layout::avalue::AValueImpl;
use crate::values::layout::heap::allocator::alloc::allocator::ChunkAllocator;
use crate::values::layout::heap::arena::Arena;
use crate::values::layout::heap::arena::ArenaVisitor;
use crate::values::layout::heap::arena::Reservation;
use crate::values::layout::heap::call_enter_exit::CallEnter;
use crate::values::layout::heap::call_enter_exit::CallExit;
use crate::values::layout::heap::call_enter_exit::NeedsDrop;
use crate::values::layout::heap::call_enter_exit::NoDrop;
use crate::values::layout::heap::deferred_trace::DeferredTraceQueue;
use crate::values::layout::heap::fast_cell::FastCell;
use crate::values::layout::heap::profile::by_type::HeapSummary;
use crate::values::layout::heap::repr::AValueOrForwardUnpack;
use crate::values::layout::heap::repr::AValueRepr;
use crate::values::layout::heap::send::HeapSyncable;
use crate::values::layout::value::FrozenValue;
use crate::values::layout::value::Value;
use crate::values::string::intern::interner::FrozenStringValueInterner;
use crate::values::string::intern::interner::StringValueInterner;

#[derive(Copy, Clone, Dupe)]
pub(crate) enum HeapKind {
    Unfrozen,
    Frozen,
}

/// An owned heap on which [`Value`]s can be allocated.
///
/// This type owns a [`Heap`] and derefs to it for convenience. Use [`OwnedHeap::new`]
/// to create a new heap.
pub struct OwnedHeap {
    /// Peak memory seen when a garbage collection takes place (may be lower than currently allocated)
    peak_allocated: Cell<usize>,
    arena: FastCell<Arena<Bump>>,
    str_interner: RefCell<StringValueInterner<'static>>,
    execution_budget: Option<Arc<ExecutionBudget>>,
}

impl Debug for OwnedHeap {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        Debug::fmt(&self.as_ref(), f)
    }
}

impl Default for OwnedHeap {
    fn default() -> Self {
        Self::new()
    }
}

impl OwnedHeap {
    /// Create a new [`OwnedHeap`].
    pub fn new() -> Self {
        Self::new_with_execution_budget(None)
    }

    pub(crate) fn new_with_execution_budget(
        execution_budget: Option<Arc<ExecutionBudget>>,
    ) -> Self {
        Self {
            peak_allocated: Default::default(),
            arena: Default::default(),
            str_interner: Default::default(),
            execution_budget,
        }
    }

    /// Get access to the underlying [`Heap`].
    pub fn as_ref<'v>(&'v self) -> Heap<'v> {
        Heap(self, PhantomData)
    }

    pub(crate) fn execution_budget(&self) -> Option<&Arc<ExecutionBudget>> {
        self.execution_budget.as_ref()
    }
}

/// A heap on which [`Value`]s can be allocated. The values will be annotated with the heap lifetime.
#[derive(Copy, Clone, Dupe)]
// `PhantomData` is needed to make the type invariant in `'v` - without that, branding doesn't mean
// anything.
pub struct Heap<'v>(&'v OwnedHeap, PhantomData<fn(&'v ()) -> &'v ()>);

impl<'v> Debug for Heap<'v> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let mut x = f.debug_struct("Heap");
        x.field(
            "bytes",
            &self.0.arena.try_borrow().map(|x| x.allocated_bytes()),
        );
        x.finish()
    }
}

impl<'v> Heap<'v> {
    /// Monotone account shared by all cooperating heaps in this request.
    pub fn execution_budget(self) -> Option<&'v ExecutionBudget> {
        self.0.execution_budget.as_deref()
    }

    pub(crate) fn bounded_operation_budget(self) -> Option<&'v ExecutionBudget> {
        self.execution_budget()
            .filter(|budget| budget.bounds_operations())
    }

    /// Create a heap and use it within the closure
    ///
    /// Heap is discarded at the end of the closure.
    pub fn temp<F, R>(f: F) -> R
    where
        F: for<'v2> FnOnce(Heap<'v2>) -> R,
    {
        let heap = OwnedHeap::new();
        f(heap.as_ref())
    }

    pub(in crate::values::layout) fn string_interner(self) -> RefMut<'v, StringValueInterner<'v>> {
        // SAFETY: The lifetime of the interner is the lifetime of the heap.
        unsafe {
            transmute!(
                RefMut<'v, StringValueInterner<'static>>,
                RefMut<'v, StringValueInterner<'v>>,
                self.0.str_interner.borrow_mut()
            )
        }
    }

    pub(crate) fn trace_interner(self, tracer: &Tracer<'v>) {
        self.string_interner().trace(tracer);
    }
}

/// A heap on which [`FrozenValue`]s can be allocated.
/// Can be kept alive by a [`FrozenHeapRef`].
#[derive(Default)]
pub struct FrozenHeap {
    /// My memory.
    arena: Arena<ChunkAllocator>,
    /// Memory I depend on.
    refs: RefCell<SmallSet<FrozenHeapRef>>,
    /// String interner.
    str_interner: RefCell<FrozenStringValueInterner>,
}

/// `FrozenHeap` when it is no longer modified and can be share between threads.
/// Although, `arena` is not safe to share between threads, but at least `refs` is.
#[derive(Default, Allocative)]
#[allow(clippy::non_send_fields_in_send_ty)]
struct FrozenFrozenHeap {
    arena: Arena<ChunkAllocator>,
    refs: Box<[FrozenHeapRef]>,
}

// Safe because we never mutate the Arena other than with &mut
unsafe impl Sync for FrozenFrozenHeap {}
unsafe impl Send for FrozenFrozenHeap {}

impl Debug for FrozenHeap {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let mut x = f.debug_struct("FrozenHeap");
        x.field("bytes", &self.arena.allocated_bytes());
        x.field("refs", &self.refs.try_borrow().map(|x| x.len()));
        x.finish()
    }
}

impl Debug for FrozenFrozenHeap {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let mut x = f.debug_struct("FrozenHeap");
        x.field("bytes", &self.arena.allocated_bytes());
        x.field("refs", &self.refs.len());
        x.finish()
    }
}

/// A reference to a [`FrozenHeap`] that keeps alive all values on the underlying heap.
/// Note that the [`Hash`] is consistent for a single [`FrozenHeapRef`], but non-deterministic
/// across executions and distinct but observably identical [`FrozenHeapRef`] values.
#[derive(Default, Clone, Dupe, Debug, Allocative)]
// The Eq/Hash are by pointer rather than value, since we produce unique values
// given an underlying FrozenHeap.
pub struct FrozenHeapRef(Option<Arc<FrozenFrozenHeap>>);

fn _test_frozen_heap_ref_send_sync()
where
    FrozenHeapRef: Send + Sync,
{
}

impl Hash for FrozenHeapRef {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if let Some(arc) = &self.0 {
            let x: &FrozenFrozenHeap = Deref::deref(&arc);
            ptr::hash(x, state);
        }
    }
}

impl PartialEq<FrozenHeapRef> for FrozenHeapRef {
    fn eq(&self, other: &FrozenHeapRef) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        }
    }
}

impl Eq for FrozenHeapRef {}

/// Allocation identity only. This keeps the reference-counted shell allocated,
/// without keeping the arena, its payload or its referenced heaps alive.
#[derive(Debug)]
pub(crate) struct WeakFrozenHeapIdentity(Weak<FrozenFrozenHeap>);

impl WeakFrozenHeapIdentity {
    pub(crate) fn matches(&self, heap: &FrozenHeapRef) -> bool {
        heap.0
            .as_ref()
            .is_some_and(|heap| self.0.as_ptr() == Arc::as_ptr(heap))
    }

    pub(crate) fn shell_bytes() -> usize {
        std::mem::size_of::<FrozenFrozenHeap>()
            + 2 * std::mem::size_of::<AtomicUsize>()
            + std::mem::align_of::<FrozenFrozenHeap>()
    }

    #[cfg(test)]
    pub(crate) fn is_live(&self) -> bool {
        self.0.strong_count() != 0
    }
}

impl Allocative for WeakFrozenHeapIdentity {
    fn visit<'a, 'b: 'a>(&self, visitor: &'a mut allocative::Visitor<'b>) {
        let mut visitor = visitor.enter_self_sized::<Self>();
        // The standard Arc shell has two counters followed by the aligned
        // payload. Quote its inline storage even after the payload is dropped.
        // Charging each weak token independently is conservative for aliases.
        visitor
            .enter_unique(
                allocative::Key::new("weak_frozen_heap_shell"),
                Self::shell_bytes(),
            )
            .exit();
        visitor.exit();
    }
}

impl FrozenHeapRef {
    pub(crate) fn weak_identity(&self) -> Option<WeakFrozenHeapIdentity> {
        self.0
            .as_ref()
            .map(|heap| WeakFrozenHeapIdentity(Arc::downgrade(heap)))
    }

    /// Number of bytes allocated on this heap, not including any memory
    /// allocated outside of the starlark heap.
    pub fn allocated_bytes(&self) -> usize {
        self.0.as_ref().map_or(0, |a| a.arena.allocated_bytes())
    }

    /// Number of bytes allocated by the heap but not filled.
    /// Note that these bytes will _never_ be filled as no further allocations can
    /// be made on this heap (it has been sealed).
    pub fn available_bytes(&self) -> usize {
        self.0.as_ref().map_or(0, |a| a.arena.available_bytes())
    }

    /// Obtain a summary of how much memory is currently allocated by this heap.
    /// Doesn't include the heaps it keeps alive by reference.
    pub fn allocated_summary(&self) -> HeapSummary {
        self.0
            .as_ref()
            .map_or_else(HeapSummary::default, |a| a.arena.allocated_summary())
    }
}

impl FrozenHeap {
    pub(crate) fn checked_chunk_value_size<A: AValue<'static>>(
        extra_len: usize,
    ) -> Option<crate::values::layout::value_alloc_size::ValueAllocSize> {
        A::checked_alloc_size_for_extra_len(extra_len)
            .filter(|size| ChunkAllocator::fits_fresh_chunk(size.size()))
    }

    /// Create a new [`FrozenHeap`].
    pub fn new() -> Self {
        Self::default()
    }

    /// After all values have been allocated, convert the [`FrozenHeap`] into a
    /// [`FrozenHeapRef`] which can be [`clone`](Clone::clone)d, shared between threads,
    /// and ensures the underlying values allocated on the [`FrozenHeap`] remain valid.
    pub fn into_ref(self) -> FrozenHeapRef {
        let FrozenHeap {
            mut arena, refs, ..
        } = self;
        arena.finish();
        let refs = refs.into_inner();
        if arena.is_empty() && refs.is_empty() {
            FrozenHeapRef::default()
        } else {
            FrozenHeapRef(Some(Arc::new(FrozenFrozenHeap {
                arena,
                refs: refs.into_iter().collect(),
            })))
        }
    }

    /// Publish a heap containing a bounded freeze's already allocated module object.
    pub(crate) fn into_ref_after_bounded_freeze(
        self,
        budget: &ExecutionBudget,
    ) -> Result<FrozenHeapRef, ExecutionLimit> {
        let FrozenHeap {
            mut arena, refs, ..
        } = self;
        let refs = refs.into_inner();
        let count = refs.len();
        let dependencies = Layout::array::<FrozenHeapRef>(count)
            .map_err(|_| budget.refuse(ExecutionLimit::AllocationBytes))?;
        // The pinned std ArcInner has two atomic counters before its payload.
        let owner = Layout::new::<[AtomicUsize; 2]>()
            .extend(Layout::new::<FrozenFrozenHeap>())
            .map_err(|_| budget.refuse(ExecutionLimit::AllocationBytes))?
            .0
            .pad_to_align();
        let bytes = dependencies
            .size()
            .checked_add(owner.size())
            .ok_or_else(|| budget.refuse(ExecutionLimit::AllocationBytes))?;
        budget.charge(1 + count.max(ExecutionBudget::text_work(bytes)), bytes)?;
        let mut retained = Vec::new();
        retained
            .try_reserve_exact(count)
            .map_err(|_| budget.refuse(ExecutionLimit::AllocationFailed))?;
        retained.extend(refs);
        if retained.capacity() != count {
            budget.charge(count, dependencies.size())?;
        }
        let refs = retained.into_boxed_slice();
        arena.finish();
        Ok(FrozenHeapRef(Some(Arc::new(FrozenFrozenHeap {
            arena,
            refs,
        }))))
    }

    /// Keep the argument [`FrozenHeapRef`] alive as long as this [`FrozenHeap`]
    /// is kept alive. Used if a [`FrozenValue`] in this heap points at values in another
    /// [`FrozenHeap`].
    pub fn add_reference(&self, heap: &FrozenHeapRef) {
        if heap.0.is_none() {
            return;
        }

        let mut refs = self.refs.borrow_mut();
        if !refs.contains(heap) {
            refs.insert(heap.dupe());
        }
    }

    /// Retain the original frozen heap after admitting lookup and any growth.
    pub fn add_reference_budgeted(
        &self,
        heap: &FrozenHeapRef,
        budget: &ExecutionBudget,
    ) -> Result<(), ExecutionLimit> {
        budget.charge(1, 0)?;
        if heap.0.is_none() {
            return Ok(());
        }

        let mut refs = self.refs.borrow_mut();
        let key = Hashed::new(heap);
        let charge = |work, bytes| budget.charge(work, bytes);
        let map_error = |error| match error {
            BoundedMapError::Operation(limit) => limit,
            BoundedMapError::SizeOverflow => budget.refuse(ExecutionLimit::AllocationBytes),
            BoundedMapError::AllocationFailed => budget.refuse(ExecutionLimit::AllocationFailed),
            BoundedMapError::RowCountMismatch => unreachable!("membership inserts at most one row"),
        };
        if refs
            .contains_hashed_bounded(key, charge)
            .map_err(map_error)?
        {
            return Ok(());
        }
        refs.try_insert_unique_hashed_bounded(key.cloned(), charge)
            .map_err(map_error)
    }

    pub(in crate::values::layout) fn string_interner(
        &self,
    ) -> RefMut<'_, FrozenStringValueInterner> {
        self.str_interner.borrow_mut()
    }

    pub(in crate::values::layout) fn alloc_raw<'fv, T>(
        &'fv self,
        x: AValueImpl<'fv, T>,
    ) -> FrozenValueTyped<'fv, T::StarlarkValue>
    where
        T: AValue<'fv, ExtraElem = ()>,
        T::StarlarkValue: HeapSendable<'fv>,
        T::StarlarkValue: HeapSyncable<'fv>,
    {
        let v: &AValueRepr<AValueImpl<T>> = self.arena.alloc(x);
        FrozenValueTyped::new_repr(v)
    }

    pub(in crate::values::layout) fn alloc_raw_extra<'fv, T>(
        &'fv self,
        x: AValueImpl<'fv, T>,
    ) -> (
        FrozenValueTyped<'fv, T::StarlarkValue>,
        *mut [MaybeUninit<T::ExtraElem>],
    )
    where
        T: AValue<'fv>,
        T::StarlarkValue: HeapSendable<'fv>,
        T::StarlarkValue: HeapSyncable<'fv>,
    {
        let (v, extra) = self.arena.alloc_extra(x);
        let v = unsafe { FrozenValueTyped::new_repr(&*v) };
        (v, extra)
    }

    #[inline]
    pub(in crate::values::layout) fn alloc_str_init(
        &self,
        len: usize,
        hash: StarlarkHashValue,
        init: impl FnOnce(*mut u8),
    ) -> FrozenStringValue {
        let v = self.arena.alloc_str_init(len, hash, init);

        unsafe {
            let value = FrozenValue::new_ptr(&*v, true);
            FrozenStringValue::new_unchecked(value)
        }
    }

    /// Allocate a new value on a [`FrozenHeap`].
    pub fn alloc<T: AllocFrozenValue>(&self, val: T) -> FrozenValue {
        val.alloc_frozen_value(self)
    }

    /// Allocate a value and return [`ValueOfUnchecked`] of it.
    pub fn alloc_typed_unchecked<T: AllocFrozenValue>(
        &self,
        val: T,
    ) -> FrozenValueOfUnchecked<'static, T> {
        FrozenValueOfUnchecked::new(val.alloc_frozen_value(self))
    }

    /// Number of bytes allocated on this heap, not including any memory
    /// allocated outside of the starlark heap.
    pub fn allocated_bytes(&self) -> usize {
        self.arena.allocated_bytes()
    }

    /// Number of bytes allocated by the heap but not yet filled.
    pub fn available_bytes(&self) -> usize {
        self.arena.available_bytes()
    }

    /// Obtain a summary of how much memory is currently allocated by this heap.
    pub fn allocated_summary(&self) -> HeapSummary {
        self.arena.allocated_summary()
    }

    pub(crate) fn reserve_with_extra<'v, 'v2, T: AValue<'v2>>(
        &'v self,
        extra_len: usize,
    ) -> (
        FrozenValue,
        Reservation<'v2, T>,
        *mut [MaybeUninit<T::ExtraElem>],
    ) {
        let (r, extra) = self.arena.reserve_with_extra::<T>(extra_len);
        let fv = FrozenValue::new_ptr(unsafe { cast::ptr_lifetime(r.ptr()) }, false);
        (fv, r, extra)
    }
}

impl<'v> Heap<'v> {
    /// Number of bytes allocated on this heap, not including any memory
    /// allocated outside of the starlark heap.
    pub fn allocated_bytes(self) -> usize {
        self.0.arena.borrow().allocated_bytes()
    }

    /// Peak memory allocated to this heap, even if the value is now lower
    /// as a result of a subsequent garbage collection.
    pub fn peak_allocated_bytes(&self) -> usize {
        cmp::max(self.allocated_bytes(), self.0.peak_allocated.get())
    }

    /// Number of bytes allocated by the heap but not yet filled.
    pub fn available_bytes(&self) -> usize {
        self.0.arena.borrow().available_bytes()
    }

    pub(in crate::values::layout) fn alloc_raw<A>(
        self,
        x: AValueImpl<'v, A>,
    ) -> ValueTyped<'v, A::StarlarkValue>
    where
        A: AValue<'v, ExtraElem = ()>,
        A::StarlarkValue: HeapSendable<'v>,
    {
        let arena = self.0.arena.borrow();
        let v: &AValueRepr<_> = arena.alloc(x);
        ValueTyped::new_repr(v)
    }

    pub(in crate::values::layout) fn alloc_raw_extra<A>(
        self,
        x: AValueImpl<'v, A>,
    ) -> (
        ValueTyped<'v, A::StarlarkValue>,
        *mut [MaybeUninit<A::ExtraElem>],
    )
    where
        A: AValue<'v>,
        A::StarlarkValue: HeapSendable<'v>,
    {
        let arena = self.0.arena.borrow();
        let (v, extra) = arena.alloc_extra(x);
        let v = unsafe { ValueTyped::new_repr(&*v) };
        (v, extra)
    }

    pub(in crate::values::layout) fn alloc_str_init(
        self,
        len: usize,
        hash: StarlarkHashValue,
        init: impl FnOnce(*mut u8),
    ) -> StringValue<'v> {
        let arena = self.0.arena.borrow();
        let v = arena.alloc_str_init(len, hash, init);

        // We have an arena inside a RefCell which stores ValueMem<'v>
        // However, we promise not to clear the RefCell other than for GC
        // so we can make the `arena` available longer
        unsafe {
            let value = Value::new_ptr(&*v, true);
            StringValue::new_unchecked(value)
        }
    }

    /// Allocate a new value on a [`Heap`].
    pub fn alloc<T: AllocValue<'v>>(self, x: T) -> Value<'v> {
        x.alloc_value(self)
    }

    /// Allocate a value and return [`ValueTyped`] of it.
    /// Can fail if the [`AllocValue`] trait generates a different type on the heap.
    pub fn alloc_typed<T: AllocValue<'v> + StarlarkValue<'v>>(self, x: T) -> ValueTyped<'v, T> {
        ValueTyped::new(self.alloc(x)).expect("just allocated value must have the right type")
    }

    /// Allocate a value and return [`ValueOfUnchecked`] of it.
    pub fn alloc_typed_unchecked<T: AllocValue<'v>>(self, x: T) -> ValueOfUnchecked<'v, T> {
        ValueOfUnchecked::new(self.alloc(x))
    }

    /// Allocate a value and return [`ValueOf`] of it.
    pub fn alloc_value_of<T>(self, x: T) -> ValueOf<'v, &'v T>
    where
        T: AllocValue<'v>,
        &'v T: UnpackValue<'v>,
    {
        let value = self.alloc(x);
        ValueOf::unpack_value(value)
            .unwrap()
            .expect("just allocate value must be unpackable to the type of value")
    }

    pub(crate) unsafe fn visit_arena(
        self,
        forward_heap_kind: HeapKind,
        v: &mut impl ArenaVisitor<'v>,
    ) {
        unsafe { (*self.0.arena.get_mut()).visit_arena(HeapKind::Unfrozen, forward_heap_kind, v) }
    }

    /// Garbage collect any values that are unused. This function is _unsafe_ in
    /// the sense that any `Value<'v>` not returned by `Tracer` _will become
    /// invalid_. Furthermore, any references to values, e.g `&'v str` will
    /// also become invalid. All reachable unfrozen objects must belong to this
    /// collecting heap; foreign frozen values are permitted.
    pub(crate) unsafe fn garbage_collect(self, f: impl FnOnce(&Tracer<'v>)) -> crate::Result<()> {
        unsafe {
            // Record the highest peak, so it never decreases
            self.0.peak_allocated.set(self.peak_allocated_bytes());
            self.garbage_collect_internal(f)
        }
    }

    unsafe fn garbage_collect_internal(self, f: impl FnOnce(&Tracer<'v>)) -> crate::Result<()> {
        // Preallocate the whole queue before any original header/root changes.
        let deferred = DeferredTraceQueue::new(self.allocated_bytes())?;
        unsafe { self.garbage_collect_with_queue(f, deferred) }
    }

    #[cfg(test)]
    pub(super) unsafe fn garbage_collect_with_queue_limit(
        self,
        limit: usize,
        f: impl FnOnce(&Tracer<'v>),
    ) -> crate::Result<()> {
        let deferred = DeferredTraceQueue::with_limit(self.allocated_bytes(), limit)?;
        unsafe { self.garbage_collect_with_queue(f, deferred) }
    }

    unsafe fn garbage_collect_with_queue(
        self,
        f: impl FnOnce(&Tracer<'v>),
        deferred: DeferredTraceQueue<'v>,
    ) -> crate::Result<()> {
        unsafe {
            // Must rewrite all Value's so they point at the new heap.
            // Take the arena out of the heap to make sure nobody allocates in it,
            // but hold the reference until the GC is done.
            let _arena = self.0.arena.take();

            let tracer = Tracer::<'v> {
                arena: Arena::default(),
                phantom: PhantomData,
                deferred,
            };
            f(&tracer);
            // Complex payloads are initialized but their child fields must all
            // be rewritten before the old arena can be released.
            tracer.deferred.drain(&tracer);
            self.0.arena.set(tracer.arena);
        }
        Ok(())
    }

    /// Obtain a summary of how much memory is currently allocated by this heap.
    pub fn allocated_summary(self) -> HeapSummary {
        self.0.arena.borrow().allocated_summary()
    }

    pub(crate) fn record_call_enter(self, function: Value<'v>) {
        let time = ProfilerInstant::now();
        assert!(mem::needs_drop::<CallEnter<NeedsDrop>>());
        assert!(!mem::needs_drop::<CallEnter<NoDrop>>());
        self.alloc_complex_no_freeze(CallEnter {
            function,
            time,
            maybe_drop: NeedsDrop,
        });
        self.alloc_complex_no_freeze(CallEnter {
            function,
            time,
            maybe_drop: NoDrop,
        });
    }

    pub(crate) fn record_call_exit(self) {
        let time = ProfilerInstant::now();
        assert!(mem::needs_drop::<CallExit<NeedsDrop>>());
        assert!(!mem::needs_drop::<CallExit<NoDrop>>());
        self.alloc_simple(CallExit {
            time,
            maybe_drop: NeedsDrop,
        });
        self.alloc_simple(CallExit {
            time,
            maybe_drop: NoDrop,
        });
    }
}

/// Used to perform garbage collection by [`Trace::trace`](crate::values::Trace::trace).
pub struct Tracer<'v> {
    arena: Arena<Bump>,
    phantom: PhantomData<&'v ()>,
    deferred: DeferredTraceQueue<'v>,
}

impl<'v> Tracer<'v> {
    /// Walk over a value during garbage collection.
    ///
    /// Complex descendants may be queued. Only their initialized type/pointer
    /// may be inspected until the entire collection finishes; do not trace an
    /// already rewritten field a second time.
    pub fn trace(&self, value: &mut Value<'v>) {
        *value = self.adjust(*value)
    }

    /// Queue an initialized target payload exactly once after its old header
    /// was forwarded. The same-heap GC contract bounds all queue insertions.
    pub(in crate::values::layout) unsafe fn defer_trace<T: crate::values::Trace<'v>>(
        &self,
        payload: *mut T,
    ) {
        unsafe { self.deferred.push(payload) };
    }

    /// Helper function to annotate that this field has been considered for tracing,
    /// but is not relevant because it has a static lifetime containing no relevant values.
    /// Does nothing.
    pub fn trace_static<T: ?Sized + 'static>(&self, value: &T) {
        // Nothing to do because T can't contain the lifetime 'v
        let _ = value;
    }

    pub(crate) fn reserve<T: AValue<'v, ExtraElem = ()>>(&self) -> (Value<'v>, Reservation<'v, T>) {
        let (v, r, extra) = self.reserve_with_extra::<T>(0);
        let extra = unsafe { &mut *extra };
        debug_assert!(extra.is_empty());
        (v, r)
    }

    pub(crate) fn reserve_with_extra<T: AValue<'v>>(
        &self,
        extra_len: usize,
    ) -> (
        Value<'v>,
        Reservation<'v, T>,
        *mut [MaybeUninit<T::ExtraElem>],
    ) {
        assert!(!T::IS_STR, "strings cannot be reserved");
        let (r, extra) = self.arena.reserve_with_extra::<T>(extra_len);
        let v = Value::new_ptr(unsafe { cast::ptr_lifetime(r.ptr()) }, false);
        (v, r, extra)
    }

    pub(crate) fn alloc_str(&self, x: &str) -> Value<'v> {
        let v = self.arena.alloc_str(x);
        unsafe { Value::new_ptr(&*v, true) }
    }

    fn adjust(&self, value: Value<'v>) -> Value<'v> {
        // Case 1, doesn't point at the old arena
        if !value.0.is_unfrozen() {
            return value;
        }
        let old_val = value.0.unpack_ptr().unwrap();

        // Case 2: We have already been replaced with a forwarding, or need to freeze
        match old_val.unpack() {
            AValueOrForwardUnpack::Forward(x) => unsafe { x.forward_ptr().unpack_unfrozen_value() },
            AValueOrForwardUnpack::Header(v) => unsafe { v.unpack().heap_copy(self) },
        }
    }
}

#[cfg(test)]
mod tests {
    use starlark_derive::starlark_module;
    use starlark_map::Hashed;
    use starlark_map::small_set::SmallSet;

    use super::FrozenHeap;
    use super::FrozenHeapRef;
    use super::Heap;
    use crate as starlark;
    use crate::assert::Assert;
    use crate::environment::GlobalsBuilder;
    use crate::eval::ExecutionBudget;
    use crate::eval::ExecutionLimit;
    use crate::values::OwnedFrozenValue;
    use crate::values::StringValue;

    #[test]
    fn test_send_sync()
    where
        FrozenHeapRef: Send + Sync,
    {
    }

    #[test]
    fn budgeted_owner_attachment_retains_the_exact_original() {
        let original = OwnedFrozenValue::alloc("published original");
        let destination = FrozenHeap::new();
        let bytes = SmallSet::<FrozenHeapRef>::with_capacity(1)
            .retained_storage_bytes_upper_bound()
            .unwrap();

        let short = ExecutionBudget::new(2, bytes - 1, 8);
        assert_eq!(
            original.owned_value_budgeted(&destination, &short).err(),
            Some(ExecutionLimit::AllocationBytes)
        );
        assert!(destination.refs.borrow().is_empty());

        let exact = ExecutionBudget::new(2, bytes, 8);
        let value = original.owned_value_budgeted(&destination, &exact).unwrap();
        assert!(value.ptr_eq(original.value()));
        assert_eq!(exact.charge(0, 1), Err(ExecutionLimit::AllocationBytes));

        let duplicate = ExecutionBudget::new(3, 0, 8);
        destination
            .add_reference_budgeted(original.owner(), &duplicate)
            .unwrap();
        assert_eq!(duplicate.charge(1, 0), Err(ExecutionLimit::Work));
        assert_eq!(destination.refs.borrow().len(), 1);
        drop(original);
        assert_eq!(value.unpack_str(), Some("published original"));
    }

    #[test]
    fn budgeted_owner_growth_and_index_probe_refusals_preserve_guards() {
        let originals = std::array::from_fn::<_, 66, _>(|_| {
            OwnedFrozenValue::alloc("independently owned original")
        });
        let destination = FrozenHeap::new();
        let room = ExecutionBudget::new(1 << 20, 1 << 20, 8);
        for original in &originals[..64] {
            destination
                .add_reference_budgeted(original.owner(), &room)
                .unwrap();
        }
        let assert_retained_prefix = |count| {
            let refs = destination.refs.borrow();
            assert_eq!(refs.len(), count);
            assert!(
                refs.iter()
                    .eq(originals[..count].iter().map(OwnedFrozenValue::owner))
            );
        };
        let short = ExecutionBudget::new(1 << 20, 0, 8);
        assert_eq!(
            destination.add_reference_budgeted(originals[64].owner(), &short),
            Err(ExecutionLimit::AllocationBytes)
        );
        assert_retained_prefix(64);
        destination
            .add_reference_budgeted(originals[64].owner(), &room)
            .unwrap();
        assert_retained_prefix(65);

        let measure_lookup = |original: &OwnedFrozenValue| {
            let mut work = 0;
            let found = destination
                .refs
                .borrow()
                .contains_hashed_bounded(Hashed::new(original.owner()), |steps, bytes| {
                    assert_eq!(bytes, 0);
                    work += steps;
                    Ok::<_, ExecutionLimit>(())
                })
                .unwrap();
            (found, work)
        };
        let (found, lookup_work) = measure_lookup(&originals[0]);
        assert!(found);
        assert!(lookup_work < destination.refs.borrow().len());
        let short = ExecutionBudget::new(lookup_work, 0, 8);
        assert_eq!(
            destination.add_reference_budgeted(originals[0].owner(), &short),
            Err(ExecutionLimit::Work)
        );
        let exact = ExecutionBudget::new(1 + lookup_work, 0, 8);
        destination
            .add_reference_budgeted(originals[0].owner(), &exact)
            .unwrap();
        assert_eq!(exact.charge(1, 0), Err(ExecutionLimit::Work));
        assert_retained_prefix(65);

        // Admit membership and row production, with no remaining index probe work.
        let (found, lookup_work) = measure_lookup(&originals[65]);
        assert!(!found);
        let short = ExecutionBudget::new(1 + lookup_work + 1, 0, 8);
        assert_eq!(
            destination.add_reference_budgeted(originals[65].owner(), &short),
            Err(ExecutionLimit::Work)
        );
        assert_retained_prefix(65);

        let no_growth = ExecutionBudget::new(1 << 20, 0, 8);
        destination
            .add_reference_budgeted(originals[65].owner(), &no_growth)
            .unwrap();
        assert_retained_prefix(66);
        assert!(destination.refs.borrow().contains(originals[65].owner()));
    }

    #[test]
    fn test_string_reallocated_on_heap() {
        Heap::temp(|heap| {
            let first = heap.alloc_str("xx");
            let second = heap.alloc_str("xx");
            assert!(
                !first.to_value().ptr_eq(second.to_value()),
                "Plain allocations should recreate values. Note assertion negation."
            );
        });
    }

    #[test]
    fn test_interned_string_equal() {
        Heap::temp(|heap| {
            let first = heap.alloc_str_intern("xx");
            let second = heap.alloc_str_intern("xx");
            assert!(
                first.to_value().ptr_eq(second.to_value()),
                "Interned allocations should be equal."
            );
        });
    }

    #[starlark_module]
    fn validate_str_interning(globals: &mut GlobalsBuilder) {
        fn append_x<'v>(str: StringValue<'v>, heap: Heap<'v>) -> anyhow::Result<StringValue<'v>> {
            Ok(heap.alloc_str_intern(&(str.as_str().to_owned() + "x")))
        }
    }

    #[test]
    fn test_interned_str_starlark() {
        let mut a = Assert::new();
        a.globals_add(validate_str_interning);

        a.pass(
            r#"
x = append_x("foo")
assert_eq(x, "foox")
garbage_collect()
assert_eq(x, "foox")
        "#,
        );
    }
}
