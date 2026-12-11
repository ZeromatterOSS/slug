//! Ordered artifact depset DAGs from the request's retained provider fields.
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::DepsetOrder;
use slug_query_v2::receipt::GraphReceiptDigest;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptLimits;
use slug_query_v2::receipt::GraphReceiptValue;
use starlark_map::small_map::SmallMap;

use super::CqueryReceiptFailure;
use super::CqueryReceiptSection;
use super::ReceiptConfigurations;
use super::ReceiptResult;
use super::Written;
use super::write_artifact;

pub(super) const SECTION: &str = "provider_artifact_depsets";
const MAX_NODES: usize = 16_384;
const MAX_HEIGHT: usize = 128;
const MAX_SCRATCH: usize = 2 << 20;
const MAX_WORK: usize = 262_144;
pub(super) const MAX_ENCODED_VISITS: usize = 220_000;
pub(super) const MAX_ENCODED_BYTES: usize = 6 << 20;
const LIMITS: GraphReceiptLimits =
    GraphReceiptLimits::new(MAX_NODES, MAX_ENCODED_VISITS, MAX_ENCODED_BYTES, 12);

#[derive(Clone, Copy)]
struct Proof {
    occurrence: u32,
    height: Option<usize>,
    native_leaves: bool,
}

/// One instance per receipt. The owned keys keep stores and occurrences live.
/// Only local first-encounter ordinals are emitted.
pub(super) struct ArtifactDepsets {
    nodes: SmallMap<AnalysisDepsetNodeIdentity, Proof>,
    occurrences: SmallMap<AnalysisDepsetOccurrence, ()>,
    max_nodes: usize,
    work: usize,
    refusal: Option<GraphReceiptError>,
}

fn debit(work: &mut usize, amount: usize) -> Result<(), GraphReceiptError> {
    *work = work
        .checked_sub(amount)
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
    Ok(())
}

impl ArtifactDepsets {
    pub(super) fn new() -> Result<Self, GraphReceiptError> {
        Self::with_limit(MAX_NODES)
    }

