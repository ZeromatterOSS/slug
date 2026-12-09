//! Failure-only census over borrowed, sealed regional import guards.
use std::fmt;
use std::hash::Hash;
use std::mem::size_of;
use std::sync::Arc;

use super::EDGE_LIMIT;
use super::NODE_LIMIT;
use super::PublishedEdge;
use super::PublishedNode;
use super::PublishedNodeId;
use super::PublishedValueArena;
use super::PublishedValueError;

const ROOT_LIMIT: usize = 1_024;
const ARENA_LIMIT: usize = 4_096;
const TABLE_SLOTS: usize = 2 * ARENA_LIMIT;
const WORK_LIMIT: usize = 262_144;
const _: () = assert!(
    TABLE_SLOTS * (2 * size_of::<Option<(usize, ())>>() + size_of::<Option<(u64, &[u64])>>())
        + ARENA_LIMIT * size_of::<&PublishedValueArena>()
        <= 512 * 1024
);

#[derive(Debug, Default, Clone, Eq, PartialEq)]
pub(super) struct RegionalImportCensus {
    roots: usize,
    arenas: usize,
    direct_imports: usize,
    authority_pins: usize,
    files: usize,
    depsets: usize,
    providers: usize,
    native: usize,
    other: usize,
    original_slots: usize,
    successor_words: usize,
    shared_words: usize,
    equal_words: usize,
    incomplete: bool,
}

impl fmt::Display for RegionalImportCensus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "words(all/shared/equal)={}/{}/{}{} roots/arenas/imports/pins={}/{}/{}/{} rows(f/d/p/n/o)={}/{}/{}/{}/{} slots={}",
            self.successor_words,
            self.shared_words,
            self.equal_words,
            if self.incomplete { " incomplete" } else { "" },
            self.roots,
            self.arenas,
            self.direct_imports,
            self.authority_pins,
            self.files,
            self.depsets,
            self.providers,
            self.native,
            self.other,
            self.original_slots,
        )
    }
}

// Each table reserves exactly TABLE_SLOTS slots at entry. Together with
// ARENA_LIMIT borrowed stack entries, the scratch forecast is under 512 KiB
// on 64-bit hosts. Nothing grows, clones a guard, or copies a word stream.
struct Walk<'a> {
    pending: Vec<&'a PublishedValueArena>,
    arenas: Index<usize, ()>,
    word_storage: Index<usize, ()>,
    word_contents: Index<u64, &'a [u64]>,
    work: usize,
}

struct Index<K, V>(Vec<Option<(K, V)>>);

fn spend(work: &mut usize, visits: usize) -> Option<()> {
    *work = work.checked_sub(visits)?;
    Some(())
}

impl<K: Copy + Eq + Hash, V: Copy> Index<K, V> {
    fn new(count: usize) -> Option<Self> {
        let mut slots = Vec::new();
        slots.try_reserve_exact(count).ok()?;
        slots.resize(count, None);
        Some(Self(slots))
    }

    fn offer(&mut self, key: K, value: V, work: &mut usize) -> Option<Option<V>> {
        spend(work, 1)?;
        let start = fxhash::hash64(&key) as usize;
        let count = self.0.len();
        for offset in 0..count {
            spend(work, 1)?;
            let slot = &mut self.0[start.wrapping_add(offset) % count];
            match *slot {
                Some((prior, value)) if prior == key => return Some(Some(value)),
                None => {
                    *slot = Some((key, value));
                    return Some(None);
                }
                _ => {}
            }
        }
        None
    }
}

impl<'a> Walk<'a> {
    fn new() -> Option<Self> {
        let mut pending = Vec::new();
        pending.try_reserve_exact(ARENA_LIMIT).ok()?;
        Some(Self {
            pending,
            arenas: Index::new(TABLE_SLOTS)?,
            word_storage: Index::new(TABLE_SLOTS)?,
            word_contents: Index::new(TABLE_SLOTS)?,
            work: WORK_LIMIT,
        })
    }

