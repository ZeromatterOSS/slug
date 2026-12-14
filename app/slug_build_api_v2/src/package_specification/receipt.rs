//! Bounded by-value receipt for PackageSpecificationInfo.
//! Native publication Eq compares expanded ordered depset structure. It
//! ignores both depset backing aliases and package-group Arc aliases.

use std::io::Write as _;
use std::mem::size_of;
use std::sync::Arc;

use slug_identity_v2::PackageIdentifier;
use starlark_map::small_set::SmallSet;

use super::PackageGroupContents;
use super::PackageSpecificationInfo;
use crate::Depset;
use crate::DepsetOrder;
use crate::DepsetSuccessor;

/// Maximum size of an encoded package specification.
pub const MAX_BODY_BYTES: usize = 4 << 10;
/// Cumulative work allowance for an enclosing receipt.
pub const WORK_BYTES: usize = 64 << 10;
const MAX_EXACT_PACKAGES: usize = 128;
const MAX_DEPTH: usize = 16;
/// Total temporary storage for one encode, including the caller's body buffer.
pub const SCRATCH_BYTES: usize = MAX_BODY_BYTES
    + size_of::<[Option<&PackageIdentifier>; MAX_EXACT_PACKAGES]>()
    + size_of::<[Option<GroupFrame>; MAX_DEPTH]>();

type PackageGroups = Depset<Arc<PackageGroupContents>>;

struct GroupFrame {
    groups: PackageGroups,
    next: usize,
}

/// Encode the complete value in caller-owned storage, debiting work as it is spent.
/// Only a returned slice represents a complete receipt.
pub fn encode<'a>(
    info: &PackageSpecificationInfo,
    bytes: &'a mut [u8; MAX_BODY_BYTES],
    work: &mut usize,
) -> Option<&'a [u8]> {
    let mut output = PackageOutput {
        cursor: bytes,
        work,
    };
    write_depset(&mut output, info.groups())?;
    let used = MAX_BODY_BYTES - output.cursor.len();
    Some(&bytes[..used])
}

struct PackageOutput<'body, 'work> {
    cursor: &'body mut [u8],
    work: &'work mut usize,
}

impl PackageOutput<'_, '_> {
    fn remaining(&self) -> usize {
        self.cursor.len().min(*self.work)
    }

    fn write(&mut self, bytes: &[u8]) -> Option<()> {
        if bytes.len() > self.remaining() {
            return None;
        }
        *self.work -= bytes.len();
        self.cursor.write_all(bytes).ok()
    }

    fn count(&mut self, count: usize) -> Option<()> {
        self.write(&u32::try_from(count).ok()?.to_be_bytes())
    }
}

// Preorder shape. Every node repeats its order, depth and successor count.
// Transitive edges carry the complete child body, even on shared backing.
fn write_depset(output: &mut PackageOutput<'_, '_>, groups: &PackageGroups) -> Option<()> {
    let mut stack: [Option<GroupFrame>; MAX_DEPTH] = [const { None }; MAX_DEPTH];
    let mut top = 0;
    write_group_header(output, groups)?;
    stack[0] = Some(GroupFrame {
        groups: groups.clone(),
        next: 0,
    });
    while let Some(frame) = &mut stack[top] {
        // The native successor cursor uses direct indexed storage for nth.
        match frame.groups.successors().nth(frame.next) {
            Some(DepsetSuccessor::Direct(group)) => {
                frame.next += 1;
                output.write(&[1])?;
                let flags = u8::from(group.positive_all()) | (u8::from(group.has_private()) << 1);
                output.write(&[flags])?;
                write_exact(output, group.exact_positive())?;
                write_packages(output, group.subtree_positive().iter())?;
                write_exact(output, group.exact_negative())?;
                write_packages(output, group.subtree_negative().iter())?;
            }
            Some(DepsetSuccessor::Transitive(child)) => {
                frame.next += 1;
                top += 1;
                let slot = stack.get_mut(top)?;
                output.write(&[2])?;
                write_group_header(output, &child)?;
                *slot = Some(GroupFrame {
                    groups: child,
                    next: 0,
                });
            }
            None => {
                stack[top] = None;
                let Some(parent) = top.checked_sub(1) else {
                    break;
                };
                top = parent;
            }
        }
    }
    Some(())
}

fn write_group_header(output: &mut PackageOutput<'_, '_>, groups: &PackageGroups) -> Option<()> {
    let order = match groups.order() {
        DepsetOrder::Default => 1,
        DepsetOrder::Postorder => 2,
        DepsetOrder::Preorder => 3,
        DepsetOrder::Topological => 4,
    };
    output.write(&[order])?;
    output.count(groups.depth())?;
    output.count(groups.successors().len())
}

