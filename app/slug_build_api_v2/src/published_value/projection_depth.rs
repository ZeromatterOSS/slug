//! Iterative native containment heights, distinct from typed depset depth.
use super::*;

struct Frame {
    node: usize,
    next: usize,
    end: usize,
    enclosing: usize,
    intrinsic: usize,
    complete: usize,
    incoming: usize,
}

/// All four arrays coexist with the seal's canonical source scratch and final
/// row arrays. The builder charges this conservative upper bound before seal.
fn scratch_bytes(rows: usize, references: usize) -> Option<usize> {
    let adjacency = references.checked_mul(std::mem::size_of::<PublishedDepsetInput>())?;
    let offsets = rows
        .checked_add(1)?
        .checked_mul(std::mem::size_of::<u32>())?;
    let colors = rows.checked_mul(std::mem::size_of::<(u16, u16)>())?;
    let frames = rows.checked_mul(std::mem::size_of::<Frame>())?;
    adjacency
        .checked_add(offsets)?
        .checked_add(colors)?
        .checked_add(frames)?
        .checked_add(4 * std::mem::size_of::<Vec<usize>>())
}
/// The exact number of expanded containment references, counted before
/// allocating the validator. A stored range can be used by more than one row.
pub(in crate::published_value) struct ProjectionLayout {
    rows: usize,
    references: usize,
}

impl ProjectionLayout {
    pub(in crate::published_value) fn scratch_bytes(&self) -> Result<usize, PublishedValueError> {
        scratch_bytes(self.rows, self.references)
            .ok_or(PublishedValueError::Limit("projection scratch"))
    }
}

pub(in crate::published_value) fn draft_layout(
    rows: &[Option<PublishedNode>],
    edges: &[PublishedEdge],
    depset_inputs: &[u64],
) -> Result<ProjectionLayout, PublishedValueError> {
    count_layout(
        rows.iter().map(|row| {
            row.as_ref()
                .ok_or(PublishedValueError::Invalid("incomplete row"))
        }),
        edges,
        depset_inputs,
    )
}

fn count_layout<'a>(
    rows: impl ExactSizeIterator<Item = Result<&'a PublishedNode, PublishedValueError>>,
    edges: &[PublishedEdge],
    depset_inputs: &[u64],
) -> Result<ProjectionLayout, PublishedValueError> {
    // Several rows may reuse one stored range. Count actual containment
    // references before allocating expanded adjacency, rather than assuming
    // that the stored-edge array bounds its multiplicity.
    let count = rows.len();
    let mut references = 0usize;
    for row in rows {
        visit_edges(row?, edges, depset_inputs, true, |_| {
            references = references
                .checked_add(1)
                .filter(|n| *n <= EDGE_LIMIT)
                .ok_or(PublishedValueError::Limit("projection references"))?;
            Ok(())
        })?;
    }
    Ok(ProjectionLayout {
        rows: count,
        references,
    })
}
fn resolve<'a>(
    edge: PublishedEdge,
    rows: &'a [PublishedNode],
    imports: &'a [PublishedValueArena],
) -> Result<&'a PublishedNode, PublishedValueError> {
    match edge {
        PublishedEdge::Local(id) => rows
            .get(id.index())
            .ok_or(PublishedValueError::Invalid("node")),
        PublishedEdge::Imported { arena, node } => imports
            .get(arena.index())
            .ok_or(PublishedValueError::Invalid("import"))?
            .node(node),
    }
}
fn weighted_edges(
    row: &PublishedNode,
    rows: &[PublishedNode],
    edges: &[PublishedEdge],
    depset_inputs: &[u64],
    imports: &[PublishedValueArena],
    mut visit: impl FnMut(PublishedDepsetInput) -> Result<(), PublishedValueError>,
) -> Result<(), PublishedValueError> {
    if let PublishedNode::Depset(depset) = row {
        if depset.depth > crate::depset::MAX_DEPTH {
            return Err(PublishedValueError::Limit("depset depth"));
        }
        for input in depset.successors.resolve(depset_inputs)?.iter() {
            let edge = input.edge();
            if input.is_transitive() {
                // Zero containment weight belongs only to a typed DAG edge.
                match resolve(edge, rows, imports)? {
                    PublishedNode::Depset(child) if child.depth <= crate::depset::MAX_DEPTH => {}
                    PublishedNode::Native(child)
                        if matches!(child.value().kind(),
                        AnalysisValueKind::Depset(d) if d.depth() <= crate::depset::MAX_DEPTH) => {}
                    _ => return Err(PublishedValueError::Invalid("transitive depset")),
                }
            }
            visit(input)?;
        }
        Ok(())
    } else {
        visit_edges(row, edges, depset_inputs, true, |edge| {
            visit(PublishedDepsetInput::direct(edge))
        })
    }
}
pub(super) struct ProjectionAdjacency {
    edges: Vec<PublishedDepsetInput>,
    offsets: Vec<u32>,
}

