//! Exact ordered edges of the admitted ordinary loading Query closure.
//!
//! This schema covers QueryNode.edges, including repeated Query edges. Native
//! graph projection can coalesce raw attribute declarations before this point.

use std::sync::Arc;

use crate::QueryExpression;
use crate::QueryLabel;
use crate::QueryNode;
use crate::QueryNodeKind;
use crate::QueryOutput;
use crate::graph::UnconfiguredPackageGraph;
use crate::provenance::QueryCandidateArena;
use crate::provenance::QueryCandidateId;
use crate::receipt::GRAPH_RECEIPT_VERSION;
use crate::receipt::GraphReceiptDigest;
use crate::receipt::GraphReceiptError;
use crate::receipt::GraphReceiptLimits;
use crate::receipt::GraphReceiptValue;
use crate::receipt::GraphReceiptVerb;
use crate::receipt::GraphReceiptWriter;
use crate::receipt::WrittenGraphValue;

pub type LoadingGraphReceipt = Result<GraphReceiptDigest, GraphReceiptError>;

pub(crate) struct LoadingGraphReceiptCapture {
    writer: Result<Box<GraphReceiptWriter>, GraphReceiptError>,
    pending: Option<Vec<ReceiptRow>>,
}

struct ReceiptRow {
    candidate: QueryCandidateId,
    graph: Arc<UnconfiguredPackageGraph>,
    slot: u32,
}

// Keep only temporary handles. Package graphs and their path observations
// are already tracked by this attempt.
const MAX_PENDING_ROWS: usize = 16_384;
const _: () = assert!(MAX_PENDING_ROWS * std::mem::size_of::<ReceiptRow>() <= 256 << 10);

const SECTION: &str = "loading_query_edges";
const LIMITS: GraphReceiptLimits = GraphReceiptLimits::new(262_144, 2_000_000, 64 << 20, 8);

pub(crate) fn admits_loading_graph_receipt(expression: &QueryExpression) -> bool {
    expression
        .cquery_deps_spec()
        .is_some_and(|spec| spec.target() == "//app/slug_cli_v2:slug" && spec.depth().is_none())
}

impl QueryOutput {
    /// Render bounded receipt evidence without changing the accepted Query result.
    pub fn loading_graph_receipt_stderr(&self) -> String {
        self.loading_graph_receipt()
            .and_then(|receipt| receipt.as_ref().ok())
            .and_then(|digest| digest.terminal_json(GraphReceiptVerb::Query, SECTION).ok())
            .unwrap_or_else(|| {
                format!(
                    "{{\"slug_graph_coverage\":{{\"version\":{},\"verb\":\"query\",\"loading_graph_unprojected\":1}}}}\n",
                    GRAPH_RECEIPT_VERSION,
                )
            })
    }
}

impl LoadingGraphReceiptCapture {
    pub(crate) fn new(expression: &QueryExpression) -> Self {
        let writer = if admits_loading_graph_receipt(expression) {
            GraphReceiptWriter::new(GraphReceiptVerb::Query, SECTION, LIMITS).map(Box::new)
        } else {
            Err(GraphReceiptError::Unsupported("loading_query_expression"))
        };
        Self {
            pending: writer.is_ok().then(Vec::new),
            writer,
        }
    }