    fn schedule(&mut self, arena: &'a PublishedValueArena, scheduled: &mut usize) -> Option<()> {
        let key = Arc::as_ptr(&arena.0) as usize;
        if self.arenas.offer(key, (), &mut self.work)?.is_none() {
            if *scheduled == ARENA_LIMIT {
                return None;
            }
            *scheduled += 1;
            self.pending.push(arena);
        }
        Some(())
    }

    fn words(&mut self, words: &'a [u64], out: &mut RegionalImportCensus) -> Option<()> {
        if words.is_empty() {
            return Some(());
        }
        out.successor_words += words.len();
        let address = words.as_ptr() as usize;
        if self
            .word_storage
            .offer(address, (), &mut self.work)?
            .is_some()
        {
            out.shared_words += words.len();
            return Some(());
        }
        spend(&mut self.work, 1 + words.len())?;
        let fingerprint = fxhash::hash64(words);
        if let Some(prior) = self
            .word_contents
            .offer(fingerprint, words, &mut self.work)?
        {
            spend(&mut self.work, words.len())?;
            if prior == words {
                out.equal_words += words.len();
            } else {
                // A collision cannot authenticate storage. Later matches
                // against this distinct stream will be conservatively missed.
                out.incomplete = true;
            }
        }
        Some(())
    }

    fn observe(
        &mut self,
        roots: impl Iterator<Item = &'a PublishedValueArena>,
        out: &mut RegionalImportCensus,
    ) -> Option<()> {
        let mut scheduled = 0;
        for root in roots.take(ROOT_LIMIT + 1) {
            if out.roots == ROOT_LIMIT {
                out.incomplete = true;
                break;
            }
            out.roots += 1;
            self.schedule(root, &mut scheduled)?;
        }
        while let Some(arena) = self.pending.pop() {
            let rows = arena.local_nodes();
            spend(&mut self.work, 1 + rows.len() + arena.imports().len())?;
            out.arenas += 1;
            out.direct_imports += arena.imports().len();
            out.authority_pins +=
                usize::from(!arena.owners().is_empty() || !arena.sources().is_empty());
            out.original_slots += arena.0.original_slots.record_count();
            for (_, row) in rows {
                match row {
                    PublishedNode::SourceArtifact(_) | PublishedNode::FileTarget(_) => {
                        out.files += 1
                    }
                    PublishedNode::Native(atom)
                        if matches!(atom.value().kind(), crate::AnalysisValueKind::Artifact(_)) =>
                    {
                        out.files += 1
                    }
                    PublishedNode::Depset(_) => out.depsets += 1,
                    PublishedNode::Provider(_) => out.providers += 1,
                    PublishedNode::Native(_) => out.native += 1,
                    _ => out.other += 1,
                }
            }
            self.words(arena.0.depset_inputs.as_ref(), out)?;
            for child in arena.imports() {
                self.schedule(child, &mut scheduled)?;
            }
        }
        Some(())
    }
}

pub(super) fn census<'a>(
    roots: impl Iterator<Item = &'a PublishedValueArena>,
) -> RegionalImportCensus {
    let mut out = RegionalImportCensus::default();
    if Walk::new()
        .and_then(|mut walk| walk.observe(roots, &mut out))
        .is_none()
    {
        out.incomplete = true;
    }
    out
}

const SELECTED_ROW_LIMIT: usize = NODE_LIMIT;
const SELECTED_SPAN_ROWS: usize = 4 * NODE_LIMIT;
const SELECTED_SPAN_WORDS: usize = SELECTED_SPAN_ROWS.div_ceil(u64::BITS as usize);
const SELECTED_WORK_LIMIT: usize = 2 * EDGE_LIMIT;
const _: () = assert!(
    SELECTED_SPAN_WORDS * size_of::<u64>()
        + TABLE_SLOTS * size_of::<Option<(usize, usize)>>()
        + SELECTED_ROW_LIMIT * size_of::<(&PublishedValueArena, PublishedNodeId)>()
        <= 1_280 * 1024
);

#[derive(Default)]
struct SelectedCensus {
    rows: usize,
    arenas: usize,
    edges: usize,
    declared_rows: usize,
    declared_arenas: usize,
    declared_incomplete: bool,
    incomplete: bool,
}

