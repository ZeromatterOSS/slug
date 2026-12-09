//! Preserve typed DAG rows with iterative dense postorder projection.
use super::*;

#[derive(Default)]
struct DepsetProjectionCredit {
    temporary: usize,
    construction: usize,
}

impl Projector {
    fn reserve_depset_batch(
        &mut self,
        credit: &mut DepsetProjectionCredit,
        nodes: usize,
        edges: usize,
    ) -> Result<(), String> {
        self.budget.reserve_temporary(&mut credit.temporary, || {
            budget::caller_temporary_peak(nodes, edges)
        })
    }
    pub(super) fn depset(&mut self, root: &PublishedValueRef) -> Result<AnalysisValue, String> {
        let mut credit = DepsetProjectionCredit::default();
        let result = self.depset_inner(root, &mut credit);
        self.budget
            .release_temporary(credit.temporary + credit.construction);
        let value = result.and_then(|native| self.project_depset_root(root, native));
        if value.is_err() {
            self.budget.poison();
        }
        value
    }
    fn depset_inner(
        &mut self,
        root: &PublishedValueRef,
        credit: &mut DepsetProjectionCredit,
    ) -> Result<AnalysisDepset, String> {
        if let Some(value) = self.depsets.get(&root.identity()) {
            return Ok(value.clone());
        }
        let mut stack = Vec::new();
        let mut local = UnorderedMap::new();
        let mut active = UnorderedMap::new();
        let mut originals = Vec::new();
        let mut graph = Vec::new();
        let mut visits = 0usize;
        let mut nodes = 0usize;
        let mut edges = 0usize;
        self.reserve_depset_batch(credit, 0, 0)?;
        stack.push((root.clone(), false));
        while let Some((original, exiting)) = stack.pop() {
            visits = visits
                .checked_add(1)
                .filter(|n| *n <= NODE_LIMIT)
                .ok_or("typed depset projection visit limit")?;
            let identity = original.identity();
            if self.values.contains_key(&identity)
                || self.depsets.contains_key(&identity)
                || local.contains_key(&identity)
            {
                continue;
            }
            let PublishedNode::Depset(row) = original.node() else {
                return Err("typed projection starts from a depset row".into());
            };
            if row.depth > slug_build_api_v2::depset::MAX_DEPTH {
                return Err("typed depset projection logical depth exceeds 3500".into());
            }
            let inputs = original.arena().depset_inputs(row).map_err(err)?;
            if !exiting {
                if active.contains_key(&identity) {
                    return Err("cyclic typed depset projection".into());
                }
                nodes = nodes.checked_add(1).ok_or("typed projection node limit")?;
                edges = edges
                    .checked_add(inputs.len())
                    .ok_or("typed projection edge limit")?;
                if nodes > NODE_LIMIT || edges > EDGE_LIMIT {
                    return Err("typed projection shape limit".into());
                }
                self.reserve_depset_batch(credit, nodes, edges)?;
                active.insert(identity, ());
                stack.push((original.clone(), true));
                for input in inputs.iter().rev() {
                    if input.is_transitive() {
                        let child = original.arena().resolve(input.edge()).map_err(err)?;
                        if matches!(child.node(), PublishedNode::Depset(_)) {
                            stack.push((child, false));
                        } else {
                            let projected = self.project_value(&child)?;
                            if !matches!(projected.kind(), AnalysisValueKind::Depset(_)) {
                                return Err("invalid transitive depset projection".into());
                            }
                        }
                    }
                }
                continue;
            }
            self.reserve_depset_batch(credit, nodes, edges)?;
            let mut successors = Vec::with_capacity(inputs.len());
            for input in inputs.iter() {
                visits = visits
                    .checked_add(1)
                    .filter(|n| *n <= NODE_LIMIT)
                    .ok_or("typed depset projection visit limit")?;
                let edge = input.edge();
                successors.push(if input.is_transitive() {
                    let child = original.arena().resolve(edge).map_err(err)?;
                    if let Some(id) = local.get(&child.identity()) {
                        AnalysisDepsetGraphInput::Local(*id)
                    } else if let Some(child) = self.depsets.get(&child.identity()) {
                        AnalysisDepsetGraphInput::External(child.clone())
                    } else {
                        let value = self.project_value(&child)?;
                        let AnalysisValueKind::Depset(child) = value.kind() else {
                            return Err("invalid completed transitive depset".into());
                        };
                        AnalysisDepsetGraphInput::External(child.clone())
                    }
                } else {
                    AnalysisDepsetGraphInput::Direct(self.edge(&original, edge)?)
                });
            }
            let source = match successors.as_slice() {
                [AnalysisDepsetGraphInput::Local(child)] => {
                    let child_original: &PublishedValueRef = &originals[*child];
                    let PublishedNode::Depset(child_row) = child_original.node() else {
                        return Err("invalid local depset row".into());
                    };
                    if row.order != child_row.order {
                        AnalysisDepsetGraphRow::Local(*child)
                    } else {
                        AnalysisDepsetGraphRow::Successors(successors)
                    }
                }
                [AnalysisDepsetGraphInput::External(child)] if row.order != child.order() => {
                    AnalysisDepsetGraphRow::External(child.clone())
                }
                _ => AnalysisDepsetGraphRow::Successors(successors),
            };
            local.insert(identity.clone(), graph.len());
            graph.push(AnalysisDepsetGraphNode::new(
                row.occurrence.clone(),
                row.order,
                row.depth,
                source,
            ));
            originals.push(original);
            active.remove(&identity);
        }
        self.reserve_depset_batch(credit, nodes, edges)?;
        // Only the native store survives conversion. Reserve the construction
        // arrays while they are live, including the returned root vector.
        self.budget
            .reserve_temporary(&mut credit.construction, || {
                AnalysisDepset::local_graph_storage_upper_bound(nodes, edges)
                    .ok_or_else(|| "typed projection native peak overflow".into())
            })?;
        let values = AnalysisDepset::from_local_graph(graph).map_err(err)?;
        let retained = values.first().map_or(0, AnalysisDepset::local_store_bytes);
        self.budget
            .retain_temporary(&mut credit.construction, retained)?;
        let memo_count = self.depsets.len().checked_add(originals.len());
        self.budget
            .reserve_forecast(&mut self.depset_memo_credit, || {
                let count = memo_count.ok_or("projection memo count overflow")?;
                budget::map_peak::<PublishedValueIdentity, AnalysisDepset>(count)
            })?;
        for (original, value) in originals.into_iter().zip(values) {
            self.depsets.insert(original.identity(), value);
        }
        self.depsets
            .get(&root.identity())
            .cloned()
            .ok_or_else(|| "missing projected typed root".into())
    }

    fn project_depset_root(
        &mut self,
        root: &PublishedValueRef,
        native: AnalysisDepset,
    ) -> Result<AnalysisValue, String> {
        self.budget
            .charge(2 * AnalysisValue::storage_allocation_bytes())?;
        let mut validation = 0;
        let mut budget_error = None;
        let result =
            AnalysisValue::with_depset_original_origin_budgeted(native, root.clone(), |bytes| {
                self.budget
                    .reserve_temporary(&mut validation, || Ok(bytes))
                    .map_err(|error| {
                        budget_error = Some(error);
                        PublishedValueError::Limit("depset validation scratch")
                    })
            });
        self.budget.release_temporary(validation);
        let value = result.map_err(|error| budget_error.unwrap_or_else(|| err(error)))?;
        self.memoize_value(root.identity(), value)
    }
}
