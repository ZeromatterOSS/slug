//! Iterative native containment heights, distinct from typed depset depth.
use super::*;

/// All five arrays coexist with the seal's canonical source scratch and final
/// row arrays. The builder charges this conservative upper bound before seal.
fn scratch_bytes(rows: usize, references: usize) -> Option<usize> {
    let adjacency = references.checked_mul(std::mem::size_of::<PublishedDepsetInput>())?;
    let offsets = rows
        .checked_add(1)?
        .checked_mul(std::mem::size_of::<u32>())?;
    let rows = rows.checked_mul(
        std::mem::size_of::<u32>()
            + std::mem::size_of::<u16>()
            + std::mem::size_of::<PublishedNodeId>(),
    )?;
    adjacency
        .checked_add(offsets)?
        .checked_add(rows)?
        .checked_add(5 * std::mem::size_of::<Vec<u32>>())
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
pub(in crate::published_value) struct ProjectionAdjacency {
    edges: Vec<PublishedDepsetInput>,
    offsets: Vec<u32>,
}

impl ProjectionAdjacency {
    pub(in crate::published_value) fn inputs(
        &self,
        node: PublishedNodeId,
    ) -> &[PublishedDepsetInput] {
        let index = node.index();
        &self.edges[self.offsets[index] as usize..self.offsets[index + 1] as usize]
    }
}

pub(super) fn adjacency(
    layout: ProjectionLayout,
    rows: &[PublishedNode],
    edges: &[PublishedEdge],
    depset_inputs: &[u64],
    imports: &[PublishedValueArena],
    incoming: &mut [u32],
) -> Result<ProjectionAdjacency, PublishedValueError> {
    const { assert!(EDGE_LIMIT <= u32::MAX as usize) };
    if rows.len() != layout.rows || incoming.len() != layout.rows {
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
            if let PublishedEdge::Local(node) = edge.edge() {
                *incoming
                    .get_mut(node.index())
                    .ok_or(PublishedValueError::Invalid("node"))? += 1;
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

/// Visit each row after its local parents. The largest incoming distance
/// accounts for every enclosing path before applying the row's native height.
/// The observer receives a row boundary followed by its checked local edges.
pub(in crate::published_value) fn validate_ordered(
    rows: &[PublishedNode],
    adjacency: &ProjectionAdjacency,
    imports: &[PublishedValueArena],
    mut incoming: Vec<u32>,
    mut observe: impl FnMut(PublishedNodeId, Option<PublishedNodeId>) -> Result<(), PublishedValueError>,
) -> Result<(usize, usize), PublishedValueError> {
    const { assert!(DEPTH_LIMIT < u16::MAX as usize) };
    let mut heights = vec![0u16; rows.len()];
    let mut ready = Vec::with_capacity(rows.len());
    ready.extend(
        incoming
            .iter()
            .enumerate()
            .filter(|(_, count)| **count == 0)
            .map(|(index, _)| PublishedNodeId(index as u32)),
    );
    let mut next = 0;
    let mut intrinsic = 0;
    let mut complete = 0;
    while let Some(&node) = ready.get(next) {
        next += 1;
        observe(node, None)?;
        let arrival = usize::from(heights[node.index()]);
        let local = arrival + base(&rows[node.index()])?;
        if local > DEPTH_LIMIT {
            return Err(PublishedValueError::Limit("projection depth"));
        }
        intrinsic = intrinsic.max(local);
        complete = complete.max(local);
        for input in adjacency.inputs(node) {
            let next_height = arrival + usize::from(!input.is_transitive());
            if next_height > DEPTH_LIMIT {
                return Err(PublishedValueError::Limit("projection depth"));
            }
            match input.edge() {
                PublishedEdge::Local(child) => {
                    observe(node, Some(child))?;
                    let child_height = &mut heights[child.index()];
                    *child_height = (*child_height).max(next_height as u16);
                    let count = &mut incoming[child.index()];
                    *count -= 1;
                    if *count == 0 {
                        ready.push(child);
                    }
                }
                PublishedEdge::Imported { arena, node } => {
                    let arena = imports
                        .get(arena.index())
                        .ok_or(PublishedValueError::Invalid("import"))?;
                    arena.node(node)?;
                    let foreign = next_height.saturating_add(arena.shape().depth);
                    if foreign > DEPTH_LIMIT {
                        return Err(PublishedValueError::Limit("projection depth"));
                    }
                    intrinsic = intrinsic.max(next_height);
                    complete = complete.max(foreign);
                }
            }
        }
    }
    if next != rows.len() {
        return Err(PublishedValueError::Unsupported("cyclic native projection"));
    }
    Ok((intrinsic, complete))
}

#[cfg(test)]
#[path = "projection_depth_tests.rs"]
mod tests;
