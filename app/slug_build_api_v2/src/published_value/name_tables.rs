//! Intern exact ordered names in one publication draft.
use std::cell::RefCell;
use std::mem::size_of;
use std::num::NonZeroUsize;

use compact_str::CompactString;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::*;

type NameTable = Arc<[CompactString]>;
const RECENT_NAME_TABLES: usize = 16;
type NameIndex = SmallMap<NameTable, NameBody>;

#[derive(Debug, Clone, Copy, Dupe)]
struct NameBody {
    bytes: u32,
    ordered: bool,
}

#[derive(Debug, Clone)]
struct CheckedNames {
    names: NameTable,
    body: NameBody,
}

#[derive(Debug)]
struct RecentNames {
    canonical: CheckedNames,
    source: Option<CheckedNameSource>,
}

#[derive(Debug)]
struct CheckedNameSource {
    names: NameTable,
    bytes: usize,
}

pub(super) struct PreparedRowNames {
    slot: Option<usize>,
    body: NameBody,
    table: PreparedNameTable,
    source_bytes: usize,
}

enum PreparedNameTable {
    Shared(NameTable),
    New(Hashed<NameTable>),
}

impl PreparedRowNames {
    pub(super) fn bytes(&self) -> usize {
        self.body.bytes as usize
    }
}

#[derive(Clone, Copy)]
enum NameUse {
    Field,
    SelectedProvider,
    Constructor,
}

impl NameUse {
    fn check_order(self, ordered: bool) -> Result<(), PublishedValueError> {
        if matches!(self, Self::SelectedProvider) && !ordered {
            return Err(PublishedValueError::Invalid("provider schema order"));
        }
        Ok(())
    }

