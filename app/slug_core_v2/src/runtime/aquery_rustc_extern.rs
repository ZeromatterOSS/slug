//! The pinned rules_rust direct crate mapper and its actual Spawn input role.
use std::mem::size_of;

use compact_str::CompactString;
use sha2::Digest;
use sha2::Sha256;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::CallableParameterMode;
use slug_build_api_v2::ProviderCollection;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::SpawnSpec;
use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
use slug_build_api_v2::published_value::FunctionOwnerDomain;
use slug_build_api_v2::published_value::PublishedDepset;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedParameter;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedParameterRequirement;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::closed_original_graph_with_bzl_callables;
use slug_loading_v2::function_owner::configured_callable_source_witness;
use slug_loading_v2::function_owner::write_compact_configured_bzl_owner;

use super::MAX_PATH_BYTES;
use super::Producers;
use super::rustc_contributors::CrateInputRole;
use super::rustc_contributors::InputRoleEvidence;
use super::rustc_contributors::InputRoleWriter;
use super::rustc_contributors::InputRoles;
use super::rustc_contributors::{self};
use super::rustc_mapper::CrateDirnameBinding;
use super::rustc_mapper::{self};

const CAP: usize = 4096;
const PREFIX: &str = "--extern=";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(super) enum Branch {
    Objects,
    Metadata,
}

impl Branch {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Objects => "objects",
            Self::Metadata => "metadata",
        }
    }

    fn definition(name: &str, start: u32, end: u32) -> Result<Self> {
        match (name, start, end) {
            ("_crate_to_link_flag", 117_790, 117_815) => Ok(Self::Objects),
            ("_crate_to_link_flag_metadata", 117_040, 117_074) => Ok(Self::Metadata),
            _ => Err("rustc_extern_mapper_definition"),
        }
    }
}

pub(super) struct Binding {
    pub(super) call: [usize; 2],
    pub(super) branch: Branch,
    pub(super) authority: [u8; 32],
}

const EXTERN_FORMAT: &str = "--extern={}={}";
const HASATTR_PARAMETERS: [(&str, CallableParameterMode, PublishedParameterRequirement); 2] = [
    ("a", CallableParameterMode::PositionalOnly, PublishedParameterRequirement::Required),
    ("attr", CallableParameterMode::PositionalOnly, PublishedParameterRequirement::Required),
];
const FORMAT_PARAMETERS: [(&str, CallableParameterMode, PublishedParameterRequirement); 2] = [
    ("*args", CallableParameterMode::Args, PublishedParameterRequirement::Variadic),
    ("**kwargs", CallableParameterMode::Kwargs, PublishedParameterRequirement::Variadic),
];

fn parameters(
    actual: &[PublishedParameter],
    expected: &[(&str, CallableParameterMode, PublishedParameterRequirement)],
) -> bool {
    actual.len() == expected.len()
        && actual.iter().zip(expected).all(|(actual, (name, mode, requirement))| {
            actual.name.as_str() == *name
                && actual.mode == *mode
                && actual.requirement == *requirement
                && actual.annotation.is_none()
        })
}

fn literal(reference: &PublishedValueRef, expected: &str) -> bool {
    matches!(reference.node(), PublishedNode::Leaf(leaf)
        if matches!(leaf.scalar(), Some(PublishedScalar::String(text)) if text == expected))
}

fn builtin_hasattr(reference: &PublishedValueRef) -> bool {
    matches!(reference.node(), PublishedNode::Intrinsic(native)
        if native.api.canonical() == "starlark.universe.hasattr"
            && native.api.version() == 1
            && native.receiver.is_none()
            && native.return_annotation.is_none()
            && parameters(&native.parameters, &HASATTR_PARAMETERS))
}

