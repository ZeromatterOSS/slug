//! Own a regional draft through exact certification and original binding.
use std::fmt;
use std::fmt::Write;
use std::mem::size_of;

use super::region_body_accounting::RegionBodyPayments;
use super::regions::edges::PriorImportUses;
use super::regions::edges::RebasedEdges;
use super::regions::edges::RebasedRegion;
use super::regions::edges::RegionImport;
use super::regions::edges::RegionSources;
use super::regions::edges::RepeatedPriorImports;
use super::row_backing_accounting::RegionRowBackingIndex;
use super::source_preparation::RelocatedSources;
use super::*;
use crate::published_value::region_import_census::census;
use crate::published_value::region_import_census::selected_census;
use crate::published_value::region_import_census::selected_local_frontier;

pub struct RegionRootSlots {
    pub slots: Vec<(PublishedNodeId, PublishedRootSlot)>,
    pub root_count: usize,
    pub retained_root_records: usize,
}

pub struct EmittedPublishedValueRegions {
    layout: PublishedValueRegions,
    regions: Box<[RebasedRegion]>,
    prior: Vec<PublishedValueArena>,
    prior_uses: Option<PriorImportUses>,
    owners: Vec<FunctionEvaluationOwner>,
    sources: RelocatedSources,
    edge_storage: Option<Arc<PackedEdgeStorage>>,
    body_payments: Option<Box<RegionBodyPayments>>,
    work_left: usize,
    bytes_left: usize,
}

pub struct BoundPublishedValueRegions {
    layout: PublishedValueRegions,
    arenas: Box<[PublishedValueArena]>,
}

struct RegionBinding {
    arena: PublishedValueArena,
    row_index: Option<Arc<RegionRowBackingIndex>>,
}

type PendingRegion = Option<(RebasedRegion, RegionRootSlots)>;

/// Failure-only context for regional capture and binding work.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PublicationRegionalWorkRefusal {
    cause: PublishedValueError,
    phase: &'static str,
    ordinal: Option<usize>,
    entry_work: usize,
    progress: Option<(usize, usize, usize)>,
    region: Option<(usize, usize, u64, usize)>,
    deferred_import: Option<DeferredImportWork>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub(super) struct DeferredImportWork {
    pub(super) bank: &'static str,
    pub(super) phase: &'static str,
    pub(super) work_limit: usize,
    pub(super) remaining: (usize, usize),
    pub(super) requested: (usize, usize),
    pub(super) guard: (usize, usize, usize, usize),
    pub(super) paid: (usize, usize, usize, usize),
}

impl PublicationRegionalWorkRefusal {
    pub(in crate::published_value) fn source(&self) -> &PublishedValueError {
        &self.cause
    }

    fn annotate(
        cause: PublishedValueError,
        phase: &'static str,
        ordinal: Option<usize>,
        entry_work: usize,
        builder: Option<&PublishedValueArenaBuilder>,
    ) -> PublishedValueError {
        if !matches!(cause, PublishedValueError::Limit("visits")) {
            return cause;
        }
        PublishedValueError::RegionalWork(Box::new(Self {
            cause,
            phase,
            ordinal,
            entry_work,
            progress: builder.map(|builder| {
                (
                    builder.charged_visits(),
                    builder.closure_walk_visits,
                    builder.closure_seen.len(),
                )
            }),
            region: None,
            deferred_import: None,
        }))
    }

    pub(super) fn deferred_import(
        cause: PublishedValueError,
        entry_work: usize,
        debit: DeferredImportWork,
    ) -> PublishedValueError {
        PublishedValueError::RegionalWork(Box::new(Self {
            cause,
            phase: "deferred import",
            ordinal: None,
            entry_work,
            progress: None,
            region: None,
            deferred_import: Some(debit),
        }))
    }

    fn in_region(
        mut error: PublishedValueError,
        layout: &PublishedValueRegions,
        index: usize,
        order: usize,
        imports: usize,
    ) -> PublishedValueError {
        if let PublishedValueError::RegionalWork(report) = &mut error {
            let (consumers, _) = layout.regions().nth(index).unwrap();
            report.region = Some((index, order, consumers, imports));
        }
        error
    }
}

impl fmt::Display for PublicationRegionalWorkRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "published value: {}", self.phase)?;
        if let Some((region, order, consumers, imports)) = self.region {
            write!(
                f,
                " region={region} order={order} consumers={consumers:#x} imports={imports}"
            )?;
        }
        if let Some(ordinal) = self.ordinal {
            write!(f, " ordinal={ordinal}")?;
        }
        write!(f, " entry_work={}", self.entry_work)?;
        if let Some((work, closure_work, arenas)) = self.progress {
            write!(
                f,
                " work={work} closure_work={closure_work} arenas={arenas}"
            )?;
        }
        if let Some(debit) = &self.deferred_import {
            write!(
                f,
                " {} bank={} limit={} left(work/bytes)={:?} ask={:?} guard(rows/imports/facts/bytes)={:?} paid(arenas/rows/bytes/reuse)={:?}",
                debit.phase,
                debit.bank,
                debit.work_limit,
                debit.remaining,
                debit.requested,
                debit.guard,
                debit.paid,
            )?;
        }
        write!(f, ": {:?}", self.cause)
    }
}

impl PublishedValueArenaBuilder {
    fn regional_work<T>(
        &mut self,
        phase: &'static str,
        ordinal: Option<usize>,
        operation: impl FnOnce(&mut Self) -> Result<T, PublishedValueError>,
    ) -> Result<T, PublishedValueError> {
        let entry_work = self.charged_visits();
        operation(self).map_err(|error| {
            PublicationRegionalWorkRefusal::annotate(error, phase, ordinal, entry_work, Some(self))
        })
    }
}

fn import_refusal_phase(
    mut error: PublishedValueError,
    phase: PublicationRegionalImportPhase,
) -> PublishedValueError {
    if let PublishedValueError::ImportRetainedVisitBudget(ref mut report) = error {
        report.regional_phase = Some(phase);
    }
    error
}

#[cfg(test)]
#[test]
fn regional_work_refusal_preserves_the_limit_and_paid_progress() {
    let mut builder = PublishedValueArenaBuilder {
        visits: NODE_LIMIT - 1,
        ..PublishedValueArenaBuilder::default()
    };
    let error = builder
        .regional_work("audit import", Some(4), |builder| {
            builder.charge_closure_visit()?;
            builder.charge_visit()
        })
        .unwrap_err();
    assert!(error.is_limit());
    let PublishedValueError::RegionalWork(report) = error else {
        panic!("expected regional work refusal");
    };
    assert_eq!(report.source(), &PublishedValueError::Limit("visits"));
    assert_eq!(report.phase, "audit import");
    assert_eq!(report.ordinal, Some(4));
    assert_eq!(report.entry_work, NODE_LIMIT - 1);
    assert_eq!(report.progress, Some((NODE_LIMIT, 1, 0)));
}

fn import_demands(region: &RebasedRegion, import: usize, arena: &PublishedValueArena) -> String {
    let mut seen = [0u64; NODE_LIMIT.div_ceil(u64::BITS as usize)];
    let mut counts = [0usize; 5];
    let mut first_provider = None;
    let mut first_node = None;
    let mut work = 16_384usize;
    let complete = region
        .rows
        .iter()
        .flatten()
        .try_for_each(|row| {
            work = work
                .checked_sub(1)
                .ok_or(PublishedValueError::Limit("import demand census"))?;
            projection::visit_edges(
                row,
                region.edges.view(),
                &region.depset_inputs,
                false,
                |edge| {
                    work = work
                        .checked_sub(1)
                        .ok_or(PublishedValueError::Limit("import demand census"))?;
                    let PublishedEdge::Imported {
                        arena: referenced,
                        node,
                    } = edge
                    else {
                        return Ok(());
                    };
                    if referenced.index() != import {
                        return Ok(());
                    }
                    let value = arena.node(node)?;
                    let bit = 1u64 << (node.index() % u64::BITS as usize);
                    let word = &mut seen[node.index() / u64::BITS as usize];
                    if *word & bit == 0 {
                        *word |= bit;
                        first_node.get_or_insert(node);
                        counts[match value {
                            PublishedNode::SourceArtifact(_) => 0,
                            PublishedNode::Depset(_) => 1,
                            PublishedNode::Provider(provider) => {
                                if let Some(id) = provider.identity.as_ref().user_id() {
                                    first_provider.get_or_insert((id.exported_name(), node));
                                }
                                2
                            }
                            PublishedNode::FileTarget(_) => 3,
                            _ => 4,
                        }] += 1;
                    }
                    Ok(())
                },
            )
        })
        .is_ok();
    let suffix = if complete { "" } else { "+" };
    let mut demand = format!(
        "demands(file/depset/provider/target/other)={}/{}/{}/{}/{}{suffix}",
        counts[0], counts[1], counts[2], counts[3], counts[4]
    );
    let selected = if let Some((name, node)) = first_provider {
        let _ = write!(demand, " provider={name:.32}");
        Some(node)
    } else {
        first_node
    };
    if let Some(node) = selected {
        let _ = write!(
            demand,
            " {} {}",
            selected_census(arena, node),
            selected_local_frontier(arena, node)
        );
    }
    demand
}

