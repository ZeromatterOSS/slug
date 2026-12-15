//! Native allocation coverage only. Pointer membership never authenticates
//! semantic state, request provenance, file contents, or filesystem authority.
use std::alloc::Layout;
use std::fmt;
use std::sync::Mutex;

use slug_workspace_v2::BudgetedImageBlock;
use slug_workspace_v2::ImageDescriptorReservation;
use starlark_map::StarlarkHashValue;
use starlark_map::small_map::SmallMap;

use super::*;

mod accepted;
pub(super) use accepted::AcceptedBodyComparison;
pub(in crate::runtime) use accepted::AcceptedFinalBodySource;

mod recovery;
pub(in crate::runtime) use recovery::NativeBodyAdmission;
pub(in crate::runtime) use recovery::NativeBodyRefusal;

type BodyKey = RepositoryWorkspaceBodyAllocation;
type Visitor<'a> = dyn FnMut(&RepositoryWorkspaceBody) -> Result<(), PhysicalRootError> + 'a;

fn key(body: &RepositoryWorkspaceBody) -> BodyKey {
    body.allocation_identity()
}

#[derive(Clone)]
pub(in crate::runtime) struct NativeBodyLease(BudgetedImageBlock<RepositoryWorkspaceBody>);
impl NativeBodyLease {
    pub(in crate::runtime) fn body(&self) -> &RepositoryWorkspaceBody {
        self.0.get()
    }
}
impl fmt::Debug for NativeBodyLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeBodyLease")
            .field("length", &self.body().len())
            .finish_non_exhaustive()
    }
}

struct Origin {
    resources: Arc<RepositoryRootResources>,
    scope: Arc<SourceServiceScope>,
    reservation: Arc<RepositoryWorkspaceReservation>,
    // The associated data owners precede their control reservation.
    _credit: ImageDescriptorReservation,
}
impl Origin {
    fn check(&self, active: &dyn Fn() -> bool) -> Result<(), PhysicalRootError> {
        check(&self.scope, active)
    }
}

/// A single root-local, flat, append-only collection. Never enters DICE.
pub(in crate::runtime) struct NativeBodyLedger {
    storage: Mutex<BodyMap>,
    origin: Arc<Origin>,
    _credit: ImageDescriptorReservation,
}

/// Unknown incoming/capture allocations. Keep this alive until all corresponding
/// raw semantic owners have retired, including on failed completion/commit.
pub(in crate::runtime) struct NativeBodyCandidates {
    storage: BodyMap,
    ledger: Arc<NativeBodyLedger>,
    _credit: ImageDescriptorReservation,
}

/// Filtered final-data coverage, deliberately without a ledger/history edge.
pub(in crate::runtime) struct NativeBodySet {
    storage: FinalBodyStorage,
    origin: Arc<Origin>,
    _credit: ImageDescriptorReservation,
}

enum FinalBodyStorage {
    Compact(Vec<NativeBodyLease>),
    Indexed(BodyMap),
}

/// Admission for a fresh allocation. Allocate its actual Arc only AFTER this
/// succeeds. On a failed finish, the unpublished body drops before this credit.
pub(in crate::runtime) struct PendingNativeBody {
    length: usize,
    origin: Arc<Origin>,
    credit: ImageDescriptorReservation,
    payload_refusal: Option<recovery::PayloadLimit>,
}