fn bound_extern_format(reference: &PublishedValueRef) -> bool {
    matches!(reference.node(), PublishedNode::Intrinsic(native)
        if native.api.canonical() == "starlark.string.format"
            && native.api.version() == 1
            && native.return_annotation.is_none()
            && parameters(&native.parameters, &FORMAT_PARAMETERS)
            && native.receiver.and_then(|edge| reference.arena().resolve(edge).ok())
                .is_some_and(|receiver| literal(&receiver, EXTERN_FORMAT)))
}

fn checked_mapper(callable: &PublishedValueRef, work: &mut usize) -> Result<Branch> {
    let PublishedNode::Function(function) = callable.node() else {
        return Err("rustc_extern_mapper");
    };
    let code = &function.code;
    let branch = Branch::definition(&code.name, code.definition.start, code.definition.end)?;
    let [parameter] = function.parameters.as_ref() else {
        return Err("rustc_extern_mapper_signature");
    };
    if callable.original_slot().is_none()
        || function.symbol.owner().domain() != FunctionOwnerDomain::BzlLoad
        || parameter.name != "crate"
        || parameter.mode != CallableParameterMode::PositionalOrNamed
        || parameter.requirement != PublishedParameterRequirement::Required
        || parameter.annotation.is_some()
        || function.return_annotation.is_some()
        || !function.capture_names.is_empty()
        || !callable
            .arena()
            .edges(function.captures)
            .is_ok_and(|edges| edges.is_empty())
        || code.source.data().reachable.len() > rustc_mapper::MAX_MAPPER_SOURCE_ROWS
        || !rustc_mapper::matches_pinned_source(&code.source, work)
            .map_err(|_| "rustc_extern_mapper_source_work")?
    {
        return Err("rustc_extern_mapper_authority");
    }
    let dependencies = callable.arena().edges(code.dependencies)
        .map_err(|_| "rustc_extern_mapper_dependency_range")?;
    if !code.globals.is_empty() {
        return Err("rustc_extern_mapper_globals");
    }
    // Normal BzlLoad resolves hasattr from the registered universe. The
    // compiler keeps a bound format method: the format-one lowering applies
    // only to a single positional argument, while this call supplies two.
    const DEPENDENCIES: usize = 3;
    if dependencies.len() != DEPENDENCIES {
        return Err("rustc_extern_mapper_dependency_arity");
    }
    rustc_contributors::debit(work, 1 + DEPENDENCIES + 1)
        .map_err(|_| "rustc_extern_mapper_dependency_work")?;
    let dependency = |index| {
        let edge = dependencies.get(index).ok_or("rustc_extern_mapper_dependency_range")?;
        callable.arena().resolve(edge).map_err(|_| "rustc_extern_mapper_dependency_edge")
    };
    if !builtin_hasattr(&dependency(0)?) {
        return Err("rustc_extern_mapper_hasattr");
    }
    if !literal(&dependency(1)?, "dep") {
        return Err("rustc_extern_mapper_dep_name");
    }
    if !bound_extern_format(&dependency(2)?) {
        return Err("rustc_extern_mapper_bound_format");
    }
    Ok(branch)
}