    fn with_limit(max_nodes: usize) -> Result<Self, GraphReceiptError> {
        if max_nodes > MAX_NODES {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
        }
        SmallMap::<AnalysisDepsetNodeIdentity, Proof>::storage_bytes_for_capacity(max_nodes)
            .zip(SmallMap::<AnalysisDepsetOccurrence, ()>::storage_bytes_for_capacity(max_nodes))
            .and_then(|(nodes, occurrences)| nodes.checked_add(occurrences))
            .filter(|&bytes| bytes <= MAX_SCRATCH)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self {
            nodes: SmallMap::with_capacity(max_nodes),
            occurrences: SmallMap::with_capacity(max_nodes),
            max_nodes,
            work: MAX_WORK,
            refusal: None,
        })
    }

    pub(super) fn register(&mut self, depset: &AnalysisDepset) -> Result<u32, GraphReceiptError> {
        if let Some(error) = self.refusal {
            return Err(error);
        }
        let result = self.visit(depset, 1).map(|(id, _)| id);
        if let Err(error) = result {
            self.refusal = Some(error);
        }
        result
    }

    pub(super) fn registration_failure(
        &self,
        failure: CqueryReceiptFailure,
    ) -> CqueryReceiptFailure {
        if self.refusal == Some(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
            && self.refusal == Some(failure.cause)
        {
            CqueryReceiptFailure::section(SECTION, failure.cause)
                .with_visits("registration work", (MAX_WORK - self.work, MAX_WORK))
        } else {
            failure
        }
    }

    /// Admit exact native File roots without leaving definitions for a refused row.
    pub(super) fn admit_native_roots<'a>(
        &mut self,
        roots: impl IntoIterator<Item = &'a AnalysisDepset>,
    ) -> Result<bool, GraphReceiptError> {
        let original_nodes = self.nodes.len();
        let original_occurrences = self.occurrences.len();
        for root in roots {
            let id = self.register(root)?;
            let (_, proof) = self
                .nodes
                .get_index(id as usize)
                .expect("registered File root");
            if !proof.native_leaves {
                while self.nodes.len() > original_nodes {
                    let _ = self.nodes.pop();
                }
                while self.occurrences.len() > original_occurrences {
                    let _ = self.occurrences.pop();
                }
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn visit(
        &mut self,
        depset: &AnalysisDepset,
        depth: usize,
    ) -> Result<(u32, usize), GraphReceiptError> {
        debit(&mut self.work, 1)?;
        if depth > MAX_HEIGHT {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Depth));
        }
        if !matches!(
            depset.element_type(),
            AnalysisValueType::Artifact | AnalysisValueType::Empty
        ) {
            return Err(GraphReceiptError::Unsupported(
                "non-artifact provider depset",
            ));
        }
        let key = depset.node_identity();
        if let Some((id, _, proof)) = self.nodes.get_full(&key) {
            let height = proof
                .height
                .ok_or(GraphReceiptError::Unsupported("provider depset cycle"))?;
            if depth - 1 + height > MAX_HEIGHT {
                return Err(GraphReceiptError::Limit(GraphReceiptLimit::Depth));
            }
            return Ok((id as u32, height));
        }
        let id = self.nodes.len();
        if id == self.max_nodes {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
        }
        let occurrence = depset.occurrence();
        let occurrence_id = match self.occurrences.get_index_of(&occurrence) {
            Some(id) => id,
            None => {
                let id = self.occurrences.len();
                self.occurrences.insert(occurrence, ());
                id
            }
        };
        self.nodes.insert(
            key.clone(),
            Proof {
                occurrence: occurrence_id as u32,
                height: None,
                native_leaves: false,
            },
        );
        let successors = depset.successors();
        debit(&mut self.work, successors.len())?;
        let mut height = 1;
        let mut native_leaves = true;
        for successor in successors {
            match successor {
                AnalysisDepsetSuccessor::Direct(leaf) => {
                    native_leaves &= leaf.original_origin().is_none()
                        && matches!(
                            leaf.kind(),
                            AnalysisValueKind::Artifact(
                                AnalysisArtifact::Source(_) | AnalysisArtifact::Derived { .. }
                            )
                        );
                }
                AnalysisDepsetSuccessor::Transitive(child) => {
                    let (child_id, child_height) = self.visit(&child, depth + 1)?;
                    height = height.max(child_height + 1);
                    let (_, proof) = self
                        .nodes
                        .get_index(child_id as usize)
                        .expect("scanned child");
                    native_leaves &= proof.native_leaves;
                }
            }
        }
        let proof = self.nodes.get_mut(&key).expect("registered depset");
        proof.height = Some(height);
        proof.native_leaves = native_leaves;
        Ok((id as u32, height))
    }

    // The root bindings are emitted by the provider record. This flat table
    // contains each definition once, with ordered direct and transitive slots.
    pub(super) fn finish(
        mut self,
        configurations: &mut ReceiptConfigurations,
    ) -> ReceiptResult<GraphReceiptDigest> {
        if let Some(cause) = self.refusal {
            return Err(self.registration_failure(CqueryReceiptFailure::section(SECTION, cause)));
        }
        let mut writer = CqueryReceiptSection::new(SECTION, LIMITS)?;
        for (index, (key, proof)) in self.nodes.iter().enumerate() {
            let depset = key.depset();
            let successors = depset.successors();
            debit(&mut self.work, 1 + successors.len()).map_err(|cause| {
                CqueryReceiptFailure::section(SECTION, cause)
                    .with_visits("definition work", (MAX_WORK - self.work, MAX_WORK))
            })?;
            writer.record(1, |row| {
                row.field(1, |value| value.u32(index as u32))?;
                row.field(2, |value| value.u32(proof.occurrence))?;
                row.field(3, |value| {
                    value.u32(match depset.order() {
                        DepsetOrder::Default => 1,
                        DepsetOrder::Postorder => 2,
                        DepsetOrder::Preorder => 3,
                        DepsetOrder::Topological => 4,
                    })
                })?;
                row.field(4, |value| value.boolean(depset.is_empty()))?;
                row.field(5, |value| {
                    value.sequence(successors.len(), |items| {
                        for successor in successors {
                            items.item(|value| match successor {
                                AnalysisDepsetSuccessor::Direct(leaf) => {
                                    let AnalysisValueKind::Artifact(artifact) = leaf.kind() else {
                                        return Err(GraphReceiptError::Unsupported(
                                            "non-artifact provider depset leaf",
                                        ));
                                    };
                                    value.record(1, |row| {
                                        row.field(1, |value| {
                                            write_artifact(value, artifact, configurations)
                                        })
                                    })
                                }
                                AnalysisDepsetSuccessor::Transitive(child) => {
                                    let id = self
                                        .nodes
                                        .get_index_of(&child.node_identity())
                                        .expect("scanned exact depset successor")
                                        as u32;
                                    value.record(2, |row| row.field(1, |value| value.u32(id)))
                                }
                            })?;
                        }
                        Ok(())
                    })
                })
            })?;
        }
        writer.finish()
    }

    pub(super) fn write_root(
        &mut self,
        value: GraphReceiptValue<'_>,
        root: &AnalysisDepset,
    ) -> Written {
        value.u32(self.register(root)?)
    }
}

