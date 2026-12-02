//! Same-draft proof for an immutable C++ header dependency node.
use std::mem::size_of;

use super::*;
use crate::CcHeaderInfo;

#[derive(Debug)]
pub(super) struct HeaderInfoProof {
    guard: CcHeaderInfo,
    retained: PublicationShape,
}

impl PublishedValueArenaBuilder {
    pub(in crate::published_value) fn audit_header_info(
        &mut self,
        headers: &CcHeaderInfo,
        depth: usize,
        inspect: impl FnOnce(&mut Self) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        if self.strict_replayed_visits.is_none() {
            return inspect(self);
        }

        self.charge_closure_visit()?;
        let key = headers.occurrence().pointer();
        if let Some(proof) = self.header_info_proofs.get(&key) {
            if !std::ptr::eq(proof.guard.model(), headers.model()) {
                return Err(PublishedValueError::Invalid("header info proof guard"));
            }
            let retained = proof.retained;
            self.observe_depth(depth.saturating_add(retained.depth))?;
            self.charge_storage(crate::DepsetStorageCharge {
                nodes: retained.nodes,
                edges: retained.edges,
                bytes: retained.bytes,
                visits: 0,
            })?;
            return self.record_strict_native_visits(retained.visits);
        }

        let before = self.local_shape();
        let before_facts = self.native_audit_facts();
        let before_scratch = self.producer_scratch_bytes;
        let before_configurations = self.configuration_body_bytes;
        let outer_depth = std::mem::replace(&mut self.maximum_depth, 0);
        let result = inspect(self);
        let observed_depth = self.maximum_depth;
        self.maximum_depth = outer_depth.max(observed_depth);
        result?;

        let after = self.local_shape();
        // The same draft still owns the canonical encodings. Its temporary
        // memo tables and those encodings require no new payment on a hit.
        let retained = PublicationShape {
            nodes: after.nodes - before.nodes,
            edges: after.edges - before.edges,
            bytes: after.bytes
                - before.bytes
                - (self.producer_scratch_bytes - before_scratch)
                - (self.configuration_body_bytes - before_configurations),
            visits: self.native_audit_facts() - before_facts,
            depth: observed_depth - depth,
        };

        self.charge_closure_visit()?;
        let proofs = &self.header_info_proofs;
        if proofs.len() == proofs.capacity() {
            let buckets = ((proofs.len() + 1) * 4).next_power_of_two().max(4);
            self.producer_scratch()
                .charge_bytes(buckets * (size_of::<(usize, HeaderInfoProof)>() + 1) + 32)?;
            self.header_info_proofs.reserve(1);
        }
        self.header_info_proofs.insert(
            key,
            HeaderInfoProof {
                guard: headers.clone(),
                retained,
            },
        );
        Ok(())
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
    fn only_exact_aliases_reuse_the_audit_and_all_retained_facts_stay_paid() {
        let aliased = header_info(vec![header_info(Vec::new()); 8]);
        let distinct = header_info((0..8).map(|_| header_info(Vec::new())).collect());
        let mut work = Vec::new();
        for (headers, entries) in [(aliased, 2), (distinct, 9)] {
            let value = AnalysisValue::cc_header_info(headers);
            let mut raw = PublishedValueArenaBuilder::default();
            raw.audit_native(&value).unwrap();
            let expected = raw.local_shape();

            let mut strict = PublishedValueArenaBuilder::default();
            let atom = strict.native_atom_borrowed(&value).unwrap();
            let actual = strict.local_shape();
            assert_eq!(strict.header_info_proofs.len(), entries);
            assert_eq!(atom.retained_visits(), expected.visits);
            assert_eq!(atom.ordinary_depth(), expected.depth);
            assert_eq!(actual.nodes, expected.nodes);
            assert_eq!(actual.edges, expected.edges);
            assert_eq!(
                actual.bytes - strict.producer_scratch_bytes,
                expected.bytes + size_of::<NativeCertificate>(),
            );
            work.push(strict.charged_visits());
        }
        assert!(work[0] < work[1]);
    }

    #[test]
    fn a_warm_proof_checks_depth_at_each_occurrence() {
        let value = AnalysisValue::cc_header_info(header_info(vec![header_info(Vec::new())]));
        let mut b = PublishedValueArenaBuilder::default();
        let depth = b.native_atom_borrowed(&value).unwrap().ordinary_depth();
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