// The input retained by AddAll was validated against its whole raw graph.
// Check the operand's native and sealed relationship to the selected DepInfo.
fn operand_route(inputs: &RetainedArgsInputs, fields: [&AnalysisValue; 2]) -> Result<[u8; 3]> {
    let RetainedArgsInputs::PublishedDepset(operand) = inputs else {
        return Err("rustc_extern_operand_kind");
    };
    let raw = operand.original();
    let PublishedNode::Depset(set) = raw.node() else {
        return Err("rustc_extern_operand_kind");
    };
    if raw.original_slot().is_none() {
        return Err("rustc_extern_operand_origin");
    }
    let pairs = fields.map(|field| match (field.kind(), field.original_origin()) {
        (AnalysisValueKind::Depset(set), Some(raw)) => Some((set, raw)),
        _ => None,
    });
    let [
        Some((direct, direct_raw)),
        Some((transitive, transitive_raw)),
    ] = pairs
    else {
        return Err("rustc_extern_dep_info_fields");
    };
    let native = operand.depset();
    if raw.same_original(direct_raw) && native.shares_occurrence_with(direct) {
        return Ok([
            0,
            u8::from(native.node_identity() == direct.node_identity()),
            0,
        ]);
    }
    let slots = raw
        .arena()
        .depset_inputs(set)
        .map_err(|_| "rustc_extern_operand_route")?;
    let mut native_slots = native.successors();
    if slots.len() != 2 || native_slots.len() != 2 {
        return Err("rustc_extern_operand_route");
    }
    let mut route = [1, 0, 0];
    for (index, ((expected, expected_raw), slot)) in
        [(direct, direct_raw), (transitive, transitive_raw)]
            .into_iter()
            .zip(slots.iter())
            .enumerate()
    {
        let Some(AnalysisDepsetSuccessor::Transitive(child)) = native_slots.next() else {
            return Err("rustc_extern_operand_route");
        };
        if !slot.is_transitive()
            || !child.shares_occurrence_with(expected)
            || !raw
                .arena()
                .resolve(slot.edge())
                .is_ok_and(|value| value.same_original(expected_raw))
        {
            return Err("rustc_extern_operand_route");
        }
        route[index + 1] = u8::from(child.node_identity() == expected.node_identity());
    }
    Ok(route)
}

struct Registration<'a> {
    call: [usize; 2],
    branch: Branch,
    route: [u8; 3],
    callable: &'a PublishedValueRef,
    sealed: &'a PublishedDepset,
    raw_arity: usize,
    native_arity: usize,
    registration_location: Option<&'a str>,
}

fn registration<'a>(
    spawn: &'a SpawnSpec,
    providers: &ProviderCollection,
    dirname: &CrateDirnameBinding<'_>,
    work: &mut usize,
) -> Result<Registration<'a>> {
    let [segment, after] = dirname.call;
    let call = after
        .checked_sub(1)
        .ok_or("rustc_extern_registration_slot")?;
    let Some(RetainedCommandLineSegment::ArgsSnapshot(snapshot)) =
        spawn.command_line().segments().get(segment)
    else {
        return Err("rustc_extern_registration_slot");
    };
    let Some(RetainedArgCall::AddAll(vector)) = snapshot.recipe().calls().get(call) else {
        return Err("rustc_extern_registration_slot");
    };
    let RetainedVectorSource::Mapped {
        inputs,
        mapper,
        registration_location,
    } = vector.source()
    else {
        return Err("rustc_extern_registration_slot");
    };
    let options = vector.options();
    if !options.uniquify
        || !options.omit_if_empty
        || !options.expand_directories
        || options.arg_name.is_some()
        || options.format_each.is_some()
        || options.before_each.is_some()
        || options.join_with.is_some()
        || options.format_joined.is_some()
        || options.terminate_with.is_some()
    {
        return Err("rustc_extern_registration_options");
    }
    let fields = rustc_mapper::pinned_dep_crates(providers, work)
        .map_err(|_| "rustc_extern_dep_info_fields")?;
    let route = operand_route(inputs, fields)?;
    let RetainedArgsInputs::PublishedDepset(operand) = inputs else {
        return Err("rustc_extern_operand_kind");
    };
    let PublishedNode::Depset(sealed) = operand.original().node() else {
        return Err("rustc_extern_operand_kind");
    };
    let raw_arity = operand
        .original()
        .arena()
        .depset_inputs(sealed)
        .map_err(|_| "rustc_extern_operand_route")?
        .len();
    let callable = mapper.published_callable();
    let branch = checked_mapper(callable, work)?;
    Ok(Registration {
        call: [segment, call],
        branch,
        route,
        callable,
        sealed,
        raw_arity,
        native_arity: operand.depset().successors().len(),
        registration_location: registration_location.as_deref(),
    })
}

