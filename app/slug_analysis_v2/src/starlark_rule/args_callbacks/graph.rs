//! Phase-local descriptor assembly from actual Engine values, never source recipes.
use std::panic::Location;
use std::sync::Arc;

use compact_str::CompactString;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::callable_graph::CALLABLE_GRAPH_DEPTH_LIMIT;
use slug_build_api_v2::callable_graph::CALLABLE_GRAPH_EDGE_LIMIT;
use slug_build_api_v2::callable_graph::CALLABLE_GRAPH_NODE_LIMIT;
use slug_build_api_v2::published_value::PublicationRecord;
use slug_build_api_v2::published_value::PublishedEdge;
use slug_build_api_v2::published_value::PublishedFunction;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedNodeId;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedSourceRecord;
use slug_build_api_v2::published_value::PublishedValueArena;
use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
use slug_loading_v2::subrule_invocation::AnalysisArtifactValue;
use starlark::environment::Module;
use starlark::eval::inspect_def;
use starlark::eval::inspect_native_bound_method;
use starlark::eval::inspect_native_function;
use starlark::values::UnpackValue;
use starlark::values::Value;
use starlark::values::ValueIdentity;
use starlark::values::dict::DictRef;
use starlark::values::list::ListRef;
use starlark::values::set::SetRef;
use starlark::values::structs::StructRef;
use starlark::values::tuple::TupleRef;
use starlark_map::unordered_map::UnorderedMap;

use super::native::NativeApis;
use super::source::SourceAuthorities;
use crate::analysis_value::AnalysisValueLowerer;
use crate::analysis_value::published::CaptureOrigins;
use crate::analysis_value::published::original_roots::RegionalOriginalsDraft;
use crate::analysis_value::published::original_roots::RootBlock;
use crate::analysis_value::published::original_roots::RootLayout;
use crate::analysis_value::published::original_roots::RootWitness;

pub(super) struct PublicationBuilder<'v> {
    module: &'v Module,
    graph: PublishedValueArenaBuilder,
    values: UnorderedMap<ValueIdentity<'v>, PublishedNodeId>,
    capture_origins: CaptureOrigins,
    inside_depset_member: bool,
    report_returned_provider_fields: bool,
    sources: SourceAuthorities<'v>,
    natives: NativeApis,
    remaining: usize,
    host_visit_refusal: Option<&'static Location<'static>>,
    roots: Vec<Value<'v>>,
    value_credit: storage::PeakCredit,
    root_credit: storage::PeakCredit,
    original_blocks: Vec<RootBlock>,
    original_block_credit: storage::PeakCredit,
    original_witnesses: Option<Vec<RootWitness>>,
    witness_credit: storage::PeakCredit,
    depset_drafts: depset::DraftPool<'v>,
}
enum ValueRecord {
    Ready(PublishedNodeId),
    Reserved(PublishedNodeId),
}

#[track_caller]
fn begin_value_record<'a>(
    graph: &'a mut PublishedValueArenaBuilder,
    remaining: &mut usize,
    refusal: &mut Option<&'static Location<'static>>,
    depth: usize,
) -> Result<PublicationRecord<'a>, String> {
    let record = graph.begin_record(depth).map_err(|e| e.to_string())?;
    if let Err(error) = debit_host_visit(remaining, refusal) {
        record.abort();
        return Err(error);
    }
    Ok(record)
}

#[track_caller]
fn debit_host_visit(
    remaining: &mut usize,
    refusal: &mut Option<&'static Location<'static>>,
) -> Result<(), String> {
    let Some(next) = remaining.checked_sub(1) else {
        refusal.get_or_insert(Location::caller());
        return Err("Args callable inspection visit limit".into());
    };
    *remaining = next;
    Ok(())
}

impl<'v> PublicationBuilder<'v> {
    pub(super) fn use_packed_edge_storage(
        &mut self,
        storage: Option<std::sync::Arc<slug_build_api_v2::published_value::PackedEdgeStorage>>,
    ) {
        self.graph.use_packed_edge_storage(storage);
    }

