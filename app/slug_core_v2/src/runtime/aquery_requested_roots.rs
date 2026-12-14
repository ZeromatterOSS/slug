//! Independently selected ordinary root memberships for the installed Aquery receipt.

use std::fmt::Write as _;
use std::mem::size_of;
use std::sync::Arc;

use sha2::Digest;
use sha2::Sha256;
use slug_analysis_v2::ConfiguredAction;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::RunfilesSupport;
use slug_build_api_v2::SymlinkTarget;
use slug_build_api_v2::depset::DepsetTraversalError;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;

use super::BuildCommandEvaluation;
use super::Producers;
use super::refusal_reason;
use crate::runtime::PlannedAction;
use crate::runtime::action_prerequisites::runfiles;
use crate::runtime::action_prerequisites::symlink;

const MAX_ROOTS: usize = 128;
const SCOPE: GraphReceiptError = GraphReceiptError::Unsupported("requested publication roots");
const RUNFILES: GraphReceiptError = GraphReceiptError::Unsupported("coupled runfiles publication");
const WORK: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Visits);
const BYTES: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Bytes);
// Producer/output coordinates share one bounded table. The last member marks
// the alias chain which first inserted the row, to distinguish a cycle from reuse.
type Member = (u32, u32, u8);

pub(super) struct RequestedRoots {
    digests: [[u8; 32]; MAX_ROOTS],
    len: usize,
}

impl RequestedRoots {
    pub(super) fn commitments(&self) -> &[[u8; 32]] {
        &self.digests[..self.len]
    }
}

fn charge(budget: &mut (usize, usize), work: usize, bytes: usize) -> Result<(), GraphReceiptError> {
    let visits = budget.0.checked_sub(work).ok_or(WORK)?;
    let bytes = budget.1.checked_sub(bytes).ok_or(BYTES)?;
    *budget = (visits, bytes);
    Ok(())
}

struct Selected<'a, 'p> {
    producers: &'p Producers<'a>,
    coordinates: [Member; MAX_ROOTS],
    len: usize,
    supports: [Option<(&'a ConfiguredAction, &'a Arc<RunfilesSupport>)>; MAX_ROOTS],
    support_len: usize,
}

