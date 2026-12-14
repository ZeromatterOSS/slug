//! Strict certification of the physical immutable C++ header DAG.
use std::mem::size_of;

use super::*;
use crate::CcHeaderInfo;

struct HeaderInfoProof<'a> {
    guard: &'a CcHeaderInfo,
    height: usize,
}

#[derive(Default)]
struct HeaderInfoStorage {
    bytes: usize,
    dependencies: u32,
    has_workspace_status: bool,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<HeaderInfoStorage>() == 2 * size_of::<usize>());

#[derive(Default)]
struct HeaderInfoAudit<'a> {
    proofs: fxhash::FxHashMap<usize, HeaderInfoProof<'a>>,
    storage: HeaderInfoStorage,
}

impl PublishedValueArenaBuilder {
    pub(super) fn header_info_certificate(
        &mut self,
        value: &AnalysisValue,
        headers: &CcHeaderInfo,
    ) -> Result<NativeCertificate, PublishedValueError> {
        let mut storage = HeaderInfoStorage::default();
        let certificate = self.strict_pure_certificate(|builder| {
            native::audit_header(builder, value, 0)?;
            storage = builder.audit_strict_header_info(headers, 1)?;
            Ok(())
        })?;
        // The factory borrowed the models. Move their validated storage
        // charge with the atom to whichever draft retains it.
        self.bytes -= storage.bytes;
        self.owner_edges -= storage.dependencies as usize;
        Ok(certificate.with_header_info_storage(
            storage.bytes,
            storage.dependencies,
            !storage.has_workspace_status,
        ))
    }

    pub(in crate::published_value) fn audit_header_info(
        &mut self,
        headers: &CcHeaderInfo,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        if self.strict_replayed_visits.is_none() {
            native::inspect_header_body(self, headers, depth)?;
            for child in &headers.model().deps {
                self.audit_header_info(child, depth + 1)?;
            }
            return Ok(());
        }

        self.audit_strict_header_info(headers, depth).map(drop)
    }

    fn audit_strict_header_info(
        &mut self,
        headers: &CcHeaderInfo,
        depth: usize,
    ) -> Result<HeaderInfoStorage, PublishedValueError> {
        let mut audit = HeaderInfoAudit::default();
        self.producer_scratch().charge_bytes(size_of_val(&audit))?;
        self.audit_header_info_dag(headers, depth, &mut audit)?;
        Ok(audit.storage)
    }

    fn audit_header_info_dag<'a>(
        &mut self,
        headers: &'a CcHeaderInfo,
        depth: usize,
        audit: &mut HeaderInfoAudit<'a>,
    ) -> Result<usize, PublishedValueError> {
        self.charge_closure_visit()?;
        let key = headers.occurrence().pointer();
        if let Some(proof) = audit.proofs.get(&key) {
            if !std::ptr::eq(proof.guard.model(), headers.model()) {
                return Err(PublishedValueError::Invalid("header info proof guard"));
            }
            self.observe_depth(depth.saturating_add(proof.height))?;
            return Ok(proof.height);
        }

        audit.storage.has_workspace_status |= native::inspect_header_body(self, headers, depth)?;
        // Distinct parents retain each child slot, even where two slots
        // reference the same exact body. The model charge includes the box
        // header. Its cells and the model's Arc counters are separate.
        let children = &headers.model().deps;
        self.charge_owner_edges(children.len())?;
        let extra_bytes = size_of_val(children.as_ref()) + 2 * size_of::<usize>();
        self.charge_bytes(extra_bytes)?;
        audit.storage.bytes += CcHeaderInfo::model_bytes() + extra_bytes;
        // The owner-edge admission above bounds the complete count.
        audit.storage.dependencies += children.len() as u32;
        let mut height = 0;
        for child in children {
            self.charge_visit()?;
            height = height.max(1 + self.audit_header_info_dag(child, depth + 1, audit)?);
        }

        self.charge_closure_visit()?;
        let proofs = &mut audit.proofs;
        if proofs.len() == proofs.capacity() {
            for _ in 0..proofs.len() {
                self.charge_closure_visit()?;
            }
            self.producer_scratch()
                .charge_bytes(backing_accounting::table_storage_bytes::<(
                    usize,
                    HeaderInfoProof<'_>,
                )>((proofs.len() + 1) * 4))?;
            proofs
                .try_reserve(1)
                .map_err(|_| PublishedValueError::Limit("header info proof storage"))?;
        }
        proofs.insert(
            key,
            HeaderInfoProof {
                guard: headers,
                height,
            },
        );
        Ok(height)
    }
}

#[cfg(test)]
mod tests {
    use slug_identity_v2::CanonicalLabel;

    use super::*;
    use crate::AnalysisArtifact;
    use crate::CcHeaderInfoInput;

    fn header_info(deps: Vec<CcHeaderInfo>) -> CcHeaderInfo {
        CcHeaderInfo::create(
            CcHeaderInfoInput {
                modular_public_headers: Box::new([AnalysisArtifact::Source(
                    CanonicalLabel::parse("@@//pkg:shared.h").unwrap(),
                )]),
                deps: deps.into(),
                ..Default::default()
            },
            false,
            &[],
        )
        .unwrap()
    }

