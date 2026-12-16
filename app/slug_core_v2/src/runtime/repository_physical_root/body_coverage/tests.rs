//! Ordinary lifetime/accounting seams; these fixtures mint no native root or IO
//! authority. The reservation helper uses genuine metadata only.
use std::path::Path;

use super::super::native_tests::reservation;
use super::super::tests::resources;
use super::super::tests::scope;
use super::*;

fn make_ledger(bank: &Arc<RepositoryRootResources>) -> Arc<NativeBodyLedger> {
    NativeBodyLedger::new(
        bank,
        &scope(),
        &reservation(Path::new("/body-test"), 19),
        &|| true,
    )
    .unwrap()
}
fn commit(
    ledger: &NativeBodyLedger,
    candidates: &mut NativeBodyCandidates,
    bodies: &[RepositoryWorkspaceBody],
) {
    ledger
        .commit_canonical(
            candidates,
            |visit| {
                for body in bodies {
                    visit(body)?;
                }
                Ok(())
            },
            &|| true,
        )
        .unwrap();
}

#[test]
fn canonical_reuse_foreign_coexistence_and_filtered_last_owner() {
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let ledger = make_ledger(&bank);
    let mut candidates = ledger.candidates().unwrap();
    let a: RepositoryWorkspaceBody =
        RepositoryWorkspaceBody::from_arc(Arc::from(&b"private-body-marker"[..]));
    let equal_foreign: RepositoryWorkspaceBody =
        RepositoryWorkspaceBody::from_arc(Arc::from(a.raw_arc().unwrap().as_ref()));
    assert!(!RepositoryWorkspaceBody::ptr_eq(&a, &equal_foreign));
    let wa = RepositoryWorkspaceBody::downgrade(&a);
    let wf = RepositoryWorkspaceBody::downgrade(&equal_foreign);
    let la = candidates.retain(&a, &|| true).unwrap();
    let admitted = bank.snapshot().retained_bytes;
    let reuse = candidates.retain(&a, &|| true).unwrap();
    assert_eq!(bank.snapshot().retained_bytes, admitted);
    assert!(RepositoryWorkspaceBody::ptr_eq(la.body(), reuse.body()));
    let foreign = candidates.retain(&equal_foreign, &|| true).unwrap();
    assert!(bank.snapshot().retained_bytes >= admitted + body_bytes(equal_foreign.len()).unwrap());
    commit(
        &ledger,
        &mut candidates,
        &[a.clone(), equal_foreign.clone()],
    );
    let before_set = bank.snapshot().retained_bytes;
    let set = ledger.final_set([&a, &a].into_iter(), &|| true).unwrap();
    assert!(matches!(&set.storage, FinalBodyStorage::Compact(leases) if leases.len() == 1));
    assert_eq!(
        bank.snapshot().retained_bytes - before_set,
        std::mem::size_of::<NativeBodySet>() + 2 * std::mem::size_of::<NativeBodyLease>(),
    );
    assert!(set.lookup(&a, &|| true).unwrap().is_some());
    assert!(set.lookup(&equal_foreign, &|| true).unwrap().is_none());
    for debug in [
        format!("{ledger:?}"),
        format!("{candidates:?}"),
        format!("{set:?}"),
        format!("{la:?}"),
    ] {
        assert!(!debug.contains("private-body-marker"));
        assert!(!debug.contains("0x"));
    }
    drop((a, equal_foreign, candidates, ledger, la, foreign, reuse));
    assert!(wa.upgrade().is_some());
    assert!(
        wf.upgrade().is_none(),
        "filtered data must not retain history"
    );
    drop(set);
    assert!(wa.upgrade().is_none());
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(bank.snapshot().backing_bytes, 0);
}

