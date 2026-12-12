/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

//! Loading-query result values and DOT output rendering.

use std::fmt;
use std::sync::Arc;

use allocative::Allocative;
use compact_str::CompactString;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

use crate::graph::QueryError;
use crate::loading_receipt::LoadingGraphReceipt;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, Allocative)]
pub enum QueryOrder {
    Auto,
    Full,
}

impl QueryOrder {
    pub const fn is_full(self) -> bool {
        matches!(self, Self::Full)
    }

    pub fn parse(value: &str) -> Result<Self, QueryError> {
        match value {
            "auto" => Ok(Self::Auto),
            "full" => Ok(Self::Full),
            "deps" | "no" => Err(QueryError::syntax(format!(
                "--order_output={value} is not supported by this loading-query slice"
            ))),
            _ => Err(QueryError::syntax(format!(
                "unknown --order_output value: {value}"
            ))),
        }
    }
}

impl fmt::Display for QueryOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Auto => "auto",
            Self::Full => "full",
        })
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct QueryOutput {
    pub labels: Arc<[CompactString]>,
    pub(crate) graph: SelectedQueryGraph,
    pub(crate) loading_receipt: Option<Arc<LoadingGraphReceipt>>,
}

impl QueryOutput {
    /// Ordered typed edges of the admitted loading Query closure, if requested.
    pub fn loading_graph_receipt(&self) -> Option<&LoadingGraphReceipt> {
        self.loading_receipt.as_deref()
    }

    pub fn stdout(&self) -> String {
        let mut output = String::new();
        for label in self.labels.iter() {
            output.push_str(label);
            output.push('\n');
        }
        output
    }

    /// Render Bazel's `label_kind` output from the selected nodes retained by
    /// evaluation. This preserves text output order without re-entering DICE
    /// or query evaluation.
    pub fn label_kind_stdout(&self) -> String {
        let mut output = String::new();
        let mut kinds = SmallMap::with_capacity(self.graph.nodes.len());
        for node in &self.graph.nodes {
            if let Some(kind) = node.kind.as_deref() {
                kinds.insert(&node.label, kind);
            }
        }
        for label in self.labels.iter() {
            let kind = kinds
                .get(label)
                .copied()
                .expect("label_kind output requires a completed selected-node kind");
            output.push_str(kind);
            output.push(' ');
            output.push_str(label);
            output.push('\n');
        }
        output
    }

    /// Render Bazel's package output from the selected labels without
    /// re-entering DICE. Main-repository package identifiers omit their `//`
    /// prefix for backwards compatibility.
    pub fn package_stdout(&self) -> String {
        let mut packages = self
            .labels
            .iter()
            .map(|label| {
                let package = label
                    .rsplit_once(':')
                    .map_or(label.as_str(), |(package, _)| package);
                package.strip_prefix("//").unwrap_or(package)
            })
            .collect::<Vec<_>>();
        packages.sort_unstable();
        packages.dedup();

        let mut output = String::new();
        for package in packages {
            output.push_str(package);
            output.push('\n');
        }
        output
    }

    /// Render the selected graph retained by the evaluation that produced this
    /// output. Formatting never re-enters DICE or query evaluation.
    pub fn graph_stdout(&self, factored: bool, sort_labels: bool) -> String {
        self.graph.stdout(factored, sort_labels)
    }
}

/// Render one unfactored DOT graph from stable labels and an authoritative
/// successor cursor. The callback must be pure and return consecutive
/// successors starting at cursor zero. Traversal and emission each scan the
/// raw edges once, without copying the adjacency.
pub fn render_unfactored_dot<L, F>(labels: &[L], successor: F) -> String
where
    L: AsRef<str>,
    F: Fn(u32, usize) -> Option<u32>,
{
    render_dot(labels, successor, false)
}

