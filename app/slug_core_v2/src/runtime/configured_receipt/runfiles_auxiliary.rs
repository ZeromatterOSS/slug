//! Typed auxiliary runfiles topology for the native DefaultInfo receipt.

use std::hash::Hash;
use std::hash::Hasher;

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
use starlark_map::Equivalent;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::super::ReceiptConfigurations;
use super::super::Written;
use super::super::write_artifact;

// The existing shared provider/definition writer retains its fixed row allowance.
pub(super) const WRITER_AUXILIARY_ROWS: usize = 4_096;
const MAX_OCCURRENCES: usize = 8_192;
const MAX_WORK: usize = 131_072;
const MAX_SCRATCH: usize = 1 << 20;

type Nodes<T> = SmallMap<GuardedNode<T>, ()>;
type Occurrences = SmallMap<usize, ()>;

// A Depset guard already carries the exact store address and root ordinal.
// Reuse it as the indexed key and look up with a borrowed address/ordinal.
struct GuardedNode<T>(Depset<T>);

#[derive(Eq, Hash, PartialEq)]
struct NodeKey((usize, u32));

impl<T> PartialEq for GuardedNode<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0.shares_node_with(&other.0)
    }
}

impl<T> Eq for GuardedNode<T> {}

impl<T> Hash for GuardedNode<T> {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        NodeKey(self.0.node_key()).hash(hasher);
    }
}

impl<T> Equivalent<GuardedNode<T>> for NodeKey {
    fn equivalent(&self, node: &GuardedNode<T>) -> bool {
        self.0 == node.0.node_key()
    }
}

fn registry_storage(nodes: usize) -> Option<usize> {
    Nodes::<RunfilesSymlink>::storage_bytes_for_capacity(nodes)?
        .checked_add(Nodes::<String>::storage_bytes_for_capacity(nodes)?)?
        .checked_add(Occurrences::storage_bytes_for_capacity(MAX_OCCURRENCES)?)
}

fn registry_capacity() -> usize {
    let mut accepted = 0;
    let mut refused = MAX_WORK + 1;
    while accepted + 1 < refused {
        let count = accepted + (refused - accepted) / 2;
        if registry_storage(count).is_some_and(|bytes| bytes <= MAX_SCRATCH) {
            accepted = count;
        } else {
            refused = count;
        }
    }
    accepted
}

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
    occurrences: Occurrences,
    max_nodes: usize,
    work: usize,
}

impl RunfilesAuxiliary {
    pub(super) fn new() -> Result<Self, GraphReceiptError> {
        Self::with_limit(registry_capacity())
    }

