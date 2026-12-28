//! Pinned Cargo runfiles Args input and ordered provider File proofs.

use std::fmt::Write as _;
use std::path::Path;

use slug_analysis_v2::ConfiguredAction;
use slug_analysis_v2::starlark_rule::ConfiguredRunfilesDependency;
use slug_analysis_v2::starlark_rule::configured_rule_default_runfiles_pair;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::ArtifactInputSource;
use slug_build_api_v2::CallableSourceAuthority;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedParamFileFormat;
use slug_build_api_v2::RetainedScalarValue;
use slug_build_api_v2::RetainedVectorOptions;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::SpawnSpec;
use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
use slug_build_api_v2::args_mapper::RetainedPublishedArgsDepset;
use slug_build_api_v2::published_value::FunctionOwnerDomain;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptWriter;

use super::super::aquery_file_action_fields::write_field_artifact_reference;
use super::super::configured_receipt::write_label;
use super::Producers;
use super::declared_artifact_coordinate;
use super::plain_file_owner;

#[path = "aquery_cargo_runfiles_callback.rs"]
mod runfiles_callback;

pub(super) const FAMILY: &str = "CargoBuildScriptRun";
const OPERAND_SUPPLEMENT: u16 = 5;
const CALLBACK_SUPPLEMENT: u16 = 6;
const MAX_SLOTS: usize = 64;
const MAX_SCRIPT_CALLS: usize = 128;
const MAX_PROJECTION_SCRATCH: usize = 64 << 10;
const PROVIDER_ATTRIBUTES: [&str; 2] = ["script", "data_runfiles"];
const VISITS: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Visits);
const BYTES: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Bytes);
const SOURCE_MEMBER: &str = "cargo/private/cargo_build_script.bzl";
// rules_rust 0.73.0, tracked archive member.
const SOURCE_SHA256: [u8; 32] = [
    0x61, 0x47, 0xdf, 0x93, 0x87, 0x23, 0xec, 0x58, 0xce, 0xf6, 0x46, 0x16, 0x98, 0x14, 0xc8, 0x5a,
    0x72, 0xfa, 0x0f, 0x74, 0x08, 0x04, 0x71, 0x75, 0x6e, 0x3c, 0x18, 0x91, 0xd0, 0x2f, 0x46, 0x30,
];

// Wire order for map_each_depset_only.cargo.dispositions.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Disposition {
    RecipeShape,
    MapperShape,
    OperandShape,
    InputShape,
    SlotLimit,
    Missing,
    Ambiguous,
    RootNode,
    RootOccurrence,
    ChildNode,
    ChildOccurrence,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum CargoOperandPass {
    Legacy,
    Canonical,
}

pub(super) enum CargoProofOutcome {
    Deferred(#[cfg(all(test, feature = "installed-cquery-diagnostic"))] [usize; 2]),
    Refused(#[cfg(all(test, feature = "installed-cquery-diagnostic"))] [usize; 2]),
    Operand,
    /// The operand and mapper body are committed. The configured owner and
    /// cross-root frozen aliases still require proof.
    Callback(
        Disposition,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] [u8; 32],
    ),
}

#[derive(Default)]
pub(super) struct Census {
    dispositions: [u32; Disposition::ChildOccurrence as usize + 1],
    native_only: u32,
    operand_proofs: [u32; 2],
    normalized_operand_proofs: [u32; 3],
}

impl Census {
    pub(super) fn note_operand_proof(&mut self, committed: bool) {
        self.operand_proofs[0] += 1;
        self.operand_proofs[1] += u32::from(committed);
    }

    pub(super) fn note_normalized_proof(&mut self, operand: bool, callback: bool) {
        self.normalized_operand_proofs[0] += 1;
        self.normalized_operand_proofs[1] += u32::from(operand);
        self.normalized_operand_proofs[2] += u32::from(callback);
    }

    pub(super) fn observe(
        &mut self,
        spawn: &SpawnSpec,
        ordinal: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    ) {
        let disposition = self.classify(spawn, ordinal, coordinate);
        self.dispositions[disposition as usize] += 1;
    }