// The ordered family comparison only observes this render. Require the
// original direct_crates operand and leave the two-set force-all route open.
pub(super) fn bind_direct(
    spawn: &SpawnSpec,
    providers: &ProviderCollection,
    dirname: &CrateDirnameBinding<'_>,
    work: &mut usize,
) -> Result<([usize; 2], Branch)> {
    // Prepay the preceding call and the two retained operand checks.
    rustc_contributors::debit(work, 1 + 2)?;
    let bound = registration(spawn, providers, dirname, work)?;
    if bound.route[0] != 0 {
        return Err("rustc_extern_operand_route");
    }
    if bound.registration_location.is_some_and(|text| text.len() > MAX_PATH_BYTES) {
        return Err("rustc_extern_registration_limit");
    }
    Ok((bound.call, bound.branch))
}

pub(super) fn bind(
    spawn: &SpawnSpec,
    providers: &ProviderCollection,
    dirname: &CrateDirnameBinding<'_>,
) -> Result<Binding> {
    let mut work = 65_536;
    let Registration {
        call: [segment, call],
        branch,
        route,
        callable,
        sealed,
        raw_arity,
        native_arity,
        registration_location,
    } = registration(spawn, providers, dirname, &mut work)?;
    let after = dirname.call[1];
    let mut budget = WitnessBudget::new(work, 16 << 20);
    let graph = closed_original_graph_with_bzl_callables(
        &[callable],
        &mut budget,
        32,
        64 << 10,
        |owner, budget| {
            let mut wire = WitnessWriter::new(budget, b"slug-rustc-extern-bzl-owner-bound-source-v2")?;
            write_compact_configured_bzl_owner(&mut wire, owner)?;
            Ok(wire.finish())
        },
        configured_callable_source_witness,
    )
    .map_err(|error| match error {
        WitnessError::Limit => "rustc_extern_callable_limit",
        _ => "rustc_extern_callable_graph",
    })?;
    let authority = (|| {
        let mut wire = WitnessWriter::new(&mut budget, b"slug-rustc-extern-registration-v1")?;
        wire.count(segment)?;
        wire.count(call)?;
        wire.count(after)?;
        wire.tag(branch as u8)?;
        wire.bytes(&route)?;
        wire.text(sealed.order.as_str())?;
        wire.text(sealed.element_type.as_str())?;
        wire.count(sealed.depth)?;
        wire.count(raw_arity)?;
        wire.count(native_arity)?;
        wire.bytes(&graph)?;
        wire.tag(u8::from(registration_location.is_some()))?;
        if let Some(registration) = registration_location {
            if registration.len() > MAX_PATH_BYTES {
                return Err(WitnessError::Limit);
            }
            wire.text(registration)?;
        }
        Ok(wire.finish())
    })()
    .map_err(|_| "rustc_extern_registration_limit")?;
    Ok(Binding {
        call: [segment, call],
        branch,
        authority,
    })
}

struct CrateMember<'a> {
    info: &'a ProviderOccurrence,
    name: &'a str,
    alias: bool,
}

fn member(value: &AnalysisValue) -> Result<CrateMember<'_>> {
    let AnalysisValueKind::Provider(provider) = value.kind() else {
        return Err("rustc_extern_provider_kind");
    };
    let alias = provider.identity().user_id().is_some_and(|id| {
        id.source_label() == "@@rules_rust+//rust/private:rustc.bzl"
            && id.exported_name() == "AliasableDepInfo"
    });
    let selected = if alias {
        let raw = provider
            .original_origin()
            .ok_or("rustc_extern_alias_origin")?;
        let PublishedNode::Provider(row) = raw.node() else {
            return Err("rustc_extern_alias_origin");
        };
        if raw.original_slot().is_none()
            || row.identity.as_ref() != provider.identity()
            || !row.has_schema
            || row.files_to_run.is_some()
            || !row
                .names
                .iter()
                .map(|name| name.as_str())
                .eq(["dep", "name"])
        {
            return Err("rustc_extern_alias_origin");
        }
        let selected = provider.field("dep").ok_or("rustc_extern_alias_dep")?;
        let original = selected.original_origin().ok_or("rustc_extern_alias_dep")?;
        let edge = raw
            .arena()
            .edges(row.values)
            .ok()
            .and_then(|edges| edges.get(0))
            .ok_or("rustc_extern_alias_dep")?;
        if !raw
            .arena()
            .resolve(edge)
            .is_ok_and(|child| child.same_original(original))
        {
            return Err("rustc_extern_alias_dep");
        }
        selected
    } else {
        value
    };
    let info = rustc_contributors::crate_info(selected).ok_or("rustc_extern_crate_info")?;
    let Some(AnalysisValueKind::String(name)) = provider.field("name").map(|value| value.kind())
    else {
        return Err("rustc_extern_crate_name");
    };
    Ok(CrateMember { info, name, alias })
}