    pub(crate) fn defers_edges(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn refuse(&mut self, reason: &'static str) {
        // A prior flushed row may already own the first refusal.
        debug_assert!(self.pending.is_none());
        if self.writer.is_ok() {
            self.writer = Err(GraphReceiptError::Unsupported(reason));
        }
    }

    pub(crate) fn record_row(
        &mut self,
        candidates: &QueryCandidateArena,
        candidate: QueryCandidateId,
        graph: Arc<UnconfiguredPackageGraph>,
        slot: usize,
        mut record_edges: impl FnMut(&QueryLabel, &QueryNode),
    ) {
        if self.writer.is_err() && self.pending.is_none() {
            return;
        }
        if let Some(rows) = &mut self.pending
            && let Ok(raw_slot) = u32::try_from(slot)
            && rows.len() < MAX_PENDING_ROWS
            && (rows.len() != rows.capacity()
                || rows
                    .try_reserve_exact(rows.len().max(4).min(MAX_PENDING_ROWS - rows.len()))
                    .is_ok())
        {
            rows.push(ReceiptRow {
                candidate,
                graph,
                slot: raw_slot,
            });
            return;
        }
        // Flush in original order and return to streaming at the first
        // capacity or allocation boundary.
        self.flush(candidates, &mut record_edges);
        self.write_row(candidates, candidate, &graph, slot, &mut record_edges);
    }

    fn write_row(
        &mut self,
        candidates: &QueryCandidateArena,
        candidate: QueryCandidateId,
        graph: &UnconfiguredPackageGraph,
        slot: usize,
        record_edges: &mut impl FnMut(&QueryLabel, &QueryNode),
    ) {
        let label = candidates
            .get(candidate)
            .evaluation_graph_label()
            .expect("receipt row belongs to a real candidate");
        let (_, node) = graph.nodes.get_index(slot).expect("retained resolved row");
        record_edges(label, node);
        if let Ok(writer) = &mut self.writer
            && let Err(error) = record_node(writer, label, node)
        {
            self.writer = Err(error);
        }
    }

    pub(crate) fn flush(
        &mut self,
        candidates: &QueryCandidateArena,
        mut record_edges: impl FnMut(&QueryLabel, &QueryNode),
    ) {
        if let Some(rows) = self.pending.take() {
            for row in rows {
                // Ordinary graph edges still have to be replayed if the
                // independent typed receipt already refused a previous row.
                self.write_row(
                    candidates,
                    row.candidate,
                    &row.graph,
                    row.slot as usize,
                    &mut record_edges,
                );
            }
        }
    }

    pub(crate) fn finish(self, graph_nodes: usize, labels: usize) -> LoadingGraphReceipt {
        debug_assert!(self.pending.is_none());
        let digest = self.writer?.finish()?;
        if digest.rows == 0 || digest.rows != graph_nodes || digest.rows != labels {
            return Err(GraphReceiptError::Unsupported("loading_query_membership"));
        }
        Ok(digest)
    }
}

fn record_node(
    writer: &mut GraphReceiptWriter,
    requested: &QueryLabel,
    node: &QueryNode,
) -> Result<(), GraphReceiptError> {
    if requested != &node.label {
        return Err(GraphReceiptError::Unsupported("loading_query_owner"));
    }
    let (kind, rule) = match &node.kind {
        QueryNodeKind::BuildFile => (1, None),
        QueryNodeKind::SourceFile => (2, None),
        QueryNodeKind::GeneratedFile => (3, None),
        QueryNodeKind::PackageGroup => (4, None),
        QueryNodeKind::Rule(name) => {
            let class = node
                .rule_capability
                .as_ref()
                .ok_or(GraphReceiptError::Unsupported("loading_query_rule_class"))?;
            (5, Some((name.as_str(), class.rule_class.as_str())))
        }
        QueryNodeKind::DeferredAlias(_) => {
            return Err(GraphReceiptError::Unsupported(
                "loading_query_deferred_alias",
            ));
        }
    };
    // An unbounded, direct deps() traverses all of its real candidate IDs
    // once. Borrow the declaration sequence directly because the display
    // graph coalesces edge endpoints.
    writer.record(1, |record| {
        record.field(1, |value| write_label(value, requested))?;
        record.field(2, |value| write_label(value, &node.label))?;
        record.field(3, |value| value.u32(kind))?;
        record.field(4, |value| match rule {
            Some((kind, class)) => value.present(|value| {
                value.record(4, |record| {
                    record.field(1, |value| value.text(kind))?;
                    record.field(2, |value| value.text(class))
                })
            }),
            None => value.absent(),
        })?;
        record.field(5, |value| {
            value.sequence(node.edges.len(), |edges| {
                for (ordinal, edge) in node.edges.iter().enumerate() {
                    edges.item(|value| {
                        value.record(2, |record| {
                            record.field(1, |value| value.u64(ordinal as u64))?;
                            record.field(2, |value| value.u32(edge_kind(edge.kind)))?;
                            record.field(3, |value| write_label(value, &edge.target))
                        })
                    })?;
                }
                Ok(())
            })
        })
    })
}

fn write_label(
    value: GraphReceiptValue<'_>,
    label: &QueryLabel,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    let (canonical, routing, apparent) = label.receipt_routing();
    let package = canonical.package();
    value.record(3, |record| {
        record.field(1, |value| value.text(package.repo().as_str()))?;
        record.field(2, |value| value.text(package.package().as_str()))?;
        record.field(3, |value| value.text(canonical.target().as_str()))?;
        record.field(4, |value| value.u32(routing))?;
        record.field(5, |value| match apparent {
            Some(repo) => value.present(|value| value.text(repo)),
            None => value.absent(),
        })?;
        record.field(6, |value| match canonical.mapping_id() {
            Some(id) => value.present(|value| value.text(id.as_str())),
            None => value.absent(),
        })
    })
}

fn edge_kind(kind: crate::QueryEdgeKind) -> u32 {
    use crate::QueryEdgeKind::*;
    match kind {
        GeneratingRule => 1,
        VisibilityNodep => 2,
        Nodep => 3,
        Ordinary => 4,
        Implicit => 5,
        SelectorCondition => 6,
        RuleToolchain => 7,
        PackageGroupInclude => 8,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;
    use slug_loading_v2::RuleVisibility;
    use slug_loading_v2::VisibilitySource;

    use super::*;
    use crate::QueryEdge;
    use crate::QueryEdgeKind;

    #[test]
    fn a_refused_loading_receipt_leaves_the_accepted_projection_available() {
        use crate::output::SelectedQueryGraph;
        use crate::receipt::GraphReceiptLimit;

        let mut output = QueryOutput {
            labels: Arc::from(["//pkg:probe".into()]),
            graph: SelectedQueryGraph {
                nodes: Vec::new(),
                generated_file_labels: Default::default(),
            },
            loading_receipt: None,
        };
        for error in [
            GraphReceiptError::Limit(GraphReceiptLimit::Rows),
            GraphReceiptError::Unsupported("loading_query_membership"),
        ] {
            output.loading_receipt = Some(Arc::new(Err(error)));
            assert_eq!(output.stdout(), "//pkg:probe\n");
            assert_eq!(
                output.loading_graph_receipt_stderr(),
                "{\"slug_graph_coverage\":{\"version\":1,\"verb\":\"query\",\"loading_graph_unprojected\":1}}\n",
            );
        }
    }

    #[test]
    fn deferred_receipt_matches_streaming_and_preserves_first_refusal() {
        use starlark_map::small_map::SmallMap;

        use crate::provenance::QueryCandidate;

        let expression = QueryExpression::parse("deps(//app/slug_cli_v2:slug)").unwrap();
        let label = CanonicalLabel::parse("@@dep//pkg:first").unwrap();
        let alias = ApparentLabel::parse("@alias//pkg:first").unwrap();
        let requested = QueryLabel::from_apparent_route(&alias, label.package().repo()).unwrap();
        let first = QueryLabel::from_canonical(label);
        let second =
            QueryLabel::from_canonical(CanonicalLabel::parse("@@dep//pkg:second").unwrap());
        let edge = QueryEdge {
            kind: QueryEdgeKind::Ordinary,
            target: second.clone(),
        };
        let node = |label, kind, edges| QueryNode {
            label,
            kind,
            rule_capability: None,
            test_metadata: None,
            build_file: "BUILD".into(),
            effective_visibility: RuleVisibility::Private,
            visibility_source: VisibilitySource::PackageDefault,
            package_group_contents: None,
            edges,
            attributes: Arc::from([]),
        };
        let package = |first_kind| {
            Arc::new(UnconfiguredPackageGraph {
                package: "pkg".into(),
                nodes: SmallMap::from_iter([
                    (
                        first.clone(),
                        node(
                            first.clone(),
                            first_kind,
                            Arc::from([edge.clone(), edge.clone()]),
                        ),
                    ),
                    (
                        second.clone(),
                        node(second.clone(), QueryNodeKind::SourceFile, Arc::from([])),
                    ),
                ]),
            })
        };
        let mut candidates = QueryCandidateArena::new();
        let first_id = candidates.intern(QueryCandidate::real(requested));
        let second_id = candidates.intern(QueryCandidate::real(second.clone()));
        let graph = package(QueryNodeKind::SourceFile);
        let capture = |stream_after_first| {
            let mut receipt = LoadingGraphReceiptCapture::new(&expression);
            let baseline = receipt.writer.as_ref().unwrap().visit_usage();
            receipt.record_row(&candidates, first_id, graph.clone(), 0, |_, _| {});
            assert_eq!(receipt.writer.as_ref().unwrap().visit_usage(), baseline);
            if stream_after_first {
                receipt.flush(&candidates, |_, _| {});
            }
            receipt.record_row(&candidates, second_id, graph.clone(), 1, |_, _| {});
            receipt.flush(&candidates, |_, _| {});
            receipt.finish(2, 2).unwrap()
        };
        let expected = {
            let mut writer =
                GraphReceiptWriter::new(GraphReceiptVerb::Query, SECTION, LIMITS).unwrap();
            for (id, slot) in [(first_id, 0), (second_id, 1)] {
                let requested = candidates.get(id).evaluation_graph_label().unwrap();
                record_node(
                    &mut writer,
                    requested,
                    graph.nodes.get_index(slot).unwrap().1,
                )
                .unwrap();
            }
            writer.finish().unwrap()
        };
        assert_eq!(capture(false), expected);
        assert_eq!(capture(true), expected);

        let invalid = package(QueryNodeKind::Rule("filegroup rule".into()));
        let mut refusal = LoadingGraphReceiptCapture::new(&expression);
        refusal.record_row(&candidates, first_id, invalid, 0, |_, _| {});
        refusal.record_row(&candidates, second_id, graph, 1, |_, _| {});
        let mut ordinary = Vec::new();
        refusal.flush(&candidates, |label, _| ordinary.push(label.clone()));
        assert_eq!(
            ordinary,
            [
                candidates.get(first_id).printed_label().clone(),
                candidates.get(second_id).printed_label().clone(),
            ]
        );
        refusal.refuse("synthetic_query_candidate");
        assert_eq!(
            refusal.finish(2, 2),
            Err(GraphReceiptError::Unsupported("loading_query_rule_class")),
        );
    }

    #[test]
    fn graph_receipt_keeps_edge_order_multiplicity_kind_and_routes() {
        let canonical = CanonicalLabel::parse("@@dep//pkg:target").unwrap();
        let alias = ApparentLabel::parse("@alias//pkg:target").unwrap();
        let canonical_route = QueryLabel::from_canonical(canonical.clone());
        let routed = QueryLabel::from_apparent_route(&alias, canonical.package().repo()).unwrap();
        assert_eq!(canonical_route, routed);

        let label = QueryLabel::parse_root("//:file").unwrap();
        let mut node = QueryNode {
            label,
            kind: QueryNodeKind::SourceFile,
            rule_capability: None,
            test_metadata: None,
            build_file: "BUILD".into(),
            effective_visibility: RuleVisibility::Private,
            visibility_source: VisibilitySource::PackageDefault,
            package_group_contents: None,
            edges: Arc::from([]),
            attributes: Arc::from([]),
        };
        let mut digest = |edges: Vec<QueryEdge>| {
            node.edges = edges.into();
            let mut writer =
                GraphReceiptWriter::new(GraphReceiptVerb::Query, SECTION, LIMITS).unwrap();
            record_node(&mut writer, &node.label, &node).unwrap();
            writer.finish().unwrap().sha256
        };
        let ordinary = QueryEdge {
            kind: QueryEdgeKind::Ordinary,
            target: canonical_route.clone(),
        };
        let implicit = QueryEdge {
            kind: QueryEdgeKind::Implicit,
            target: canonical_route,
        };
        let apparent = QueryEdge {
            kind: QueryEdgeKind::Ordinary,
            target: routed,
        };
        assert_ne!(
            digest(vec![ordinary.clone()]),
            digest(vec![ordinary.clone(), ordinary.clone()])
        );
        assert_ne!(
            digest(vec![ordinary.clone(), implicit.clone()]),
            digest(vec![implicit.clone(), ordinary.clone()]),
        );
        assert_ne!(digest(vec![ordinary.clone()]), digest(vec![implicit]));
        assert_ne!(digest(vec![ordinary]), digest(vec![apparent]));

        let mapped = |id: &str| QueryEdge {
            kind: QueryEdgeKind::Ordinary,
            target: QueryLabel::from_canonical(
                ApparentLabel::parse("//pkg:target")
                    .unwrap()
                    .resolve(&RepositoryMapping::new(
                        RepositoryMappingId::new(id).unwrap(),
                    )),
            ),
        };
        let first = mapped("first-map");
        let second = mapped("second-map");
        assert_eq!(
            first.target.receipt_routing().1,
            second.target.receipt_routing().1
        );
        assert_eq!(first.target.output_label(), second.target.output_label());
        assert_ne!(first.target, second.target);
        assert_ne!(digest(vec![first]), digest(vec![second]));
    }

    #[test]
    fn graph_receipt_refuses_partial_frontier() {
        let candidates = QueryCandidateArena::new();
        let parsed = crate::parse_query_expression("deps(//app/slug_cli_v2:slug)").unwrap();
        let mut incomplete = LoadingGraphReceiptCapture::new(&parsed);
        incomplete.flush(&candidates, |_, _| {});
        assert!(matches!(
            incomplete.finish(1, 1),
            Err(GraphReceiptError::Unsupported("loading_query_membership"))
        ));
        let parsed = crate::parse_query_expression("deps(//app/slug_cli_v2:slug, 1)").unwrap();
        assert!(matches!(
            LoadingGraphReceiptCapture::new(&parsed).finish(1, 1),
            Err(GraphReceiptError::Unsupported("loading_query_expression"))
        ));
    }
}