/// Render unfactored DOT with successors ordered by their index in `labels`.
/// The labels are already in the caller's chosen start order. Each raw row
/// is consumed once and kept in one flat, sorted, duplicate-free adjacency.
pub fn render_sorted_unfactored_dot<L, F, I>(labels: &[L], mut successors: F) -> String
where
    L: AsRef<str>,
    F: FnMut(u32) -> I,
    I: IntoIterator<Item = u32>,
{
    let mut offsets = Vec::with_capacity(labels.len() + 1);
    let mut edges = Vec::new();
    let mut seen_from = vec![usize::MAX; labels.len()];
    for node in 0..labels.len() {
        let start = edges.len();
        offsets.push(start);
        let parent = u32::try_from(node).expect("query graph exceeds u32 node capacity");
        for child in successors(parent) {
            assert!(
                (child as usize) < labels.len(),
                "query successor is in range"
            );
            if child != parent && seen_from[child as usize] != node {
                seen_from[child as usize] = node;
                edges.push(child);
            }
        }
        edges[start..].sort_unstable();
    }
    offsets.push(edges.len());
    drop(seen_from);
    render_dot(
        labels,
        |node, cursor| {
            let node = node as usize;
            edges[offsets[node]..offsets[node + 1]].get(cursor).copied()
        },
        true,
    )
}

fn render_dot<L, F>(labels: &[L], successor: F, unique_rows: bool) -> String
where
    L: AsRef<str>,
    F: Fn(u32, usize) -> Option<u32>,
{
    let order = callback_topological_order(labels.len(), &successor);
    let mut seen_from = (!unique_rows).then(|| vec![usize::MAX; labels.len()]);
    let mut output = String::from("digraph mygraph {\n  node [shape=box];\n");
    for node in order {
        let label = labels[node as usize].as_ref();
        output.push_str("  \"");
        output.push_str(label);
        output.push_str("\"\n");
        let mut cursor = 0;
        while let Some(child) = successor(node, cursor) {
            cursor += 1;
            if let Some(seen_from) = &mut seen_from {
                let mark = &mut seen_from[child as usize];
                if child == node || *mark == node as usize {
                    continue;
                }
                *mark = node as usize;
            }
            output.push_str("  \"");
            output.push_str(label);
            output.push_str("\" -> \"");
            output.push_str(labels[child as usize].as_ref());
            output.push_str("\"\n");
        }
    }
    output.push_str("}\n");
    output
}

fn callback_topological_order<F>(node_count: usize, successor: &F) -> Vec<u32>
where
    F: Fn(u32, usize) -> Option<u32>,
{
    let mut visited = vec![false; node_count];
    let mut postorder = Vec::with_capacity(node_count);
    let mut stack = Vec::new();
    for start in 0..node_count {
        let start: u32 = start
            .try_into()
            .expect("query graph exceeds u32 node capacity");
        if visited[start as usize] {
            continue;
        }
        visited[start as usize] = true;
        stack.push((start, 0_usize));
        while let Some((node, cursor)) = stack.last_mut() {
            if let Some(child) = successor(*node, *cursor) {
                *cursor += 1;
                assert!((child as usize) < node_count, "query successor is in range");
                // A duplicate or self edge is already visited. A first edge
                // reaches the same child in the original callback order.
                if !visited[child as usize] {
                    visited[child as usize] = true;
                    stack.push((child, 0));
                }
            } else {
                postorder.push(stack.pop().expect("query DFS stack is non-empty").0);
            }
        }
    }
    postorder.reverse();
    postorder
}

/// Request-local selected graph. This is intentionally compact: labels are
/// shared `CompactString`s and edges are checked `u32` node indexes.
#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub(crate) struct SelectedQueryGraph {
    pub(crate) nodes: Vec<SelectedQueryGraphNode>,
    pub(crate) generated_file_labels: SmallSet<CompactString>,
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub(crate) struct SelectedQueryGraphNode {
    pub(crate) label: CompactString,
    pub(crate) kind: Option<CompactString>,
    pub(crate) successors: Vec<u32>,
}

impl SelectedQueryGraph {
    const NODE_LIMIT: usize = 512;
    const RESERVED_LABEL_CHARS: usize = "\\n...and 9999999 more items".len();