impl fmt::Display for SelectedCensus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "deep-rows={}/{}{} arenas={}/{}{} edges={}{}",
            self.rows,
            self.declared_rows,
            if self.declared_incomplete { "+" } else { "" },
            self.arenas,
            self.declared_arenas,
            if self.declared_incomplete { "+" } else { "" },
            self.edges,
            if self.incomplete { " incomplete" } else { "" },
        )
    }
}

pub(super) fn selected_census(
    arena: &PublishedValueArena,
    node: PublishedNodeId,
) -> impl fmt::Display {
    let declared = census(std::iter::once(arena));
    let mut out = SelectedCensus {
        declared_rows: declared.files
            + declared.depsets
            + declared.providers
            + declared.native
            + declared.other,
        declared_arenas: declared.arenas,
        declared_incomplete: declared.incomplete,
        ..Default::default()
    };
    if observe_selected(arena, node, &mut out).is_none() {
        out.incomplete = true;
    }
    out
}

fn observe_selected<'a>(
    arena: &'a PublishedValueArena,
    node: PublishedNodeId,
    out: &mut SelectedCensus,
) -> Option<()> {
    // Fixed scratch owns only borrowed arena references and numeric keys.
    let mut pending = Vec::new();
    pending.try_reserve_exact(SELECTED_ROW_LIMIT).ok()?;
    let mut arena_offsets = Index::new(TABLE_SLOTS)?;
    let mut seen_rows = Vec::new();
    seen_rows.try_reserve_exact(SELECTED_SPAN_WORDS).ok()?;
    seen_rows.resize(SELECTED_SPAN_WORDS, 0);
    let mut work = SELECTED_WORK_LIMIT;
    let mut scheduled = 0;
    let mut next_offset = 0usize;
    let mut enqueue = |arena: &'a PublishedValueArena,
                       node: PublishedNodeId,
                       pending: &mut Vec<_>,
                       work: &mut usize,
                       selected_arenas: &mut usize| {
        let len = arena.0.rows.len();
        if node.index() >= len {
            return None;
        }
        let address = Arc::as_ptr(&arena.0) as usize;
        // Unique guard allocations occupy disjoint dense bit spans.
        let offset = match arena_offsets.offer(address, next_offset, work)? {
            Some(offset) => offset,
            None => {
                if *selected_arenas == ARENA_LIMIT {
                    return None;
                }
                let offset = next_offset;
                next_offset = offset
                    .checked_add(len)
                    .filter(|end| *end <= SELECTED_SPAN_ROWS)?;
                *selected_arenas += 1;
                offset
            }
        };
        if mark_coordinate(&mut seen_rows, offset + node.index())? {
            if scheduled == SELECTED_ROW_LIMIT {
                return None;
            }
            scheduled += 1;
            pending.push((arena, node));
        }
        Some(())
    };
    enqueue(arena, node, &mut pending, &mut work, &mut out.arenas)?;
    while let Some((arena, node)) = pending.pop() {
        spend(&mut work, 1)?;
        out.rows += 1;
        let incomplete = || PublishedValueError::Limit("selected import census");
        arena
            .0
            .visit_storage_edges(node, |edge| {
                spend(&mut work, 1).ok_or_else(incomplete)?;
                out.edges += 1;
                let (arena, node) = match edge {
                    PublishedEdge::Local(node) => (arena, node),
                    PublishedEdge::Imported {
                        arena: import,
                        node,
                    } => (
                        arena.imports().get(import.index()).ok_or_else(incomplete)?,
                        node,
                    ),
                };
                enqueue(arena, node, &mut pending, &mut work, &mut out.arenas)
                    .ok_or_else(incomplete)
            })
            .ok()?;
    }
    Some(())
}

const LOCAL_FRONTIER_WORK_LIMIT: usize = 65_536;
const LOCAL_FRONTIER_ROW_LIMIT: usize = 16_384;
const LOCAL_FRONTIER_WORDS: usize = NODE_LIMIT.div_ceil(u64::BITS as usize);
const _: () = assert!(
    2 * LOCAL_FRONTIER_WORDS * size_of::<u64>()
        + LOCAL_FRONTIER_ROW_LIMIT * size_of::<PublishedNodeId>()
        + size_of::<Vec<PublishedNodeId>>()
        <= 96 * 1024
);

