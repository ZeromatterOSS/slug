// Private Core integration of the genuine coupled callback proof.
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::CallableSourceAuthority;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_configuration_v2::NativeCommandOption;
use slug_configuration_v2::StarlarkOptionValue;

use super::*;

const PROBE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../slug_analysis_v2/tests/rustc_map_each/rust_toolchain_callback.bzl"
));

include!("rust_toolchain_callback_fixture.rs");

#[derive(Clone)]
struct CallbackAnalysisRoot {
    workspace: NormalizedAbsolutePath,
    requested: CanonicalLabel,
    configuration: ConfigurationKey,
    observed: bool,
}

#[async_trait]
impl NativeCommandRoot for CallbackAnalysisRoot {
    type Terminal = Arc<ConfiguredNodeResult>;

    // Both preparation APIs return actual keys, not an observed epoch. Retain
    // observations=None, ClosureOnly and the default strict terminal policies.
    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        use slug_bzlmod_v2::SourcePreparationOutcome::Complete;
        use slug_bzlmod_v2::SourcePreparationOutcome::Need;

        let value = if self.observed {
            let key = match prepare_configured_node_analysis_observed(
                transaction,
                self.workspace.dupe(),
                self.requested.clone(),
                self.configuration.clone(),
            )
            .await
            {
                Need(need) => return Ok(Need(need)),
                Complete(Err(frontier)) => {
                    return Err(NativeDemandSessionError::Computation(frontier.into()));
                }
                Complete(Ok(Err(error))) => {
                    return Err(NativeDemandSessionError::Computation(error.into()));
                }
                Complete(Ok(Ok(key))) => key,
            };
            match transaction
                .compute(&key)
                .await
                .map_err(|error| NativeDemandSessionError::Computation(error.into()))?
            {
                Need(need) => return Ok(Need(need)),
                Complete(Err(frontier)) => {
                    return Err(NativeDemandSessionError::Computation(frontier.into()));
                }
                Complete(Ok(value)) => value,
            }
        } else {
            let key = match prepare_configured_node_analysis(
                transaction,
                self.workspace.dupe(),
                self.requested.clone(),
                self.configuration.clone(),
            )
            .await
            {
                Need(need) => return Ok(Need(need)),
                Complete(Err(error)) => {
                    return Err(NativeDemandSessionError::Computation(error.into()));
                }
                Complete(Ok(key)) => key,
            };
            match transaction
                .compute(&key)
                .await
                .map_err(|error| NativeDemandSessionError::Computation(error.into()))?
            {
                Need(need) => return Ok(Need(need)),
                Complete(value) => value,
            }
        };
        let result = value
            .as_ref()
            .as_ref()
            .cloned()
            .map_err(|error| NativeDemandSessionError::Computation(error.clone().into()))?;
        Ok(Complete(result))
    }
}

fn field<'a>(result: &'a ConfiguredNodeResult, name: &str) -> &'a AnalysisValue {
    result
        .providers()
        .occurrences()
        .find_map(|provider| provider.field(name))
        .unwrap()
}

const UTILS: &str = "rules_rust/rust/private/utils.bzl";
const LIBS: &[&str] = &[
    "liballoc.rlib",
    "libcompiler_builtins.rlib",
    "libcore.rlib",
    "libpanic_abort.rlib",
    "libpanic_unwind.rlib",
    "libmemchr.rlib",
    "libstd.rlib",
    "libtest.rlib",
    "libstd-fixture.so",
];

fn source(root: &std::path::Path, marker: &str) {
    fs::write(
        root.join("rules_rust/rust/private/callback_proof.bzl"),
        PROBE.replace("MARKER", marker),
    )
    .unwrap();
}

fn workspace() -> (PathBuf, tempfile::TempDir) {
    prepare_callback_workspace(assemble_callback_base_workspace())
}

fn prepare_callback_workspace(
    (root, archives): (tempfile::TempDir, tempfile::TempDir),
) -> (PathBuf, tempfile::TempDir) {
    let root = root.keep();
    source(&root, "A");
    let exports: Vec<_> = LIBS
        .iter()
        .copied()
        .filter(|name| !name.ends_with(".rlib"))
        .chain(["rustc", "rustdoc", "rustc_lib"])
        .collect();
    for name in &exports {
        fs::write(
            root.join(name),
            "authored toolchain input; no tool executes\n",
        )
        .unwrap();
    }
    // The original stdlib rule declares .a siblings of .rlib inputs. Their
    // source repository/package must match that genuine producer's package.
    let rlibs: Vec<_> = LIBS
        .iter()
        .copied()
        .filter(|name| name.ends_with(".rlib"))
        .collect();
    for name in &rlibs {
        fs::write(
            root.join("rules_rust").join(name),
            "authored stdlib input; no tool executes\n",
        )
        .unwrap();
    }
    let existing = fs::read_to_string(root.join("BUILD.bazel")).unwrap();
    fs::write(
        root.join("BUILD.bazel"),
        format!("{existing}\nexports_files({exports:?})\n"),
    )
    .unwrap();
    let module = fs::read_to_string(root.join("MODULE.bazel")).unwrap();
    fs::write(
        root.join("MODULE.bazel"),
        format!("{module}\nregister_toolchains('@rules_rust//:cpp')\n"),
    )
    .unwrap();
    let existing = fs::read_to_string(root.join("rules_rust/BUILD.bazel")).unwrap();
    let libs: Vec<_> = LIBS
        .iter()
        .map(|name| {
            if name.ends_with(".rlib") {
                format!(":{name}")
            } else {
                format!("@@//:{name}")
            }
        })
        .collect();
    fs::write(root.join("rules_rust/BUILD.bazel"), format!(
        "load('//rust/private:toolchain.bzl','rust_toolchain','rust_stdlib_filegroup')\n\
        load('//rust/private:callback_proof.bzl','allocator','relay',rust_callback_consumer='consumer')\n\
        {existing}\n\
        exports_files({rlibs:?})\n\
        toolchain(name='cpp',toolchain=':producer',toolchain_type='@bazel_tools//tools/cpp:toolchain_type',\
            exec_compatible_with=['@@platforms//cpu:x86_64','@@platforms//os:linux'])\n\
        filegroup(name='rustc_lib_files',srcs=['@@//:rustc_lib'])\n\
        allocator(name='allocator')\n\
        rust_stdlib_filegroup(name='stdlib',srcs={libs:?})\n\
        rust_toolchain(name='rust_producer',rustc='@@//:rustc',rust_doc='@@//:rustdoc',\
            rustc_lib=':rustc_lib_files',rust_std=':stdlib',allocator_library=':allocator',\
            global_allocator_library=':allocator',binary_ext='',dylib_ext='.so',staticlib_ext='.a',stdlib_linkflags=[],\
            exec_triple='x86_64-unknown-linux-gnu',target_triple='x86_64-unknown-linux-gnu')\n\
        relay(name='relay',dep=':rust_producer')\n\
        relay(name='nested',dep=':relay',nested=True)\n\
        rust_callback_consumer(name='rust_consumer',dep=':nested')\n\
        rust_callback_consumer(name='rust_fresh_consumer',dep=':nested')\n"
    )).unwrap();
    let settings = root.join("rules_rust/rust/settings");
    fs::create_dir_all(&settings).unwrap();
    let mut build = String::from(
        "load('@bazel_skylib//rules:common_settings.bzl','bool_flag','int_flag','string_flag')\n\
        load('//rust/private:lto.bzl','rust_lto_flag')\n\
        load(':incompatible.bzl','incompatible_flag')\n\
        package(default_visibility=['//visibility:public'])\n",
    );
    for name in [
        "experimental_compile_rustdoc_tests",
        "experimental_use_allocator_libraries_with_mangled_symbols",
        "experimental_use_coverage_metadata_files",
        "experimental_use_global_allocator",
        "no_std",
        "pipelined_compilation",
        "rename_first_party_crates",
        "toolchain_generated_sysroot",
        "experimental_link_std_dylib",
        "experimental_use_cc_common_link",
        "require_explicit_unstable_features",
    ] {
        build.push_str(&format!(
            "bool_flag(name='{name}',build_setting_default=False)\n"
        ));
    }
    build.push_str(
        "int_flag(name='codegen_units',build_setting_default=1)\n\
        string_flag(name='toolchain_linker_preference',build_setting_default='none')\n\
        string_flag(name='third_party_dir',build_setting_default='third_party')\n\
        rust_lto_flag(name='lto',build_setting_default='off')\n",
    );
    for name in [
        "incompatible_do_not_include_data_in_compile_data",
        "incompatible_do_not_include_transitive_data_in_compile_inputs",
    ] {
        build.push_str(&format!("incompatible_flag(name='{name}',build_setting_default=False,issue='authored fixture')\n"));
    }
    fs::write(settings.join("BUILD.bazel"), build).unwrap();
    (root, archives)
}

fn configured(dynamic: bool) -> ConfigurationKey {
    let base = build_test_configuration("target");
    let overlay: CommandConfigurationOverlay = vec![CommandConfigurationOccurrence::native(
        NativeCommandOption::ForcePic,
        Some(if dynamic { "true" } else { "false" }),
        false,
    )]
    .into();
    let configuration = ConfigurationKey::from_slug(
        base.slug_configuration()
            .unwrap()
            .with_command_configuration(base.starlark_options().clone(), &overlay)
            .unwrap(),
    );
    ConfigurationKey::from_slug(
        configuration
            .slug_configuration()
            .unwrap()
            .with_host_platform_label(&CanonicalLabel::parse("@@platforms//host:host").unwrap())
            .with_starlark_option(StarlarkOption::new(
                CanonicalLabel::parse("@@rules_rust+//rust/settings:experimental_link_std_dylib")
                    .unwrap(),
                StarlarkOptionValue::Boolean(dynamic),
                StarlarkOptionScope::Default,
            )),
    )
}

// Legacy MODULE/package keys consume the existing immutable source snapshots.
// Refresh actual source inputs on the same runtime before every request; normal
// demand driving still owns all generated repositories and their receipts.
pub(super) fn refresh_callback_sources(runtime: &WorkspaceRuntime) {
    let observations = observe_workspace(&runtime.workspace).unwrap();
    let files = observations
        .files
        .into_iter()
        .map(|observation| {
            let observation = runtime.validate_file_observation(observation).unwrap();
            (observation.path, observation.value)
        })
        .collect();
    let raw_files = observations
        .raw_files
        .into_iter()
        .map(|observation| {
            let observation = runtime.validate_raw_file_observation(observation).unwrap();
            (observation.path, observation.value)
        })
        .collect();
    let directories = observations
        .directories
        .into_iter()
        .map(|observation| {
            let observation = runtime.validate_directory_observation(observation).unwrap();
            (observation.path, observation.value)
        })
        .collect();
    runtime.runtime.block_on(async {
        let mut updater = runtime.dice.updater();
        updater
            .changed_to(vec![(
                WorkspaceSnapshotKey {
                    workspace: runtime.workspace.clone(),
                },
                Arc::new(WorkspaceSnapshot {
                    files: Arc::new(files),
                }),
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceRawSnapshotKey {
                    workspace: runtime.workspace.clone(),
                },
                Arc::new(WorkspaceRawSnapshot {
                    files: Arc::new(raw_files),
                }),
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceDirectorySnapshotKey {
                    workspace: runtime.workspace.clone(),
                },
                Arc::new(WorkspaceDirectorySnapshot {
                    directories: Arc::new(directories),
                }),
            )])
            .unwrap();
        drop(runtime.request_revision.commit(updater).await);
    });
}

