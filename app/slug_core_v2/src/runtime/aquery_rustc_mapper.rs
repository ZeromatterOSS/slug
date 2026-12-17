//! Exact source and closed callable metadata for pinned rules_rust File mappers.
//! Qualification checks callable metadata independently of operand and argv proofs.

use std::path::Path;
use std::sync::Arc;
use std::sync::LazyLock;

use slug_analysis_v2::ConfiguredAction;
use slug_analysis_v2::ConfiguredNodeKind;
use slug_build_api_v2::AnalysisNumber;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::CallableModuleIdentity;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::CallableDefinitionSpan;
use slug_build_api_v2::CallableParameterMode;
use slug_build_api_v2::CallableSourceAuthority;
use slug_build_api_v2::ProviderCollection;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::SpawnSpec;
use slug_build_api_v2::published_value::FunctionOwnerDomain;
use slug_build_api_v2::published_value::PublishedEdgeRange;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedParameterRequirement;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedValueArena;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_identity_v2::CanonicalLabel;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptWriter;

use super::BuildCommandEvaluation;
use super::rust_dirname_owner::selected_bootstrap_rustc;

// rules_rust 0.73.0 archive 2d0c8b967b619d5717be8210f52a24c5aa624e3229a38dc4071712db1dd522f2.
const SOURCE_SHA256: [u8; 32] = [
    0xa7, 0x71, 0x25, 0x08, 0xf5, 0x0e, 0x59, 0x52, 0xf3, 0xf5, 0x1e, 0x33, 0xc9, 0x8a, 0xcb, 0xe8,
    0xba, 0x39, 0x55, 0x4e, 0x9c, 0x6f, 0x6e, 0xdc, 0x26, 0xf1, 0x68, 0x20, 0xd7, 0xc2, 0xa9, 0xe4,
];
const SOURCE_MEMBER: &str = "rust/private/rustc.bzl";
static SOURCE_LABEL: LazyLock<CanonicalLabel> =
    LazyLock::new(|| CanonicalLabel::parse("@@rules_rust+//rust/private:rustc.bzl").unwrap());
pub(super) const MAX_MAPPER_SOURCE_ROWS: usize = 256;

fn pinned_rustc_module(module: &CallableModuleIdentity) -> bool {
    module.label == *SOURCE_LABEL
        && module
            .source
            .archive_coordinate()
            .is_some_and(|(repo, path)| {
                repo == SOURCE_LABEL.package().repo()
                    && path.as_os_str() == Path::new(SOURCE_MEMBER).as_os_str()
            })
}

pub(super) fn pinned_rustc_source(authority: &CallableSourceAuthority) -> bool {
    let data = authority.data();
    pinned_rustc_module(&data.root)
        && data
            .reachable
            .iter()
            .any(|row| row.source_digest == SOURCE_SHA256 && row.identity == data.root)
}

fn debit(work: &mut usize, required: usize) -> Result<(), GraphReceiptError> {
    *work = work
        .checked_sub(required)
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
    Ok(())
}