#[derive(Default)]
struct LocalFrontier {
    selected_rows: usize,
    total_rows: usize,
    selected_imports: usize,
    total_imports: usize,
    original_slots: usize,
    provider_rows: usize,
    depset_rows: usize,
    native_rows: usize,
    incomplete: bool,
}

impl fmt::Display for LocalFrontier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "selected-local-rows={}/{} direct-import-slots={}/{} original-slots={} provider/depset/native={}/{}/{}{}",
            self.selected_rows,
            self.total_rows,
            self.selected_imports,
            self.total_imports,
            self.original_slots,
            self.provider_rows,
            self.depset_rows,
            self.native_rows,
            if self.incomplete { " incomplete" } else { "" },
        )
    }
}

/// Describes guard-local storage edges only. This does not certify that any
/// unvisited row, import, or original binding can be dropped.
pub(super) fn selected_local_frontier(
    arena: &PublishedValueArena,
    node: PublishedNodeId,
) -> impl fmt::Display {
    let mut out = LocalFrontier {
        total_rows: arena.0.rows.len(),
        total_imports: arena.imports().len(),
        ..Default::default()
    };
    if observe_local_frontier(arena, node, &mut out).is_none() {
        out.incomplete = true;
    }
    out
}

fn mark_coordinate(bits: &mut [u64], index: usize) -> Option<bool> {
    let bit = 1u64 << (index % u64::BITS as usize);
    let word = bits.get_mut(index / u64::BITS as usize)?;
    let fresh = *word & bit == 0;
    *word |= bit;
    Some(fresh)
}

