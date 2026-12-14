//! Evaluator-end Args publication. Registration snapshots are private phase state;
//! only complete graphs and payload-owned original executables leave this module.
use std::fmt::Write as _;
use std::sync::Arc;

use compact_str::CompactString;
use slug_build_api_v2::callable_graph::CALLABLE_GRAPH_NODE_LIMIT;
use slug_build_api_v2::*;
use slug_loading_v2::subrule_invocation::EvaluatorArgCallGen;
use slug_loading_v2::subrule_invocation::EvaluatorArgsSnapshot;
use slug_loading_v2::subrule_invocation::EvaluatorVectorArgGen;
use slug_loading_v2::subrule_invocation::EvaluatorVectorMapEachGen;
use slug_loading_v2::subrule_invocation::EvaluatorVectorSourceGen;
use starlark::environment::Module;
use starlark::values::OwnedFrozenValue;
use starlark::values::Value;
use starlark::values::ValueLike;
use starlark::values::tuple::TupleRef;

use crate::analysis_value::AnalysisValueLowerer;

mod directory;
mod graph;
mod native;
pub(super) mod pending;
mod runtime;
mod source;
use slug_build_api_v2::published_value::BoundPublishedValueRegions;
use slug_build_api_v2::published_value::PublishedNodeId;
use slug_build_api_v2::published_value::PublishedValueArena;
use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueRef;

use crate::analysis_value::published::StarlarkPublishedOriginals;
use crate::analysis_value::published::original_roots::RegionalOriginalsDraft;
use crate::analysis_value::published::original_roots::RootLayout;
use crate::analysis_value::published::project::Projector;

#[cfg(test)]
mod bound_method_tests;

#[derive(Clone)]
pub(super) struct DraftRecipe {
    calls: Vec<DraftCall>,
    format: RetainedParamFileFormat,
    policy: Option<RetainedSpawnParamFilePolicy>,
}
#[derive(Clone)]
enum DraftCall {
    Ready(RetainedArgCall),
    All(DraftVector),
    Joined(DraftVector),
}
#[derive(Clone)]
struct DraftVector {
    inputs: DraftInputs,
    node: PublishedNodeId,
    options: RetainedVectorOptions,
    location: Option<CompactString>,
}

#[derive(Clone)]
enum DraftInputs {
    Sequence(Arc<[PublishedNodeId]>),
    Depset(PublishedNodeId),
}

pub(super) struct Publisher<'v> {
    module: &'v Module,
    graph: graph::PublicationBuilder<'v>,
}
impl<'v> Publisher<'v> {
    #[cfg(test)]
    pub(super) fn new(module: &'v Module) -> Self {
        Self {
            module,
            graph: graph::PublicationBuilder::new(module),
        }
    }

    /// Admit the exact live registration collector before ANY provider capture.
    pub(super) fn with_resource_sets(module: &'v Module) -> Result<Self, String> {
        let mut publisher = Self {
            module,
            graph: graph::PublicationBuilder::with_arena(
                module,
                PublishedValueArenaBuilder::new_configured_capture(),
            ),
        };
        slug_loading_v2::resource_set::transfer_resource_sets(module, |visits, bytes| {
            // Includes phase Box fees still live beyond arena seal. Retain the
            // whole conservative forecast rather than subtracting a portion.
            publisher.graph.resource_storage(visits, bytes, false)
        })?;
        Ok(publisher)
    }

