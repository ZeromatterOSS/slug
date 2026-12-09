//! Outward native projections are built only after original roots and rows seal.
use std::mem::size_of;

use compact_str::CompactString;
use slug_build_api_v2::published_value::*;
use slug_build_api_v2::*;
use starlark_map::small_map::SmallMap;
use starlark_map::unordered_map::UnorderedMap;

use super::original_roots::OriginalReplay;
use super::original_roots::ReplayError;

#[derive(Default)]
pub(crate) struct Projector {
    values: UnorderedMap<PublishedValueIdentity, AnalysisValue>,
    value_memo_credit: usize,
    // Phase-only native typed rows; outward wrappers are made on demand.
    depsets: UnorderedMap<PublishedValueIdentity, AnalysisDepset>,
    depset_memo_credit: usize,
    originals: OriginalReplay,
    budget: budget::ProjectionBudget,
}
impl Projector {
    pub(crate) fn value(&mut self, original: &PublishedValueRef) -> Result<AnalysisValue, String> {
        self.budget.admit_arena(original.arena())?;
        self.project_value(original)
    }

    #[cfg(test)]
    pub(crate) fn outward_budget_for_test(&self) -> (usize, usize) {
        (self.budget.used(), self.values.len())
    }

    pub(crate) fn charge_outward_storage(&mut self, bytes: usize) -> Result<(), String> {
        self.budget.charge(bytes)
    }

    pub(crate) fn charge_provider_copy(
        &mut self,
        provider: &ProviderOccurrence,
    ) -> Result<(), String> {
        let fields = provider.fields();
        self.charge_outward_storage(sum_bytes([
            fields
                .retained_storage_bytes_upper_bound()
                .ok_or("provider copy storage overflow")?,
            text_bytes(fields.keys())?,
            provider_identity_clone_bytes(provider.identity()),
        ])?)
    }

    pub(crate) fn charge_provider_collection(
        &mut self,
        providers: &[ProviderValue],
    ) -> Result<(), String> {
        self.charge_provider_table(providers.len())?;
        self.charge_outward_storage(sum_bytes(providers.iter().map(
            |provider| match provider {
                ProviderValue::Occurrence(provider) => {
                    provider_identity_clone_bytes(provider.identity())
                }
                _ => 0,
            },
        ))?)
    }

    fn charge_provider_table(&mut self, count: usize) -> Result<(), String> {
        self.charge_outward_storage(sum_bytes([
            arc_bytes::<SmallMap<ProviderIdentity, ProviderValue>>(1)?,
            small_map_bytes::<ProviderIdentity, ProviderValue>(count)?,
        ])?)
    }

    fn memoize_value(
        &mut self,
        key: PublishedValueIdentity,
        value: AnalysisValue,
    ) -> Result<AnalysisValue, String> {
        let count = self.values.len() + 1;
        self.budget
            .reserve_forecast(&mut self.value_memo_credit, || {
                budget::map_peak::<PublishedValueIdentity, AnalysisValue>(count)
            })?;
        self.values.insert(key, value.clone());
        Ok(value)
    }

    fn with_temporary<T>(
        &mut self,
        bytes: usize,
        construct: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut credit = 0;
        self.budget.reserve_temporary(&mut credit, || Ok(bytes))?;
        let result = construct(self);
        self.budget.release_temporary(credit);
        result
    }