    fn stdout(&self, factored: bool, sort_labels: bool) -> String {
        if !factored {
            if !sort_labels {
                let labels = self
                    .nodes
                    .iter()
                    .map(|node| node.label.as_str())
                    .collect::<Vec<_>>();
                return render_unfactored_dot(&labels, |node, cursor| {
                    self.nodes[node as usize].successors.get(cursor).copied()
                });
            }
            let mut full_order = (0..self.nodes.len())
                .map(|index| u32::try_from(index).expect("query graph exceeds u32 node capacity"))
                .collect::<Vec<_>>();
            full_order.sort_unstable_by(|left, right| {
                self.nodes[*left as usize]
                    .label
                    .cmp(&self.nodes[*right as usize].label)
            });
            let mut reordered = vec![0_u32; full_order.len()];
            for (new, old) in full_order.iter().copied().enumerate() {
                reordered[old as usize] =
                    u32::try_from(new).expect("query graph exceeds u32 node capacity");
            }
            let labels = full_order
                .iter()
                .map(|node| self.nodes[*node as usize].label.as_str())
                .collect::<Vec<_>>();
            return render_sorted_unfactored_dot(&labels, |node| {
                let old = full_order[node as usize];
                self.nodes[old as usize]
                    .successors
                    .iter()
                    .map(|successor| reordered[*successor as usize])
            });
        }
        let classes = self.factored_classes(sort_labels);
        let mut class_for_node = vec![0_u32; self.nodes.len()];
        for (class, nodes) in classes.iter().enumerate() {
            let class: u32 = class
                .try_into()
                .expect("query graph exceeds u32 node capacity");
            for node in nodes {
                class_for_node[*node as usize] = class;
            }
        }
        let labels = classes
            .iter()
            .map(|class| self.class_label(class))
            .collect::<Vec<_>>();
        let mut successors = vec![Vec::<u32>::new(); classes.len()];
        for (class, nodes) in classes.iter().enumerate() {
            let class_id: u32 = class
                .try_into()
                .expect("query graph exceeds u32 node capacity");
            let mut seen = SmallSet::new();
            for node in nodes {
                for successor in &self.nodes[*node as usize].successors {
                    let successor_class = class_for_node[*successor as usize];
                    if successor_class != class_id && seen.insert(successor_class) {
                        successors[class].push(successor_class);
                    }
                }
            }
            if sort_labels {
                // With label sorting enabled, class IDs are the ranks of
                // Bazel's lexicographical node-sequence comparator. Comparing
                // joined DOT labels would be wrong at a `\\n` boundary.
                successors[class].sort_unstable();
            }
        }

        let order = topological_order(&successors);
        let mut output = String::from("digraph mygraph {\n  node [shape=box];\n");
        for node in order {
            let label = &labels[node as usize];
            output.push_str("  \"");
            output.push_str(label);
            output.push_str("\"\n");
            for successor in &successors[node as usize] {
                output.push_str("  \"");
                output.push_str(label);
                output.push_str("\" -> \"");
                output.push_str(&labels[*successor as usize]);
                output.push_str("\"\n");
            }
        }
        output.push_str("}\n");
        output
    }

    fn factored_classes(&self, sort_labels: bool) -> Vec<Vec<u32>> {
        let mut predecessors = vec![Vec::<u32>::new(); self.nodes.len()];
        for (node, value) in self.nodes.iter().enumerate() {
            for successor in &value.successors {
                predecessors[*successor as usize].push(
                    node.try_into()
                        .expect("query graph exceeds u32 node capacity"),
                );
            }
        }
        for predecessors in &mut predecessors {
            predecessors.sort_unstable();
        }

        let mut assigned = vec![false; self.nodes.len()];
        let mut classes = Vec::new();
        for node in 0..self.nodes.len() {
            if assigned[node] {
                continue;
            }
            assigned[node] = true;
            let mut class = vec![
                node.try_into()
                    .expect("query graph exceeds u32 node capacity"),
            ];
            for sibling in (node + 1)..self.nodes.len() {
                if !assigned[sibling]
                    && predecessors[node] == predecessors[sibling]
                    && self.nodes[node].successors == self.nodes[sibling].successors
                {
                    assigned[sibling] = true;
                    class.push(
                        sibling
                            .try_into()
                            .expect("query graph exceeds u32 node capacity"),
                    );
                }
            }
            if sort_labels {
                class.sort_unstable_by(|left, right| {
                    self.nodes[*left as usize]
                        .label
                        .cmp(&self.nodes[*right as usize].label)
                });
            } else if class.iter().all(|node| {
                self.generated_file_labels
                    .contains(&self.nodes[*node as usize].label)
            }) {
                // Bazel's unsorted factored visitor renders output-list
                // members in its reverse traversal order. Preserve that
                // order only for the generated-file equivalence class;
                // ordinary factored classes retain their existing order.
                class.reverse();
            }
            classes.push(class);
        }
        if sort_labels {
            classes.sort_unstable_by(|left, right| {
                left.iter()
                    .map(|node| &self.nodes[*node as usize].label)
                    .cmp(right.iter().map(|node| &self.nodes[*node as usize].label))
            });
        }
        classes
    }