    pub(super) fn track_retention_regions(&mut self) -> Result<(), String> {
        self.graph.track_retention_regions()
    }
    pub(super) fn use_packed_edge_storage(
        &mut self,
        storage: Option<Arc<slug_build_api_v2::published_value::PackedEdgeStorage>>,
    ) {
        self.graph.use_packed_edge_storage(storage);
    }
    pub(super) fn capture_provider(
        &mut self,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
        group: usize,
    ) -> Result<PublishedNodeId, String> {
        self.graph.set_retention_group(Some(group))?;
        let result = self.capture(value, lowerer);
        self.graph.set_retention_group(None)?;
        result
    }
    pub(super) fn capture_returned_provider(
        &mut self,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
        group: Option<usize>,
    ) -> Result<PublishedNodeId, String> {
        let host_before = self.graph.host_visits_remaining();
        let native_before = self.graph.producer_visits();
        self.graph.report_returned_provider_fields(true);
        let result = match group {
            Some(group) => self.capture_provider(value, lowerer, group),
            None => self.capture(value, lowerer),
        };
        self.graph.report_returned_provider_fields(false);
        result.map_err(|error| {
            let provider = graph::provider_capture_identity(value);
            let host_after = self.graph.host_visits_remaining();
            let native_after = self.graph.producer_visits();
            let mut message = format!(
                "{error} (provider {provider}, host visits remaining {host_before} -> {host_after}, native visits charged {native_before} -> {native_after})"
            );
            let refusal = self
                .graph
                .producer_visit_refusal()
                .map(|location| ("native", location))
                .or_else(|| self.graph.host_visit_refusal().map(|location| ("host", location)));
            if let Some((ledger, location)) = refusal {
                let path = location.file();
                let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
                let _ = write!(message, " ({ledger} charge {file}:{})", location.line());
            }
            message
        })
    }
    pub(super) fn attach_capture_origins(
        &mut self,
        origins: crate::analysis_value::published::CaptureOrigins,
    ) -> Result<(), String> {
        self.graph.attach_capture_origins(origins)
    }
    pub(super) fn resource_storage(
        &mut self,
        visits: usize,
        bytes: usize,
        temporary: bool,
    ) -> anyhow::Result<()> {
        self.graph
            .resource_storage(visits, bytes, temporary)
            .map_err(anyhow::Error::msg)
    }
    pub(super) fn resource_set_value(
        &mut self,
        token: &slug_loading_v2::resource_set::ResourceSetRegistration,
    ) -> anyhow::Result<Value<'v>> {
        slug_loading_v2::resource_set::resource_set_value(self.module, token, |visits, bytes| {
            self.graph.resource_storage(visits, bytes, true)
        })
    }
    pub(super) fn build_info_value(
        &mut self,
        token: &slug_loading_v2::build_info_transform::BuildInfoCallbackRegistration,
    ) -> anyhow::Result<Value<'v>> {
        slug_loading_v2::build_info_transform::callback_value(self.module, token, |w, b| {
            self.graph.resource_storage(w, b, true)
        })
    }
    pub(super) fn capture_resource_callable(
        &mut self,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
    ) -> anyhow::Result<PublishedNodeId> {
        self.graph
            .add_callable(value, lowerer)
            .map_err(anyhow::Error::msg)
    }
    pub(super) fn capture(
        &mut self,
        value: Value<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
    ) -> Result<PublishedNodeId, String> {
        self.graph.add_value(value, lowerer)
    }
    pub(super) fn prepare(
        &mut self,
        snapshot: EvaluatorArgsSnapshot<'v>,
        lowerer: &mut AnalysisValueLowerer<'v>,
    ) -> anyhow::Result<DraftRecipe> {
        anyhow::ensure!(
            snapshot.calls.len() <= CALLABLE_GRAPH_NODE_LIMIT,
            "Args call count limit exceeded"
        );
        let mut calls = Vec::with_capacity(snapshot.calls.len());
        for call in snapshot.calls {
            calls.push(match call {
                EvaluatorArgCallGen::Scalar(value) => {
                    DraftCall::Ready(RetainedArgCall::Scalar(value))
                }
                EvaluatorArgCallGen::AddAll(value) => self.vector(value, false, lowerer)?,
                EvaluatorArgCallGen::AddJoined(value) => self.vector(value, true, lowerer)?,
            });
        }
        Ok(DraftRecipe {
            calls,
            format: snapshot.format,
            policy: snapshot
                .param_file
                .map(|(format, always)| RetainedSpawnParamFilePolicy::new(format, always)),
        })
    }

    fn vector(
        &mut self,
        value: EvaluatorVectorArgGen<Value<'v>>,
        joined: bool,
        lowerer: &mut AnalysisValueLowerer<'v>,
    ) -> anyhow::Result<DraftCall> {
        let expand_directories = value.options.expand_directories;
        let Some(EvaluatorVectorMapEachGen::Callable(callback)) = value.map_each else {
            let source = match value.source {
                EvaluatorVectorSourceGen::Sequence(values) => RetainedVectorSource::Sequence(
                    values
                        .into_iter()
                        .map(|item| {
                            super::vector_scalar_value(item, value.options.expand_directories)
                        })
                        .collect::<anyhow::Result<Vec<_>>>()?
                        .into(),
                ),
                EvaluatorVectorSourceGen::Depset(value) => {
                    let lowered = lowerer
                        .lower(value, "Args vector depset")
                        .map_err(anyhow::Error::msg)?;
                    let AnalysisValueKind::Depset(depset) = lowered.kind() else {
                        anyhow::bail!("Args vector values must be a sequence or depset")
                    };
                    let retained = if expand_directories {
                        RetainedArgsDepset::new(depset.clone())
                    } else {
                        RetainedArgsDepset::new_unexpanded(depset.clone())
                    }?;
                    RetainedVectorSource::from_evaluator_depset(
                        retained,
                        slug_loading_v2::provider::StarlarkDepset::has_evaluator_file_successors(
                            value,
                        ),
                    )
                }
            };
            let vector = RetainedVectorArg::new(source, value.options);
            return Ok(DraftCall::Ready(if joined {
                RetainedArgCall::AddJoined(vector)
            } else {
                RetainedArgCall::AddAll(vector)
            }));
        };
        let callable_entry_visits = self.graph.producer_visits();
        let node = self
            .graph
            .add_callable(callback, lowerer)
            .map_err(|error| {
                anyhow::Error::msg(error).context(format!(
                    "mapped Args callable (producer visits at entry {callable_entry_visits})"
                ))
            })?;
        let input_entry_visits = self.graph.producer_visits();
        let inputs = match value.source {
            EvaluatorVectorSourceGen::Sequence(values) => {
                anyhow::ensure!(
                    values.len() <= CALLABLE_GRAPH_NODE_LIMIT,
                    "Args input count limit exceeded for mapped Args sequence (producer visits at entry {input_entry_visits})"
                );
                DraftInputs::Sequence(
                    values
                        .into_iter()
                        .map(|value| self.graph.add_value(value, lowerer))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|error| {
                            anyhow::Error::msg(error).context(format!(
                                "mapped Args sequence input (producer visits at entry {input_entry_visits})"
                            ))
                        })?
                        .into(),
                )
            }
            EvaluatorVectorSourceGen::Depset(value) => {
                DraftInputs::Depset(self.graph.add_value(value, lowerer).map_err(|error| {
                    anyhow::Error::msg(error).context(format!(
                        "mapped Args depset input (producer visits at entry {input_entry_visits})"
                    ))
                })?)
            }
        };
        let draft = DraftVector {
            inputs,
            node,
            options: value.options,
            location: value.registration_location,
        };
        Ok(if joined {
            DraftCall::Joined(draft)
        } else {
            DraftCall::All(draft)
        })
    }

    /// Install only audited executable roots before the actual Module is frozen.
    pub(super) fn seal(
        mut self,
        lowerer: &mut AnalysisValueLowerer<'v>,
    ) -> anyhow::Result<DraftPublication> {
        // The producer Module normally has no slots. Every slot is nevertheless
        // audited, including anonymous compiler slots, before retaining it.
        self.graph
            .audit_module(lowerer)
            .map_err(anyhow::Error::msg)?;
        let (graph, roots, layout) = self
            .graph
            .finish_publication()
            .map_err(anyhow::Error::msg)?;
        let anchors = roots.len();
        self.module.set_extra_value(
            self.module
                .heap()
                .alloc(starlark::values::tuple::AllocTuple(roots)),
        );
        Ok(DraftPublication::Dense {
            graph,
            layout,
            anchors,
        })
    }

    pub(super) fn seal_regions(
        mut self,
        lowerer: &mut AnalysisValueLowerer<'v>,
        groups: &[&[PublishedNodeId]],
    ) -> Result<DraftPublication, String> {
        self.graph.audit_module(lowerer)?;
        self.graph
            .finish_regional_publication(groups)
            .map(DraftPublication::Regional)
    }
}