#[test]
fn refused_native_roots_discard_only_their_definitions_and_keep_work_charged() {
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::WorkspaceStatusArtifacts;
    use slug_identity_v2::CanonicalLabel;
    use slug_workspace_v2::NormalizedAbsolutePath;

    let root = |file| {
        AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(file)],
            Vec::new(),
        )
        .unwrap()
    };
    let file = |label| {
        root(AnalysisArtifact::Source(
            CanonicalLabel::parse(label).unwrap(),
        ))
    };
    let original = file("@@//:original");
    let unrelated = file("@@//:other");
    let status = WorkspaceStatusArtifacts::new(
        NormalizedAbsolutePath::new(std::env::current_dir().unwrap()).unwrap(),
    );
    let unsupported = root(AnalysisArtifact::WorkspaceStatus(status.stable().clone()));
    let mut graph = ArtifactDepsets::with_limit(8).unwrap();
    assert_eq!(graph.register(&original).unwrap(), 0);
    let work = graph.work;
    assert!(
        !graph
            .admit_native_roots([&unrelated, &unsupported])
            .unwrap()
    );
    assert!(graph.work < work);
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.occurrences.len(), 1);
    assert_eq!(graph.register(&unrelated).unwrap(), 1);
    assert!(graph.finish(&mut ReceiptConfigurations::default()).is_ok());
}

#[test]
fn artifact_depset_receipt_distinguishes_node_occurrence_and_leaf_order() {
    use slug_build_api_v2::AnalysisArtifact;
    use slug_build_api_v2::AnalysisDepsetInput::Direct;
    use slug_build_api_v2::AnalysisDepsetInput::Transitive;
    use slug_build_api_v2::AnalysisValue;
    use slug_identity_v2::CanonicalLabel;

    let leaf = |name: &str| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(name).unwrap(),
        ))
    };
    let child = |occurrence, reverse| {
        let a = Direct(leaf("@@//pkg:a"));
        let b = Direct(leaf("@@//pkg:b"));
        AnalysisDepset::from_canonical_successors(
            occurrence,
            DepsetOrder::Default,
            1,
            if reverse { vec![b, a] } else { vec![a, b] },
        )
        .unwrap()
    };
    let pair = |left, right| {
        AnalysisDepset::from_canonical_successors(
            AnalysisDepsetOccurrence::new(),
            DepsetOrder::Default,
            2,
            vec![Transitive(left), Transitive(right)],
        )
        .unwrap()
    };
    let digest = |root: AnalysisDepset| {
        let mut graph = ArtifactDepsets::with_limit(8).unwrap();
        assert_eq!(graph.register(&root).unwrap(), 0);
        graph
            .finish(&mut ReceiptConfigurations::default())
            .unwrap()
            .sha256
    };
    let occurrence = AnalysisDepsetOccurrence::new();
    let normal = child(occurrence.clone(), false);
    let shared = digest(pair(normal.clone(), normal.clone()));
    let fresh = child(AnalysisDepsetOccurrence::new(), false);
    assert_eq!(shared, digest(pair(fresh.clone(), fresh)));
    let split = digest(pair(normal.clone(), child(occurrence.clone(), false)));
    assert_ne!(shared, split);
    assert_ne!(
        split,
        digest(pair(
            normal.clone(),
            child(AnalysisDepsetOccurrence::new(), false)
        ))
    );
    assert_ne!(split, digest(pair(normal, child(occurrence, true))));
}