    fn class_label(&self, class: &[u32]) -> CompactString {
        let mut label = String::new();
        let actual_limit = Self::NODE_LIMIT - Self::RESERVED_LABEL_CHARS;
        for (count, node) in class.iter().enumerate() {
            let item = &self.nodes[*node as usize].label;
            if count != 0 {
                label.push_str("\\n");
                if label.len() + item.len() > actual_limit {
                    label.push_str("...and ");
                    label.push_str(&(class.len() - count).to_string());
                    label.push_str(" more items");
                    break;
                }
            }
            label.push_str(item);
        }
        // Preserve compact_str's minimum heap capacity when reusing a tight buffer.
        if label.capacity() == label.len()
            && label.len() >= std::mem::size_of::<String>() + std::mem::size_of::<usize>()
        {
            CompactString::from(label)
        } else {
            CompactString::new(label)
        }
    }
}

fn topological_order(successors: &[Vec<u32>]) -> Vec<u32> {
    let starts = (0..successors.len())
        .map(|index| {
            index
                .try_into()
                .expect("query graph exceeds u32 node capacity")
        })
        .collect::<Vec<u32>>();
    let mut visited = vec![false; successors.len()];
    let mut postorder = Vec::with_capacity(successors.len());
    for start in starts {
        if visited[start as usize] {
            continue;
        }
        visited[start as usize] = true;
        let mut stack = vec![(start, 0_usize)];
        while let Some((node, next_child)) = stack.last_mut() {
            let children = &successors[*node as usize];
            if let Some(child) = children.get(*next_child).copied() {
                *next_child += 1;
                if !visited[child as usize] {
                    visited[child as usize] = true;
                    stack.push((child, 0));
                }
            } else {
                let (node, _) = stack.pop().expect("query DFS stack is non-empty");
                postorder.push(node);
            }
        }
    }
    postorder.reverse();
    postorder
}

#[cfg(test)]
#[path = "output/dot_class_label_memory_tests.rs"]
mod dot_class_label_memory_tests;

#[cfg(test)]
mod graph_output_tests {
    use std::cell::Cell;

    use compact_str::CompactString;

    use super::SelectedQueryGraph;
    use super::SelectedQueryGraphNode;
    use super::render_sorted_unfactored_dot;
    use super::render_unfactored_dot;

    fn graph(nodes: &[(&str, &[u32])]) -> SelectedQueryGraph {
        SelectedQueryGraph {
            nodes: nodes
                .iter()
                .map(|(label, successors)| SelectedQueryGraphNode {
                    label: CompactString::new(*label),
                    kind: Some(CompactString::const_new("source file")),
                    successors: successors.to_vec(),
                })
                .collect(),
            generated_file_labels: Default::default(),
        }
    }

    #[test]
    fn full_factored_dot_matches_bazel_node_then_outgoing_edge_layout() {
        let output = graph(&[("//a:root", &[1, 2]), ("//a:left", &[]), ("//a:right", &[])])
            .stdout(true, true);
        assert_eq!(
            output,
            concat!(
                "digraph mygraph {\n",
                "  node [shape=box];\n",
                "  \"//a:root\"\n",
                "  \"//a:root\" -> \"//a:left\\n//a:right\"\n",
                "  \"//a:left\\n//a:right\"\n",
                "}\n",
            )
        );
    }

    #[test]
    fn unfactored_dot_keeps_equivalent_nodes_separate() {
        let output = graph(&[("//a:root", &[2, 1]), ("//a:left", &[]), ("//a:right", &[])])
            .stdout(false, true);
        assert_eq!(
            output,
            concat!(
                "digraph mygraph {\n",
                "  node [shape=box];\n",
                "  \"//a:root\"\n",
                "  \"//a:root\" -> \"//a:left\"\n",
                "  \"//a:root\" -> \"//a:right\"\n",
                "  \"//a:right\"\n",
                "  \"//a:left\"\n",
                "}\n",
            )
        );
    }