impl<'a> Selected<'a, '_> {
    fn select(
        &mut self,
        artifact: &AnalysisArtifact,
        budget: &mut (usize, usize),
    ) -> Result<Option<u32>, GraphReceiptError> {
        let chain = self.len as u8;
        let mut artifact = &*artifact;
        let mut original = None;
        loop {
            let (owner, output) = match artifact {
                AnalysisArtifact::Source(_) => break,
                AnalysisArtifact::WorkspaceStatus(_) => return Err(SCOPE),
                AnalysisArtifact::Derived { owner, output } => (owner, output),
            };
            charge(budget, 2 * self.len + 1, 0)?;
            let producer = self.producers.get(&(owner.clone(), output)).ok_or(SCOPE)?;
            let action = producer.declaration;
            original.get_or_insert(producer.ordinal);
            let coordinate = (producer.ordinal, producer.slot);
            let index = match self.coordinates[..self.len]
                .binary_search_by_key(&coordinate, |&(producer, slot, _)| (producer, slot))
            {
                Ok(index) if self.coordinates[index].2 == chain => return Err(SCOPE),
                Ok(_) => break,
                Err(index) => index,
            };
            if self.len == MAX_ROOTS {
                return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
            }
            self.coordinates.copy_within(index..self.len, index + 1);
            self.coordinates[index] = (coordinate.0, coordinate.1, chain);
            self.len += 1;
            if let Some(support) =
                runfiles::coupled_publication_support(action).map_err(|_| RUNFILES)?
            {
                self.enqueue_support(action, support, budget)?;
            } else if output.kind() == ActionOutputKind::RunfilesTree {
                return Err(RUNFILES);
            }
            if let Some(spec) = action.symlink_spec() {
                let target_bytes = match spec.target() {
                    SymlinkTarget::Artifact {
                        input: AnalysisArtifact::Derived { output, .. },
                        ..
                    } => output.path().len(),
                    _ => 0,
                };
                // The shared selector validates both declared path spellings.
                let path_work = spec
                    .output()
                    .path()
                    .len()
                    .checked_add(target_bytes)
                    .and_then(|bytes| bytes.checked_mul(3))
                    .ok_or(WORK)?;
                charge(budget, path_work, 0)?;
            }
            let Some((backing, _)) = symlink::publication_backing(action).map_err(|_| SCOPE)?
            else {
                break;
            };
            artifact = backing;
        }
        Ok(original)
    }

    fn enqueue_support(
        &mut self,
        action: &'a ConfiguredAction,
        support: &'a Arc<RunfilesSupport>,
        budget: &mut (usize, usize),
    ) -> Result<(), GraphReceiptError> {
        charge(budget, self.support_len + 1, 0)?;
        if self.supports[..self.support_len]
            .iter()
            .flatten()
            .any(|(_, other)| Arc::ptr_eq(support, other))
        {
            return Ok(());
        }
        let cell = self.supports.get_mut(self.support_len).ok_or(RUNFILES)?;
        *cell = Some((action, support));
        self.support_len += 1;
        Ok(())
    }

    fn expand_supports(&mut self, budget: &mut (usize, usize)) -> Result<(), GraphReceiptError> {
        let mut next = 0;
        while let Some((action, support)) = self.supports.get(next).copied().flatten() {
            next += 1;
            let public = support.manifest.as_ref().ok_or(RUNFILES)?;
            let mapping = support.repo_mapping_manifest.as_ref().ok_or(RUNFILES)?;
            for artifact in [&support.tree, public, mapping, &support.input_manifest] {
                let AnalysisArtifact::Derived { output, .. } = artifact else {
                    return Err(RUNFILES);
                };
                charge(budget, output.path().len().checked_add(2).ok_or(WORK)?, 0)?;
            }
            runfiles::validate_support(
                action,
                support,
                |artifact| {
                    let AnalysisArtifact::Derived { owner, output } = artifact else {
                        return Err("runfiles lineage requires a derived artifact".into());
                    };
                    self.producers
                        .get(&(owner.clone(), output))
                        .map(|producer| producer.declaration)
                        .ok_or_else(|| "runfiles lineage has no exact producer".into())
                },
                Arc::ptr_eq,
            )
            .map_err(|_| RUNFILES)?;
            // The public MANIFEST belongs to its own exact producer even though
            // Build publishes it inside the tree's physical replacement.
            runfiles::visit_publication_members(
                support,
                &mut (&mut *self, &mut *budget),
                |state, visit| {
                    support
                        .visit_layout_constituents_charged(
                            state,
                            |(_, budget), work, bytes| charge(budget, work, bytes),
                            visit,
                            || RUNFILES,
                        )
                        .map_err(|error| match error {
                            DepsetTraversalError::Operation(cause) => cause,
                            _ => BYTES,
                        })
                },
                |(selected, budget), artifact| selected.select(artifact, budget).map(|_| ()),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn capture(
    evaluation: &BuildCommandEvaluation,
    producers: &Producers<'_>,
    budget: &mut (usize, usize),
) -> Result<RequestedRoots, GraphReceiptError> {
    capture_with_seeds(evaluation, producers, budget, |_| {})
}

pub(super) enum OrdinarySeed {
    Producer(u32),
    Complete,
}

pub(super) fn capture_with_seeds(
    evaluation: &BuildCommandEvaluation,
    producers: &Producers<'_>,
    budget: &mut (usize, usize),
    mut seed: impl FnMut(OrdinarySeed),
) -> Result<RequestedRoots, GraphReceiptError> {
    // Cover the sorted coordinate scratch and its fixed terminal commitment rows.
    charge(
        budget,
        2 * MAX_ROOTS,
        size_of::<Selected<'_, '_>>() + 2 * size_of::<RequestedRoots>(),
    )?;
    let mut selected = Selected {
        producers,
        coordinates: [(0, 0, 0); MAX_ROOTS],
        len: 0,
        supports: [None; MAX_ROOTS],
        support_len: 0,
    };
    for depset in evaluation
        .requested_group_inputs_for_receipt()
        .ok_or(SCOPE)?
    {
        charge(budget, 1, 0)?;
        let values = depset
            .to_list_charged(|work, bytes| charge(budget, work, bytes))
            .map_err(|error| match error {
                DepsetTraversalError::Operation(cause) => cause,
                _ => BYTES,
            })?;
        for value in values {
            charge(budget, 1, 0)?;
            let AnalysisValueKind::Artifact(artifact) = value.kind() else {
                return Err(SCOPE);
            };
            if let Some(ordinal) = selected.select(artifact, budget)? {
                seed(OrdinarySeed::Producer(ordinal));
            }
        }
    }
    seed(OrdinarySeed::Complete);
    selected.expand_supports(budget)?;
    let len = selected.len;
    if len == 0 {
        return Err(SCOPE);
    }

    let mut roots = RequestedRoots {
        digests: [[0; 32]; MAX_ROOTS],
        len,
    };
    let coordinates = &selected.coordinates[..len];
    let mut next = 0;
    let mut global = 0;
    for (owner_index, node) in evaluation.analyses().enumerate() {
        charge(budget, 1, 0)?;
        let end = global + node.actions().len();
        while next < len && (coordinates[next].0 as usize) < end {
            let ordinal = coordinates[next].0;
            let local = (ordinal as usize).checked_sub(global).ok_or(SCOPE)?;
            let action = node.actions().get(local).ok_or(SCOPE)?;
            // Aquery's declaration IDs do not coalesce physically equivalent
            // cross-owner actions. Refuse that root until its representative is joined.
            if !evaluation.is_execution_representative(owner_index, local) {
                return Err(GraphReceiptError::Unsupported(
                    "coalesced requested producer",
                ));
            }
            charge(budget, 1 + action.outputs().len(), 0)?;
            let owner = node.configured_target_key().ok_or(SCOPE)?;
            let (producer, bytes) = PlannedAction::bootstrap_producer_digest(
                owner, local, action, budget.1,
            )
            .map_err(|why| match why {
                "bootstrap producer encoding exceeds 512 KiB" => BYTES,
                _ => SCOPE,
            })?;
            charge(budget, 0, bytes)?;
            while let Some(&(_, slot, _)) = coordinates.get(next).filter(|row| row.0 == ordinal) {
                let output = action.outputs().get(slot as usize).ok_or(SCOPE)?;
                let path = output.path().as_bytes();
                charge(
                    budget,
                    1,
                    path.len() + b"slug.bootstrap-requested-root\0\x01".len() + 32 + 1 + 8,
                )?;
                roots.digests[next] = publication_coordinate(&producer, output.kind(), path)?;
                next += 1;
            }
        }
        if next == len {
            // Terminal JSON is ASCII and contains only the bounded commitments.
            charge(budget, len, 192 + len * 67)?;
            return Ok(roots);
        }
        global = end;
    }
    Err(SCOPE)
}

/// Exact Build publication identity without materialized bytes or plan ordinals.
pub(in crate::runtime) fn publication_coordinate(
    producer: &[u8; 32],
    kind: ActionOutputKind,
    path: &[u8],
) -> Result<[u8; 32], GraphReceiptError> {
    let kind = match kind {
        ActionOutputKind::File => 1,
        ActionOutputKind::Directory => 2,
        ActionOutputKind::RunfilesTree => 4,
        ActionOutputKind::Symlink => return Err(SCOPE),
    };
    let mut digest = Sha256::new();
    digest.update(b"slug.bootstrap-requested-root\0\x01");
    digest.update(producer);
    digest.update([kind]);
    digest.update((path.len() as u64).to_be_bytes());
    digest.update(path);
    Ok(digest.finalize().into())
}

pub(super) fn append_terminal(
    output: &mut String,
    declarations: &[u8; 32],
    roots: Result<RequestedRoots, GraphReceiptError>,
) {
    write!(
        output,
        r#"{{"slug_aquery_requested_roots":{{"version":1,"declarations_sha256":"{}","#,
        hex::encode(declarations)
    )
    .unwrap();
    match roots {
        Ok(roots) => {
            output.push_str("\"commitments\":[");
            for (index, digest) in roots.commitments().iter().enumerate() {
                if index != 0 {
                    output.push(',');
                }
                write!(output, "\"{}\"", hex::encode(digest)).unwrap();
            }
            output.push(']');
        }
        Err(error) => {
            let reason = match error {
                GraphReceiptError::Unsupported("coalesced requested producer") => {
                    "coalesced_producer"
                }
                GraphReceiptError::Unsupported("coupled runfiles publication") => {
                    "coupled_runfiles"
                }
                GraphReceiptError::Unsupported("requested roots residual unavailable") => {
                    "residual_unavailable"
                }
                _ => refusal_reason(error),
            };
            write!(output, "\"refusal\":\"{reason}\"").unwrap();
        }
    }
    output.push_str("}}\n");
}