pub(super) enum DraftPublication {
    Dense {
        graph: PublishedValueArenaBuilder,
        layout: RootLayout,
        anchors: usize,
    },
    Regional(RegionalOriginalsDraft),
}

enum FrozenArenas {
    Dense(PublishedValueArena),
    Regional(BoundPublishedValueRegions),
}

pub(super) struct FrozenPublisher {
    arenas: FrozenArenas,
    projections: std::cell::RefCell<Projector>,
}
impl FrozenPublisher {
    #[cfg(test)]
    pub(super) fn new(
        graph: PublishedValueArenaBuilder,
        roots: OwnedFrozenValue,
    ) -> Result<Self, String> {
        let anchors = TupleRef::from_value(roots.value())
            .ok_or("publication original roots must be a frozen tuple")?
            .len();
        Self::from_draft(
            DraftPublication::Dense {
                graph,
                layout: RootLayout::default(),
                anchors,
            },
            roots,
        )
    }

    pub(super) fn from_draft(
        draft: DraftPublication,
        roots: OwnedFrozenValue,
    ) -> Result<Self, String> {
        let arenas = match draft {
            DraftPublication::Dense {
                graph,
                layout,
                anchors,
            } => {
                let graph = graph
                    .prepare_for_originals(
                        layout.root_count(anchors),
                        layout.retained_records(anchors),
                    )
                    .map_err(|error| error.to_string())?;
                let originals = Arc::new(StarlarkPublishedOriginals::with_layout(
                    roots,
                    layout,
                    graph.imported_arenas(),
                )?);
                FrozenArenas::Dense(graph.bind(originals).map_err(|e| e.to_string())?)
            }
            DraftPublication::Regional(draft) => {
                FrozenArenas::Regional(draft.bind(roots).map_err(|e| e.to_string())?)
            }
        };
        Ok(Self {
            arenas,
            projections: std::cell::RefCell::new(Projector::default()),
        })
    }
    fn published(&self, node: PublishedNodeId) -> Result<PublishedValueRef, PublishedValueError> {
        match &self.arenas {
            FrozenArenas::Dense(graph) => graph.value(node),
            FrozenArenas::Regional(graph) => graph.value(node),
        }
    }