    // The public entry paid the sealed arena's complete closure. Every call
    // below starts at that root or follows a checked edge in its closure.
    fn project_value(&mut self, original: &PublishedValueRef) -> Result<AnalysisValue, String> {
        let key = original.identity();
        if let Some(value) = self.values.get(&key) {
            return Ok(value.clone());
        }
        let wrappers = match original.node() {
            PublishedNode::Native(_)
            | PublishedNode::SourceArtifact(_)
            | PublishedNode::Provider(_) => 1,
            PublishedNode::Depset(_) => return self.depset(original),
            PublishedNode::Set(_) => return Err("outward set projection is unsupported".into()),
            PublishedNode::Intrinsic(_) => {
                return Err(
                    "native API descriptors cannot be projected as Starlark function tokens".into(),
                );
            }
            PublishedNode::Code(_) | PublishedNode::Cell { .. } => {
                return Err("code/cell descriptors have no outward native projection".into());
            }
            _ => 2,
        };
        self.budget
            .charge(wrappers * AnalysisValue::storage_allocation_bytes())?;
        // Seal has already refused projection-containment cycles. Functions and
        // constructors are symbolic leaves; their captures remain arena edges.
        let projected = match original.node() {
            PublishedNode::Function(value) => AnalysisValue::function_symbol(value.symbol.clone()),
            PublishedNode::ProviderConstructor(value) => {
                AnalysisValue::provider_constructor_symbol(PublishedProviderConstructorSymbol {
                    id: value.id.clone(),
                    schema: value.schema.clone(),
                })
            }
            PublishedNode::RawProviderConstructor {
                provider,
                occurrence,
            } => {
                let provider = original.arena().resolve(*provider).map_err(err)?;
                let PublishedNode::ProviderConstructor(provider) = provider.node() else {
                    return Err("invalid raw provider relationship".into());
                };
                AnalysisValue::raw_provider_constructor_symbol(
                    PublishedRawProviderConstructorSymbol {
                        provider: provider.id.clone(),
                        occurrence: occurrence.clone(),
                    },
                )
            }
            PublishedNode::Native(value) => value.value().clone(),
            PublishedNode::SourceArtifact(id) => {
                original.arena().source_artifact(id).map_err(err)?.clone()
            }
            PublishedNode::Leaf(leaf) => {
                self.budget.charge(leaf.projection_bytes())?;
                leaf.project()
            }
            PublishedNode::List(edges) | PublishedNode::Tuple(edges) => {
                let count = original.arena().edges(*edges).map_err(err)?.len();
                self.with_temporary(array_bytes::<AnalysisValue>(count)?, |this| {
                    let values = this.children(original, *edges)?;
                    this.budget.charge(arc_bytes::<AnalysisValue>(count)?)?;
                    Ok(if matches!(original.node(), PublishedNode::Tuple(_)) {
                        AnalysisValue::tuple(values)
                    } else {
                        AnalysisValue::list(values)
                    })
                })?
            }
            PublishedNode::Dictionary(edges) => {
                type Pair = (AnalysisValue, AnalysisValue);
                let count = original.arena().edges(*edges).map_err(err)?.len();
                let pairs = count / 2;
                let map = small_map_bytes::<AnalysisValue, AnalysisValue>(growth_capacity(pairs)?)?;
                let scratch = sum_bytes([
                    array_bytes::<AnalysisValue>(count)?,
                    map,
                    map,
                    array_bytes::<Pair>(pairs)?,
                ])?;
                self.with_temporary(scratch, |this| {
                    let values = this.children(original, *edges)?;
                    this.budget.charge(arc_bytes::<Pair>(pairs)?)?;
                    AnalysisValue::dictionary(
                        values.chunks_exact(2).map(|p| (p[0].clone(), p[1].clone())),
                    )
                    .map_err(err)
                })?
            }
            PublishedNode::Struct { names, values } => {
                let (retained, temporary) = field_map_bytes(names.len(), names.iter())?;
                self.with_temporary(temporary, |this| {
                    let values = this.children(original, *values)?;
                    this.budget.charge(retained)?;
                    Ok(AnalysisValue::strukt(names.iter().cloned().zip(values)))
                })?
            }
            PublishedNode::Provider(row) => {
                let count = row.names.len();
                let (retained, temporary) = field_map_bytes(count, row.names.iter())?;
                let scratch = sum_bytes([
                    temporary,
                    array_bytes::<(CompactString, AnalysisValue)>(count)?,
                ])?;
                let value = self.with_temporary(scratch, |this| {
                    let values = this.children(original, row.values)?;
                    let hidden = if row.files_to_run.is_some() {
                        arc_bytes::<FilesToRunProvider>(1)?
                    } else {
                        0
                    };
                    this.budget.charge(sum_bytes([
                        retained,
                        hidden,
                        provider_identity_clone_bytes(row.identity.as_ref()),
                    ])?)?;
                    let mut fields = Vec::with_capacity(count);
                    fields.extend(row.names.iter().cloned().zip(values));
                    let occurrence = original.project_provider(fields).map_err(err)?;
                    Ok(AnalysisValue::provider(occurrence))
                })?;
                return self.memoize_value(key, value);
            }
            PublishedNode::CcVariables(row) => {
                use slug_build_api_v2::cc_variables::CcToolchainVariables;
                use slug_build_api_v2::cc_variables::CcVariableCacheEntry;
                use slug_build_api_v2::cc_variables::CcVariablesModel;
                type Local = (CompactString, AnalysisValue);
                type Cache = (CompactString, CcVariableCacheEntry<AnalysisValue>);
                let scratch = sum_bytes([
                    budget::vec_peak::<Local>(row.locals.len())?,
                    budget::vec_peak::<Cache>(row.seed.len())?,
                ])?;
                let mut retained = sum_bytes([
                    arc_bytes::<CcVariablesModel>(1)?,
                    array_bytes::<Local>(row.locals.len())?,
                    array_bytes::<Cache>(row.seed.len())?,
                    text_bytes(row.locals.iter().map(|(name, _)| name))?,
                    text_bytes(row.seed.iter().map(|(name, _)| name))?,
                ])?;
                for (_, seed) in &*row.seed {
                    let extra = match seed {
                        PublishedVariableSeed::Sequence(edges) => array_bytes::<AnalysisValue>(
                            original.arena().edges(*edges).map_err(err)?.len(),
                        )?,
                        PublishedVariableSeed::Error(message) => text_bytes([message])?,
                        _ => 0,
                    };
                    retained = sum_bytes([retained, extra])?;
                }
                self.with_temporary(scratch, |this| {
                    this.budget.charge(retained)?;
                    let parent = row
                        .parent
                        .map(|edge| -> Result<CcToolchainVariables, String> {
                            let child = this.edge(original, edge)?;
                            let AnalysisValueKind::CcToolchainVariables(child) = child.kind()
                            else {
                                return Err("invalid C++ variable parent projection".into());
                            };
                            Ok(child.clone())
                        })
                        .transpose()?;
                    let locals = row
                        .locals
                        .iter()
                        .map(|(name, edge)| Ok((name.clone(), this.edge(original, *edge)?)))
                        .collect::<Result<Box<[_]>, String>>()?;
                    let cache = row
                        .seed
                        .iter()
                        .map(|(name, seed)| {
                            Ok((
                                name.clone(),
                                match seed {
                                    PublishedVariableSeed::Value(edge) => {
                                        CcVariableCacheEntry::Value(this.edge(original, *edge)?)
                                    }
                                    PublishedVariableSeed::Sequence(edges) => {
                                        CcVariableCacheEntry::Sequence(
                                            this.children(original, *edges)?.into_boxed_slice(),
                                        )
                                    }
                                    PublishedVariableSeed::Missing => CcVariableCacheEntry::Missing,
                                    PublishedVariableSeed::Error(message) => {
                                        CcVariableCacheEntry::Error(message.clone())
                                    }
                                },
                            ))
                        })
                        .collect::<Result<Box<[_]>, String>>()?;
                    Ok(AnalysisValue::cc_toolchain_variables(
                        CcToolchainVariables::new(CcVariablesModel {
                            kind: row.kind,
                            occurrence: row.occurrence.clone(),
                            parent,
                            locals,
                            cache,
                        }),
                    ))
                })?
            }
            PublishedNode::ConfiguredTarget { .. } | PublishedNode::FileTarget(_) => {
                let value = self.project_target(original)?;
                return self.memoize_value(key, value);
            }
            PublishedNode::Depset(_)
            | PublishedNode::Set(_)
            | PublishedNode::Intrinsic(_)
            | PublishedNode::Code(_)
            | PublishedNode::Cell { .. } => unreachable!("handled before wrapper admission"),
        };
        let result =
            AnalysisValue::with_original_origin(projected, original.clone()).map_err(err)?;
        self.memoize_value(key, result)
    }