struct GroupedImportSeed {
    regions: u64,
    root_mask: u64,
    masks: Vec<u64>,
    shape: PublicationShape,
    resident_nodes: usize,
    projection_rows: usize,
    index: Arc<RegionRowBackingIndex>,
}

struct ImportGroupPlan {
    regions: u64,
    root_mask: u64,
    masks: Vec<u64>,
    repeated_roots: Option<RepeatedPriorImports>,
    sealed_seed: Option<usize>,
    sealed_only: bool,
}

enum ImportSeed {
    Group(GroupedImportSeed),
    DeferredGroup(ImportGroupPlan),
    Prior(PublishedImportId, Arc<RegionRowBackingIndex>),
}

#[derive(Default)]
struct PriorImportGroup {
    roots: usize,
    records: usize,
    sealed_seed: Option<(usize, usize)>,
    sealed_roots: usize,
    sealed_coverage: usize,
}

enum ImportGroupWork {
    Direct(usize),
    Sealed(usize),
}

impl PriorImportGroup {
    fn strongest_coverage(&self) -> usize {
        self.sealed_seed.map_or(0, |(_, coverage)| coverage)
    }

    fn candidate_work(&self, consumers: u32, threshold: usize) -> Option<ImportGroupWork> {
        if self.roots < 2 || consumers < 2 {
            return None;
        }
        let repeats = consumers as usize - 1;
        if self.records > threshold {
            return Some(ImportGroupWork::Direct(self.records * repeats));
        }
        if self.sealed_roots >= 2 {
            let work = (self.sealed_coverage - self.strongest_coverage()) * repeats;
            if work > threshold {
                return Some(ImportGroupWork::Sealed(work));
            }
        }
        None
    }
}

impl GroupedImportSeed {
    fn covers(&self, root: PublishedImportId) -> bool {
        self.masks
            .get(root.index())
            .is_some_and(|mask| *mask == self.root_mask)
    }
}

impl PublishedValueArenaBuilder {
    pub fn has_local_source_artifacts(&self) -> bool {
        self.row_counts.source_artifacts() != 0
    }

    /// Consume the checked draft without constructing an aggregate arena.
    pub fn emit_regions_for_originals(
        self,
        root_count: usize,
        groups: &[&[PublishedNodeId]],
    ) -> Result<EmittedPublishedValueRegions, PublishedValueError> {
        self.emit_regions(root_count, groups, None)
    }

    /// The producer lends identities for originals that were already frozen
    /// when captured. Only exact File occurrences and native backings can
    /// share an import; unidentified originals keep their own guard.
    pub fn emit_regions_with_file_cover(
        self,
        root_count: usize,
        groups: &[&[PublishedNodeId]],
        index: &dyn PublishedFileCoverIndex,
        frozen_occurrence: &dyn Fn(PublishedRootSlot) -> Option<NonZeroUsize>,
    ) -> Result<EmittedPublishedValueRegions, PublishedValueError> {
        self.emit_regions(root_count, groups, Some((index, frozen_occurrence)))
    }

    fn emit_regions(
        mut self,
        root_count: usize,
        groups: &[&[PublishedNodeId]],
        file_cover: Option<(
            &dyn PublishedFileCoverIndex,
            &dyn Fn(PublishedRootSlot) -> Option<NonZeroUsize>,
        )>,
    ) -> Result<EmittedPublishedValueRegions, PublishedValueError> {
        self.admit_seal()?;
        if root_count > NODE_LIMIT {
            return Err(PublishedValueError::Invalid("regional original count"));
        }
        let depth = projection::ProjectionLayout::new(self.rows.len(), self.containment_references);
        self.producer_scratch()
            .charge_bytes(depth.scratch_bytes()?)?;
        let mut request = regions::RegionRequest {
            groups,
            isolate_file_targets: true,
            charge: &mut |_, _| Ok(()),
            result: None,
        };
        let mut file_coverage = file_cover
            .filter(|_| {
                !self
                    .owner_roots
                    .iter()
                    .any(|owner| self.owner_seen[&owner.storage_identity()].explicit_root)
            })
            .map(|(index, frozen_occurrence)| {
                regions::file_cover::Observations::new(
                    index,
                    frozen_occurrence,
                    self.remaining_producer_work(),
                    (BYTE_LIMIT - self.charged_bytes()) / 8,
                )
            });
        let (_, mut placement) =
            self.plan_region_placement(depth, &mut request, file_coverage.as_mut())?;
        if let Some(coverage) = &mut file_coverage {
            coverage.begin_placement(
                placement.len(),
                self.row_counts.source_artifacts(),
                self.remaining_producer_work(),
            );
        }
        // Each destination will seal its own rebased slots. Placement only
        // needs the original slots validated in row order.
        self.place_original_slots(root_count, |index| {
            let region = placement.assign(index)?;
            if let Some(coverage) = &mut file_coverage
                && matches!(self.rows[index], Some(PublishedNode::SourceArtifact(_)))
            {
                coverage.place_file(PublishedNodeId(index as u32), self.slots[index], region);
            }
            Ok(())
        })?;
        if let Some(coverage) = &file_coverage {
            self.producer_scratch()
                .charge_bytes(coverage.allocated_bytes())?;
            for _ in 0..coverage.placement_work() {
                self.charge_visit()?;
            }
        }
        let (layout, offsets) = placement.finish()?;
        for _ in 0..self.owner_roots.len() {
            self.charge_visit()?;
        }
        self.owner_roots
            .retain(|owner| self.owner_seen[&owner.storage_identity()].explicit_root);
        let body_payments = self.take_region_body_payments()?;
        let mut work_left = self.remaining_producer_work();
        let mut bytes_left = BYTE_LIMIT - self.bytes;
        let sources = self.take_relocated_sources();
        let source = RegionSources {
            edges: &self.edges,
            depset_inputs: &self.depset_inputs,
            import_count: self.imports.len(),
            import_rows: self.max_import_rows,
        };
        let routes = if let (Some((_, frozen_occurrence)), Some(observations)) =
            (file_cover, file_coverage)
        {
            regions::file_cover::plan(
                regions::file_cover::Inputs {
                    layout: &layout,
                    rows: &self.rows,
                    slots: &self.slots,
                    imports: &self.imports,
                    frozen_occurrence,
                },
                observations,
                &mut work_left,
                &mut bytes_left,
            )?
        } else {
            regions::file_cover::Routes::default()
        };
        let roots = self.imports.len();
        let region_count = layout.regions().len();
        let repeat_words = RepeatedPriorImports::word_count(roots);
        let mut prior_uses = if roots >= 2
            && (2..=u64::BITS as usize).contains(&region_count)
            && roots * 2 <= work_left
            && debit(
                &mut work_left,
                &mut bytes_left,
                roots + repeat_words,
                (roots + repeat_words) * size_of::<u64>(),
            )
            .is_ok()
        {
            Some(PriorImportUses {
                masks: vec![0; roots],
                repeated_consumers: 0,
                repeated: RepeatedPriorImports::new(roots),
                declarations: 0,
            })
        } else {
            None
        };
        drop(std::mem::take(&mut self.slots));
        let regions = regions::edges::emit(
            &layout,
            self.rows,
            offsets,
            source,
            &routes,
            prior_uses.as_mut(),
            |work, bytes| debit(&mut work_left, &mut bytes_left, work, bytes),
            |_, _| Ok(()),
        )?;
        Ok(EmittedPublishedValueRegions {
            layout,
            regions,
            prior: self.imports,
            prior_uses,
            // An explicit owner can apply without a descriptor row. Function
            // rows admit their own owners as each region is certified.
            owners: self.owner_roots,
            sources,
            edge_storage: self.edge_storage,
            body_payments: Some(body_payments),
            work_left,
            bytes_left,
        })
    }

    fn install_rebased_depset(
        &mut self,
        id: PublishedNodeId,
        depset: PublishedDepset,
    ) -> Result<(), PublishedValueError> {
        self.check_uninitialized_row(id)?;
        if depset.depth > crate::depset::MAX_DEPTH {
            return Err(PublishedValueError::Limit("depset depth"));
        }
        let inputs = depset.successors.resolve(&self.depset_inputs)?;
        let len = inputs.len();
        for input in inputs.iter() {
            self.check_edge(input.edge())?;
        }
        self.check_inline_edge_capacity(len)?;
        let row = PublishedNode::Depset(depset);
        self.record_row_facts(id, retained_facts::InspectedRow::inspect(&row).into_facts())?;
        self.inline_edges += len;
        self.containment_references += len;
        self.rows[id.index()] = Some(row);
        Ok(())
    }
}

impl EmittedPublishedValueRegions {
    pub fn layout(&self) -> &PublishedValueRegions {
        &self.layout
    }

    pub fn charge_originals(
        &mut self,
        work: usize,
        bytes: usize,
    ) -> Result<(), PublishedValueError> {
        debit(&mut self.work_left, &mut self.bytes_left, work, bytes)
    }

    /// Once the raw draft and original roots are prepared, bind their checked
    /// regions with one shared work allowance. Keep the live byte ledger.
    pub fn bind(
        self,
        roots: Box<[RegionRootSlots]>,
        binding: impl FnMut(
            usize,
            Arc<[PublishedValueArena]>,
        ) -> Result<Arc<dyn PublishedOriginalBinding>, PublishedValueError>,
    ) -> Result<BoundPublishedValueRegions, PublishedValueError> {
        self.bind_with_work(NODE_LIMIT, roots, binding)
    }