    #[cfg(test)]
    fn aggregate(&self) -> &PublishedValueArena {
        match &self.arenas {
            FrozenArenas::Dense(graph) => graph,
            FrozenArenas::Regional(_) => panic!("expected a dense publication"),
        }
    }

    pub(super) fn value(&self, node: PublishedNodeId) -> Result<AnalysisValue, String> {
        self.projections
            .borrow_mut()
            .value(&self.published(node).map_err(|e| e.to_string())?)
    }

    pub(super) fn copy_returned_provider(
        &self,
        provider: &ProviderOccurrence,
    ) -> Result<ProviderOccurrence, String> {
        self.projections
            .borrow_mut()
            .charge_provider_copy(provider)?;
        Ok(provider.clone())
    }

    pub(super) fn charge_returned_provider_collection(
        &self,
        providers: &[ProviderValue],
    ) -> Result<(), String> {
        self.projections
            .borrow_mut()
            .charge_provider_collection(providers)
    }

    pub(super) fn resource_original(
        &self,
        node: PublishedNodeId,
    ) -> anyhow::Result<(PublishedValueRef, OwnedFrozenValue)> {
        self.executable_original(node, "resource callback has no original root")
    }

    fn executable_original(
        &self,
        node: PublishedNodeId,
        missing_root: &'static str,
    ) -> anyhow::Result<(PublishedValueRef, OwnedFrozenValue)> {
        let published = self.published(node)?;
        let slot = published
            .original_slot()
            .ok_or_else(|| anyhow::anyhow!(missing_root))?;
        let original = published
            .arena()
            .originals()
            .as_any()
            .downcast_ref::<StarlarkPublishedOriginals>()
            .ok_or_else(|| anyhow::anyhow!("missing Starlark original roots"))?
            .owned_root(slot.index())
            .map_err(anyhow::Error::msg)?;
        Ok((published, original))
    }
    pub(super) fn complete(
        &self,
        draft: DraftRecipe,
    ) -> anyhow::Result<(RetainedArgsRecipe, Option<RetainedSpawnParamFilePolicy>)> {
        let vector = |value: DraftVector| -> anyhow::Result<RetainedVectorArg> {
            let (original, callable) =
                self.executable_original(value.node, "callback has no original root")?;
            let mapper = RetainedArgsMapper::from_published(
                original,
                Arc::new(runtime::StarlarkRuntimeMapper::new(callable)),
            )?;
            let inputs = match value.inputs {
                DraftInputs::Sequence(values) => RetainedArgsInputs::Sequence(
                    values
                        .iter()
                        .map(|id| self.value(*id))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(anyhow::Error::msg)?
                        .into(),
                ),
                DraftInputs::Depset(id) => {
                    let value = self.value(id).map_err(anyhow::Error::msg)?;
                    RetainedArgsInputs::from_projected_depset(value)
                        .ok_or_else(|| anyhow::anyhow!("callback input is not a depset"))?
                }
            };
            Ok(RetainedVectorArg::new(
                RetainedVectorSource::Mapped {
                    inputs,
                    mapper,
                    registration_location: value.location,
                },
                value.options,
            ))
        };
        let calls = draft
            .calls
            .into_iter()
            .map(|call| {
                Ok(match call {
                    DraftCall::Ready(value) => value,
                    DraftCall::All(value) => RetainedArgCall::AddAll(vector(value)?),
                    DraftCall::Joined(value) => RetainedArgCall::AddJoined(vector(value)?),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok((RetainedArgsRecipe::new(calls, draft.format), draft.policy))
    }
}

#[cfg(test)]
pub(in crate::starlark_rule) use graph::loaded_source::LoadedSource;