fn request(
    runtime: &WorkspaceRuntime,
    root: &Path,
    observed: bool,
    target: &str,
    configuration: ConfigurationKey,
) -> Result<Arc<ConfiguredNodeResult>, NativeDemandSessionError> {
    refresh_callback_sources(runtime);
    let mut inputs = NativeDemandRequestInputBundle::normalized_initial();
    inputs.registry_urls = RegistryUrls::new([format!("file://{}/registry", root.display())]);
    inputs.repository_environment = slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty();
    let root = CallbackAnalysisRoot {
        workspace: NormalizedAbsolutePath::new(root.to_path_buf()).unwrap(),
        requested: CanonicalLabel::parse(&format!("@@rules_rust+//:{target}")).unwrap(),
        configuration,
        observed,
    };
    let driven = runtime.drive_command(inputs, root)?;
    assert!(driven.terminal_root_count > 0);
    Ok(driven.accepted.terminal_for_test().dupe())
}

fn callback(result: &ConfiguredNodeResult) -> &PublishedValueRef {
    let value = field(result, "callback");
    assert!(
        matches!(value.kind(), AnalysisValueKind::Function(_)),
        "genuine original Def retained"
    );
    value
        .original_origin()
        .expect("actual original callback binding")
}
fn capture(result: &ConfiguredNodeResult, name: &str) -> PublishedValueRef {
    let original = callback(result);
    let PublishedNode::Function(function) = original.node() else {
        panic!("actual function descriptor")
    };
    let position = function
        .capture_names
        .iter()
        .position(|n| n == name)
        .expect("actual source capture");
    let cell = original
        .arena()
        .resolve(
            original
                .arena()
                .edges(function.captures)
                .unwrap()
                .get(position)
                .unwrap(),
        )
        .unwrap();
    let PublishedNode::Cell {
        contents: Some(edge),
    } = cell.node()
    else {
        panic!("captured cell contents")
    };
    cell.arena().resolve(*edge).unwrap()
}
fn helper_authority(result: &ConfiguredNodeResult) -> &CallableSourceAuthority {
    callback(result)
        .arena()
        .sources()
        .iter()
        .find(|source| {
            source.data().root.label.to_string()
                == "@@rules_rust+//rust/private:rust_allocator_libraries.bzl"
        })
        .expect("actual reachable helper module")
}

fn check(result: &ConfiguredNodeResult, target: &str, marker: &str, dynamic: bool) {
    let AnalysisValueKind::List(values) = field(result, "libraries").kind() else {
        panic!("library list")
    };
    let names: Vec<_> = values.iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(
        names,
        if dynamic {
            vec!["libtest.a", "libstd-fixture.so"]
        } else {
            vec![
                "libtest.a",
                "libstd.a",
                "libpanic_unwind.a",
                "libmemchr.a",
                "libcore.a",
                "libcompiler_builtins.a",
                "liballoc.a",
            ]
        }
    );
    assert_eq!(field(result, "marker").as_str(), Some(marker));
    assert!(matches!(
        capture(result, "cc_toolchain").node(),
        PublishedNode::Provider(_)
    ));
    let features = capture(result, "feature_configuration");
    assert!(
        matches!(features.node(),PublishedNode::Native(atom) if matches!(atom.value().kind(),AnalysisValueKind::CcFeatureConfiguration(_)))
    );
    let dynamic_capture = capture(result, "experimental_link_std_dylib");
    let captured = match dynamic_capture.node() {
        PublishedNode::Leaf(leaf) => leaf.project(),
        PublishedNode::Native(atom) => atom.value().clone(),
        _ => panic!("captured dynamic-link flag"),
    };
    assert!(matches!(captured.kind(), AnalysisValueKind::Boolean(value) if value == dynamic));
    assert!(matches!(
        capture(result, "rust_std").node(),
        PublishedNode::ConfiguredTarget { .. } | PublishedNode::FileTarget(_)
    ));
    let PublishedNode::Function(function) = callback(result).node() else {
        panic!("actual Def")
    };
    assert_eq!(
        function.code.source.data().root.label.to_string(),
        "@@rules_rust+//rust/private:toolchain.bzl"
    );
    assert_eq!(
        helper_authority(result).data().root.label.to_string(),
        "@@rules_rust+//rust/private:rust_allocator_libraries.bzl"
    );
    let writes: Vec<_> = result
        .actions()
        .iter()
        .filter(|action| action.mnemonic() == "FileWrite")
        .collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].kind(),
        &slug_build_api_v2::ActionKind::Write {
            content: format!("{marker}:{}", names.join(",")),
            is_executable: false,
        }
    );
    assert!(
        writes[0].outputs()[0]
            .root_relative_path()
            .ends_with(&format!("external/rules_rust+/{target}.txt"))
    );
    let solibs: Vec<_> = result
        .actions()
        .iter()
        .filter(|action| action.solib_symlink_spec().is_some())
        .collect();
    assert_eq!(solibs.len(), usize::from(dynamic));
    if dynamic {
        let action = solibs[0];
        let spec = action.solib_symlink_spec().unwrap();
        let owner = result.configured_target_key().unwrap();
        assert_eq!(action.context().owner(), owner);
        assert_eq!(
            owner.label().to_string(),
            format!("@@rules_rust+//:{target}")
        );
        assert_eq!(
            spec.input(),
            &slug_build_api_v2::AnalysisArtifact::Source(
                CanonicalLabel::parse("@@//:libstd-fixture.so").unwrap()
            )
        );
        assert_eq!(
            spec.output().root(),
            &slug_build_api_v2::DerivedArtifactRoot::bin(
                owner.configuration().slug_configuration().unwrap().clone()
            )
            .unwrap()
        );
        let consumer_component = match target {
            "rust_consumer" => "rust_Uconsumer",
            "rust_fresh_consumer" => "rust_Ufresh_Uconsumer",
            _ => panic!("unexpected consumer"),
        };
        assert_eq!(
            spec.output().root_relative_path(),
            format!("_solib_k8/_U_A_Arules_Urust+_S_S_C{consumer_component}___U/libstd-fixture.so")
        );
        assert_eq!(action.outputs(), &[spec.output().clone()]);
    }
    assert_eq!(result.actions().len(), 1 + usize::from(dynamic));
}

fn utils_digest(result: &ConfiguredNodeResult) -> [u8; 32] {
    helper_authority(result)
        .data()
        .reachable
        .iter()
        .find(|source| source.identity.label.to_string() == "@@rules_rust+//rust/private:utils.bzl")
        .unwrap()
        .source_digest
}

