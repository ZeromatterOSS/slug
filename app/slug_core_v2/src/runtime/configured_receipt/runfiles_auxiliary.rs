//! Typed auxiliary runfiles topology for the native DefaultInfo receipt.

use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::Depset;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::DepsetSuccessor;
use slug_build_api_v2::RetainedRunfiles;
use slug_build_api_v2::RunfilesSymlink;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptWriter;
use starlark_map::small_map::SmallMap;

use super::super::ReceiptConfigurations;
use super::super::Written;
use super::super::write_artifact;

pub(super) const MAX_NODES: usize = 4_096;
const MAX_OCCURRENCES: usize = 8_192;
const MAX_WORK: usize = 131_072;
const MAX_SCRATCH: usize = 1 << 20;

type Nodes<T> = SmallMap<(usize, u32), Depset<T>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AuxiliaryReason {
    WorkspaceStatus,
    Occurrences,
    Nodes,
    Work,
}

impl AuxiliaryReason {
    pub(super) const ALL: [Self; 4] = [
        Self::WorkspaceStatus,
        Self::Occurrences,
        Self::Nodes,
        Self::Work,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::WorkspaceStatus => "runfiles_auxiliary_workspace_status_artifact",
            Self::Occurrences => "runfiles_auxiliary_occurrence_limit",
            Self::Nodes => "runfiles_auxiliary_node_limit",
            Self::Work => "runfiles_auxiliary_work_limit",
        }
    }
}

pub(super) struct RunfilesAuxiliary {
    links: Nodes<RunfilesSymlink>,
    empty_names: Nodes<String>,
    occurrences: SmallMap<usize, ()>,
    work: usize,
}

impl RunfilesAuxiliary {
    pub(super) fn new() -> Result<Self, GraphReceiptError> {
        Nodes::<RunfilesSymlink>::storage_bytes_for_capacity(MAX_NODES)
            .zip(Nodes::<String>::storage_bytes_for_capacity(MAX_NODES))
            .and_then(|(links, names)| links.checked_add(names))
            .zip(SmallMap::<usize, ()>::storage_bytes_for_capacity(
                MAX_OCCURRENCES,
            ))
            .and_then(|(nodes, occurrences)| nodes.checked_add(occurrences))
            .filter(|&bytes| bytes <= MAX_SCRATCH)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self {
            links: SmallMap::with_capacity(MAX_NODES),
            empty_names: SmallMap::with_capacity(MAX_NODES),
            occurrences: SmallMap::with_capacity(MAX_OCCURRENCES),
            work: MAX_WORK,
        })
    }

    pub(super) fn checkpoint(&self) -> (usize, usize, usize) {
        (
            self.links.len(),
            self.empty_names.len(),
            self.occurrences.len(),
        )
    }

    pub(super) fn rollback(&mut self, (links, empty_names, occurrences): (usize, usize, usize)) {
        while self.links.len() > links {
            let _ = self.links.pop();
        }
        while self.empty_names.len() > empty_names {
            let _ = self.empty_names.pop();
        }
        while self.occurrences.len() > occurrences {
            let _ = self.occurrences.pop();
        }
    }

    pub(super) fn usage(&self) -> [usize; 4] {
        let (links, empty_names, occurrences) = self.checkpoint();
        [links, empty_names, occurrences, self.work]
    }

    pub(super) fn admit<'a>(
        &mut self,
        runfiles: impl IntoIterator<Item = (&'static str, &'a RetainedRunfiles)>,
    ) -> Result<(), (&'static str, &'static str, AuxiliaryReason)> {
        let occurrences = &mut self.occurrences;
        for (view, runfiles) in runfiles {
            for (field, root) in [
                ("symlinks", &runfiles.symlinks),
                ("root_symlinks", &runfiles.root_symlinks),
            ] {
                admit(
                    &mut self.links,
                    root,
                    MAX_NODES - self.empty_names.len(),
                    &mut self.work,
                    |entry| {
                        if matches!(&entry.artifact, AnalysisArtifact::WorkspaceStatus(_)) {
                            return Err(AuxiliaryReason::WorkspaceStatus);
                        }
                        let key = entry.occurrence_key();
                        if !occurrences.contains_key(&key) {
                            if occurrences.len() == MAX_OCCURRENCES {
                                return Err(AuxiliaryReason::Occurrences);
                            }
                            occurrences.insert(key, ());
                        }
                        Ok(())
                    },
                )
                .map_err(|reason| (view, field, reason))?;
            }
            admit(
                &mut self.empty_names,
                &runfiles.empty_filenames,
                MAX_NODES - self.links.len(),
                &mut self.work,
                |_| Ok(()),
            )
            .map_err(|reason| (view, "empty_filenames", reason))?;
        }
        Ok(())
    }

    pub(super) fn symlink_id(
        &self,
        root: &Depset<RunfilesSymlink>,
    ) -> Result<u32, GraphReceiptError> {
        node_id(&self.links, root)
    }

    pub(super) fn empty_name_id(&self, root: &Depset<String>) -> Result<u32, GraphReceiptError> {
        node_id(&self.empty_names, root)
    }

    pub(super) fn write_definitions(
        &self,
        writer: &mut GraphReceiptWriter,
        configurations: &mut ReceiptConfigurations,
    ) -> Result<(), GraphReceiptError> {
        write_nodes(writer, 2, &self.links, |value, entry| {
            let ordinal = self
                .occurrences
                .get_index_of(&entry.occurrence_key())
                .ok_or(GraphReceiptError::Unsupported(
                    "missing admitted runfiles symlink occurrence",
                ))?;
            value.record(1, |row| {
                row.field(1, |value| value.u32(ordinal as u32))?;
                row.field(2, |value| value.text(entry.path.as_str()))?;
                row.field(3, |value| {
                    write_artifact(value, &entry.artifact, configurations)
                })
            })
        })?;
        write_nodes(writer, 3, &self.empty_names, |value, name| value.text(name))
    }
}