fn select_metadata(branch: Branch, crate_info: &ProviderOccurrence) -> Result<bool> {
    if branch == Branch::Objects {
        return Ok(false);
    }
    match crate_info.field("metadata").map(|value| value.kind()) {
        Some(AnalysisValueKind::None) => Ok(false),
        Some(AnalysisValueKind::Artifact(_)) => match crate_info
            .field("metadata_supports_pipelining")
            .map(|value| value.kind())
        {
            Some(AnalysisValueKind::Boolean(value)) => Ok(value),
            _ => Err("rustc_extern_metadata_pipelining"),
        },
        _ => Err("rustc_extern_metadata_type"),
    }
}

// The alias and path already have independent typed bounds. Check the
// separator at that exact byte boundary. Only the alias forbids '='.
pub(super) fn matches_direct(word: &str, name: &str, path: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PATH_BYTES
        && path.len() <= MAX_PATH_BYTES
        && word
            .strip_prefix(PREFIX)
            .and_then(|rest| rest.strip_prefix(name))
            .and_then(|rest| rest.strip_prefix('='))
            == Some(path)
        && !name
            .bytes()
            .any(|byte| matches!(byte, b'=' | 0 | b'\r' | b'\n'))
}

fn exact_word(word: &str, name: &str, path: &str) -> bool {
    // The mapper checks the File bytes once. The later render compares
    // against this same immutable path, including any embedded '='.
    matches_direct(word, name, path) && !path.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
}

fn exact_wide_word(word: &str, name: &str, path: &str) -> bool {
    matches_direct(word, name, path)
        && ![0, b'\r', b'\n']
            .iter()
            .any(|b| path.as_bytes().contains(b))
}

// The caller checks the complete pre-uniquification batch and binds every
// returned File to the directory mapper, producer and declared Spawn input.
pub(super) fn direct_file<'a>(
    branch: Branch,
    input: &'a AnalysisValue,
    word: &str,
    wide: bool,
    work: &mut usize,
) -> Result<(&'a AnalysisArtifact, &'a str)> {
    if word.len() > PREFIX.len() + MAX_PATH_BYTES + 1 + MAX_PATH_BYTES {
        return Err("rustc_extern_word_bound");
    }
    let comparison = if wide {
        word.len().div_ceil(64)
    } else {
        word.len()
    };
    rustc_contributors::debit(work, 1 + comparison)?;
    let member = member(input)?;
    let Some(AnalysisValueKind::Artifact(file)) = member.info.field("output").map(|v| v.kind())
    else {
        return Err("rustc_extern_crate_output");
    };
    let AnalysisArtifact::Derived { output, .. } = file else {
        return Err("rustc_extern_crate_output");
    };
    if output.kind() != ActionOutputKind::File || output.path().len() > MAX_PATH_BYTES {
        return Err("rustc_extern_crate_output_path");
    }
    let path = output.path();
    // Wide batches pay for the exact word slices up front. Retain the
    // alias byte scan and charge three independent byte-slice searches.
    let validation = if wide {
        member.name.len() + 3 * path.len().div_ceil(64)
    } else {
        path.len()
    };
    rustc_contributors::debit(work, 1 + validation)?;
    if select_metadata(branch, member.info)? {
        return Err("rustc_extern_single_metadata");
    }
    let exact = if wide {
        exact_wide_word(word, member.name, path)
    } else {
        exact_word(word, member.name, path)
    };
    if !exact {
        return Err("rustc_extern_rendered_member");
    }
    Ok((file, member.name))
}

