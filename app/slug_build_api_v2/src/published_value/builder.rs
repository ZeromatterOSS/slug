use self::backing_accounting::ClosureKey;
use self::edge_refusal::EdgeDebit;
use super::depset_backing::SuccessorSummary;
use super::edge_backing::EdgeBackingOrdinals;
use super::edge_backing::EdgeView;
use super::edge_backing::PackedEdgeWords;
use super::edge_pages::EdgePages;
use super::rows::NativeCertificate;
use super::shared_slices::PackingWork;
use super::*;
use crate::AnalysisValue;
use crate::FilesToRunProvider;

const SOURCE_REFERENCE_BYTES: usize = 2 * std::mem::size_of::<CallableSourceAuthority>()
    + 3 * std::mem::size_of::<(usize, source_preparation::SourceUse)>();
const CONFIGURED_CAPTURE_WORK_LIMIT: usize = 131_072;

#[derive(Debug)]
struct AuditedConfiguration {
    bytes: Arc<[u8]>,
    owner_fact: bool,
}

#[derive(Debug)]
struct AuditedProjection {
    _guard: AnalysisValue,
    height: usize,
}

#[derive(Debug, Default)]
pub struct PublishedValueArenaBuilder {
    rows: Vec<Option<PublishedNode>>,
    capture_regions: Option<Box<capture_regions::CapturedRegions>>,
    region_body_payments: Option<Box<region_body_accounting::RegionBodyPayments>>,
    regional_compaction_share: usize,
    row_facts: retained_facts::DraftRows,
    source_artifact_rows: fxhash::FxHashMap<usize, source_artifacts::SourceOccurrences>,
    row_counts: packed_rows::RowCounts,
    edges: Vec<PublishedEdge>,
    edge_storage: Option<Arc<PackedEdgeStorage>>,
    pack_edge_backing: bool,
    relocated_edges: Option<PackedEdgeWords>,
    backing_ordinals: EdgeBackingOrdinals,
    depset_inputs: Vec<u64>,
    depset_bit_len: usize,
    imports: Vec<PublishedValueArena>,
    max_import_rows: usize,
    import_lookup: fxhash::FxHashMap<PublishedArenaIdentity, PublishedImportId>,
    slots: Vec<Option<PublishedRootSlot>>,
    bytes: usize,
    // Classified subset of local construction bytes; never a live-budget refund.
    producer_scratch_bytes: usize,
    failed_budget: bool,
    producer_visit_refusal: Option<&'static std::panic::Location<'static>>,
    configured_capture_work: bool,
    // Legacy total includes producer work and full certified owner/shared facts.
    visits: usize,
    // Lookup and traversal work in the prior-owner, arena and shared-input DAG.
    closure_walk_visits: usize,
    // Subset of shared_payload.visits whose replay was certified by Owner::new.
    certified_shared_visits: usize,
    strict_shared_audit: bool,
    pub(super) owner_audit: bool,
    inline_edges: usize,
    containment_references: usize,
    owner_edges: usize,
    owner_nodes: usize,
    maximum_depth: usize,
    closure_depth: usize,
    retained_root_depth: usize,
    owner_payload: PublicationShape,
    shared_payload: PublicationShape,
    shared_seen: fxhash::FxHashMap<usize, SharedPublicationInput>,
    // Addresses remain guarded by the exact borrowed root/parent until the
    // postorder owning memo commits. Never a semantic identity or certificate.
    shared_active: fxhash::FxHashSet<usize>,
    shared_active_scratch_bytes: usize,
    owner_roots: Vec<FunctionEvaluationOwner>,
    owner_active: fxhash::FxHashSet<usize>,
    arena_active: fxhash::FxHashSet<PublishedArenaIdentity>,
    import_depth: usize,
    owner_seen: fxhash::FxHashMap<usize, owner_accounting::SeenOwner>,
    // Each key is guarded by sources.
    source_seen: fxhash::FxHashMap<usize, source_preparation::SourceUse>,
    sources: Vec<CallableSourceAuthority>,
    closure_seen: fxhash::FxHashMap<PublishedArenaIdentity, ()>,
    imported_nodes: usize,
    imported_projection_rows: usize,
    imported_resident_nodes: usize,
    imported_edges: usize,
    import_bytes: usize,
    import_visits: usize,
    feature_atoms: Vec<PublishedNodeId>,
    keep_region_row_backing_index: bool,
    local_row_backings: row_backing_accounting::LocalRowBackings,
    name_tables: name_tables::LocalNameTables,
    retained_backings: backing_accounting::RetainedBackings,
    owner_backing_draft: owner_runfiles::OwnerBackingDraft,
    owner_file_stores: owner_file_stores::OwnerFileStores,
    configuration_backings: fxhash::FxHashMap<usize, AuditedConfiguration>,
    configuration_body_bytes: usize,
    configuration_scratch_bytes: usize,
    owner_projections: fxhash::FxHashMap<usize, AuditedProjection>,
    owner_projection_scratch_bytes: usize,
    owner_projection_nesting: usize,
    strict_replayed_visits: Option<usize>,
    feature_models: feature_proof::FeatureModelAudits,
    source_preparations: source_preparation::SourcePreparations,
}
impl PublishedValueArenaBuilder {
    fn admit_row_packing(
        &mut self,
        shared: &mut backing_accounting::SharedBackingReuse,
        optional_work: usize,
        local_facts: usize,
        facts: Option<usize>,
    ) -> Result<Option<packed_rows::PreparedRowPacking>, PublishedValueError> {
        let rows = self.rows.len();
        let literals = self.row_counts.literals;
        let mut literal_storage = None;
        if let Some(storage) = self.edge_storage.clone() {
            let candidate = |(templates, files)| {
                let descriptors = literals + templates;
                if descriptors + files <= 1 {
                    return None;
                }
                let groups = literal_rows::LiteralDraft::group_limit(literals, templates);
                let scratch =
                    literal_rows::LiteralDraft::scratch_bytes(rows, literals, templates, files);
                let limit = self
                    .packed_backing_work_left(scratch, groups)?
                    .min(optional_work);
                let minimum = literal_rows::LiteralDraft::attempt_work(rows, descriptors, files);
                (minimum <= limit).then_some((templates, files, scratch, limit))
            };
            let templates = self.row_counts.templates;
            let files = self.row_counts.derived_files;
            if let Some((templates, files, scratch, limit)) =
                [(templates, files), (templates, 0), (0, files), (0, 0)]
                    .into_iter()
                    .find_map(candidate)
            {
                self.producer_scratch().charge_bytes(scratch)?;
                let work = PackingWork::new(limit);
                let draft = literal_rows::LiteralDraft::inspect(
                    &self.rows, literals, templates, files, &work,
                );
                for _ in 0..limit - work.remaining() {
                    self.charge_visit()?;
                }
                if let Some(draft) = draft
                    && self.packed_backings_fit(0, draft.bytes, draft.page_bound)
                {
                    let groups = draft.page_bound;
                    let page_bytes = draft.bytes;
                    self.charge_bytes(page_bytes)?;
                    let available = work.remaining().min(
                        self.packed_backing_work_left(0, groups)
                            .expect("descriptor backing admission forecast"),
                    );
                    let seal_work = PackingWork::new(available);
                    let selected = draft.seal(&self.rows, &storage.literals, &seal_work);
                    for _ in 0..available - seal_work.remaining() {
                        self.charge_visit()?;
                    }
                    let mut retained = 0;
                    if let Some(selected) = selected
                        && let Some(layout) = packed_rows::RowPacking::select(
                            rows,
                            self.row_counts,
                            BYTE_LIMIT - self.charged_bytes() + selected.bytes,
                            Some(&selected),
                        )
                        && self.packed_backings_fit(0, layout.bytes() - selected.bytes, groups)
                        && layout.retained_records(local_facts) <= RETAINED_FACT_LIMIT
                        && facts.is_some_and(|facts| {
                            layout.retained_records(facts) <= facts.max(RETAINED_CLOSURE_FACT_LIMIT)
                        })
                    {
                        retained = selected.bytes;
                        self.charge_bytes(layout.bytes() - retained)?;
                        self.admit_literal_backings(&selected.pages, shared)?;
                        literal_storage = Some(packed_rows::PreparedRowPacking {
                            layout,
                            literal_codes: selected.codes,
                            literals: selected.pages.into_boxed_slice(),
                        });
                    }
                    self.producer_scratch_bytes += page_bytes - retained;
                }
            }
        }
        let packing = if let Some(packing) = literal_storage {
            packing
        } else if let Some(layout) = packed_rows::RowPacking::select(
            rows,
            self.row_counts,
            BYTE_LIMIT - self.charged_bytes(),
            None,
        ) && layout.retained_records(local_facts) <= RETAINED_FACT_LIMIT
        {
            self.charge_bytes(layout.bytes())?;
            packed_rows::PreparedRowPacking {
                layout,
                literal_codes: Box::default(),
                literals: Box::default(),
            }
        } else {
            return Ok(None);
        };
        // The prepaid row move emits the packed descriptors and rank index.
        // Both allocations stay charged until the draft rows are released.
        self.producer_scratch_bytes += rows * std::mem::size_of::<PublishedNode>();
        Ok(Some(packing))
    }