    fn bind_with_work(
        mut self,
        work_left: usize,
        roots: Box<[RegionRootSlots]>,
        mut binding: impl FnMut(
            usize,
            Arc<[PublishedValueArena]>,
        )
            -> Result<Arc<dyn PublishedOriginalBinding>, PublishedValueError>,
    ) -> Result<BoundPublishedValueRegions, PublishedValueError> {
        let count = self.regions.len();
        if roots.len() != count {
            return Err(PublishedValueError::Invalid(
                "regional original layout count",
            ));
        }
        debug_assert!(work_left <= NODE_LIMIT);
        self.work_left = work_left;
        self.charge_originals(
            3 * count + DEPENDENCY_BUCKETS,
            count
                * (size_of::<u16>()
                    + size_of::<Option<(RebasedRegion, RegionRootSlots)>>()
                    + size_of::<Option<RegionBinding>>()
                    + size_of::<PublishedValueArena>()),
        )?;
        let order = dependency_order(&self.layout, &mut self.work_left)?;
        let mut seed_consumers = self
            .prior_uses
            .as_ref()
            .map_or(0, |uses| uses.repeated_consumers);
        let mut seed = if self.prior_uses.is_none() {
            self.prepare_prior_import_seed().map_err(|error| {
                import_refusal_phase(error, PublicationRegionalImportPhase::PriorSeed)
            })?
        } else {
            None
        };
        let mut pending: Vec<PendingRegion> =
            IntoIterator::into_iter(std::mem::take(&mut self.regions))
                .zip(IntoIterator::into_iter(roots))
                .map(Some)
                .collect();
        let mut bound: Vec<Option<RegionBinding>> = (0..count).map(|_| None).collect();
        for (position, index) in order.into_iter().enumerate() {
            let index = usize::from(index);
            // The rebased masks identify every consumer of a repeat. Earlier
            // regions can bind before paying to plan those shared proofs.
            if seed_consumers != 0 && seed_consumers & (1 << index) != 0 {
                seed = self.prepare_import_seed(Some(&pending)).map_err(|error| {
                    let error =
                        import_refusal_phase(error, PublicationRegionalImportPhase::RepeatedSeed);
                    let imports = pending[index].as_ref().unwrap().0.imports.len();
                    PublicationRegionalWorkRefusal::in_region(
                        error,
                        &self.layout,
                        index,
                        position,
                        imports,
                    )
                })?;
                seed_consumers = 0;
            }
            let (region, roots) = pending[index].take().expect("each region appears once");
            let imports = region.imports.len();
            seed = match seed {
                Some(ImportSeed::DeferredGroup(plan)) if plan.regions & (1 << index) != 0 => {
                    self.build_grouped_import_seed(plan).map_err(|error| {
                        let error = import_refusal_phase(
                            error,
                            PublicationRegionalImportPhase::GroupedSeed,
                        );
                        PublicationRegionalWorkRefusal::in_region(
                            error,
                            &self.layout,
                            index,
                            position,
                            imports,
                        )
                    })?
                }
                pending => pending,
            };
            let at_region = |error| {
                PublicationRegionalWorkRefusal::in_region(
                    error,
                    &self.layout,
                    index,
                    position,
                    imports,
                )
            };
            let (grouped_seed, prior_seed) = match &seed {
                Some(ImportSeed::Group(group)) => (Some(group), None),
                Some(ImportSeed::Prior(id, index)) => (None, Some((*id, index))),
                _ => (None, None),
            };
            let work_debt = NODE_LIMIT - self.work_left;
            let byte_debt = BYTE_LIMIT - self.bytes_left;
            let mut child = PublishedValueArenaBuilder {
                visits: work_debt,
                bytes: byte_debt,
                producer_scratch_bytes: byte_debt,
                region_body_payments: self.body_payments.take(),
                edge_storage: self.edge_storage.clone(),
                regional_compaction_share: count - position,
                // Shared siblings and closures assembled from several imports
                // can supply a completed proof to another publication.
                keep_region_row_backing_index: region.has_regional_users
                    || region.imports.len() > 1,
                ..PublishedValueArenaBuilder::default()
            };
            child.track_regional_row_overlaps();
            let group = grouped_seed.filter(|seed| seed.regions & (1 << index) != 0);
            let mut first_index = None;
            // Rebase assigns unique coordinates: prior IDs name distinct
            // existing arenas, and sibling IDs name distinct new seals.
            // The child only consumes these coordinates; it needs no map
            // from an arena's identity back to its coordinate.
            child.charge_bytes(2 * region.imports.len() * size_of::<PublishedValueArena>())?;
            child.imports.reserve_exact(region.imports.len());
            for (position, import) in region.imports.iter().enumerate() {
                child.charge_visit().map_err(|error| {
                    at_region(PublicationRegionalWorkRefusal::annotate(
                        error,
                        "register imports",
                        Some(position),
                        work_debt,
                        Some(&child),
                    ))
                })?;
                let (arena, row_index) = match *import {
                    RegionImport::Prior(id) => self.prior.get(id.index()).map(|arena| {
                        let index = arena
                            .0
                            .sealed_row_index
                            .as_ref()
                            .map(|sealed| sealed.clone().owned_proof())
                            .or_else(|| {
                                prior_seed
                                    .filter(|(seed, _)| *seed == id)
                                    .map(|(_, index)| index.clone())
                            });
                        (arena, index)
                    }),
                    RegionImport::Region(id) => bound[usize::from(id)]
                        .as_ref()
                        .map(|region| (&region.arena, region.row_index.clone())),
                }
                .ok_or(PublishedValueError::Invalid("regional import order"))?;
                if let Some(row_index) = row_index
                    && first_index
                        .as_ref()
                        .is_none_or(|(_, _, size)| row_index.coverage() > *size)
                {
                    let coverage = row_index.coverage();
                    first_index = Some((position, row_index, coverage));
                }
                child.append_import(arena)?;
            }
            let import_error =
                |error, position, arena: &PublishedValueArena, roots: &[PublishedValueArena]| {
                    let (consumers, _) = self.layout.regions().nth(index).unwrap();
                    let mut error = import_refusal_phase(
                        at_region(error),
                        PublicationRegionalImportPhase::Binding {
                            region: index,
                            consumers,
                            import: position,
                            import_count: region.imports.len(),
                            sibling: matches!(region.imports[position], RegionImport::Region(_)),
                            guard_facts: arena.shape().visits,
                            guard_imports: arena.imports().len(),
                            guard_owners: arena.owners().len(),
                            guard_sources: arena.sources().len(),
                        },
                    );
                    if let PublishedValueError::ImportRetainedVisitBudget(report) = &mut error {
                        report.regional_census = Some(format!(
                            "{}, {}",
                            census(roots.iter()),
                            import_demands(&region, position, arena),
                        ));
                    }
                    error
                };
            // Reference coordinates require the original import order. The
            // closure walk can seed its index from the largest checked import.
            let first = if let Some(group) = group {
                child
                    .regional_work("adopt grouped seed", None, |child| {
                        child.audit_grouped_regional_import(
                            &group.index,
                            group.shape,
                            group.resident_nodes,
                            group.projection_rows,
                        )
                    })
                    .map_err(at_region)?;
                None
            } else if let Some((position, row_index, _)) = first_index {
                let arena = child.imports[position].clone();
                child
                    .regional_work("adopt first import", Some(position), |child| {
                        child.audit_first_regional_import(&arena, &row_index)
                    })
                    .map_err(|error| import_error(error, position, &arena, &child.imports))?;
                Some(position)
            } else {
                None
            };
            for (position, import) in region.imports.iter().enumerate() {
                let covered = group.is_some_and(
                    |seed| matches!(import, RegionImport::Prior(id) if seed.covers(*id)),
                );
                if !covered && Some(position) != first {
                    let arena = child.imports[position].clone();
                    child
                        .regional_work("audit import", Some(position), |child| {
                            child.audit_prepaid_arena_closure(&arena)
                        })
                        .map_err(|error| import_error(error, position, &arena, &child.imports))?;
                }
            }
            for (ordinal, owner) in self.owners.iter().enumerate() {
                child
                    .regional_work("audit explicit owner", Some(ordinal), |child| {
                        child.audit_owner_shape(owner)
                    })
                    .map_err(at_region)?;
            }
            child.adopt_rebased_edges(region.edges, region.depset_inputs)?;
            child.adopt_rebased_rows(region.rows)?;
            for (row, slot) in roots.slots {
                child.set_original_slot(row, slot)?;
            }
            child
                .regional_work("certify rebased rows", None, |child| {
                    child.certify_rebased_rows(&self.sources)
                })
                .map_err(at_region)?;
            let prepare_work = child.charged_visits();
            let mut prepared = child
                .prepare_for_originals(roots.root_count, roots.retained_root_records)
                .map_err(|error| {
                    at_region(PublicationRegionalWorkRefusal::annotate(
                        error,
                        "prepare seal",
                        None,
                        prepare_work,
                        None,
                    ))
                })?;
            let (work, bytes) = prepared.preparation_cost;
            self.work_left = NODE_LIMIT - work;
            self.bytes_left = BYTE_LIMIT - bytes;
            let originals = binding(index, prepared.imported_arenas())?;
            let row_index = prepared.region_row_backing_index.clone();
            self.body_payments = prepared.region_body_payments.take();
            let arena = prepared.bind(originals)?;
            if region.has_regional_users {
                self.body_payments
                    .as_mut()
                    .expect("regional certificate owns payments")
                    .record_new_arena(&arena, |work, bytes| {
                        debit(&mut self.work_left, &mut self.bytes_left, work, bytes)
                    })?;
            }
            bound[index] = Some(RegionBinding { arena, row_index });
        }
        Ok(BoundPublishedValueRegions {
            layout: self.layout,
            arenas: bound
                .into_iter()
                .map(|region| region.expect("every region was bound").arena)
                .collect(),
        })
    }

