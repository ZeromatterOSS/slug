//! Typed raw runfiles roots and flat successor definitions for Aquery.

use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::Depset;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::DepsetSuccessor;
use slug_build_api_v2::RetainedRunfiles;
use slug_build_api_v2::RunfilesSymlinkDepset;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptSequence;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptWriter;
use slug_query_v2::receipt::WrittenGraphValue;
use starlark_map::small_map::SmallMap;

// Leave room for all three precharged usize indexes under MAX_SCRATCH.
const MAX_NODES: usize = 15_360;
const MAX_SYMLINK_OCCURRENCES: usize = 16_384;
const MAX_SCRATCH: usize = 2 << 20;

type Written = Result<WrittenGraphValue, GraphReceiptError>;

#[derive(Clone)]
enum Node {
    Files(AnalysisDepset),
    Symlinks(RunfilesSymlinkDepset),
    EmptyPaths(Depset<String>),
}

#[derive(Eq, Hash, PartialEq)]
enum NodeKey {
    Files(AnalysisDepsetNodeIdentity),
    Symlinks((usize, u32)),
    EmptyPaths((usize, u32)),
}

#[derive(Clone, Copy)]
enum Kind {
    Files = 1,
    Symlinks = 2,
    EmptyPaths = 3,
}

impl Node {
    fn key(&self) -> NodeKey {
        match self {
            Self::Files(node) => NodeKey::Files(node.node_identity()),
            Self::Symlinks(node) => NodeKey::Symlinks(node.node_key()),
            Self::EmptyPaths(node) => NodeKey::EmptyPaths(node.node_key()),
        }
    }

    fn shape(&self) -> (Kind, DepsetOrder, usize) {
        match self {
            Self::Files(node) => (Kind::Files, node.order(), node.successors().len()),
            Self::Symlinks(node) => (Kind::Symlinks, node.order(), node.successors().len()),
            Self::EmptyPaths(node) => (Kind::EmptyPaths, node.order(), node.successors().len()),
        }
    }
}

pub(super) struct RunfilesDag {
    // The node values keep exact stores alive, so temporary successor handles
    // and symlink keys cannot release an allocation and reuse its address.
    // Only first-encounter ordinals enter the receipt.
    nodes: SmallMap<NodeKey, Node>,
    file_occurrences: SmallMap<AnalysisDepsetOccurrence, ()>,
    symlink_occurrences: SmallMap<usize, ()>,
}

fn add_id<K: Eq + std::hash::Hash, V>(
    map: &mut SmallMap<K, V>,
    limit: usize,
    key: K,
    value: V,
) -> Result<u32, GraphReceiptError> {
    if let Some(id) = map.get_index_of(&key) {
        return Ok(id as u32);
    }
    let id = map.len();
    if id == limit {
        return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
    }
    map.insert(key, value);
    Ok(id as u32)
}