    pub(super) fn append(&self, output: &mut String, end_limit: usize) {
        if self.dispositions.iter().all(|&count| count == 0) {
            return;
        }
        output.push_str(r#","cargo":{"dispositions":["#);
        for (slot, count) in self.dispositions.iter().enumerate() {
            if slot != 0 {
                output.push(',');
            }
            write!(output, "{count}").unwrap();
        }
        write!(output, r#"],"native_only":{}"#, self.native_only).unwrap();
        let [attempted, committed] = self.operand_proofs;
        if attempted != 0 {
            let base = output.len();
            write!(output, r#","operand_proofs":[{attempted},{committed}]"#).unwrap();
            if output.len() + 1 > end_limit {
                output.truncate(base);
            } else {
                let [attempted, operands, callbacks] = self.normalized_operand_proofs;
                if attempted != 0 {
                    let base = output.len();
                    write!(output, r#","normalized_operand_proofs":[{attempted},{operands},{callbacks}]"#).unwrap();
                    if output.len() + 1 > end_limit {
                        output.truncate(base);
                    }
                }
            }
        }
        output.push('}');
    }

    fn classify(
        &mut self,
        spawn: &SpawnSpec,
        ordinal: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    ) -> Disposition {
        let Some(ManifestCall { inputs, mapper, .. }) = manifest_call(spawn, ordinal, coordinate)
        else {
            return Disposition::RecipeShape;
        };
        if !pinned_mapper_header(mapper) {
            return Disposition::MapperShape;
        }
        let (mapped, native_only) = match inputs {
            RetainedArgsInputs::PublishedDepset(input) => (input.depset(), false),
            RetainedArgsInputs::Depset(input) => (input, true),
            RetainedArgsInputs::Sequence(_) => return Disposition::OperandShape,
        };
        // Canonically empty depsets cannot identify the authored occurrence.
        if mapped.element_type() != AnalysisValueType::Artifact {
            return Disposition::OperandShape;
        }
        self.native_only += u32::from(native_only);
        let [ArtifactInputSource::Depset(root)] = spawn.inputs().sources() else {
            return Disposition::InputShape;
        };
        input_binding(root.retained_depset(), mapped)
    }
}

struct ManifestCall<'a> {
    inputs: &'a RetainedArgsInputs,
    mapper: &'a PublishedValueRef,
    registration: Option<&'a str>,
}

fn manifest_call<'a>(
    spawn: &'a SpawnSpec,
    ordinal: u32,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
) -> Option<ManifestCall<'a>> {
    let [
        RetainedCommandLineSegment::ArgsSnapshot(script),
        RetainedCommandLineSegment::ArgsSnapshot(manifest),
    ] = spawn.command_line().segments()
    else {
        return None;
    };
    let policy = manifest.param_file()?;
    if script.param_file().is_some()
        || !policy.use_always()
        || policy.flag_format() != "--cargo_manifest_args=@%s"
        || manifest.recipe().write_format() != RetainedParamFileFormat::Shell
    {
        return None;
    }
    let [
        RetainedArgCall::AddAll(directory),
        RetainedArgCall::Scalar(retain),
        RetainedArgCall::AddAll(mapped),
    ] = manifest.recipe().calls()
    else {
        return None;
    };
    let RetainedVectorSource::Sequence(values) = directory.source() else {
        return None;
    };
    let [RetainedScalarValue::Artifact(artifact @ AnalysisArtifact::Derived { output, .. })] =
        values.as_ref()
    else {
        return None;
    };
    // The published action declares the runfiles directory in output slot six.
    if output.kind() != ActionOutputKind::Directory
        || coordinate(artifact) != Some((ordinal, 6))
        || !default_vector(directory.options(), false)
        || !matches!(
            retain.authored_parts(),
            (None, RetainedScalarValue::String(_), None)
        )
        || !default_vector(mapped.options(), true)
    {
        return None;
    }
    let RetainedVectorSource::Mapped {
        inputs,
        mapper,
        registration_location,
    } = mapped.source()
    else {
        return None;
    };
    Some(ManifestCall {
        inputs,
        mapper: mapper.published_callable(),
        registration: registration_location.as_deref(),
    })
}

/// The selected action's ordinary tag-6 admission has already bound this
/// immutable call to the pinned source and its action owner.
#[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
pub(super) fn observe_committed_callback_owner(
    action: &ConfiguredAction,
    budget: &mut WitnessBudget,
) -> (
    &'static str,
    Result<(), WitnessError>,
    Option<(usize, slug_loading_v2::function_owner::BzlOwnerBudgetRefusal)>,
    Option<slug_analysis_v2::starlark_rule::TopologyToolchainProbe>,
) {
    if let Err(error) = budget.charge(6, 0) {
        return ("cargo_owner_operand", Err(error), None, None);
    }
    let mapper = (|| {
        let spawn = action.spawn_spec().filter(|spawn| spawn.mnemonic() == FAMILY)?;
        let [_, RetainedCommandLineSegment::ArgsSnapshot(manifest)] =
            spawn.command_line().segments()
        else {
            return None;
        };
        let [_, _, RetainedArgCall::AddAll(mapped)] = manifest.recipe().calls() else {
            return None;
        };
        let RetainedVectorSource::Mapped { mapper, .. } = mapped.source() else {
            return None;
        };
        let mapper = mapper.published_callable();
        if !pinned_mapper_header(mapper) {
            return None;
        }
        let PublishedNode::Function(function) = mapper.node() else {
            return None;
        };
        Some(function.symbol.owner())
    })();
    let Some(owner) = mapper else {
        return ("cargo_owner_operand", Err(WitnessError::Invalid), None, None);
    };
    slug_analysis_v2::starlark_rule::observe_canonical_configured_rule_owner_witness(
        owner, budget, action.context(),
    )
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn pinned_command_authority(
    action: &ConfiguredAction, ordinal: u32, argv: &[String],
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
) -> bool {
    use slug_build_api_v2::{RetainedSpawnInvocation, SpawnExecutable};
    let Some(spawn) = action.spawn_spec().filter(|spawn| spawn.mnemonic() == FAMILY) else { return false };
    let Some(call) = manifest_call(spawn, ordinal, coordinate) else { return false };
    if !pinned_mapper_header(call.mapper) { return false; }
    let PublishedNode::Function(function) = call.mapper.node() else { return false };
    let mut budget = WitnessBudget::new(4096, 64 << 10);
    let Ok([script, _]) = configured_rule_default_runfiles_pair(function.symbol.owner(), action.context().owner(), PROVIDER_ATTRIBUTES, &mut budget) else { return false };
    let Ok(script) = script.executable_for("script", &mut budget) else { return false };
    let runner = match spawn.invocation() {
        RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(artifact)) => Some(artifact),
        RetainedSpawnInvocation::Executable(SpawnExecutable::FilesToRun(provider)) => provider.executable(),
        _ => None,
    };
    let Some(runner @ AnalysisArtifact::Derived { owner, output }) = runner else { return false };
    output.kind() == ActionOutputKind::File
        && owner.label().to_string() == "@@rules_rust+//cargo/private/cargo_build_script_runner:runner"
        && coordinate(runner).is_some() && coordinate(script).is_some()
        && argv.first().is_some_and(|word| word.as_str() == runner.path().as_ref())
        && argv.get(1).and_then(|word| word.strip_prefix("--script=")) == Some(script.path().as_ref())
}

fn default_vector(options: &RetainedVectorOptions, expand_directories: bool) -> bool {
    options.arg_name.is_none()
        && options.format_each.is_none()
        && options.before_each.is_none()
        && options.join_with.is_none()
        && options.format_joined.is_none()
        && options.terminate_with.is_none()
        && options.omit_if_empty
        && !options.uniquify
        && options.expand_directories == expand_directories
}

fn pinned_mapper_header(root: &PublishedValueRef) -> bool {
    let PublishedNode::Function(function) = root.node() else {
        return false;
    };
    let code = &function.code;
    root.original_slot().is_some()
        && function.symbol.owner().domain() == FunctionOwnerDomain::ConfiguredRule
        && code.name == "_runfiles_map"
        && (code.definition.start, code.definition.end) == (12_535, 12_553)
        && pinned_source(&code.source)
}

fn pinned_source(authority: &CallableSourceAuthority) -> bool {
    let source = authority.data();
    let label = &source.root.label;
    let repo = label.package().repo();
    repo.as_str() == "rules_rust+"
        && label.package().package().as_str() == "cargo/private"
        && label.target().as_str() == "cargo_build_script.bzl"
        && source.root.source.archive_coordinate() == Some((repo, Path::new(SOURCE_MEMBER)))
        // The loader puts the defining module first in both its raw and
        // effective source tables. Match that exact row without scanning.
        && source.reachable.first().is_some_and(|row| {
            row.source_digest == SOURCE_SHA256 && row.identity == source.root
        })
}

fn input_binding(root: &AnalysisDepset, mapped: &AnalysisDepset) -> Disposition {
    input_binding_slot(root, mapped).0
}

fn input_binding_slot(
    root: &AnalysisDepset,
    mapped: &AnalysisDepset,
) -> (Disposition, Option<usize>) {
    let mapped_node = mapped.node_identity();
    let mut found = if root.shares_occurrence_with(mapped) {
        let binding = if root.node_identity() == mapped_node {
            Disposition::RootNode
        } else {
            Disposition::RootOccurrence
        };
        Some((binding, None))
    } else {
        None
    };
    if !root.has_implicit_direct_successors() {
        let children = root.successors();
        if children.len() > MAX_SLOTS {
            return (Disposition::SlotLimit, None);
        }
        for (index, slot) in children.enumerate() {
            let AnalysisDepsetSuccessor::Transitive(child) = slot else {
                continue;
            };
            if !child.shares_occurrence_with(mapped) {
                continue;
            }
            let disposition = if child.node_identity() == mapped_node {
                Disposition::ChildNode
            } else {
                Disposition::ChildOccurrence
            };
            if found.replace((disposition, Some(index))).is_some() {
                return (Disposition::Ambiguous, None);
            }
        }
    }
    found.unwrap_or((Disposition::Missing, None))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
enum OperandStage {
    Recipe,
    DeclaredInput,
    ConfiguredOwner,
    ProviderSlots,
    DefinitionScratch,
    Writer,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) const OPERAND_STAGES: usize = OperandStage::Writer as usize + 1;

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn operand_error(error: GraphReceiptError) -> usize {
    match error {
        GraphReceiptError::Limit(GraphReceiptLimit::Visits) => 1,
        GraphReceiptError::Limit(GraphReceiptLimit::Bytes) => 2,
        GraphReceiptError::Limit(GraphReceiptLimit::Rows) => 3,
        GraphReceiptError::Limit(GraphReceiptLimit::Depth) => 4,
        GraphReceiptError::Unsupported(_) => 5,
        GraphReceiptError::InvalidSection | GraphReceiptError::FieldOrder
        | GraphReceiptError::SequenceLength => 6,
    }
}

// The ordinary authored record binds the other calls and options. This
// supplement closes only the operand at Args segment 1, call 2, and the raw
// input and provider paths that denote the same authored File occurrence.
struct BoundOperand<'a> {
    mapped: &'a RetainedPublishedArgsDepset,
    input: (Disposition, Option<usize>),
    providers: [ConfiguredRunfilesDependency<'a>; 2],
    provider_slots: ProviderSlots,
    mapper: &'a PublishedValueRef,
    registration: Option<&'a str>,
}

fn charge(budget: &mut WitnessBudget, visits: usize) -> Result<(), GraphReceiptError> {
    budget.charge(visits, 0).map_err(|_| VISITS)
}

fn bind_operand<'a>(
    action: &'a ConfiguredAction,
    ordinal: u32,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    budget: &mut WitnessBudget,
    pass: CargoOperandPass,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] stage: &mut OperandStage,
) -> Result<BoundOperand<'a>, GraphReceiptError> {
    charge(budget, 6)?;
    let spawn = action
        .spawn_spec()
        .filter(|spawn| spawn.mnemonic() == FAMILY)
        .ok_or(GraphReceiptError::Unsupported("cargo_spawn"))?;
    let ManifestCall {
        inputs,
        mapper,
        registration,
    } = manifest_call(spawn, ordinal, coordinate)
        .ok_or(GraphReceiptError::Unsupported("cargo_recipe_shape"))?;
    if !pinned_mapper_header(mapper) {
        return Err(GraphReceiptError::Unsupported("cargo_mapper_shape"));
    }
    let PublishedNode::Function(function) = mapper.node() else {
        return Err(GraphReceiptError::Unsupported("cargo_mapper_shape"));
    };
    let [RetainedCommandLineSegment::ArgsSnapshot(script), _] = spawn.command_line().segments()
    else {
        return Err(GraphReceiptError::Unsupported("cargo_recipe_shape"));
    };
    let calls = script.recipe().calls();
    if calls.len() > MAX_SCRIPT_CALLS {
        return Err(VISITS);
    }
    charge(budget, calls.len())?;
    if calls.iter().any(|call| {
        matches!(call,
            RetainedArgCall::AddAll(vector) | RetainedArgCall::AddJoined(vector)
                if matches!(vector.source(), RetainedVectorSource::Mapped { .. })
        )
    }) {
        return Err(GraphReceiptError::Unsupported("cargo_recipe_shape"));
    }
    let RetainedArgsInputs::PublishedDepset(mapped) = inputs else {
        return Err(GraphReceiptError::Unsupported("cargo_mapped_original"));
    };
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    {
        *stage = OperandStage::DeclaredInput;
    }
    let [ArtifactInputSource::Depset(declared)] = spawn.inputs().sources() else {
        return Err(GraphReceiptError::Unsupported("cargo_action_input_shape"));
    };
    let declared = declared.retained_depset();
    let slots = if declared.has_implicit_direct_successors() {
        0
    } else {
        declared.successors().len()
    };
    charge(budget, 1 + slots.min(MAX_SLOTS))?;
    let input = input_binding_slot(declared, mapped.depset());
    match input {
        (Disposition::RootNode, None) | (Disposition::ChildNode, Some(_)) => {}
        (Disposition::RootOccurrence, None) => {
            validate_projection(mapped.original(), declared, budget)?;
        }
        (Disposition::ChildOccurrence, Some(index)) => {
            charge(budget, 1 + index)?;
            let Some(AnalysisDepsetSuccessor::Transitive(child)) = declared.successors().nth(index)
            else {
                return Err(GraphReceiptError::Unsupported("cargo_action_input_binding"));
            };
            validate_projection(mapped.original(), &child, budget)?;
        }
        (Disposition::SlotLimit, _) => return Err(VISITS),
        _ => return Err(GraphReceiptError::Unsupported("cargo_action_input_binding")),
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    {
        *stage = OperandStage::ConfiguredOwner;
    }
    let providers = configured_rule_default_runfiles_pair(
        function.symbol.owner(),
        action.context().owner(),
        PROVIDER_ATTRIBUTES,
        budget,
    )
    .map_err(|error| match error {
        WitnessError::Limit => VISITS,
        _ => GraphReceiptError::Unsupported("cargo_provider_authority"),
    })?;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    {
        *stage = OperandStage::ProviderSlots;
    }
    let files = providers.map(ConfiguredRunfilesDependency::files);
    let provider_slots = match pass {
        CargoOperandPass::Legacy => {
            join_transitive_provider_slots(mapped.original(), mapped.depset(), files, budget)?;
            ProviderSlots::LEGACY
        }
        CargoOperandPass::Canonical => {
            join_canonical_provider_slots(mapped.original(), mapped.depset(), files, budget)?
        }
    };
    Ok(BoundOperand {
        mapped,
        input,
        providers,
        provider_slots,
        mapper,
        registration,
    })
}

// Each pair is [relation, canonical successor index]. Root/empty have no
// successor index; a duplicate direct File denotes evaluator value dedup,
// never an alias between its two independent source depset occurrences.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ProviderSlots([[u8; 2]; 2]);

impl ProviderSlots {
    const EMPTY: [u8; 2] = [0, 0];
    const ROOT: [u8; 2] = [1, 0];
    const LEGACY: Self = Self([[2, 0], [2, 1]]);
}

#[cfg(test)]
fn join_provider_slots(
    root: &PublishedValueRef,
    mapped: &AnalysisDepset,
    providers: [&AnalysisDepset; 2],
    budget: &mut WitnessBudget,
) -> Result<ProviderSlots, GraphReceiptError> {
    // The direct test seam selects the appropriate normalization proof. All other admitted rows use explicit provider roots.
    if providers.iter().all(|provider| {
        provider.element_type() == AnalysisValueType::Artifact
            && provider.order() == DepsetOrder::Default
            && provider.singleton_value().is_none()
    }) && !providers[0].shares_occurrence_with(providers[1]) {
        join_transitive_provider_slots(root, mapped, providers, budget)?;
        return Ok(ProviderSlots::LEGACY);
    }

    join_canonical_provider_slots(root, mapped, providers, budget)
}

fn join_transitive_provider_slots(
    root: &PublishedValueRef,
    mapped: &AnalysisDepset,
    providers: [&AnalysisDepset; 2],
    budget: &mut WitnessBudget,
) -> Result<(), GraphReceiptError> {
    const SHAPE: GraphReceiptError = GraphReceiptError::Unsupported("cargo_provider_shape");
    const EDGES: GraphReceiptError = GraphReceiptError::Unsupported("cargo_mapped_edges");
    charge(budget, 1)?;
    let PublishedNode::Depset(row) = root.node() else {
        return Err(SHAPE);
    };
    if root.original_slot().is_none()
        || row.element_type != AnalysisValueType::Artifact
        || row.order != DepsetOrder::Default
        || providers[0].shares_occurrence_with(providers[1])
    {
        return Err(SHAPE);
    }
    let edges = root.arena().depset_inputs(row).map_err(|_| EDGES)?;
    let mut children = mapped.successors();
    if edges.len() != 2 || children.len() != 2 {
        return Err(SHAPE);
    }
    for (provider, edge) in providers.into_iter().zip(edges.iter()) {
        charge(budget, 1)?;
        if !edge.is_transitive()
            || provider.element_type() != AnalysisValueType::Artifact
            || provider.order() != DepsetOrder::Default
            || provider.singleton_value().is_some()
        {
            return Err(SHAPE);
        }
        let Some(AnalysisDepsetSuccessor::Transitive(child)) = children.next() else {
            return Err(SHAPE);
        };
        if !child.shares_occurrence_with(provider) {
            return Err(GraphReceiptError::Unsupported("cargo_provider_slot"));
        }
        // PublishedArgs authenticated the mapped native DAG against the sealed
        // original. A separately lowered native view needs that same check.
        if child.node_identity() != provider.node_identity() {
            let original = root.arena().resolve(edge.edge()).map_err(|_| EDGES)?;
            validate_projection(&original, provider, budget)?;
        }
    }
    Ok(())
}


// The pinned Cargo source constructs depset(transitive = [script_rf.files,
// data_rf.files]) in default order. Both builtin runfiles inputs enter the
// same retained AnalysisValueMaterializer, whose depset memo uses occurrence
// equality. The evaluator's build_depset therefore drops empty inputs and
// duplicate occurrences, reuses one surviving default-order node, and
// otherwise emits non-singletons or their direct singleton Files in order.
fn join_canonical_provider_slots(
    root: &PublishedValueRef,
    mapped: &AnalysisDepset,
    providers: [&AnalysisDepset; 2],
    budget: &mut WitnessBudget,
) -> Result<ProviderSlots, GraphReceiptError> {
    const SHAPE: GraphReceiptError = GraphReceiptError::Unsupported("cargo_provider_shape");
    const SLOT: GraphReceiptError = GraphReceiptError::Unsupported("cargo_provider_slot");
    const EDGES: GraphReceiptError = GraphReceiptError::Unsupported("cargo_mapped_edges");
    charge(budget, 3)?;
    let PublishedNode::Depset(row) = root.node() else {
        return Err(SHAPE);
    };
    if root.original_slot().is_none() || row.order != DepsetOrder::Default
        || mapped.order() != DepsetOrder::Default
        || mapped.depth() != row.depth
        || mapped.element_type() != row.element_type
        || !mapped.occurrence().shares_with(&row.occurrence)
    {
        return Err(SHAPE);
    }
    let empty = AnalysisDepset::empty(DepsetOrder::Default);
    let mut slots = [ProviderSlots::EMPTY; 2];
    let mut live = [false; 2];
    for (index, provider) in providers.iter().enumerate() {
        charge(budget, 1)?;
        if provider.order() != DepsetOrder::Default {
            return Err(SHAPE);
        }
        if provider.is_empty() {
            // Do not infer an empty occurrence from an empty File stream.
            if provider.node_identity() != empty.node_identity()
                || provider.element_type() != AnalysisValueType::Empty
                || provider.depth() != 0
            {
                return Err(SHAPE);
            }
        } else {
            if provider.element_type() != AnalysisValueType::Artifact {
                return Err(SHAPE);
            }
            live[index] = true;
        }
    }
    let edges = root.arena().depset_inputs(row).map_err(|_| EDGES)?;
    match live {
        [false, false] => {
            if mapped.node_identity() != empty.node_identity() || !edges.is_empty() {
                return Err(SLOT);
            }
            return Ok(ProviderSlots(slots));
        }
        _ if !live[0] || !live[1] || providers[0].shares_occurrence_with(providers[1]) => {
            // Reuse precedes singleton flattening in build_depset. Validate
            // each independently lowered view of the returned raw occurrence.
            for (index, provider) in providers.iter().enumerate().filter(|(index, _)| live[*index]) {
                charge(budget, 1)?;
                if !mapped.shares_occurrence_with(provider) {
                    return Err(SLOT);
                }
                if mapped.node_identity() != provider.node_identity() {
                    validate_projection(root, provider, budget)?;
                }
                slots[index] = ProviderSlots::ROOT;
            }
            return Ok(ProviderSlots(slots));
        }
        _ => {}
    }

    // Exactly two distinct nonempty occurrences. The constructor returns a
    // new root, and flattens only direct singleton children. The fixed cursor
    // below has at most two successors; no raw File/depset table is allocated.
    if row.element_type != AnalysisValueType::Artifact
        || providers.iter().any(|provider| mapped.shares_occurrence_with(provider))
        || edges.len() > 2 || edges.len() != mapped.successors().len()
    {
        return Err(SHAPE);
    }
    let mut successors = mapped.successors();
    let mut next = 0;
    let mut first_direct = None;
    for (index, provider) in providers.into_iter().enumerate() {
        charge(budget, 1)?;
        if let Some(file) = provider.singleton_value() {
            let artifact = singleton_artifact(file).ok_or(SHAPE)?;
            if let Some(prior) = first_direct
                && same_singleton_file(prior, artifact, budget)?
            {
                // The first exact raw File survives value dedup. The second
                // provider still has its own native definition in the witness.
                slots[index] = [4, slots[0][1]];
                continue;
            }
            let edge = edges.get(next).ok_or(SHAPE)?;
            let Some(AnalysisDepsetSuccessor::Direct(actual)) = successors.next() else {
                return Err(SLOT);
            };
            if edge.is_transitive() || !actual.shares_storage_with(file) {
                return Err(SLOT);
            }
            let raw = root.arena().resolve(edge.edge()).map_err(|_| EDGES)?;
            let raw_file = match raw.node() {
                PublishedNode::SourceArtifact(record) => raw.arena().source_artifact(record).map_err(|_| EDGES)?,
                PublishedNode::Native(atom) => atom.value(),
                _ => return Err(SLOT),
            };
            if raw.original_slot().is_none() || !raw_file.shares_storage_with(file) {
                return Err(SLOT);
            }
            slots[index] = [3, next as u8];
            first_direct = Some(artifact);
        } else {
            let edge = edges.get(next).ok_or(SHAPE)?;
            let Some(AnalysisDepsetSuccessor::Transitive(child)) = successors.next() else {
                return Err(SLOT);
            };
            if !edge.is_transitive() || !child.shares_occurrence_with(provider) {
                return Err(SLOT);
            }
            let original = root.arena().resolve(edge.edge()).map_err(|_| EDGES)?;
            if child.node_identity() != provider.node_identity() {
                validate_projection(&original, provider, budget)?;
            }
            slots[index] = [2, next as u8];
        }
        next += 1;
    }
    if next != edges.len() || successors.len() != 0 {
        return Err(SHAPE);
    }
    Ok(ProviderSlots(slots))
}

fn singleton_artifact(value: &AnalysisValue) -> Option<&AnalysisArtifact> {
    if value.original_origin().is_some() {
        return None;
    }
    match value.kind() {
        AnalysisValueKind::Artifact(file @ AnalysisArtifact::Source(_)) => Some(file),
        AnalysisValueKind::Artifact(file @ AnalysisArtifact::Derived { output, .. })
            if output.kind() == ActionOutputKind::File => Some(file),
        _ => None,
    }
}

fn same_singleton_file(
    first: &AnalysisArtifact,
    second: &AnalysisArtifact,
    budget: &mut WitnessBudget,
) -> Result<bool, GraphReceiptError> {
    // Starlark File equality compares the native artifact, not its path or
    // wrapper address. Bound that exact comparison by the shorter preimage.
    fn label_bytes(label: &slug_identity_v2::CanonicalLabel) -> usize {
        label.package().repo().as_str().len()
            + label.package().package().as_str().len()
            + label.target().as_str().len()
            + label.mapping_id().map_or(0, |id| id.as_str().len())
    }
    fn bytes(file: &AnalysisArtifact) -> Option<usize> {
        match file {
            AnalysisArtifact::Source(label) => Some(label_bytes(label)),
            AnalysisArtifact::Derived { owner, output } => [
                label_bytes(owner.label()),
                owner.configuration().len(),
                owner.toolchain_execution_platform().map_or(0, |label| label_bytes(label)),
                output.root().configuration().canonical_bytes().len(),
                output.root().path().len(),
                output.path().len(),
            ].into_iter().try_fold(0usize, usize::checked_add),
            _ => None,
        }
    }
    if budget.remaining().0 == 0 {
        return Err(VISITS);
    }
    budget.charge(1, bytes(first).ok_or(BYTES)?.min(bytes(second).ok_or(BYTES)?))
        .map_err(|_| BYTES)?;
    Ok(first == second)
}

fn validate_projection(
    original: &PublishedValueRef,
    native: &AnalysisDepset,
    budget: &mut WitnessBudget,
) -> Result<(), GraphReceiptError> {
    let mut admitted = 0;
    original
        .validate_depset_projection_metered(native, |work, peak| {
            let (visits, bytes) = budget.remaining();
            let increase = peak.saturating_sub(admitted);
            if work > visits {
                return Err(PublishedValueError::Limit("Cargo File projection visits"));
            }
            if increase > bytes || peak > MAX_PROJECTION_SCRATCH {
                return Err(PublishedValueError::Limit("Cargo File projection scratch"));
            }
            budget
                .charge(work, increase)
                .map_err(|_| PublishedValueError::Limit("Cargo File projection scratch"))?;
            admitted = admitted.max(peak);
            Ok(())
        })
        .map_err(|error| match error {
            PublishedValueError::Limit(
                "Cargo File projection visits" | "depset validation visits",
            ) => VISITS,
            PublishedValueError::Limit(_) => BYTES,
            _ => GraphReceiptError::Unsupported("cargo_file_projection"),
        })
}

fn try_write_operand<'a>(
    writer: &mut GraphReceiptWriter,
    remaining: &mut (usize, usize),
    action: &'a ConfiguredAction,
    ordinal: u32,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    pass: CargoOperandPass,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] stage: &mut OperandStage,
) -> Result<Result<BoundOperand<'a>, GraphReceiptError>, GraphReceiptError> {
    let mut budget = WitnessBudget::new(remaining.0, remaining.1);
    let result = bind_operand(
        action, ordinal, coordinate, &mut budget, pass,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        stage,
    );
    *remaining = budget.remaining();
    let operand = match result {
        Ok(operand) => operand,
        Err(error) => return Ok(Err(error)),
    };
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    {
        *stage = OperandStage::DefinitionScratch;
    }
    let (work, bytes) = match if operand.provider_slots == ProviderSlots::LEGACY {
        plain_file_owner::definition_scratch()
    } else {
        plain_file_owner::joined_definition_scratch()
    } {
        Ok(scratch) => scratch,
        Err(error) => return Ok(Err(error)),
    };
    if work > remaining.0 {
        return Ok(Err(VISITS));
    }
    if bytes > remaining.1 {
        return Ok(Err(BYTES));
    }
    remaining.0 -= work;
    remaining.1 -= bytes;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    {
        *stage = OperandStage::Writer;
    }
    let written = writer.try_supplement_within(OPERAND_SUPPLEMENT, remaining, |row| {
        row.field(1, |value| value.u32(ordinal))?;
        row.field(2, |value| {
            value.bytes_parts([&1u32.to_be_bytes(), &2u32.to_be_bytes()])
        })?;
        row.field(3, |value| {
            let (route, index) = operand.input;
            let kind = match route {
                Disposition::RootNode => 0,
                Disposition::RootOccurrence => 1,
                Disposition::ChildNode => 2,
                Disposition::ChildOccurrence => 3,
                _ => return Err(GraphReceiptError::Unsupported("cargo_action_input_binding")),
            };
            value.bytes_parts([&[kind], &(index.unwrap_or(0) as u32).to_be_bytes()])
        })?;
        row.field(4, |value| {
            value.sequence(2, |items| {
                for dependency in operand.providers {
                    let target = dependency.target();
                    let configuration = target.configuration().slug_configuration().ok_or(
                        GraphReceiptError::Unsupported("cargo_provider_configuration"),
                    )?;
                    items.item(|value| {
                        value.record(1, |entry| {
                            entry.field(1, |value| write_label(value, target.label()))?;
                            entry.field(2, |value| value.bytes(configuration.canonical_bytes()))?;
                            entry.field(3, |value| {
                                value.boolean(target.should_apply_rule_transition())
                            })?;
                            entry.field(4, |value| match target.toolchain_execution_platform() {
                                Some(platform) => {
                                    value.present(|value| write_label(value, platform))
                                }
                                None => value.absent(),
                            })
                        })
                    })?;
                }
                Ok(())
            })
        })?;
        row.field(5, |value| {
            let write_file = |value: GraphReceiptValue<'_>, file: &AnalysisArtifact| match file {
                    AnalysisArtifact::Source(_) => {
                        write_field_artifact_reference(value, file, &|_| None)
                    }
                    AnalysisArtifact::Derived { .. } => {
                        let (producer, slot) = coordinate(file).ok_or(
                            GraphReceiptError::Unsupported("cargo_operand_file_producer"),
                        )?;
                        value.bytes_parts([&producer.to_be_bytes(), &slot.to_be_bytes()])
                    }
                    _ => Err(GraphReceiptError::Unsupported("cargo_operand_file_kind")),
                };
            let binding = operand.mapped.depset().node_identity();
            if operand.provider_slots == ProviderSlots::LEGACY {
                plain_file_owner::write_definitions(value, binding, write_file)
            } else {
                plain_file_owner::write_joined_definitions(
                    value,
                    binding,
                    operand.providers.map(ConfiguredRunfilesDependency::files),
                    write_file,
                )
            }
        })?;
        if operand.provider_slots != ProviderSlots::LEGACY {
            let [first, second] = operand.provider_slots.0;
            row.field(6, |value| value.bytes_parts([&first, &second]))?;
        }
        Ok(())
    })?;
    Ok(written.map(|()| operand))
}