    fn prepare_import_seed(
        &mut self,
        pending: Option<&[PendingRegion]>,
    ) -> Result<Option<ImportSeed>, PublishedValueError> {
        let Some(PriorImportUses {
            masks,
            repeated,
            declarations,
            ..
        }) = self.prior_uses.take()
        else {
            return self.prepare_prior_import_seed();
        };
        let repeat_count = repeated.len();
        if repeat_count == 0 {
            return Ok(None);
        }
        let roots = self.prior.len();
        let region_count = self.layout.regions().len();
        let prior_threshold = 2 * region_count + roots + declarations;
        let group_threshold = prior_threshold + 3 * roots;
        let buckets = (2 * repeat_count).next_power_of_two();
        let group_bytes = buckets * (size_of::<(u64, PriorImportGroup)>() + 1)
            + 32
            + size_of::<[usize; u64::BITS as usize]>();
        let sparse = repeated.scan_work() < roots;
        let scan_work = repeated.scan_work().min(roots);
        let group_work = repeat_count + buckets;
        let sparse_coverage_work = if sparse { region_count + buckets } else { 0 };
        let grouping = repeat_count >= 2
            && 2 * scan_work + group_work + sparse_coverage_work + 2 * declarations
                <= self.work_left
            && group_bytes <= self.bytes_left;
        let mut best = None;
        if !grouping {
            if scan_work > self.work_left {
                return Ok(None);
            }
            self.charge_originals(scan_work, 0)?;
            let mut rank = |position| {
                let arena = &self.prior[position];
                rank_prior_seed(
                    &mut best,
                    position,
                    arena,
                    direct_import_records(arena),
                    prior_threshold,
                );
            };
            if sparse {
                repeated.ordinals().for_each(&mut rank);
            } else {
                for (position, mask) in masks.iter().enumerate() {
                    if mask.count_ones() >= 2 {
                        rank(position);
                    }
                }
            }
            return self.bind_prior_import_seed(best);
        }

        self.charge_originals(scan_work + group_work, group_bytes)?;
        let mut groups = fxhash::FxHashMap::<u64, PriorImportGroup>::with_capacity_and_hasher(
            repeat_count,
            Default::default(),
        );
        let mut prior_coverage = [0; u64::BITS as usize];
        let mut observe = |position: usize| -> Result<(), PublishedValueError> {
            let mask = masks[position];
            if mask == 0 {
                return Ok(());
            }
            let arena = &self.prior[position];
            let coverage = sealed_import_coverage(arena);
            if !sparse && let Some(coverage) = coverage {
                debit(
                    &mut self.work_left,
                    &mut self.bytes_left,
                    mask.count_ones() as usize,
                    0,
                )?;
                record_prior_coverage(&mut prior_coverage, mask, coverage);
            }
            if mask.count_ones() < 2 {
                return Ok(());
            }
            let records = direct_import_records(arena);
            rank_prior_seed(&mut best, position, arena, records, prior_threshold);
            let group = groups.entry(mask).or_default();
            group.roots += 1;
            group.records += records;
            if let Some(coverage) = coverage {
                group.sealed_roots += 1;
                group.sealed_coverage += coverage;
                if group.sealed_seed.is_none_or(|(_, prior)| coverage > prior) {
                    group.sealed_seed = Some((position, coverage));
                }
            }
            Ok(())
        };
        if sparse {
            repeated.ordinals().try_for_each(observe)?;
        } else {
            (0..roots).try_for_each(&mut observe)?;
        }

        if sparse {
            let candidates = groups
                .iter()
                .filter(|(mask, group)| {
                    group
                        .candidate_work(mask.count_ones(), group_threshold)
                        .is_some()
                })
                .fold(0, |consumers, (&mask, _)| consumers | mask);
            if candidates == 0 {
                drop(groups);
                drop(masks);
                return self.bind_prior_import_seed(best);
            }
            // Singleton anchors can disqualify a group. Only inspect them
            // once the repeated roots show that a group can pay for itself.
            // Every candidate consumer is still pending at first dispatch.
            self.charge_originals(buckets, 0)?;
            let mut consumers = candidates;
            while consumers != 0 {
                let index = consumers.trailing_zeros() as usize;
                consumers &= consumers - 1;
                let region = match pending {
                    Some(pending) => {
                        &pending[index]
                            .as_ref()
                            .ok_or(PublishedValueError::Invalid(
                                "prior seed consumer already bound",
                            ))?
                            .0
                    }
                    None => &self.regions[index],
                };
                debit(
                    &mut self.work_left,
                    &mut self.bytes_left,
                    1 + region.imports.len(),
                    0,
                )?;
                for import in &*region.imports {
                    if let RegionImport::Prior(id) = *import
                        && let Some(coverage) = sealed_import_coverage(&self.prior[id.index()])
                    {
                        prior_coverage[index] = prior_coverage[index].max(coverage);
                    }
                }
            }
        }
        let mut exact = None;
        let mut deferred_plan = None;
        for (&mask, group) in &groups {
            if group
                .candidate_work(mask.count_ones(), group_threshold)
                .is_none()
            {
                continue;
            }
            // Preserve a stronger exact anchor even if it is reached by
            // only one consumer. The grouped proof starts with this group's
            // strongest member and adds coverage that the same consumers need.
            self.charge_originals(mask.count_ones() as usize, 0)?;
            let strongest = group.strongest_coverage();
            let mut consumers = mask;
            let mut eligible = mask;
            while consumers != 0 {
                let index = consumers.trailing_zeros() as usize;
                if prior_coverage[index] > strongest {
                    eligible &= !(1 << index);
                }
                consumers &= consumers - 1;
            }
            match group.candidate_work(eligible.count_ones(), group_threshold) {
                Some(ImportGroupWork::Direct(work)) => {
                    exact = exact.max(Some((work, mask, eligible)));
                }
                // Retained coverage prices transitive audits. Defer these
                // groups and include only the roots supplying that coverage.
                Some(ImportGroupWork::Sealed(work)) => {
                    deferred_plan = deferred_plan.max(Some((work, mask, eligible)));
                }
                None => {}
            }
        }
        let deferred = exact.is_none();
        let selected = exact.or(deferred_plan);
        let Some((_, root_mask, regions)) = selected else {
            drop(masks);
            drop(groups);
            return self.bind_prior_import_seed(best);
        };
        let sealed_seed = groups[&root_mask].sealed_seed.map(|(position, _)| position);
        drop(groups);
        let plan = ImportGroupPlan {
            regions,
            root_mask,
            masks,
            repeated_roots: sparse.then_some(repeated),
            sealed_seed,
            sealed_only: deferred,
        };
        if deferred {
            return Ok(Some(ImportSeed::DeferredGroup(plan)));
        }
        self.build_grouped_import_seed(plan)
    }