pub(super) struct Projection {
    providers: [u8; 32],
    pub(super) roles: InputRoleEvidence,
    words: usize,
    bytes: usize,
    digest: [u8; 32],
}

impl Projection {
    pub(super) fn check(&self, words: usize, bytes: usize, digest: [u8; 32]) -> Result<[u8; 32]> {
        if (words, bytes, digest) != (self.words, self.bytes, self.digest) {
            return Err("rustc_extern_parameter_range_mismatch");
        }
        Ok(self.providers)
    }
}

pub(super) fn observe(
    branch: Branch,
    inputs: &[AnalysisValue],
    words: &[CompactString],
    producers: &Producers<'_>,
    declared: &mut InputRoles,
) -> Result<Projection> {
    if inputs.is_empty() || inputs.len() > CAP || inputs.len() != words.len() {
        return Err("rustc_extern_batch_shape");
    }
    if size_of::<(&str, u16)>() * inputs.len() > 64 << 10 {
        return Err("rustc_extern_scratch");
    }
    let mut groups = Vec::new();
    groups
        .try_reserve_exact(inputs.len())
        .map_err(|_| "rustc_extern_scratch")?;
    if groups.capacity() != inputs.len() {
        return Err("rustc_extern_scratch");
    }
    let mut work = 2_000_000;
    let mut proof = Sha256::new();
    proof.update(b"slug-rustc-extern-selected-provider-v1\0");
    proof.update([branch as u8]);
    proof.update((inputs.len() as u16).to_be_bytes());
    let mut role_wire = InputRoleWriter::new();
    let mut emitted = Sha256::new();
    let mut bytes = 0usize;
    for (input, word) in inputs.iter().zip(words) {
        rustc_contributors::debit(&mut work, 1 + word.len())?;
        let member = member(input)?;
        let Some(AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output })) =
            member.info.field("output").map(|value| value.kind())
        else {
            return Err("rustc_extern_crate_output");
        };
        if output.path().len() > MAX_PATH_BYTES {
            return Err("rustc_extern_crate_output_path");
        }
        rustc_contributors::debit(&mut work, 1 + output.path().len())?;
        let producer = producers
            .get(&(owner.clone(), output))
            .ok_or("rustc_extern_crate_producer")?;
        if output.kind() != ActionOutputKind::File
            || !producer
                .declaration
                .spawn_spec()
                .is_some_and(|spawn| spawn.mnemonic() == "Rustc")
        {
            return Err("rustc_extern_crate_producer");
        }
        let object = rustc_contributors::output_coordinate(producer, output)?;
        let (path, selected, role) = if select_metadata(branch, member.info)? {
            rustc_contributors::cache_metadata_input(
                member.info,
                owner,
                object,
                producers,
                declared,
                &mut work,
            )?
        } else {
            declared.require(object)?;
            (output.path(), object, CrateInputRole::Output)
        };
        if !exact_word(word, member.name, path) {
            return Err("rustc_extern_rendered_member");
        }
        let (group, fresh) = rustc_contributors::ordered_word_group(&mut groups, word, &mut work)?;
        if fresh {
            bytes = bytes
                .checked_add(word.len() + 1)
                .filter(|&n| n <= 1 << 20)
                .ok_or("rustc_extern_word_bound")?;
            emitted.update(word.as_bytes());
            emitted.update(b"\n");
        }
        proof.update([u8::from(member.alias)]);
        proof.update((member.name.len() as u16).to_be_bytes());
        proof.update(member.name.as_bytes());
        proof.update(group.to_be_bytes());
        role_wire.record(object, selected, role);
    }
    Ok(Projection {
        providers: proof.finalize().into(),
        roles: role_wire.finish(),
        words: groups.len(),
        bytes,
        digest: emitted.finalize().into(),
    })
}