struct BoundCargoExecutable<'a> {
    artifact: &'a AnalysisArtifact,
    coordinate: (u32, u32),
}

impl BoundCargoExecutable<'_> {
    fn matches_file(&self, file: &AnalysisArtifact) -> bool {
        self.artifact == file
    }

    fn write(&self, witness: &mut WitnessWriter<'_>) -> Result<(), WitnessError> {
        witness.text(PROVIDER_ATTRIBUTES[1])?;
        witness.count(self.coordinate.0 as usize)?;
        witness.count(self.coordinate.1 as usize)
    }
}

fn bind_data_runfiles_executable<'a>(
    operand: &BoundOperand<'a>,
    producers: &Producers<'_>,
    budget: &mut WitnessBudget,
    #[cfg(test)] phase: &mut &'static str,
) -> Result<BoundCargoExecutable<'a>, WitnessError> {
    #[cfg(test)]
    {
        *phase = "cargo_callback_executable_attribute";
    }
    let data = operand.providers[1];
    let artifact = data.executable_for(PROVIDER_ATTRIBUTES[1], budget)?;
    let AnalysisArtifact::Derived { owner, output } = artifact else {
        return Err(WitnessError::Invalid);
    };
    #[cfg(test)]
    {
        *phase = "cargo_callback_executable_producer";
    }
    budget.charge(1, output.path().len())?;
    let producer = producers
        .get(&(owner.clone(), output))
        .ok_or(WitnessError::Unsupported)?;
    if producer.declaration.context().owner() != data.target()
        || producer.declaration.outputs().get(producer.slot as usize) != Some(output)
    {
        return Err(WitnessError::Invalid);
    }
    Ok(BoundCargoExecutable {
        artifact,
        coordinate: (producer.ordinal, producer.slot),
    })
}