    fn edge_view(&self) -> EdgeView<'_> {
        self.relocated_edges
            .as_ref()
            .map_or(EdgeView::Stored(&self.edges), EdgeView::Packed)
    }

    #[doc(hidden)]
    pub fn use_packed_edge_storage(&mut self, storage: Option<Arc<PackedEdgeStorage>>) {
        self.edge_storage = storage;
    }

    #[doc(hidden)]
    pub const fn source_reference_storage_bytes() -> usize {
        SOURCE_REFERENCE_BYTES
    }

    pub fn owners(&self) -> &[FunctionEvaluationOwner] {
        &self.owner_roots
    }
    pub fn charged_local_bytes(&self) -> usize {
        self.bytes - self.import_bytes
    }
    pub fn charged_bytes(&self) -> usize {
        self.bytes
    }
    /// Producer work, excluding successfully certified owner/shared body facts.
    pub fn charged_visits(&self) -> usize {
        self.checked_producer_work()
            .expect("certified body visits are included in the legacy total")
    }
    fn checked_producer_work(&self) -> Option<usize> {
        if self.certified_shared_visits > self.shared_payload.visits {
            return None;
        }
        self.visits
            .checked_sub(self.owner_payload.visits)
            .and_then(|work| work.checked_sub(self.certified_shared_visits))
    }
    // Closure lookup work is paid by the producer and carries no body facts.
    fn direct_visits(&self) -> usize {
        self.visits - self.closure_walk_visits
    }
    fn native_audit_facts(&self) -> usize {
        self.direct_visits() + self.strict_replayed_visits.unwrap_or_default()
    }
    fn checked_cached_visits(&self) -> Option<usize> {
        retained_fact_refusal::checked_cached_total(
            self.cached_import_visits(),
            self.cached_owner_visits(),
            Some(self.certified_shared_visits),
        )
    }
    pub fn new() -> Self {
        Self::default()
    }
    /// Use the configured capture and emission work bank. Arena coordinates
    /// and each strict native body retain their original bounds.
    pub fn new_configured_capture() -> Self {
        Self {
            configured_capture_work: true,
            ..Self::default()
        }
    }

    pub(super) fn producer_work_limit(&self) -> usize {
        if self.configured_capture_work {
            CONFIGURED_CAPTURE_WORK_LIMIT
        } else {
            NODE_LIMIT
        }
    }

    /// Producer allowance remaining in the current construction phase.
    pub fn remaining_producer_work(&self) -> usize {
        self.producer_work_limit()
            .saturating_sub(self.charged_visits())
    }

    pub(in crate::published_value) fn new_strict_shared_audit() -> Self {
        Self {
            strict_shared_audit: true,
            ..Self::default()
        }
    }
    pub fn node(&self, id: PublishedNodeId) -> Result<&PublishedNode, PublishedValueError> {
        self.rows
            .get(id.index())
            .and_then(Option::as_ref)
            .ok_or(PublishedValueError::Invalid("incomplete node"))
    }
    pub fn value_type(
        &self,
        id: PublishedNodeId,
    ) -> Result<AnalysisValueType, PublishedValueError> {
        self.node(id).map(projection::value_type)
    }
    pub fn edge_value_type(
        &self,
        edge: PublishedEdge,
    ) -> Result<AnalysisValueType, PublishedValueError> {
        match edge {
            PublishedEdge::Local(node) => self.value_type(node),
            PublishedEdge::Imported { arena, node } => self
                .imports
                .get(arena.index())
                .ok_or(PublishedValueError::Invalid("import"))?
                .node(node)
                .map(projection::value_type),
        }
    }
    pub fn provider_value_atom_borrowed(
        &mut self,
        value: &crate::ProviderValue,
    ) -> Result<PurePublishedProviderValue, PublishedValueError> {
        let certificate = self.strict_pure_certificate(|b| native::provider_value(b, value, 0))?;
        Ok(PurePublishedProviderValue(value.clone(), certificate))
    }

    pub fn target_provider(
        &mut self,
        value: &crate::ProviderValue,
        view: PublishedNodeId,
    ) -> Result<PublishedTargetProvider, PublishedValueError> {
        let edge = PublishedEdge::Local(view);
        if matches!(value, crate::ProviderValue::Occurrence(_)) {
            return Ok(PublishedTargetProvider::Occurrence(edge));
        }
        if let crate::ProviderValue::DefaultInfo(default) = value {
            self.charge_visit()?;
            let descriptor = PublishedFileDefault(view);
            if self
                .file_default_view(descriptor)
                .is_some_and(|files| default.shares_file_view(files))
            {
                return Ok(PublishedTargetProvider::FileDefault(descriptor));
            }
        }
        Ok(PublishedTargetProvider::Native {
            provider: self.provider_value_atom_borrowed(value)?,
            view: edge,
        })
    }

    fn file_default_view(&self, default: PublishedFileDefault) -> Option<&FilesToRunProvider> {
        default.resolve_files(
            |edge| match edge {
                PublishedEdge::Local(node) => self.node(node).ok(),
                PublishedEdge::Imported { .. } => None,
            },
            |fields| projection::range(self.edge_view(), fields).ok()?.get(3),
        )
    }

    fn retained_file_default_view(
        &self,
        default: PublishedFileDefault,
    ) -> Option<&FilesToRunProvider> {
        default.resolve_files(
            |edge| match edge {
                PublishedEdge::Local(node) => self.node(node).ok(),
                PublishedEdge::Imported { arena, node } => {
                    self.imports.get(arena.index())?.node(node).ok()
                }
            },
            |fields| projection::range(self.edge_view(), fields).ok()?.get(3),
        )
    }

    pub fn file_target(
        &mut self,
        identity: &crate::AnalysisTargetIdentity,
        default: PublishedFileDefault,
    ) -> Result<PublishedNode, PublishedValueError> {
        self.charge_visit()?;
        let files = self
            .file_default_view(default)
            .ok_or(PublishedValueError::Invalid("file target default view"))?;
        let borrows_label = identity.repr_kind() == crate::AnalysisTargetReprKind::SourceFile
            && PublishedFileTarget::source_label(files) == Some(identity.label());
        Ok(PublishedNode::FileTarget(PublishedFileTarget {
            identity: (!borrows_label).then(|| identity.clone()),
            default: FileTargetDefault::View(default),
        }))
    }

    /// Retain the exact native file view as one row. Its frozen target still
    /// owns the original Starlark provider and File values.
    pub fn compact_source_file_target(
        &mut self,
        target: &SourceFileTarget<'_>,
        depth: usize,
    ) -> Result<PublishedNode, PublishedValueError> {
        if !target.has_matching_label() {
            return Err(PublishedValueError::Invalid("source file target label"));
        }
        // The frozen original still owns its target label and provider header.
        self.charge_bytes(
            std::mem::size_of::<AnalysisValue>() + std::mem::size_of::<crate::ProviderValue>(),
        )?;
        native::charge_label_storage(self, target.identity)?;
        self.charge_owner_edge()?;
        let certificate = self.strict_pure_certificate(|b| {
            if b.audit_inline_source_file_store(target.files, 1)? {
                Ok(())
            } else {
                native::files(b, target.files, 1)
            }
        })?;
        let files = PurePublishedSourceFiles::new(target.files.clone(), certificate);
        self.observe_depth(
            depth
                .saturating_add(2)
                .saturating_add(files.ordinary_depth()),
        )?;
        Ok(PublishedNode::FileTarget(PublishedFileTarget {
            identity: None,
            default: FileTargetDefault::Source(files),
        }))
    }

    /// Borrow the exact singleton File already audited behind the current
    /// arena's visible provider. A typed view from elsewhere supplies no local
    /// payment, even when its provider has equal values.
    pub fn reuse_source_file_target(
        &mut self,
        target: &SourceFileTarget<'_>,
        view: PublishedNodeId,
        depth: usize,
    ) -> Result<Option<PublishedNode>, PublishedValueError> {
        self.charge_visit()?;
        let default = PublishedFileDefault(view);
        let Some(files) = self.file_default_view(default) else {
            return Ok(None);
        };
        if files.support.is_some()
            || files.executable_file().is_none()
            || !target.files.shares_node_with(files.files())
            || target.identity != target.source
        {
            return Ok(None);
        }
        let Some(body_depth) = self.checked_file_store_depth(target.files)? else {
            return Ok(None);
        };
        // Target, DefaultInfo, and FilesToRun enclose the checked file store.
        // The original target still retains its own label and shares the store.
        self.observe_depth(depth.saturating_add(3).saturating_add(body_depth))?;
        self.charge_bytes(
            std::mem::size_of::<AnalysisValue>() + std::mem::size_of::<crate::ProviderValue>(),
        )?;
        native::charge_label_storage(self, target.identity)?;
        self.charge_owner_edge()?;
        Ok(Some(PublishedNode::FileTarget(PublishedFileTarget {
            identity: None,
            default: FileTargetDefault::View(default),
        })))
    }

    pub fn native_atom_borrowed(
        &mut self,
        value: &AnalysisValue,
    ) -> Result<PurePublishedAtom, PublishedValueError> {
        let certificate = self.native_atom_certificate(value)?;
        Ok(PurePublishedAtom(value.clone(), certificate))
    }

    fn native_atom_certificate(
        &mut self,
        value: &AnalysisValue,
    ) -> Result<NativeCertificate, PublishedValueError> {
        match value.kind() {
            crate::AnalysisValueKind::CcHeaderInfo(headers) => {
                self.header_info_certificate(value, headers)
            }
            _ => self.native_root_certificate(value),
        }
    }

    pub fn imports(&self) -> &[PublishedValueArena] {
        &self.imports
    }
    pub fn charge_owner_edge(&mut self) -> Result<(), PublishedValueError> {
        self.charge_owner_edges(1)
    }
    pub fn charge_owner_edges(&mut self, count: usize) -> Result<(), PublishedValueError> {
        self.check_edge_capacity(EdgeDebit::Owner, count)?;
        self.owner_edges += count;
        Ok(())
    }

    pub(super) fn check_edge_capacity(
        &mut self,
        debit: EdgeDebit,
        count: usize,
    ) -> Result<(), PublishedValueError> {
        let prior_poisoned = self.failed_budget;
        if prior_poisoned || !self.edge_totals(debit, count).fits() {
            self.failed_budget = true;
            return Err(self.edge_refusal_for(debit, count, prior_poisoned));
        }
        Ok(())
    }
    #[track_caller]
    pub fn charge_visit(&mut self) -> Result<(), PublishedValueError> {
        let next = self
            .checked_producer_work()
            .and_then(|work| work.checked_add(1))
            .filter(|work| *work <= self.producer_work_limit())
            .and_then(|_| self.visits.checked_add(1));
        match next {
            Some(n) if !self.failed_budget => {
                self.visits = n;
                Ok(())
            }
            _ => Err(self.refuse_producer_visit()),
        }
    }

    #[doc(hidden)]
    pub fn producer_visit_refusal(&self) -> Option<&'static std::panic::Location<'static>> {
        self.producer_visit_refusal
    }

    #[track_caller]
    pub(super) fn refuse_producer_visit(&mut self) -> PublishedValueError {
        self.failed_budget = true;
        self.producer_visit_refusal
            .get_or_insert(std::panic::Location::caller());
        PublishedValueError::Limit("visits")
    }
    #[track_caller]
    pub fn charge_bytes(&mut self, n: usize) -> Result<(), PublishedValueError> {
        match self.bytes.checked_add(n).filter(|n| *n <= BYTE_LIMIT) {
            Some(n) if !self.failed_budget => {
                self.bytes = n;
                Ok(())
            }
            _ => {
                let prior_poisoned = self.failed_budget;
                self.failed_budget = true;
                Err(self.byte_refusal(n, prior_poisoned))
            }
        }
    }
    pub fn observe_depth(&mut self, n: usize) -> Result<(), PublishedValueError> {
        if n > DEPTH_LIMIT || self.failed_budget {
            self.failed_budget = true;
            Err(PublishedValueError::Limit("depth"))
        } else {
            self.maximum_depth = self.maximum_depth.max(n);
            Ok(())
        }
    }
    pub fn track_retention_regions(&mut self) -> Result<(), PublishedValueError> {
        if !self.rows.is_empty() || self.capture_regions.is_some() {
            return Err(PublishedValueError::Invalid(
                "retention capture must start before rows",
            ));
        }
        self.producer_scratch()
            .charge_bytes(std::mem::size_of::<capture_regions::CapturedRegions>())?;
        self.capture_regions = Some(Box::default());
        Ok(())
    }

    pub fn set_retention_group(&mut self, group: Option<usize>) -> Result<(), PublishedValueError> {
        if let Some(captured) = &mut self.capture_regions {
            captured.set_group(group)?;
        }
        Ok(())
    }

    pub fn record_retained_row(
        &mut self,
        node: PublishedNodeId,
    ) -> Result<(), PublishedValueError> {
        if let Some(captured) = &mut self.capture_regions {
            captured.retain(node)?;
        }
        Ok(())
    }

    pub fn reserve(&mut self) -> Result<PublishedNodeId, PublishedValueError> {
        self.reserve_impl(true, None, None)
    }
    fn reserve_impl(
        &mut self,
        pay_visit: bool,
        tied_to: Option<PublishedNodeId>,
        scalar: Option<PublishedScalar<'_>>,
    ) -> Result<PublishedNodeId, PublishedValueError> {
        if !self.fits_resident_nodes(self.rows.len() + 1) {
            self.failed_budget = true;
            return Err(PublishedValueError::Limit("nodes"));
        }
        let id = PublishedNodeId::new(self.rows.len())?;
        if pay_visit {
            self.charge_visit()?;
        }
        // Keep the construction envelope. A sealed descriptor does not own
        // its future outward wrapper, which the projection phase admits.
        self.producer_scratch().charge_parts(
            std::mem::size_of::<PublishedNode>()
                + std::mem::size_of::<Option<PublishedRootSlot>>()
                + scalar.as_ref().map_or(0, PublishedScalar::bytes),
            crate::analysis_value::published_projection_forecast(),
        )?;
        if let Some(mut captured) = self.capture_regions.take() {
            let result = captured.reserve_next(id, tied_to, |retained, overlap| {
                self.producer_scratch().charge_parts(retained, overlap)
            });
            self.capture_regions = Some(captured);
            result?;
        }
        let row = scalar.map(PublishedScalar::into_node);
        if let Some(row) = &row {
            // Scalars have no successors or native guard to validate. Record
            // their contribution as the reservation writes the finished row.
            self.record_row_facts(id, retained_facts::InspectedRow::inspect(row).into_facts())?;
            self.row_counts.observe(id, row);
        }
        self.rows.push(row);
        self.slots.push(None);
        Ok(id)
    }
    fn check_edge(&self, edge: PublishedEdge) -> Result<(), PublishedValueError> {
        match edge {
            PublishedEdge::Local(id) if id.index() < self.rows.len() => Ok(()),
            PublishedEdge::Imported { arena, node } => self
                .imports
                .get(arena.index())
                .ok_or(PublishedValueError::Invalid("import"))?
                .node(node)
                .map(|_| ()),
            _ => Err(PublishedValueError::Invalid("local edge")),
        }
    }
    /// Use an inline row descriptor when the complete range fits.
    /// Installation checks and counts every use, including repeated ranges.
    pub fn compact_edges(
        &mut self,
        edges: &[PublishedEdge],
    ) -> Result<PublishedEdgeRange, PublishedValueError> {
        let Some(packed) = PublishedEdgeRange::pack_inline(edges) else {
            return self.append_edge_backing(edges, true);
        };
        self.check_inline_edge_capacity(edges.len())?;
        for edge in edges {
            self.check_edge(*edge)?;
        }
        self.charge_bytes(0)?;
        Ok(packed)
    }

    pub fn append_edges(
        &mut self,
        edges: &[PublishedEdge],
    ) -> Result<PublishedEdgeRange, PublishedValueError> {
        self.append_edge_backing(edges, false)
    }

    fn append_edge_backing(
        &mut self,
        edges: &[PublishedEdge],
        compact: bool,
    ) -> Result<PublishedEdgeRange, PublishedValueError> {
        self.check_edge_capacity(EdgeDebit::Backing, edges.len())?;
        let mut ordinals = self.backing_ordinals;
        let mut run = (compact && edges.len() > PublishedEdgeRange::INLINE_MAX)
            .then(|| ids::EdgeRun::new(edges[0]));
        for (index, &edge) in edges.iter().enumerate() {
            self.check_edge(edge)?;
            ordinals.observe(edge, self.edges.len() + index);
            if index != 0
                && let Some(candidate) = &mut run
                && !candidate.push(edge)
            {
                run = None;
            }
        }
        if let Some(run) = run {
            self.charge_bytes(0)?;
            return Ok(run.pack());
        }
        self.charge_bytes(
            edges
                .len()
                .checked_mul(std::mem::size_of::<PublishedEdge>())
                .ok_or(PublishedValueError::Limit("bytes"))?,
        )?;
        let range = PublishedEdgeRange {
            start: self.edges.len() as u32,
            len: edges.len() as u32,
        };
        self.edges.extend_from_slice(edges);
        self.backing_ordinals = ordinals;
        self.pack_edge_backing |= compact && edges.len() > 1;
        Ok(range)
    }

    fn pack_edge_words(
        &mut self,
        work_available: usize,
    ) -> Result<Option<PackedEdgeWords>, PublishedValueError> {
        if !self.pack_edge_backing {
            return Ok(None);
        }
        let len = self.edge_view().len();
        let current_records = self.edge_view().records();
        let packing = self.backing_ordinals.packing(len, work_available);
        let records = packing.records;
        let bytes = PackedEdgeWords::storage_bytes(records);
        if records >= len
            || records > current_records
            || packing.work() > work_available
            || bytes > BYTE_LIMIT - self.bytes
        {
            return Ok(None);
        }
        let sharing_work = 2 * records + 1;
        let share = sharing_work <= work_available - packing.work() && self.edge_storage.is_some();
        if records == current_records
            && (!share || !self.packed_backing_proof_fits(sharing_work + packing.work()))
        {
            // An equally sized backing is only useful as a guarded pool entry.
            return Ok(None);
        }
        // Both arrays remain covered by the live ledger until validation ends.
        self.charge_bytes(bytes)?;
        for _ in 0..packing.work() {
            self.charge_visit()?;
        }
        self.producer_scratch_bytes += self.relocated_edges.as_ref().map_or(
            len * std::mem::size_of::<PublishedEdge>(),
            PackedEdgeWords::relocated_bytes,
        );
        Ok(Some(PackedEdgeWords::pack_checked(
            self.edge_view(),
            packing,
        )))
    }

    fn share_packed_edges(
        &mut self,
        packed: &mut Option<PackedEdgeWords>,
        available_work: usize,
        local_facts: usize,
        adjusted_facts: Option<usize>,
        allow_pages: bool,
    ) -> Result<(), PublishedValueError> {
        let Some(storage) = self.edge_storage.clone() else {
            return Ok(());
        };
        let Some(flat) = packed.as_ref().or(self.relocated_edges.as_ref()) else {
            return Ok(());
        };
        let words = flat.words.len();
        let overhead = EdgePages::record_overhead(words);
        let pages = (allow_pages
            && flat.can_share_pages()
            && overhead <= RETAINED_FACT_LIMIT.saturating_sub(local_facts)
            && adjusted_facts.is_none_or(|facts| {
                facts > RETAINED_CLOSURE_FACT_LIMIT
                    || overhead <= RETAINED_CLOSURE_FACT_LIMIT - facts
            }))
        .then(|| {
            let bytes = EdgePages::allocation_forecast(words);
            let work = self.packed_backing_work_left(bytes, EdgePages::page_count(words) + 1)?;
            Some((work.min(available_work), bytes))
        })
        .flatten()
        .filter(|(work, _)| *work > words + 2);
        let (allow_pages, limit, forecast) = if let Some((limit, forecast)) = pages {
            (true, limit, forecast)
        } else if packed.is_some()
            && let Some(limit) = self.packed_backing_work_left(0, 1)
            && limit.min(available_work) > words
        {
            (false, limit.min(available_work), 0)
        } else {
            return Ok(());
        };
        // Keep room for the final proof, and debit the work actually spent
        // choosing a backing. Publish a flat cache entry only on fallback.
        self.charge_bytes(forecast)?;
        let flat = packed.as_ref().or(self.relocated_edges.as_ref()).unwrap();
        let replaced = flat.relocated_bytes();
        let work = PackingWork::new(limit);
        let chosen = flat.share_backing(&storage, allow_pages, &work);
        for _ in 0..limit - work.remaining() {
            self.charge_visit()?;
        }
        if let Some(edges) = chosen {
            if forecast != 0 {
                self.producer_scratch_bytes += forecast + replaced - edges.relocated_bytes();
            }
            *packed = Some(edges);
        } else {
            self.producer_scratch_bytes += forecast;
        }
        Ok(())
    }
    fn check_uninitialized_row(&self, id: PublishedNodeId) -> Result<(), PublishedValueError> {
        if self.rows.get(id.index()).is_none_or(Option::is_some) {
            return Err(PublishedValueError::Invalid("initialized node"));
        }
        Ok(())
    }

    fn check_inline_edge_capacity(&mut self, edges: usize) -> Result<(), PublishedValueError> {
        self.check_edge_capacity(EdgeDebit::Row, edges)
    }

    pub fn set_depset(
        &mut self,
        id: PublishedNodeId,
        order: crate::DepsetOrder,
        element_type: AnalysisValueType,
        depth: usize,
        occurrence: crate::AnalysisDepsetOccurrence,
        inputs: &[PublishedDepsetInput],
    ) -> Result<(), PublishedValueError> {
        self.check_uninitialized_row(id)?;
        if depth > crate::depset::MAX_DEPTH {
            self.failed_budget = true;
            return Err(PublishedValueError::Limit("depset depth"));
        }
        self.check_inline_edge_capacity(inputs.len())?;
        self.charge_bytes(0)?;
        let mut summary = SuccessorSummary::default();
        let mut import_span = None;
        for input in inputs {
            let edge = input.edge();
            if let PublishedEdge::Imported { arena, node } = edge {
                let rows = match import_span {
                    Some((previous, rows)) if arena == previous => rows,
                    _ => {
                        let rows = self
                            .imports
                            .get(arena.index())
                            .ok_or(PublishedValueError::Invalid("import"))?
                            .0
                            .rows
                            .len();
                        import_span = Some((arena, rows));
                        rows
                    }
                };
                // Sealed arenas have a complete row span. Reusing its bound
                // avoids resolving descriptors during successor installation.
                if node.index() >= rows {
                    return Err(PublishedValueError::Invalid("node"));
                }
            } else {
                self.check_edge(edge)?;
            }
            summary.observe(edge, input.is_transitive());
        }
        let start = self.depset_inputs.len();
        let successors = PublishedDepsetRange::new(self.depset_bit_len, inputs, summary);
        let needed = start + successors.record_count();
        let capacity = self.depset_inputs.capacity();
        if needed > capacity {
            let next = needed.max(capacity * 2).min(EDGE_LIMIT);
            let cell = std::mem::size_of::<u64>();
            self.producer_scratch()
                .charge_parts((next - capacity) * cell, capacity * cell)?;
            self.depset_inputs.reserve_exact(next - start);
        }
        let row = PublishedNode::Depset(PublishedDepset {
            order,
            element_type,
            depth,
            occurrence,
            successors,
        });
        self.record_row_facts(id, retained_facts::InspectedRow::inspect(&row).into_facts())?;
        successors.append(inputs, &mut self.depset_inputs, &mut self.depset_bit_len);
        self.inline_edges += inputs.len();
        self.containment_references += inputs.len();
        self.rows[id.index()] = Some(row);
        Ok(())
    }

    pub fn set_node(
        &mut self,
        id: PublishedNodeId,
        row: PublishedNode,
    ) -> Result<(), PublishedValueError> {
        self.install_node(id, row, None)
    }

    fn install_node(
        &mut self,
        id: PublishedNodeId,
        mut row: PublishedNode,
        relocated: Option<&source_preparation::RelocatedSources>,
    ) -> Result<(), PublishedValueError> {
        self.check_uninitialized_row(id)?;
        if matches!(row, PublishedNode::Depset(_)) {
            return Err(PublishedValueError::Invalid(
                "depset must use local backing",
            ));
        }
        let (bytes, edges) =
            projection::inspect_row(&row, self.edge_view(), |edge| self.check_edge(edge))
                .inspect_err(|error| self.failed_budget |= error.is_limit())?;
        self.check_inline_edge_capacity(edges)?;
        let prepared = if relocated.is_none() {
            self.prepare_row_names(&row, bytes)
                .inspect_err(|error| self.failed_budget |= error.is_limit())?
        } else {
            None
        };
        let name_bytes = prepared.as_ref().map_or(0, |names| names.bytes());
        let total = bytes.saturating_add(name_bytes);
        if total > BYTE_LIMIT {
            self.failed_budget = true;
            return Err(PublishedValueError::Limit("row bytes"));
        }
        self.charge_bytes(total)?;
        self.admit_source_artifact_storage(&row, relocated.is_some())?;
        let inspection = retained_facts::InspectedRow::inspect(&row);
        if let Some(code) = inspection.code() {
            self.admit_row_source(&code.source, relocated)?;
        }
        if let PublishedNode::Function(f) = &row {
            self.audit_function_row_owner_at_depth(f.symbol.owner(), 0)?;
        }
        if let PublishedNode::Native(atom) = &row {
            let bytes = AnalysisValue::storage_allocation_bytes();
            if relocated.is_some() {
                self.retain_relocated_bytes(bytes)?;
            } else {
                self.charge_bytes(bytes)?;
            }
            if let Some((bytes, dependencies)) = atom.header_info_storage() {
                if relocated.is_some() {
                    self.retain_relocated_bytes(bytes)?;
                } else {
                    self.charge_bytes(bytes)?;
                }
                self.charge_owner_edges(dependencies)?;
            }
            if atom.has_feature_model() {
                self.index_feature_atom(id)?;
            }
        }
        let facts = self
            .index_row_backings(&row)
            .inspect_err(|_| self.failed_budget = true)?
            .or_else(|| inspection.into_facts());
        let named = if relocated.is_some() {
            self.record_relocated_row_names(id, &row)
        } else {
            self.commit_row_names(id, &mut row, prepared)
        };
        named.inspect_err(|_| self.failed_budget = true)?;
        self.record_row_facts(id, facts)?;
        if let Some(mut captured) = self.capture_regions.take() {
            let result = regions::visit_local_ties(&row, |anchor| {
                captured.tie(id, anchor, |members| {
                    for _ in 0..members {
                        self.charge_visit()?;
                    }
                    Ok(())
                })
            });
            self.capture_regions = Some(captured);
            result?;
        }
        self.inline_edges += edges;
        if !projection::is_symbolic(&row) {
            self.containment_references += edges;
        }
        self.row_counts.observe(id, &row);
        self.rows[id.index()] = Some(row);
        Ok(())
    }
    pub fn audit_owner_native(&mut self, value: &AnalysisValue) -> Result<(), PublishedValueError> {
        let prior = self.owner_audit;
        self.owner_audit = true;
        let result = native::audit(self, value, 0);
        self.owner_audit = prior;
        result
    }

    pub(super) fn with_owner_projection_origin(
        &mut self,
        origin: &PublishedValueRef,
        audit: impl FnOnce(&mut Self) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        let covered = if self.owner_projection_nesting != 0 && self.capture_regions.is_none() {
            self.producer_scratch().charge_visit()?;
            self.closure_seen.contains_key(&origin.arena().identity())
        } else {
            false
        };
        if !covered {
            self.import(origin.arena().clone())?;
        }
        self.owner_projection_nesting += 1;
        let result = audit(self);
        self.owner_projection_nesting -= 1;
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }

    pub(super) fn owner_projection_active(&self) -> bool {
        self.owner_audit && self.owner_projection_nesting != 0
    }

    pub(super) fn audit_owner_projection_storage(
        &mut self,
        value: &AnalysisValue,
        depth: usize,
        audit: impl FnOnce(&mut Self) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        self.producer_scratch().charge_visit()?;
        let key = value.storage_address();
        if let Some(proof) = self.owner_projections.get(&key) {
            return self.observe_depth(depth.saturating_add(proof.height));
        }
        self.charge_bytes(AnalysisValue::storage_allocation_bytes())?;
        let prior_depth = std::mem::replace(&mut self.maximum_depth, depth);
        let result = audit(self);
        let height = self.maximum_depth - depth;
        self.maximum_depth = self.maximum_depth.max(prior_depth);
        result?;

        self.producer_scratch().charge_visit()?;
        let memo = &self.owner_projections;
        if memo.capacity() == memo.len() {
            // Cover the new hash table while its previous allocation remains live.
            let buckets = ((memo.len() + 1) * 4).next_power_of_two();
            let scratch = buckets * (std::mem::size_of::<(usize, AuditedProjection)>() + 1) + 32;
            self.producer_scratch().charge_bytes(scratch)?;
            self.owner_projection_scratch_bytes += scratch;
        }
        self.owner_projections.insert(
            key,
            AuditedProjection {
                _guard: value.clone(),
                height,
            },
        );
        Ok(())
    }
    /// Audit a complete borrowed target before copying its identity or providers.
    /// The enclosing depth and ordinary native-value header are charged as for
    /// an already-wrapped target; errors poison the unpublished builder.
    pub fn audit_owner_configured_target_at_depth(
        &mut self,
        value: &crate::ConfiguredTargetValue,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        let prior = self.owner_audit;
        self.owner_audit = true;
        let result = native::audit_configured_target(self, value, depth);
        self.owner_audit = prior;
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }
    /// Audit the complete borrowed membership graph before cloning its handle.
    pub fn audit_package_specification_at_depth(
        &mut self,
        value: &crate::PackageSpecificationInfo,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        let result = native::audit_package_specification(self, value, depth);
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }
    /// Audit an actual immutable shared-input graph before retaining its guard.
    /// This raw entry pays full body work and never supplies an owner certificate.
    /// Depth, memo hits, resource refusal and poisoning use the existing walker.
    pub fn audit_shared_input_at_depth(
        &mut self,
        input: &SharedPublicationInput,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        self.audit_shared_input(input, depth)
    }
    /// Admit the complete immutable version before the VM bridge clones it.
    pub fn audit_dotted_version_at_depth(
        &mut self,
        value: &crate::DottedVersion,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        let result = native::audit_dotted_version(self, value, depth);
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }
    pub fn audit_owner_files_to_run(
        &mut self,
        value: &FilesToRunProvider,
    ) -> Result<(), PublishedValueError> {
        let prior = self.owner_audit;
        self.owner_audit = true;
        let result = native::files_to_run(self, value, 0);
        self.owner_audit = prior;
        result
    }
    pub fn audit_owner_provider_occurrence(
        &mut self,
        value: &crate::ProviderOccurrence,
    ) -> Result<(), PublishedValueError> {
        let prior = self.owner_audit;
        self.owner_audit = true;
        let result = native::audit_provider_occurrence(self, value, 0);
        self.owner_audit = prior;
        result
    }
    pub fn audit_owner_provider_value(
        &mut self,
        value: &crate::ProviderValue,
    ) -> Result<(), PublishedValueError> {
        let prior = self.owner_audit;
        self.owner_audit = true;
        let result = native::provider_value(self, value, 0);
        self.owner_audit = prior;
        result
    }
    pub fn audit_native(&mut self, value: &AnalysisValue) -> Result<(), PublishedValueError> {
        native::audit(self, value, 0)
    }
    pub fn audit_feature_model(
        &mut self,
        value: &crate::cc_features::CcToolchainFeatureModel,
    ) -> Result<(), PublishedValueError> {
        native::features(self, value, 0)
    }
    pub fn audit_provider_value(
        &mut self,
        value: &crate::ProviderValue,
    ) -> Result<(), PublishedValueError> {
        native::provider_value(self, value, 0)
    }
    pub fn provider_value_atom(
        &mut self,
        value: crate::ProviderValue,
    ) -> Result<PurePublishedProviderValue, PublishedValueError> {
        let certificate = self.strict_pure_certificate(|b| native::provider_value(b, &value, 0))?;
        Ok(PurePublishedProviderValue(value, certificate))
    }
    pub fn native_atom(
        &mut self,
        value: AnalysisValue,
    ) -> Result<PurePublishedAtom, PublishedValueError> {
        let certificate = self.native_atom_certificate(&value)?;
        Ok(PurePublishedAtom(value, certificate))
    }
    /// Strictly audit a borrowed retained typed DAG before allocating its native
    /// wrapper or cloning its store guard. This fallback does not hide exposed
    /// original leaves: callers use typed graph rows whenever successors exist.
    pub fn depset_atom_borrowed(
        &mut self,
        value: &crate::AnalysisDepset,
    ) -> Result<PurePublishedAtom, PublishedValueError> {
        let certificate = self.strict_pure_certificate(|b| {
            // Covers the new AnalysisValue allocation and Arc headers before
            // constructing it; shared retained DAG storage is audited below.
            b.charge_bytes(crate::analysis_value::published_projection_forecast())?;
            native::audit_depset_borrowed(b, value)
        })?;
        Ok(PurePublishedAtom(
            AnalysisValue::depset(value.clone()),
            certificate,
        ))
    }
    pub fn files_to_run_atom_borrowed(
        &mut self,
        value: &FilesToRunProvider,
    ) -> Result<PurePublishedFilesToRun, PublishedValueError> {
        let certificate = self.strict_pure_certificate(|b| native::files_to_run(b, value, 0))?;
        Ok(PurePublishedFilesToRun(value.clone(), certificate))
    }
    pub fn files_to_run_atom(
        &mut self,
        value: FilesToRunProvider,
    ) -> Result<PurePublishedFilesToRun, PublishedValueError> {
        let certificate = self.strict_pure_certificate(|b| native::files_to_run(b, &value, 0))?;
        Ok(PurePublishedFilesToRun(value, certificate))
    }
    pub(super) fn certify_strict_native_label(
        &mut self,
        label: &slug_identity_v2::CanonicalLabel,
    ) -> Result<bool, PublishedValueError> {
        if self.strict_replayed_visits.is_none() {
            return Ok(false);
        }
        // The typed label has at most four already validated text slots.
        // Inspect its fixed shape once and carry every text record into the
        // certificate, with the complete edge and byte obligations paid here.
        self.charge_visit()?;
        let records = native::charge_label_storage(self, label)?;
        self.record_strict_native_visits(records - 1)?;
        Ok(true)
    }

    fn record_strict_native_visits(&mut self, visits: usize) -> Result<(), PublishedValueError> {
        let replayed = self.strict_replayed_visits.as_mut().unwrap();
        *replayed = replayed
            .checked_add(visits)
            .filter(|visits| *visits <= NODE_LIMIT)
            .ok_or(PublishedValueError::Limit("native certificate visits"))?;
        Ok(())
    }

    fn strict_pure_certificate(
        &mut self,
        audit: impl FnOnce(&mut Self) -> Result<(), PublishedValueError>,
    ) -> Result<NativeCertificate, PublishedValueError> {
        let prior = self.owner_audit;
        self.owner_audit = false;
        let prior_depth = std::mem::replace(&mut self.maximum_depth, 0);
        let before = self.direct_visits();
        let prior_replayed_visits = self.strict_replayed_visits.replace(0);
        let result = (|| {
            // The private certificate is retained wherever the wrapper is
            // embedded; admit it before the owned move or borrowed clone.
            self.charge_bytes(std::mem::size_of::<NativeCertificate>())?;
            audit(self)?;
            let facts = self.native_audit_facts() - before;
            (facts <= NODE_LIMIT)
                .then_some(facts)
                .ok_or(PublishedValueError::Limit("native certificate visits"))
        })();
        self.strict_replayed_visits = prior_replayed_visits;
        let ordinary_depth = self.maximum_depth;
        self.maximum_depth = prior_depth.max(ordinary_depth);
        self.owner_audit = prior;
        match result {
            Ok(visits) => Ok(NativeCertificate::new(visits, ordinary_depth, 0)),
            Err(error) => {
                self.failed_budget = true;
                Err(error)
            }
        }
    }

    pub fn set_original_slot(
        &mut self,
        id: PublishedNodeId,
        slot: PublishedRootSlot,
    ) -> Result<(), PublishedValueError> {
        let target = self
            .slots
            .get_mut(id.index())
            .ok_or(PublishedValueError::Invalid("slot node"))?;
        if target.is_some() {
            return Err(PublishedValueError::Invalid("duplicate original slot"));
        }
        *target = Some(slot);
        Ok(())
    }
    pub fn seal(
        mut self,
        originals: Arc<dyn PublishedOriginalBinding>,
    ) -> Result<PublishedValueArena, PublishedValueError> {
        let work = self.admit_aggregate_seal()?;
        let root_count = originals.root_count();
        if root_count > NODE_LIMIT {
            return Err(PublishedValueError::Invalid("original imports"));
        }
        let retained_root_records = originals.retained_root_records();
        if retained_root_records > root_count {
            return Err(PublishedValueError::Invalid("original imports"));
        }
        check_original_imports(&self.imports, originals.imported_arenas())?;
        let draft = self.prepare_admitted(work, (root_count, retained_root_records), None)?;
        Ok(draft.bind_checked(originals))
    }

    pub fn prepare_for_originals(
        mut self,
        root_count: usize,
        retained_root_records: usize,
    ) -> Result<PreparedPublishedValueArena, PublishedValueError> {
        let work = self.admit_aggregate_seal()?;
        if root_count > NODE_LIMIT || retained_root_records > root_count {
            return Err(PublishedValueError::Invalid("original imports"));
        }
        self.prepare_admitted(work, (root_count, retained_root_records), None)
    }

    pub fn prepare_for_originals_with_regions(
        mut self,
        root_count: usize,
        retained_root_records: usize,
        groups: &[&[PublishedNodeId]],
        mut charge: impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<
        (
            PreparedPublishedValueArena,
            PublishedValueRegions,
            RegionRebaseReport,
        ),
        PublishedValueError,
    > {
        let work = self.admit_aggregate_seal()?;
        if root_count > NODE_LIMIT || retained_root_records > root_count {
            return Err(PublishedValueError::Invalid("original imports"));
        }
        let mut request = regions::RegionRequest {
            groups,
            isolate_file_targets: false,
            charge: &mut charge,
            result: None,
        };
        let prepared = self.prepare_admitted(
            work,
            (root_count, retained_root_records),
            Some(&mut request),
        )?;
        let (layout, report) = request.result.expect("requested region plan");
        Ok((prepared, layout, report))
    }

    fn admit_aggregate_seal(&mut self) -> Result<usize, PublishedValueError> {
        self.complete_deferred_imports()?;
        self.complete_deferred_rows()?;
        self.admit_seal()
    }

    fn admit_seal(&mut self) -> Result<usize, PublishedValueError> {
        if self.owner_backing_draft.certified_mapping_visits != 0 {
            self.failed_budget = true;
            return Err(PublishedValueError::Invalid(
                "configured owner mapping proof in arena seal",
            ));
        }
        // The immutable outer allocation is independent of forecast row and
        // reference arrays. Charge before converting or publishing any storage.
        self.charge_bytes(
            std::mem::size_of::<PublishedValueArenaData>() + 2 * std::mem::size_of::<usize>(),
        )?;
        if self.complete_shape()?.depth > DEPTH_LIMIT {
            return Err(PublishedValueError::Limit("sealed closure depth"));
        }
        let work = self.checked_producer_work().ok_or_else(|| {
            self.failed_budget = true;
            PublishedValueError::Limit("producer visits")
        })?;
        let cached = self.checked_cached_visits().ok_or_else(|| {
            self.failed_budget = true;
            PublishedValueError::Limit("cached visits")
        })?;
        if self.failed_budget
            || self.bytes > BYTE_LIMIT
            || work > self.producer_work_limit()
            || cached > RETAINED_CLOSURE_FACT_LIMIT
            || self.shared_payload.visits > NODE_LIMIT
            || !self.fits_resident_nodes(self.rows.len())
            || !self.edge_totals(EdgeDebit::Row, 0).fits()
        {
            return Err(PublishedValueError::Limit("poisoned publication budget"));
        }
        Ok(work)
    }

    fn prepare_admitted(
        mut self,
        mut work: usize,
        original_counts @ (root_count, _): (usize, usize),
        mut regions: Option<&mut regions::RegionRequest<'_>>,
    ) -> Result<PreparedPublishedValueArena, PublishedValueError> {
        // Precharge every simultaneously retained validator array before any
        // allocation, in the same ledger as canonical sources/final seal arrays.
        let depth = projection::ProjectionLayout::new(self.rows.len(), self.containment_references);
        self.producer_scratch()
            .charge_bytes(depth.scratch_bytes()?)?;
        // Inspect the borrowed, fully assembled draft before any final row/edge
        // conversion. Loan only producer work; cached owner facts remain paid
        // on the separate retained dimension. This consumes the builder on Err.
        let (local_facts, sources) = self.certify_local(original_counts, &mut work)?;
        // Restore the legacy total before any shape/certificate is observed.
        self.visits = work
            .checked_add(self.owner_payload.visits)
            .and_then(|visits| visits.checked_add(self.certified_shared_visits))
            .ok_or_else(|| {
                self.failed_budget = true;
                PublishedValueError::Limit("complete visits")
            })?;
        let row_backings = self.finish_row_backings();
        let name_rows = std::mem::take(&mut self.name_tables.rows);
        let (mut shared, source_body_paid) =
            self.count_local_backing_reuse(&sources, &row_backings, &name_rows)?;
        let slot_count = self.slots.len();
        let (original_slots, placement) = if let Some(request) = regions.as_deref_mut() {
            let (heights, mut placement) = self.plan_region_placement(depth, request, None)?;
            let slots =
                self.finish_original_slots(root_count, |index| placement.assign(index).map(drop))?;
            (slots, Some((heights, placement.finish()?)))
        } else {
            (self.finish_original_slots(root_count, |_| Ok(()))?, None)
        };
        // Ordinary publication work has been paid. If the optional conversion
        // cannot fit the remaining work or peak bytes, retain the checked array.
        let local_without_packing = local_facts.total
            - (slot_count - original_slots.record_count())
            - self.name_tables.repeated_records;
        let facts_without_packing = retained_fact_refusal::checked_total(
            self.import_visits,
            self.owner_payload.visits,
            self.shared_payload.visits,
            local_without_packing,
        )
        .and_then(|total| shared.remove_from(total))
        .and_then(|total| shared.remove_owner_visits(total));
        let mut optional_work = self.remaining_producer_work();
        if facts_without_packing.is_some_and(|facts| facts <= RETAINED_CLOSURE_FACT_LIMIT) {
            // Sibling regions share one producer budget. Limit optional packing
            // to its current share when this region already fits in raw form.
            optional_work /= self.regional_compaction_share.max(1);
        }
        let start_packing = self.charged_visits();
        let mut packed_edges = self.pack_edge_words(optional_work)?;
        let original_edge_records = self.edge_view().records();
        let standard_edge_records = packed_edges
            .as_ref()
            .map_or(original_edge_records, PackedEdgeWords::records);
        self.share_packed_edges(
            &mut packed_edges,
            optional_work.saturating_sub(self.charged_visits() - start_packing),
            local_without_packing - original_edge_records + standard_edge_records,
            facts_without_packing
                .and_then(|facts| facts.checked_sub(original_edge_records - standard_edge_records)),
            placement.is_none(),
        )?;
        if let Some(edges) = &packed_edges {
            self.admit_packed_edge_backing(edges, &mut shared)?;
        }
        let edge_records = packed_edges
            .as_ref()
            .map_or(original_edge_records, PackedEdgeWords::records);
        let local_records = local_without_packing - original_edge_records + edge_records;
        let row_packing = if placement.is_none() {
            let work = optional_work.saturating_sub(self.charged_visits() - start_packing);
            let adjusted = retained_fact_refusal::checked_total(
                self.import_visits,
                self.owner_payload.visits,
                self.shared_payload.visits,
                local_records,
            )
            .and_then(|total| shared.remove_from(total))
            .and_then(|total| shared.remove_owner_visits(total));
            self.admit_row_packing(&mut shared, work, local_records, adjusted)?
        } else {
            None
        };
        // Finalize suffix membership after admitting all local backings.
        let index_header = std::mem::size_of::<row_backing_accounting::RegionRowBackingIndex>()
            + 2 * std::mem::size_of::<usize>();
        let mut region_row_backing_index = if self.keep_region_row_backing_index
            && index_header <= BYTE_LIMIT - self.charged_bytes()
        {
            self.take_region_row_backing_index(&row_backings)?
        } else {
            None
        };
        drop(std::mem::take(&mut self.local_row_backings));
        // Retain every logical row ID, and count the physical rows, mappings,
        // interned names and imports in the publication certificate.
        let local_facts = retained_facts::LocalRetainedFacts {
            total: row_packing.as_ref().map_or(local_records, |packing| {
                packing.layout.retained_records(local_records)
            }),
            ..local_facts
        };
        if local_facts.total > RETAINED_FACT_LIMIT {
            self.failed_budget = true;
            return Err(PublishedValueError::Limit("local retained facts"));
        }
        let work = self.charged_visits();
        let mut intrinsic_shape = self.intrinsic_shape();
        let mut complete_shape = self.complete_shape()?;
        // The active builder pays for its ordinary backing span and every row
        // use. A sealed arena keeps the logical uses in its edge certificate.
        // The backing remains in the byte and retained-fact certificates.
        let backing_edges = self.edge_view().len();
        intrinsic_shape.edges -= backing_edges;
        complete_shape.edges -= backing_edges;
        // Canonical local facts replace producer history. Every reference stays
        // paid. Proved shared backings contribute once to the closure.
        let checked_total = retained_fact_refusal::checked_total(
            self.import_visits,
            self.owner_payload.visits,
            self.shared_payload.visits,
            local_facts.total,
        )
        .and_then(|total| shared.remove_from(total))
        .and_then(|total| shared.remove_owner_visits(total));
        complete_shape.visits = checked_total
            .filter(|visits| *visits <= RETAINED_CLOSURE_FACT_LIMIT)
            .ok_or_else(|| {
                self.failed_budget = true;
                self.retained_fact_refusal(local_facts, work, shared.mapping_rows, checked_total)
            })?;
        intrinsic_shape.visits = local_facts.total;
        if let Some(index) = &mut region_row_backing_index {
            self.bind_region_closure_index(index);
        }
        let mut sealed_row_index: Option<Arc<dyn row_backing_accounting::SealedRowIndex>> = None;
        if let Some(index) = &region_row_backing_index
            && let Some((scratch, guards)) = index.sealed_storage_bytes()
            && scratch <= self.producer_scratch_bytes
            && guards <= BYTE_LIMIT - self.charged_bytes()
        {
            // Move the already paid index storage into the sealed body. The
            // closure guards have a separate retained table forecast.
            self.retain_relocated_bytes(scratch)?;
            self.charge_bytes(guards)?;
            intrinsic_shape.bytes += guards;
            complete_shape.bytes += guards;
            sealed_row_index = Some(index.clone());
        }
        let file_rows = self.row_counts.file_rows(self.rows.len());
        let ((intrinsic_depth, complete_depth), rows) =
            if let Some((heights, (plan, offsets))) = placement {
                let request = regions.expect("requested region placement");
                let mut bytes_left = BYTE_LIMIT - self.charged_bytes();
                let mut work_left = self.remaining_producer_work();
                let layout_shape = plan.layout_shape();
                if layout_shape.visits > RETAINED_FACT_LIMIT - intrinsic_shape.visits
                    || layout_shape.visits > RETAINED_CLOSURE_FACT_LIMIT - complete_shape.visits
                {
                    return Err(PublishedValueError::Limit(
                        "retained region mapping records",
                    ));
                }
                let source = regions::edges::RegionSources {
                    edges: &self.edges,
                    depset_inputs: &self.depset_inputs,
                    import_count: self.imports.len(),
                    import_rows: self.max_import_rows,
                };
                let (rows, report) = plan.emit_verified(
                    self.rows,
                    offsets,
                    source,
                    intrinsic_shape.bytes,
                    |visits, bytes| {
                        work_left = work_left
                            .checked_sub(visits)
                            .ok_or(PublishedValueError::Limit("region emission visits"))?;
                        bytes_left = bytes_left
                            .checked_sub(bytes)
                            .ok_or(PublishedValueError::Limit("region emission scratch"))?;
                        (request.charge)(visits, bytes)
                    },
                )?;
                intrinsic_shape.visits += layout_shape.visits;
                complete_shape.visits += layout_shape.visits;
                intrinsic_shape.bytes += layout_shape.bytes;
                complete_shape.bytes += layout_shape.bytes;
                request.result = Some((plan, report));
                (heights, rows)
            } else {
                let heights = projection::validate_complete(
                    depth,
                    &self.rows,
                    self.edge_view(),
                    &self.depset_inputs,
                    &self.imports,
                )?;
                let rows = match row_packing {
                    Some(packing) => ArenaRows::Packed(packing.pack(self.rows)?),
                    None => ArenaRows::Dense(
                        self.rows
                            .into_iter()
                            .map(|row| row.ok_or(PublishedValueError::Invalid("incomplete row")))
                            .collect::<Result<Box<[_]>, _>>()?,
                    ),
                };
                (heights, rows)
            };
        intrinsic_shape.depth = intrinsic_shape.depth.max(intrinsic_depth);
        complete_shape.depth = complete_shape.depth.max(complete_depth);
        // Host maps dropped at producer finish, and validators above returned
        // only scalar heights. Keep their full charges in live B, excluding only
        // the proven local scratch subset from these immutable certificates.
        let local_backing_reuse =
            shared.additional_backing_bytes(self.retained_backings.imported)?;
        let repeated_descriptors =
            shared.additional_descriptor_rows(self.retained_backings.imported)?;
        let local_descriptors = rows.resident_descriptors();
        let local_resident_nodes = intrinsic_shape.nodes - (rows.len() - local_descriptors);
        let new_descriptors = local_descriptors
            .checked_sub(repeated_descriptors)
            .ok_or(PublishedValueError::Invalid("local descriptor reuse proof"))?;
        let resident_nodes = self
            .imported_resident_nodes
            .checked_add(self.owner_nodes)
            .and_then(|nodes| nodes.checked_add(new_descriptors))
            .and_then(|nodes| u32::try_from(nodes).ok())
            .ok_or(PublishedValueError::Limit(
                "resident descriptor certificate",
            ))?;
        let local_resident_nodes = u32::try_from(local_resident_nodes)
            .map_err(|_| PublishedValueError::Limit("local resident descriptor certificate"))?;
        let retained_bytes = intrinsic_shape
            .bytes
            .checked_sub(self.producer_scratch_bytes)
            .zip(
                complete_shape
                    .bytes
                    .checked_sub(self.producer_scratch_bytes)
                    .and_then(|bytes| bytes.checked_sub(local_backing_reuse)),
            )
            .ok_or_else(|| {
                self.failed_budget = true;
                PublishedValueError::Limit("producer scratch certificate")
            })?;
        intrinsic_shape.bytes = retained_bytes.0;
        complete_shape.bytes = retained_bytes.1;
        // Producer-only proof guards/backing end before the outward allocation.
        drop(self.source_preparations);
        drop(self.name_tables);
        drop(self.owner_file_stores);
        drop(self.configuration_backings);
        drop(self.source_artifact_rows);
        let edges = match packed_edges {
            Some(packed) => {
                drop(self.edges);
                drop(self.relocated_edges);
                ArenaEdges::Packed(packed)
            }
            None => self.relocated_edges.map_or_else(
                || ArenaEdges::Stored(self.edges.into_boxed_slice()),
                ArenaEdges::Packed,
            ),
        };
        let projection_rows = self
            .imported_projection_rows
            .checked_add(rows.len())
            .ok_or(PublishedValueError::Limit("projection rows"))?;
        Ok(PreparedPublishedValueArena {
            region_body_payments: self.region_body_payments,
            region_row_backing_index,
            original_counts,
            preparation_cost: (work, self.bytes),
            storage: PublishedValueArenaStorage {
                shape: complete_shape,
                local_shape: intrinsic_shape,
                projection_rows,
                resident_nodes,
                local_resident_nodes,
                file_rows,
                admission_ordinal: 0,
                owners: self.owner_roots.into(),
                rows,
                edges,
                depset_inputs: self.depset_inputs,
                imports: self.imports.into(),
                original_slots,
                feature_atoms: self.feature_atoms,
                row_backings,
                sealed_row_index,
                name_rows,
                sources: sources.into(),
                source_body_paid,
            },
        })
    }

    fn plan_region_placement(
        &mut self,
        depth: projection::ProjectionLayout,
        request: &mut regions::RegionRequest<'_>,
        file_coverage: Option<&mut regions::file_cover::Observations<'_>>,
    ) -> Result<((usize, usize), regions::RegionPlacement), PublishedValueError> {
        let work_limit = self.remaining_producer_work();
        let scratch_limit = BYTE_LIMIT - self.charged_bytes();
        let mut added_work = 0usize;
        let mut scratch = 0usize;
        let mut charge = |work, bytes| {
            added_work = added_work
                .checked_add(work)
                .filter(|work| *work <= work_limit)
                .ok_or(PublishedValueError::Limit("retention placement visits"))?;
            scratch = scratch
                .checked_add(bytes)
                .filter(|bytes| *bytes <= scratch_limit)
                .ok_or(PublishedValueError::Limit("retention placement scratch"))?;
            (request.charge)(work, bytes)
        };
        let draft = regions::RegionDraft {
            rows: &self.rows,
            slots: &self.slots,
            edges: &self.edges,
            depset_inputs: &self.depset_inputs,
            imports: &self.imports,
        };
        let captured = self.capture_regions.take().map(|captured| *captured);
        let (heights, sized) = draft.validate_and_collect_demands(
            depth,
            request.groups,
            request.isolate_file_targets,
            captured,
            file_coverage,
            &mut charge,
        )?;
        let placement = sized.begin_placement(charge)?;
        // Preserve these admissions across the existing slot and edge packing
        // passes so their allocations compete in the same seal ledger.
        self.producer_scratch().charge_bytes(scratch)?;
        for _ in 0..added_work {
            self.charge_visit()?;
        }
        Ok((heights, placement))
    }
}

