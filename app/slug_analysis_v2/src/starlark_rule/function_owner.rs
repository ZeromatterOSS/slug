//! Immutable inputs of one configured rule evaluation, audited before retention.

use std::any::Any;
use std::hash::Hash;
use std::hash::Hasher;
use std::mem::size_of;

use slug_build_api_v2::FilesToRunProvider;
use slug_build_api_v2::OwnerDependencyProviderWitnesses;
use slug_build_api_v2::WorkspaceStatusArtifacts;
use slug_build_api_v2::publication_eq_owner_dependency_inputs;
use slug_build_api_v2::published_value::FunctionEvaluationOwner;
use slug_build_api_v2::published_value::FunctionOwnerDomain;
use slug_build_api_v2::published_value::PublicationShape;
use slug_build_api_v2::published_value::PublishedFunctionSymbol;
use slug_build_api_v2::published_value::PublishedValueArena;
use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
use slug_build_api_v2::published_value::StructuralFunctionOwnerPart;
use slug_loading_v2::package::StarlarkRuleImplementation;
use starlark::eval::FunctionSymbolOwner;
use starlark::eval::FunctionSymbolOwnerAdmission;
use starlark::eval::FunctionSymbolStateRef;
use starlark::eval::inspect_function_symbol;
use starlark::values::FrozenHeapRef;

use super::cc_context::CcContextProjection;
use super::*;

mod audit;
mod audit_inputs;
mod witness_receipt;
pub use witness_receipt::configured_rule_default_runfiles_pair;
pub use witness_receipt::ConfiguredRunfilesDependency;
pub use witness_receipt::{compact_configured_rule_owner_witness, configured_rule_owner_witness};
#[doc(hidden)]
pub use witness_receipt::{
    ActionToolchainWitness, observe_action_toolchain_context, observe_action_toolchain_context_with_files,
    observe_shared_action_toolchain_contexts, observe_shared_action_toolchain_contexts_with_files,
    observe_shared_action_toolchain_contexts_with_parent_work_and_files,
};
#[cfg(feature = "native-probe-observer")]
pub use witness_receipt::{
    CompactConfiguredOwnerStop, TopologyToolchainProbe, observe_canonical_configured_rule_owner_witness,
    observe_compact_configured_rule_owner_attempt, observe_configured_rule_owner_witness,
};
use audit::Audit;

#[derive(Debug, Allocative)]
struct StableKey {
    key: ConfiguredTargetKey,
    shape: PublicationShape,
}

#[derive(Debug, PartialEq, Eq, Hash, Allocative)]
struct CallableWitness {
    symbol: PublishedFunctionSymbol,
    // Global language equality deliberately ignores this ordinal. Selecting an
    // implementation must still distinguish two closures exported to one name.
    creation_ordinal: u64,
}

#[derive(Debug, PartialEq, Eq, Allocative)]
struct ConfiguredAttributeMetadata {
    owner: Option<Arc<SubruleIdentity>>,
    user_name: Option<CompactString>,
    executable: bool,
}

#[derive(Debug, PartialEq, Eq, Allocative)]
struct ResolvedAttributeMetadata {
    declaration: CompactString,
    kind: AttributeKind,
    sequence: bool,
    value: Arc<CoercedAttributeValue>,
}

#[derive(Debug, Allocative)]
struct DependencyValidity {
    key: ConfiguredNodeKey,
    repr_kind: slug_build_api_v2::AnalysisTargetReprKind,
    alias: Option<Arc<slug_identity_v2::CanonicalLabel>>,
    providers: OwnerDependencyProviderWitnesses,
    attribute: CompactString,
    filtered: bool,
    executable: Option<FilesToRunProvider>,
}