#[cfg(not(test))]
pub(super) use self::try_write_operand_with_callback_with_phase as try_write_operand_with_callback;

#[cfg(test)]
pub(super) fn try_write_operand_with_callback(
    writer: &mut GraphReceiptWriter,
    remaining: &mut (usize, usize),
    action: &ConfiguredAction,
    ordinal: u32,
    producers: &Producers<'_>,
    pass: CargoOperandPass,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] phase: &mut &'static str,
) -> Result<CargoProofOutcome, GraphReceiptError> {
    #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
    let phase = &mut "cargo_tag5_operand";
    try_write_operand_with_callback_with_phase(writer, remaining, action, ordinal, producers, pass, phase)
}

pub(super) fn try_write_operand_with_callback_with_phase(
    writer: &mut GraphReceiptWriter,
    remaining: &mut (usize, usize),
    action: &ConfiguredAction,
    ordinal: u32,
    producers: &Producers<'_>,
    pass: CargoOperandPass,
    #[cfg(test)] phase: &mut &'static str,
) -> Result<CargoProofOutcome, GraphReceiptError> {
    let coordinate =
        |artifact: &AnalysisArtifact| declared_artifact_coordinate(producers, artifact);
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let mut stage = OperandStage::Recipe;
    let operand = match try_write_operand(
        writer, remaining, action, ordinal, &coordinate, pass,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        &mut stage,
    )? {
        Ok(operand) => operand,
        Err(error) if pass == CargoOperandPass::Legacy
            && error == GraphReceiptError::Unsupported("cargo_provider_shape") =>
        {
            return Ok(CargoProofOutcome::Deferred(
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                [stage as usize, operand_error(error)],
            ));
        }
        Err(_error) => return Ok(CargoProofOutcome::Refused(
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            [stage as usize, operand_error(_error)],
        )),
    };
    let mut budget = WitnessBudget::new(remaining.0, remaining.1);
    let digest = (|| {
        let executable = bind_data_runfiles_executable(
            &operand,
            producers,
            &mut budget,
            #[cfg(test)]
            phase,
        )?;
        #[cfg(test)]
        {
            *phase = "cargo_callback_witness_header";
        }
        let mut witness = WitnessWriter::new(&mut budget, b"slug-cargo-runfiles-callback-v1")?;
        runfiles_callback::write(
            &mut witness,
            operand.mapper,
            &executable,
            #[cfg(test)]
            phase,
        )?;
        Ok::<_, WitnessError>(witness.finish())
    })();
    *remaining = budget.remaining();
    let Ok(digest) = digest else {
        return Ok(CargoProofOutcome::Operand);
    };
    #[cfg(test)]
    {
        *phase = "cargo_callback_supplement";
    }
    let closed = writer.try_supplement_within(CALLBACK_SUPPLEMENT, remaining, |row| {
        row.field(1, |value| value.u32(ordinal))?;
        row.field(2, |value| {
            value.bytes_parts([&1u32.to_be_bytes(), &2u32.to_be_bytes()])
        })?;
        row.field(3, |value| match operand.registration {
            Some(location) => value.present(|value| value.text(location)),
            None => value.absent(),
        })?;
        row.field(4, |value| value.bytes(&digest))
    })?;
    Ok(if closed.is_ok() {
        CargoProofOutcome::Callback(
            operand.input.0,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            digest,
        )
    } else {
        CargoProofOutcome::Operand
    })
}