    fn with_limit(max_nodes: usize) -> Result<Self, GraphReceiptError> {
        registry_storage(max_nodes)
            .filter(|&bytes| bytes <= MAX_SCRATCH && max_nodes != 0)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self {
            links: SmallMap::with_capacity(max_nodes),
            empty_names: SmallMap::with_capacity(max_nodes),
            occurrences: SmallMap::with_capacity(MAX_OCCURRENCES),
            max_nodes,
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
                    self.max_nodes - self.empty_names.len(),
                    &mut self.work,
                    |entry, work| {
                        if matches!(&entry.artifact, AnalysisArtifact::WorkspaceStatus(_)) {
                            return Err(AuxiliaryReason::WorkspaceStatus);
                        }
                        let key = entry.occurrence_key();
                        if !occurrences.contains_key(&key) {
                            if occurrences.len() == MAX_OCCURRENCES {
                                return Err(AuxiliaryReason::Occurrences);
                            }
                            prepare_append(occurrences, work, AuxiliaryReason::Occurrences)?;
                            occurrences.insert_unique_unchecked(key, ());
                        }
                        Ok(())
                    },
                )
                .map_err(|reason| (view, field, reason))?;
            }
            admit(
                &mut self.empty_names,
                &runfiles.empty_filenames,
                self.max_nodes - self.links.len(),
                &mut self.work,
                |_, _| Ok(()),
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

fn debit_work(work: &mut usize, amount: usize) -> Result<(), AuxiliaryReason> {
    let Some(remaining) = work.checked_sub(amount) else {
        *work = 0;
        return Err(AuxiliaryReason::Work);
    };
    *work = remaining;
    Ok(())
}

fn prepare_append<K, V>(
    map: &mut SmallMap<K, V>,
    work: &mut usize,
    limit: AuxiliaryReason,
) -> Result<(), AuxiliaryReason> {
    // Rollback can leave tombstones. Recover spare index capacity in place
    // before appending, charging the bounded rebuild to the existing work bank.
    map.prepare_reserved_append(|amount| debit_work(work, amount))
        .map_err(|cause| match cause {
            BoundedMapError::Operation(reason) => reason,
            _ => limit,
        })
}

// BFS keeps temporary stack storage independent of the retained DAG depth.
fn admit<T>(
    nodes: &mut Nodes<T>,
    root: &Depset<T>,
    max_nodes: usize,
    work: &mut usize,
    mut accept_leaf: impl FnMut(&T, &mut usize) -> Result<(), AuxiliaryReason>,
) -> Result<(), AuxiliaryReason> {
    fn register<T>(
        nodes: &mut Nodes<T>,
        root: &Depset<T>,
        max_nodes: usize,
        work: &mut usize,
    ) -> Result<(), AuxiliaryReason> {
        if nodes.contains_key(&NodeKey(root.node_key())) {
            return Ok(());
        }
        if nodes.len() == max_nodes {
            return Err(AuxiliaryReason::Nodes);
        }
        prepare_append(nodes, work, AuxiliaryReason::Nodes)?;
        nodes.insert_unique_unchecked(GuardedNode(root.clone()), ());
        Ok(())
    }
    let mut index = nodes.len();
    register(nodes, root, max_nodes, work)?;
    while let Some((GuardedNode(node), ())) = nodes.get_index(index) {
        let node: Depset<T> = node.clone();
        let children = node.successors();
        debit_work(work, 1 + children.len())?;
        for child in children {
            match child {
                DepsetSuccessor::Direct(leaf) => accept_leaf(leaf, work)?,
                DepsetSuccessor::Transitive(child) => register(nodes, &child, max_nodes, work)?,
            }
        }
        index += 1;
    }
    Ok(())
}

fn node_id<T>(nodes: &Nodes<T>, node: &Depset<T>) -> Result<u32, GraphReceiptError> {
    nodes
        .get_index_of(&NodeKey(node.node_key()))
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
    for (id, (GuardedNode(node), ())) in nodes.iter().enumerate() {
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

#[test]
fn auxiliary_compact_registry_preserves_distinct_empty_roots_under_the_scratch_bound() {
    let mut auxiliary = RunfilesAuxiliary::new().unwrap();
    assert!(registry_storage(auxiliary.max_nodes).unwrap() <= MAX_SCRATCH);
    assert!(registry_storage(auxiliary.max_nodes + 1).unwrap() > MAX_SCRATCH);
    let first = RetainedRunfiles::empty();
    auxiliary.admit([("default_runfiles", &first)]).unwrap();
    auxiliary.admit([("data_runfiles", &first)]).unwrap();
    assert_eq!(auxiliary.usage(), [2, 1, 0, MAX_WORK - 3]);

    // The live first denial had 4,096 distinct nodes and no successors.
    // These independent empty stores go past that boundary without coalescing.
    for ordinal in 1..1_367 {
        let distinct = RetainedRunfiles {
            symlinks: Depset::empty(),
            root_symlinks: Depset::empty(),
            empty_filenames: Depset::empty(),
            ..first.clone()
        };
        auxiliary.admit([("default_runfiles", &distinct)]).unwrap();
        assert_eq!(
            auxiliary.symlink_id(&distinct.symlinks).unwrap(),
            ordinal * 2
        );
        assert_eq!(
            auxiliary.symlink_id(&distinct.root_symlinks).unwrap(),
            ordinal * 2 + 1
        );
        assert_eq!(
            auxiliary.empty_name_id(&distinct.empty_filenames).unwrap(),
            ordinal
        );
    }
    assert_eq!(auxiliary.usage(), [2_734, 1_367, 0, MAX_WORK - 4_101]);
    assert_eq!(auxiliary.symlink_id(&first.symlinks).unwrap(), 0);
    assert_eq!(auxiliary.empty_name_id(&first.empty_filenames).unwrap(), 0);

    let mut full = RunfilesAuxiliary::with_limit(3).unwrap();
    full.admit([("default_runfiles", &first)]).unwrap();
    let next = RetainedRunfiles {
        root_symlinks: Depset::empty(),
        ..first.clone()
    };
    assert_eq!(
        full.admit([("default_runfiles", &next)]),
        Err(("default_runfiles", "root_symlinks", AuxiliaryReason::Nodes))
    );
    assert_eq!(full.usage(), [2, 1, 0, MAX_WORK - 3]);
    assert_eq!(full.symlink_id(&first.root_symlinks).unwrap(), 1);
}