impl RunfilesDag {
    pub(super) fn new() -> Result<Self, GraphReceiptError> {
        SmallMap::<NodeKey, Node>::storage_bytes_for_capacity(MAX_NODES)
            .zip(SmallMap::<AnalysisDepsetOccurrence, ()>::storage_bytes_for_capacity(MAX_NODES))
            .and_then(|(nodes, file_occurrences)| nodes.checked_add(file_occurrences))
            .zip(SmallMap::<usize, ()>::storage_bytes_for_capacity(
                MAX_SYMLINK_OCCURRENCES,
            ))
            .and_then(|(bytes, symlinks)| bytes.checked_add(symlinks))
            .filter(|&bytes| bytes <= MAX_SCRATCH)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self {
            nodes: SmallMap::with_capacity(MAX_NODES),
            file_occurrences: SmallMap::with_capacity(MAX_NODES),
            symlink_occurrences: SmallMap::with_capacity(MAX_SYMLINK_OCCURRENCES),
        })
    }

    fn register(&mut self, node: Node) -> Result<u32, GraphReceiptError> {
        add_id(&mut self.nodes, MAX_NODES, node.key(), node)
    }

    pub(super) fn write_roots(
        &mut self,
        value: GraphReceiptValue<'_>,
        runfiles: &RetainedRunfiles,
    ) -> Written {
        value.record(1, |row| {
            row.field(1, |value| {
                value.u32(self.register(Node::Files(runfiles.files.clone()))?)
            })?;
            row.field(2, |value| {
                value.u32(self.register(Node::Symlinks(runfiles.symlinks.clone()))?)
            })?;
            row.field(3, |value| {
                value.u32(self.register(Node::Symlinks(runfiles.root_symlinks.clone()))?)
            })?;
            row.field(4, |value| {
                value.u32(self.register(Node::EmptyPaths(runfiles.empty_filenames.clone()))?)
            })
        })
    }

    pub(super) fn write_definitions(
        mut self,
        writer: &mut GraphReceiptWriter,
        max_rows: usize,
        mut artifact: impl FnMut(GraphReceiptValue<'_>, &AnalysisArtifact) -> Written,
    ) -> Result<(), GraphReceiptError> {
        // The writer meters each node and each ordered successor slot, and the
        // fixed tables cap identities before insertion. No unfolded traversal.
        let mut ordinal = 0;
        while let Some((_, node)) = self.nodes.get_index(ordinal) {
            if ordinal == max_rows {
                return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
            }
            let node = node.clone();
            let (kind, order, len) = node.shape();
            writer.record(4, |row| {
                row.field(1, |value| value.u32(ordinal as u32))?;
                row.field(2, |value| value.u32(kind as u32))?;
                row.field(3, |value| {
                    value.u32(match order {
                        DepsetOrder::Default => 1,
                        DepsetOrder::Postorder => 2,
                        DepsetOrder::Preorder => 3,
                        DepsetOrder::Topological => 4,
                    })
                })?;
                row.field(4, |value| match &node {
                    Node::Files(files) => {
                        let id = add_id(
                            &mut self.file_occurrences,
                            MAX_NODES,
                            files.occurrence(),
                            (),
                        )?;
                        value.present(|value| value.u32(id))
                    }
                    _ => value.absent(),
                })?;
                row.field(5, |value| {
                    value.sequence(len, |items| {
                        self.write_successors(items, &node, &mut artifact)
                    })
                })
            })?;
            ordinal += 1;
        }
        Ok(())
    }

    fn write_successors(
        &mut self,
        items: &mut GraphReceiptSequence<'_>,
        node: &Node,
        artifact: &mut impl FnMut(GraphReceiptValue<'_>, &AnalysisArtifact) -> Written,
    ) -> Result<(), GraphReceiptError> {
        match node {
            Node::Files(files) => {
                for successor in files.successors() {
                    items.item(|value| match successor {
                        AnalysisDepsetSuccessor::Direct(file) => {
                            let AnalysisValueKind::Artifact(file) = file.kind() else {
                                return Err(GraphReceiptError::Unsupported(
                                    "runfiles DAG File leaf",
                                ));
                            };
                            write_direct(value, |value| artifact(value, file))
                        }
                        AnalysisDepsetSuccessor::Transitive(child) => {
                            self.write_child(value, Node::Files(child))
                        }
                    })?;
                }
            }
            Node::Symlinks(symlinks) => {
                for successor in symlinks.successors() {
                    items.item(|value| match successor {
                        DepsetSuccessor::Direct(symlink) => write_direct(value, |value| {
                            let id = add_id(
                                &mut self.symlink_occurrences,
                                MAX_SYMLINK_OCCURRENCES,
                                symlink.occurrence_key(),
                                (),
                            )?;
                            value.record(1, |row| {
                                row.field(1, |value| value.u32(id))?;
                                row.field(2, |value| value.text(&symlink.path))?;
                                row.field(3, |value| artifact(value, &symlink.artifact))
                            })
                        }),
                        DepsetSuccessor::Transitive(child) => {
                            self.write_child(value, Node::Symlinks(child))
                        }
                    })?;
                }
            }
            Node::EmptyPaths(paths) => {
                for successor in paths.successors() {
                    items.item(|value| match successor {
                        DepsetSuccessor::Direct(path) => {
                            write_direct(value, |value| value.text(path))
                        }
                        DepsetSuccessor::Transitive(child) => {
                            self.write_child(value, Node::EmptyPaths(child))
                        }
                    })?;
                }
            }
        }
        Ok(())
    }

    fn write_child(&mut self, value: GraphReceiptValue<'_>, child: Node) -> Written {
        let id = self.register(child)?;
        value.record(2, |row| row.field(1, |value| value.u32(id)))
    }
}

fn write_direct(
    value: GraphReceiptValue<'_>,
    write: impl FnOnce(GraphReceiptValue<'_>) -> Written,
) -> Written {
    value.record(1, |row| row.field(1, write))
}

#[test]
fn runfiles_dag_distinguishes_split_nodes_split_symlinks_and_order() {
    use slug_build_api_v2::RunfilesSymlink;
    use slug_identity_v2::CanonicalLabel;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    use crate::runtime::configured_receipt::write_label;

    let leaf = |label| AnalysisArtifact::Source(CanonicalLabel::parse(label).unwrap());
    let a = RunfilesSymlink::new("a", leaf("@@//:a"));
    let b = RunfilesSymlink::new("b", leaf("@@//:b"));
    let links = |direct| Depset::new(DepsetOrder::Default, direct, vec![]).unwrap();
    let first = links(vec![a.clone(), b.clone()]);
    let digest = |other| {
        let runfiles = RetainedRunfiles {
            symlinks: first.clone(),
            root_symlinks: other,
            ..RetainedRunfiles::empty()
        };
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "aquery_declarations",
            GraphReceiptLimits::new(32, 256, 4096, 16),
        )
        .unwrap();
        let mut graph = RunfilesDag::new().unwrap();
        writer
            .record(1, |row| {
                row.field(8, |value| graph.write_roots(value, &runfiles))
            })
            .unwrap();
        graph
            .write_definitions(&mut writer, MAX_NODES, |value, artifact| {
                let AnalysisArtifact::Source(label) = artifact else {
                    unreachable!("runfiles test fixture is source-only");
                };
                write_label(value, label)
            })
            .unwrap();
        writer.finish().unwrap().sha256
    };
    let shared = digest(first.clone());
    let split = digest(links(vec![a.clone(), b.clone()]));
    assert_ne!(shared, split);
    assert_eq!(split, digest(links(vec![a.clone(), b.clone()])));
    assert_ne!(split, digest(links(vec![b.clone(), a.clone()])));
    assert_ne!(
        split,
        digest(links(vec![RunfilesSymlink::new("a", leaf("@@//:a")), b])),
    );
}
