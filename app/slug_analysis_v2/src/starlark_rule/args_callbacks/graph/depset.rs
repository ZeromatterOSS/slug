//! Publish typed transitive links using borrowed frames and packed scratch.
use std::num::NonZeroU32;

use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::published_value::*;
use slug_loading_v2::provider::StarlarkDepset;
use slug_loading_v2::provider::StarlarkDepsetSuccessorGen as Successor;
use slug_loading_v2::provider::StarlarkDepsetView;
use slug_loading_v2::subrule_invocation::AnalysisArtifactValue;

use super::*;
use crate::analysis_value::published::CapturedSourceImport;
use crate::analysis_value::published::CapturedValue;

struct Frame<'v> {
    id: PublishedNodeId,
    view: StarlarkDepsetView<'v>,
    next: usize,
    pending_start: usize,
    edge_start: usize,
    borrow_files: bool,
}

#[derive(Clone, Copy)]
enum PendingSuccessor<'v> {
    Direct(Value<'v>),
    Source(CapturedValue),
    Resolved(PublishedDepsetInput),
}

struct SourceDemand {
    members: usize,
    import: Option<CapturedSourceImport>,
}

#[derive(Default)]
struct Draft<'v> {
    frames: Vec<Frame<'v>>,
    successors: Vec<PendingSuccessor<'v>>,
    edges: Vec<PublishedDepsetInput>,
    source_members: UnorderedMap<CapturedValue, ()>,
    source_coverage: UnorderedMap<NonZeroU32, SourceDemand>,
    frame_credit: storage::PeakCredit,
    successor_credit: storage::PeakCredit,
    edge_credit: storage::PeakCredit,
    source_members_credit: storage::PeakCredit,
    source_coverage_credit: storage::PeakCredit,
}

/// Each live capture owns a separate draft. Sequential siblings reuse its
/// empty buffers and the same peak credits without refunding the builder.
#[derive(Default)]
pub(super) struct DraftPool<'v> {
    slots: Vec<Option<Draft<'v>>>,
    active: usize,
    slot_credit: storage::PeakCredit,
}

impl<'v> DraftPool<'v> {
    fn take(&mut self, graph: &mut PublishedValueArenaBuilder) -> Result<Draft<'v>, String> {
        let slot = self.active;
        if slot == self.slots.len() {
            self.slot_credit
                .vector::<Option<Draft<'v>>>(&mut graph.producer_scratch(), slot + 1)?;
            self.slots.push(None);
        }
        self.active += 1;
        Ok(self.slots[slot].take().unwrap_or_default())
    }

    fn finish(&mut self, draft: Option<Draft<'v>>) {
        self.active -= 1;
        self.slots[self.active] = draft.map(|mut draft| {
            debug_assert!(draft.frames.is_empty());
            debug_assert!(draft.successors.is_empty());
            debug_assert!(draft.edges.is_empty());
            // A retained hash table can make a later tiny File batch scan the
            // earlier batch's entire capacity. Keep its existing local lifetime.
            draft.source_members = UnorderedMap::new();
            draft.source_coverage = UnorderedMap::new();
            draft.source_members_credit = storage::PeakCredit::default();
            draft.source_coverage_credit = storage::PeakCredit::default();
            draft
        });
    }
}

impl<'v> PublicationBuilder<'v> {
    pub(super) fn depset(
        &mut self,
        root: Value<'v>,
        root_id: PublishedNodeId,
        lowerer: &mut AnalysisValueLowerer<'v>,
        depth: usize,
    ) -> Result<bool, String> {
        let Some(view) = StarlarkDepset::borrow_from_value(root) else {
            return Ok(false);
        };
        self.host_visit()?;
        let mut draft = self.depset_drafts.take(&mut self.graph)?;
        let result = self.capture_depset(&mut draft, root_id, view, lowerer, depth);
        self.depset_drafts.finish(result.is_ok().then_some(draft));
        result.map(|()| true)
    }