fn write_exact(
    output: &mut PackageOutput<'_, '_>,
    packages: &SmallSet<PackageIdentifier>,
) -> Option<()> {
    if packages.is_empty() {
        return output.count(0);
    }
    let mut sorted = [None; MAX_EXACT_PACKAGES];
    let sorted = sorted.get_mut(..packages.len())?;
    *output.work = output.work.checked_sub(sorted.len())?;
    let framing = size_of::<u32>() * (1 + 2 * sorted.len());
    let max_key_bytes = output.remaining().checked_sub(framing)?;
    let mut key_bytes = 0usize;
    for (slot, package) in sorted.iter_mut().zip(packages.iter()) {
        let (repo, path) = package_key(package);
        key_bytes = key_bytes.checked_add(repo.len())?.checked_add(path.len())?;
        if key_bytes > max_key_bytes {
            return None;
        }
        *slot = Some(package);
    }
    order_exact_packages(sorted, key_bytes, output.work)?;
    write_packages(
        output,
        sorted
            .iter()
            .map(|package| package.expect("filled exact package slot")),
    )
}

// Exact sets compare without regard to insertion order. Quote the entire sort
// before reading comparisons so equivalent orders also spend the same budget.
// Each binary search takes at most this many comparisons. A comparison can
// read at most the search key's byte length from each operand.
fn order_exact_packages(
    packages: &mut [Option<&PackageIdentifier>],
    key_bytes: usize,
    work: &mut usize,
) -> Option<()> {
    let count = packages.len();
    if count < 2 {
        return Some(());
    }
    let search_steps = ((count - 1).ilog2() + 1) as usize;
    let compare_work = search_steps * (count + 2 * key_bytes);
    let move_work = count * (count - 1) / 2 + count - 1;
    *work = work.checked_sub(compare_work + move_work)?;
    for index in 1..count {
        let package = packages[index].expect("filled exact package slot");
        let key = package_key(package);
        let mut start = 0;
        let mut end = index;
        while start < end {
            let middle = start + (end - start) / 2;
            let candidate = packages[middle].expect("sorted exact package slot");
            if package_key(candidate) < key {
                start = middle + 1;
            } else {
                end = middle;
            }
        }
        packages.copy_within(start..index, start + 1);
        packages[start] = Some(package);
    }
    Some(())
}

fn write_packages<'a>(
    output: &mut PackageOutput<'_, '_>,
    packages: impl ExactSizeIterator<Item = &'a PackageIdentifier>,
) -> Option<()> {
    output.count(packages.len())?;
    for package in packages {
        let (repo, path) = package_key(package);
        for text in [repo, path] {
            output.count(text.len())?;
            output.write(text.as_bytes())?;
        }
    }
    Some(())
}

fn package_key(package: &PackageIdentifier) -> (&str, &str) {
    (package.repo().as_str(), package.package().as_str())
}

#[cfg(test)]
mod tests {
    use slug_identity_v2::CanonicalLabel;

    use super::super::PackageGroupContentsInput;
    use super::*;

    fn package(label: &str) -> PackageIdentifier {
        CanonicalLabel::parse(label).unwrap().package().clone()
    }

    fn spec(
        contents: Arc<PackageGroupContents>,
        includes: Vec<PackageSpecificationInfo>,
    ) -> PackageSpecificationInfo {
        PackageSpecificationInfo::new(contents, includes).unwrap()
    }

    fn contents(name: &str) -> Arc<PackageGroupContents> {
        Arc::new(PackageGroupContents::new(PackageGroupContentsInput {
            exact_positive: [package(name)].into_iter().collect(),
            ..Default::default()
        }))
    }

    fn payload(info: &PackageSpecificationInfo) -> Vec<u8> {
        let mut bytes = [0; MAX_BODY_BYTES];
        let mut work = WORK_BYTES;
        encode(info, &mut bytes, &mut work).unwrap().to_vec()
    }