#[derive(Debug, Allocative)]
struct InputValidity {
    implementation: StarlarkRuleImplementation,
    callables: Vec<CallableWitness>,
    dependencies: Vec<DependencyValidity>,
    configured_attributes: Vec<ConfiguredAttributeMetadata>,
    resolved_attributes: Vec<ResolvedAttributeMetadata>,
    exec_groups: ConfiguredExecGroupCollection,
    platform_cpu: CompactString,
    workspace_status: Arc<WorkspaceStatusArtifacts>,
    runfiles_packages: RunfilesPackageDepset,
    cc_context: CcContextProjection,
    // One comparison state covers every provider and native attribute, including
    // aliases spanning otherwise unrelated dependency and execution-group rows.
    native_values: AnalysisValue,
    imports: Vec<PublishedValueArena>,
    retained_owners: Vec<FunctionEvaluationOwner>,
    shape: PublicationShape,
    #[allocative(skip)]
    _original_heaps: FrozenHeapRef,
}

impl PartialEq for InputValidity {
    fn eq(&self, other: &Self) -> bool {
        self.implementation == other.implementation
            && self.callables == other.callables
            && self.configured_attributes == other.configured_attributes
            && self.resolved_attributes == other.resolved_attributes
            && self.exec_groups == other.exec_groups
            && self.platform_cpu == other.platform_cpu
            && self.workspace_status == other.workspace_status
            && self.runfiles_packages == other.runfiles_packages
            && self.cc_context == other.cc_context
            && dependency_inputs_eq(
                &self.dependencies,
                &other.dependencies,
                (&self.native_values, &other.native_values),
            )
    }
}
impl Eq for InputValidity {}

fn dependency_inputs_eq(
    left: &[DependencyValidity],
    right: &[DependencyValidity],
    remaining: (&AnalysisValue, &AnalysisValue),
) -> bool {
    let pairs = left.iter().zip(right);
    left.len() == right.len()
        && pairs.clone().all(|(left, right)| {
            left.key == right.key
                && left.repr_kind == right.repr_kind
                && left.alias == right.alias
                && left.attribute == right.attribute
                && left.filtered == right.filtered
        })
        && publication_eq_owner_dependency_inputs(
            pairs.map(|(left, right)| {
                (
                    (&left.providers, left.executable.as_ref()),
                    (&right.providers, right.executable.as_ref()),
                )
            }),
            remaining,
        )
}

impl StructuralFunctionOwnerPart for StableKey {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| self.key == other.key)
    }
    fn hash_part(&self, mut state: &mut dyn Hasher) {
        self.key.hash(&mut state);
    }
    fn retained_bytes(&self) -> usize {
        self.shape.bytes
    }
    fn retained_shape(&self) -> PublicationShape {
        self.shape
    }
}
impl StructuralFunctionOwnerPart for InputValidity {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
        other.as_any().downcast_ref::<Self>() == Some(self)
    }
    fn hash_part(&self, mut state: &mut dyn Hasher) {
        // Equal snapshots necessarily select these exact callable witnesses.
        self.callables.hash(&mut state);
    }
    fn retained_bytes(&self) -> usize {
        self.shape.bytes
    }
    fn retained_shape(&self) -> PublicationShape {
        self.shape
    }
    fn shared_inputs(&self) -> &[slug_build_api_v2::published_value::SharedPublicationInput] {
        self.implementation.owner_shared_inputs()
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.imports
    }
    fn retained_owners(&self) -> &[FunctionEvaluationOwner] {
        &self.retained_owners
    }
}

fn witness(value: FrozenValue) -> Result<CallableWitness, String> {
    let symbol = slug_loading_v2::function_owner::snapshot_function_symbol(value.to_value())
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "configured implementation requires an actual Starlark Def".to_owned())?;
    Ok(CallableWitness {
        symbol,
        creation_ordinal: inspect_function_symbol(value.to_value())
            .expect("audited Def")
            .creation_ordinal(),
    })
}

