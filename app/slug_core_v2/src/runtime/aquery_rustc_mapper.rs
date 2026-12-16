//! Exact source and closed callable metadata for pinned rules_rust File mappers.
//! Qualification checks callable metadata independently of operand and argv proofs.

use std::path::Path;
use std::sync::LazyLock;

use slug_build_api_v2::AnalysisNumber;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::CallableDefinitionSpan;
use slug_build_api_v2::CallableParameterMode;
use slug_build_api_v2::CallableSourceAuthority;
use slug_build_api_v2::published_value::FunctionOwnerDomain;
use slug_build_api_v2::published_value::PublishedEdgeRange;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedParameterRequirement;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedValueArena;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_identity_v2::CanonicalLabel;

// rules_rust 0.73.0 archive 2d0c8b967b619d5717be8210f52a24c5aa624e3229a38dc4071712db1dd522f2.
const SOURCE_SHA256: [u8; 32] = [
    0xa7, 0x71, 0x25, 0x08, 0xf5, 0x0e, 0x59, 0x52, 0xf3, 0xf5, 0x1e, 0x33, 0xc9, 0x8a, 0xcb, 0xe8,
    0xba, 0x39, 0x55, 0x4e, 0x9c, 0x6f, 0x6e, 0xdc, 0x26, 0xf1, 0x68, 0x20, 0xd7, 0xc2, 0xa9, 0xe4,
];
const SOURCE_MEMBER: &str = "rust/private/rustc.bzl";
static SOURCE_LABEL: LazyLock<CanonicalLabel> =
    LazyLock::new(|| CanonicalLabel::parse("@@rules_rust+//rust/private:rustc.bzl").unwrap());
pub(super) const MAX_MAPPER_SOURCE_ROWS: usize = 256;

pub(super) fn pinned_rustc_source(authority: &CallableSourceAuthority) -> bool {
    let root = authority.data();
    root.root.label == *SOURCE_LABEL
        && root.root.source.archive_coordinate()
            == Some((SOURCE_LABEL.package().repo(), Path::new(SOURCE_MEMBER)))
        && root
            .reachable
            .iter()
            .any(|row| row.identity == root.root && row.source_digest == SOURCE_SHA256)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime) fn pinned_crate_dirname_mapper(root: &PublishedValueRef) -> Option<bool> {
    let PublishedNode::Function(function) = root.node() else {
        return None;
    };
    let code = &function.code;
    if code.name != "_get_crate_dirname"
        || (code.definition.start, code.definition.end) != (118_379, 118_403)
        || code.source.data().reachable.len() > MAX_MAPPER_SOURCE_ROWS
        || !pinned_rustc_source(&code.source)
    {
        return None;
    }
    // Preserve the source-only inventory even when the closed-body guard fails.
    let [parameter] = function.parameters.as_ref() else {
        return Some(false);
    };
    let arena = root.arena();
    Some(
        root.original_slot().is_some()
            && function.symbol.owner().domain() == FunctionOwnerDomain::BzlLoad
            && parameter.name == "crate"
            && parameter.mode == CallableParameterMode::PositionalOrNamed
            && parameter.requirement == PublishedParameterRequirement::Required
            && parameter.annotation.is_none()
            && function.return_annotation.is_none()
            && function.capture_names.is_empty()
            && arena.edges(function.captures).is_ok_and(|edges| edges.is_empty())
            && code.globals.is_empty()
            && arena.edges(code.dependencies).is_ok_and(|edges| edges.is_empty()),
    )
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
