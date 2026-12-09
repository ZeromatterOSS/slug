//! Bounded typed native frontiers. Physical views and native semantic payloads
//! are both inspected; runtime caches are never evaluated during publication.
use slug_build_api_v2::published_value::*;

use super::*;

impl<'v> PublicationBuilder<'v> {
    pub(super) fn function_symbol(
        &mut self,
        value: Value<'v>,
        depth: usize,
    ) -> Result<PublishedFunctionSymbol, String> {
        let inspected =
            starlark::eval::inspect_function_symbol(value).ok_or("missing actual Def symbol")?;
        let entry_visits = self.graph.charged_visits();
        let owner = slug_loading_v2::function_owner::function_symbol_owner_ref(value)
            .map_err(|error| {
                format!(
                    "function symbol owner resolution (publisher visits {entry_visits}): {error}"
                )
            })?
            .ok_or("missing modeled function owner")?;
        self.graph.audit_function_row_owner_at_depth(owner, depth).map_err(|error| {
            format!("actual function owner publication quota: {error}; domain={:?}; owner={:?}; aggregate_visits={}; local={:?}; entry_visits={entry_visits}; accepted_delta={}; intrinsic={:?}; stable_key={:?}; input_validity={:?}", owner.domain(), owner.retained_shape(), self.graph.charged_visits(), self.graph.local_shape(), self.graph.charged_visits().saturating_sub(entry_visits), owner.intrinsic_shape(), owner.stable_key().retained_shape(), owner.input_validity().retained_shape())
        })?;
        if let starlark::eval::FunctionSymbolStateRef::Global { name } = inspected.state() {
            self.graph
                .charge_bytes(name.len().saturating_add(std::mem::size_of::<Arc<str>>()))
                .map_err(|e| e.to_string())?;
        }
        slug_loading_v2::function_owner::snapshot_function_symbol(value)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "missing modeled function owner".into())
    }

    pub(super) fn frontier(
        &mut self,
        carrier: PublishedNodeId,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
        depth: usize,
    ) -> Result<Option<PublishedNode>, String> {
        if let Some((target, views)) =
            crate::analysis_value::published::configured_target_view(value)
        {
            let source_file = SourceFileTarget::from_target(target);
            if source_file.is_none() {
                self.graph
                    .audit_owner_configured_target_at_depth(target, depth)
                    .map_err(|e| e.to_string())?;
            }
            self.membership(target.providers().len())?;
            if target.providers().len() != views.len() {
                return Err("configured target physical/native provider map mismatch".into());
            }
            if let Some(source) = source_file
                .as_ref()
                .filter(|source| source.has_matching_label())
            {
                self.step(depth)?;
                if views
                    .iter()
                    .next()
                    .is_none_or(|(identity, _)| !identity.is_builtin("DefaultInfo"))
                {
                    return Err("configured target physical/native provider order mismatch".into());
                }
                return self
                    .graph
                    .compact_source_file_target(source, depth)
                    .map(Some)
                    .map_err(|error| error.to_string());
            }
            let mut providers = if views.len() == 1 {
                Vec::new()
            } else {
                Vec::with_capacity(views.len())
            };
            // Both maps use the retained provider order. Replay borrows this
            // exact positional correspondence from the immutable target view.
            for ((identity, provider), (visible_identity, view)) in
                target.providers().iter().zip(views.iter())
            {
                self.step(depth)?;
                if visible_identity != identity {
                    return Err("configured target physical/native provider order mismatch".into());
                }
                let view = self.original_child(carrier, view.to_value(), lowerer, depth + 1)?;
                if let Some(source) = &source_file {
                    if let Some(row) = self
                        .graph
                        .reuse_source_file_target(source, view, depth)
                        .map_err(|e| e.to_string())?
                    {
                        return Ok(Some(row));
                    }
                    self.graph
                        .audit_owner_configured_target_at_depth(target, depth)
                        .map_err(|e| e.to_string())?;
                }
                let provider = self
                    .graph
                    .target_provider(provider, view)
                    .map_err(|e| e.to_string())?;
                if views.len() == 1 {
                    if let PublishedTargetProvider::FileDefault(default) = provider {
                        let row = self
                            .graph
                            .file_target(target.identity(), default)
                            .map_err(|e| e.to_string())?;
                        return Ok(Some(row));
                    }
                    providers.reserve_exact(1);
                }
                providers.push(provider);
            }
            return Ok(Some(PublishedNode::ConfiguredTarget {
                identity: target.identity().clone(),
                providers: providers.into(),
            }));
        }
        if let Some(header) = slug_loading_v2::cc_variables_header(value) {
            self.membership(header.local_count)?;
            let mut locals = Vec::with_capacity(header.local_count);
            slug_loading_v2::visit_cc_variables_locals(value, &mut |name, child| {
                locals.push((
                    self.text(name)?,
                    PublishedEdge::Local(self.value(child, lowerer, depth + 1)?),
                ));
                Ok::<_, String>(())
            })
            .ok_or("missing C++ variable locals")??;
            locals.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            let parent = header
                .parent
                .map(|value| {
                    self.value(value, lowerer, depth + 1)
                        .map(PublishedEdge::Local)
                })
                .transpose()?;
            let entries =
                slug_loading_v2::snapshot_cc_variables_seed_bounded(value, &mut |bytes, edges| {
                    self.graph.charge_bytes(bytes).map_err(|e| e.to_string())?;
                    self.membership(edges)
                })?
                .ok_or("missing C++ variable seed")?;
            let mut seed = Vec::with_capacity(entries.len());
            for (name, entry) in entries {
                self.step(depth)?;
                use slug_build_api_v2::cc_variables::CcVariableCacheEntry;
                let entry = match entry {
                    CcVariableCacheEntry::Value(value) => PublishedVariableSeed::Value(
                        PublishedEdge::Local(self.value(value, lowerer, depth + 1)?),
                    ),
                    CcVariableCacheEntry::Sequence(values) => {
                        let values = values
                            .iter()
                            .map(|value| self.value(*value, lowerer, depth + 1))
                            .collect::<Result<Vec<_>, _>>()?;
                        PublishedVariableSeed::Sequence(self.edges(&values)?)
                    }
                    CcVariableCacheEntry::Missing => PublishedVariableSeed::Missing,
                    CcVariableCacheEntry::Error(error) => PublishedVariableSeed::Error(error),
                };
                seed.push((name, entry));
            }
            seed.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            return Ok(Some(PublishedNode::CcVariables(PublishedCcVariables {
                kind: header.kind,
                occurrence: header.occurrence.clone(),
                parent,
                locals: locals.into(),
                seed: seed.into(),
            })));
        }
        Ok(None)
    }
}