// BFS keeps temporary stack storage independent of the retained DAG depth.
fn admit<T>(
    nodes: &mut Nodes<T>,
    root: &Depset<T>,
    max_nodes: usize,
    work: &mut usize,
    mut accept_leaf: impl FnMut(&T) -> Result<(), AuxiliaryReason>,
) -> Result<(), AuxiliaryReason> {
    fn register<T>(
        nodes: &mut Nodes<T>,
        root: &Depset<T>,
        max_nodes: usize,
    ) -> Result<(), AuxiliaryReason> {
        let key = root.node_key();
        if nodes.contains_key(&key) {
            return Ok(());
        }
        if nodes.len() == max_nodes {
            return Err(AuxiliaryReason::Nodes);
        }
        nodes.insert(key, root.clone());
        Ok(())
    }
    let mut index = nodes.len();
    register(nodes, root, max_nodes)?;
    while let Some((_, node)) = nodes.get_index(index) {
        let node: Depset<T> = node.clone();
        let children = node.successors();
        let Some(remaining) = work.checked_sub(1 + children.len()) else {
            *work = 0;
            return Err(AuxiliaryReason::Work);
        };
        *work = remaining;
        for child in children {
            match child {
                DepsetSuccessor::Direct(leaf) => accept_leaf(leaf)?,
                DepsetSuccessor::Transitive(child) => register(nodes, &child, max_nodes)?,
            }
        }
        index += 1;
    }
    Ok(())
}

fn node_id<T>(nodes: &Nodes<T>, node: &Depset<T>) -> Result<u32, GraphReceiptError> {
    nodes
        .get_index_of(&node.node_key())
        .map(|id| id as u32)
        .ok_or(GraphReceiptError::Unsupported(
            "missing admitted auxiliary runfiles node",
        ))
}