    #[test]
    fn only_exact_aliases_share_model_storage_and_every_slot_stays_paid() {
        let leaf = AnalysisValue::cc_header_info(header_info(Vec::new()));
        let mut raw = PublishedValueArenaBuilder::default();
        raw.audit_native(&leaf).unwrap();
        let leaf_shape = raw.local_shape();
        let model_facts = leaf_shape.visits - 1;
        let model_bytes = leaf_shape.bytes - size_of::<AnalysisValue>() + 2 * size_of::<usize>();
        let aliased = header_info(vec![header_info(Vec::new()); 8]);
        let distinct = header_info((0..8).map(|_| header_info(Vec::new())).collect());
        for (headers, entries) in [(aliased, 2), (distinct, 9)] {
            let value = AnalysisValue::cc_header_info(headers);
            let mut raw = PublishedValueArenaBuilder::default();
            raw.audit_native(&value).unwrap();
            let unfolded = raw.local_shape();
            assert_eq!(unfolded.visits, 1 + 9 * model_facts);

            let mut strict = PublishedValueArenaBuilder::default();
            let atom = strict.native_atom_borrowed(&value).unwrap();
            let actual = strict.local_shape();
            let (bytes, dependencies) = atom.header_info_storage().unwrap();
            assert_eq!(atom.retained_visits(), 1 + entries * model_facts + 8);
            assert_eq!(atom.ordinary_depth(), unfolded.depth);
            assert_eq!(actual.nodes, unfolded.nodes);
            assert_eq!(dependencies, 8);
            assert_eq!(actual.edges, entries * leaf_shape.edges);
            assert_eq!(
                bytes,
                entries * (CcHeaderInfo::model_bytes() + 2 * size_of::<usize>())
                    + 8 * size_of::<CcHeaderInfo>(),
            );
            assert_eq!(
                actual.bytes - strict.producer_scratch_bytes + bytes,
                size_of::<AnalysisValue>()
                    + size_of::<NativeCertificate>()
                    + entries * model_bytes
                    + 8 * size_of::<CcHeaderInfo>(),
            );
        }
    }

    #[test]
    fn deep_binary_alias_dag_admits_its_physical_bodies_and_slots() {
        let mut headers = CcHeaderInfo::create(CcHeaderInfoInput::default(), false, &[]).unwrap();
        for _ in 0..17 {
            headers = CcHeaderInfo::create(
                CcHeaderInfoInput {
                    deps: vec![headers.clone(), headers].into(),
                    ..Default::default()
                },
                false,
                &[],
            )
            .unwrap();
        }
        assert!(headers.dependency_references() as usize > NODE_LIMIT);
        let value = AnalysisValue::cc_header_info(headers);
        let mut b = PublishedValueArenaBuilder::default();
        let atom = b.native_atom_borrowed(&value).unwrap();
        assert_eq!(atom.retained_visits(), 1 + 18 + 34);
        assert_eq!(atom.ordinary_depth(), 18);
        assert_eq!(b.local_shape().edges, 0);
        assert_eq!(atom.header_info_storage().unwrap().1, 34);
        let mut receiver = PublishedValueArenaBuilder::new();
        let row = receiver.reserve().unwrap();
        receiver.set_node(row, PublishedNode::Native(atom)).unwrap();
        assert_eq!(receiver.local_shape().edges, 34);
    }

    #[test]
    fn foreign_builder_must_admit_the_transferred_header_body_bytes() {
        let empty = CcHeaderInfo::create(CcHeaderInfoInput::default(), false, &[]).unwrap();
        let value = AnalysisValue::cc_header_info(header_info(vec![empty]));
        let atom = PublishedValueArenaBuilder::new()
            .native_atom_borrowed(&value)
            .unwrap();
        let (body_bytes, _) = atom.header_info_storage().unwrap();
        let mut receiver = PublishedValueArenaBuilder::new();
        let row = receiver.reserve().unwrap();
        receiver
            .charge_bytes(
                BYTE_LIMIT
                    - receiver.charged_bytes()
                    - AnalysisValue::storage_allocation_bytes()
                    - body_bytes
                    + 1,
            )
            .unwrap();
        assert!(matches!(
            receiver.set_node(row, PublishedNode::Native(atom)),
            Err(PublishedValueError::ByteBudget(_))
        ));
    }

    #[test]
    fn shared_child_revalidates_the_height_on_a_deeper_path() {
        let child = header_info(vec![header_info(Vec::new())]);
        let later = header_info(vec![child.clone()]);
        let value = AnalysisValue::cc_header_info(header_info(vec![child, later]));
        let mut b = PublishedValueArenaBuilder::default();
        let depth = b.native_atom_borrowed(&value).unwrap().ordinary_depth();
        assert_eq!(depth, 4);
        let at_limit = b
            .strict_pure_certificate(|b| native::audit(b, &value, DEPTH_LIMIT - depth))
            .unwrap();
        assert_eq!(at_limit.ordinary_depth(), DEPTH_LIMIT);
        assert!(matches!(
            b.strict_pure_certificate(|b| native::audit(b, &value, DEPTH_LIMIT - depth + 1)),
            Err(PublishedValueError::Limit("depth"))
        ));
    }
}