    #[cfg(test)]
    pub(super) fn new(module: &'v Module) -> Self {
        Self::with_arena(module, PublishedValueArenaBuilder::new())
    }

    pub(super) fn with_arena(module: &'v Module, graph: PublishedValueArenaBuilder) -> Self {
        Self {
            module,
            graph,
            values: UnorderedMap::new(),
            capture_origins: CaptureOrigins::default(),
            inside_depset_member: false,
            report_returned_provider_fields: false,
            sources: SourceAuthorities::default(),
            natives: NativeApis::new(),
            remaining: CALLABLE_GRAPH_NODE_LIMIT,
            host_visit_refusal: None,
            roots: Vec::new(),
            value_credit: storage::PeakCredit::default(),
            root_credit: storage::PeakCredit::default(),
            original_blocks: Vec::new(),
            original_block_credit: storage::PeakCredit::default(),
            original_witnesses: None,
            witness_credit: storage::PeakCredit::default(),
            depset_drafts: depset::DraftPool::default(),
        }
    }
    pub(super) fn track_retention_regions(&mut self) -> Result<(), String> {
        self.graph
            .track_retention_regions()
            .map_err(|e| e.to_string())?;
        self.original_witnesses = Some(Vec::new());
        Ok(())
    }
    pub(super) fn set_retention_group(&mut self, group: Option<usize>) -> Result<(), String> {
        self.graph
            .set_retention_group(group)
            .map_err(|e| e.to_string())
    }
    pub(super) fn attach_capture_origins(&mut self, origins: CaptureOrigins) -> Result<(), String> {
        self.graph
            .producer_scratch()
            .charge_bytes(origins.scratch_bytes())
            .map_err(|error| error.to_string())?;
        self.capture_origins = origins;
        Ok(())
    }
    pub(super) fn resource_storage(
        &mut self,
        visits: usize,
        bytes: usize,
        temporary: bool,
    ) -> Result<(), String> {
        self.graph
            .charge_storage(slug_build_api_v2::DepsetStorageCharge {
                nodes: 0,
                edges: 0,
                bytes: 0,
                visits,
            })
            .map_err(|e| e.to_string())?;
        if temporary {
            self.graph
                .producer_scratch()
                .charge_bytes(bytes)
                .map_err(|e| e.to_string())
        } else {
            self.graph.charge_bytes(bytes).map_err(|e| e.to_string())
        }
    }
    pub(super) fn add_callable(
        &mut self,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
    ) -> Result<PublishedNodeId, String> {
        if inspect_def(value, Some(self.module)).is_none()
            && inspect_native_function(value).is_none()
            && inspect_native_bound_method(value).is_none()
            && slug_loading_v2::analysis_builtin_callable_api(value).is_none()
        {
            return Err("Args mapper callable kind has no admitted executable descriptor".into());
        }
        self.value(value, lowerer, 0)
    }
    /// Audit all roots the actual mutable module freeze will retain. Extra scratch
    /// roots are separately sanitized by the publication owner before freezing.
    pub(super) fn audit_module(
        &mut self,
        lowerer: &mut AnalysisValueLowerer<'v>,
    ) -> Result<(), String> {
        if let Some(client_data) = self.module.client_data() {
            if slug_loading_v2::defining_module_source_manifest(client_data).is_none() {
                return Err("Args publication cannot retain unknown module client metadata".into());
            }
        }
        let module = self.module;
        module
            .visit_assigned_values(&mut |value| {
                self.value(value, lowerer, 0)
                    .map(|_| ())
                    .map_err(host_error)
            })
            .map_err(|e| e.to_string())
    }
    #[cfg(test)]
    pub(super) fn finish(self) -> (PublishedValueArenaBuilder, Vec<Value<'v>>) {
        (self.graph, self.roots)
    }

    pub(super) fn finish_publication(
        mut self,
    ) -> Result<(PublishedValueArenaBuilder, Vec<Value<'v>>, RootLayout), String> {
        drop(self.depset_drafts);
        let layout = RootLayout::pack(self.original_blocks, &mut self.roots, &mut self.graph)?;
        Ok((self.graph, self.roots, layout))
    }