struct BodyMap {
    bodies: SmallMap<BodyKey, NativeBodyLease>,
    credit: ImageDescriptorReservation,
}
impl BodyMap {
    fn new(resources: &RepositoryRootResources) -> Result<Self, PhysicalRootError> {
        Ok(Self {
            bodies: SmallMap::new(),
            credit: resources.reserve_body_bytes(std::mem::size_of::<Self>())?,
        })
    }
    fn ensure(&mut self, additional: usize) -> Result<(), PhysicalRootError> {
        let required = add(self.bodies.len(), additional)?;
        if required <= self.bodies.capacity() {
            return Ok(());
        }
        let next = required.max(4).max(
            self.bodies
                .capacity()
                .checked_mul(2)
                .ok_or(PhysicalRootError::Resource)?,
        );
        let bound = map_bound(next)?;
        // Both allocations may coexist during Vec2/index growth.
        self.credit
            .try_grow_reported(bound)
            .map_err(PhysicalRootError::retained_budget_error)?;
        self.bodies.reserve(next - self.bodies.len());
        let capacity = self.bodies.capacity();
        if capacity > next {
            return Err(PhysicalRootError::Resource);
        }
        let current = map_bound(capacity)?;
        if self
            .bodies
            .retained_storage_bytes_upper_bound()
            .ok_or(PhysicalRootError::Resource)?
            > current
        {
            return Err(PhysicalRootError::Resource);
        }
        // The predecessor no longer has an allocation. Keep the complete
        // capacity bound, including an index that an append may allocate.
        self.credit
            .shrink_to(add(std::mem::size_of::<Self>(), current)?)
            .map_err(|_| PhysicalRootError::Resource)
    }
    fn insert(&mut self, lease: NativeBodyLease) -> Result<(), PhysicalRootError> {
        let k = key(lease.body());
        if !self.bodies.contains_key(&k) {
            self.ensure(1)?;
            self.bodies.insert(k, lease);
        }
        Ok(())
    }
}

fn map_bound(capacity: usize) -> Result<usize, PhysicalRootError> {
    // Pinned Vec2 reserves max(required,2*old,4) exactly. Its two columns
    // share one allocation. Pinned hashbrown 0.14 capacity rounding is <2*(n+1);
    // Index's own bound uses <=2*(full_capacity+1) buckets. Four*(n+1)
    // therefore covers controls+usize buckets. Sixteen words cover Index's
    // HashTable/allocator/high-water header; 31 bytes cover alignment/replicas.
    let entries = Layout::array::<(BodyKey, NativeBodyLease)>(capacity)
        .map_err(|_| PhysicalRootError::Resource)?;
    let hashes =
        Layout::array::<StarlarkHashValue>(capacity).map_err(|_| PhysicalRootError::Resource)?;
    let entries = entries
        .extend(hashes)
        .map_err(|_| PhysicalRootError::Resource)?
        .0
        .size();
    let buckets = add(capacity, 1)?
        .checked_mul(4)
        .ok_or(PhysicalRootError::Resource)?;
    let index = buckets
        .checked_mul(add(std::mem::size_of::<usize>(), 1)?)
        .ok_or(PhysicalRootError::Resource)?;
    add(
        add(entries, index)?,
        add(16 * std::mem::size_of::<usize>(), 31)?,
    )
}
fn body_bytes(length: usize) -> Result<usize, PhysicalRootError> {
    let payload = Layout::array::<u8>(length).map_err(|_| PhysicalRootError::Resource)?;
    Ok(Layout::new::<[usize; 2]>()
        .extend(payload)
        .map_err(|_| PhysicalRootError::Resource)?
        .0
        .pad_to_align()
        .size())
}