    fn transitive(
        groups: &Depset<Arc<PackageGroupContents>>,
    ) -> impl Iterator<Item = Depset<Arc<PackageGroupContents>>> + '_ {
        groups.successors().filter_map(|successor| match successor {
            DepsetSuccessor::Direct(_) => None,
            DepsetSuccessor::Transitive(child) => Some(child),
        })
    }

    #[test]
    fn publication_equal_alias_partitions_have_identical_package_payloads() {
        // A singleton transitive leaf would be inlined by the native builder.
        let non_singleton = |body| spec(body, vec![spec(contents("@@repo//anchor:file"), vec![])]);
        let graph = |shared_nodes, shared_groups| {
            let leaf = contents("@@repo//shared:file");
            let left_leaf = non_singleton(leaf.clone());
            let right_leaf = if shared_nodes {
                left_leaf.clone()
            } else {
                let body = if shared_groups {
                    leaf
                } else {
                    contents("@@repo//shared:file")
                };
                non_singleton(body)
            };
            let left = spec(contents("@@//left:file"), vec![left_leaf]);
            let right = spec(contents("@@//right:file"), vec![right_leaf]);
            spec(contents("@@//root:file"), vec![left, right])
        };
        let shared = graph(true, true);
        let split = graph(false, false);
        let split_nodes = graph(false, true);
        let leaves = |root: &PackageSpecificationInfo| {
            transitive(root.groups())
                .map(|branch| transitive(&branch).next().unwrap())
                .collect::<Vec<_>>()
        };
        let shared_leaves = leaves(&shared);
        let split_leaves = leaves(&split);
        let split_nodes_leaves = leaves(&split_nodes);
        assert!(shared_leaves[0].shares_node_with(&shared_leaves[1]));
        assert!(!split_leaves[0].shares_node_with(&split_leaves[1]));
        assert!(!split_nodes_leaves[0].shares_node_with(&split_nodes_leaves[1]));
        assert_eq!(shared, split);
        assert_eq!(shared, split_nodes);
        assert_eq!(payload(&shared), payload(&split));
        assert_eq!(payload(&shared), payload(&split_nodes));
        let swapped = {
            let leaf = non_singleton(contents("@@repo//shared:file"));
            let right = spec(contents("@@//right:file"), vec![leaf.clone()]);
            let left = spec(contents("@@//left:file"), vec![leaf]);
            spec(contents("@@//root:file"), vec![right, left])
        };
        assert_ne!(shared, swapped);
        assert_ne!(payload(&shared), payload(&swapped));
    }

    #[test]
    fn package_graph_stays_within_fixed_stack() {
        let chain = |levels| {
            let first = spec(
                contents("@@repo//leaf:file"),
                vec![spec(contents("@@repo//anchor:file"), vec![])],
            );
            (1..levels).fold(first, |child, _| {
                spec(contents("@@repo//branch:file"), vec![child])
            })
        };
        let accepted = |levels| {
            let mut work = WORK_BYTES;
            encode(&chain(levels), &mut [0; MAX_BODY_BYTES], &mut work).is_some()
        };
        assert!(accepted(MAX_DEPTH));
        assert!(!accepted(MAX_DEPTH + 1));
    }

    #[test]
    fn oversized_exact_set_pays_the_same_preflight_in_either_order() {
        let refuse = |keys: [PackageIdentifier; 2]| {
            let mut scratch = [0; 23]; // Two package headers leave three label bytes.
            let mut work = WORK_BYTES;
            let mut output = PackageOutput {
                cursor: &mut scratch,
                work: &mut work,
            };
            assert!(write_exact(&mut output, &keys.into_iter().collect()).is_none());
            WORK_BYTES - work
        };
        let left = package("@@//one:file");
        let right = package("@@repo//two:file");
        assert_eq!(refuse([left.clone(), right.clone()]), 2);
        assert_eq!(refuse([right, left]), 2);
    }

    #[test]
    fn package_pattern_payload_matches_set_and_subtree_equality() {
        let build = |swap_exact, swap_subtree, private| {
            let mut exact = [package("@@//one:file"), package("@@repo//two:file")];
            let mut subtree = [package("@@//three:file"), package("@@repo//four:file")];
            if swap_exact {
                exact.reverse();
            }
            if swap_subtree {
                subtree.reverse();
            }
            spec(
                Arc::new(PackageGroupContents::new(PackageGroupContentsInput {
                    exact_positive: exact.iter().cloned().collect(),
                    subtree_positive: subtree.to_vec().into(),
                    positive_all: true,
                    exact_negative: exact.into_iter().collect(),
                    subtree_negative: subtree.to_vec().into(),
                    has_private: private,
                })),
                vec![],
            )
        };
        let known = build(false, false, false);
        let reordered_exact = build(true, false, false);
        assert_eq!(known, reordered_exact);
        assert_eq!(payload(&known), payload(&reordered_exact));
        assert_ne!(payload(&known), payload(&build(false, true, false)));
        assert_ne!(payload(&known), payload(&build(false, false, true)));
        let bytes = payload(&known);
        let mut scratch = [0; MAX_BODY_BYTES];
        let mut ample = WORK_BYTES;
        assert_eq!(encode(&known, &mut scratch, &mut ample), Some(&bytes[..]));
        let paid = WORK_BYTES - ample;
        assert!(paid > bytes.len() + 4); // Body bytes, then four exact preflight entries.
        for info in [&known, &reordered_exact] {
            let mut exact = paid;
            let mut short = paid - 1;
            assert_eq!(encode(info, &mut scratch, &mut exact), Some(&bytes[..]));
            assert_eq!(exact, 0);
            assert!(encode(info, &mut scratch, &mut short).is_none());
        }
    }
}