    pub(super) fn finish_regional_publication(
        self,
        groups: &[&[PublishedNodeId]],
    ) -> Result<RegionalOriginalsDraft, String> {
        let Self {
            module,
            mut graph,
            mut capture_origins,
            roots,
            original_witnesses,
            depset_drafts,
            ..
        } = self;
        drop(depset_drafts);
        let witnesses = original_witnesses.ok_or("missing original carrier witnesses")?;
        let index = capture_origins.registered_file_cover(&mut graph)?;
        let emitted = if let Some(index) = &index {
            graph.emit_regions_with_file_cover(roots.len(), groups, index, &|slot| {
                roots
                    .get(slot.index())?
                    .unpack_frozen()
                    .map(|value| value.occurrence_key())
            })
        } else {
            graph.emit_regions_for_originals(roots.len(), groups)
        }
        .map_err(|error| error.to_string())?;
        RegionalOriginalsDraft::prepare(module, emitted, roots, witnesses)
    }
    fn edges(
        &mut self,
        nodes: &[PublishedNodeId],
    ) -> Result<slug_build_api_v2::published_value::PublishedEdgeRange, String> {
        let edges = nodes
            .iter()
            .copied()
            .map(slug_build_api_v2::published_value::PublishedEdge::Local)
            .collect::<Vec<_>>();
        self.graph.compact_edges(&edges).map_err(|e| e.to_string())
    }
    pub(super) fn add_value(
        &mut self,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
    ) -> Result<PublishedNodeId, String> {
        self.value(value, lowerer, 0)
    }
    pub(super) fn producer_visits(&self) -> usize {
        self.graph.charged_visits()
    }
    pub(super) fn producer_visit_refusal(&self) -> Option<&'static Location<'static>> {
        self.graph.producer_visit_refusal()
    }
    pub(super) fn host_visit_refusal(&self) -> Option<&'static Location<'static>> {
        self.host_visit_refusal
    }
    pub(super) fn report_returned_provider_fields(&mut self, report: bool) {
        self.report_returned_provider_fields = report;
    }
    pub(super) fn host_visits_remaining(&self) -> usize {
        self.remaining
    }
    #[track_caller]
    fn step(&mut self, depth: usize) -> Result<(), String> {
        self.graph.observe_depth(depth).map_err(|e| e.to_string())?;
        self.graph.charge_visit().map_err(|e| e.to_string())?;
        self.host_visit()
    }
    #[track_caller]
    fn host_visit(&mut self) -> Result<(), String> {
        debit_host_visit(&mut self.remaining, &mut self.host_visit_refusal)
    }
    fn text(&mut self, text: &str) -> Result<CompactString, String> {
        self.graph
            .charge_bytes(text.len())
            .map_err(|e| e.to_string())?;
        Ok(text.into())
    }
    fn set(&mut self, id: PublishedNodeId, node: PublishedNode) -> Result<(), String> {
        self.graph.set_node(id, node).map_err(|e| e.to_string())
    }
    fn record_value(
        &mut self,
        value: Value<'v>,
        depth: usize,
        scalar: impl FnOnce(Value<'v>) -> Option<PublishedScalar<'v>>,
    ) -> Result<ValueRecord, String> {
        // The native record pays for this occurrence lookup and its optional
        // row. A memo hit records the retention group on the existing row.
        let mut record = self.graph.begin_record(depth).map_err(|e| e.to_string())?;
        if let Some(&id) = self.values.get(&value.identity()) {
            record.retain(id).map_err(|e| e.to_string())?;
            return Ok(ValueRecord::Ready(id));
        }
        // Admit the identity map and original slots before the row and slot
        // arrays can grow.
        if let Err(error) = self.value_credit.map::<ValueIdentity<'v>, PublishedNodeId>(
            &mut record.producer_scratch(),
            self.values.len().saturating_add(1),
        ) {
            record.abort();
            return Err(error);
        }
        if let Err(error) = self
            .root_credit
            .vector::<Value<'v>>(&mut record, self.roots.len().saturating_add(1))
        {
            record.abort();
            return Err(error);
        }
        let (id, ready) = if let Some(scalar) = scalar(value) {
            // A new scalar still pays the extra host leaf read.
            if let Err(error) = debit_host_visit(&mut self.remaining, &mut self.host_visit_refusal)
            {
                record.abort();
                return Err(error);
            }
            (
                record
                    .reserve_scalar(scalar, depth + 1)
                    .map_err(|e| e.to_string())?,
                true,
            )
        } else {
            (record.reserve().map_err(|e| e.to_string())?, false)
        };
        self.bind_reserved_value(value, id)?;
        Ok(if ready {
            ValueRecord::Ready(id)
        } else {
            ValueRecord::Reserved(id)
        })
    }