fn append_toolchain_values(
    values: &mut Vec<AnalysisValue>,
    context: &crate::result::ConfiguredActionToolchainContext,
) {
    for selected in context.rows().iter().filter_map(|row| row.selected()) {
        values.push(AnalysisValue::provider(selected.info().clone()));
        if let Some(info) = selected.template_variable_info() {
            values.push(AnalysisValue::template_variable_info(info.clone()));
        }
    }
}

fn implementation_callables(
    implementation: &StarlarkRuleImplementation,
) -> impl Iterator<Item = Result<FrozenValue, String>> + '_ {
    std::iter::once_with(|| {
        implementation
            .owner_rule_function()
            .ok_or_else(|| "configured implementation requires an actual Starlark Def".to_owned())
    })
    .chain(implementation.owner_subrule_functions().map(|function| {
        function.ok_or_else(|| "configured subrule requires an actual Starlark Def".to_owned())
    }))
}

pub(super) fn validate_callables(
    implementation: &StarlarkRuleImplementation,
) -> Result<(), String> {
    for callable in implementation_callables(implementation) {
        slug_loading_v2::function_owner::function_symbol_owner_ref(callable?.to_value())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Temporary input guards for a local function creation sequence. The
/// admitted owner is built only if a function needs a stable identity.
#[derive(Debug, Allocative)]
pub(super) struct OwnerInputs {
    pub(super) implementation: StarlarkRuleImplementation,
    pub(super) key: ConfiguredTargetKey,
    pub(super) workspace_status: Arc<WorkspaceStatusArtifacts>,
    pub(super) dependencies: Arc<[PreparedDependency]>,
    pub(super) resolved_attributes: Arc<[ResolvedRuleAttribute]>,
    pub(super) configured_attributes: Vec<PreparedConfiguredAttribute>,
    pub(super) exec_groups: ConfiguredExecGroupCollection,
    pub(super) platform_cpu: CompactString,
    pub(super) runfiles_packages: RunfilesPackageDepset,
    pub(super) cc_context: CcContextProjection,
    #[allocative(skip)]
    pub(super) original_heaps: FrozenHeapRef,
}

impl FunctionSymbolOwnerAdmission for OwnerInputs {
    fn admit(self: Box<Self>) -> anyhow::Result<Arc<dyn FunctionSymbolOwner>> {
        certify(*self)
            .map(slug_loading_v2::function_owner::admitted_function_symbol_owner)
            .map_err(anyhow::Error::msg)
    }
}

fn audit_owner_phase<T>(
    audit: &mut Audit,
    phase: &'static str,
    run: impl FnOnce(&mut Audit) -> Result<T, String>,
) -> Result<T, String> {
    let entry_visits = audit.native.charged_visits();
    run(audit).map_err(|error| {
        let visits = audit.native.charged_visits();
        format!(
            "configured function owner {phase} (visits {entry_visits} through {visits}): {error}"
        )
    })
}

fn certify(inputs: OwnerInputs) -> Result<FunctionEvaluationOwner, String> {
    let OwnerInputs {
        implementation,
        key,
        workspace_status,
        dependencies,
        resolved_attributes,
        configured_attributes,
        exec_groups,
        platform_cpu,
        runfiles_packages,
        cc_context,
        original_heaps,
    } = inputs;
    let mut audit = Audit::default();
    audit_owner_phase(&mut audit, "stable key", |audit| {
        audit.row::<StableKey>()?;
        audit.key(&key)
    })?;
    let stable_shape = audit.intrinsic_shape();
    audit_owner_phase(&mut audit, "implementation", |audit| {
        audit.row::<InputValidity>()?;
        audit.row::<AnalysisValue>()?; // enclosing joint tuple
        implementation.visit_owner_intrinsic_metadata(&mut audit.native)?;
        for input in implementation.owner_shared_inputs() {
            audit
                .native
                .audit_shared_input_at_depth(input, 1)
                .map_err(|error| error.to_string())?;
        }
        for callable in implementation_callables(&implementation) {
            audit.callable(callable?)?;
        }
        Ok(())
    })?;
    let dependencies = audit_owner_phase(&mut audit, "dependency inputs", |audit| {
        audit.dependency_inputs(&dependencies, &configured_attributes, &resolved_attributes)
    })?;
    audit_owner_phase(&mut audit, "execution inputs", |audit| {
        audit.execution_inputs(&exec_groups)
    })?;
    audit_owner_phase(&mut audit, "configuration inputs", |audit| {
        audit.configuration_inputs(
            &platform_cpu,
            &workspace_status,
            &runfiles_packages,
            &cc_context,
        )
    })?;

    // The snapshots below own separate handle arrays. The declared prior
    // owners/arenas keep their own full structural identity, and the shared
    // publication walker accounts for their payloads independently.
    let backings = audit_owner_phase(&mut audit, "backing certification", |audit| {
        let owner_count = audit.native.owners().len();
        let import_count = audit.native.imports().len();
        audit
            .native
            .charge_owner_edges(owner_count.saturating_add(import_count))
            .map_err(|error| error.to_string())?;
        audit.bytes(
            owner_count
                .saturating_mul(size_of::<FunctionEvaluationOwner>())
                .saturating_add(import_count.saturating_mul(size_of::<PublishedValueArena>())),
        )?;
        audit
            .native
            .finish_owner_backings()
            .map_err(|error| error.to_string())
    })?;

    // Everything below retains immutable data only after the complete borrowed
    // audit, including all imported publication closures, has succeeded.
    let mut values = Vec::new();
    values.extend(
        configured_attributes
            .iter()
            .map(|attribute| attribute.value.clone()),
    );
    let topology = exec_groups.toolchain_topology();
    for row in exec_groups.rows() {
        if let Some(toolchain) = row.action_context().toolchain() {
            append_toolchain_values(&mut values, toolchain);
        }
    }
    if let Some(toolchain) = topology.toolchain() {
        append_toolchain_values(&mut values, toolchain);
    }
    if let Some(toolchain) = cc_context.owner_default_execution().toolchain() {
        append_toolchain_values(&mut values, toolchain);
    }
    let callables = audit_owner_phase(&mut audit, "callable witnesses", |_| {
        implementation_callables(&implementation)
            .map(|function| witness(function?))
            .collect()
    })?;
    let validity = InputValidity {
        implementation,
        callables,
        dependencies,
        configured_attributes: configured_attributes
            .iter()
            .map(|attribute| ConfiguredAttributeMetadata {
                owner: attribute.owner.clone(),
                user_name: attribute.user_name.clone(),
                executable: attribute.executable,
            })
            .collect(),
        resolved_attributes: resolved_attributes
            .iter()
            .map(|attribute| ResolvedAttributeMetadata {
                declaration: attribute.declaration_name.clone(),
                kind: attribute.kind,
                sequence: attribute.sequence,
                value: attribute.value.clone(),
            })
            .collect(),
        exec_groups,
        platform_cpu,
        workspace_status,
        runfiles_packages,
        cc_context,
        native_values: AnalysisValue::tuple(values),
        imports: audit.native.imports().to_vec(),
        retained_owners: audit.native.owners().to_vec(),
        shape: {
            let full = audit.intrinsic_shape();
            PublicationShape {
                nodes: full.nodes - stable_shape.nodes,
                edges: full.edges - stable_shape.edges,
                bytes: full.bytes - stable_shape.bytes,
                visits: full.visits - stable_shape.visits,
                depth: full.depth,
            }
        },
        _original_heaps: original_heaps,
    };
    let seal_entry_visits = audit.native.charged_visits();
    drop(audit);
    FunctionEvaluationOwner::new_configured_rule(
        Arc::new(StableKey {
            key: key.clone(),
            shape: stable_shape,
        }),
        Arc::new(validity),
        backings,
    )
    .map_err(|error| {
        format!(
            "configured function owner seal (entry visits {seal_entry_visits}) for {}: {error}",
            key.label()
        )
    })
}

#[cfg(test)]
mod tests;