#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) mod installed {
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    use super::*;

    pub(in crate::runtime) struct CallbackDigests {
        pub section: [u8; 32],
        pub witness: [u8; 32],
    }

    pub(in crate::runtime) type CallbackCheck = (Result<CallbackDigests, &'static str>, [usize; 4]);

    pub(in crate::runtime) fn check_callback(
        action: &ConfiguredAction,
        ordinal: u32,
        producers: &Producers<'_>,
    ) -> Result<CallbackCheck, &'static str> {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            super::super::authored_args::SECTION,
            GraphReceiptLimits::new(1, 262_144, 1 << 20, 16),
        )
        .map_err(|_| "cargo_callback_wire")?;
        writer
            .record(1, |row| row.field(1, |value| value.u32(ordinal)))
            .map_err(|_| "cargo_callback_wire")?;
        let mut phase = "cargo_tag5_operand";
        // Measure a complete owner against the available Bootstrap byte scale.
        // The public receipt still uses its actual remaining allowance.
        const OFFER: (usize, usize) = (262_144, 20 << 20);
        let mut remaining = OFFER;
        let proof = try_write_operand_with_callback_with_phase(
            &mut writer,
            &mut remaining,
            action,
            ordinal,
            producers,
            CargoOperandPass::Legacy,
            &mut phase,
        );
        let result = match proof {
            Ok(CargoProofOutcome::Callback(Disposition::ChildOccurrence, witness)) => writer
                .finish()
                .map(|digest| CallbackDigests {
                    section: digest.sha256,
                    witness,
                })
                .map_err(|_| "cargo_callback_wire"),
            Ok(CargoProofOutcome::Callback(..)) => Err("cargo_callback_wrong_input_route"),
            _ => Err(phase),
        };
        Ok((result, [OFFER.0, OFFER.1, remaining.0, remaining.1]))
    }

    pub(in crate::runtime) fn check_provider_file_join(
        action: &ConfiguredAction,
        ordinal: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    ) -> Result<[usize; 4], &'static str> {
        let initial = (262_144, 3 * MAX_PROJECTION_SCRATCH);
        let mut budget = WitnessBudget::new(initial.0, initial.1);
        let proof =
            bind_operand(action, ordinal, coordinate, &mut budget, CargoOperandPass::Legacy, &mut OperandStage::Recipe).map_err(
                |error| match error {
                    GraphReceiptError::Unsupported(reason) => reason,
                    GraphReceiptError::Limit(GraphReceiptLimit::Visits) => "cargo_operand_visits",
                    GraphReceiptError::Limit(GraphReceiptLimit::Bytes) => "cargo_operand_bytes",
                    _ => "cargo_operand_proof",
                },
            )?;
        let script = proof.providers[0].files();
        let data = proof.providers[1].files();
        if join_provider_slots(
            proof.mapped.original(),
            proof.mapped.depset(),
            [data, script],
            &mut budget,
        ) != Err(GraphReceiptError::Unsupported("cargo_provider_slot"))
        {
            return Err("cargo_swapped_providers_admitted");
        }
        if !matches!(proof.input, (Disposition::ChildOccurrence, Some(_))) {
            return Err("cargo_expected_child_occurrence");
        }

        // Exercise the production graph frame with the fixture's actual
        // producers. Keep the ordinary row identical in every trial.
        let baseline = || {
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Aquery,
                super::super::authored_args::SECTION,
                GraphReceiptLimits::new(1, 262_144, 1 << 20, 16),
            )?;
            writer.record(1, |row| row.field(1, |value| value.u32(ordinal)))?;
            Ok::<_, GraphReceiptError>(writer)
        };
        let run = |mut remaining| {
            let mut writer = baseline()?;
            let result =
                try_write_operand(
                    &mut writer, &mut remaining, action, ordinal, coordinate, CargoOperandPass::Legacy, &mut OperandStage::Recipe,
                )?;
            Ok::<_, GraphReceiptError>((writer.finish()?, result.map(|_| ()), remaining))
        };
        let baseline = baseline()
            .and_then(GraphReceiptWriter::finish)
            .map_err(|_| "cargo_operand_wire")?;
        let ample = (262_144, 1 << 20);
        let (committed, result, remaining) = run(ample).map_err(|_| "cargo_operand_wire")?;
        if result.is_err() || committed.rows != baseline.rows || committed.sha256 == baseline.sha256
        {
            return Err("cargo_operand_not_committed");
        }
        let used = (ample.0 - remaining.0, ample.1 - remaining.1);
        let (exact, result, leftover) = run(used).map_err(|_| "cargo_operand_wire")?;
        if result.is_err() || exact != committed || leftover != (0, 0) {
            return Err("cargo_exact_work_refused");
        }
        let (short, result, _) = run((used.0 - 1, used.1)).map_err(|_| "cargo_operand_wire")?;
        if result != Err(VISITS) || short != baseline {
            return Err("cargo_one_short_rollback");
        }
        Ok([
            used.0,
            used.1,
            committed.visits - baseline.visits,
            committed.encoded_bytes - baseline.encoded_bytes,
        ])
    }
}