#[test]
fn sealed_set_preserves_shared_body_admission_when_occurrences_outgrow_credit() {
    const LIMIT: usize = 64 * 1024;
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(LIMIT, 4, ARCHIVE_BYTES).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let ledger = make_ledger(&bank);
    let mut candidates = ledger.candidates().unwrap();
    let body = RepositoryWorkspaceBody::from_arc(Arc::from(&b"shared"[..]));
    drop(candidates.retain(&body, &|| true).unwrap());
    commit(&ledger, &mut candidates, std::slice::from_ref(&body));
    drop(candidates);
    let before = bank.snapshot().retained_bytes;
    let indexed = std::mem::size_of::<NativeBodySet>()
        + std::mem::size_of::<BodyMap>()
        + map_bound(4).unwrap();
    let pressure = bank.reserve(LIMIT - before - indexed, 0, 0).unwrap();
    let files = || std::iter::repeat_n(&body, 4_096);
    let set = ledger.final_set(files(), &|| true).unwrap();
    assert!(matches!(&set.storage, FinalBodyStorage::Indexed(map) if map.bodies.len() == 1));
    assert_eq!(bank.snapshot().retained_bytes, LIMIT);
    assert!(set.lookup(&body, &|| true).unwrap().unwrap().body().ptr_eq(&body));
    drop(set);
    let one = bank.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        ledger.final_set(files(), &|| true),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used + requested == limit + 1
    ));
    drop((one, pressure, ledger, body));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn history_body_controls_require_the_exact_distinct_cohort() {
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let ledger = make_ledger(&bank);
    let mut candidates = ledger.candidates().unwrap();
    let raw = RepositoryWorkspaceBody::from_arc(Arc::from(&b"distinct raw"[..]));
    let scratch = bank
        .reserve_body_bytes(RepositoryWorkspaceBodyBuilder::encoding_scratch_bytes(257))
        .unwrap();
    let mut builder = RepositoryWorkspaceBodyBuilder::new(257).unwrap();
    builder.append(&[0x6d; 257], &mut |_| Ok::<(), PhysicalRootError>(())).unwrap();
    let packed = builder.finish().unwrap();
    drop(scratch);
    for body in [&raw, &packed] {
        drop(candidates.retain(body, &|| true).unwrap());
    }
    commit(&ledger, &mut candidates, &[raw.clone(), raw.clone(), packed.clone()]);
    let total = raw.control_storage_bytes() + packed.control_storage_bytes();
    let used = bank.snapshot().retained_bytes;
    assert_eq!(ledger.history_body_controls(2, &|| true).unwrap(), Some(total));
    assert_eq!(ledger.history_body_controls(3, &|| true).unwrap(), None);
    assert_eq!(bank.snapshot().retained_bytes, used);

    // A separately appended marker is real, but outside the transcript's
    // canonical body set. A live extra allocation must prevent this proof.
    let marker = RepositoryWorkspaceBody::from_arc(Arc::from(&b""[..]));
    drop(candidates.retain(&marker, &|| true).unwrap());
    commit(&ledger, &mut candidates, &[marker]);
    assert_eq!(ledger.history_body_controls(2, &|| true).unwrap(), None);
    drop((raw, packed, candidates, ledger));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn commit_failure_preserves_candidates_and_only_canonical_survivors_enter_ledger() {
    let bank = resources();
    let ledger = make_ledger(&bank);
    let mut candidates = ledger.candidates().unwrap();
    let used: RepositoryWorkspaceBody = RepositoryWorkspaceBody::from_arc(Arc::from(&b"used"[..]));
    let unused: RepositoryWorkspaceBody =
        RepositoryWorkspaceBody::from_arc(Arc::from(&b"unused"[..]));
    drop(candidates.retain(&used, &|| true).unwrap());
    drop(candidates.retain(&unused, &|| true).unwrap());
    let missing: RepositoryWorkspaceBody =
        RepositoryWorkspaceBody::from_arc(Arc::from(&b"unknown"[..]));
    assert!(
        ledger
            .commit_canonical(
                &mut candidates,
                |visit| {
                    visit(&used)?;
                    visit(&missing)
                },
                &|| true
            )
            .is_err()
    );
    assert!(
        ledger.lookup(&used, &|| true).unwrap().is_none(),
        "failed visitor must not partially append"
    );
    assert!(candidates.lookup(&used, &|| true).unwrap().is_some());
    let mut incoming = ledger.candidates().unwrap();
    let transferred: RepositoryWorkspaceBody =
        RepositoryWorkspaceBody::from_arc(Arc::from(&b"transferred"[..]));
    let transfer = incoming.retain(&transferred, &|| true).unwrap();
    candidates.absorb(&mut incoming, &|| true).unwrap();
    assert!(std::ptr::eq(
        candidates
            .lookup(&transferred, &|| true)
            .unwrap()
            .unwrap()
            .0
            .get(),
        transfer.0.get()
    ));
    drop((incoming, transfer));
    commit(&ledger, &mut candidates, &[used.clone(), transferred]);
    assert!(ledger.lookup(&used, &|| true).unwrap().is_some());
    assert!(ledger.lookup(&unused, &|| true).unwrap().is_none());
    let w = RepositoryWorkspaceBody::downgrade(&unused);
    drop(unused);
    assert!(w.upgrade().is_some());
    drop(candidates);
    assert!(w.upgrade().is_none());
}

#[test]
fn foreign_witness_origin_and_cancellation_refuse_without_fallback() {
    let bank = resources();
    let origin_scope = scope();
    let reservation = reservation(Path::new("/body-test"), 19);
    let ledger = NativeBodyLedger::new(&bank, &origin_scope, &reservation, &|| true).unwrap();
    let mut candidates = ledger.candidates().unwrap();
    let body: RepositoryWorkspaceBody = RepositoryWorkspaceBody::from_arc(Arc::from(&b"same"[..]));
    let witness = candidates.retain(&body, &|| true).unwrap();
    let alien_bank = resources();
    let alien_ledger = make_ledger(&alien_bank);
    let mut alien = alien_ledger.candidates().unwrap();
    let alien_witness = alien.retain(&body, &|| true).unwrap();
    let other = make_ledger(&bank);
    let mut other_candidates = other.candidates().unwrap();
    let other_witness = other_candidates.retain(&body, &|| true).unwrap();
    let before = bank.snapshot().retained_bytes;
    assert!(
        candidates
            .retain_claimed(&body, &other_witness, &|| true)
            .is_err()
    );
    assert!(candidates.absorb(&mut other_candidates, &|| true).is_err());
    assert!(
        candidates
            .retain_claimed(&body, &alien_witness, &|| true)
            .is_err()
    );
    let equal: RepositoryWorkspaceBody =
        RepositoryWorkspaceBody::from_arc(Arc::from(body.raw_arc().unwrap().as_ref()));
    assert!(
        candidates
            .retain_claimed(&equal, &witness, &|| true)
            .is_err()
    );
    assert!(
        ledger
            .check_origin(&alien_bank, &origin_scope, &reservation, &|| true)
            .is_err()
    );
    assert!(
        ledger
            .check_origin(&bank, &scope(), &reservation, &|| true)
            .is_err()
    );
    assert!(candidates.reserve_new(1, &|| false).is_err());
    assert_eq!(bank.snapshot().retained_bytes, before);
    origin_scope.cancel();
    assert!(candidates.retain(&body, &|| true).is_err());
    assert_eq!(bank.snapshot().retained_bytes, before);
}

#[test]
fn fresh_reservation_empty_body_and_failed_finish_retire_exactly() {
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let ledger = make_ledger(&bank);
    let mut candidates = ledger.candidates().unwrap();
    let pending = candidates.reserve_new(0, &|| true).unwrap();
    assert!(pending.credit.charged_bytes() > 0);
    let body: RepositoryWorkspaceBody = RepositoryWorkspaceBody::from_arc(Arc::from([]));
    let weak = RepositoryWorkspaceBody::downgrade(&body);
    let lease = candidates.finish(pending, body, &|| true).unwrap();
    assert!(lease.body().is_empty());
    let pending = candidates.reserve_new(5, &|| true).unwrap();
    let wrong: RepositoryWorkspaceBody = RepositoryWorkspaceBody::from_arc(Arc::from(&b"bad"[..]));
    let ww = RepositoryWorkspaceBody::downgrade(&wrong);
    assert!(candidates.finish(pending, wrong, &|| true).is_err());
    assert!(ww.upgrade().is_none());
    drop((lease, candidates, ledger));
    assert!(weak.upgrade().is_none());
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn map_growth_is_prepaid_across_index_threshold_and_bank_refuses_before_growth() {
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let mut map = BodyMap::new(&bank).unwrap();
    for n in 0..130usize {
        let body: RepositoryWorkspaceBody =
            RepositoryWorkspaceBody::from_arc(Arc::from(n.to_ne_bytes()));
        let lease = NativeBodyLease(
            bank.reserve_body_bytes(body_bytes(body.len()).unwrap())
                .unwrap()
                .freeze(body)
                .unwrap(),
        );
        map.insert(lease).unwrap();
        let reserved = map_bound(map.bodies.capacity()).unwrap();
        assert_eq!(
            map.credit.charged_bytes(),
            std::mem::size_of::<BodyMap>() + reserved
        );
        // Both stable and nightly SmallMap keep the capacity-four map unindexed.
        if map.bodies.capacity() == 4 {
            assert_eq!(
                reserved,
                4 * (std::mem::size_of::<(BodyKey, NativeBodyLease)>()
                    + std::mem::size_of::<starlark_map::StarlarkHashValue>())
            );
        }
    }
    assert!(map.bodies.capacity() >= 130);
    drop(map);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    // Keep exactly all remaining bank capacity in another positive reservation.
    let mut refused = BodyMap::new(&bank).unwrap();
    let intrinsic = refused.credit.charged_bytes();
    let hold = bank
        .reserve_body_bytes(8 * 1024 * 1024 - baseline - intrinsic)
        .unwrap();
    let peak = bank.snapshot().peak_retained_bytes;
    assert!(refused.ensure(1).is_err());
    assert_eq!(refused.bodies.capacity(), 0);
    assert_eq!(refused.credit.charged_bytes(), intrinsic);
    assert_eq!(bank.snapshot().peak_retained_bytes, peak);
    drop((refused, hold));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn interleaved_commit_preserves_first_published_allocation_witness() {
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let ledger = make_ledger(&bank);
    let mut a = ledger.candidates().unwrap();
    let mut b = ledger.candidates().unwrap();
    let body: RepositoryWorkspaceBody = RepositoryWorkspaceBody::from_arc(Arc::from(
        &b"one allocation, two admitted temporary owners"[..],
    ));
    let weak = RepositoryWorkspaceBody::downgrade(&body);
    let lease_a = a.retain(&body, &|| true).unwrap();
    let lease_b = b.retain(&body, &|| true).unwrap();
    assert!(!std::ptr::eq(lease_a.0.get(), lease_b.0.get()));
    assert!(ledger.lookup(&body, &|| true).unwrap().is_none());
    ledger
        .commit_canonical(
            &mut a,
            |visit| {
                // A has selected its temporary witness, but has not published it.
                visit(&body)?;
                // A second complete canonical publisher wins before A acquires the
                // append lock. This is deterministic callback interleaving, not a
                // fabricated ledger row or a native authority claim.
                ledger.commit_canonical(&mut b, |visit| visit(&body), &|| true)
            },
            &|| true,
        )
        .unwrap();
    let published = ledger.lookup(&body, &|| true).unwrap().unwrap();
    assert!(std::ptr::eq(published.0.get(), lease_b.0.get()));
    let mut fresh = ledger.candidates().unwrap();
    let claimed = fresh.retain_claimed(&body, &lease_b, &|| true).unwrap();
    assert!(
        std::ptr::eq(claimed.0.get(), lease_b.0.get()),
        "later publisher must not invalidate an issued canonical witness"
    );
    drop((
        body, a, b, fresh, ledger, lease_a, lease_b, published, claimed,
    ));
    assert!(weak.upgrade().is_none());
    let final_usage = bank.snapshot();
    assert_eq!(
        (
            final_usage.retained_bytes,
            final_usage.native_fds,
            final_usage.backing_bytes
        ),
        (baseline, 0, 0)
    );
}

#[test]
fn packed_body_controls_and_block_allocations_remain_covered_until_last_data_owner() {
    // Allocation-coverage utility evidence only; this constructs no native root.
    let bank = resources();
    let scope = scope();
    let reservation = reservation(Path::new("/packed-body-test"), 1901);
    let baseline = bank.snapshot().retained_bytes;
    let ledger = NativeBodyLedger::new(&bank, &scope, &reservation, &|| true).unwrap();
    let mut candidates = ledger.candidates().unwrap();
    let length = 3 * 64 * 1024 + 7;
    let mut pending = candidates.reserve_packed(length, &|| true).unwrap();
    let scratch = bank
        .reserve(
            RepositoryWorkspaceBodyBuilder::encoding_scratch_bytes(length),
            0,
            0,
        )
        .unwrap();
    let mut builder = RepositoryWorkspaceBodyBuilder::new(length).unwrap();
    let block = [0x6d; 64 * 1024];
    for bytes in [
        block.as_slice(),
        block.as_slice(),
        block.as_slice(),
        &block[..7],
    ] {
        builder
            .append(bytes, &mut |bytes| {
                pending.admit_packed_payload(bytes, &|| true)
            })
            .unwrap();
    }
    let body = builder.finish().unwrap();
    assert!(body.raw_arc().is_none());
    assert_eq!(body.len(), length);
    assert!(body.native_storage_bytes() < length);
    assert!(pending.credit.charged_bytes() >= body.native_storage_bytes());
    let weak = body.downgrade();
    let lease = candidates.finish(pending, body.clone(), &|| true).unwrap();
    drop(scratch);
    commit(&ledger, &mut candidates, &[body.clone()]);
    drop((body, candidates, ledger));
    assert!(
        weak.upgrade().is_some(),
        "data-only lease retains every packed block"
    );
    assert!(bank.snapshot().retained_bytes > baseline);
    drop(lease);
    assert!(weak.upgrade().is_none());
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn finished_body_lease_releases_only_construction_credit() {
    const CONTENT: &[u8] = &[0x6d; 257];
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let limit = bank.retained_descriptor_budget().limit_bytes();
    let block_header = {
        let body = RepositoryWorkspaceBody::from_arc(Arc::from(CONTENT));
        let bytes = body.native_storage_bytes();
        let block = bank
            .reserve_body_bytes(bytes)
            .unwrap()
            .freeze(body)
            .unwrap();
        block.charged_bytes() - bytes
    };
    for packed in [false, true] {
        let ledger = make_ledger(&bank);
        let mut candidates = ledger.candidates().unwrap();
        for short in [1, 0] {
            let (pending, body) = if packed {
                let mut pending = candidates.reserve_packed(CONTENT.len(), &|| true).unwrap();
                let scratch = bank
                    .reserve_body_bytes(RepositoryWorkspaceBodyBuilder::encoding_scratch_bytes(
                        CONTENT.len(),
                    ))
                    .unwrap();
                let mut builder = RepositoryWorkspaceBodyBuilder::new(CONTENT.len()).unwrap();
                builder
                    .append(CONTENT, &mut |bytes| {
                        pending.admit_packed_payload(bytes, &|| true)
                    })
                    .unwrap();
                let body = builder.finish().unwrap();
                drop(scratch);
                assert!(body.native_storage_bytes() < body.retained_storage_bytes());
                (pending, body)
            } else {
                let pending = candidates.reserve_new(CONTENT.len(), &|| true).unwrap();
                let body = RepositoryWorkspaceBody::from_arc(Arc::from(CONTENT));
                (pending, body)
            };
            let native = body.native_storage_bytes();
            let construction = pending.credit.charged_bytes() - native;
            assert!(construction > 0);
            let weak = body.downgrade();
            let before = bank.snapshot().retained_bytes;
            let pressure = bank
                .reserve_body_bytes(limit - before - block_header + short)
                .unwrap();
            let finished = candidates.finish(pending, body, &|| true);
            if short != 0 {
                assert!(matches!(finished, Err(PhysicalRootError::Resource)));
                assert!(candidates.storage.bodies.is_empty());
                assert!(weak.upgrade().is_none());
                drop(pressure);
                assert_eq!(
                    bank.snapshot().retained_bytes,
                    before - native - construction
                );
                continue;
            }
            let lease = finished.unwrap();
            assert_eq!(lease.0.charged_bytes(), native + block_header);
            assert_eq!(bank.snapshot().retained_bytes, limit - construction);
            assert_eq!(bank.snapshot().peak_retained_bytes, limit);
            drop((pressure, candidates, ledger));
            assert!(weak.upgrade().is_some());
            assert_eq!(
                bank.snapshot().retained_bytes,
                baseline + native + block_header
            );
            drop(lease);
            assert!(weak.upgrade().is_none());
            assert_eq!(bank.snapshot().retained_bytes, baseline);
            break;
        }
    }
}

#[test]
fn seal_root_charges_file_controls_only_through_exact_final_body_leases() {
    use slug_bzlmod_v2::RepositoryWorkspaceEntry;
    use slug_bzlmod_v2::RepositoryWorkspaceNode;
    use slug_bzlmod_v2::RepositoryWorkspaceResult;
    use slug_bzlmod_v2::RepositoryWorkspaceTranscript;

    const LIMIT: usize = 8 * 1024 * 1024;
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(LIMIT, 4, ARCHIVE_BYTES).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let reservation = reservation(Path::new("/seal-body-controls"), 1902);
    let fixture_credit = bank.reserve(512 * 1024, 0, 0).unwrap();
    let raw = RepositoryWorkspaceBody::from_arc(Arc::from(b"raw".as_slice()));
    let mut builder = RepositoryWorkspaceBodyBuilder::new(257).unwrap();
    builder
        .append(&[0x6d; 257], &mut |_| Ok::<(), PhysicalRootError>(()))
        .unwrap();
    let packed = builder.finish().unwrap();
    assert!(raw.raw_arc().is_some() && packed.raw_arc().is_none());
    let raw_weak = raw.downgrade();
    let packed_weak = packed.downgrade();

    let ledger = NativeBodyLedger::new(&bank, &scope, &reservation, &|| true).unwrap();
    let mut candidates = ledger.candidates().unwrap();
    candidates.retain(&raw, &|| true).unwrap();
    candidates.retain(&packed, &|| true).unwrap();
    commit(&ledger, &mut candidates, &[raw.clone(), packed.clone()]);

    let mut transcript = RepositoryWorkspaceTranscript::new(reservation.clone(), 0o755).unwrap();
    for (path, body) in [("packed", &packed), ("raw-a", &raw), ("raw-b", &raw)] {
        let request = transcript
            .request(RepositoryWorkspaceOperation::File {
                path: path.into(),
                body: body.clone(),
                mode: 0o644,
            })
            .unwrap();
        let mut entries = transcript.current().entries().to_vec();
        entries.push(
            RepositoryWorkspaceEntry::new(
                path.into(),
                0o644,
                RepositoryWorkspaceNode::File(body.clone()),
            )
            .unwrap(),
        );
        transcript = transcript
            .complete(
                request,
                RepositoryWorkspaceResult::Unit,
                RepositoryWorkspaceMode::Archive,
                entries,
            )
            .unwrap();
    }
    let state = transcript.current();
    let set = ledger
        .final_set([&raw, &packed, &raw].into_iter(), &|| true)
        .unwrap();
    let incomplete = ledger
        .final_set(std::iter::once(&packed), &|| true)
        .unwrap();
    let quote = |bodies: Option<&NativeBodySet>| {
        super::super::seal::root_state_storage_bytes(
            state,
            bodies,
            &bank,
            &scope,
            &reservation,
            &|| true,
        )
    };
    assert_eq!(
        quote(None).unwrap(),
        state.storage_partition().unwrap().owned_bytes(),
    );
    assert!(matches!(
        quote(Some(&incomplete)),
        Err(PhysicalRootError::Reservation)
    ));
    let foreign = resources();
    assert!(matches!(
        super::super::seal::root_state_storage_bytes(
            state,
            Some(&set),
            &foreign,
            &scope,
            &reservation,
            &|| true,
        ),
        Err(PhysicalRootError::Reservation)
    ));

    let old = state
        .body_covered_storage_partition()
        .unwrap()
        .owned_bytes();
    let covered = quote(Some(&set)).unwrap();
    assert_eq!(covered, state.retained_metadata_bytes().unwrap());
    assert_eq!(
        old - covered,
        2 * raw.control_storage_bytes() + packed.control_storage_bytes()
    );
    drop(incomplete);

    let pressure = bank
        .reserve(LIMIT - bank.snapshot().retained_bytes - covered, 0, 0)
        .unwrap();
    let mut root_credit = bank.reserve(0, 0, 0).unwrap();
    root_credit.grow_bytes(covered).unwrap();
    assert_eq!(bank.snapshot().retained_bytes, LIMIT);
    root_credit.shrink_retained_to(0).unwrap();
    let short = bank.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        root_credit.grow_bytes(covered),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if requested == covered as u64 && used + requested == limit + 1
    ));
    drop((short, pressure, root_credit));

    drop((transcript, raw, packed, candidates, ledger, fixture_credit));
    assert!(raw_weak.upgrade().is_some() && packed_weak.upgrade().is_some());
    drop(set);
    assert!(raw_weak.upgrade().is_none() && packed_weak.upgrade().is_none());
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn body_map_retires_predecessor_credit_after_each_paid_growth() {
    const LIMIT: usize = 128 * 1024;
    let bank = RepositoryRootResources::new(
        resources::RepositoryRootResourceLimits::new(LIMIT, 1, 1).unwrap(),
    )
    .unwrap();
    let empty = bank.snapshot().retained_bytes;
    let ledger = make_ledger(&bank);
    let mut candidates = ledger.candidates().unwrap();
    let leases = (0..129)
        .map(|_| {
            // Equal bytes still represent independently owned allocations.
            let body = RepositoryWorkspaceBody::from_arc(Arc::from(&b"body"[..]));
            candidates.retain(&body, &|| true).unwrap()
        })
        .collect::<Vec<_>>();
    let baseline = bank.snapshot().retained_bytes;
    let mut map = BodyMap::new(&bank).unwrap();
    let fixed = std::mem::size_of::<BodyMap>();
    assert_eq!(bank.snapshot().retained_bytes, baseline + fixed);

    for lease in &leases {
        let len = map.bodies.len();
        let capacity = map.bodies.capacity();
        if len == capacity {
            let next = (2 * capacity).max(4);
            let requested = map_bound(next).unwrap();
            let used = bank.snapshot().retained_bytes;
            let mut held = bank
                .reserve_body_bytes(LIMIT - used - requested + 1)
                .unwrap();
            assert!(matches!(
                map.insert(lease.clone()),
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes,
                    used,
                    requested: actual,
                    limit,
                }) if used == (LIMIT - requested + 1) as u64
                    && actual == requested as u64
                    && limit == LIMIT as u64
            ));
            assert_eq!(map.bodies.capacity(), capacity);
            assert_eq!(map.bodies.len(), len);
            assert!(!map.bodies.contains_key(&key(lease.body())));
            for prior in &leases[..len] {
                assert!(map.bodies.get(&key(prior.body())).is_some());
            }
            assert_eq!(bank.snapshot().retained_bytes, LIMIT - requested + 1);

            held.shrink_to(held.charged_bytes() - 1).unwrap();
            map.insert(lease.clone()).unwrap();
            let retired = if capacity == 0 {
                0
            } else {
                map_bound(capacity).unwrap()
            };
            assert_eq!(map.bodies.capacity(), next);
            assert_eq!(bank.snapshot().retained_bytes, LIMIT - retired);
        } else {
            map.insert(lease.clone()).unwrap();
        }
        let current = map_bound(map.bodies.capacity()).unwrap();
        assert_eq!(bank.snapshot().retained_bytes, baseline + fixed + current);
    }
    assert_eq!(map.bodies.len(), leases.len());
    for ((_, stored), expected) in map.bodies.iter().zip(&leases) {
        assert!(stored.body().ptr_eq(expected.body()));
        assert!(
            map.bodies
                .get(&key(expected.body()))
                .is_some_and(|found| found.body().ptr_eq(expected.body()))
        );
    }

    drop(map);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    drop((leases, candidates, ledger));
    assert_eq!(bank.snapshot().retained_bytes, empty);
}