#[test]
fn extern_pinned_definitions_compile_exact_bound_format_dependency() {
    use starlark::environment::{Globals, Module};
    use starlark::eval::{
        DefDependency, Evaluator, InspectionBudget, ParameterRequirement, ParameterStyle,
        inspect_def, inspect_native_bound_method,
    };
    use starlark::syntax::{AstModule, Dialect};

    const SOURCE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../slug_analysis_v2/tests/fixtures/rustc-map-each/rules_rust/rust/private/rustc.bzl"
    ));
    for (name, next, branch) in [
        ("_crate_to_link_flag_metadata", "_crate_to_link_flag", Branch::Metadata),
        ("_crate_to_link_flag", "_get_crate_dirname", Branch::Objects),
    ] {
        let start = SOURCE.find(&format!("def {name}(")).unwrap();
        let end = start + SOURCE[start..].find(&format!("\ndef {next}(")).unwrap();
        let parameters_end = start + SOURCE[start..end].find(')').unwrap();
        assert_eq!(
            Branch::definition(name, (start + 4) as u32, parameters_end as u32),
            Ok(branch),
        );
        let module = Module::new();
        Evaluator::new(&module)
            .eval_module(
                AstModule::parse(
                    "rust/private/rustc.bzl",
                    format!("{}\nprobe = {name}\n", &SOURCE[start..end]),
                    &Dialect::Bazel,
                )
                .unwrap(),
                &Globals::standard(),
            )
            .unwrap();
        let function = inspect_def(module.get("probe").unwrap(), Some(&module)).unwrap();
        let mut dependencies = Vec::new();
        function.code().visit_dependencies(
            &mut InspectionBudget { remaining_nodes: 512, maximum_depth: 24 },
            &mut |dependency| {
                match dependency {
                    DefDependency::Source(_) => {}
                    DefDependency::NativeFunction(native) => {
                        assert_eq!(native.name(), "hasattr");
                        assert_eq!(native.parameters().len(), 2);
                        for (parameter, name) in native.parameters().zip(["a", "attr"]) {
                            assert_eq!(parameter.name, name);
                            assert!(matches!(parameter.style, ParameterStyle::PositionalOnly));
                            assert!(matches!(parameter.requirement, ParameterRequirement::Required));
                            assert!(parameter.annotation.is_none());
                        }
                        dependencies.push("hasattr");
                    }
                    DefDependency::Constant(value) if value.unpack_str() == Some("dep") => {
                        dependencies.push("dep");
                    }
                    DefDependency::Constant(value) => {
                        let format = inspect_native_bound_method(value).expect("bound native format");
                        assert!(format.matches_receiver_wrapper());
                        assert_eq!(format.name(), "format");
                        assert_eq!(format.receiver().unpack_str(), Some(EXTERN_FORMAT));
                        let mut parameters = format.parameters();
                        let args = parameters.next().unwrap();
                        let kwargs = parameters.next().unwrap();
                        assert!(parameters.next().is_none());
                        assert_eq!(args.name, "*args");
                        assert_eq!(kwargs.name, "**kwargs");
                        assert!(matches!(args.style, ParameterStyle::Args));
                        assert!(matches!(kwargs.style, ParameterStyle::Kwargs));
                        for parameter in [args, kwargs] {
                            assert!(matches!(parameter.requirement, ParameterRequirement::Variadic));
                            assert!(parameter.annotation.is_none());
                        }
                        dependencies.push("format");
                    }
                    _ => panic!("unexpected pinned extern dependency"),
                }
                Ok(())
            },
        ).unwrap();
        assert_eq!(dependencies, ["hasattr", "dep", "format"]);
    }
}