fn prove_callback_mode(observed: bool) {
    let (root, archives) = workspace();
    let archive_parent = archives.path().parent().unwrap();
    let runtime = test_runtime(&root).unwrap();
    let fast = configured(false);
    // Establish the warm-source baseline once before comparing the selected
    // Host observations and published values across consumers.
    let warm = request(&runtime, &root, observed, "rust_consumer", fast.clone()).unwrap();
    check(&warm, "rust_consumer", "A", false);
    let first = request(&runtime, &root, observed, "rust_consumer", fast.clone()).unwrap();
    let first_inputs = accepted_native_snapshot(&runtime);
    check(&first, "rust_consumer", "A", false);
    let fresh = request(
        &runtime,
        &root,
        observed,
        "rust_fresh_consumer",
        fast.clone(),
    )
    .unwrap();
    let fresh_inputs = accepted_native_snapshot(&runtime);
    let changed_paths: Vec<_> = first_inputs
        .path_observations
        .observations()
        .iter()
        .filter(|(demand, value)| {
            fresh_inputs
                .path_observations
                .get(demand)
                .is_some_and(|fresh| fresh != *value)
        })
        .map(|(demand, _)| {
            format!(
                "{:?}:{:?}:{:?}",
                demand.namespace(),
                demand.path(),
                demand.operation()
            )
        })
        .collect();
    let shared_paths = first_inputs
        .path_observations
        .observations()
        .iter()
        .filter(|(demand, _)| fresh_inputs.path_observations.get(demand).is_some())
        .count();
    assert!(
        shared_paths > 0,
        "warm publication compares real shared observations"
    );
    assert!(
        changed_paths.is_empty(),
        "warm publication inputs changed: {changed_paths:?}"
    );
    assert!(
        first_inputs
            .path_observations
            .observations()
            .keys()
            .any(
                |demand| demand.namespace() == PathObservationNamespace::Host
                    && demand.path().as_path() == archive_parent
                    && matches!(
                        demand.operation(),
                        PathObservationOperation::DirectoryTraversal
                            | PathObservationOperation::Lstat
                    )
                    && fresh_inputs.path_observations.get(demand).is_some()
            ),
        "the archive parent {archive_parent:?} remains observed through traversal or its metadata fallback"
    );
    check(&fresh, "rust_fresh_consumer", "A", false);
    assert!(
        field(&first, "callback").publication_eq(field(&fresh, "callback")),
        "unchanged actual source/captures and joint aliases publish equally across fresh consumers; observed={observed}"
    );

    let changed = request(&runtime, &root, observed, "rust_consumer", configured(true)).unwrap();
    check(&changed, "rust_consumer", "A", true);
    let fresh_dynamic = request(
        &runtime,
        &root,
        observed,
        "rust_fresh_consumer",
        configured(true),
    )
    .unwrap();
    check(&fresh_dynamic, "rust_fresh_consumer", "A", true);
    assert!(field(&changed, "callback").publication_eq(field(&fresh_dynamic, "callback")));
    let solib_output = |result: &ConfiguredNodeResult| {
        result
            .actions()
            .iter()
            .find_map(|action| {
                action
                    .solib_symlink_spec()
                    .map(|spec| spec.output().clone())
            })
            .unwrap()
    };
    assert_ne!(solib_output(&changed), solib_output(&fresh_dynamic));
    assert!(!field(&first, "callback").publication_eq(field(&changed, "callback")));
    assert_eq!(
        request(&runtime, &root, observed, "rust_consumer", fast.clone()).unwrap(),
        first
    );
    source(&root, "B");
    let changed = request(&runtime, &root, observed, "rust_consumer", fast.clone()).unwrap();
    check(&changed, "rust_consumer", "B", false);
    assert_ne!(changed, first);
    source(&root, "A");
    assert_eq!(
        request(&runtime, &root, observed, "rust_consumer", fast.clone()).unwrap(),
        first
    );

    let path = root.join(UTILS);
    let original = fs::read(&path).unwrap();
    let mut edited = original.clone();
    edited.extend_from_slice(b"\n# authored transitive import discriminator\n");
    fs::write(&path, edited).unwrap();
    let changed = request(&runtime, &root, observed, "rust_consumer", fast.clone()).unwrap();
    check(&changed, "rust_consumer", "A", false);
    assert_ne!(utils_digest(&changed), utils_digest(&first));
    assert_ne!(
        helper_authority(&changed).data().fingerprint,
        helper_authority(&first).data().fingerprint
    );
    assert!(!field(&changed, "callback").publication_eq(field(&first, "callback")));
    fs::write(path, original).unwrap();
    let restored = request(&runtime, &root, observed, "rust_consumer", fast).unwrap();
    check(&restored, "rust_consumer", "A", false);
    assert_eq!(utils_digest(&restored), utils_digest(&first));
    assert_eq!(
        callback(&restored).arena().sources(),
        callback(&first).arena().sources()
    );
    assert!(
        restored == first,
        "restored configured result must equal the original"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn aquery_cpp_pic_callback_proves_only_the_pinned_load_owned_function() {
    use crate::runtime::aquery_receipt::check_cpp_pic_callback_for_test;

    let (root, _archives) = workspace();
    let runtime = test_runtime(&root).unwrap();
    for force_pic in [false, true] {
        let result = request(&runtime, &root, true, "producer", configured(force_pic)).unwrap();
        let callback = field(&result, "pic_alias").original_origin().unwrap();
        check_cpp_pic_callback_for_test(callback, !force_pic);
        for field_name in ["static_alias", "dynamic_alias"] {
            let runtime_callback = field(&result, field_name).original_origin().unwrap();
            check_cpp_pic_callback_for_test(runtime_callback, false);
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn configured_owner_mixed_witness_preserves_pinned_cc_config_info() {
    use slug_build_api_v2::OwnerDependencyProviderWitnesses;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
    use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
    use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
    use slug_build_api_v2::analysis_value::owner_witness::write_mixed_source_dependency_values;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_build_api_v2::published_value::closed_original_graph_witness;
    use slug_bzlmod_v2::RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive;
    use slug_bzlmod_v2::RepositoryMaterializationResult;
    use slug_bzlmod_v2::RepositoryMaterializationSuccess;

    let proof = [
        "load('@rules_cc//cc:cc_toolchain_config_lib.bzl', 'flag_group', 'flag_set')\n",
        CALLBACK_TOOLCHAIN_PROOF,
        r#"
def _config_info_witness(ctx):
    chosen_tool = tool(tool = ctx.file.payload) if ctx.file.payload else tool(path = "bin/gcc")
    inner = flag_group(flags = ["-DPROOF=" + ctx.attr.marker])
    outer = flag_group(flag_groups = [inner], iterate_over = "items")
    features = [feature(name = "proof", flag_sets = [
        flag_set(actions = ["c++-compile"], flag_groups = [outer]),
    ])]
    if not ctx.attr.legacy:
        features.append(feature(name = "no_legacy_features"))
    return [create_cc_toolchain_config_info(
        ctx = ctx,
        toolchain_identifier = "closed-config-info",
        compiler = "gcc",
        target_cpu = "k8",
        target_libc = "local",
        features = features,
        action_configs = [action_config(action_name = "c++-compile", tools = [chosen_tool])],
        tool_paths = [tool_path(name = "gcc", path = "bin/gcc")],
    )]

config_info_witness = rule(
    implementation = _config_info_witness,
    fragments = ["cpp"],
    attrs = {
        "marker": attr.string(default = "A"),
        "payload": attr.label(allow_single_file = True),
        "legacy": attr.bool(),
    },
)
"#,
    ]
    .concat();
    let (root, _archives) =
        prepare_callback_workspace(assemble_callback_base_with_toolchain_proof(&proof));
    let build = root.join("rules_rust/BUILD.bazel");
    let declarations = fs::read_to_string(&build).unwrap();
    fs::write(
        build,
        format!(
            r#"load("@rules_cc//cc/private:toolchain_proof.bzl", "config_info_witness")
{declarations}
config_info_witness(name = "cfg_info")
config_info_witness(name = "cfg_info_copy")
config_info_witness(name = "cfg_info_edit", marker = "B")
config_info_witness(name = "cfg_info_file_tool", payload = "@@//:header.h")
config_info_witness(name = "cfg_info_legacy", legacy = True)
config_info_witness(name = "cfg_info_legacy_copy", legacy = True)
config_info_witness(name = "cfg_info_other_file_tool", payload = "@@//:other.a")
"#,
        ),
    )
    .unwrap();
    let runtime = test_runtime(&root).unwrap();
    let results = [
        "cfg_info",
        "cfg_info_copy",
        "cfg_info_edit",
        "cfg_info_file_tool",
        "cfg_info_legacy",
        "cfg_info_legacy_copy",
        "cfg_info_other_file_tool",
    ]
    .map(|target| request(&runtime, &root, true, target, configured(false)).unwrap());
    let repository = slug_identity_v2::CanonicalRepoName::new("rules_cc+").unwrap();
    let accepted = accepted_native_snapshot(&runtime);
    assert!(matches!(
        accepted
            .repository_results
            .entry_for_repository(&repository)
            .unwrap()
            .result,
        RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            path_policy: VerifiedSelectedRegistryArchive,
            ..
        }),
    ));
    let identity = ProviderId::new(
        "@@rules_cc+//cc/private/toolchain_config:cc_toolchain_config_info.bzl",
        "CcToolchainConfigInfo",
    )
    .unwrap();
    let originals = results.each_ref().map(|result| {
        let providers = result.providers();
        assert_eq!(providers.len(), 3);
        assert!(providers.default_info().unwrap().files().is_empty());
        assert!(providers.output_group_info().is_some());
        let original = providers
            .user(&identity)
            .unwrap()
            .original_origin()
            .unwrap();
        let PublishedNode::Provider(provider) = original.node() else {
            panic!("expected an ordinary frozen CcToolchainConfigInfo provider");
        };
        assert!(original.original_slot().is_some());
        assert_eq!(provider.names.len(), 15);
        original
    });
    assert!(originals[0].publication_eq(originals[1]));
    assert!(!originals[0].publication_eq(originals[2]));

    let snapshots = results.each_ref().map(|result| {
        let snapshot = PublishedValueArenaBuilder::new()
            .snapshot_owner_dependency_providers(result.providers())
            .unwrap();
        assert!(snapshot.requires_original_witness());
        snapshot
    });

    const WORK: usize = 262_144;
    const BYTES: usize = 8 << 20;
    // Isolate the frozen alias change from independent native default/group rows.
    let run_original_graph = |rows: &[&PublishedValueRef]| {
        let mut budget = WitnessBudget::new(WORK, BYTES);
        let result = closed_original_graph_witness(rows, &mut budget, 4096, 1 << 20);
        let (work, bytes) = budget.remaining();
        (result, WORK - work, BYTES - bytes)
    };
    let original_graph = |rows: &[&PublishedValueRef]| run_original_graph(rows).0;
    assert_ne!(
        original_graph(&[originals[0], originals[0]]).unwrap(),
        original_graph(&[originals[0], originals[1]]).unwrap(),
    );
    assert_ne!(
        original_graph(&[originals[0]]).unwrap(),
        original_graph(&[originals[2]]).unwrap()
    );
    assert!(originals[4].publication_eq(originals[5]));
    let [shared, separate] = [[originals[4], originals[4]], [originals[4], originals[5]]]
        .map(|rows| run_original_graph(&rows));
    for (name, (result, work, bytes)) in [("shared", &shared), ("separate", &separate)] {
        let outcome = match result {
            Ok(_) => "proved",
            Err(WitnessError::Limit) => "limit",
            Err(error) => panic!("unexpected legacy ConfigInfo refusal: {error:?}"),
        };
        println!("legacy ConfigInfo {name} {outcome} work={work} bytes={bytes}");
    }
    if let (Ok(shared), Ok(separate)) = (shared.0, separate.0) {
        assert_ne!(shared, separate);
    }

    let capture = |rows: &[&OwnerDependencyProviderWitnesses], work| {
        let mut budget = WitnessBudget::new(work, BYTES);
        let mut writer = WitnessWriter::new(&mut budget, b"pinned-cc-config-info-test")?;
        write_mixed_source_dependency_values(
            &mut writer,
            rows.iter().copied().map(|row| (row, None)),
            &AnalysisValue::tuple(Vec::new()),
            rows.len(),
            4096,
            1 << 20,
        )?;
        let digest = writer.finish();
        Ok::<_, WitnessError>((digest, work - budget.remaining().0))
    };
    let shared = [&snapshots[0], &snapshots[0]];
    let (digest, spent) = capture(&shared, WORK).unwrap();
    assert_eq!(capture(&shared, spent), Ok((digest, spent)));
    assert_eq!(capture(&shared, spent - 1), Err(WitnessError::Limit));
    assert_eq!(
        capture(&[&snapshots[0]], WORK).unwrap().0,
        capture(&[&snapshots[1]], WORK).unwrap().0,
    );
    assert_ne!(
        digest,
        capture(&[&snapshots[0], &snapshots[1]], WORK).unwrap().0
    );
    assert_ne!(
        capture(&[&snapshots[0]], WORK).unwrap().0,
        capture(&[&snapshots[2]], WORK).unwrap().0,
    );
    let provider_field = |value: &PublishedValueRef, name| {
        let PublishedNode::Provider(provider) = value.node() else {
            panic!("expected a frozen toolchain configuration provider");
        };
        let index = provider.names.field_index(name).unwrap();
        let edge = value.arena().edges(provider.values).unwrap().get(index).unwrap();
        value.arena().resolve(edge).unwrap()
    };
    let single_member = |value: &PublishedValueRef| {
        let PublishedNode::List(edges) = value.node() else {
            panic!("expected a frozen toolchain configuration list");
        };
        let edges = value.arena().edges(*edges).unwrap();
        assert_eq!(edges.len(), 1);
        value.arena().resolve(edges.get(0).unwrap()).unwrap()
    };
    for (index, label) in [(3, "@@//:header.h"), (6, "@@//:other.a")] {
        let action = single_member(&provider_field(originals[index], "_action_configs_DO_NOT_USE"));
        let tool = single_member(&provider_field(&action, "tools"));
        let file = provider_field(&tool, "tool");
        assert!(file.original_slot().is_some());
        let value = match file.node() {
            PublishedNode::SourceArtifact(file_row) => file.arena().source_artifact(file_row).unwrap(),
            PublishedNode::Native(atom) => atom.value(),
            _ => panic!("expected the exact authored File-valued tool"),
        };
        assert!(matches!(
            value.kind(),
            AnalysisValueKind::Artifact(slug_build_api_v2::AnalysisArtifact::Source(actual))
                if actual == &CanonicalLabel::parse(label).unwrap()
        ));
    }

    // The independently materialized files have identical bytes and retain
    // different source labels in the otherwise identical ToolInfo bodies.
    assert_eq!(fs::read(root.join("header.h")).unwrap(), fs::read(root.join("other.a")).unwrap());
    assert!(!originals[3].publication_eq(originals[6]));
    let (file_digest, file_spent) = capture(&[&snapshots[3]], WORK).unwrap();
    assert_eq!(capture(&[&snapshots[3]], file_spent), Ok((file_digest, file_spent)));
    assert_eq!(capture(&[&snapshots[3]], file_spent - 1), Err(WitnessError::Limit));
    assert_ne!(file_digest, capture(&[&snapshots[0]], WORK).unwrap().0);
    assert_ne!(file_digest, capture(&[&snapshots[6]], WORK).unwrap().0);
    drop((runtime, accepted, snapshots, results));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn original_rust_callback_publishes_aliases_invokes_fresh_consumers_and_restores_imports() {
    for observed in [false, true] {
        prove_callback_mode(observed);
    }
}

#[test]
fn original_rust_callback_legacy_publishes_aliases_invokes_fresh_consumers_and_restores_imports() {
    prove_callback_mode(false);
}

#[test]
fn original_rust_callback_observed_publishes_aliases_invokes_fresh_consumers_and_restores_imports()
{
    prove_callback_mode(true);
}

#[test]
fn cquery_allocator_libraries_preserves_real_stdlib_payloads_and_aliases() {
    use crate::runtime::configured_receipt::cc_info_receipt_for_test;

    let (root, _archives) = workspace();
    let probe = r#"
# The retained Rust toolchain calls original C++ functions from this closure.
load('@rules_cc//cc/common:cc_common.bzl', _cc_common = 'cc_common')
load('@rules_cc//cc/common:cc_info.bzl', 'CcInfo')
load(':providers.bzl', 'AllocatorLibrariesImplInfo', 'AllocatorLibrariesInfo')

def _probe(ctx):
    make = ctx.attr.dep[platform_common.ToolchainInfo].make_libstd_and_allocator_ccinfo
    archive = ctx.actions.declare_file('receipt-allocator.a')
    ctx.actions.write(archive, 'fixture archive')
    allocator = AllocatorLibrariesImplInfo(static_archive = archive)
    arg = struct(allocator_libraries_impl_info = allocator)
    std = make(ctx.label, ctx.actions, arg, 'std')
    other = make(ctx.label, ctx.actions, arg, 'std') if ctx.attr.mode == 'split' else std
    nostd = make(ctx.label, ctx.actions, arg, 'no_std_with_alloc')
    return [
        AllocatorLibrariesInfo(
            allocator_library = std if ctx.attr.mode == 'invalid' else allocator,
            global_allocator_library = None,
            libstd_and_allocator_ccinfo = std,
            libstd_and_global_allocator_ccinfo = other,
            nostd_and_global_allocator_ccinfo = nostd,
        ),
        std,
    ]

allocator_probe = rule(implementation = _probe, attrs = {
    'dep': attr.label(),
    'mode': attr.string(),
}, provides = [AllocatorLibrariesInfo, CcInfo], exec_groups = {'cpp_link': exec_group()})
"#;
    fs::write(
        root.join("rules_rust/rust/private/allocator_receipt_probe.bzl"),
        probe,
    )
    .unwrap();
    let build = root.join("rules_rust/BUILD.bazel");
    let original = fs::read_to_string(&build).unwrap();
    let runtime = test_runtime(&root).unwrap();
    let capture = |mode| {
        fs::write(
            &build,
            format!(
                "load('//rust/private:allocator_receipt_probe.bzl','allocator_probe')\n{original}\nallocator_probe(name='receipt',dep=':nested',mode='{mode}')\n",
            ),
        )
        .unwrap();
        request(&runtime, &root, true, "receipt", configured(false)).unwrap()
    };
    let providers = |result: &ConfiguredNodeResult| {
        let find = |source, name| {
            result
                .providers()
                .occurrences()
                .find(|value| {
                    value
                        .identity()
                        .user_id()
                        .is_some_and(|id| id.source_label() == source && id.exported_name() == name)
                })
                .unwrap()
                .clone()
        };
        (
            find(
                "@@rules_rust+//rust/private:providers.bzl",
                "AllocatorLibrariesInfo",
            ),
            find("@@rules_cc+//cc/private:cc_info.bzl", "CcInfo"),
        )
    };
    let first = capture("shared");
    let config = first.configured_target_key().unwrap();
    let (outer, cc_info) = providers(&first);
    assert!(outer.original_origin().is_some());
    let (split, split_cc_info) = providers(&capture("split"));
    let (invalid, _) = providers(&capture("invalid"));
    let budget = (8192, 65536);
    let capture_receipt = |rows: &[(u32, &ProviderOccurrence)]| {
        cc_info_receipt_for_test(rows, Some(config), budget)
    };
    let (first, status) = capture_receipt(&[(4, &outer), (5, &cc_info)]);
    assert_eq!(status, [Ok(()), Ok(())]);
    for (allocator, cc_info) in [(&split, &split_cc_info), (&outer, &split_cc_info)] {
        let (changed, status) = capture_receipt(&[(4, allocator), (5, cc_info)]);
        assert_eq!(status, [Ok(()), Ok(())]);
        assert_ne!(changed[0], first[0]);
        assert_eq!(changed[1], first[1]);
    }
    let (after_refusal, status) = capture_receipt(&[(2, &invalid), (4, &outer), (5, &cc_info)]);
    assert_eq!(
        status,
        [
            Err("allocator_libraries_unadmitted_payload"),
            Ok(()),
            Ok(())
        ]
    );
    assert_eq!(after_refusal, first);
    let (restored, restored_cc_info) = providers(&capture("shared"));
    assert_eq!(
        capture_receipt(&[(4, &restored), (5, &restored_cc_info)]).0,
        first
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn aquery_pinned_plain_file_depset_owner_keeps_shared_inputs_and_providers() {
    use crate::runtime::aquery_receipt::file_depset_owner_for_test;
    use slug_query_v2::receipt::GraphReceiptError;
    use slug_query_v2::receipt::GraphReceiptLimit;

    let (root, _archives) = workspace();
    fs::write(
        root.join("rules_rust/plain_flags_proof.bzl"),
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../slug_analysis_v2/tests/rustc_map_each/subject.bzl")),
    ).unwrap();
    let files = ["lib.rs", "flag_a", "flag_b", "flag_c", "flag_d", "flag_e"];
    for file in files {
        fs::write(root.join(file), "inert File").unwrap();
    }
    let root_build = root.join("BUILD.bazel");
    let existing = fs::read_to_string(&root_build).unwrap();
    fs::write(&root_build, format!("{existing}\nexports_files({files:?})\n")).unwrap();
    let deps: Vec<_> = files[1..].iter().map(|file| format!("@@//:{file}")).collect();
    let external_build = root.join("rules_rust/BUILD.bazel");
    let existing = fs::read_to_string(&external_build).unwrap();
    let runtime = test_runtime(&root).unwrap();
    let analyze = |mode, cross_order| {
        let cross_order = if cross_order { "True" } else { "False" };
        fs::write(&external_build, format!(
            "load(':plain_flags_proof.bzl', plain_subject='subject')\n{existing}\n\
             plain_subject(name='plain_flags', src='@@//:lib.rs', dependency_files={deps:?}, closed_flags_owner='{mode}', flags_cross_order={cross_order})\n"
        )).unwrap();
        request(&runtime, &root, false, "plain_flags", configured(false)).unwrap()
    };

    let same = analyze("shared", false);
    let argv = same.actions()[0].spawn_spec().unwrap().render_argv().unwrap();
    assert_eq!(
        argv.windows(2).filter(|pair| pair[0] == "--arg-file")
            .map(|pair| pair[1].as_str()).collect::<Vec<_>>(),
        vec!["flag_a", "flag_b", "flag_c"],
    );
    let ample = (8192, 32768);
    let (proved, status, spent_work) = file_depset_owner_for_test(&same, ample);
    let frame = |owner: &ConfiguredNodeResult, limits| {
        let (digest, status, _) = file_depset_owner_for_test(owner, limits);
        (digest, status)
    };
    assert_eq!(status, Ok(()));
    let (baseline, status) = frame(&same, (0, 0));
    assert_eq!(status, Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)));
    let exact = (spent_work, proved.encoded_bytes - baseline.encoded_bytes);
    assert_eq!(frame(&same, exact), (proved, Ok(())));
    assert_eq!(
        frame(&same, (exact.0 - 1, exact.1)),
        (baseline, Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))),
    );
    assert_eq!(
        frame(&same, (exact.0, exact.1 - 1)),
        (baseline, Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))),
    );
    for (mode, cross_order, reason) in [
        ("input_copy", false, "File depset owner alias"),
        ("provider_copy", false, "File depset owner alias"),
        ("extra_group", false, "File depset owner shape"),
        ("shared", true, "File depset authored origin"),
    ] {
        let other = analyze(mode, cross_order);
        assert_eq!(other.actions()[0].spawn_spec().unwrap().render_argv().unwrap(), argv);
        assert_eq!(
            frame(&other, ample),
            (baseline, Err(GraphReceiptError::Unsupported(reason))),
        );
    }
    let restored = analyze("shared", false);
    assert_eq!(frame(&restored, exact), (proved, Ok(())));
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cquery_dep_info_proves_real_joint_rust_dependency_graph() {
    use slug_build_api_v2::AnalysisDepsetSuccessor;
    use slug_build_api_v2::published_value::SealedOccurrenceResolver;

    use crate::runtime::configured_receipt::cc_info_receipt_for_test;
    use crate::runtime::configured_receipt::cquery_baseline_payload_receipt_for_test;
    use crate::runtime::configured_receipt::cquery_direct_crates_for_test;
    use crate::runtime::configured_receipt::cquery_late_build_infos_for_test;

    let (root, _archives) = workspace();
    let rules = r#"
load('@@rules_cc+//cc/private:receipt_mapper.bzl', 'owner_alias_name')
load('//rust/private:common.bzl', 'rust_common')
load('//rust/private:rustc.bzl', 'collect_deps')
load('//rust/private:utils.bzl', 'transform_deps')
load('//rust/private:providers.bzl', 'BuildInfo')

def _build(ctx):
    flags = ctx.actions.declare_file('rust-build-flags')
    ctx.actions.write(flags, '--cfg=from_build_info')
    direct = [ctx.file.src]
    transitive = []
    out_dir = None
    if ctx.attr.mode in ['mixed', 'mixed_copy', 'reverse', 'bad_out_dir']:
        tree = ctx.actions.declare_directory('cargo.data')
        ctx.actions.run(outputs = [tree], executable = 'fixture_tool')
        direct = [tree]
        data = ctx.attr.data[DefaultInfo]
        transitive = [data.files, data.default_runfiles.files]
        if ctx.attr.mode == 'reverse':
            transitive = [data.default_runfiles.files, data.files]
        out_dir = flags if ctx.attr.mode == 'bad_out_dir' else tree
    return [BuildInfo(
        compile_data = depset(direct, transitive = transitive),
        dep_env = flags,
        flags = flags,
        link_search_paths = None,
        linker_flags = None,
        out_dir = out_dir,
        rustc_env = None,
    )]

rust_build = rule(implementation = _build, attrs = {
    'src': attr.label(allow_single_file = True, default = '@@//:rustc'),
    'data': attr.label(),
    'mode': attr.string(),
})

def _data(ctx):
    return [DefaultInfo(files = depset(ctx.files.srcs), runfiles = ctx.runfiles(files = ctx.files.runtime))]

rust_build_data = rule(implementation = _data, attrs = {
    'srcs': attr.label_list(allow_files = True),
    'runtime': attr.label_list(allow_files = True),
})

def _group(ctx):
    members = transform_deps(ctx.attr.deps)
    if ctx.attr.mode == 'wrong':
        members = [member.crate_info for member in members]
    elif ctx.attr.mode == 'omitted':
        members = [rust_common.dep_variant_info(
            build_info = member.build_info,
            cc_info = member.cc_info,
            crate_info = member.crate_info,
            dep_info = member.dep_info,
        ) for member in members]
    transitive = [group[rust_common.crate_group_info].dep_variant_infos for group in ctx.attr.groups]
    return [rust_common.crate_group_info(dep_variant_infos = depset(members, transitive = transitive))]

rust_group = rule(implementation = _group, attrs = {
    'deps': attr.label_list(),
    'groups': attr.label_list(),
    'mode': attr.string(),
})

ReceiptEnv = provider(fields = ['value'])

def _receipt_env(ctx):
    env = {'first': 'one', 'second': 'two'}
    if ctx.attr.mode == 'reordered':
        env = {'second': 'two', 'first': 'one'}
    elif ctx.attr.mode == 'changed':
        env['second'] = 'changed'
    elif ctx.attr.mode == 'wrong_type':
        env['second'] = False
    return [ReceiptEnv(value = env)]

rust_env = rule(implementation = _receipt_env, attrs = {'mode': attr.string()})

def _impl(ctx):
    variants = transform_deps(ctx.attr.deps)
    env = {}
    if ctx.attr.receipt_env:
        env = ctx.attr.receipt_env[ReceiptEnv].value
    output = ctx.actions.declare_file(ctx.label.name + '.rlib')
    ctx.actions.write(output, 'fixture')
    crate = rust_common.create_crate_info(
        owner = ctx.label,
        name = ctx.label.name,
        type = 'rlib',
        edition = '2021',
        root = ctx.file.src,
        output = output,
        aliases = ctx.attr.aliases,
        compile_data = depset(),
        compile_data_targets = depset([ctx.attr.receipt_input]) if ctx.attr.receipt_input else depset(),
        deps = depset(variants),
        is_test = False,
        proc_macro_deps = depset(),
        rustc_env = env,
        srcs = depset([ctx.file.src]),
    )
    deps, build, _ = collect_deps(variants, [], ctx.attr.aliases)
    providers = [crate, deps, DefaultInfo(files = depset([output]))]
    if build:
        if ctx.attr.copy_build:
            build = BuildInfo(
                compile_data = build.compile_data,
                dep_env = build.dep_env,
                flags = build.flags,
                link_search_paths = build.link_search_paths,
                linker_flags = build.linker_flags,
                out_dir = build.out_dir,
                rustc_env = build.rustc_env,
            )
        providers.append(build)
    if ctx.attr.group:
        group = ctx.attr.group[rust_common.crate_group_info]
        if ctx.attr.copy_group:
            group = rust_common.crate_group_info(dep_variant_infos = group.dep_variant_infos)
        providers.append(group)
    return providers

# Retain both a selected CrateInfo and the same provider as an actual direct
# crate generated by the pinned transform_deps/collect_deps functions.
WholeCrateControls = provider(fields = ['independent', 'local_mapper'])

# Both maps are frozen with the loaded module. The local CrateInfo
# constructors can then be used as immutable leaves by collect_deps.
_SHARED_ENV = {'first': 'one', 'second': 'two'}
_SPLIT_ENV = dict(_SHARED_ENV)

def _owner_alias_name(crate):
    return crate.name

def _whole(ctx):
    crate = ctx.attr.dep[rust_common.crate_info]
    variants = transform_deps([ctx.attr.dep])
    if ctx.attr.env_alias:
        peer = _SPLIT_ENV if ctx.attr.env_alias == 'split' else _SHARED_ENV
        prototype = variants[0]
        variants = []
        for name, env in [('env_left', _SHARED_ENV), ('env_right', peer)]:
            fields = {name: getattr(crate, name) for name in dir(crate)}
            fields['name'] = name
            fields['rustc_env'] = env
            variants.append(rust_common.dep_variant_info(
                build_info = prototype.build_info,
                cc_info = prototype.cc_info,
                crate_group_info = prototype.crate_group_info,
                crate_info = rust_common.create_crate_info(**fields),
                dep_info = prototype.dep_info,
            ))
        deps, _, _ = collect_deps(variants, [], {})
        return [deps]
    deps, _, _ = collect_deps(variants, [], {})
    independent = rust_common.create_crate_info(**{name: getattr(crate, name) for name in dir(crate)})
    controls = {'independent': independent}
    if ctx.attr.owner_file_roots:
        controls['local_mapper'] = _owner_alias_name
    result = [crate, deps, WholeCrateControls(**controls)]
    if ctx.attr.owner_file_roots:
        files = depset([crate.output])
        args = ctx.actions.args()
        args.add_all(deps.direct_crates, map_each = owner_alias_name)
        output = ctx.actions.declare_file(ctx.label.name + '.owner')
        ctx.actions.run(executable = 'fixture_tool', arguments = [args], inputs = files, outputs = [output])
        result.extend([DefaultInfo(files = files), OutputGroupInfo(owner_files = files)])
    return result

rust_whole = rule(implementation = _whole, attrs = {
    'dep': attr.label(),
    'env_alias': attr.string(),
    'owner_file_roots': attr.bool(),
})

rust_receipt = rule(implementation = _impl, attrs = {
    'src': attr.label(allow_single_file = True, default = '@@//:rustc'),
    'deps': attr.label_list(),
    'aliases': attr.label_keyed_string_dict(),
    'receipt_input': attr.label(allow_files = True),
    'receipt_env': attr.label(providers = [ReceiptEnv]),
    'copy_build': attr.bool(),
    'group': attr.label(),
    'copy_group': attr.bool(),
})
"#;
    fs::write(root.join("rules_rust/rust_receipt.bzl"), rules).unwrap();
    let build = root.join("rules_rust/BUILD.bazel");
    let original = fs::read_to_string(&build).unwrap();
    let runtime = test_runtime(&root).unwrap();
    let analyze_with_env = |alias: &str, input: Option<&str>, build_mode: &str, env_mode: &str| {
        let input = input.map_or_else(String::new, |label| format!(", receipt_input='{label}'"));
        let environment = if env_mode.is_empty() {
            ""
        } else {
            ", receipt_env=':receipt_env'"
        };
        let copy_build = if matches!(build_mode, "copy" | "mixed_copy") {
            "True"
        } else {
            "False"
        };
        let build_dep = if build_mode.is_empty() {
            ""
        } else {
            ", ':receipt_build'"
        };
        fs::write(&build, format!(
            "load(':rust_receipt.bzl', 'rust_receipt', 'rust_build', 'rust_build_data', 'rust_whole', 'rust_env')\n{original}\n\
             rust_build_data(name='receipt_build_data', srcs=['@@//:rustc', '@@//:rustdoc'], runtime=['@@//:rustc_lib', '@@//:header.h'])\n\
             rust_build(name='receipt_build', mode='{build_mode}', data=':receipt_build_data')\n\
             rust_env(name='receipt_env', mode='{env_mode}')\n\
             rust_receipt(name='receipt_leaf'{input}{environment})\n\
             rust_receipt(name='receipt_other'{environment})\n\
             rust_receipt(name='receipt_middle', deps=[':receipt_leaf', ':receipt_other'{build_dep}])\n\
             rust_receipt(name='receipt_top', deps=[':receipt_middle'{build_dep}], aliases={{':receipt_middle': '{alias}'}}, copy_build={copy_build})\n\
             rust_whole(name='receipt_whole', dep=':receipt_middle')\n\
             rust_whole(name='receipt_whole_leaf', dep=':receipt_leaf', owner_file_roots=True)\n\
             rust_whole(name='receipt_env_shared', dep=':receipt_middle', env_alias='shared')\n\
             rust_whole(name='receipt_env_split', dep=':receipt_middle', env_alias='split')\n",
        )).unwrap();
        request(&runtime, &root, true, "receipt_top", configured(false)).unwrap()
    };
    let analyze = |alias, input, build_mode| analyze_with_env(alias, input, build_mode, "");
    let selected = |target: &ConfiguredNodeResult, name: &str| {
        target
            .providers()
            .occurrences()
            .find(|provider| {
                provider.identity().user_id().is_some_and(|id| {
                    id.source_label() == "@@rules_rust+//rust/private:providers.bzl"
                        && id.exported_name() == name
                })
            })
            .unwrap()
            .clone()
    };
    let result = analyze("renamed", None, "");
    let config = result.configured_target_key().unwrap();
    let first = selected(&result, "DepInfo");
    let capture = |providers: &[(u32, &ProviderOccurrence)]| {
        cc_info_receipt_for_test(providers, Some(config), (8192, 65536))
    };
    let (expected, status) = capture(&[(4, &first)]);
    assert_eq!(status, [Ok(())]);

    // Exercise both provider-valued operand shapes through the pinned
    // collect_deps code on a real leaf with a native registered output.
    {
        use slug_build_api_v2::AnalysisArtifact;
        use slug_build_api_v2::RetainedArgsInputs;
        use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
        use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
        use slug_build_api_v2::published_value::AuthoredFileDepset;
        use slug_build_api_v2::published_value::closed_original_graph_with_file_depsets;

        let leaf = request(
            &runtime,
            &root,
            true,
            "receipt_whole_leaf",
            configured(false),
        )
        .unwrap();
        let crate_info = selected(&leaf, "CrateInfo");
        let dep_info = selected(&leaf, "DepInfo");
        let operands = ["direct_crates", "transitive_crates"].map(|name| {
            let value = dep_info.field(name).unwrap();
            let RetainedArgsInputs::PublishedDepset(operand) =
                RetainedArgsInputs::from_projected_depset(value.clone()).unwrap()
            else {
                panic!("pinned collect_deps lost an operand's sealed origin");
            };
            operand
        });
        let files = ["root", "output"].map(|name| {
            let AnalysisValueKind::Artifact(file) = crate_info.field(name).unwrap().kind() else {
                panic!("pinned CrateInfo File field");
            };
            file
        });
        let mut seen = [false; 2];
        closed_original_graph_with_file_depsets(
            &[crate_info.original_origin().unwrap()],
            &operands
                .each_ref()
                .map(AuthoredFileDepset::PublishedRustCrates),
            |file, budget| {
                budget.charge(files.len(), 0)?;
                let index = files
                    .iter()
                    .position(|expected| *expected == file)
                    .ok_or(WitnessError::Unsupported)?;
                seen[index] = true;
                Ok(())
            },
            &mut WitnessBudget::new(16_384, 1 << 20),
            128,
            64,
            64 << 10,
            |_, _| Err(WitnessError::Unsupported),
            |_, _| Err(WitnessError::Unsupported),
        )
        .unwrap();
        assert_eq!(seen, [true, true]);

        // The real pinned CrateInfo/AliasableDepInfo operand and compiled map_each
        // share the same codec as the configured provider and Spawn File roots.
        // The unrelated WholeCrateControls root remains outside this fragment.
        use slug_build_api_v2::ProviderValue;
        use slug_build_api_v2::RetainedArgCall;
        use slug_build_api_v2::RetainedCommandLineSegment;
        use slug_build_api_v2::RetainedVectorSource;
        use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
        use slug_build_api_v2::published_value::FunctionEvaluationOwner;
        use slug_build_api_v2::published_value::closed_original_graph_with_bzl_callables;
        use slug_build_api_v2::published_value::observe_compact_closed_original_graph_with_sealed_file_depsets;
        use slug_build_api_v2::published_value::observe_compact_sealed_file_graph_with_bzl_callables;
        use slug_loading_v2::function_owner::configured_callable_source_witness;
        use slug_loading_v2::function_owner::write_configured_bzl_owner;

        use slug_build_api_v2::AnalysisDepset;
        use slug_build_api_v2::AnalysisDepsetSuccessor;
        use slug_build_api_v2::ArtifactInputSource;
        use slug_build_api_v2::ArtifactInputs;
        use slug_build_api_v2::RetainedArtifactInputs;

        let mapper_owner = |owner: &FunctionEvaluationOwner, budget: &mut WitnessBudget| {
            let mut writer = WitnessWriter::new(budget, b"slug-authored-file-owner-test-v1")?;
            write_configured_bzl_owner(&mut writer, owner)?;
            Ok(writer.finish())
        };
        let local = field(&leaf, "local_mapper").original_origin().unwrap();
        let PublishedNode::Function(local_function) = local.node() else {
            panic!("the local negative must retain a compiled Def");
        };
        assert!(local_function.code.source.data().root.source.archive_coordinate().is_none());
        assert_eq!(
            closed_original_graph_with_bzl_callables(
                &[local],
                &mut WitnessBudget::new(16_384, 1 << 20),
                32,
                64 << 10,
                mapper_owner,
                configured_callable_source_witness,
            ),
            Err(WitnessError::Unsupported),
        );

        let prove = |budget: &mut WitnessBudget, inputs: Option<&ArtifactInputs>, mutate| {
            let configured = &leaf;
            let selected = &crate_info;
            let [action] = configured.actions() else {
                panic!("pinned owner fixture has one Spawn");
            };
            let spawn = action.spawn_spec().unwrap();
            let [RetainedCommandLineSegment::ArgsSnapshot(snapshot)] = spawn.command_line().segments()
            else {
                panic!("one retained Args snapshot");
            };
            let [call @ RetainedArgCall::AddAll(vector)] = snapshot.recipe().calls() else {
                panic!("one compiled provider-valued map_each");
            };
            let RetainedVectorSource::Mapped { inputs: operand, mapper, .. } = vector.source()
            else { panic!("compiled map_each was lost") };
            let PublishedNode::Function(function) = mapper.published_callable().node()
            else { panic!("the archive must supply a compiled Def") };
            assert!(matches!(
                function.code.source.data().root.source.archive_coordinate(),
                Some((repo, path)) if repo.as_str() == "rules_cc+"
                    && path == Path::new("cc/private/receipt_mapper.bzl")
            ));
            let altered;
            let call = if mutate {
                altered = RetainedArgCall::AddAll(slug_build_api_v2::RetainedVectorArg::new(
                    slug_build_api_v2::RetainedVectorSource::Mapped {
                        inputs: operand.clone(),
                        mapper: mapper.clone(),
                        registration_location: Some("changed registration".into()),
                    },
                    vector.options().clone(),
                ));
                &altered
            } else {
                call
            };
            let groups = configured.providers().iter().find_map(|(_, provider)| match provider {
                ProviderValue::OutputGroupInfo(groups) => Some(groups),
                _ => None,
            }).unwrap();
            let action_inputs = match inputs {
                Some(inputs) => inputs,
                None => spawn.inputs(),
            };
            closed_original_graph_with_file_depsets(
                &[selected.original_origin().unwrap()],
                &[
                    AuthoredFileDepset::DefaultInfo(configured.providers().default_info().unwrap()),
                    AuthoredFileDepset::OutputGroups(groups),
                    AuthoredFileDepset::SpawnInputs(action_inputs),
                    AuthoredFileDepset::MappedCall(call),
                ],
                |file, budget| {
                    budget.charge(files.len(), 0)?;
                    files.contains(&file).then_some(()).ok_or(WitnessError::Unsupported)
                },
                budget,
                256,
                64,
                128 << 10,
                mapper_owner,
                configured_callable_source_witness,
            )
        };
        let default = leaf.providers().default_info().unwrap();
        let spawn = leaf.actions()[0].spawn_spec().unwrap();
        let [RetainedCommandLineSegment::ArgsSnapshot(snapshot)] = spawn.command_line().segments()
        else {
            panic!("one retained Args snapshot");
        };
        let [RetainedArgCall::AddAll(vector)] = snapshot.recipe().calls() else {
            panic!("one compiled provider-valued map_each");
        };
        let RetainedVectorSource::Mapped { mapper, .. } = vector.source() else {
            panic!("compiled map_each was lost");
        };
        let callable = mapper.published_callable();
        let crate_root = crate_info.original_origin().unwrap();
        let PublishedNode::Provider(provider) = crate_root.node() else { unreachable!() };
        let output_index = provider.names.iter().position(|name| name.as_str() == "output").unwrap();
        let edge = crate_root.arena().edges(provider.values).unwrap().get(output_index).unwrap();
        let file = crate_root.arena().resolve(edge).unwrap();
        let verify_file = |file: &AnalysisArtifact, budget: &mut WitnessBudget| {
            budget.charge(files.len(), 0)?;
            files.contains(&file).then_some(()).ok_or(WitnessError::Unsupported)
        };
        let compact = |root, admit_file, budget: &mut WitnessBudget| {
            observe_compact_sealed_file_graph_with_bzl_callables(
                &[root, &file], budget, 64, 64, 128 << 10,
                |file, budget| {
                    if admit_file { verify_file(file, budget) } else { Err(WitnessError::Unsupported) }
                },
                mapper_owner, configured_callable_source_witness, &mut |_| {},
            )
        };
        let offer = (65_536, 2 << 20);
        let mut budget = WitnessBudget::new(offer.0, offer.1);
        let digest = compact(callable, true, &mut budget).unwrap();
        let (left_work, left_bytes) = budget.remaining();
        let used = (offer.0 - left_work, offer.1 - left_bytes);
        assert_eq!(compact(callable, true, &mut WitnessBudget::new(used.0, used.1)), Ok(digest));
        assert_eq!(
            compact(callable, true, &mut WitnessBudget::new(used.0 - 1, used.1)),
            Err(WitnessError::Limit),
        );
        for (root, admit_file) in [(local, true), (callable, false)] {
            assert_eq!(
                compact(root, admit_file, &mut WitnessBudget::new(offer.0, offer.1)),
                Err(WitnessError::Unsupported),
            );
        }
        assert_eq!(
            observe_compact_closed_original_graph_with_sealed_file_depsets(
                &[callable, &file], &mut WitnessBudget::new(offer.0, offer.1), 64, 64, 128 << 10,
                verify_file, &mut |_| {},
            ),
            Err(WitnessError::Unsupported),
        );
        let [ArtifactInputSource::Depset(inputs)] = spawn.inputs().sources() else {
            panic!("configured action lost the native File DAG");
        };
        assert!(spawn.render_argv().unwrap().iter().any(|word| word == "receipt_leaf"));
        let native = inputs.retained_depset();
        assert_eq!(native.node_identity(), default.files().node_identity());
        let mut successors = native.successors();
        let Some(AnalysisDepsetSuccessor::Direct(value)) = successors.next() else {
            panic!("expected exact File successor");
        };
        assert_eq!(successors.len(), 0);
        let independent = AnalysisDepset::new(native.order(), vec![value.clone()], vec![]).unwrap();
        assert_ne!(native.node_identity(), independent.node_identity());
        let independent_inputs = ArtifactInputs::new(vec![
            ArtifactInputSource::Depset(RetainedArtifactInputs::new(independent).unwrap()),
        ]);

        let ample = (1 << 20, 16 << 20);
        let mut measured = WitnessBudget::new(ample.0, ample.1);
        let witness = prove(&mut measured, None, false).unwrap();
        let used = (ample.0 - measured.remaining().0, ample.1 - measured.remaining().1);
        assert_eq!(prove(&mut WitnessBudget::new(used.0, used.1), None, false), Ok(witness));
        assert_eq!(
            prove(&mut WitnessBudget::new(used.0 - 1, used.1), None, false),
            Err(WitnessError::Limit),
        );
        assert_eq!(
            prove(&mut WitnessBudget::new(used.0, used.1 - 1), None, false),
            Err(WitnessError::Limit),
        );
        assert_ne!(prove(&mut WitnessBudget::new(ample.0, ample.1), None, true).unwrap(), witness);
        assert_ne!(
            prove(&mut WitnessBudget::new(ample.0, ample.1), Some(&independent_inputs), false).unwrap(),
            witness,
        );
    }

    let whole = request(&runtime, &root, true, "receipt_whole", configured(false)).unwrap();
    let whole_crate = selected(&whole, "CrateInfo");
    let whole_deps = selected(&whole, "DepInfo");
    let AnalysisValueKind::Depset(direct) = whole_deps.field("direct_crates").unwrap().kind()
    else {
        panic!("pinned collect_deps direct crates");
    };
    let AnalysisValueKind::Provider(aliased) = direct.singleton_value().unwrap().kind() else {
        panic!("pinned AliasableDepInfo");
    };
    let AnalysisValueKind::Provider(nested) = aliased.field("dep").unwrap().kind() else {
        panic!("pinned alias's CrateInfo");
    };
    assert!(
        whole_crate
            .original_origin()
            .unwrap()
            .same_original(nested.original_origin().unwrap())
    );
    let AnalysisValueKind::Provider(independent) = field(&whole, "independent").kind() else {
        panic!("independent pinned CrateInfo copy");
    };
    assert_eq!(&whole_crate, independent);
    assert!(
        !whole_crate
            .original_origin()
            .unwrap()
            .same_original(independent.original_origin().unwrap())
    );

    // The pinned create_crate_info supplies extra_named_deps for these rules.
    // The evaluator canonicalizes its depset occurrence by order, while each
    // independently evaluated configured target has its own frozen wrapper.
    let foreign_crate = selected(&result, "CrateInfo");
    let [earlier_extra, nested_extra, foreign_extra] =
        [&whole_crate, nested, &foreign_crate].map(|provider| {
            let root = provider.original_origin().unwrap();
            let PublishedNode::Provider(raw) = root.node() else {
                panic!("pinned CrateInfo original");
            };
            let field = raw.names.field_index("extra_named_deps").unwrap();
            let edges = root.arena().edges(raw.values).unwrap();
            let extra = root.arena().resolve(edges.get(field).unwrap()).unwrap();
            let PublishedNode::Depset(set) = extra.node() else {
                panic!("pinned extra_named_deps is a sealed depset");
            };
            assert_eq!(set.order, slug_build_api_v2::DepsetOrder::Default);
            assert_eq!(set.element_type, slug_build_api_v2::AnalysisValueType::Empty);
            assert_eq!(set.depth, 0);
            assert!(extra.arena().depset_inputs(set).unwrap().is_empty());
            extra
        });
    let PublishedNode::Depset(earlier_set) = earlier_extra.node() else {
        unreachable!("checked empty depset");
    };
    let mut originals = SealedOccurrenceResolver::new(512, 65_536, 1 << 20).unwrap();
    let earlier_alias = originals.identify(&earlier_extra).unwrap().unwrap();
    let checkpoint = originals.ordinal_checkpoint();
    let resolver_work = originals.remaining_work();
    let existing = |value: &slug_build_api_v2::PublishedValueRef| {
        let PublishedNode::Depset(set) = value.node() else {
            unreachable!("checked empty depset");
        };
        // Both callers pass this half of the join. Only the nested selected
        // field can also refer to the prior frozen alias without assigning one.
        assert!(earlier_set.occurrence.shares_with(&set.occurrence));
        let mut probe_work = 8192usize;
        originals
            .existing_resolved_ordinal_with_work(value, |work| {
                probe_work = probe_work.checked_sub(work).ok_or(
                    slug_build_api_v2::published_value::PublishedValueError::Limit("fixture probes"),
                )?;
                Ok(())
            })
            .unwrap()
    };
    assert_eq!(existing(&nested_extra), Some(earlier_alias));
    assert_eq!(existing(&foreign_extra), None);
    assert_eq!(originals.ordinal_checkpoint(), checkpoint);
    assert_eq!(originals.remaining_work(), resolver_work);
    let foreign_alias = originals.identify(&foreign_extra).unwrap().unwrap();
    assert_ne!(foreign_alias, earlier_alias);

    let joint_only = [(4, &whole_deps)];
    let (initial, statuses) = capture(&joint_only);
    assert_eq!(statuses, [Ok(())]);
    let budget = (initial[0].visits + 3, initial[0].encoded_bytes + 28);
    // The outer section header and trailer are pre-paid, as in production.
    let (empty, _) = capture(&[]);
    let budget = (
        budget.0 - empty[0].visits,
        budget.1 - empty[0].encoded_bytes,
    );
    let complete_rows = [(4, &whole_deps), (5, &whole_crate)];
    let (whole_receipt, statuses) = cc_info_receipt_for_test(&complete_rows, Some(config), budget);
    assert_eq!(statuses, [Ok(()), Ok(())]);
    assert_eq!(whole_receipt[0].rows, initial[0].rows + 1);
    assert_eq!(whole_receipt[0].visits, initial[0].visits + 3);
    assert_eq!(
        whole_receipt[0].encoded_bytes,
        initial[0].encoded_bytes + 28
    );
    assert_eq!(whole_receipt[1], initial[1]);
    let (after_independent, statuses) = cc_info_receipt_for_test(
        &[(4, &whole_deps), (3, independent), (5, &whole_crate)],
        Some(config),
        budget,
    );
    assert_eq!(
        statuses,
        [
            Ok(()),
            Err("crate_info_original_projection_partial"),
            Ok(())
        ]
    );
    assert_eq!(after_independent, whole_receipt);
    for (short, reason) in [
        ((budget.0 - 1, budget.1), "cc_info_receipt_visit_limit"),
        ((budget.0, budget.1 - 1), "cc_info_receipt_byte_limit"),
    ] {
        let (receipt, statuses) = cc_info_receipt_for_test(
            &[(4, &whole_deps), (5, &whole_crate), (6, &whole_crate)],
            Some(config),
            short,
        );
        assert_eq!(statuses, [Ok(()), Err(reason), Err(reason)]);
        assert_eq!(receipt, initial);
    }
    let (without_joint, statuses) = capture(&[(5, &whole_crate)]);
    assert_eq!(statuses, [Err("crate_info_original_projection_partial")]);
    assert_eq!(without_joint, empty);

    // The independent late lane can prove the selected pinned CrateInfo
    // even when no selected DepInfo owns its definition.
    let direct = |rows: &[(u32, &ProviderOccurrence)], budget| {
        cquery_direct_crates_for_test(rows, config, budget)
    };
    let (one, statuses) = direct(&[(5, &whole_crate)], (8192, 65536));
    assert_eq!(statuses, [Ok(())]);
    let exact = (
        one[0].visits - empty[0].visits,
        one[0].encoded_bytes - empty[0].encoded_bytes,
    );
    assert_eq!(
        direct(&[(5, &whole_crate)], exact),
        (one.clone(), vec![Ok(())]),
    );
    let (refused, statuses) = direct(&[(5, &whole_crate)], (exact.0, exact.1 - 1));
    assert_eq!(statuses, [Err("cc_info_receipt_byte_limit")]);
    assert_eq!(refused, empty);

    // The pinned rule's nonempty Target-keyed aliases remain unadmitted.
    let aliases = selected(&result, "CrateInfo");
    let (after_alias, statuses) = direct(&[(4, &aliases), (5, &whole_crate)], (8192, 65536));
    assert_eq!(statuses, [Err("crate_info_unadmitted_payload"), Ok(())]);
    assert_eq!(after_alias, one);

    let (shared, statuses) = direct(&[(5, &whole_crate), (6, &whole_crate)], (8192, 65536));
    assert_eq!(statuses, [Ok(()), Ok(())]);
    assert_eq!(shared[0].encoded_bytes, one[0].encoded_bytes + 28);
    let (split, statuses) = direct(&[(5, &whole_crate), (6, independent)], (8192, 65536));
    assert_eq!(statuses, [Ok(()), Ok(())]);
    assert_ne!(shared[0].sha256, split[0].sha256);

    let changed = selected(&analyze("different", None, ""), "DepInfo");
    let source = selected(&analyze("renamed", Some("@@//:rustc"), ""), "DepInfo");
    let changed_source = selected(&analyze("renamed", Some("@@//:rustdoc"), ""), "DepInfo");

    // A richer row first in selected order cannot spend the budget reserved
    // for a complete baseline DepInfo and its corresponding CrateInfo link.
    let (baseline, outcomes) = cquery_baseline_payload_receipt_for_test(
        &[(1, &source), (4, &whole_deps), (5, &whole_crate)],
        config,
        budget,
    );
    assert_eq!(
        outcomes,
        [Err("dep_info_extended_shape_deferred"), Ok(()), Ok(())]
    );
    assert_eq!(baseline, whole_receipt);

    let refused = selected(
        &analyze("renamed", Some(":receipt_build_data"), ""),
        "DepInfo",
    );
    let (altered, status) = capture(&[(4, &changed)]);
    assert_eq!(status, [Ok(())]);
    assert_ne!(altered[0], expected[0]);
    assert_eq!(altered[1], expected[1]);
    let (with_source, status) = capture(&[(4, &source)]);
    assert_eq!(status, [Ok(())]);
    assert_ne!(with_source[0], expected[0]);
    assert_eq!(with_source[1], expected[1]);
    let (with_other_source, status) = capture(&[(4, &changed_source)]);
    assert_eq!(status, [Ok(())]);
    assert_ne!(with_other_source[0], with_source[0]);
    assert_eq!(with_other_source[1], with_source[1]);
    let (after_refusal, status) = capture(&[(3, &refused), (4, &source)]);
    assert_eq!(status, [Err("dep_info_configured_target_payload"), Ok(())]);
    assert_eq!(after_refusal, with_source);
    let restored = selected(&analyze("renamed", None, ""), "DepInfo");
    assert_eq!(capture(&[(4, &restored)]), (expected, vec![Ok(())]));

    let alias_fixture = |target, shared| {
        let result = request(&runtime, &root, true, target, configured(false)).unwrap();
        let deps = selected(&result, "DepInfo");
        let AnalysisValueKind::Depset(direct) = deps.field("direct_crates").unwrap().kind() else {
            panic!("pinned collect_deps direct crates");
        };
        let mut occurrences = SealedOccurrenceResolver::new(512, 65_536, 1 << 20).unwrap();
        let mut direct = direct.successors();
        let ordinals = [direct.next().unwrap(), direct.next().unwrap()].map(|input| {
            let AnalysisDepsetSuccessor::Direct(value) = input else {
                panic!("alias fixture has two direct crates");
            };
            let AnalysisValueKind::Provider(alias) = value.kind() else {
                panic!("pinned AliasableDepInfo");
            };
            let AnalysisValueKind::Provider(crate_info) = alias.field("dep").unwrap().kind() else {
                panic!("pinned alias's CrateInfo");
            };
            let original = crate_info.original_origin().unwrap();
            let PublishedNode::Provider(fields) = original.node() else {
                panic!("sealed CrateInfo");
            };
            let edges = original.arena().edges(fields.values).unwrap();
            let slot = fields.names.field_index("rustc_env").unwrap();
            let env = original.arena().resolve(edges.get(slot).unwrap()).unwrap();
            assert!(matches!(env.node(), PublishedNode::Dictionary(_)));
            occurrences.identify(&env).unwrap().unwrap()
        });
        assert!(direct.next().is_none());
        drop(direct);
        assert_eq!(ordinals[0] == ordinals[1], shared, "{target}");
        deps
    };
    let aliased = alias_fixture("receipt_env_shared", true);
    let split = alias_fixture("receipt_env_split", false);
    let (aliased_receipt, status) = capture(&[(4, &aliased)]);
    assert_eq!(status, [Ok(())]);
    let (split_receipt, status) = capture(&[(4, &split)]);
    assert_eq!(status, [Ok(())]);
    assert_ne!(split_receipt[0], aliased_receipt[0]);
    assert_eq!(split_receipt[1], aliased_receipt[1]);

    let env_provider = |mode| selected(&analyze_with_env("renamed", None, "", mode), "DepInfo");
    let shared = env_provider("shared");
    let (shared_receipt, status) = capture(&[(4, &shared)]);
    assert_eq!(status, [Ok(())]);
    for mode in ["reordered", "changed"] {
        let altered = env_provider(mode);
        let (receipt, status) = capture(&[(4, &altered)]);
        assert_eq!(status, [Ok(())]);
        assert_ne!(receipt[0], shared_receipt[0], "{mode}");
        assert_eq!(receipt[1], shared_receipt[1], "{mode}");
    }
    let wrong_type = env_provider("wrong_type");
    let (after_refusal, status) = capture(&[(3, &wrong_type), (4, &shared)]);
    assert_eq!(status, [Err("dep_info_unadmitted_child_role"), Ok(())]);
    assert_eq!(after_refusal, shared_receipt);
    assert_eq!(
        capture(&[(4, &env_provider("shared"))]),
        (shared_receipt, vec![Ok(())])
    );

    let built = analyze("renamed", None, "direct");
    let build_info = selected(&built, "BuildInfo");
    let dep_info = selected(&built, "DepInfo");
    let (joint, status) = capture(&[(4, &build_info), (5, &dep_info)]);
    assert_eq!(status, [Ok(()), Ok(())]);
    let copied = analyze("renamed", None, "copy");
    let copied_build = selected(&copied, "BuildInfo");
    let copied_deps = selected(&copied, "DepInfo");
    let (split, status) = capture(&[(4, &copied_build), (5, &copied_deps)]);
    assert_eq!(status, [Ok(()), Ok(())]);
    assert_ne!(split[0], joint[0]);
    assert_eq!(split[1], joint[1]);

    let mixed = analyze("renamed", None, "mixed");
    let mixed_build = selected(&mixed, "BuildInfo");
    let mixed_deps = selected(&mixed, "DepInfo");
    let mandatory = [(4, &build_info), (5, &mixed_build)];
    let (direct, required) = capture(&mandatory);
    let missing_mixed = Err("selected_build_info_unadmitted_payload");
    assert_eq!(required, [Ok(()), missing_mixed]);
    assert_eq!(direct[0].rows, 1);
    assert_eq!(direct, capture(&[(4, &build_info)]).0);

    let inputs = [(4, &build_info), (5, &mixed_build), (6, &mixed_deps)];
    let (mixed_receipt, status) = capture(&inputs);
    assert_eq!(status, [Ok(()), missing_mixed, Ok(())]);
    assert_eq!(mixed_receipt[0].rows, 2);
    assert_eq!(mixed_receipt[1], direct[1]);
    let remaining = (
        mixed_receipt[0].visits - direct[0].visits,
        mixed_receipt[0].encoded_bytes - direct[0].encoded_bytes,
    );
    let budgeted = |inputs: &[(u32, &ProviderOccurrence)], remaining| {
        cc_info_receipt_for_test(inputs, Some(config), remaining)
    };
    assert_eq!(budgeted(&inputs, remaining), (mixed_receipt, status));
    let with_later = [inputs[0], inputs[1], inputs[2], (7, &dep_info)];
    for (short, reason) in [
        ((remaining.0 - 1, remaining.1), "cc_info_receipt_visit_limit"),
        ((remaining.0, remaining.1 - 1), "cc_info_receipt_byte_limit"),
    ] {
        let (receipt, status) = budgeted(&with_later, short);
        assert_eq!(status, [Ok(()), missing_mixed, Err(reason), Err(reason)]);
        assert_eq!(receipt, direct);
    }
    let (_, status) = cc_info_receipt_for_test(&[(6, &mixed_deps)], None, (8192, 65536));
    assert_eq!(status, [Err("cc_info_configuration_unavailable")]);

    let changed = |mode| {
        let result = analyze("renamed", None, mode);
        let build = selected(&result, "BuildInfo");
        let deps = selected(&result, "DepInfo");
        let (receipt, status) = capture(&[(4, &build_info), (5, &build), (6, &deps)]);
        assert_eq!(status, [Ok(()), missing_mixed, Ok(())]);
        assert_eq!(receipt[1], direct[1]);
        receipt
    };
    assert_ne!(changed("reverse")[0], mixed_receipt[0]);
    assert_eq!(changed("mixed"), mixed_receipt);

    let late = |providers: &[(u32, &ProviderOccurrence)],
                pending: &[(u32, &ProviderOccurrence)],
                limits| cquery_late_build_infos_for_test(providers, pending, config, limits, None);
    let ample = (8192, 65536);
    let (selected_receipt, status) = late(&inputs, &[(5, &mixed_build)], ample);
    assert_eq!(status, [Ok(()), missing_mixed, Ok(()), Ok(())]);
    assert_eq!(selected_receipt[0].rows, mixed_receipt[0].rows + 1);
    assert_eq!(selected_receipt[1], mixed_receipt[1]);
    let full_body = (
        selected_receipt[0].visits - mixed_receipt[0].visits,
        selected_receipt[0].encoded_bytes - mixed_receipt[0].encoded_bytes,
    );
    assert!(full_body.0 > 5 && full_body.1 > 32);
    let selected_origin = mixed_build.original_origin().unwrap();
    let PublishedNode::Provider(build_row) = selected_origin.node() else {
        panic!("selected pinned BuildInfo");
    };
    let optional = selected_origin.arena().edges(build_row.values).unwrap();
    assert!(build_row.names.iter().zip(optional.iter()).any(|(field, edge)| {
        let child = selected_origin.arena().resolve(edge).unwrap();
        field.as_str() != "compile_data"
            && child.original_slot().is_some_and(|slot| {
                child.arena().originals().anchored_occurrence(slot).is_none()
            })
    }));
    let compact = (remaining.0 + 5, remaining.1 + 32);
    let (compact_receipt, compact_status) = late(&inputs, &[(5, &mixed_build)], compact);
    assert_eq!(compact_status, [Ok(()), missing_mixed, Ok(()), Ok(())]);
    assert_eq!(compact_receipt[0].visits, mixed_receipt[0].visits + 5);
    assert_eq!(compact_receipt[0].encoded_bytes, mixed_receipt[0].encoded_bytes + 32);
    assert_eq!(compact_receipt[1], mixed_receipt[1]);
    let final_reference = |providers: &[(u32, &ProviderOccurrence)],
                           pending: &[(u32, &ProviderOccurrence)],
                           work,
                           prepare_prefix| {
        cquery_late_build_infos_for_test(
            providers,
            pending,
            config,
            ample,
            Some((work, prepare_prefix)),
        )
    };
    let pending = &[(5, &mixed_build)];
    let (cached_body, cached_status) = final_reference(&inputs, pending, 512, true);
    assert_eq!(
        (cached_body, cached_status),
        (compact_receipt, compact_status)
    );
    for (probe_work, prepare_prefix) in [(0, true), (512, false)] {
        let (refused_receipt, refused) =
            final_reference(&inputs, pending, probe_work, prepare_prefix);
        assert_eq!(refused_receipt, mixed_receipt);
        assert_eq!(refused[3], Err("build_info_original_work_limit"));
    }
    let (before_late, status) = late(&inputs, &[(5, &mixed_build)], (compact.0 - 1, compact.1));
    assert_eq!(
        status,
        [Ok(()), missing_mixed, Ok(()), Err("selected_build_info_late_visit_limit")]
    );
    assert_eq!(before_late, mixed_receipt);
    let (byte_short, status) = late(&inputs, &[(5, &mixed_build)], (compact.0, compact.1 - 1));
    assert_eq!(&status[..3], &[Ok(()), missing_mixed, Ok(())]);
    assert!(status[3].is_err());
    assert_eq!(byte_short, mixed_receipt);

    let malformed = analyze("renamed", None, "bad_out_dir");
    let refused_build = selected(&malformed, "BuildInfo");
    let with_refused = [(3, &refused_build), inputs[0], inputs[1], inputs[2]];
    let (after_late_refusal, status) =
        late(&with_refused, &[(3, &refused_build), (5, &mixed_build)], ample);
    assert_eq!(
        status,
        [missing_mixed, Ok(()), missing_mixed, Ok(()),
         Err("build_info_optional_file"), Ok(())]
    );
    assert_eq!(after_late_refusal, selected_receipt);

    for mode in ["reverse", "mixed_copy"] {
        let changed = analyze("renamed", None, mode);
        let changed_build = selected(&changed, "BuildInfo");
        let changed_deps = selected(&changed, "DepInfo");
        let (receipt, status) = late(
            &[(4, &build_info), (5, &changed_build), (6, &changed_deps)],
            &[(5, &changed_build)],
            ample,
        );
        assert_eq!(status, [Ok(()), missing_mixed, Ok(()), Ok(())]);
        assert_ne!(receipt[0], selected_receipt[0]);
        if mode == "mixed_copy" {
            let inputs = [(4, &build_info), (5, &changed_build), (6, &changed_deps)];
            let (prefix, _) = capture(&inputs);
            let only_compact = (
                prefix[0].visits - direct[0].visits + 5,
                prefix[0].encoded_bytes - direct[0].encoded_bytes + 32,
            );
            let (refused, status) = late(&inputs, &[(5, &changed_build)], only_compact);
            assert!(status[3].is_err());
            assert_eq!(refused, prefix);
            let (refused, status) = final_reference(&inputs, &[(5, &changed_build)], 512, true);
            assert_eq!(status[3], Err("build_info_original_work_limit"));
            assert_eq!(refused, prefix);
        }
    }

    let refused = selected(&malformed, "DepInfo");
    let (after_refusal, status) = capture(&[(3, &refused), (4, &build_info), (5, &dep_info)]);
    assert_eq!(
        status,
        [
            Err("dep_info_build_info_shape_or_proof_limit"),
            Ok(()),
            Ok(())
        ],
    );
    assert_eq!(after_refusal, joint);

    let group = |mode, target| {
        let copy = if mode == "copy" { "True" } else { "False" };
        fs::write(&build, format!(
            "load(':rust_receipt.bzl', 'rust_receipt', 'rust_group')\n{original}\n\
             rust_receipt(name='receipt_leaf')\n\
             rust_receipt(name='receipt_other')\n\
             rust_group(name='receipt_group_child', deps=[':receipt_leaf'])\n\
             rust_group(name='receipt_group', deps=[':receipt_other'], groups=[':receipt_group_child'], mode='{mode}')\n\
             rust_receipt(name='receipt_middle', deps=[':receipt_group'])\n\
             rust_receipt(name='receipt_top', deps=[':receipt_middle'], group=':receipt_group', copy_group={copy})\n",
        )).unwrap();
        request(&runtime, &root, true, target, configured(false)).unwrap()
    };
    let project_group = |target: &ConfiguredNodeResult| {
        let group = selected(target, "CrateGroupInfo");
        let deps = selected(target, "DepInfo");
        let (receipt, statuses) = capture(&[(4, &group), (5, &deps)]);
        assert_eq!(statuses, [Ok(()), Ok(())]);
        receipt
    };
    let grouped = group("full", "receipt_top");
    let expected = project_group(&grouped);
    for mode in ["copy", "omitted"] {
        let changed = project_group(&group(mode, "receipt_top"));
        assert_ne!(changed[0], expected[0]);
        assert_eq!(changed[1], expected[1]);
    }
    let refused = selected(&group("wrong", "receipt_group"), "CrateGroupInfo");
    let group_info = selected(&grouped, "CrateGroupInfo");
    let deps = selected(&grouped, "DepInfo");
    let (after_refusal, statuses) = capture(&[(3, &refused), (4, &group_info), (5, &deps)]);
    assert_eq!(
        statuses,
        [Err("crate_group_unadmitted_members"), Ok(()), Ok(())],
    );
    assert_eq!(after_refusal, expected);
    fs::remove_dir_all(root).unwrap();
}
