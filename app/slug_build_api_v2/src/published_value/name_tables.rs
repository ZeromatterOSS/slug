//! Intern exact ordered names in one publication draft.
use std::cell::RefCell;

use compact_str::CompactString;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::*;

type NameTable = Arc<[CompactString]>;
const RECENT_NAME_TABLES: usize = 16;

#[derive(Debug, Default)]
pub(super) struct LocalNameTables {
    entries: SmallMap<NameTable, ()>,
    recent: [Option<NameTable>; RECENT_NAME_TABLES],
    pub(super) repeated_records: usize,
}

impl PublishedValueArenaBuilder {
    pub(super) fn intern_row_names(
        &mut self,
        row: &mut PublishedNode,
        name_bytes: usize,
    ) -> Result<(), PublishedValueError> {
        let names = match row {
            PublishedNode::Struct { names, .. } => names,
            PublishedNode::Provider(provider) => &mut provider.names,
            PublishedNode::Function(function) => &mut function.capture_names,
            PublishedNode::ProviderConstructor(constructor) => match &mut constructor.schema {
                PublishedProviderSchema::List(names)
                | PublishedProviderSchema::Documented(names)
                | PublishedProviderSchema::Initialized(names) => names,
                PublishedProviderSchema::Schemaless => return Ok(()),
            },
            _ => return Ok(()),
        };
        if names.is_empty() {
            return Ok(());
        }
        let mut entries = std::mem::take(&mut self.name_tables.entries);
        let result = self.intern_name_table(&mut entries, names, name_bytes);
        self.name_tables.entries = entries;
        result
    }

    fn intern_name_table(
        &mut self,
        entries: &mut SmallMap<NameTable, ()>,
        names: &mut NameTable,
        name_bytes: usize,
    ) -> Result<(), PublishedValueError> {
        let recent_bytes = if entries.is_empty() {
            std::mem::size_of_val(&self.name_tables.recent)
        } else {
            0
        };
        self.charge_name_memo(1, recent_bytes)?;
        let slot = recent_slot(names);
        if let Some(prior) = self.name_tables.recent[slot].clone() {
            if self.name_tables_equal(&prior, names)? {
                self.share_name_table(names, prior, name_bytes);
                return Ok(());
            }
        }

        self.charge_name_memo(names.len(), 0)?;
        let key = Hashed::new(names.clone());
        let mut shared = None;
        {
            let builder = RefCell::new(&mut *self);
            entries
                .get_hashed_bounded(
                    key.hash(),
                    |prior| {
                        if builder.borrow_mut().name_tables_equal(prior, names)? {
                            shared = Some(prior.clone());
                            Ok(true)
                        } else {
                            Ok(false)
                        }
                    },
                    |work, bytes| builder.borrow_mut().charge_name_memo(work, bytes),
                )
                .map_err(name_memo_error)?;
        }
        if let Some(shared) = shared {
            self.share_name_table(names, shared, name_bytes);
        } else {
            entries
                .try_insert_unique_hashed_bounded(key, (), |work, bytes| {
                    self.charge_name_memo(work, bytes)
                })
                .map_err(name_memo_error)?;
        }
        self.name_tables.recent[slot] = Some(names.clone());
        Ok(())
    }

    fn name_tables_equal(
        &mut self,
        prior: &NameTable,
        names: &NameTable,
    ) -> Result<bool, PublishedValueError> {
        if Arc::ptr_eq(prior, names) {
            return Ok(true);
        }
        if prior.len() != names.len() {
            return Ok(false);
        }
        for (a, b) in prior.iter().zip(names.iter()) {
            self.charge_visit()?;
            if a != b {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn share_name_table(&mut self, names: &mut NameTable, shared: NameTable, name_bytes: usize) {
        // Row inspection has paid the full draft body before this swap.
        self.name_tables.repeated_records += names.len();
        self.producer_scratch_bytes += name_bytes;
        *names = shared;
    }

    fn charge_name_memo(&mut self, work: usize, bytes: usize) -> Result<(), PublishedValueError> {
        for _ in 0..work {
            self.charge_visit()?;
        }
        self.producer_scratch().charge_bytes(bytes)
    }
}

// Index a bounded hint using only the header and endpoints of the first name.
// A hit still compares the complete ordered table before sharing it.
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
        let mut entries = SmallMap::new();
        let a: NameTable = Arc::from([CompactString::new("field"), CompactString::new("left")]);
        let b: NameTable = Arc::from([CompactString::new("field"), CompactString::new("right")]);
        let mut first = a.clone();
        let mut collision = b.clone();
        builder
            .intern_name_table(&mut entries, &mut first, 0)
            .unwrap();
        builder
            .intern_name_table(&mut entries, &mut collision, 0)
            .unwrap();
        assert_eq!(entries.len(), 2);
        assert!(Arc::ptr_eq(&b, &collision));

        let mut again: NameTable = Arc::from(a.as_ref());
        builder
            .intern_name_table(&mut entries, &mut again, 0)
            .unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        let before = builder.charged_visits();
        builder
            .intern_name_table(&mut entries, &mut again, 0)
            .unwrap();
        assert_eq!(builder.charged_visits() - before, 1);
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
        assert_eq!(arena.shape().visits, raw.total - 4 - 2); // Original slots and names.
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
        assert_eq!(av, [first, second]);
        assert_eq!(bv, [second, first]);
        assert!(arena.original_slot(ids[0]) != arena.original_slot(ids[1]));
    }
}