#[test]
fn cargo_canonical_provider_slots_preserve_exact_normalized_occurrences() {
    use std::sync::Arc;
    use slug_build_api_v2::published_value::*;
    use slug_identity_v2::CanonicalLabel;

    #[derive(Debug)]
    struct Slots(usize);
    impl PublishedOriginalBinding for Slots {
        fn as_any(&self) -> &dyn std::any::Any { self }
        fn root_count(&self) -> usize { self.0 }
        fn imported_arenas(&self) -> &[PublishedValueArena] { &[] }
    }

    fn seal(native: &AnalysisDepset) -> PublishedValueRef {
        fn append(builder: &mut PublishedValueArenaBuilder, native: &AnalysisDepset, count: &mut usize) -> PublishedNodeId {
            let root = builder.reserve().unwrap();
            *count += 1;
            builder.set_original_slot(root, PublishedRootSlot::new(root.index()).unwrap()).unwrap();
            let edges = native.successors().map(|slot| match slot {
                AnalysisDepsetSuccessor::Direct(value) => {
                    let id = builder.reserve().unwrap();
                    *count += 1;
                    builder.set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap()).unwrap();
                    builder.set_source_artifact(id, value).unwrap();
                    PublishedDepsetInput::direct(PublishedEdge::Local(id))
                }
                AnalysisDepsetSuccessor::Transitive(child) => {
                    PublishedDepsetInput::transitive(PublishedEdge::Local(append(builder, &child, count)))
                }
            }).collect::<Vec<_>>();
            builder.set_depset(root, native.order(), native.element_type(), native.depth(), native.occurrence(), &edges).unwrap();
            root
        }
        let mut builder = PublishedValueArenaBuilder::new();
        let mut count = 0;
        let root = append(&mut builder, native, &mut count);
        builder.seal(Arc::new(Slots(count))).unwrap().value(root).unwrap()
    }

    let file = |name| AnalysisValue::artifact(AnalysisArtifact::Source(CanonicalLabel::parse(name).unwrap()));
    let a = file("@@//:a");
    let b = file("@@//:b");
    let c = file("@@//:c");
    let new = |direct, transitive| AnalysisDepset::new(DepsetOrder::Default, direct, transitive).unwrap();
    let pair = new(vec![a.clone(), b.clone()], vec![]);
    let singleton = new(vec![c.clone()], vec![]);
    let another = new(vec![a.clone()], vec![]);
    let equal = new(vec![file("@@//:a")], vec![]);
    let empty = AnalysisDepset::empty(DepsetOrder::Default);
    let cases = [
        ([&empty, &empty], ProviderSlots([[0, 0], [0, 0]])),
        ([&empty, &pair], ProviderSlots([[0, 0], [1, 0]])),
        ([&singleton, &empty], ProviderSlots([[1, 0], [0, 0]])),
        ([&pair, &pair], ProviderSlots([[1, 0], [1, 0]])),
        ([&singleton, &pair], ProviderSlots([[3, 0], [2, 1]])),
        ([&pair, &singleton], ProviderSlots([[2, 0], [3, 1]])),
        ([&singleton, &another], ProviderSlots([[3, 0], [3, 1]])),
        ([&another, &equal], ProviderSlots([[3, 0], [4, 0]])),
    ];
    let ample = (16_384, 1 << 20);
    for (providers, expected) in cases {
        let mapped = new(vec![], providers.iter().map(|provider| (*provider).clone()).collect());
        let root = seal(&mapped);
        let mut legacy = WitnessBudget::new(ample.0, ample.1);
        assert_eq!(join_transitive_provider_slots(&root, &mapped, providers, &mut legacy),
            Err(GraphReceiptError::Unsupported("cargo_provider_shape")));
        let mut budget = WitnessBudget::new(ample.0, ample.1);
        assert_eq!(join_provider_slots(&root, &mapped, providers, &mut budget), Ok(expected));
        let left = budget.remaining();
        let used = (ample.0 - left.0, ample.1 - left.1);
        let mut exact = WitnessBudget::new(used.0, used.1);
        assert_eq!(join_provider_slots(&root, &mapped, providers, &mut exact), Ok(expected));
        assert_eq!(exact.remaining(), (0, 0));
        assert!(join_provider_slots(&root, &mapped, providers, &mut WitnessBudget::new(used.0 - 1, used.1)).is_err());
    }

    let counterfeit = new(vec![file("@@//:c"), a], vec![]);
    assert!(join_provider_slots(&seal(&counterfeit), &counterfeit, [&singleton, &another],
        &mut WitnessBudget::new(ample.0, ample.1)).is_err());
    let independent = new(vec![b, c], vec![]);
    assert!(join_provider_slots(&seal(&independent), &independent, [&pair, &pair],
        &mut WitnessBudget::new(ample.0, ample.1)).is_err());

    // A reused wrapper and two distinct singleton wrappers with equal
    // Files both render one File. The two native provider roots and actual
    // canonical roles must still give different receipt bytes.
    use slug_query_v2::receipt::{GraphReceiptLimits, GraphReceiptVerb};
    let wire = |providers: [&AnalysisDepset; 2], bounds| {
        let mapped = new(vec![], providers.iter().map(|provider| (*provider).clone()).collect());
        let mut budget = WitnessBudget::new(ample.0, ample.1);
        let slots = join_provider_slots(&seal(&mapped), &mapped, providers, &mut budget).unwrap();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery, "cargo-canonical-provider-test",
            GraphReceiptLimits::new(1, 262_144, 1 << 20, 16),
        ).unwrap();
        writer.record(1, |row| row.field(1, |value| value.u32(42))).unwrap();
        let before = writer.current_digest().unwrap();
        let mut remaining = bounds;
        let outcome = writer.try_supplement_within(OPERAND_SUPPLEMENT, &mut remaining, |row| {
            row.field(5, |value| plain_file_owner::write_joined_definitions(
                value, mapped.node_identity(), providers,
                |value, file| write_field_artifact_reference(value, file, &|_| None),
            ))?;
            let [first, second] = slots.0;
            row.field(6, |value| value.bytes_parts([&first, &second]))
        }).unwrap();
        let digest = writer.current_digest().unwrap();
        if outcome.is_err() {
            assert_eq!(digest, before);
        }
        (digest.sha256, outcome, (bounds.0 - remaining.0, bounds.1 - remaining.1))
    };
    let (shared, status, _) = wire([&another, &another], ample);
    assert_eq!(status, Ok(()));
    let (distinct, status, used) = wire([&another, &equal], ample);
    assert_eq!(status, Ok(()));
    assert_ne!(shared, distinct);
    assert_eq!(wire([&another, &equal], used), (distinct, Ok(()), used));
    assert!(wire([&another, &equal], (used.0 - 1, used.1)).1.is_err());
}

