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
use crate::analysis_value::published::CapturedValue;

struct Frame<'v> {
    id: PublishedNodeId,
    view: StarlarkDepsetView<'v>,
    next: usize,
    start: usize,
    borrow_files: bool,
}

#[derive(Clone, Copy)]
enum PendingSuccessor<'v> {
    Direct(Value<'v>),
    Resolved(PublishedDepsetInput),
}

#[derive(Default)]
struct Draft<'v> {
    frames: Vec<Frame<'v>>,
    successors: Vec<PendingSuccessor<'v>>,
    edges: Vec<PublishedDepsetInput>,
    source_members: UnorderedMap<CapturedValue, ()>,
    source_coverage: UnorderedMap<NonZeroU32, usize>,
    frame_credit: storage::PeakCredit,
    successor_credit: storage::PeakCredit,
    edge_credit: storage::PeakCredit,
    source_members_credit: storage::PeakCredit,
    source_coverage_credit: storage::PeakCredit,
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
        let mut draft = Draft::default();
        self.open_depset(&mut draft, root_id, view)?;
        while let Some(frame) = draft.frames.last_mut() {
            if frame.next == frame.view.successor_count() {
                let frame = draft.frames.pop().unwrap();
                self.finish_depset(&mut draft, frame, lowerer, depth)?;
                continue;
            }

            let successor = frame.view.successor(frame.next).unwrap();
            let carrier = frame.id;
            frame.next += 1;
            draft.successor_credit.vector::<PendingSuccessor<'v>>(
                &mut self.graph.producer_scratch(),
                draft.successors.len() + 1,
            )?;
            match successor {
                Successor::Direct(value) => {
                    frame.borrow_files =
                        frame.borrow_files && AnalysisArtifactValue::from_starlark(value).is_some();
                    draft.successors.push(PendingSuccessor::Direct(value));
                }
                Successor::Transitive(value) => {
                    if let Some(edge) = self.reuse_captured_value(value, depth, false)? {
                        draft.successors.push(PendingSuccessor::Resolved(
                            PublishedDepsetInput::transitive(edge),
                        ));
                        continue;
                    }
                    // One paid encounter checks the existing row or reserves
                    // its slot. Its parent keeps the exact resolved edge.
                    let slot = self.roots.len();
                    match self.record_value(value, depth)? {
                        ValueRecord::Existing(id) => {
                            self.graph
                                .node(id)
                                .map_err(|_| "incomplete or cyclic typed depset successor")?;
                            draft.successors.push(PendingSuccessor::Resolved(
                                PublishedDepsetInput::transitive(PublishedEdge::Local(id)),
                            ));
                        }
                        ValueRecord::Reserved(id) => {
                            let view = StarlarkDepset::borrow_from_value(value)
                                .ok_or("transitive successor is not an actual depset")?;
                            self.omit_original_anchor(slot, id, carrier)?;
                            draft.successors.push(PendingSuccessor::Resolved(
                                PublishedDepsetInput::transitive(PublishedEdge::Local(id)),
                            ));
                            self.open_depset(&mut draft, id, view)?;
                        }
                    }
                }
            }
        }
        Ok(true)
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
            start: draft.successors.len(),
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
            if draft.source_members.contains_key(&origin) {
                continue;
            }
            draft.source_members_credit.map::<CapturedValue, ()>(
                &mut self.graph.producer_scratch(),
                draft.source_members.len() + 1,
            )?;
            draft.source_members.insert(origin, ());
            let slot = origin.arena_slot();
            if let Some(count) = draft.source_coverage.get_mut(&slot) {
                *count += 1;
            } else {
                draft.source_coverage_credit.map::<NonZeroU32, usize>(
                    &mut self.graph.producer_scratch(),
                    draft.source_coverage.len() + 1,
                )?;
                draft.source_coverage.insert(slot, 1);
            }
        }
        // A new import retains the whole shard. Select it only when every
        // original row replaces a File that this depset would have retained.
        draft
            .source_coverage
            .retain(|slot, count| *count == self.capture_origins.source_shard_rows(*slot));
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
            start,
            borrow_files,
            ..
        } = frame;
        let mut element_type = view
            .retained
            .map_or(AnalysisValueType::Empty, |value| value.element_type());
        if borrow_files {
            self.resolve_file_members(draft, id, start, lowerer, depth + 1)?;
        }
        // Reuse one assembly buffer before appending to the arena's packed storage.
        let successors = &draft.successors[start..];
        draft
            .edge_credit
            .vector::<PublishedDepsetInput>(&mut self.graph.producer_scratch(), successors.len())?;
        for &successor in successors {
            // The host still accounts for every ordered successor and every
            // lowered direct value. Resolved transitive edges need no lookup.
            if !borrow_files {
                self.host_visit()?;
            }
            let input = match successor {
                PendingSuccessor::Direct(value) => {
                    let edge = if borrow_files
                        && let Some(origin) = self.capture_origins.source_in_shard(value)
                        && draft.source_coverage.contains_key(&origin.arena_slot())
                    {
                        self.step(depth + 1)?;
                        self.capture_origins
                            .import_edge(origin, &mut self.graph)
                            .map_err(|error| error.to_string())?
                    } else {
                        self.depset_member(id, value, lowerer, depth + 1)?
                    };
                    PublishedDepsetInput::direct(edge)
                }
                PendingSuccessor::Resolved(input) => input,
            };
            if element_type == AnalysisValueType::Empty {
                let edge = input.edge();
                element_type = if input.is_transitive() {
                    let row = match edge {
                        PublishedEdge::Local(node) => self.graph.node(node),
                        PublishedEdge::Imported { arena, node } => {
                            self.graph.imports()[arena.index()].node(node)
                        }
                    }
                    .map_err(|e| e.to_string())?;
                    match row {
                        PublishedNode::Depset(row) => row.element_type,
                        PublishedNode::Native(atom) => match atom.value().kind() {
                            AnalysisValueKind::Depset(child) => child.element_type(),
                            _ => return Err("invalid native transitive depset".into()),
                        },
                        _ => return Err("invalid transitive depset".into()),
                    }
                } else {
                    self.graph
                        .edge_value_type(edge)
                        .map_err(|e| e.to_string())?
                };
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
                &draft.edges,
            )
            .map_err(|error| error.to_string())?;
        draft.edges.clear();
        draft.successors.truncate(start);
        Ok(())
    }
}