impl NativeBodyLedger {
    pub(in crate::runtime) fn new(
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        reservation: &Arc<RepositoryWorkspaceReservation>,
        active: &dyn Fn() -> bool,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        check(scope, active)?;
        if scope.workspace() != reservation.workspace() {
            return Err(PhysicalRootError::Reservation);
        }
        let credit = resources.reserve_body_bytes(arc_bytes::<Self>()?)?;
        let origin_credit = resources.reserve_body_bytes(add(
            arc_bytes::<Origin>()?,
            reservation
                .retained_storage_bytes()
                .map_err(PhysicalRootError::Protocol)?,
        )?)?;
        Ok(Arc::new(Self {
            storage: Mutex::new(BodyMap::new(resources)?),
            origin: Arc::new(Origin {
                resources: resources.clone(),
                scope: scope.clone(),
                reservation: reservation.clone(),
                _credit: origin_credit,
            }),
            _credit: credit,
        }))
    }
    pub(in crate::runtime) fn check_origin(
        &self,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        reservation: &Arc<RepositoryWorkspaceReservation>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        self.origin.check(active)?;
        if !Arc::ptr_eq(resources, &self.origin.resources)
            || !Arc::ptr_eq(scope, &self.origin.scope)
            || !Arc::ptr_eq(reservation, &self.origin.reservation)
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
    pub(in crate::runtime) fn candidates(
        self: &Arc<Self>,
    ) -> Result<NativeBodyCandidates, PhysicalRootError> {
        self.origin.check(&|| true)?;
        Ok(NativeBodyCandidates {
            storage: BodyMap::new(&self.origin.resources)?,
            ledger: self.clone(),
            _credit: self
                .origin
                .resources
                .reserve_body_bytes(std::mem::size_of::<NativeBodyCandidates>())?,
        })
    }
    /// Cost association for a borrowed request. Structural reservation equality
    /// permits ordinary foreign Arc aliases; full current/request authentication
    /// remains with the command before any IO or process admission.
    pub(in crate::runtime) fn check_request_origin(
        &self,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        reservation: &Arc<RepositoryWorkspaceReservation>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        self.origin.check(active)?;
        if !Arc::ptr_eq(resources, &self.origin.resources)
            || !Arc::ptr_eq(scope, &self.origin.scope)
            || reservation.as_ref() != self.origin.reservation.as_ref()
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
    pub(in crate::runtime) fn resources(&self) -> &Arc<RepositoryRootResources> {
        &self.origin.resources
    }
    pub(in crate::runtime) fn lookup(
        &self,
        body: &RepositoryWorkspaceBody,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<NativeBodyLease>, PhysicalRootError> {
        self.origin.check(active)?;
        Ok(self
            .storage
            .lock()
            .map_err(|_| PhysicalRootError::Resource)?
            .bodies
            .get(&key(body))
            .cloned())
    }
    /// With the caller's complete inclusion proof, equal distinct counts
    /// prove the committed map is exactly the canonical history's body set.
    pub(super) fn history_body_controls(
        &self,
        count: usize,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<usize>, PhysicalRootError> {
        self.origin.check(active)?;
        let storage = self.storage.lock().map_err(|_| PhysicalRootError::Resource)?;
        if storage.bodies.len() != count {
            return Ok(None);
        }
        let total = storage.bodies.values().try_fold(0, |bytes, lease| {
            add(bytes, lease.body().control_storage_bytes())
        })?;
        drop(storage);
        self.origin.check(active)?;
        Ok(Some(total))
    }

    /// Borrow candidates so refusal cannot retire coverage before caller-held
    /// raw request/result/transcript owners. The visitor must enumerate ONLY
    /// bodies of the successfully completed, accepted canonical transcript.
    pub(in crate::runtime) fn commit_canonical(
        &self,
        candidates: &mut NativeBodyCandidates,
        mut visit: impl FnMut(&mut Visitor<'_>) -> Result<(), PhysicalRootError>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        self.origin.check(active)?;
        if !std::ptr::eq(self, candidates.ledger.as_ref()) {
            return Err(PhysicalRootError::Reservation);
        }
        let mut selected = BodyMap::new(&self.origin.resources)?;
        visit(&mut |body| {
            self.origin.check(active)?;
            if self.lookup(body, active)?.is_none() {
                let lease = candidates
                    .storage
                    .bodies
                    .get(&key(body))
                    .ok_or(PhysicalRootError::Reservation)?;
                selected.insert(lease.clone())?;
            }
            Ok(())
        })?;
        self.origin.check(active)?;
        let mut storage = self
            .storage
            .lock()
            .map_err(|_| PhysicalRootError::Resource)?;
        storage.ensure(selected.bodies.len())?;
        for (k, lease) in selected.bodies {
            // Preserve an already published lease if another synchronous
            // publisher won this key after the borrowed validation walk.
            if !storage.bodies.contains_key(&k) {
                storage.bodies.insert(k, lease);
            }
        }
        Ok(())
    }
    pub(in crate::runtime) fn final_set<'a>(
        &self,
        bodies: impl Iterator<Item = &'a RepositoryWorkspaceBody> + Clone,
        active: &dyn Fn() -> bool,
    ) -> Result<NativeBodySet, PhysicalRootError> {
        let mut count = 0usize;
        for _ in bodies.clone() {
            self.origin.check(active)?;
            count = add(count, 1)?;
        }
        let control = std::mem::size_of::<NativeBodySet>();
        let compact = add(
            control,
            Layout::array::<NativeBodyLease>(count)
                .map_err(|_| PhysicalRootError::Resource)?
                .size(),
        )?;
        let credit = match self.origin.resources.reserve_body_bytes(compact) {
            Ok(credit) => credit,
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                ..
            }) => {
                // Many file positions can share a small number of bodies.
                // Preserve the existing distinct-allocation admission for
                // cases where the compact occurrence quote cannot fit.
                let mut storage = BodyMap::new(&self.origin.resources)?;
                for body in bodies {
                    storage.insert(
                        self.lookup(body, active)?
                            .ok_or(PhysicalRootError::Reservation)?,
                    )?;
                }
                self.origin.check(active)?;
                return Ok(NativeBodySet {
                    storage: FinalBodyStorage::Indexed(storage),
                    origin: self.origin.clone(),
                    _credit: self.origin.resources.reserve_body_bytes(control)?,
                });
            }
            Err(error) => return Err(error),
        };
        let mut leases = Vec::new();
        leases
            .try_reserve_exact(count)
            .map_err(|_| PhysicalRootError::Resource)?;
        if leases.capacity() != count {
            return Err(PhysicalRootError::Resource);
        }
        for body in bodies {
            if leases.len() == count {
                return Err(PhysicalRootError::Reservation);
            }
            leases.push(
                self.lookup(body, active)?
                    .ok_or(PhysicalRootError::Reservation)?,
            );
        }
        if leases.len() != count {
            return Err(PhysicalRootError::Reservation);
        }
        // Sealed coverage is immutable. Read allocation keys from the
        // sorted leases and charge the full vector capacity.
        leases.sort_unstable_by_key(|lease| key(lease.body()));
        leases.dedup_by_key(|lease| key(lease.body()));
        self.origin.check(active)?;
        Ok(NativeBodySet {
            storage: FinalBodyStorage::Compact(leases),
            origin: self.origin.clone(),
            _credit: credit,
        })
    }
}
impl NativeBodyCandidates {
    pub(in crate::runtime) fn ledger(&self) -> &Arc<NativeBodyLedger> {
        &self.ledger
    }

    /// Share already admitted temporary owners. `other` stays intact until its
    /// corresponding raw semantic/capture owners have retired.
    pub(in crate::runtime) fn absorb(
        &mut self,
        other: &Self,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        self.ledger.origin.check(active)?;
        if !Arc::ptr_eq(&self.ledger, &other.ledger) {
            return Err(PhysicalRootError::Reservation);
        }
        self.storage.ensure(other.storage.bodies.len())?;
        for (key, lease) in &other.storage.bodies {
            self.ledger.origin.check(active)?;
            if !self.storage.bodies.contains_key(key) {
                self.storage.bodies.insert(*key, lease.clone());
            }
        }
        Ok(())
    }
    pub(in crate::runtime) fn lookup(
        &self,
        body: &RepositoryWorkspaceBody,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<NativeBodyLease>, PhysicalRootError> {
        self.ledger.origin.check(active)?;
        if let Some(lease) = self.storage.bodies.get(&key(body)) {
            return Ok(Some(lease.clone()));
        }
        self.ledger.lookup(body, active)
    }
    pub(in crate::runtime) fn retain(
        &mut self,
        body: &RepositoryWorkspaceBody,
        active: &dyn Fn() -> bool,
    ) -> Result<NativeBodyLease, PhysicalRootError> {
        if let Some(lease) = self.lookup(body, active)? {
            return Ok(lease);
        }
        self.ledger.origin.check(active)?;
        self.storage.ensure(1)?;
        let pending = PendingNativeBody {
            length: body.len(),
            origin: self.ledger.origin.clone(),
            credit: self.ledger.origin.resources.reserve_body_bytes(add(
                body.native_storage_bytes(),
                std::mem::size_of::<PendingNativeBody>(),
            )?)?,
            payload_refusal: None,
        };
        self.finish(pending, body.clone(), active)
    }
    /// Prepay all builder/table/final-owner controls before constructing packed data.
    pub(in crate::runtime) fn reserve_packed(
        &mut self,
        length: usize,
        active: &dyn Fn() -> bool,
    ) -> Result<PendingNativeBody, PhysicalRootError> {
        self.ledger.origin.check(active)?;
        self.storage.ensure(1)?;
        let controls = RepositoryWorkspaceBodyBuilder::storage_bytes(length)
            .map_err(|_| PhysicalRootError::Resource)?;
        Ok(PendingNativeBody {
            length,
            origin: self.ledger.origin.clone(),
            payload_refusal: None,
            credit: self
                .ledger
                .origin
                .resources
                .reserve_body_bytes(add(controls, std::mem::size_of::<PendingNativeBody>())?)?,
        })
    }
    pub(in crate::runtime) fn reserve_new(
        &mut self,
        length: usize,
        active: &dyn Fn() -> bool,
    ) -> Result<PendingNativeBody, PhysicalRootError> {
        match self.reserve_new_for_capture(length, active)? {
            NativeBodyAdmission::New(pending) => Ok(pending),
            NativeBodyAdmission::Refused(refusal) => Err(refusal.error()),
        }
    }
    pub(in crate::runtime) fn finish(
        &mut self,
        pending: PendingNativeBody,
        body: RepositoryWorkspaceBody,
        active: &dyn Fn() -> bool,
    ) -> Result<NativeBodyLease, PhysicalRootError> {
        // Explicit owner order covers all early returns and freeze failures.
        struct Incoming {
            body: RepositoryWorkspaceBody,
            pending: PendingNativeBody,
        }
        let mut incoming = Incoming { body, pending };
        self.ledger.origin.check(active)?;
        let retained = incoming.body.native_storage_bytes();
        if !Arc::ptr_eq(&incoming.pending.origin, &self.ledger.origin)
            || incoming.body.len() != incoming.pending.length
            || incoming.pending.credit.charged_bytes() < retained
        {
            return Err(PhysicalRootError::Reservation);
        }
        // The completed body owns only its actual payload and tables. Keep
        // construction credit with the pending carrier through publication,
        // while the exact body portion follows the immutable lease.
        let credit = incoming
            .pending
            .credit
            .try_split_off(retained)
            .map_err(|_| PhysicalRootError::Resource)?;
        let Incoming {
            body,
            pending: _construction,
        } = incoming;
        let lease = NativeBodyLease(
            credit
                .freeze(body)
                .map_err(|_| PhysicalRootError::Resource)?,
        );
        self.storage.insert(lease.clone())?;
        Ok(lease)
    }
    /// A supplied witness must cover this exact allocation and native bank.
    /// Unknown ordinary bodies instead use retain's fully charged admission.
    pub(in crate::runtime) fn retain_claimed(
        &self,
        body: &RepositoryWorkspaceBody,
        witness: &NativeBodyLease,
        active: &dyn Fn() -> bool,
    ) -> Result<NativeBodyLease, PhysicalRootError> {
        self.ledger.origin.check(active)?;
        if !body.ptr_eq(witness.body()) || !self.ledger.origin.resources.owns_body_block(&witness.0)
        {
            return Err(PhysicalRootError::Reservation);
        }
        // A lease alone cannot transfer a foreign root's coverage association.
        let known = self
            .lookup(body, active)?
            .ok_or(PhysicalRootError::Reservation)?;
        if !std::ptr::eq(known.0.get(), witness.0.get()) {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(known)
    }
}
impl NativeBodySet {
    fn lease(&self, body: &RepositoryWorkspaceBody) -> Option<NativeBodyLease> {
        let allocation = key(body);
        match &self.storage {
            FinalBodyStorage::Compact(leases) => {
                let index = leases
                    .binary_search_by_key(&allocation, |lease| key(lease.body()))
                    .ok()?;
                Some(leases[index].clone())
            }
            FinalBodyStorage::Indexed(storage) => storage.bodies.get(&allocation).cloned(),
        }
    }

    pub(in crate::runtime) fn lookup(
        &self,
        body: &RepositoryWorkspaceBody,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<NativeBodyLease>, PhysicalRootError> {
        self.origin.check(active)?;
        Ok(self.lease(body))
    }
    pub(in crate::runtime) fn check_origin(
        &self,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        reservation: &Arc<RepositoryWorkspaceReservation>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        self.origin.check(active)?;
        if !Arc::ptr_eq(resources, &self.origin.resources)
            || !Arc::ptr_eq(scope, &self.origin.scope)
            || !Arc::ptr_eq(reservation, &self.origin.reservation)
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
}
macro_rules! counts_debug {
    ($t:ty, $name:literal) => {
        impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct($name).finish_non_exhaustive()
            }
        }
    };
}
counts_debug!(NativeBodyLedger, "NativeBodyLedger");
counts_debug!(NativeBodyCandidates, "NativeBodyCandidates");
counts_debug!(NativeBodySet, "NativeBodySet");
counts_debug!(PendingNativeBody, "PendingNativeBody");

#[cfg(test)]
mod tests;