    #[test]
    fn callback_unfactored_dot_deduplicates_edges_and_orders_cycles_without_adjacency() {
        let labels = ["//a:root", "//a:left", "//a:right"];
        let successors: [&[u32]; 3] = [&[0, 1, 1, 2], &[0], &[]];
        let output = render_unfactored_dot(&labels, |node, cursor| {
            successors[node as usize].get(cursor).copied()
        });
        assert_eq!(
            output,
            concat!(
                "digraph mygraph {\n",
                "  node [shape=box];\n",
                "  \"//a:root\"\n",
                "  \"//a:root\" -> \"//a:left\"\n",
                "  \"//a:root\" -> \"//a:right\"\n",
                "  \"//a:right\"\n",
                "  \"//a:left\"\n",
                "  \"//a:left\" -> \"//a:root\"\n",
                "}\n",
            )
        );
    }

    #[test]
    fn sorted_unfactored_dot_keeps_exact_postorder_and_deduplicates_cycles() {
        let labels = ["root", "left", "right", "isolated"];
        let sorted: [&[u32]; 4] = [&[1, 2], &[0], &[], &[]];
        let raw: [&[u32]; 4] = [&[2, 1, 0, 1], &[1, 0, 0], &[2], &[]];
        assert_eq!(
            render_sorted_unfactored_dot(&labels, |node| raw[node as usize].iter().copied()),
            render_unfactored_dot(&labels, |node, cursor| sorted[node as usize]
                .get(cursor)
                .copied())
        );
        assert_eq!(
            render_sorted_unfactored_dot::<&str, _, _>(&[], |_| -> std::iter::Empty<u32> {
                unreachable!("empty graph must not ask for successors")
            }),
            "digraph mygraph {\n  node [shape=box];\n}\n"
        );
    }

    #[test]
    fn unfactored_render_work_is_linear_in_raw_edges() {
        const NODES: usize = 257;
        let labels = [""; NODES];
        let row = (1..NODES as u32)
            .rev()
            .flat_map(|child| [child, child])
            .chain([0])
            .collect::<Vec<_>>();
        let successors = |node| if node == 0 { row.as_slice() } else { &[] };

        let cursor_calls = Cell::new(0);
        let raw = render_unfactored_dot(&labels, |node, cursor| {
            cursor_calls.set(cursor_calls.get() + 1);
            successors(node).get(cursor).copied()
        });
        assert_eq!(cursor_calls.get(), 2 * (NODES + row.len()));
        assert_eq!(raw.matches(" -> ").count(), NODES - 1);

        let row_calls = Cell::new(0);
        let items = Cell::new(0);
        let sorted = render_sorted_unfactored_dot(&labels, |node| {
            row_calls.set(row_calls.get() + 1);
            successors(node)
                .iter()
                .copied()
                .inspect(|_| items.set(items.get() + 1))
        });
        assert_eq!(row_calls.get(), NODES);
        assert_eq!(items.get(), row.len());
        assert_eq!(sorted.matches(" -> ").count(), NODES - 1);
    }

    #[test]
    fn factoring_requires_matching_predecessors_and_deduplicates_quotient_edges() {
        let different_predecessors = graph(&[
            ("//a:left_parent", &[2]),
            ("//a:right_parent", &[3]),
            ("//a:left", &[4]),
            ("//a:right", &[4]),
            ("//a:leaf", &[]),
        ]);
        assert!(
            !different_predecessors
                .factored_classes(true)
                .iter()
                .map(|class| different_predecessors.class_label(class))
                .any(|label| label == "//a:left\\n//a:right"),
            "equal successors alone must not factor nodes"
        );

        let duplicate_quotient_edges = graph(&[
            ("//a:root", &[1, 2]),
            ("//a:left", &[3]),
            ("//a:right", &[3]),
            ("//a:leaf", &[]),
        ])
        .stdout(true, true);
        assert_eq!(
            duplicate_quotient_edges
                .matches("\"//a:root\" -> \"//a:left\\n//a:right\"")
                .count(),
            1,
            "{duplicate_quotient_edges}"
        );
    }

    #[test]
    fn factored_order_compares_member_label_sequences_not_joined_dot_labels() {
        let output = graph(&[
            ("//a:a", &[]),
            ("//z:z", &[]),
            ("//a:a0", &[3]),
            ("//x:leaf", &[]),
        ])
        .stdout(true, true);
        assert_eq!(
            output,
            concat!(
                "digraph mygraph {\n",
                "  node [shape=box];\n",
                "  \"//a:a0\"\n",
                "  \"//a:a0\" -> \"//x:leaf\"\n",
                "  \"//x:leaf\"\n",
                "  \"//a:a\\n//z:z\"\n",
                "}\n",
            )
        );
    }
}