pub(super) fn matches_pinned_source(
    authority: &CallableSourceAuthority,
    work: &mut usize,
) -> Result<bool, GraphReceiptError> {
    let data = authority.data();
    if !pinned_rustc_module(&data.root) {
        return Ok(false);
    }
    let root_mapping = &data.root.repository_mapping;
    for row in &*data.reachable {
        debit(work, 1)?;
        let mapping = &row.identity.repository_mapping;
        if row.source_digest != SOURCE_SHA256
            || !pinned_rustc_module(&row.identity)
            || root_mapping.len() != mapping.len()
        {
            continue;
        }
        if Arc::ptr_eq(root_mapping, mapping) {
            return Ok(true);
        }
        // Both sides already have the exact archive coordinate. Compare any
        // independently allocated repository mapping without an unpaid deep Eq.
        let mut matched = true;
        for ((apparent, canonical), other) in root_mapping.iter().zip(mapping.iter()) {
            debit(work, 1 + apparent.as_str().len() + canonical.as_str().len())?;
            if (apparent, canonical) != (&other.0, &other.1) {
                matched = false;
                break;
            }
        }
        if matched {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime) fn pinned_crate_dirname_mapper(root: &PublishedValueRef) -> Option<bool> {
    let mut work = usize::MAX;
    check_crate_dirname_mapper(root, &mut work).ok().flatten()
}

fn check_crate_dirname_mapper(
    root: &PublishedValueRef,
    work: &mut usize,
) -> Result<Option<bool>, GraphReceiptError> {
    let PublishedNode::Function(function) = root.node() else {
        return Ok(None);
    };
    let code = &function.code;
    if code.name != "_get_crate_dirname"
        || (code.definition.start, code.definition.end) != (118_379, 118_403)
        || code.source.data().reachable.len() > MAX_MAPPER_SOURCE_ROWS
        || !matches_pinned_source(&code.source, work)?
    {
        return Ok(None);
    }
    // Preserve the source-only inventory even when the closed-body guard fails.
    let [parameter] = function.parameters.as_ref() else {
        return Ok(Some(false));
    };
    let arena = root.arena();
    Ok(Some(
        root.original_slot().is_some()
            && function.symbol.owner().domain() == FunctionOwnerDomain::BzlLoad
            && parameter.name == "crate"
            && parameter.mode == CallableParameterMode::PositionalOrNamed
            && parameter.requirement == PublishedParameterRequirement::Required
            && parameter.annotation.is_none()
            && function.return_annotation.is_none()
            && function.capture_names.is_empty()
            && arena
                .edges(function.captures)
                .is_ok_and(|edges| edges.is_empty())
            && code.globals.is_empty()
            && arena
                .edges(code.dependencies)
                .is_ok_and(|edges| edges.is_empty()),
    ))
}

const CRATE_DIRNAME_SUPPLEMENT: u16 = 7;
const CRATE_DIRNAME_BINDING: GraphReceiptError =
    GraphReceiptError::Unsupported("Rustc crate dirname binding");
const MAX_RECIPE_ROWS: usize = 4096;

struct CrateDirnameOperand<'a> {
    original: &'a PublishedValueRef,
    same_native_node: bool,
}

pub(in crate::runtime) struct CrateDirnameBinding<'a> {
    pub(in crate::runtime) call: [usize; 2],
    registration: Option<&'a str>,
    operand: CrateDirnameOperand<'a>,
}

fn bind_crate_dirname_operand<'a>(
    inputs: &'a RetainedArgsInputs,
    provider: &AnalysisValue,
) -> Option<CrateDirnameOperand<'a>> {
    let (RetainedArgsInputs::PublishedDepset(operand), AnalysisValueKind::Depset(projected)) =
        (inputs, provider.kind())
    else {
        return None;
    };
    let original = operand.original();
    if !matches!(original.node(), PublishedNode::Depset(_))
        || !operand.depset().shares_occurrence_with(projected)
        || !original.same_original(provider.original_origin()?)
    {
        return None;
    }
    Some(CrateDirnameOperand {
        original,
        same_native_node: operand.depset().node_identity() == projected.node_identity(),
    })
}

pub(super) fn pinned_dep_crates<'a>(
    providers: &'a ProviderCollection,
    work: &mut usize,
) -> Result<[&'a AnalysisValue; 2], GraphReceiptError> {
    if providers.len() > 64 {
        return Err(CRATE_DIRNAME_BINDING);
    }
    debit(work, providers.len())?;
    let mut dep_infos = providers.occurrences().filter(|provider| {
        provider.identity().user_id().is_some_and(|id| {
            id.source_label() == "@@rules_rust+//rust/private:providers.bzl"
                && id.exported_name() == "DepInfo"
        })
    });
    let provider = dep_infos.next().ok_or(CRATE_DIRNAME_BINDING)?;
    if dep_infos.next().is_some() {
        return Err(CRATE_DIRNAME_BINDING);
    }
    debit(work, provider.fields().len())?;
    let mut direct = None;
    let mut transitive = None;
    for (name, value) in provider.fields() {
        match name.as_str() {
            "direct_crates" => direct = Some(value),
            "transitive_crates" => transitive = Some(value),
            _ => {}
        }
    }
    Ok([direct.ok_or(CRATE_DIRNAME_BINDING)?, transitive.ok_or(CRATE_DIRNAME_BINDING)?])
}