fn write_nodes<T>(
    writer: &mut GraphReceiptWriter,
    tag: u16,
    nodes: &Nodes<T>,
    mut write_leaf: impl FnMut(GraphReceiptValue<'_>, &T) -> Written,
) -> Result<(), GraphReceiptError> {
    for (id, (_, node)) in nodes.iter().enumerate() {
        let successors = node.successors();
        writer.record(tag, |row| {
            row.field(1, |value| value.u32(id as u32))?;
            row.field(2, |value| {
                value.u32(match node.order() {
                    DepsetOrder::Default => 1,
                    DepsetOrder::Postorder => 2,
                    DepsetOrder::Preorder => 3,
                    DepsetOrder::Topological => 4,
                })
            })?;
            row.field(3, |value| {
                value.sequence(successors.len(), |items| {
                    for successor in successors {
                        items.item(|value| match successor {
                            DepsetSuccessor::Direct(leaf) => {
                                value.record(1, |row| row.field(1, |value| write_leaf(value, leaf)))
                            }
                            DepsetSuccessor::Transitive(child) => value.record(2, |row| {
                                row.field(1, |value| value.u32(node_id(nodes, &child)?))
                            }),
                        })?;
                    }
                    Ok(())
                })
            })?;
            let depth = u32::try_from(node.depth())
                .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Depth))?;
            row.field(4, |value| value.u32(depth))
        })?;
    }
    Ok(())
}

#[test]
fn auxiliary_runfiles_digest_distinguishes_shared_symlink_occurrence() {
    use slug_build_api_v2::RunfilesConflictPolicy;
    use slug_identity_v2::CanonicalLabel;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    let digest = |share| {
        let target = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:input").unwrap());
        let link = RunfilesSymlink::new("file", target.clone());
        let root_link = if share {
            link.clone()
        } else {
            RunfilesSymlink::new("file", target)
        };
        let runfiles = RetainedRunfiles::from_parts(
            Vec::new(),
            Vec::new(),
            vec![link],
            Vec::new(),
            vec![root_link],
            Vec::new(),
            RunfilesConflictPolicy::Warn,
        )
        .unwrap();
        let mut auxiliary = RunfilesAuxiliary::new().unwrap();
        assert!(auxiliary.admit([("default_runfiles", &runfiles)]).is_ok());
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "auxiliary_test",
            GraphReceiptLimits::new(16, 128, 4096, 16),
        )
        .unwrap();
        auxiliary
            .write_definitions(&mut writer, &mut ReceiptConfigurations::default())
            .unwrap();
        writer.finish().unwrap().sha256
    };
    assert_eq!(digest(true), digest(true));
    assert_ne!(digest(true), digest(false));
}

#[test]
fn auxiliary_refusal_reports_the_first_field_and_rolls_back_nodes() {
    let mut auxiliary = RunfilesAuxiliary::new().unwrap();
    let admitted = RetainedRunfiles::empty();
    auxiliary.admit([("default_runfiles", &admitted)]).unwrap();
    let checkpoint = auxiliary.checkpoint();
    let candidate = RetainedRunfiles {
        symlinks: Depset::empty(),
        root_symlinks: Depset::empty(),
        empty_filenames: Depset::empty(),
        ..admitted.clone()
    };
    // The new symlink roots fit, but the subsequent name root would spend
    // one more unit. Old roots remain readable even after the work refusal.
    auxiliary.work = 2;
    assert_eq!(
        auxiliary.admit([("support", &candidate)]),
        Err(("support", "empty_filenames", AuxiliaryReason::Work))
    );
    assert_eq!(auxiliary.usage(), [4, 2, 0, 0]);
    auxiliary.rollback(checkpoint);
    assert_eq!(auxiliary.usage(), [2, 1, 0, 0]);
    auxiliary.admit([("default_runfiles", &admitted)]).unwrap();
}