    fn build_grouped_import_seed(
        &mut self,
        ImportGroupPlan {
            regions,
            root_mask,
            mut masks,
            repeated_roots,
            sealed_seed,
            sealed_only,
        }: ImportGroupPlan,
    ) -> Result<Option<ImportSeed>, PublishedValueError> {
        let prior_count = masks.len();
        let scan_work = repeated_roots
            .as_ref()
            .map_or(prior_count, RepeatedPriorImports::scan_work);
        if scan_work > self.work_left {
            return Ok(None);
        }
        self.charge_originals(scan_work, 0)?;
        let byte_debt = BYTE_LIMIT - self.bytes_left;
        let mut proof = PublishedValueArenaBuilder {
            visits: NODE_LIMIT - self.work_left,
            bytes: byte_debt,
            producer_scratch_bytes: byte_debt,
            region_body_payments: self.body_payments.take(),
            keep_region_row_backing_index: true,
            ..PublishedValueArenaBuilder::default()
        };
        proof.track_regional_row_overlaps();
        if let Some(position) = sealed_seed {
            let arena = &self.prior[position];
            proof.regional_work("check sealed group anchor", Some(position), |proof| {
                proof.check_prepaid_arena(arena)
            })?;
            let index = arena
                .0
                .sealed_row_index
                .as_ref()
                .unwrap()
                .clone()
                .owned_proof();
            proof.regional_work("adopt sealed group anchor", Some(position), |proof| {
                proof.audit_first_regional_import(arena, &index)
            })?;
        }
        let audit = |index| -> Result<(), PublishedValueError> {
            let mask: &mut u64 = &mut masks[index];
            if *mask == root_mask && Some(index) != sealed_seed {
                let arena = &self.prior[index];
                if sealed_only && sealed_import_coverage(arena).is_none() {
                    *mask = 0;
                } else {
                    proof.regional_work("build grouped import seed", Some(index), |proof| {
                        proof.audit_prepaid_arena_closure(arena)
                    })?;
                }
            }
            Ok(())
        };
        if let Some(roots) = repeated_roots {
            roots.ordinals().try_for_each(audit)?;
        } else {
            (0..prior_count).try_for_each(audit)?;
        }
        let complete = proof.complete_shape()?;
        let shape = PublicationShape {
            bytes: proof.import_bytes + proof.owner_payload.bytes + proof.shared_payload.bytes,
            visits: retained_fact_refusal::checked_cached_total(
                proof.cached_import_visits(),
                proof.cached_owner_visits(),
                Some(proof.certified_shared_visits),
            )
            .ok_or(PublishedValueError::Invalid("regional import group facts"))?,
            ..complete
        };
        let resident_nodes = proof
            .checked_resident_node_count(0)
            .ok_or(PublishedValueError::Limit("regional resident certificate"))?;
        let index = proof.regional_work(
            "finish grouped import seed",
            None,
            PublishedValueArenaBuilder::finish_regional_import_seed,
        )?;
        self.work_left = NODE_LIMIT - proof.charged_visits();
        self.bytes_left = BYTE_LIMIT - proof.charged_bytes();
        self.body_payments = proof.region_body_payments.take();
        Ok(index.map(|index| {
            ImportSeed::Group(GroupedImportSeed {
                regions,
                root_mask,
                masks,
                shape,
                resident_nodes,
                projection_rows: proof.imported_projection_rows,
                index,
            })
        }))
    }

    fn prepare_prior_import_seed(&mut self) -> Result<Option<ImportSeed>, PublishedValueError> {
        if self.prior.is_empty() || self.regions.len() < 2 {
            return Ok(None);
        }
        let entries = self
            .regions
            .iter()
            .map(|region| region.imports.len())
            .sum::<usize>();
        let planning_work = 2 * self.regions.len() + self.prior.len() + entries;
        let planning_bytes = self.prior.len() * size_of::<bool>();
        if planning_work > self.work_left || planning_bytes > self.bytes_left {
            return Ok(None);
        }
        debit(
            &mut self.work_left,
            &mut self.bytes_left,
            planning_work,
            planning_bytes,
        )?;
        let mut seen = vec![false; self.prior.len()];
        let mut best = None;
        for region in &*self.regions {
            for &import in &*region.imports {
                let RegionImport::Prior(id) = import else {
                    continue;
                };
                let encountered = seen
                    .get_mut(id.index())
                    .ok_or(PublishedValueError::Invalid("regional prior import"))?;
                if !std::mem::replace(encountered, true) {
                    continue;
                }
                let arena = &self.prior[id.index()];
                rank_prior_seed(
                    &mut best,
                    id.index(),
                    arena,
                    direct_import_records(arena),
                    planning_work,
                );
            }
        }
        self.bind_prior_import_seed(best)
    }

    fn bind_prior_import_seed(
        &mut self,
        best: Option<(usize, usize)>,
    ) -> Result<Option<ImportSeed>, PublishedValueError> {
        let Some((position, _)) = best else {
            return Ok(None);
        };
        let id = PublishedImportId::new(position)?;
        let arena = &self.prior[position];
        let byte_debt = BYTE_LIMIT - self.bytes_left;
        let mut proof = PublishedValueArenaBuilder {
            visits: NODE_LIMIT - self.work_left,
            bytes: byte_debt,
            producer_scratch_bytes: byte_debt,
            region_body_payments: self.body_payments.take(),
            keep_region_row_backing_index: true,
            ..PublishedValueArenaBuilder::default()
        };
        proof.track_regional_row_overlaps();
        proof.regional_work("build prior import seed", Some(position), |proof| {
            proof.audit_prepaid_arena_closure(arena)
        })?;
        let index = proof
            .regional_work(
                "finish prior import seed",
                Some(position),
                PublishedValueArenaBuilder::finish_regional_import_seed,
            )?
            .map(|index| ImportSeed::Prior(id, index));
        self.work_left = NODE_LIMIT - proof.charged_visits();
        self.bytes_left = BYTE_LIMIT - proof.charged_bytes();
        self.body_payments = proof.region_body_payments.take();
        Ok(index)
    }
}

fn direct_import_records(arena: &PublishedValueArena) -> usize {
    arena.0.row_backings.len()
        + arena.0.name_rows.len()
        + arena.imports().len()
        + arena.owners().len()
}

fn sealed_import_coverage(arena: &PublishedValueArena) -> Option<usize> {
    let proof = arena.0.sealed_row_index.as_ref()?.proof();
    proof.closure.as_ref()?;
    proof.merge_coverage()
}

fn record_prior_coverage(
    coverage_by_region: &mut [usize; u64::BITS as usize],
    mut consumers: u64,
    coverage: usize,
) {
    while consumers != 0 {
        let index = consumers.trailing_zeros() as usize;
        coverage_by_region[index] = coverage_by_region[index].max(coverage);
        consumers &= consumers - 1;
    }
}

fn rank_prior_seed(
    best: &mut Option<(usize, usize)>,
    position: usize,
    arena: &PublishedValueArena,
    records: usize,
    threshold: usize,
) {
    if records > threshold
        && arena.0.sealed_row_index.is_none()
        && best.is_none_or(|(_, facts)| arena.shape().visits > facts)
    {
        *best = Some((position, arena.shape().visits));
    }
}

impl PublishedValueArenaBuilder {
    fn adopt_rebased_edges(
        &mut self,
        edges: RebasedEdges,
        depset_inputs: Vec<u64>,
    ) -> Result<(), PublishedValueError> {
        self.retain_relocated_bytes(
            edges.packed.relocated_bytes() + depset_inputs.capacity() * size_of::<u64>(),
        )?;
        self.backing_ordinals = edges.ordinals;
        self.relocated_edges = Some(edges.packed);
        self.pack_edge_backing = true;
        self.depset_bit_len = depset_inputs.len() * u64::BITS as usize;
        self.depset_inputs = depset_inputs;
        Ok(())
    }

    pub(super) fn retain_relocated_bytes(
        &mut self,
        bytes: usize,
    ) -> Result<(), PublishedValueError> {
        self.producer_scratch_bytes = self
            .producer_scratch_bytes
            .checked_sub(bytes)
            .ok_or(PublishedValueError::Invalid("relocated backing bytes"))?;
        Ok(())
    }

    fn adopt_rebased_rows(
        &mut self,
        rows: Vec<Option<PublishedNode>>,
    ) -> Result<(), PublishedValueError> {
        let count = rows.len();
        if !self.fits_resident_nodes(count) {
            return Err(PublishedValueError::Limit("nodes"));
        }
        self.producer_scratch().charge_parts(
            count * size_of::<Option<PublishedRootSlot>>(),
            count * crate::analysis_value::published_projection_forecast(),
        )?;
        // Emission paid for the relocated array. That allocation now belongs
        // to the destination, so its certificate includes the array's bytes.
        self.retain_relocated_bytes(count * size_of::<Option<PublishedNode>>())?;
        self.slots.resize(count, None);
        self.rows = rows;
        Ok(())
    }

    fn certify_rebased_rows(
        &mut self,
        sources: &RelocatedSources,
    ) -> Result<(), PublishedValueError> {
        // All the other relocated rows stay in place during each check.
        // File and target views can resolve backings reserved after their row.
        for index in 0..self.rows.len() {
            let id = PublishedNodeId(index as u32);
            let row = self.rows[index]
                .take()
                .ok_or(PublishedValueError::Invalid("missing rebased row"))?;
            match row {
                PublishedNode::Depset(depset) => self.install_rebased_depset(id, depset)?,
                row => self.install_node(id, row, Some(sources))?,
            }
        }
        Ok(())
    }
}

impl BoundPublishedValueRegions {
    pub fn value(
        &self,
        original: PublishedNodeId,
    ) -> Result<PublishedValueRef, PublishedValueError> {
        let (region, local) = self
            .layout
            .location(original)
            .ok_or(PublishedValueError::Invalid("regional original node"))?;
        self.arenas[region].value(local)
    }
}

pub(super) fn debit(
    work_left: &mut usize,
    bytes_left: &mut usize,
    work: usize,
    bytes: usize,
) -> Result<(), PublishedValueError> {
    let work = work_left
        .checked_sub(work)
        .ok_or(PublishedValueError::Limit("region publication visits"))?;
    let bytes = bytes_left
        .checked_sub(bytes)
        .ok_or(PublishedValueError::Limit("region publication bytes"))?;
    *work_left = work;
    *bytes_left = bytes;
    Ok(())
}

const DEPENDENCY_BUCKETS: usize = u64::BITS as usize + 1;