pub(in crate::runtime) fn bind_crate_dirname<'a>(
    spawn: &'a SpawnSpec,
    providers: &ProviderCollection,
    work: &mut usize,
) -> Result<CrateDirnameBinding<'a>, GraphReceiptError> {
    let [_, transitive] = pinned_dep_crates(providers, work)?;
    let segments = spawn.command_line().segments();
    let mut recipe_rows = MAX_RECIPE_ROWS;
    debit(&mut recipe_rows, segments.len())?;
    debit(work, segments.len())?;
    let mut bound = None;
    for (segment, part) in segments.iter().enumerate() {
        let RetainedCommandLineSegment::ArgsSnapshot(snapshot) = part else {
            continue;
        };
        let calls = snapshot.recipe().calls();
        debit(&mut recipe_rows, calls.len())?;
        debit(work, calls.len())?;
        for (call, arg) in calls.iter().enumerate() {
            let vector = match arg {
                RetainedArgCall::AddAll(vector) | RetainedArgCall::AddJoined(vector) => vector,
                RetainedArgCall::Scalar(_) => continue,
            };
            let RetainedVectorSource::Mapped {
                inputs,
                mapper,
                registration_location,
            } = vector.source()
            else {
                continue;
            };
            let callable = mapper.published_callable();
            if !matches!(callable.node(), PublishedNode::Function(function)
                if function.code.name == "_get_crate_dirname")
            {
                continue;
            }
            let options = vector.options();
            if bound.is_some()
                || !matches!(arg, RetainedArgCall::AddAll(_))
                || !options.uniquify
                || options.format_each.as_deref() != Some("-Ldependency=%s")
                || !options.omit_if_empty
                || !options.expand_directories
                || options.arg_name.is_some()
                || options.before_each.is_some()
                || options.join_with.is_some()
                || options.format_joined.is_some()
                || options.terminate_with.is_some()
                || check_crate_dirname_mapper(callable, work)? != Some(true)
            {
                return Err(CRATE_DIRNAME_BINDING);
            }
            bound = Some(CrateDirnameBinding {
                call: [segment, call],
                registration: registration_location.as_deref(),
                operand: bind_crate_dirname_operand(inputs, transitive)
                    .ok_or(CRATE_DIRNAME_BINDING)?,
            });
        }
    }
    bound.ok_or(CRATE_DIRNAME_BINDING)
}

impl CrateDirnameBinding<'_> {
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime) fn cache_authority(
        &self,
        spawn: &SpawnSpec,
    ) -> Result<[u8; 32], &'static str> {
        use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
        use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
        use slug_loading_v2::function_owner::BzlWitnessBudget;
        use slug_loading_v2::function_owner::portable_bzl_owner_witness;
        use slug_loading_v2::function_owner::portable_bzl_source_witness;

        let [segment, call] = self.call;
        let Some(RetainedCommandLineSegment::ArgsSnapshot(snapshot)) =
            spawn.command_line().segments().get(segment)
        else {
            return Err("rustc_cache_registration_slot");
        };
        let Some(RetainedArgCall::AddAll(vector)) = snapshot.recipe().calls().get(call) else {
            return Err("rustc_cache_registration_slot");
        };
        let RetainedVectorSource::Mapped {
            mapper,
            registration_location,
            inputs,
        } = vector.source()
        else {
            return Err("rustc_cache_registration_slot");
        };
        let RetainedArgsInputs::PublishedDepset(operand) = inputs else {
            return Err("rustc_cache_registration_slot");
        };
        if self
            .registration
            .is_some_and(|location| location.len() > 4096)
            || registration_location.as_deref() != self.registration
            || !operand.original().same_original(self.operand.original)
        {
            return Err("rustc_cache_registration_slot");
        }
        let PublishedNode::Function(function) = mapper.published_callable().node() else {
            return Err("rustc_cache_mapper");
        };
        let mut owner_budget = BzlWitnessBudget::new(65_536, 16 << 20);
        let owner = portable_bzl_owner_witness(function.symbol.owner(), &mut owner_budget)
            .map_err(|_| "rustc_cache_mapper_owner")?;
        let source = portable_bzl_source_witness(&function.code.source, &mut owner_budget)
            .map_err(|_| "rustc_cache_mapper_source")?;
        drop(owner_budget);
        let wire = (|| {
            let mut budget = WitnessBudget::new(8, 4096);
            let mut wire =
                WitnessWriter::new(&mut budget, b"slug-rustc-cache-dirname-registration-v1")?;
            wire.bytes(&owner)?;
            wire.bytes(&source)?;
            wire.tag(u8::from(self.registration.is_some()))?;
            if let Some(location) = self.registration {
                wire.text(location)?;
            }
            Ok::<_, slug_build_api_v2::analysis_value::owner_witness::WitnessError>(wire.finish())
        })();
        wire.map_err(|_| "rustc_cache_registration_limit")
    }

    fn write(
        &self,
        row: &mut GraphReceiptRecord<'_>,
        action: u32,
    ) -> Result<(), GraphReceiptError> {
        if self.operand.original.original_slot().is_none() {
            return Err(CRATE_DIRNAME_BINDING);
        }
        // Tag 7 denotes only the exact pinned _get_crate_dirname binding to
        // the requested owner's DepInfo.transitive_crates field. The predecessor
        // authored row owns options, and the declaration section owns action identity.
        row.field(1, |value| value.u32(action))?;
        row.field(2, |value| {
            value.bytes_parts([
                &(self.call[0] as u32).to_be_bytes(),
                &(self.call[1] as u32).to_be_bytes(),
            ])
        })?;
        row.field(3, |value| match self.registration {
            Some(location) => value.present(|value| value.text(location)),
            None => value.absent(),
        })?;
        row.field(4, |value| value.boolean(self.operand.same_native_node))
    }
}