    fn project_target(&mut self, original: &PublishedValueRef) -> Result<AnalysisValue, String> {
        if original.original_slot().is_none() {
            return Err(err(PublishedValueError::Invalid("projection type/origin")));
        }
        let arena = original.arena();
        let (count, source_identity) = match original.node() {
            PublishedNode::ConfiguredTarget { providers, .. } => {
                for provider in &**providers {
                    match provider {
                        PublishedTargetProvider::Native { provider, .. } => {
                            if let ProviderValue::PlatformInfo(info) = provider.value() {
                                self.budget.charge(platform_clone_bytes(info)?)?;
                            }
                        }
                        PublishedTargetProvider::FileDefault(default) => {
                            self.budget
                                .charge(default.projection_bytes(arena).map_err(err)?)?;
                        }
                        PublishedTargetProvider::Occurrence(_) => {}
                    }
                }
                (providers.len(), None)
            }
            PublishedNode::FileTarget(target) => {
                if let Some(default) = target.default_view() {
                    self.budget
                        .charge(default.projection_bytes(arena).map_err(err)?)?;
                }
                let identity = match target.identity(arena).map_err(err)? {
                    PublishedTargetIdentityRef::Full(_) => None,
                    PublishedTargetIdentityRef::SourceFile(label) => {
                        let frozen = self
                            .originals
                            .owned_root(original, |_, bytes| Ok(self.budget.charge(bytes)?))
                            .map_err(ReplayError::message)?;
                        let (target, _) = super::configured_target_view(frozen.value())
                            .ok_or("file target original is missing its native identity")?;
                        let identity = target.identity();
                        if identity.configured().is_some() || identity.label() != label {
                            return Err("file target original identity mismatch".into());
                        }
                        Some(identity.clone())
                    }
                };
                (1, identity)
            }
            _ => unreachable!("only target rows use this projection"),
        };
        self.with_temporary(array_bytes::<ProviderValue>(count)?, |this| {
            this.charge_provider_table(count)?;
            AnalysisValue::project_exact_target(original.clone(), source_identity, |expected| {
                let value = this.project_value(expected)?;
                let AnalysisValueKind::Provider(value) = value.kind() else {
                    return Err("target occurrence projection is not a provider".to_owned());
                };
                this.charge_provider_copy(value)?;
                this.charge_outward_storage(provider_identity_clone_bytes(value.identity()))?;
                Ok(value.clone())
            })
            .map_err(err)
        })
    }