    fn duplicate_error(self) -> PublishedValueError {
        PublishedValueError::Invalid(match self {
            Self::Constructor => "constructor schema",
            _ => "duplicate field",
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct LocalNameTables {
    entries: NameIndex,
    // The content index keeps every allocation named by this table alive.
    canonical: fxhash::FxHashMap<usize, NameBody>,
    recent: [Option<RecentNames>; RECENT_NAME_TABLES],
    relocated: Option<Box<fxhash::FxHashSet<usize>>>,
    recent_relocated: [Option<NonZeroUsize>; 8],
    pub(super) repeated_records: usize,
    pub(super) rows: Vec<PublishedNodeId>,
}

fn row_names(row: &PublishedNode) -> Option<(&NameTable, NameUse)> {
    let (names, usage) = match row {
        PublishedNode::Struct { names, .. } => (names, NameUse::Field),
        PublishedNode::Provider(provider) if !provider.has_fixed_names() => (
            &provider.names.backing,
            if provider.names.has_selection() {
                NameUse::SelectedProvider
            } else {
                NameUse::Field
            },
        ),
        PublishedNode::Function(function) => (&function.capture_names, NameUse::Field),
        PublishedNode::ProviderConstructor(constructor) => match &constructor.schema {
            PublishedProviderSchema::List(names)
            | PublishedProviderSchema::Documented(names)
            | PublishedProviderSchema::Initialized(names) => (names, NameUse::Constructor),
            PublishedProviderSchema::Schemaless => return None,
        },
        _ => return None,
    };
    (!names.is_empty()).then_some((names, usage))
}

pub(super) fn name_backing(row: &PublishedNode) -> Option<(usize, usize, usize)> {
    row_names(row).map(|(names, _)| {
        // Every owning publication includes this array in its body forecast.
        // Credit its fixed descriptors and leave string bytes fully charged.
        (
            name_address(names),
            names.len(),
            size_of_val(names.as_ref()),
        )
    })
}

fn name_address(names: &NameTable) -> usize {
    Arc::as_ptr(names).cast::<()>() as usize
}

impl PublishedValueArenaBuilder {
    pub(super) fn prepare_row_names(
        &mut self,
        row: &PublishedNode,
        other_bytes: usize,
    ) -> Result<Option<PreparedRowNames>, PublishedValueError> {
        let Some((names, usage)) = row_names(row) else {
            return Ok(None);
        };
        self.prepare_name_table(names, usage, other_bytes).map(Some)
    }

    pub(super) fn commit_row_names(
        &mut self,
        id: PublishedNodeId,
        row: &mut PublishedNode,
        prepared: Option<PreparedRowNames>,
    ) -> Result<(), PublishedValueError> {
        let Some(prepared) = prepared else {
            return Ok(());
        };
        let names = match row {
            PublishedNode::Struct { names, .. } => names,
            PublishedNode::Provider(provider) => &mut provider.names.backing,
            PublishedNode::Function(function) => &mut function.capture_names,
            PublishedNode::ProviderConstructor(constructor) => match &mut constructor.schema {
                PublishedProviderSchema::List(names)
                | PublishedProviderSchema::Documented(names)
                | PublishedProviderSchema::Initialized(names) => names,
                PublishedProviderSchema::Schemaless => unreachable!("prepared schema names"),
            },
            _ => unreachable!("prepared row names"),
        };
        if self.commit_name_table(names, prepared)? {
            self.record_name_row(id)?;
        }
        Ok(())
    }

    pub(super) fn record_relocated_row_names(
        &mut self,
        id: PublishedNodeId,
        row: &PublishedNode,
    ) -> Result<(), PublishedValueError> {
        let Some((names, _)) = row_names(row) else {
            return Ok(());
        };
        // The consuming rewriter leaves ordered name tables untouched. Each
        // address is guarded by an exact row in the relocated storage.
        let address = name_address(names);
        let recent = Some(NonZeroUsize::new(address).expect("guarded name allocation"));
        if !self.failed_budget && self.name_tables.recent_relocated.contains(&recent) {
            self.name_tables.repeated_records += names.len();
            return Ok(());
        }
        self.charge_visit()?;
        if self.name_tables.relocated.is_none() {
            self.producer_scratch().charge_bytes(
                size_of::<fxhash::FxHashSet<usize>>() + size_of::<[Option<NonZeroUsize>; 8]>(),
            )?;
            self.name_tables.relocated = Some(Box::default());
        }
        let set = self.name_tables.relocated.as_ref().unwrap();
        let needs_growth = set.len() == set.capacity();
        let probed = needs_growth && !set.is_empty();
        let inserted = if probed && set.contains(&address) {
            false
        } else {
            if needs_growth {
                let buckets = ((set.len() + 1) * 4).next_power_of_two().max(4);
                if probed {
                    self.charge_visit()?;
                }
                self.producer_scratch()
                    .charge_bytes(buckets * (size_of::<usize>() + 1))?;
                self.name_tables.relocated.as_mut().unwrap().reserve(1);
            }
            self.name_tables.relocated.as_mut().unwrap().insert(address)
        };
        if inserted {
            // The draft paid the backing. Transfer the first local copy;
            // subsequent references leave its draft forecast in scratch.
            self.retain_relocated_bytes(name_bytes(names))?;
            self.record_name_row(id)?;
        } else {
            self.name_tables.repeated_records += names.len();
        }
        self.name_tables.recent_relocated.rotate_right(1);
        self.name_tables.recent_relocated[0] = recent;
        Ok(())
    }

    fn record_name_row(&mut self, id: PublishedNodeId) -> Result<(), PublishedValueError> {
        let rows = &self.name_tables.rows;
        let capacity = rows.capacity();
        if rows.len() == capacity {
            let next = (capacity * 2).max(2);
            let cell = size_of::<PublishedNodeId>();
            self.producer_scratch()
                .charge_parts((next - capacity) * cell, capacity * cell)?;
            self.name_tables.rows.reserve_exact(next - capacity);
        }
        self.name_tables.rows.push(id);
        Ok(())
    }

    fn prepare_name_table(
        &mut self,
        names: &NameTable,
        usage: NameUse,
        other_bytes: usize,
    ) -> Result<PreparedRowNames, PublishedValueError> {
        self.charge_name_memo(1, 0)?;
        let ready = |prior: CheckedNames, slot, source_bytes| {
            usage.check_order(prior.body.ordered)?;
            Ok(PreparedRowNames {
                slot,
                body: prior.body,
                table: PreparedNameTable::Shared(prior.names),
                source_bytes,
            })
        };
        if let Some(&body) = self.name_tables.canonical.get(&name_address(names)) {
            return ready(
                CheckedNames {
                    names: names.clone(),
                    body,
                },
                None,
                0,
            );
        }

        self.charge_name_memo(1, 0)?;
        let slot = recent_slot(names);
        if let Some(recent) = &self.name_tables.recent[slot] {
            let prior = recent.canonical.clone();
            if recent
                .source
                .as_ref()
                .is_some_and(|source| Arc::ptr_eq(&source.names, names))
            {
                return ready(prior, None, 0);
            }
            if let Some(source_bytes) = self.name_tables_equal(&prior.names, names)? {
                return ready(prior, Some(slot), source_bytes);
            }
        }

        self.charge_name_memo(names.len(), 0)?;
        let bytes = name_bytes(names);
        if bytes.saturating_add(other_bytes) > BYTE_LIMIT {
            return Err(PublishedValueError::Limit("row bytes"));
        }
        let key = Hashed::new(names.clone());
        let entries = std::mem::take(&mut self.name_tables.entries);
        let result = self.find_name_table(&entries, key.hash(), names);
        self.name_tables.entries = entries;
        if let Some((prior, source_bytes)) = result? {
            return ready(prior, Some(slot), source_bytes);
        }

        let ordered = names.windows(2).all(|pair| pair[0] < pair[1]);
        usage.check_order(ordered)?;
        if !ordered {
            let mut seen = fxhash::FxHashSet::default();
            for name in names.iter() {
                if !seen.insert(name.as_str()) {
                    return Err(usage.duplicate_error());
                }
            }
        }
        Ok(PreparedRowNames {
            slot: Some(slot),
            body: NameBody {
                bytes: bytes
                    .try_into()
                    .map_err(|_| PublishedValueError::Limit("row bytes"))?,
                ordered,
            },
            table: PreparedNameTable::New(key),
            source_bytes: 0,
        })
    }

    fn find_name_table(
        &mut self,
        entries: &NameIndex,
        hash: starlark_map::StarlarkHashValue,
        names: &NameTable,
    ) -> Result<Option<(CheckedNames, usize)>, PublishedValueError> {
        let mut shared = None;
        let builder = RefCell::new(self);
        let body = entries
            .get_hashed_bounded(
                hash,
                |prior| {
                    if let Some(source_bytes) =
                        builder.borrow_mut().name_tables_equal(prior, names)?
                    {
                        shared = Some((prior.clone(), source_bytes));
                        Ok(true)
                    } else {
                        Ok(false)
                    }
                },
                |work, bytes| builder.borrow_mut().charge_name_memo(work, bytes),
            )
            .map_err(name_memo_error)?;
        Ok(shared.zip(body).map(|((names, source_bytes), body)| {
            (CheckedNames { names, body: *body }, source_bytes)
        }))
    }

    fn commit_name_table(
        &mut self,
        names: &mut NameTable,
        prepared: PreparedRowNames,
    ) -> Result<bool, PublishedValueError> {
        let PreparedRowNames {
            slot,
            body,
            table,
            source_bytes,
        } = prepared;
        let mut source = None;
        let inserted = match table {
            PreparedNameTable::New(key) => {
                if self.name_tables.entries.is_empty() {
                    self.producer_scratch()
                        .charge_bytes(size_of::<[Option<RecentNames>; RECENT_NAME_TABLES]>())?;
                }
                let mut entries = std::mem::take(&mut self.name_tables.entries);
                let result = entries.try_insert_unique_hashed_bounded(key, body, |work, bytes| {
                    self.charge_name_memo(work, bytes)
                });
                self.name_tables.entries = entries;
                result.map_err(name_memo_error)?;
                self.record_canonical_names(names, body)?;
                true
            }
            PreparedNameTable::Shared(shared) => {
                // Every row pays the full draft body before canonicalization.
                self.name_tables.repeated_records += names.len();
                self.producer_scratch_bytes += body.bytes as usize;
                let original = std::mem::replace(names, shared);
                source = (source_bytes != 0).then_some(original);
                false
            }
        };
        if let Some(slot) = slot {
            self.remember_recent_names(slot, names, body, source, source_bytes)?;
        }
        Ok(inserted)
    }

    fn remember_recent_names(
        &mut self,
        slot: usize,
        names: &NameTable,
        body: NameBody,
        source: Option<NameTable>,
        source_bytes: usize,
    ) -> Result<(), PublishedValueError> {
        if let Some(prior) = self.name_tables.recent[slot].take()
            && let Some(prior) = prior.source
        {
            let bytes = prior.bytes;
            drop(prior);
            self.bytes -= bytes;
            self.producer_scratch_bytes -= bytes;
        }
        let mut checked_source = None;
        // This guard keeps the input alive after the row adopts the canonical
        // names. Pay its full backing separately while the guard is cached.
        if let Some(source) = source
            && source_bytes <= BYTE_LIMIT - self.charged_bytes()
        {
            self.producer_scratch().charge_bytes(source_bytes)?;
            checked_source = Some(CheckedNameSource {
                names: source,
                bytes: source_bytes,
            });
        }
        self.name_tables.recent[slot] = Some(RecentNames {
            canonical: CheckedNames {
                names: names.clone(),
                body,
            },
            source: checked_source,
        });
        Ok(())
    }

    fn record_canonical_names(
        &mut self,
        names: &NameTable,
        body: NameBody,
    ) -> Result<(), PublishedValueError> {
        let canonical = &self.name_tables.canonical;
        if canonical.len() == canonical.capacity() {
            let buckets = ((canonical.len() + 1) * 4).next_power_of_two();
            self.charge_name_memo(1, buckets * (size_of::<(usize, NameBody)>() + 1))?;
            self.name_tables.canonical.reserve(1);
        }
        self.name_tables.canonical.insert(name_address(names), body);
        Ok(())
    }

    fn name_tables_equal(
        &mut self,
        prior: &NameTable,
        names: &NameTable,
    ) -> Result<Option<usize>, PublishedValueError> {
        if Arc::ptr_eq(prior, names) {
            return Ok(Some(0));
        }
        if prior.len() != names.len() {
            return Ok(None);
        }
        let mut bytes = 2 * size_of::<usize>() + size_of_val(names.as_ref());
        for (a, b) in prior.iter().zip(names.iter()) {
            self.charge_visit()?;
            if a != b {
                return Ok(None);
            }
            if b.is_heap_allocated() {
                bytes = bytes.saturating_add(b.capacity());
            }
        }
        Ok(Some(bytes))
    }

    #[track_caller]
    fn charge_name_memo(&mut self, work: usize, bytes: usize) -> Result<(), PublishedValueError> {
        for _ in 0..work {
            self.charge_visit()?;
        }
        self.producer_scratch().charge_bytes(bytes)
    }
}

fn name_bytes(names: &[CompactString]) -> usize {
    names.iter().fold(0usize, |bytes, name| {
        bytes
            .saturating_add(name.len())
            .saturating_add(size_of::<CompactString>())
    })
}

// The content hint uses only the first field. A hit still compares all names.
fn recent_slot(names: &[CompactString]) -> usize {
    let first = names[0].as_bytes();
    fxhash::hash(&(names.len(), first.len(), first.first(), first.last())) % RECENT_NAME_TABLES
}

fn name_memo_error(error: BoundedMapError<PublishedValueError>) -> PublishedValueError {
    match error {
        BoundedMapError::Operation(error) => error,
        _ => PublishedValueError::Limit("name table index"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colliding_recent_table_still_uses_exact_ordered_names() {
        let mut builder = PublishedValueArenaBuilder::new();
        let a: NameTable = Arc::from(["field".into(), "leaf".into()]);
        let b: NameTable = Arc::from(["field".into(), "loaf".into()]);
        assert_eq!(recent_slot(&a), recent_slot(&b));
        let mut first = a.clone();
        let mut collision = b.clone();
        let intern = |builder: &mut PublishedValueArenaBuilder, names: &mut NameTable| {
            let prepared = builder
                .prepare_name_table(names, NameUse::Field, 0)
                .unwrap();
            builder.charge_bytes(prepared.bytes()).unwrap();
            builder.commit_name_table(names, prepared).unwrap();
        };
        intern(&mut builder, &mut first);
        intern(&mut builder, &mut collision);
        assert_eq!(builder.name_tables.entries.len(), 2);
        assert!(Arc::ptr_eq(&b, &collision));

        let before = builder.charged_visits();
        intern(&mut builder, &mut first);
        assert_eq!(builder.charged_visits() - before, 1);

        let source: NameTable = Arc::from(a.as_ref());
        let mut again = source.clone();
        intern(&mut builder, &mut again);
        assert!(Arc::ptr_eq(&first, &again));
        let before = builder.charged_visits();
        let mut same_source = source.clone();
        intern(&mut builder, &mut same_source);
        assert_eq!(builder.charged_visits() - before, 2);
        assert!(Arc::ptr_eq(&first, &same_source));
        let before = builder.charged_visits();
        intern(&mut builder, &mut again);
        assert_eq!(builder.charged_visits() - before, 1);

        let before = builder.charged_visits();
        let mut fresh: NameTable = Arc::from(a.as_ref());
        intern(&mut builder, &mut fresh);
        assert_eq!(builder.charged_visits() - before, 2 + a.len());
        assert!(Arc::ptr_eq(&first, &fresh));
    }

    #[test]
    fn recent_name_source_uses_exact_scratch_and_falls_back_when_full() {
        let text = "heap name longer than the inline representation";
        let canonical: NameTable = Arc::from([text.into()]);
        let source = |capacity| -> NameTable {
            let mut name = CompactString::with_capacity(capacity);
            name.push_str(text);
            Arc::from([name])
        };
        let expected_bytes = |names: &NameTable| {
            2 * size_of::<usize>() + size_of_val(names.as_ref()) + names[0].capacity()
        };
        let prepare = |builder: &mut PublishedValueArenaBuilder, names: &NameTable| {
            let prepared = builder
                .prepare_name_table(names, NameUse::Field, 0)
                .unwrap();
            builder.charge_bytes(prepared.bytes()).unwrap();
            prepared
        };
        let slot = recent_slot(&canonical);
        for short in [0, 1] {
            let mut builder = PublishedValueArenaBuilder::new();
            let mut names = canonical.clone();
            let prepared = prepare(&mut builder, &names);
            builder.commit_name_table(&mut names, prepared).unwrap();

            let mut names = source(128);
            let first_bytes = expected_bytes(&names);
            let weak = Arc::downgrade(&names);
            let prepared = prepare(&mut builder, &names);
            builder.commit_name_table(&mut names, prepared).unwrap();
            assert!(weak.upgrade().is_some());

            let mut names = source(256);
            let second_bytes = expected_bytes(&names);
            let prepared = prepare(&mut builder, &names);
            builder
                .charge_bytes(
                    BYTE_LIMIT - builder.charged_bytes() - (second_bytes - first_bytes - short),
                )
                .unwrap();
            let scratch = builder.producer_scratch_bytes;
            builder.commit_name_table(&mut names, prepared).unwrap();
            assert!(weak.upgrade().is_none());
            assert!(Arc::ptr_eq(&names, &canonical));
            let admitted = builder.name_tables.recent[slot]
                .as_ref()
                .and_then(|recent| recent.source.as_ref())
                .map(|source| source.bytes);
            assert_eq!(admitted, (short == 0).then_some(second_bytes));
            assert_eq!(
                builder.producer_scratch_bytes,
                scratch + name_bytes(&names) - first_bytes + admitted.unwrap_or(0)
            );
            let final_bytes = if short == 0 {
                BYTE_LIMIT
            } else {
                BYTE_LIMIT - second_bytes + 1
            };
            assert_eq!(builder.charged_bytes(), final_bytes);
            assert!(!builder.failed_budget);
        }
    }

    #[test]
    fn sharing_name_bytes_preserves_arity_and_selected_schema_order_checks() {
        let mut builder = PublishedValueArenaBuilder::new();
        let names: NameTable = Arc::from(["z".into(), "a".into()]);
        let row = builder.reserve().unwrap();
        let values = builder
            .append_edges(&[PublishedEdge::Local(row); 2])
            .unwrap();
        builder
            .set_node(
                row,
                PublishedNode::Struct {
                    names: names.clone(),
                    values,
                },
            )
            .unwrap();

        let row = builder.reserve().unwrap();
        assert_eq!(
            builder.set_node(
                row,
                PublishedNode::Provider(PublishedProvider {
                    identity: PublishedProviderIdentity::Builtin(
                        PublishedBuiltinProviderId::ToolchainInfo,
                    ),
                    names: PublishedProviderNames::from_schema(
                        names.clone(),
                        3.try_into().unwrap()
                    )
                    .unwrap(),
                    values,
                    has_schema: true,
                    files_to_run: None
                })
            ),
            Err(PublishedValueError::Invalid("provider schema order"))
        );
        let values = builder.append_edges(&[PublishedEdge::Local(row)]).unwrap();
        assert_eq!(
            builder.set_node(row, PublishedNode::Struct { names, values }),
            Err(PublishedValueError::Invalid("field count"))
        );
    }
    #[test]
    fn ordered_names_share_one_body_and_keep_distinct_values_and_references() {
        let mut builder = PublishedValueArenaBuilder::new();
        let insert = |builder: &mut PublishedValueArenaBuilder, row| {
            let id = builder.reserve().unwrap();
            builder.set_node(id, row).unwrap();
            builder
                .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
                .unwrap();
            id
        };
        let first = builder.native_atom(AnalysisValue::integer(1)).unwrap();
        let first = insert(&mut builder, PublishedNode::Native(first));
        let second = builder.native_atom(AnalysisValue::integer(2)).unwrap();
        let second = insert(&mut builder, PublishedNode::Native(second));
        let first = PublishedEdge::Local(first);
        let second = PublishedEdge::Local(second);
        let mut ids = Vec::new();
        for (keys, fields) in [
            (["aa", "bb"], [first, second]),
            (["aa", "bb"], [second, first]),
            (["bb", "aa"], [first, second]),
        ] {
            let names = Arc::from(keys.map(CompactString::from));
            let values = builder.append_edges(&fields).unwrap();
            ids.push(insert(
                &mut builder,
                PublishedNode::Struct { names, values },
            ));
        }
        assert_eq!(builder.name_tables.repeated_records, 2);
        let raw = super::super::retained_facts::local_visits(
            &builder.rows,
            &builder.edges,
            &builder.slots,
            &builder.imports,
            0,
            5,
            &mut 0,
            &mut 0,
            &mut 0,
            &mut false,
        )
        .unwrap()
        .0;
        let arena = super::super::import_accounting::tests::finish(builder).unwrap();
        assert_eq!(arena.shape().visits, raw.total - 5 - 2); // Implicit original slots and shared names.
        let struct_fields = |id| {
            let PublishedNode::Struct { names, values } = arena.node(id).unwrap() else {
                panic!("fixture struct");
            };
            (names, arena.edges(*values).unwrap())
        };
        let (a, av) = struct_fields(ids[0]);
        let (b, bv) = struct_fields(ids[1]);
        let (c, _) = struct_fields(ids[2]);
        assert!(Arc::ptr_eq(a, b));
        assert!(!Arc::ptr_eq(a, c));
        assert!(av.iter().eq([first, second]));
        assert!(bv.iter().eq([second, first]));
        assert!(arena.original_slot(ids[0]) != arena.original_slot(ids[1]));
    }

    #[test]
    fn relocated_name_hits_use_the_exact_allocation_and_keep_duplicate_bytes_in_scratch() {
        let names: NameTable = Arc::from(["field".into()]);
        let bytes = name_bytes(&names);
        let distinct = Arc::from(names.as_ref());
        let row = |names| PublishedNode::Struct {
            names,
            values: PublishedEdgeRange::pack_inline(&[PublishedEdge::Local(PublishedNodeId(0))])
                .unwrap(),
        };
        let first = row(names.clone());
        let duplicate = row(names);
        let separate = row(distinct);
        let mut builder = PublishedValueArenaBuilder::new();
        builder.producer_scratch().charge_bytes(3 * bytes).unwrap();
        builder
            .record_relocated_row_names(PublishedNodeId(1), &first)
            .unwrap();
        builder
            .record_relocated_row_names(PublishedNodeId(2), &separate)
            .unwrap();
        assert_eq!(
            builder.charged_bytes() - builder.producer_scratch_bytes,
            2 * (bytes + size_of::<PublishedNodeId>())
        );
        let scratch = builder.producer_scratch_bytes;
        builder.visits = NODE_LIMIT;
        builder
            .record_relocated_row_names(PublishedNodeId(3), &duplicate)
            .unwrap();
        assert_eq!(builder.charged_visits(), NODE_LIMIT);
        assert_eq!(builder.producer_scratch_bytes, scratch);
        assert_eq!(builder.name_tables.repeated_records, 1);
        assert_eq!(
            builder.name_tables.rows,
            [PublishedNodeId(1), PublishedNodeId(2)]
        );
    }

    #[test]
    fn import_and_seal_share_one_name_body_per_arena_without_dropping_rows() {
        use super::super::import_accounting::tests::finish;

        let body = |builder: &mut PublishedValueArenaBuilder, names: &NameTable| {
            let child = builder.reserve().unwrap();
            let atom = builder.native_atom(AnalysisValue::integer(1)).unwrap();
            builder
                .set_node(child, PublishedNode::Native(atom))
                .unwrap();
            builder
                .set_original_slot(child, PublishedRootSlot::new(child.index()).unwrap())
                .unwrap();
            for _ in 0..2 {
                let values = builder
                    .append_edges(&[PublishedEdge::Local(child); 2])
                    .unwrap();
                let row = builder.reserve().unwrap();
                builder
                    .set_node(
                        row,
                        PublishedNode::Struct {
                            names: names.clone(),
                            values,
                        },
                    )
                    .unwrap();
                builder
                    .set_original_slot(row, PublishedRootSlot::new(row.index()).unwrap())
                    .unwrap();
            }
        };
        let names: NameTable = Arc::from(["a".into(), "b".into()]);
        let separate = Arc::from(names.as_ref());
        let make_arena = |names: &NameTable| {
            let mut builder = PublishedValueArenaBuilder::new();
            body(&mut builder, names);
            let arena = finish(builder).unwrap();
            assert_eq!(arena.0.name_rows.len(), 1);
            arena
        };
        let first = make_arena(&names);
        let second = make_arena(&names);
        let third = make_arena(&separate);
        let local_facts = first.0.local_shape.visits;
        let total_bytes = [&first, &second, &third]
            .iter()
            .map(|arena| arena.0.local_shape.bytes)
            .sum::<usize>();
        let mut closure = PublishedValueArenaBuilder::new();
        for arena in [first, second, third] {
            closure.import(arena).unwrap();
        }
        assert_eq!(
            closure.cached_import_visits(),
            Some(3 * local_facts - names.len())
        );
        assert_eq!(
            closure.import_bytes,
            total_bytes - size_of_val(names.as_ref())
        );
        let import_bytes = closure.import_bytes;
        body(&mut closure, &names);
        let closure = finish(closure).unwrap();
        let import_references = closure.imports().len();
        assert_eq!(
            closure.0.local_shape.visits,
            local_facts + import_references
        );
        assert_eq!(closure.shape().nodes, 12);
        assert_eq!(
            closure.shape().bytes,
            closure.0.local_shape.bytes + import_bytes - size_of_val(names.as_ref())
        );
        assert_eq!(
            closure.shape().visits,
            4 * local_facts + import_references - 2 * names.len()
        );
    }
}