pub(super) fn adjacency(
    layout: ProjectionLayout,
    rows: &[PublishedNode],
    edges: &[PublishedEdge],
    depset_inputs: &[u64],
    imports: &[PublishedValueArena],
) -> Result<ProjectionAdjacency, PublishedValueError> {
    const { assert!(EDGE_LIMIT <= u32::MAX as usize) };
    if rows.len() != layout.rows {
        return Err(PublishedValueError::Invalid("projection row count"));
    }
    let mut adjacency = Vec::with_capacity(layout.references);
    let mut offsets = Vec::with_capacity(rows.len() + 1);
    offsets.push(0);
    for row in rows {
        weighted_edges(row, rows, edges, depset_inputs, imports, |edge| {
            if adjacency.len() == layout.references {
                return Err(PublishedValueError::Invalid("projection reference count"));
            }
            adjacency.push(edge);
            Ok(())
        })?;
        offsets.push(adjacency.len() as u32);
    }
    if adjacency.len() != layout.references {
        return Err(PublishedValueError::Invalid("projection reference count"));
    }
    Ok(ProjectionAdjacency {
        edges: adjacency,
        offsets,
    })
}
#[path = "projection_depth_native.rs"]
mod native;
use native::base;

fn merge(
    frame: &mut Frame,
    child: (usize, usize),
    weight: usize,
) -> Result<(), PublishedValueError> {
    frame.intrinsic = frame.intrinsic.max(child.0.saturating_add(weight));
    frame.complete = frame.complete.max(child.1.saturating_add(weight));
    if frame.enclosing.saturating_add(frame.complete) > DEPTH_LIMIT {
        return Err(PublishedValueError::Limit("projection depth"));
    }
    Ok(())
}

pub(super) fn validate(
    rows: &[PublishedNode],
    adjacency: &ProjectionAdjacency,
    imports: &[PublishedValueArena],
) -> Result<(usize, usize), PublishedValueError> {
    let ProjectionAdjacency { edges, offsets } = adjacency;
    // Each column: unseen0, active1, or completed2 + relative height.
    let mut colors = vec![(0u16, 0u16); rows.len()];
    let mut frames: Vec<Frame> = Vec::with_capacity(rows.len());
    let mut maximum = (0usize, 0usize);
    for root in 0..rows.len() {
        if colors[root].1 >= 2 {
            continue;
        }
        colors[root] = (1, 1);
        let root_base = base(&rows[root])?;
        frames.push(Frame {
            node: root,
            next: offsets[root] as usize,
            end: offsets[root + 1] as usize,
            enclosing: 0,
            intrinsic: root_base,
            complete: root_base,
            incoming: 0,
        });
        while let Some(frame) = frames.last_mut() {
            if frame.next == frame.end {
                let frame = frames.pop().unwrap();
                let heights = (frame.intrinsic, frame.complete);
                colors[frame.node] = ((heights.0 + 2) as u16, (heights.1 + 2) as u16);
                maximum.0 = maximum.0.max(heights.0);
                maximum.1 = maximum.1.max(heights.1);
                if let Some(parent) = frames.last_mut() {
                    merge(parent, heights, frame.incoming)?;
                }
                continue;
            }
            let input = edges[frame.next];
            let weight = usize::from(!input.is_transitive());
            frame.next += 1;
            match input.edge() {
                PublishedEdge::Imported { arena, node } => {
                    let arena = imports
                        .get(arena.index())
                        .ok_or(PublishedValueError::Invalid("import"))?;
                    arena.node(node)?;
                    merge(frame, (0, arena.shape().depth), weight)?;
                }
                PublishedEdge::Local(id) => {
                    let node = id.index();
                    let color = *colors
                        .get(node)
                        .ok_or(PublishedValueError::Invalid("node"))?;
                    if color.1 == 1 {
                        return Err(PublishedValueError::Unsupported("cyclic native projection"));
                    }
                    if color.1 >= 2 {
                        merge(
                            frame,
                            (usize::from(color.0 - 2), usize::from(color.1 - 2)),
                            weight,
                        )?;
                    } else {
                        let enclosing = frame.enclosing.saturating_add(weight);
                        if enclosing > DEPTH_LIMIT {
                            return Err(PublishedValueError::Limit("projection depth"));
                        }
                        let child_base = base(&rows[node])?;
                        if enclosing.saturating_add(child_base) > DEPTH_LIMIT {
                            return Err(PublishedValueError::Limit("projection depth"));
                        }
                        colors[node] = (1, 1);
                        frames.push(Frame {
                            node,
                            next: offsets[node] as usize,
                            end: offsets[node + 1] as usize,
                            enclosing,
                            intrinsic: child_base,
                            complete: child_base,
                            incoming: weight,
                        });
                    }
                }
            }
        }
    }
    Ok(maximum)
}

#[cfg(test)]
#[path = "projection_depth_tests.rs"]
mod tests;