#[test]
fn extern_words_require_exact_name_path_and_first_occurrence_order() {
    assert_eq!(
        Branch::definition("_crate_to_link_flag_metadata", 117_040, 117_074),
        Ok(Branch::Metadata)
    );
    assert!(Branch::definition("_crate_to_link_flag_metadata", 117_790, 117_815).is_err());
    let a = "--extern=alias=bazel-out/k/bin/liba.rmeta";
    let b = "--extern=other=bazel-out/k/bin/liba.rmeta";
    assert!(exact_word(a, "alias", "bazel-out/k/bin/liba.rmeta"));
    assert!(exact_wide_word(a, "alias", "bazel-out/k/bin/liba.rmeta"));
    assert!(!exact_wide_word(a, "alias", "bazel-out/k/bin/liba.rlib"));
    assert!(!exact_wide_word("--extern=λ=bin/a=b", "λ=bin/a", "b"));
    assert!(!exact_word(a, "other", "bazel-out/k/bin/liba.rmeta"));
    assert!(!exact_word(a, "alias", "bazel-out/k/bin/liba.rlib"));
    assert!(!exact_word(a, "alias", "bazel-out/foreign/bin/liba.rmeta"));
    assert!(exact_word("--extern=λ=bin/a=b", "λ", "bin/a=b"));
    assert!(!exact_word("--extern=λ=bin/a=b", "λ=bin/a", "b"));
    assert!(!exact_word("--extern==bin/lib", "", "bin/lib"));
    assert!(!exact_word("--extern=alias_more=x", "alias", "more=x"));
    for bad in ['\0', '\r', '\n'] {
        assert!(!exact_wide_word(
            &format!("--extern=a=p{bad}"),
            "a",
            &format!("p{bad}")
        ));
        assert!(!exact_word(
            &format!("--extern=a{bad}=p"),
            &format!("a{bad}"),
            "p"
        ));
        assert!(!exact_word(
            &format!("--extern=a=p{bad}"),
            "a",
            &format!("p{bad}")
        ));
    }
    let long = "x".repeat(MAX_PATH_BYTES + 1);
    assert!(!exact_word(&format!("--extern={long}=p"), &long, "p"));
    assert!(!exact_word(&format!("--extern=a={long}"), "a", &long));
    let mut groups = Vec::with_capacity(3);
    let mut work = 1024;
    assert_eq!(
        rustc_contributors::ordered_word_group(&mut groups, b, &mut work),
        Ok((0, true))
    );
    assert_eq!(
        rustc_contributors::ordered_word_group(&mut groups, a, &mut work),
        Ok((1, true))
    );
    assert_eq!(
        rustc_contributors::ordered_word_group(&mut groups, b, &mut work),
        Ok((0, false))
    );
}

#[test]
fn extern_metadata_choice_uses_the_pinned_provider_field_branch() {
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderIdentity;
    use slug_identity_v2::CanonicalLabel;

    let id = ProviderIdentity::user(
        ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "CrateInfo").unwrap(),
    );
    let metadata = AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//pkg:control").unwrap(),
    ));
    let provider = |metadata, pipelining| {
        ProviderOccurrence::new(
            id.clone(),
            [
                ("metadata", metadata),
                ("metadata_supports_pipelining", pipelining),
            ],
        )
    };
    let enabled = provider(metadata.clone(), AnalysisValue::boolean(true));
    let disabled = provider(metadata.clone(), AnalysisValue::boolean(false));
    let none = provider(AnalysisValue::none(), AnalysisValue::boolean(true));
    let malformed = provider(metadata, AnalysisValue::string("True"));
    assert_eq!(select_metadata(Branch::Objects, &enabled), Ok(false));
    assert_eq!(select_metadata(Branch::Metadata, &enabled), Ok(true));
    assert_eq!(select_metadata(Branch::Metadata, &disabled), Ok(false));
    assert_eq!(select_metadata(Branch::Metadata, &none), Ok(false));
    assert_eq!(
        select_metadata(Branch::Metadata, &malformed),
        Err("rustc_extern_metadata_pipelining")
    );
}