    fn edge(
        &mut self,
        parent: &PublishedValueRef,
        edge: PublishedEdge,
    ) -> Result<AnalysisValue, String> {
        self.project_value(&parent.arena().resolve(edge).map_err(err)?)
    }
    fn children(
        &mut self,
        parent: &PublishedValueRef,
        range: PublishedEdgeRange,
    ) -> Result<Vec<AnalysisValue>, String> {
        let edges = parent.arena().edges(range).map_err(err)?;
        let mut values = Vec::with_capacity(edges.len());
        for edge in edges.iter() {
            values.push(self.edge(parent, edge)?);
        }
        Ok(values)
    }
}

fn sum_bytes(parts: impl IntoIterator<Item = usize>) -> Result<usize, String> {
    parts.into_iter().try_fold(0usize, |sum, bytes| {
        sum.checked_add(bytes)
            .ok_or_else(|| "projection storage forecast overflow".into())
    })
}

fn array_bytes<T>(count: usize) -> Result<usize, String> {
    count
        .checked_mul(size_of::<T>())
        .ok_or_else(|| "projection array forecast overflow".into())
}

fn arc_bytes<T>(count: usize) -> Result<usize, String> {
    sum_bytes([2 * size_of::<usize>(), array_bytes::<T>(count)?])
}

fn small_map_bytes<K, V>(count: usize) -> Result<usize, String> {
    SmallMap::<K, V>::storage_bytes_for_capacity(count)
        .ok_or_else(|| "projection ordered map forecast overflow".into())
}

fn growth_capacity(count: usize) -> Result<usize, String> {
    if count == 0 {
        return Ok(0);
    }
    count
        .max(4)
        .checked_next_power_of_two()
        .ok_or_else(|| "projection ordered map capacity overflow".into())
}

fn text_bytes<'a>(texts: impl IntoIterator<Item = &'a CompactString>) -> Result<usize, String> {
    sum_bytes(texts.into_iter().map(|text| {
        if text.is_heap_allocated() {
            text.capacity()
        } else {
            0
        }
    }))
}

fn provider_identity_clone_bytes(identity: &ProviderIdentity) -> usize {
    match identity {
        ProviderIdentity::Builtin(name) if name.is_heap_allocated() => name.capacity(),
        _ => 0,
    }
}

fn field_map_bytes<'a>(
    count: usize,
    names: impl IntoIterator<Item = &'a CompactString>,
) -> Result<(usize, usize), String> {
    let mut previous = None;
    let mut sorted = true;
    let text = text_bytes(names.into_iter().inspect(|name| {
        sorted &= previous.is_none_or(|prior| prior <= *name);
        previous = Some(*name);
    }))?;
    let mut peak = array_bytes::<AnalysisValue>(count)?;
    let capacity = if !sorted && count > 20 {
        // Vec2's large sort constructs a tuple array, then rebuilds its backing.
        peak = sum_bytes([
            peak,
            array_bytes::<(CompactString, AnalysisValue, u64)>(count)?,
            array_bytes::<(CompactString, AnalysisValue, u64)>(count)?,
        ])?;
        growth_capacity(count)?
    } else {
        count
    };
    Ok((
        sum_bytes([
            small_map_bytes::<CompactString, AnalysisValue>(capacity)?,
            text,
        ])?,
        peak,
    ))
}

fn platform_clone_bytes(platform: &PlatformInfo) -> Result<usize, String> {
    // A standard B-tree node has eleven key/value slots, up to twelve child
    // pointers and its parent/index/length header. Every nonempty node owns at
    // least one of these entries. Count owned cloned strings separately.
    const NODE_BYTES: usize = 22 * size_of::<String>() + 16 * size_of::<usize>();
    sum_bytes(
        std::iter::once(platform.label.len()).chain(
            platform
                .constraints
                .iter()
                .chain(&platform.exec_properties)
                .flat_map(|(key, value)| [NODE_BYTES, key.len(), value.len()]),
        ),
    )
}

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

mod depset;

pub(super) mod budget;