#[path = "header_info_proof.rs"]
mod header_info_proof;

#[path = "builder_owner.rs"]
mod owner_accounting;

#[path = "builder_import.rs"]
mod import_accounting;

#[path = "shared_input_accounting.rs"]
mod shared_input_accounting;

#[path = "backing_accounting.rs"]
mod backing_accounting;

#[path = "name_tables.rs"]
mod name_tables;

#[path = "original_slots.rs"]
pub(super) mod original_slots;

#[path = "region_publication.rs"]
mod region_publication;
pub use region_publication::BoundPublishedValueRegions;
pub use region_publication::EmittedPublishedValueRegions;
pub use region_publication::PublicationRegionalWorkRefusal;
pub use region_publication::RegionRootSlots;

#[path = "region_body_accounting.rs"]
pub(super) mod region_body_accounting;

#[path = "row_backing_accounting.rs"]
pub(super) mod row_backing_accounting;

#[path = "owner_file_stores.rs"]
pub(super) mod owner_file_stores;

#[path = "owner_runfiles.rs"]
mod owner_runfiles;
pub use owner_runfiles::AuditedOwnerBackings;

#[path = "retained_facts.rs"]
mod retained_facts;

#[cfg(test)]
#[path = "depset_factory_tests.rs"]
mod depset_factory_tests;