#[test]
fn cargo_input_binding_distinguishes_a_raw_occurrence_from_equal_contents_and_descendants() {
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;
    use slug_identity_v2::CanonicalLabel;

    let leaf = |label| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(label).unwrap(),
        ))
    };
    let new =
        |direct, transitive| AnalysisDepset::new(DepsetOrder::Default, direct, transitive).unwrap();
    let values = vec![leaf("@@//:file"), leaf("@@//:other")];
    let mapped = new(values.clone(), vec![]);
    let counterfeit = new(values.clone(), vec![]);
    let projected = AnalysisDepset::new_with_occurrence(
        mapped.occurrence(),
        DepsetOrder::Default,
        values,
        vec![],
    )
    .unwrap();
    let wrap = |child| new(vec![leaf("@@//:extra")], vec![child]);
    assert_eq!(input_binding(&mapped, &mapped), Disposition::RootNode);
    assert_eq!(
        input_binding(&projected, &mapped),
        Disposition::RootOccurrence
    );
    assert_eq!(
        input_binding(&wrap(mapped.clone()), &mapped),
        Disposition::ChildNode
    );
    assert_eq!(
        input_binding(&wrap(projected), &mapped),
        Disposition::ChildOccurrence
    );
    assert_eq!(
        input_binding(&wrap(counterfeit), &mapped),
        Disposition::Missing
    );
    assert_eq!(
        input_binding(&wrap(wrap(mapped.clone())), &mapped),
        Disposition::Missing
    );
}