    fn record_source_value(
        &mut self,
        value: Value<'v>,
        source: &AnalysisValue,
        depth: usize,
    ) -> Result<PublishedNodeId, String> {
        let record = begin_value_record(
            &mut self.graph,
            &mut self.remaining,
            &mut self.host_visit_refusal,
            depth,
        )?;
        let result = record.source_artifact(
            source,
            depth + 1,
            |record, anchor, alias| {
                let known = anchor.into_iter().chain(alias).find(|(_, slot)| {
                    slot.and_then(|slot| self.roots.get(slot.index()))
                        .is_some_and(|original| original.ptr_eq(value))
                });
                if let Some((id, _)) = known {
                    return Ok(Some(id));
                }
                if alias.is_some() {
                    record.charge_alias_lookup().map_err(|e| e.to_string())?;
                    if let Some(&id) = self.values.get(&value.identity()) {
                        return Ok(Some(id));
                    }
                }
                if anchor.is_some() {
                    self.value_credit
                        .map::<ValueIdentity<'v>, PublishedNodeId>(
                            &mut record.producer_scratch(),
                            self.values.len() + 1,
                        )?;
                }
                debit_host_visit(&mut self.remaining, &mut self.host_visit_refusal)?;
                self.root_credit
                    .vector::<Value<'v>>(record, self.roots.len() + 1)?;
                Ok(None)
            },
            |e| e.to_string(),
        )?;
        let id = match result {
            PublishedSourceRecord::Existing(id) => return Ok(id),
            PublishedSourceRecord::Anchor(id) => {
                self.bind_reserved_original(value, id)?;
                id
            }
            PublishedSourceRecord::Alias(id) => {
                self.bind_reserved_value(value, id)?;
                id
            }
        };
        Ok(id)
    }

    fn value(
        &mut self,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
        depth: usize,
    ) -> Result<PublishedNodeId, String> {
        if let Some(file) = AnalysisArtifactValue::from_starlark(value) {
            if matches!(file.artifact(), AnalysisArtifact::Source(_)) {
                return self.record_source_value(value, file.analysis_value(), depth);
            }
            let id = match self.record_value(value, depth, |_| None)? {
                ValueRecord::Ready(id) => return Ok(id),
                ValueRecord::Reserved(id) => id,
            };
            // The typed File encounter already proves the wrapper is a leaf.
            // The native certificate still audits the complete borrowed payload.
            self.graph
                .observe_depth(depth + 1)
                .map_err(|e| e.to_string())?;
            self.graph
                .charge_bytes(std::mem::size_of::<AnalysisValue>())
                .map_err(|e| e.to_string())?;
            let atom = self
                .graph
                .native_atom_borrowed(file.analysis_value())
                .map_err(|e| e.to_string())?;
            self.set(id, PublishedNode::Native(atom))?;
            return Ok(id);
        }
        let id = match self.record_value(value, depth, |value| {
            if value.is_none() {
                Some(PublishedScalar::None)
            } else if let Some(boolean) = value.unpack_bool() {
                Some(PublishedScalar::Boolean(boolean))
            } else {
                value.unpack_str().map(PublishedScalar::String)
            }
        })? {
            ValueRecord::Ready(id) => return Ok(id),
            ValueRecord::Reserved(id) => id,
        };
        if self.install_empty_runfiles(id, value, depth + 1)? {
            return Ok(id);
        }
        if self.depset(value, id, lowerer, depth)? {
            return Ok(id);
        }
        if let Some(constructor) = slug_loading_v2::provider::provider_constructor_view(value) {
            self.provider_constructor(id, constructor, lowerer, depth + 1)?;
            return Ok(id);
        }
        if let Some(function) = inspect_def(value, Some(self.module)) {
            let parameters = self
                .parameters(function.parameters(), lowerer, depth + 1)
                .map_err(|error| {
                    format!(
                        "Args callable {} parameters: {error}",
                        function.code().name()
                    )
                })?;
            if function.return_annotation().is_some() {
                return Err("Args callable return annotations are unsupported".into());
            }
            let mut names = Vec::new();
            let mut captures = Vec::new();
            if function.captures().len() > self.remaining {
                return Err("Args capture count limit".into());
            }
            for capture in function.captures() {
                self.step(depth + 1)?;
                names.push(self.text(capture.child_name)?);
                let cell = if let Some(&cell) = self.values.get(&capture.cell.identity()) {
                    self.graph
                        .record_retained_row(cell)
                        .map_err(|e| e.to_string())?;
                    cell
                } else {
                    let cell = self.graph.reserve().map_err(|e| e.to_string())?;
                    self.value_credit
                        .map::<ValueIdentity<'v>, PublishedNodeId>(
                            &mut self.graph.producer_scratch(),
                            self.values.len().saturating_add(1),
                        )?;
                    self.values.insert(capture.cell.identity(), cell);
                    let contents = capture
                        .contents
                        .map(|value| {
                            self.member_edge(None, value, lowerer, depth + 2, false)
                                .map_err(|error| {
                                    format!(
                                        "Args callable {} capture {}: {error}",
                                        function.code().name(),
                                        capture.child_name
                                    )
                                })
                        })
                        .transpose()?;
                    self.set(cell, PublishedNode::Cell { contents })?;
                    cell
                };
                captures.push(cell);
            }
            let captures = self.edges(&captures)?;
            let code = self.code(function.code(), lowerer, depth + 1)?;
            let symbol = self.function_symbol(value, depth + 1)?;
            self.set(
                id,
                PublishedNode::Function(PublishedFunction {
                    symbol,
                    code,
                    parameters: parameters.into(),
                    return_annotation: None,
                    capture_names: names.into(),
                    captures,
                }),
            )?;
        } else if let Some(node) = self.native_callable(value, lowerer, depth + 1)? {
            self.set(id, node)?;
        } else if let Some(node) = self.frontier(id, value, lowerer, depth + 1)? {
            self.set(id, node)?;
        } else if let Some(node) = self.container(id, value, lowerer, depth + 1)? {
            self.set(id, node)?;
        } else {
            // This bounded borrowed audit runs BEFORE lowerer creates native copies.
            let pure = super::native::pure_candidate(
                self.module,
                &mut self.graph,
                &mut self.remaining,
                value,
                depth + 1,
            )?;
            if pure {
                let native = lowerer.lower(value, "published native value")?;
                let atom = self.graph.native_atom(native).map_err(|error| {
                    format!("native capture for `{}`: {error}", value.get_type())
                })?;
                self.set(id, PublishedNode::Native(atom))?;
                return Ok(id);
            }
            return Err(format!(
                "Args capture contains an unsupported value/capability of type `{}` ({})",
                value.get_type(),
                bounded_value_class(value)
            ));
        }
        Ok(id)
    }

    fn install_empty_runfiles(
        &mut self,
        id: PublishedNodeId,
        value: Value<'v>,
        depth: usize,
    ) -> Result<bool, String> {
        let Some((runfiles, occurrence)) = crate::analysis_value::published::runfiles_value(value)
        else {
            return Ok(false);
        };
        let Some(leaf) = self
            .graph
            .empty_runfiles_leaf(runfiles, occurrence)
            .map_err(|e| e.to_string())?
        else {
            return Ok(false);
        };
        self.graph.observe_depth(depth).map_err(|e| e.to_string())?;
        self.host_visit()?;
        self.set(id, leaf)?;
        Ok(true)
    }

    /// A new ordinary child receives its slot before descending further. The
    /// current container was reserved earlier and yields this same occurrence.
    fn original_child(
        &mut self,
        carrier: PublishedNodeId,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
        depth: usize,
    ) -> Result<PublishedNodeId, String> {
        let slot = self.roots.len();
        let id = self.value(value, lowerer, depth)?;
        if self.roots.len() > slot {
            let node = self.graph.node(id).map_err(|e| e.to_string())?;
            let retain = match node {
                PublishedNode::Function(_)
                | PublishedNode::Intrinsic(_)
                | PublishedNode::ProviderConstructor(_)
                | PublishedNode::RawProviderConstructor { .. } => true,
                // Regional source-membership receipts request individual
                // occurrences across the provider DAG. The producer's
                // frozen tuple supplies exact aliases without a prefix scan.
                PublishedNode::FileTarget(target) => {
                    self.original_witnesses.is_some() && target.compact_source_files().is_some()
                }
                PublishedNode::Depset(set) => {
                    self.original_witnesses.is_some()
                        && set.element_type == slug_build_api_v2::AnalysisValueType::ConfiguredTarget
                }
                _ => false,
            };
            if !retain {
                self.omit_original_anchor(slot, id, carrier)?;
            }
        }
        Ok(id)
    }

    fn member_edge(
        &mut self,
        carrier: Option<PublishedNodeId>,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
        depth: usize,
        allow_provider: bool,
    ) -> Result<PublishedEdge, String> {
        if let Some(edge) = self.reuse_captured_value(value, depth, allow_provider)? {
            return Ok(edge);
        }
        let id = match carrier {
            Some(carrier) => self.original_child(carrier, value, lowerer, depth),
            None => self.value(value, lowerer, depth),
        }?;
        Ok(PublishedEdge::Local(id))
    }

    fn reuse_captured_value(
        &mut self,
        value: Value<'v>,
        depth: usize,
        allow_provider: bool,
    ) -> Result<Option<PublishedEdge>, String> {
        let Some(original) = self.capture_origins.get(value) else {
            return Ok(None);
        };
        if self.values.contains_key(&value.identity())
            || matches!(
                self.capture_origins.node(original),
                PublishedNode::SourceArtifact(_)
            )
            || (!allow_provider
                && !matches!(
                    self.capture_origins.node(original),
                    PublishedNode::Depset(_) | PublishedNode::FileTarget(_)
                ))
        {
            return Ok(None);
        }
        // The frozen occurrence key and sealed descriptor already prove this
        // edge. Its native visit pays the lookup without opening a Host value.
        self.graph.observe_depth(depth).map_err(|e| e.to_string())?;
        self.graph.charge_visit().map_err(|e| e.to_string())?;
        self.capture_origins
            .import_edge(original, &mut self.graph)
            .map(Some)
            .map_err(|error| error.to_string())
    }

    fn omit_original_anchor(
        &mut self,
        slot: usize,
        row: PublishedNodeId,
        carrier: PublishedNodeId,
    ) -> Result<(), String> {
        if let Some(witnesses) = &mut self.original_witnesses {
            witnesses
                .get_mut(slot)
                .ok_or("missing original root witness")?
                .omit(row, carrier)?;
        }
        let blocks = RootBlock::blocks_for(slot);
        if blocks > self.original_blocks.len() {
            self.original_block_credit
                .vector::<RootBlock>(&mut self.graph.producer_scratch(), blocks)?;
        }
        RootBlock::omit(&mut self.original_blocks, slot);
        Ok(())
    }
    /// Bind only after the record has admitted the map/root peaks and reserved a row.
    fn bind_reserved_value(&mut self, value: Value<'v>, id: PublishedNodeId) -> Result<(), String> {
        self.bind_reserved_original(value, id)?;
        self.values.insert(value.identity(), id);
        Ok(())
    }

    fn bind_reserved_original(
        &mut self,
        value: Value<'v>,
        id: PublishedNodeId,
    ) -> Result<(), String> {
        let slot = slug_build_api_v2::published_value::PublishedRootSlot::new(self.roots.len())
            .map_err(|e| e.to_string())?;
        if let Some(witnesses) = &mut self.original_witnesses {
            self.witness_credit
                .vector::<RootWitness>(&mut self.graph.producer_scratch(), witnesses.len() + 1)?;
            witnesses.push(RootWitness::new(id));
        }
        self.roots.push(value);
        self.graph
            .set_original_slot(id, slot)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    fn check_membership(&self, count: usize) -> Result<(), String> {
        if count > CALLABLE_GRAPH_EDGE_LIMIT || count > self.remaining {
            return Err("Args borrowed container membership limit".into());
        }
        Ok(())
    }
    fn membership(&mut self, count: usize) -> Result<(), String> {
        self.check_membership(count)?;
        self.charge_membership_bytes(count)
    }

    fn check_capture_membership(&self, count: usize) -> Result<(), String> {
        // Each child spends a native record or a host read. Keep the old
        // per-container ceiling even when both ledgers have room.
        let native_left = self.graph.remaining_producer_work();
        if count > CALLABLE_GRAPH_NODE_LIMIT || count > self.remaining + native_left {
            return Err(format!(
                "Args borrowed container membership limit (count={count}, host remaining={}, native remaining={native_left})",
                self.remaining
            ));
        }
        Ok(())
    }

    fn charge_membership_bytes(&mut self, count: usize) -> Result<(), String> {
        self.graph
            .charge_bytes(count.saturating_mul(std::mem::size_of::<Value<'v>>()))
            .map_err(|e| e.to_string())
    }

    #[track_caller]
    fn container_header(&mut self, depth: usize) -> Result<(), String> {
        self.graph.observe_depth(depth).map_err(|e| e.to_string())?;
        self.host_visit()
    }

    fn container_membership(&mut self, count: usize, depth: usize) -> Result<(), String> {
        self.container_header(depth)?;
        self.check_capture_membership(count)?;
        self.charge_membership_bytes(count)
    }

    fn container(
        &mut self,
        carrier: PublishedNodeId,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
        depth: usize,
    ) -> Result<Option<PublishedNode>, String> {
        if let Some(set) = SetRef::unpack_value_opt(value) {
            self.container_membership(set.len(), depth)?;
            let mut edges = Vec::with_capacity(set.len());
            for child in set.iter() {
                edges.push(self.member_edge(Some(carrier), child, lowerer, depth + 1, false)?);
            }
            return Ok(Some(PublishedNode::Set(
                self.graph
                    .compact_edges(&edges)
                    .map_err(|e| e.to_string())?,
            )));
        }
        if let Some(list) = ListRef::from_value(value) {
            self.container_membership(list.content().len(), depth)?;
            let mut edges = Vec::new();
            for child in list.iter() {
                edges.push(self.member_edge(Some(carrier), child, lowerer, depth + 1, false)?);
            }
            return Ok(Some(PublishedNode::List(
                self.graph
                    .compact_edges(&edges)
                    .map_err(|e| e.to_string())?,
            )));
        }
        if let Some(tuple) = TupleRef::from_value(value) {
            self.container_membership(tuple.len(), depth)?;
            let mut edges = Vec::new();
            for child in tuple.iter() {
                edges.push(self.member_edge(Some(carrier), child, lowerer, depth + 1, false)?);
            }
            return Ok(Some(PublishedNode::Tuple(
                self.graph
                    .compact_edges(&edges)
                    .map_err(|e| e.to_string())?,
            )));
        }
        if let Some(dict) = DictRef::from_value(value) {
            self.container_membership(dict.iter().len().saturating_mul(2), depth)?;
            let mut edges = Vec::new();
            for (k, v) in dict.iter() {
                edges.push(self.member_edge(Some(carrier), k, lowerer, depth + 1, false)?);
                edges.push(self.member_edge(Some(carrier), v, lowerer, depth + 1, false)?);
            }
            return Ok(Some(PublishedNode::Dictionary(
                self.graph
                    .compact_edges(&edges)
                    .map_err(|e| e.to_string())?,
            )));
        }
        if let Some(fields) = StructRef::from_value(value) {
            self.container_membership(fields.iter().len(), depth)?;
            let mut names = Vec::new();
            let mut edges = Vec::new();
            for (name, v) in fields.iter() {
                names.push(self.text(name.as_str())?);
                edges.push(self.member_edge(Some(carrier), v, lowerer, depth + 1, false)?);
            }
            return Ok(Some(PublishedNode::Struct {
                names: names.into(),
                values: self
                    .graph
                    .compact_edges(&edges)
                    .map_err(|e| e.to_string())?,
            }));
        }
        if let Some((identity, count, has_schema, hidden, shared_names)) = provider_header(value) {
            // Provider fields are staged before capturing individual values.
            self.container_header(depth)?;
            self.membership(count)?;
            self.graph
                .producer_scratch()
                .charge_bytes(count * std::mem::size_of::<&str>())
                .map_err(|error| error.to_string())?;
            let mut fields = Vec::with_capacity(count);
            visit_provider_fields(value, &mut |name, child| {
                if fields.len() == count {
                    return Err("provider field count changed during capture".into());
                }
                fields.push((name, child));
                Ok(())
            })?;
            if fields.len() != count {
                return Err("provider field count changed during capture".into());
            }
            fields.sort_unstable_by_key(|(name, _)| *name);
            let shared_names = shared_names.filter(|names| {
                names
                    .iter()
                    .map(CompactString::as_str)
                    .eq(fields.iter().map(|(name, _)| *name))
            });
            let mut names = shared_names.is_none().then(|| Vec::with_capacity(count));
            let mut edges = Vec::with_capacity(count);
            // The returned provider is captured at depth zero and its
            // container opens at depth one. Report a single outer field.
            let report_field = depth == 1 && self.report_returned_provider_fields;
            for (name, child) in fields {
                if let Some(names) = &mut names {
                    names.push(self.text(name)?);
                }
                let field_entry = report_field.then(|| self.producer_visits());
                let edge = self
                    .member_edge(
                        Some(carrier),
                        child,
                        lowerer,
                        depth + 1,
                        self.inside_depset_member,
                    )
                    .map_err(|error| match field_entry {
                        Some(entry) if self.producer_visit_refusal().is_some()
                            || self.host_visit_refusal.is_some() => format!(
                            "{error} (field {name:.96}, type {:.64}, native visits at field entry {entry})",
                            child.get_type(),
                        ),
                        _ => error,
                    })?;
                edges.push(edge);
            }
            let files_to_run = hidden
                .map(|value| {
                    self.graph
                        .files_to_run_atom_borrowed(value)
                        .map_err(|e| e.to_string())
                })
                .transpose()?;
            return Ok(Some(PublishedNode::Provider(
                slug_build_api_v2::published_value::PublishedProvider {
                    identity,
                    names: match shared_names {
                        Some(names) => names,
                        None => Arc::<[CompactString]>::from(names.unwrap()).into(),
                    },
                    values: self
                        .graph
                        .compact_edges(&edges)
                        .map_err(|error| error.to_string())?,
                    has_schema,
                    files_to_run,
                },
            )));
        }
        Ok(None)
    }
}
use diagnostic::bounded_value_class;
use diagnostic::host_error;
pub(super) use diagnostic::provider_fields;
use diagnostic::provider_header;
use diagnostic::visit_provider_fields;

pub(super) fn provider_capture_identity(value: Value<'_>) -> String {
    let Some((identity, ..)) = provider_header(value) else {
        return format!("{:.96}", value.get_type());
    };
    let identity = identity.as_ref();
    match identity.user_id() {
        Some(id) => format!("{:.128}%{:.96}", id.source_label(), id.exported_name()),
        None => format!("{:.96}", identity.name()),
    }
}

#[cfg(test)]
mod tests;

mod compiled;
mod diagnostic;
mod frontier;
mod native_callable;
mod provider_constructor;

mod depset;

mod storage;

#[cfg(test)]
#[path = "graph/record_tests.rs"]
mod record_tests;

#[cfg(test)]
#[path = "graph/resource_set_quota_tests.rs"]
mod resource_set_quota_tests;

#[cfg(test)]
#[path = "graph/test_support.rs"]
pub(in crate::starlark_rule) mod loaded_source;

#[cfg(test)]
mod build_info_quota_tests;