    fn capture_depset(
        &mut self,
        draft: &mut Draft<'v>,
        root_id: PublishedNodeId,
        view: StarlarkDepsetView<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
        depth: usize,
    ) -> Result<(), String> {
        self.open_depset(draft, root_id, view)?;
        while let Some(frame) = draft.frames.last_mut() {
            if frame.next == frame.view.successor_count() {
                let frame = draft.frames.pop().unwrap();
                self.finish_depset(draft, frame, lowerer, depth)?;
                continue;
            }

            let successor = frame.view.successor(frame.next).unwrap();
            let carrier = frame.id;
            frame.next += 1;
            match successor {
                Successor::Direct(value) => {
                    frame.borrow_files =
                        frame.borrow_files && AnalysisArtifactValue::from_starlark(value).is_some();
                    draft.successor_credit.vector::<PendingSuccessor<'v>>(
                        &mut self.graph.producer_scratch(),
                        draft.successors.len() + 1,
                    )?;
                    draft.successors.push(PendingSuccessor::Direct(value));
                }
                Successor::Transitive(value) => {
                    let prefix = draft.successors.len() == frame.pending_start;
                    if prefix {
                        draft.edge_credit.vector::<PublishedDepsetInput>(
                            &mut self.graph.producer_scratch(),
                            draft.edges.len() + 1,
                        )?;
                    } else {
                        draft.successor_credit.vector::<PendingSuccessor<'v>>(
                            &mut self.graph.producer_scratch(),
                            draft.successors.len() + 1,
                        )?;
                    }
                    let (edge, child) =
                        if let Some(edge) = self.reuse_captured_value(value, depth, false)? {
                            (edge, None)
                        } else {
                            // One paid encounter checks the existing row or
                            // reserves its slot before opening the child.
                            let slot = self.roots.len();
                            match self.record_value(value, depth, |_| None)? {
                                ValueRecord::Ready(id) => {
                                    self.graph.node(id).map_err(
                                        |_| "incomplete or cyclic typed depset successor",
                                    )?;
                                    (PublishedEdge::Local(id), None)
                                }
                                ValueRecord::Reserved(id) => {
                                    let view = StarlarkDepset::borrow_from_value(value)
                                        .ok_or("transitive successor is not an actual depset")?;
                                    self.omit_original_anchor(slot, id, carrier)?;
                                    (PublishedEdge::Local(id), Some((id, view)))
                                }
                            }
                        };
                    let input = PublishedDepsetInput::transitive(edge);
                    if prefix {
                        // A leading transitive link is already resolved in
                        // final order. A child appends and drops its own span.
                        draft.edges.push(input);
                    } else {
                        draft.successors.push(PendingSuccessor::Resolved(input));
                    }
                    if let Some((id, view)) = child {
                        self.open_depset(draft, id, view)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn open_depset(
        &mut self,
        draft: &mut Draft<'v>,
        id: PublishedNodeId,
        view: StarlarkDepsetView<'v>,
    ) -> Result<(), String> {
        if view.depth > slug_build_api_v2::depset::MAX_DEPTH {
            return Err("typed depset logical depth exceeds 3500".into());
        }
        self.check_membership(view.successor_count())?;
        if view.successor_count() == 0
            && let Some(retained) = view.retained
            && !retained.is_empty()
        {
            let atom = self
                .graph
                .depset_atom_borrowed(retained)
                .map_err(|e| e.to_string())?;
            return self.set(id, PublishedNode::Native(atom));
        }
        draft
            .frame_credit
            .vector::<Frame<'v>>(&mut self.graph.producer_scratch(), draft.frames.len() + 1)?;
        draft.frames.push(Frame {
            id,
            view,
            next: 0,
            pending_start: draft.successors.len(),
            edge_start: draft.edges.len(),
            borrow_files: self.capture_origins.has_source_shards(),
        });
        Ok(())
    }

    fn depset_member(
        &mut self,
        carrier: PublishedNodeId,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
        depth: usize,
    ) -> Result<PublishedEdge, String> {
        // Reuse exact providers inside depset members, where other member
        // graphs can point at the same sealed dependency.
        let prior = std::mem::replace(&mut self.inside_depset_member, true);
        let edge = self.member_edge(Some(carrier), value, lowerer, depth, true);
        self.inside_depset_member = prior;
        edge
    }

    fn resolve_file_members(
        &mut self,
        draft: &mut Draft<'v>,
        id: PublishedNodeId,
        start: usize,
        lowerer: &mut AnalysisValueLowerer<'v>,
        depth: usize,
    ) -> Result<(), String> {
        draft.source_members.clear();
        draft.source_coverage.clear();
        for index in start..draft.successors.len() {
            self.host_visit()?;
            let PendingSuccessor::Direct(value) = draft.successors[index] else {
                continue;
            };
            // A File is a leaf. Lower local members during this walk and
            // defer candidates until their entire shard's demand is known.
            let origin = self
                .capture_origins
                .source_in_shard(value)
                .filter(|_| !self.values.contains_key(&value.identity()));
            let Some(origin) = origin else {
                let edge = self.depset_member(id, value, lowerer, depth)?;
                draft.successors[index] =
                    PendingSuccessor::Resolved(PublishedDepsetInput::direct(edge));
                continue;
            };
            draft.successors[index] = PendingSuccessor::Source(origin);
            if draft.source_members.contains_key(&origin) {
                continue;
            }
            draft.source_members_credit.map::<CapturedValue, ()>(
                &mut self.graph.producer_scratch(),
                draft.source_members.len() + 1,
            )?;
            draft.source_members.insert(origin, ());
            let slot = origin.arena_slot();
            if let Some(demand) = draft.source_coverage.get_mut(&slot) {
                demand.members += 1;
            } else {
                draft
                    .source_coverage_credit
                    .map::<NonZeroU32, SourceDemand>(
                        &mut self.graph.producer_scratch(),
                        draft.source_coverage.len() + 1,
                    )?;
                draft.source_coverage.insert(
                    slot,
                    SourceDemand {
                        members: 1,
                        import: None,
                    },
                );
            }
        }
        // A new import retains the whole shard. Select it only when every
        // original row replaces a File that this depset would have retained.
        draft
            .source_coverage
            .retain(|slot, demand| demand.members == self.capture_origins.source_shard_rows(*slot));
        Ok(())
    }

    fn finish_depset(
        &mut self,
        draft: &mut Draft<'v>,
        frame: Frame<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
        depth: usize,
    ) -> Result<(), String> {
        self.host_visit()?;
        let Frame {
            id,
            view,
            pending_start,
            edge_start,
            borrow_files,
            ..
        } = frame;
        let mut element_type = view
            .retained
            .map_or(AnalysisValueType::Empty, |value| value.element_type());
        if borrow_files && pending_start != draft.successors.len() {
            self.resolve_file_members(draft, id, pending_start, lowerer, depth + 1)?;
        }
        let prefix_len = draft.edges.len() - edge_start;
        if element_type == AnalysisValueType::Empty {
            for &input in &draft.edges[edge_start..] {
                self.host_visit()?;
                element_type = self.depset_input_element_type(input)?;
                if element_type != AnalysisValueType::Empty {
                    break;
                }
            }
        }
        // Append only the pending suffix before installing the complete span.
        let successors = &draft.successors[pending_start..];
        if !successors.is_empty() {
            draft.edge_credit.vector::<PublishedDepsetInput>(
                &mut self.graph.producer_scratch(),
                draft.edges.len() + successors.len(),
            )?;
        }
        for (ordinal, &successor) in successors.iter().enumerate() {
            // The host still accounts for every ordered successor and every
            // lowered direct value. Resolved transitive edges need no lookup.
            if !borrow_files {
                self.host_visit()?;
            }
            let input = match successor {
                PendingSuccessor::Direct(value) => PublishedDepsetInput::direct(
                    self.depset_member(id, value, lowerer, depth + 1)?,
                ),
                PendingSuccessor::Source(origin) => {
                    let slot = origin.arena_slot();
                    let edge = if let Some(demand) = draft.source_coverage.get_mut(&slot) {
                        // Coverage already inspected this exact occurrence.
                        // The enclosing depth and lookup belong to the shard
                        // binding. Installation checks and counts each edge.
                        let import = match demand.import {
                            Some(import) => import,
                            None => {
                                self.step(depth + 1)?;
                                let import = self
                                    .capture_origins
                                    .import_source_shard(slot, &mut self.graph)
                                    .map_err(|e| e.to_string())?;
                                demand.import = Some(import);
                                import
                            }
                        };
                        import.edge(origin).map_err(|e| e.to_string())?
                    } else {
                        let Some(Successor::Direct(value)) = view.successor(prefix_len + ordinal)
                        else {
                            return Err(
                                "a File demand must reference an original direct value".into()
                            );
                        };
                        self.depset_member(id, value, lowerer, depth + 1)?
                    };
                    PublishedDepsetInput::direct(edge)
                }
                PendingSuccessor::Resolved(input) => input,
            };
            if element_type == AnalysisValueType::Empty {
                element_type = self.depset_input_element_type(input)?;
            }
            draft.edges.push(input);
        }
        self.graph
            .set_depset(
                id,
                view.order,
                element_type,
                view.depth,
                view.occurrence.clone(),
                &draft.edges[edge_start..],
            )
            .map_err(|error| error.to_string())?;
        draft.edges.truncate(edge_start);
        draft.successors.truncate(pending_start);
        Ok(())
    }

    fn depset_input_element_type(
        &self,
        input: PublishedDepsetInput,
    ) -> Result<AnalysisValueType, String> {
        let edge = input.edge();
        if !input.is_transitive() {
            return self.graph.edge_value_type(edge).map_err(|e| e.to_string());
        }
        let row = match edge {
            PublishedEdge::Local(node) => self.graph.node(node),
            PublishedEdge::Imported { arena, node } => {
                self.graph.imports()[arena.index()].node(node)
            }
        }
        .map_err(|e| e.to_string())?;
        match row {
            PublishedNode::Depset(row) => Ok(row.element_type),
            PublishedNode::Native(atom) => match atom.value().kind() {
                AnalysisValueKind::Depset(child) => Ok(child.element_type()),
                _ => Err("invalid native transitive depset".into()),
            },
            _ => Err("invalid transitive depset".into()),
        }
    }
}