fn observe_local_frontier(
    arena: &PublishedValueArena,
    root: PublishedNodeId,
    out: &mut LocalFrontier,
) -> Option<()> {
    let capacity = out.total_rows.min(LOCAL_FRONTIER_ROW_LIMIT);
    let mut pending = Vec::new();
    pending.try_reserve_exact(capacity).ok()?;
    let mut rows = [0; LOCAL_FRONTIER_WORDS];
    let mut imports = [0; LOCAL_FRONTIER_WORDS];
    let mut scheduled = 0;
    let total_rows = out.total_rows;
    let enqueue =
        |node: PublishedNodeId, pending: &mut Vec<_>, rows: &mut [u64], scheduled: &mut usize| {
            if node.index() >= total_rows {
                return None;
            }
            if mark_coordinate(rows, node.index())? {
                if *scheduled == capacity {
                    return None;
                }
                *scheduled += 1;
                pending.push(node);
            }
            Some(())
        };
    enqueue(root, &mut pending, &mut rows, &mut scheduled)?;
    let mut work = LOCAL_FRONTIER_WORK_LIMIT;
    let incomplete = || PublishedValueError::Limit("selected local frontier census");
    while let Some(node) = pending.pop() {
        spend(&mut work, 1)?;
        out.selected_rows += 1;
        out.original_slots += usize::from(arena.original_slot(node).is_some());
        match arena.node(node).ok()? {
            PublishedNode::Provider(_) => out.provider_rows += 1,
            PublishedNode::Depset(_) => out.depset_rows += 1,
            PublishedNode::Native(_) => out.native_rows += 1,
            _ => {}
        }
        arena
            .0
            .visit_storage_edges(node, |edge| {
                spend(&mut work, 1).ok_or_else(incomplete)?;
                match edge {
                    PublishedEdge::Local(child) => {
                        enqueue(child, &mut pending, &mut rows, &mut scheduled)
                            .ok_or_else(incomplete)?;
                    }
                    PublishedEdge::Imported { arena: import, .. } => {
                        if import.index() >= out.total_imports {
                            return Err(incomplete());
                        }
                        out.selected_imports += usize::from(
                            mark_coordinate(&mut imports, import.index()).ok_or_else(incomplete)?,
                        );
                    }
                }
                Ok(())
            })
            .ok()?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use std::any::Any;

    use super::super::PublishedOriginalBinding;
    use super::super::PublishedRootSlot;
    use super::super::PublishedValueArenaBuilder;
    use super::*;
    use crate::AnalysisValue;

    #[derive(Debug)]
    struct Originals(Vec<PublishedValueArena>);

    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn root_count(&self) -> usize {
            2
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &self.0
        }
    }

    fn arena(imports: &[PublishedValueArena]) -> PublishedValueArena {
        let mut b = PublishedValueArenaBuilder::new();
        for import in imports {
            b.import(import.clone()).unwrap();
        }
        let row = b.reserve().unwrap();
        let atom = b.native_atom(AnalysisValue::none()).unwrap();
        b.set_node(row, PublishedNode::Native(atom)).unwrap();
        b.set_original_slot(row, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        b.seal(Arc::new(Originals(imports.to_vec()))).unwrap()
    }

    #[test]
    fn census_counts_one_guard_per_exact_allocation_and_reports_root_limit() {
        let child = arena(&[]);
        let parent = arena(std::slice::from_ref(&child));
        let out = census([&parent, &child, &parent].into_iter());
        assert_eq!(
            (out.roots, out.arenas, out.direct_imports, out.native),
            (3, 2, 1, 2)
        );
        assert_eq!(
            out.original_slots,
            parent.0.original_slots.record_count() + child.0.original_slots.record_count()
        );
        assert!(!out.incomplete);

        let capped = census(std::iter::repeat_n(&parent, ROOT_LIMIT + 1));
        assert_eq!((capped.roots, capped.arenas), (ROOT_LIMIT, 2));
        let displayed = capped.to_string();
        assert!(displayed.starts_with("words(all/shared/equal)="));
        assert!(displayed.contains(" incomplete roots/"));
    }

    #[test]
    fn selected_census_counts_repeated_edges_without_visiting_unselected_guards() {
        let imported = arena(&[]);
        let unused = arena(&[]);
        let mut b = PublishedValueArenaBuilder::new();
        let import = b.import(imported.clone()).unwrap();
        b.import(unused.clone()).unwrap();
        let edge = PublishedEdge::Imported {
            arena: import,
            node: PublishedNodeId::new(0).unwrap(),
        };
        let root = b.reserve().unwrap();
        let child = b.reserve().unwrap();
        let unused_row = b.reserve().unwrap();
        let root_edges = b.compact_edges(&[PublishedEdge::Local(child); 2]).unwrap();
        let child_edges = b.compact_edges(&[edge; 2]).unwrap();
        b.set_node(root, PublishedNode::List(root_edges)).unwrap();
        b.set_node(child, PublishedNode::List(child_edges)).unwrap();
        b.set_node(unused_row, PublishedNode::Cell { contents: None })
            .unwrap();
        b.set_original_slot(root, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        b.set_original_slot(child, PublishedRootSlot::new(1).unwrap())
            .unwrap();
        let parent = b.seal(Arc::new(Originals(vec![imported, unused]))).unwrap();
        assert_eq!(
            selected_census(&parent, root).to_string(),
            "deep-rows=3/5 arenas=2/3 edges=4"
        );
        assert_eq!(
            selected_local_frontier(&parent, root).to_string(),
            "selected-local-rows=2/3 direct-import-slots=1/2 original-slots=2 provider/depset/native=0/0/0"
        );
        let missing = PublishedNodeId::new(3).unwrap();
        assert!(
            selected_census(&parent, missing)
                .to_string()
                .ends_with(" incomplete")
        );
        assert!(
            selected_local_frontier(&parent, missing)
                .to_string()
                .ends_with(" incomplete")
        );
    }

    #[test]
    fn census_distinguishes_equal_independent_words_from_shared_storage() {
        let first = Box::new([1, 2, 3]);
        let equal = Box::new([1, 2, 3]);
        let different = Box::new([1, 2, 4]);
        let mut out = RegionalImportCensus::default();
        let mut walk = Walk::new().unwrap();
        for words in [&first, &equal, &different, &equal] {
            walk.words(words.as_slice(), &mut out).unwrap();
        }
        assert_eq!(
            (out.successor_words, out.shared_words, out.equal_words),
            (12, 3, 3)
        );
        assert!(!out.incomplete);
        walk.work = 0;
        assert!(walk.words(first.as_slice(), &mut out).is_none());
    }
}