fn dependency_order(
    layout: &PublishedValueRegions,
    work_left: &mut usize,
) -> Result<Vec<u16>, PublishedValueError> {
    let mut sizes = [0; DEPENDENCY_BUCKETS];
    let mut occupied = 0u128;
    for (mask, _) in layout.regions() {
        let rank = mask.count_ones();
        sizes[rank as usize] += 1;
        occupied |= 1 << rank;
    }
    *work_left = work_left
        .checked_sub(occupied.count_ones() as usize)
        .ok_or(PublishedValueError::Limit("region publication visits"))?;
    let mut next = 0;
    while occupied != 0 {
        let rank = u128::BITS - 1 - occupied.leading_zeros();
        occupied ^= 1 << rank;
        let size = &mut sizes[rank as usize];
        let end = next + *size;
        *size = next;
        next = end;
    }
    let mut order = vec![0; next];
    // The checked edge rewrite only allows a cross-region dependency on a
    // strict superset of users, so those destinations always appear first.
    for (index, (mask, _)) in layout.regions().enumerate() {
        let offset = &mut sizes[mask.count_ones() as usize];
        order[*offset] = index as u16;
        *offset += 1;
    }
    Ok(order)
}

#[cfg(test)]
#[test]
fn binding_has_one_fresh_work_allowance_and_keeps_the_prepared_bytes() {
    #[derive(Debug)]
    struct Original;

    impl PublishedOriginalBinding for Original {
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn root_count(&self) -> usize {
            1
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
    }

    let emit = |mut draft: PublishedValueArenaBuilder| {
        let nodes = [0, 1].map(|slot| {
            let node = draft.reserve().unwrap();
            let leaf = draft.none_leaf().unwrap();
            draft.set_node(node, leaf).unwrap();
            draft
                .set_original_slot(node, PublishedRootSlot(slot))
                .unwrap();
            node
        });
        let groups = nodes.each_ref().map(std::slice::from_ref);
        let emitted = draft.emit_regions_for_originals(2, &groups).unwrap();
        let roots = emitted
            .layout()
            .regions()
            .map(|(_, rows)| {
                assert_eq!(rows, 1);
                RegionRootSlots {
                    slots: vec![(PublishedNodeId(0), PublishedRootSlot(0))],
                    root_count: 1,
                    retained_root_records: 1,
                }
            })
            .collect();
        (emitted, roots, nodes)
    };
    let emit_default = || emit(PublishedValueArenaBuilder::new());
    let binding = |_,
                   imports: Arc<[PublishedValueArena]>|
     -> Result<Arc<dyn PublishedOriginalBinding>, PublishedValueError> {
        assert!(imports.is_empty());
        Ok(Arc::new(Original))
    };

    let (mut emitted, roots, nodes) = emit_default();
    let emission_work = NODE_LIMIT - emitted.work_left;
    assert_eq!(
        emitted.charge_originals(emitted.work_left + 1, 0),
        Err(PublishedValueError::Limit("region publication visits"))
    );
    emitted.charge_originals(emitted.work_left, 0).unwrap();
    let bound = emitted.bind(roots, binding).unwrap();
    for node in nodes {
        assert_eq!(
            bound.value(node).unwrap().original_slot(),
            Some(PublishedRootSlot(0))
        );
    }

    // Setup, one occupied dependency rank, and five certification visits
    // for each of the two independent scalar regions.
    let work = 3 * 2 + DEPENDENCY_BUCKETS + 1 + 2 * 5;
    let mut configured = PublishedValueArenaBuilder::new_configured_capture();
    for _ in 0..=NODE_LIMIT {
        configured.charge_visit().unwrap();
    }
    let expected_remaining = configured.producer_work_limit() - NODE_LIMIT - 1 - emission_work;
    let (mut emitted, roots, _) = emit(configured);
    assert!(expected_remaining > 0);
    assert_eq!(emitted.work_left, expected_remaining);
    assert_eq!(
        emitted.charge_originals(expected_remaining + 1, 0),
        Err(PublishedValueError::Limit("region publication visits"))
    );
    emitted.charge_originals(expected_remaining, 0).unwrap();
    assert_eq!(emitted.work_left, 0);
    assert!(emitted.bind_with_work(work, roots, binding).is_ok());

    let (emitted, roots, _) = emit_default();
    assert!(emitted.bind_with_work(work, roots, binding).is_ok());
    let (emitted, roots, _) = emit_default();
    let mut bound_regions = 0;
    let result = emitted.bind_with_work(work - 1, roots, |index, imports| {
        bound_regions += 1;
        binding(index, imports)
    });
    assert!(matches!(
        result,
        Err(PublishedValueError::RetainedCertificateWork(_))
    ));
    assert_eq!(bound_regions, 1);

    let (mut emitted, roots, _) = emit_default();
    emitted.charge_originals(0, emitted.bytes_left).unwrap();
    assert!(matches!(
        emitted.bind(roots, binding),
        Err(PublishedValueError::Limit("region publication bytes"))
    ));
}

#[cfg(test)]
#[test]
fn dependency_order_charges_occupied_ranks_and_keeps_ties_in_placement_order() {
    let layout = PublishedValueRegions::assign(
        &[0, 3, 6, u64::MAX, 1, 15],
        u64::BITS as usize,
        &mut |_, _| Ok(()),
    )
    .unwrap();
    let mut work = 4;
    assert!(matches!(
        dependency_order(&layout, &mut work),
        Err(PublishedValueError::Limit("region publication visits"))
    ));
    assert_eq!(work, 4);
    work = 5;
    assert_eq!(
        dependency_order(&layout, &mut work).unwrap(),
        [3, 5, 1, 2, 4, 0]
    );
    assert_eq!(work, 0);
}

#[cfg(test)]
#[test]
fn moving_emitted_edge_buffers_reuses_their_admission() {
    let mut writer = crate::published_value::edge_backing::RegionalEdgeWriter::new(1, 0);
    let mut edge_bytes = 0;
    writer
        .reserve_span(8, &mut |_, bytes| {
            edge_bytes += bytes;
            Ok(())
        })
        .unwrap();
    for _ in 0..8 {
        writer
            .push(PublishedEdge::Local(PublishedNodeId(0)))
            .unwrap();
    }
    let (packed, ordinals) = writer.finish();
    let depset_inputs = Vec::<u64>::with_capacity(4);
    let admitted = edge_bytes + depset_inputs.capacity() * size_of::<u64>();
    let mut child = PublishedValueArenaBuilder::new();
    child.producer_scratch().charge_bytes(admitted).unwrap();
    child
        .adopt_rebased_edges(RebasedEdges { packed, ordinals }, depset_inputs)
        .unwrap();
    assert_eq!(child.charged_bytes(), admitted);
    assert_eq!(child.producer_scratch_bytes, 0);
    assert_eq!(child.local_shape().edges, 8);
    assert_eq!(child.complete_shape().unwrap().edges, 8);
}

#[cfg(test)]
#[test]
fn region_emission_places_rows_without_packing_the_original_slot_table() {
    let emit = |gap: usize| {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.track_retention_regions().unwrap();
        let mut nodes = Vec::new();
        for index in 0..64 {
            let node = draft.reserve().unwrap();
            let leaf = draft.none_leaf().unwrap();
            draft.set_node(node, leaf).unwrap();
            let slot = PublishedRootSlot::new(index + gap * (index / 8)).unwrap();
            draft.set_original_slot(node, slot).unwrap();
            nodes.push(node);
        }
        let emitted = draft.emit_regions_for_originals(71, &[&nodes]).unwrap();
        let locations = nodes
            .iter()
            .map(|node| emitted.layout().location(*node).unwrap())
            .collect::<Vec<_>>();
        (emitted.work_left, emitted.bytes_left, locations)
    };
    assert_eq!(emit(0), emit(1));
}

#[cfg(test)]
fn source_rows(prefix: &str, count: usize, keep_index: bool) -> PublishedValueArena {
    source_rows_in(PublishedValueArenaBuilder::new(), prefix, count, keep_index)
}

#[cfg(test)]
fn source_rows_in(
    mut builder: PublishedValueArenaBuilder,
    prefix: &str,
    count: usize,
    keep_index: bool,
) -> PublishedValueArena {
    use slug_identity_v2::CanonicalLabel;

    use super::import_accounting::tests::finish;

    if keep_index {
        builder.track_regional_row_overlaps();
        builder.keep_region_row_backing_index = true;
    }
    for index in 0..count {
        let node = builder.reserve().unwrap();
        let file = CanonicalLabel::parse(&format!("@@//pkg:{prefix}{index}")).unwrap();
        let value = crate::AnalysisValue::artifact(crate::AnalysisArtifact::Source(file));
        builder.set_source_artifact(node, &value).unwrap();
        builder
            .set_original_slot(node, PublishedRootSlot::new(index).unwrap())
            .unwrap();
    }
    finish(builder).unwrap()
}

#[cfg(test)]
#[test]
fn grouped_import_seed_reuses_only_the_common_roots() {
    let fresh_work = grouped_import_seed_work(false);
    let sealed_work = grouped_import_seed_work(true);
    assert!(sealed_work < fresh_work);
}

#[cfg(test)]
#[test]
fn sparse_consumers_share_one_deferred_proof() {
    use super::import_accounting::tests::finish;

    #[derive(Debug)]
    struct Original(Arc<[PublishedValueArena]>);
    impl PublishedOriginalBinding for Original {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn root_count(&self) -> usize {
            1
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &self.0
        }
    }

    let list = |draft: &mut PublishedValueArenaBuilder, imports: &[PublishedImportId]| {
        let edges: Vec<_> = imports
            .iter()
            .map(|&arena| PublishedEdge::Imported {
                arena,
                node: PublishedNodeId(0),
            })
            .collect();
        let edges = draft.append_edges(&edges).unwrap();
        let node = draft.reserve().unwrap();
        draft.set_node(node, PublishedNode::List(edges)).unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
            .unwrap();
        node
    };
    let arenas = ["first", "second"].map(|prefix| {
        let mut wrapper = PublishedValueArenaBuilder::new();
        wrapper.track_regional_row_overlaps();
        wrapper.keep_region_row_backing_index = true;
        let prior = wrapper.import(source_rows(prefix, 64, false)).unwrap();
        list(&mut wrapper, &[prior]);
        finish(wrapper).unwrap()
    });
    let isolated: Vec<_> = (0..6)
        .map(|index| source_rows(&format!("isolated{index}"), 1, false))
        .collect();
    let unsealed = source_rows("unsealed", 1, false);
    let emit = |stronger: Option<PublishedValueArena>| {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.track_retention_regions().unwrap();
        let mut imports = arenas
            .each_ref()
            .map(|arena| draft.import(arena.clone()).unwrap())
            .to_vec();
        imports.push(draft.import(unsealed.clone()).unwrap());
        let mut first = imports.clone();
        first.extend(
            isolated
                .iter()
                .map(|arena| draft.import(arena.clone()).unwrap()),
        );
        if let Some(stronger) = stronger {
            first.push(draft.import(stronger).unwrap());
        }
        let roots = [[list(&mut draft, &first)], [list(&mut draft, &imports)]];
        draft
            .emit_regions_for_originals(2, &roots.each_ref().map(|group| group.as_slice()))
            .unwrap()
    };
    let build = |dense| {
        let mut preview = emit(None);
        let Some(ImportSeed::DeferredGroup(mut plan)) = preview.prepare_import_seed(None).unwrap()
        else {
            panic!("expected a deferred group");
        };
        assert!(plan.repeated_roots.as_ref().unwrap().ordinals().eq(0..3));
        if dense {
            plan.repeated_roots = None;
        }
        let before = preview.work_left;
        let Some(ImportSeed::Group(seed)) = preview.build_grouped_import_seed(plan).unwrap() else {
            panic!("expected a paid group");
        };
        assert!((0..2).all(|index| seed.covers(PublishedImportId(index))));
        assert!((2..9).all(|index| !seed.covers(PublishedImportId(index))));
        let shape = seed.shape;
        (
            before - preview.work_left,
            (
                shape.nodes,
                shape.edges,
                shape.bytes,
                shape.visits,
                shape.depth,
            ),
        )
    };
    let (sparse_work, sparse_shape) = build(false);
    let (dense_work, dense_shape) = build(true);
    assert_eq!(dense_work - sparse_work, isolated.len() - 1);
    assert_eq!(sparse_shape, dense_shape);
    let roots = [0, 1].map(|_| RegionRootSlots {
        slots: vec![(PublishedNodeId(0), PublishedRootSlot::new(0).unwrap())],
        root_count: 1,
        retained_root_records: 1,
    });
    let bound = emit(None)
        .bind(Box::new(roots), |_, imports| {
            Ok(Arc::new(Original(imports)))
        })
        .unwrap();
    let prefix = |arena: &PublishedValueArena| {
        arena
            .0
            .sealed_row_index
            .as_ref()
            .unwrap()
            .proof()
            .previous
            .as_ref()
            .unwrap()
            .lookup
            .clone()
    };
    assert_eq!(bound.arenas.len(), 2);
    assert!(Arc::ptr_eq(
        &prefix(&bound.arenas[0]),
        &prefix(&bound.arenas[1])
    ));
    let strongest = source_rows("stronger", 192, true);
    assert!(
        emit(Some(strongest))
            .prepare_import_seed(None)
            .unwrap()
            .is_none()
    );
}

#[cfg(test)]
fn grouped_import_seed_work(keep_index: bool) -> usize {
    let donor = |prefix, rows, keep_index| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder
            .charge_storage(crate::DepsetStorageCharge {
                nodes: NODE_LIMIT / 2,
                ..Default::default()
            })
            .unwrap();
        source_rows_in(builder, prefix, rows, keep_index)
    };
    let arenas = [
        donor("first", 128, keep_index),
        donor("second", 40, false),
        source_rows("separate", 40, false),
    ];
    assert_eq!(arenas[0].0.sealed_row_index.is_some(), keep_index);
    if let Some(index) = &arenas[0].0.sealed_row_index {
        let freshly_checked = donor("first", 128, false);
        let (scratch, guards) = index.proof().sealed_storage_bytes().unwrap();
        assert!(
            arenas[0].0.local_shape.bytes >= freshly_checked.0.local_shape.bytes + scratch + guards
        );
        assert_eq!(arenas[0].shape().visits, freshly_checked.shape().visits);
    }
    let mut draft = PublishedValueArenaBuilder::new();
    draft.track_retention_regions().unwrap();
    let ids = arenas
        .each_ref()
        .map(|arena| draft.import(arena.clone()).unwrap());
    let groups = [&ids[..], &ids[..2]].map(|imports| {
        let edges = imports
            .iter()
            .map(|&arena| PublishedEdge::Imported {
                arena,
                node: PublishedNodeId(0),
            })
            .collect::<Vec<_>>();
        let node = draft.reserve().unwrap();
        let edges = draft.append_edges(&edges).unwrap();
        draft.set_node(node, PublishedNode::List(edges)).unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
            .unwrap();
        [node]
    });
    let roots = groups.each_ref().map(|group| group.as_slice());
    let mut emitted = draft
        .emit_regions_for_originals(groups.len(), &roots)
        .unwrap();
    let Some(ImportSeed::Group(seed)) = emitted.prepare_import_seed(None).unwrap() else {
        panic!("expected a grouped import seed");
    };
    if let Some(index) = &arenas[0].0.sealed_row_index {
        let prior = seed.index.previous.as_ref().unwrap();
        assert_eq!(
            prior.arena.as_ref().unwrap().identity(),
            arenas[0].identity()
        );
        assert!(std::ptr::eq(prior.lookup.as_ref(), index.proof()));
    }
    let shared = |group: &[PublishedNodeId]| 1 << emitted.layout().location(group[0]).unwrap().0;
    assert_eq!(seed.regions, shared(roots[0]) | shared(roots[1]));
    assert!(seed.covers(ids[0]));
    assert!(seed.covers(ids[1]));
    assert!(!seed.covers(ids[2]));
    assert!(seed.resident_nodes > NODE_LIMIT);
    let (scratch, guards) = seed.index.sealed_storage_bytes().unwrap();
    let prefix_bytes = scratch + guards;

    enum Audit {
        Ordinary,
        Prepaid,
        Grouped,
    }
    let freeze = |audit, retain| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder.track_regional_row_overlaps();
        builder.keep_region_row_backing_index = retain;
        match audit {
            Audit::Ordinary => {
                for arena in &arenas {
                    builder.import(arena.clone()).unwrap();
                }
            }
            Audit::Prepaid => {
                let mut paying = PublishedValueArenaBuilder::new();
                paying.track_retention_regions().unwrap();
                for arena in &arenas {
                    paying.import(arena.clone()).unwrap();
                }
                builder.region_body_payments = Some(paying.take_region_body_payments().unwrap());
                builder
                    .producer_scratch()
                    .charge_bytes(paying.charged_bytes())
                    .unwrap();
                for arena in &arenas {
                    builder.audit_prepaid_arena_closure(arena).unwrap();
                    builder.register_import(arena).unwrap();
                }
            }
            Audit::Grouped => {
                builder
                    .producer_scratch()
                    .charge_bytes(seed.shape.bytes + prefix_bytes)
                    .unwrap();
                for arena in &arenas[..2] {
                    builder.register_import(arena).unwrap();
                }
                builder
                    .audit_grouped_regional_import(
                        &seed.index,
                        seed.shape,
                        seed.resident_nodes,
                        seed.projection_rows,
                    )
                    .unwrap();
                builder.import(arenas[2].clone()).unwrap();
            }
        }
        let row = builder.none_leaf().unwrap();
        builder
            .producer_scratch()
            .charge_bytes(size_of::<Option<PublishedNode>>())
            .unwrap();
        builder.adopt_rebased_rows(vec![Some(row)]).unwrap();
        builder
            .set_original_slot(PublishedNodeId(0), PublishedRootSlot(0))
            .unwrap();
        let sources = builder.take_relocated_sources();
        builder.certify_rebased_rows(&sources).unwrap();
        builder.prepare_for_originals(1, 1).unwrap()
    };
    let seeded = freeze(Audit::Grouped, false);
    let regular = freeze(Audit::Ordinary, false);
    let prepaid = freeze(Audit::Prepaid, false);
    let promoted = freeze(Audit::Grouped, true);
    let retained = promoted.storage.sealed_row_index.as_ref().unwrap();
    let previous = retained.proof().previous.as_ref().unwrap();
    assert!(previous.arena.is_none());
    assert!(Arc::ptr_eq(&previous.lookup, &seed.index));
    assert!(promoted.storage.local_shape.bytes >= prefix_bytes);
    let dimensions =
        |shape: PublicationShape| (shape.nodes, shape.edges, shape.visits, shape.depth);
    let expected_residents = 1 + arenas
        .iter()
        .map(|arena| arena.0.resident_nodes)
        .sum::<u32>();
    let expected_projection_rows = 1 + arenas.iter().map(|arena| arena.0.rows.len()).sum::<usize>();
    for prepared in [&regular, &prepaid, &seeded, &promoted] {
        assert_eq!(
            dimensions(prepared.storage.shape),
            dimensions(regular.storage.shape)
        );
        assert_eq!(prepared.storage.resident_nodes, expected_residents);
        assert_eq!(prepared.storage.projection_rows, expected_projection_rows);
        assert!(
            prepared
                .imported_arenas()
                .iter()
                .map(PublishedValueArena::identity)
                .eq(arenas.iter().map(PublishedValueArena::identity))
        );
    }
    assert!(seeded.preparation_cost.0 < regular.preparation_cost.0);
    NODE_LIMIT - emitted.work_left
}