#[cfg(test)]
fn cargo_omission_report(
    mut samples: super::OmissionSamples,
    pending: &super::PendingActions,
) -> serde_json::Value {
    samples.note_remaining_cargo(pending);
    let mut output = String::new();
    samples.append(&mut output, std::iter::empty());
    let envelope: serde_json::Value = serde_json::from_str(&output).unwrap();
    envelope["slug_graph_omissions"].clone()
}

#[test]
fn partial_cargo_callback_keeps_the_recipe_omission() {
    use super::MAPPED_DEPSET_BLOCKER;
    use super::Omission;
    use super::OmissionSamples;
    use super::PendingActions;

    let mut samples = OmissionSamples::default();
    let mut pending = PendingActions::default();
    for (ordinal, disposition) in [
        (3, Disposition::RootNode),
        (5, Disposition::ChildOccurrence),
        (7, Disposition::InputShape),
        (9, Disposition::ChildNode),
    ] {
        assert!(samples.note_single_mapped_depset(FAMILY));
        pending.insert(ordinal);
        samples.cargo_manifest_inputs.dispositions[disposition as usize] += 1;
    }
    samples.cargo_manifest_inputs.native_only = 1;
    samples.authored_counts[MAPPED_DEPSET_BLOCKER] = 4;
    samples.authored_blocker_groups[MAPPED_DEPSET_BLOCKER] = 4;
    samples.note(Omission::SpawnRecipe, Some(11), "segment_offsets");
    for outcome in [
        CargoProofOutcome::Callback(
            Disposition::RootNode,
            #[cfg(feature = "installed-cquery-diagnostic")]
            [0; 32],
        ),
        CargoProofOutcome::Operand,
        CargoProofOutcome::Refused(
            #[cfg(feature = "installed-cquery-diagnostic")]
            [0, 5],
        ),
    ] {
        samples.account_cargo_proof(outcome);
    }
    let report = cargo_omission_report(samples, &pending);
    assert_eq!(report["samples"][0]["ordinal"], 3);
    assert_eq!(report["samples"][0]["reason"], "map_each_depset");
    assert_eq!(report["counts"]["map_each_depset"], 4);
    assert_eq!(
        report["authored_blocker_groups"]["single"][MAPPED_DEPSET_BLOCKER],
        4
    );
    assert_eq!(
        report["map_each_depset_only"],
        serde_json::json!({
            "by_family": {"CargoBuildScriptRun": 4},
            "other": 0,
            "cargo": {
                "dispositions": [0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 1],
                "native_only": 1,
                "operand_proofs": [3, 2],
            },
        })
    );
}

#[test]
fn partial_cargo_cohort_keeps_bounded_omission_census() {
    use super::MAPPED_DEPSET_BLOCKER;
    use super::Omission;
    use super::OmissionSamples;
    use super::PendingActions;
    use super::authored_args::BLOCKER_GROUPS;

    for other_families in [0, 1, 4] {
        let mut samples = OmissionSamples::default();
        let mut pending = PendingActions::default();
        for family in &["First", "Second", "Third", "Fourth"][..other_families] {
            assert!(samples.note_single_mapped_depset(family));
        }
        for ordinal in 0..126 {
            let tracked = samples.note_single_mapped_depset(FAMILY);
            assert_eq!(tracked, other_families != 4);
            if tracked {
                samples.cargo_manifest_inputs.dispositions
                    [Disposition::ChildOccurrence as usize] += 1;
            }
            pending.insert(ordinal);
        }
        let spawn_recipe = 127 + other_families;
        samples.authored_counts[MAPPED_DEPSET_BLOCKER] = spawn_recipe as u32;
        samples.authored_blocker_groups[MAPPED_DEPSET_BLOCKER] = spawn_recipe as u32 - 1;
        samples.authored_blocker_groups[BLOCKER_GROUPS - 1] = 1;
        samples.note(Omission::SpawnRecipe, Some(130), "map_each_depset");
        for _ in 0..126 {
            samples.account_cargo_proof(CargoProofOutcome::Callback(
                Disposition::ChildOccurrence,
                #[cfg(feature = "installed-cquery-diagnostic")]
                [0; 32],
            ));
        }
        let report = cargo_omission_report(samples, &pending);
        assert_eq!(report["samples"][0]["ordinal"], 0);
        assert_eq!(report["counts"]["map_each_depset"], spawn_recipe);
        assert_eq!(report["authored_blocker_groups"]["mixed"], 1);
        let census = &report["map_each_depset_only"];
        let families = census["by_family"].as_object().unwrap();
        if other_families == 4 {
            assert_eq!(census["other"], 126);
            assert_eq!(families.len(), other_families);
            assert!(!families.contains_key(FAMILY));
            assert!(census["cargo"].is_null());
        } else {
            assert_eq!(census["other"], 0);
            assert_eq!(families.len(), other_families + 1);
            assert_eq!(families[FAMILY], 126);
            assert_eq!(
                census["cargo"]["operand_proofs"],
                serde_json::json!([126, 126])
            );
        }
    }
}