#[cfg(test)]
#[path = "native_depth_tests.rs"]
mod native_depth_tests;

#[path = "feature_proof.rs"]
mod feature_proof;

#[path = "record.rs"]
mod record;
pub use record::PublicationRecord;
pub use record::PublishedSourceRecord;

#[path = "scratch.rs"]
mod scratch;
pub use scratch::PublicationScratch;

#[path = "byte_refusal.rs"]
mod byte_refusal;
pub use byte_refusal::PublicationByteContext;
pub use byte_refusal::PublicationByteRefusal;

#[path = "retained_work_refusal.rs"]
mod retained_work_refusal;
pub use retained_work_refusal::PublicationRetainedCertificateWorkRefusal;

#[path = "retained_fact_refusal.rs"]
mod retained_fact_refusal;
pub use retained_fact_refusal::PublicationImportVisitRefusal;
pub use retained_fact_refusal::PublicationOwnerCertificateVisitRefusal;
pub use retained_fact_refusal::PublicationRegionalImportPhase;
pub use retained_fact_refusal::PublicationRetainedFactRefusal;
pub use retained_fact_refusal::PublicationSharedCertificateVisitRefusal;

#[path = "owner_retained_visit_refusal.rs"]
mod owner_retained_visit_refusal;
pub use owner_retained_visit_refusal::PublicationClosureCensus;
pub use owner_retained_visit_refusal::PublicationNativeChannel;
pub use owner_retained_visit_refusal::PublicationNativeRetentionCensus;
pub use owner_retained_visit_refusal::PublicationNativeRootFamily;
pub use owner_retained_visit_refusal::PublicationNativeStatistics;
pub use owner_retained_visit_refusal::PublicationOwnerDomainCensus;
pub use owner_retained_visit_refusal::PublicationOwnerRetainedVisitRefusal;
pub use owner_retained_visit_refusal::PublicationRowKind;

#[path = "edge_refusal.rs"]
mod edge_refusal;
pub use edge_refusal::PublicationEdgeContext;
pub use edge_refusal::PublicationEdgeRefusal;

#[path = "source_preparation.rs"]
mod source_preparation;
pub use source_preparation::PublicationSourcePreparation;

#[path = "source_artifacts.rs"]
mod source_artifacts;

#[path = "builder/checked_draft.rs"]
pub(in crate::published_value) mod checked_draft;

#[path = "builder/local_certification.rs"]
mod local_certification;