#[cfg(test)]
#[test]
fn repeated_prior_import_seeds_the_exact_regional_closure() {
    use slug_identity_v2::CanonicalLabel;

    use super::import_accounting::tests::finish;

    let mut prior = PublishedValueArenaBuilder::new();
    let descendant = source_rows("descendant", 4, false);
    prior.import(descendant.clone()).unwrap();
    let mut artifacts = Vec::new();
    for index in 0..32 {
        let value = crate::AnalysisValue::artifact(crate::AnalysisArtifact::Source(
            CanonicalLabel::parse(&format!("@@//pkg:file{index}")).unwrap(),
        ));
        let node = prior.reserve().unwrap();
        prior.set_source_artifact(node, &value).unwrap();
        prior
            .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
            .unwrap();
        artifacts.push(value);
    }
    let prior = finish(prior).unwrap();
    let mut input = PublishedValueArenaBuilder::new();
    input.track_retention_regions().unwrap();
    let import = input.import(prior.clone()).unwrap();
    let roots = [0, 1].map(|index| {
        let view = input
            .append_edges(&[PublishedEdge::Imported {
                arena: import,
                node: PublishedNodeId(index),
            }])
            .unwrap();
        let root = input.reserve().unwrap();
        input.set_node(root, PublishedNode::List(view)).unwrap();
        input
            .set_original_slot(root, PublishedRootSlot::new(root.index()).unwrap())
            .unwrap();
        root
    });
    let groups = roots.each_ref().map(std::slice::from_ref);
    let mut draft = input
        .emit_regions_for_originals(roots.len(), &groups)
        .unwrap();
    let Some(ImportSeed::Prior(id, index)) = draft.prepare_import_seed(None).unwrap() else {
        panic!("expected a prior import seed");
    };
    assert_eq!(id, import);

    let prepare = |seed: bool| {
        let mut region = PublishedValueArenaBuilder::new();
        region.track_regional_row_overlaps();
        region.register_import(&prior).unwrap();
        if seed {
            region.audit_first_regional_import(&prior, &index).unwrap();
        } else {
            region.audit_arena_closure(&prior, 0).unwrap();
        }
        // A local source row must still match its inherited body proof.
        let local = region.reserve().unwrap();
        region.set_source_artifact(local, &artifacts[0]).unwrap();
        region
            .set_original_slot(local, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        region.prepare_for_originals(1, 1).unwrap()
    };
    let naive = prepare(false);
    let seeded = prepare(true);
    let projection_rows = 1 + prior.0.rows.len() + descendant.0.rows.len();
    assert_eq!(naive.storage.projection_rows, projection_rows);
    assert_eq!(seeded.storage.projection_rows, projection_rows);
    assert_eq!(seeded.storage.shape.visits, naive.storage.shape.visits);
    assert_eq!(seeded.storage.shape.nodes, naive.storage.shape.nodes);
    assert_eq!(seeded.storage.shape.depth, naive.storage.shape.depth);
    assert_eq!(seeded.imported_arenas()[0].identity(), prior.identity());
    assert!(seeded.preparation_cost.0 < naive.preparation_cost.0);
}

#[cfg(test)]
#[test]
fn single_use_priors_need_no_seed_scan() {
    let mut draft = PublishedValueArenaBuilder::new();
    draft.track_retention_regions().unwrap();
    let roots = ["first", "second"].map(|prefix| {
        let arena = draft.import(source_rows(prefix, 1, false)).unwrap();
        let edges = draft
            .append_edges(&[PublishedEdge::Imported {
                arena,
                node: PublishedNodeId(0),
            }])
            .unwrap();
        let node = draft.reserve().unwrap();
        draft.set_node(node, PublishedNode::List(edges)).unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
            .unwrap();
        [node]
    });
    let groups = roots.each_ref().map(|group| group.as_slice());
    let mut emitted = draft.emit_regions_for_originals(2, &groups).unwrap();
    let work = emitted.work_left;
    let bytes = emitted.bytes_left;
    assert!(emitted.prepare_import_seed(None).unwrap().is_none());
    assert_eq!(emitted.work_left, work);
    assert_eq!(bytes, emitted.bytes_left);
}

#[cfg(test)]
#[test]
fn sparse_prior_ranking_fits_without_scanning_unrelated_imports() {
    for (allowance, spent, grouping) in [(5, 5, false), (4, 0, false), (4096, 11, true)] {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.track_retention_regions().unwrap();
        let priors = (0..130)
            .map(|index| {
                draft
                    .import(source_rows(&format!("prior{index}"), 1, false))
                    .unwrap()
            })
            .collect::<Vec<_>>();
        let roots = [[0, 63, 64], [129, 64, 63]].map(|coordinates| {
            let edges = coordinates.map(|index| PublishedEdge::Imported {
                arena: priors[index],
                node: PublishedNodeId(0),
            });
            let edges = draft.append_edges(&edges).unwrap();
            let root = draft.reserve().unwrap();
            draft.set_node(root, PublishedNode::List(edges)).unwrap();
            draft
                .set_original_slot(root, PublishedRootSlot(root.0))
                .unwrap();
            [root]
        });
        let groups = roots.each_ref().map(|group| group.as_slice());
        let mut emitted = draft.emit_regions_for_originals(2, &groups).unwrap();
        let uses = emitted.prior_uses.as_ref().unwrap();
        assert!(uses.repeated.ordinals().eq([63, 64]));
        assert_eq!(uses.repeated.scan_work(), 5);
        let bytes = emitted.bytes_left;
        emitted.work_left = allowance;
        assert!(emitted.prepare_import_seed(None).unwrap().is_none());
        assert_eq!(emitted.work_left, allowance - spent);
        if grouping {
            assert!(emitted.bytes_left < bytes);
        } else {
            assert_eq!(emitted.bytes_left, bytes);
        }
    }
}

#[cfg(test)]
#[test]
fn independent_region_binds_before_repeated_prior_seed_planning() {
    let mut draft = PublishedValueArenaBuilder::new();
    draft.track_retention_regions().unwrap();
    let empty = draft.append_edges(&[]).unwrap();
    let shared = draft.reserve().unwrap();
    draft.set_node(shared, PublishedNode::List(empty)).unwrap();
    draft
        .set_original_slot(shared, PublishedRootSlot(0))
        .unwrap();

    let priors =
        ["first", "second"].map(|prefix| draft.import(source_rows(prefix, 128, false)).unwrap());
    let roots = [1, 2].map(|slot| {
        let edges = draft
            .append_edges(&[
                PublishedEdge::Local(shared),
                PublishedEdge::Imported {
                    arena: priors[0],
                    node: PublishedNodeId(0),
                },
                PublishedEdge::Imported {
                    arena: priors[1],
                    node: PublishedNodeId(0),
                },
            ])
            .unwrap();
        let root = draft.reserve().unwrap();
        draft.set_node(root, PublishedNode::List(edges)).unwrap();
        draft
            .set_original_slot(root, PublishedRootSlot(slot))
            .unwrap();
        root
    });
    let groups = roots.each_ref().map(std::slice::from_ref);
    let emitted = draft.emit_regions_for_originals(3, &groups).unwrap();
    let (shared_group, _) = emitted.layout().location(shared).unwrap();
    let uses = emitted.prior_uses.as_ref().unwrap();
    assert_eq!(uses.repeated.len(), 2);
    assert_eq!(uses.repeated_consumers.count_ones(), 2);
    assert_eq!(uses.repeated_consumers & (1 << shared_group), 0);

    let slots: Box<_> = emitted
        .layout()
        .regions()
        .map(|(_, rows)| {
            assert_eq!(rows, 1);
            RegionRootSlots {
                slots: vec![(PublishedNodeId(0), PublishedRootSlot(0))],
                root_count: 1,
                retained_root_records: 1,
            }
        })
        .collect();
    // Fit the independent bind with only 40 visits after binder setup.
    // Even one of the 128-row prior proofs cannot fit that allowance.
    let work = 3 * slots.len() + DEPENDENCY_BUCKETS + 2 + 40;
    let stop = PublishedValueError::Invalid("independent region bound");
    let result = emitted.bind_with_work(work, slots, |index, imports| {
        assert_eq!(index, shared_group);
        assert!(imports.is_empty());
        Err(stop.clone())
    });
    assert_eq!(result.err(), Some(stop));
}