pub(super) fn try_write_selected_crate_dirname_binding(
    evaluation: &BuildCommandEvaluation,
    action: &ConfiguredAction,
    ordinal: u32,
    authored: &mut GraphReceiptWriter,
    remaining: &mut (usize, usize),
) -> Result<bool, GraphReceiptError> {
    if remaining.0 == 0 || remaining.1 == 0 {
        return Ok(false);
    }
    let binding = (|| {
        debit(&mut remaining.0, 1)?;
        let requested = evaluation
            .sole_requested_analysis()
            .map_err(|_| CRATE_DIRNAME_BINDING)?;
        let spawn = action.spawn_spec().ok_or(CRATE_DIRNAME_BINDING)?;
        if requested.kind() != &ConfiguredNodeKind::Rule
            || !selected_bootstrap_rustc(action.context().owner(), spawn)
        {
            return Err(CRATE_DIRNAME_BINDING);
        }
        let actions = requested.actions();
        debit(&mut remaining.0, actions.len())?;
        if !actions
            .iter()
            .any(|candidate| std::ptr::eq(candidate, action))
        {
            return Err(CRATE_DIRNAME_BINDING);
        }
        bind_crate_dirname(spawn, requested.providers(), &mut remaining.0)
    })();
    let Ok(binding) = binding else {
        return Ok(false);
    };
    // The optional frame retains no state on refusal and pays actual usage.
    Ok(authored.try_supplement_within(CRATE_DIRNAME_SUPPLEMENT, remaining, |row| {
        binding.write(row, ordinal)
    })?.is_ok())
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(in crate::runtime) enum PinnedFileMapper {
    Dirname,
    OutDir,
    BinDir,
}

impl PinnedFileMapper {
    fn definition(name: &str, definition: CallableDefinitionSpan) -> Option<Self> {
        // DefP::signature_span excludes the closing parenthesis.
        let (mapper, start, end) = match name {
            "_get_dirname" => (Self::Dirname, 133_750, 133_767),
            "_get_out_dir_path" => (Self::OutDir, 132_755, 132_777),
            "_args_map_bin_dir" => (Self::BinDir, 39_857, 39_879),
            _ => return None,
        };
        (definition.start == start && definition.end == end).then_some(mapper)
    }
}

pub(in crate::runtime) fn pinned_file_mapper(root: &PublishedValueRef) -> Option<PinnedFileMapper> {
    let PublishedNode::Function(function) = root.node() else {
        return None;
    };
    let code = &function.code;
    let mapper = PinnedFileMapper::definition(&code.name, code.definition)?;
    let [parameter] = function.parameters.as_ref() else {
        return None;
    };
    let arena = root.arena();
    if root.original_slot().is_none()
        || function.symbol.owner().domain() != FunctionOwnerDomain::BzlLoad
        || parameter.name != "file"
        || parameter.mode != CallableParameterMode::PositionalOrNamed
        || parameter.requirement != PublishedParameterRequirement::Required
        || parameter.annotation.is_some()
        || function.return_annotation.is_some()
        || !function.capture_names.is_empty()
        || !arena.edges(function.captures).ok()?.is_empty()
        // Compiled globals are this function's effective references. Source
        // authority also carries unrelated load and module-environment rows.
        || !code.globals.is_empty()
        || code.source.data().reachable.len() > MAX_MAPPER_SOURCE_ROWS
        || !pinned_rustc_source(&code.source)
    {
        return None;
    }
    check_dependencies(mapper, arena, code.dependencies).then_some(mapper)
}

fn check_dependencies(
    mapper: PinnedFileMapper,
    arena: &PublishedValueArena,
    dependencies: PublishedEdgeRange,
) -> bool {
    let Ok(edges) = arena.edges(dependencies) else {
        return false;
    };
    if mapper != PinnedFileMapper::BinDir {
        return edges.is_empty();
    }
    // The production compiler binds the literal receiver of "/".join.
    // The split receiver is a dynamic File path, so its method stays in IR.
    if edges.len() != 4 {
        return false;
    }
    let mut deps = edges.iter().map(|edge| arena.resolve(edge).ok());
    let Some(join) = deps.next().flatten() else {
        return false;
    };
    let PublishedNode::Intrinsic(method) = join.node() else {
        return false;
    };
    let [parameter] = method.parameters.as_ref() else {
        return false;
    };
    if method.api.canonical() != "starlark.string.join"
        || method.api.version() != 1
        || method.return_annotation.is_some()
        || parameter.name != "to_join"
        || parameter.mode != CallableParameterMode::PositionalOnly
        || parameter.requirement != PublishedParameterRequirement::Required
        || parameter.annotation.is_some()
    {
        return false;
    }
    method
        .receiver
        .and_then(|edge| join.arena().resolve(edge).ok())
        .as_ref()
        .is_some_and(slash)
        && deps.next().flatten().as_ref().is_some_and(slash)
        && deps.next().flatten().as_ref().is_some_and(three)
        && deps.next().flatten().as_ref().is_some_and(three)
}

fn slash(value: &PublishedValueRef) -> bool {
    match value.node() {
        PublishedNode::Leaf(leaf) => matches!(leaf.scalar(), Some(PublishedScalar::String("/"))),
        PublishedNode::Native(value) if value.value().original_origin().is_none() => {
            matches!(value.value().kind(), AnalysisValueKind::String(text) if text == "/")
        }
        _ => false,
    }
}

fn three(value: &PublishedValueRef) -> bool {
    let PublishedNode::Native(value) = value.node() else {
        return false;
    };
    value.value().original_origin().is_none()
        && matches!(value.value().kind(), AnalysisValueKind::Number(AnalysisNumber::Integer(n))
            if !n.is_negative() && n.magnitude() == [3])
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::hash::Hasher;
    use std::path::PathBuf;
    use std::sync::Arc;

    use sha2::Digest;
    use sha2::Sha256;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::CallableModuleIdentity;
    use slug_build_api_v2::CallableModuleSource;
    use slug_build_api_v2::CallableSourceAuthorityData;
    use slug_build_api_v2::ModuleSourceOrigin;
    use slug_build_api_v2::NativeCallableApiId;
    use slug_build_api_v2::published_value::FunctionEvaluationOwner;
    use slug_build_api_v2::published_value::FunctionSymbolName;
    use slug_build_api_v2::published_value::PublishedCode;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedFunction;
    use slug_build_api_v2::published_value::PublishedFunctionSymbol;
    use slug_build_api_v2::published_value::PublishedGlobal;
    use slug_build_api_v2::published_value::PublishedIntrinsic;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedParameter;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_build_api_v2::published_value::StructuralFunctionOwnerPart;
    use starlark::environment::Globals;
    use starlark::environment::Module;
    use starlark::eval::DefDependency;
    use starlark::eval::Evaluator;
    use starlark::eval::InspectionBudget;
    use starlark::eval::inspect_def;
    use starlark::eval::inspect_native_bound_method;
    use starlark::syntax::AstModule;
    use starlark::syntax::Dialect;

    use super::*;

    const SOURCE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../slug_analysis_v2/tests/fixtures/rustc-map-each/rules_rust/rust/private/rustc.bzl"
    ));

    #[test]
    fn pinned_file_mapper_signatures_and_compiled_dependency_shapes() {
        let digest: [u8; 32] = Sha256::digest(SOURCE.as_bytes()).into();
        assert_eq!(digest, SOURCE_SHA256);
        for (name, end_name, mapper) in [
            (
                "_get_dirname",
                "_collect_per_crate_rustc_flags",
                PinnedFileMapper::Dirname,
            ),
            (
                "_get_out_dir_path",
                "_get_crate_root_path",
                PinnedFileMapper::OutDir,
            ),
            (
                "_args_map_bin_dir",
                "construct_arguments",
                PinnedFileMapper::BinDir,
            ),
        ] {
            let start = SOURCE.find(&format!("def {name}(")).unwrap();
            let end = start + SOURCE[start..].find(&format!("\ndef {end_name}(")).unwrap();
            let signature = CallableDefinitionSpan {
                start: (start + 4) as u32,
                end: (start + SOURCE[start..].find(')').unwrap()) as u32,
            };
            assert_eq!(PinnedFileMapper::definition(name, signature), Some(mapper));
            assert_eq!(
                PinnedFileMapper::definition(
                    name,
                    CallableDefinitionSpan {
                        end: signature.end + 1,
                        ..signature
                    }
                ),
                None,
            );

            // This evaluates only the declarations from the pinned member.
            // The installed test separately checks sealed archive authority.
            let module = Module::new();
            Evaluator::new(&module)
                .eval_module(
                    AstModule::parse(
                        SOURCE_MEMBER,
                        format!("{}\nmapper_probe = {name}\n", &SOURCE[start..end]),
                        &Dialect::Bazel,
                    )
                    .unwrap(),
                    &Globals::standard(),
                )
                .unwrap();
            let function = module.get("mapper_probe").unwrap();
            let definition = inspect_def(function, Some(&module)).unwrap();
            let mut dependencies = Vec::new();
            definition
                .code()
                .visit_dependencies(
                    &mut InspectionBudget {
                        remaining_nodes: 128,
                        maximum_depth: 16,
                    },
                    &mut |dependency| {
                        match dependency {
                            DefDependency::Source(_) => {}
                            DefDependency::Constant(value) => {
                                if let Some(method) = inspect_native_bound_method(value) {
                                    assert!(method.matches_receiver_wrapper());
                                    assert_eq!(method.name(), "join");
                                    assert_eq!(method.receiver().unpack_str(), Some("/"));
                                    let parameter = method.parameters().next().unwrap();
                                    assert_eq!(method.parameter_count(), 1);
                                    assert_eq!(parameter.name, "to_join");
                                    dependencies.push("join");
                                } else if value.unpack_str() == Some("/") {
                                    dependencies.push("/");
                                } else if value.unpack_i32() == Some(3) {
                                    dependencies.push("3");
                                } else {
                                    panic!("unexpected pinned File mapper constant");
                                }
                            }
                            _ => panic!(
                                "unexpected pinned File mapper global or executable dependency"
                            ),
                        }
                        Ok(())
                    },
                )
                .unwrap();
            if mapper == PinnedFileMapper::BinDir {
                assert_eq!(dependencies, ["join", "/", "3", "3"]);
            } else {
                assert!(dependencies.is_empty());
            }
        }
    }

    #[test]
    fn pinned_crate_dirname_has_no_compiled_value_dependencies() {
        let start = SOURCE.find("def _get_crate_dirname(crate):").unwrap();
        let end = start + SOURCE[start..].find("\ndef portable_link_flags(").unwrap();
        assert_eq!((start + 4, start + SOURCE[start..].find(')').unwrap()), (118_379, 118_403));
        let module = Module::new();
        Evaluator::new(&module)
            .eval_module(
                AstModule::parse(
                    SOURCE_MEMBER,
                    format!("{}\nmapper_probe = _get_crate_dirname\n", &SOURCE[start..end]),
                    &Dialect::Bazel,
                )
                .unwrap(),
                &Globals::standard(),
            )
            .unwrap();
        let definition = inspect_def(module.get("mapper_probe").unwrap(), Some(&module)).unwrap();
        assert_eq!(definition.parameter_count(), 1);
        definition
            .code()
            .visit_dependencies(
                &mut InspectionBudget { remaining_nodes: 128, maximum_depth: 16 },
                &mut |dependency| {
                    assert!(matches!(dependency, DefDependency::Source(_)));
                    Ok(())
                },
            )
            .unwrap();
    }

    #[derive(Debug, allocative::Allocative)]
    struct TestOwner;

    impl StructuralFunctionOwnerPart for TestOwner {
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
            other.as_any().is::<Self>()
        }
        fn hash_part(&self, state: &mut dyn Hasher) {
            state.write_u8(0);
        }
        fn retained_bytes(&self) -> usize {
            0
        }
    }

    #[derive(Debug)]
    struct Originals(usize);

    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn root_count(&self) -> usize {
            self.0
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
    }

    fn frozen_empty_dirname_operand() -> AnalysisValue {
        let depset =
            slug_build_api_v2::AnalysisDepset::empty(slug_build_api_v2::DepsetOrder::Default);
        let mut builder = PublishedValueArenaBuilder::new();
        let root = builder.reserve().unwrap();
        builder
            .set_depset(
                root,
                depset.order(),
                slug_build_api_v2::AnalysisValueType::Empty,
                depset.depth(),
                depset.occurrence(),
                &[],
            )
            .unwrap();
        builder
            .set_original_slot(root, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let original = builder
            .seal(Arc::new(Originals(1)))
            .unwrap()
            .value(root)
            .unwrap();
        AnalysisValue::with_original_origin(AnalysisValue::depset(depset), original).unwrap()
    }

    #[test]
    fn crate_dirname_binding_refuses_a_foreign_equal_original() {
        let exact = frozen_empty_dirname_operand();
        let foreign = frozen_empty_dirname_operand();
        assert_eq!(exact, foreign);
        let inputs = RetainedArgsInputs::from_projected_depset(exact.clone()).unwrap();
        let bound = bind_crate_dirname_operand(&inputs, &exact).unwrap();
        assert!(bound.same_native_node);
        assert!(bind_crate_dirname_operand(&inputs, &foreign).is_none());
        #[cfg(all(
            feature = "installed-cquery-diagnostic",
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        assert_eq!(
            crate::runtime::aquery_receipt::pinned_crate_dirname_mapper(bound.original),
            None,
        );
    }

    #[test]
    fn crate_dirname_supplement_binds_registration_and_refuses_one_short() {
        use slug_query_v2::receipt::GraphReceiptLimits;
        use slug_query_v2::receipt::GraphReceiptVerb;

        let exact = frozen_empty_dirname_operand();
        let inputs = RetainedArgsInputs::from_projected_depset(exact.clone()).unwrap();
        let trial = |registration, offered: (usize, usize)| {
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Aquery,
                "aquery_authored_args",
                GraphReceiptLimits::new(1, 256, 4096, 16),
            )
            .unwrap();
            writer
                .record(1, |row| row.field(1, |value| value.u32(1)))
                .unwrap();
            let mut remaining = offered;
            let committed = writer
                .try_supplement_within(CRATE_DIRNAME_SUPPLEMENT, &mut remaining, |row| {
                    CrateDirnameBinding {
                        call: [2, 22],
                        registration,
                        operand: bind_crate_dirname_operand(&inputs, &exact).unwrap(),
                    }
                    .write(row, 1)
                })
                .unwrap();
            (
                committed,
                writer.finish().unwrap().sha256,
                (offered.0 - remaining.0, offered.1 - remaining.1),
            )
        };
        let (committed, digest, paid) = trial(Some("rustc.bzl:2575:17"), (128, 2048));
        assert_eq!(committed, Ok(()));
        assert_eq!(trial(Some("rustc.bzl:2575:17"), paid), (Ok(()), digest, paid));
        assert_ne!(trial(Some("rustc.bzl:2576:17"), paid).1, digest);
        assert_ne!(trial(None, paid).1, digest);
        let (refused, retained_base, refused_paid) =
            trial(Some("rustc.bzl:2575:17"), (paid.0 - 1, paid.1));
        assert_eq!(
            refused,
            Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
        );
        assert_eq!(refused_paid.0, paid.0 - 1);
        assert_eq!(retained_base, trial(None, (0, 0)).1);
        let (refused, same_base, _) =
            trial(Some("rustc.bzl:2575:17"), (paid.0, paid.1 - 1));
        assert_eq!(refused, Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes)));
        assert_eq!(same_base, retained_base);
    }

    #[test]
    fn descriptor_refuses_wrong_receiver_literal_global_or_origin() {
        let archive = ModuleSourceOrigin::registry_archive(
            SOURCE_LABEL.package().repo().clone(),
            Arc::new(PathBuf::from(SOURCE_MEMBER)),
        )
        .unwrap();
        let workspace = ModuleSourceOrigin::Workspace(PathBuf::from(SOURCE_MEMBER));
        let make = |source: ModuleSourceOrigin, receiver: &str, limit: i64, global: bool| {
            let mut arena = PublishedValueArenaBuilder::new();
            let mut literal = |value| {
                let id = arena.reserve().unwrap();
                let atom = arena.native_atom(value).unwrap();
                arena.set_node(id, PublishedNode::Native(atom)).unwrap();
                arena
                    .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
                    .unwrap();
                PublishedEdge::Local(id)
            };
            let receiver = literal(AnalysisValue::string(receiver));
            let separator = literal(AnalysisValue::string("/"));
            let limit = literal(AnalysisValue::integer(limit));
            let end = literal(AnalysisValue::integer(3));
            let join = arena.reserve().unwrap();
            arena
                .set_original_slot(join, PublishedRootSlot::new(join.index()).unwrap())
                .unwrap();
            arena
                .set_node(
                    join,
                    PublishedNode::Intrinsic(PublishedIntrinsic {
                        api: NativeCallableApiId::new("starlark.string.join", 1).unwrap(),
                        parameters: Arc::from([PublishedParameter {
                            name: "to_join".into(),
                            mode: CallableParameterMode::PositionalOnly,
                            requirement: PublishedParameterRequirement::Required,
                            annotation: None,
                        }]),
                        return_annotation: None,
                        receiver: Some(receiver),
                    }),
                )
                .unwrap();
            let identity = CallableModuleIdentity {
                label: SOURCE_LABEL.clone(),
                source,
                repository_mapping: Arc::from([]),
            };
            let source = CallableSourceAuthority::new(CallableSourceAuthorityData {
                root: identity.clone(),
                direct_children: Arc::from([]),
                environment_bindings: Arc::from([]),
                reachable: Arc::from([CallableModuleSource::new(identity, SOURCE_SHA256)]),
                fingerprint: [0; 32],
            })
            .unwrap();
            let globals = if global {
                Arc::from([PublishedGlobal {
                    name: "shadow".into(),
                    access: slug_build_api_v2::CallableGlobalAccess::Read,
                    value: Some(separator),
                }])
            } else {
                Arc::from([])
            };
            let owner = Arc::new(TestOwner);
            let symbol = PublishedFunctionSymbol::new(
                FunctionEvaluationOwner::new(FunctionOwnerDomain::BzlLoad, owner.clone(), owner)
                    .unwrap(),
                FunctionSymbolName::Local(0),
            );
            let dependencies = arena
                .append_edges(&[PublishedEdge::Local(join), separator, limit, end])
                .unwrap();
            let captures = arena.append_edges(&[]).unwrap();
            let root = arena.reserve().unwrap();
            arena
                .set_node(
                    root,
                    PublishedNode::Function(PublishedFunction {
                        symbol,
                        code: PublishedCode {
                            source,
                            name: "_args_map_bin_dir".into(),
                            definition: CallableDefinitionSpan {
                                start: 39_857,
                                end: 39_879,
                            },
                            dependencies,
                            globals,
                        },
                        parameters: Arc::from([PublishedParameter {
                            name: "file".into(),
                            mode: CallableParameterMode::PositionalOrNamed,
                            requirement: PublishedParameterRequirement::Required,
                            annotation: None,
                        }]),
                        return_annotation: None,
                        capture_names: Arc::from([]),
                        captures,
                    }),
                )
                .unwrap();
            arena
                .set_original_slot(root, PublishedRootSlot::new(root.index()).unwrap())
                .unwrap();
            arena
                .seal(Arc::new(Originals(root.index() + 1)))
                .unwrap()
                .value(root)
                .unwrap()
        };

        assert_eq!(
            pinned_file_mapper(&make(archive.clone(), "/", 3, false)),
            Some(PinnedFileMapper::BinDir)
        );
        assert!(pinned_file_mapper(&make(archive.clone(), "#", 3, false)).is_none());
        assert!(pinned_file_mapper(&make(archive.clone(), "/", 4, false)).is_none());
        assert!(pinned_file_mapper(&make(archive, "/", 3, true)).is_none());
        assert!(pinned_file_mapper(&make(workspace, "/", 3, false)).is_none());
    }
}
