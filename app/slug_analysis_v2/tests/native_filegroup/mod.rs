//! Pinned native Filegroup.java forwarding over real configured prerequisites.
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::DefaultInfo;
use slug_build_api_v2::DepsetOrder;
use slug_configuration_v2::NativeCommandOption;

use super::*;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod authentic_builtin;
mod data;
mod direct_constraints;
mod lifecycle;
mod rejection;

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        let root = scratch();
        fs::write(root.join("MODULE.bazel"), "module(name='root')\nbazel_dep(name='dep',version='1.0.0')\nlocal_path_override(module_name='dep',path='dep')\n").unwrap();
        fs::create_dir_all(root.join("dep")).unwrap();
        fs::write(
            root.join("dep/MODULE.bazel"),
            "module(name='dep',version='1.0.0')\n",
        )
        .unwrap();
        fs::write(root.join("dep/REPO.bazel"), "").unwrap();
        fs::write(root.join("dep/.bazelignore"), "").unwrap();
        for package in [&root, &root.join("dep")] {
            fs::write(
                package.join("defs.bzl"),
                format!("{}\ndef _data_macro(name, visibility):\n    native.filegroup(name=name + '_group', data=['nested/macro-only.txt'], visibility=visibility)\ndata_macro = macro(implementation=_data_macro)\n", include_str!("defs.bzl")),
            ).unwrap();
            fs::write(package.join("BUILD.bazel"), include_str!("BUILD.fixture")).unwrap();
            for file in [
                "a.txt",
                "b.txt",
                "c.txt",
                "d.txt",
                "default.txt",
                "data.txt",
                "validation.txt",
                "implicit.txt",
                "restricted.txt",
            ] {
                fs::write(package.join(file), "authored source; not executable\n").unwrap();
            }
            fs::create_dir_all(package.join("other")).unwrap();
            fs::write(
                package.join("other/BUILD.bazel"),
                "\
filegroup(name='private')\n\
alias(name='public_alias',actual=':private',visibility=['//visibility:public'])\n\
exports_files(['restricted.txt'],visibility=['//elsewhere:__pkg__'])\n\
exports_files(['granted.txt'],visibility=['//:__pkg__'])\n\
exports_files(['subtree.txt'],visibility=['//:__subpackages__'])\n",
            )
            .unwrap();
            for name in ["restricted.txt", "granted.txt", "subtree.txt"] {
                fs::write(package.join("other").join(name), "cross-package source\n").unwrap();
            }
            fs::create_dir_all(package.join("nested")).unwrap();
            for file in [
                "nested/data-only.txt",
                "nested/data-alt.txt",
                "nested/macro-only.txt",
                "nested/data-condition.txt",
                "data_macro",
            ] {
                fs::write(package.join(file), "authored implicit data source\n").unwrap();
            }
        }
        Self(root)
    }

    async fn request(
        &self,
        dice: &Arc<Dice>,
        external: bool,
        name: &str,
        config: ConfigurationKey,
    ) -> Result<Arc<ConfiguredNodeResult>, String> {
        let repo = if external { "dep+" } else { "" };
        root_target_request_with_inputs(
            dice,
            &self.0,
            &format!("@@{repo}//:{name}"),
            config,
            Arc::new(RootActivationTracker::default()),
            root_epoch(&self.0),
            &[("dep+", "dep")],
        )
        .await
    }

    async fn request_data(
        &self,
        dice: &Arc<Dice>,
        observed: bool,
        external: bool,
        name: &str,
        config: ConfigurationKey,
    ) -> Result<Arc<ConfiguredNodeResult>, String> {
        let epoch = root_epoch_with_missing(
            &self.0,
            [&self.0, &self.0.join("dep")]
                .into_iter()
                .flat_map(|package| {
                    ["nested/data-only.txt", "nested/data-missing.txt"]
                        .map(|name| package.join(name))
                })
                .filter(|path| !path.exists()),
        );
        self.request_with_epoch(dice, observed, external, name, config, epoch)
            .await
    }

    async fn request_with_epoch(
        &self,
        dice: &Arc<Dice>,
        observed: bool,
        external: bool,
        name: &str,
        config: ConfigurationKey,
        epoch: PathObservationEpoch,
    ) -> Result<Arc<ConfiguredNodeResult>, String> {
        let repo = if external { "dep+" } else { "" };
        if !observed {
            return root_target_request_with_inputs(
                dice,
                &self.0,
                &format!("@@{repo}//:{name}"),
                config,
                Arc::new(RootActivationTracker::default()),
                epoch,
                &[("dep+", "dep")],
            )
            .await;
        }
        observed_root_target_request_with_inputs(
            dice,
            &self.0,
            &format!("@@{repo}//:{name}"),
            config,
            Arc::new(RootActivationTracker::default()),
            epoch,
            &[("dep+", "dep")],
        )
        .await
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn configuration(options: &[(NativeCommandOption, &str)]) -> ConfigurationKey {
    super::cc_configure_features::config(options)
}
fn exec(configuration: &ConfigurationKey) -> ConfigurationKey {
    let configuration = configuration.slug_configuration().unwrap();
    ConfigurationKey::from_slug(
        configuration
            .to_exec_for_platform(&configuration.host_platform_label().unwrap())
            .unwrap(),
    )
}
fn info(result: &ConfiguredNodeResult) -> &DefaultInfo {
    result.providers().default_info().unwrap()
}
fn paths(values: &slug_build_api_v2::AnalysisDepset) -> Vec<String> {
    values
        .to_list()
        .iter()
        .map(|value| {
            let AnalysisValueKind::Artifact(file) = value.kind() else {
                panic!("File depset")
            };
            file.path().into_owned()
        })
        .collect()
}
fn source_paths(external: bool, names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| {
            if external {
                format!("external/dep+/{name}")
            } else {
                (*name).to_owned()
            }
        })
        .collect()
}
fn field<'a>(result: &'a ConfiguredNodeResult, name: &str) -> &'a AnalysisValue {
    result
        .providers()
        .occurrences()
        .find_map(|p| p.field(name))
        .unwrap()
}
fn artifact(value: &AnalysisValue) -> &AnalysisArtifact {
    let AnalysisValueKind::Artifact(value) = value.kind() else {
        panic!("File")
    };
    value
}
fn group_paths(result: &ConfiguredNodeResult, name: &str) -> Vec<String> {
    paths(
        result
            .providers()
            .output_group_info()
            .unwrap()
            .groups()
            .get(name)
            .unwrap(),
    )
}

#[tokio::test]
async fn native_singletons_nested_aliases_and_consumers_preserve_target_exec_files() {
    let workspace = Workspace::new();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let base = configuration(&[]);
    for external in [false, true] {
        for config in [base.clone(), exec(&base)] {
            for (name, expected) in [
                ("empty", vec![]),
                ("single", vec!["a.txt"]),
                ("implicit", vec!["implicit.txt"]),
                ("duplicates", vec!["a.txt"]),
                ("alias", vec!["a.txt"]),
                ("diamond", vec!["a.txt", "b.txt", "c.txt"]),
                ("mixed", vec!["b.txt", "a.txt", "c.txt"]),
            ] {
                let result = workspace
                    .request(&dice, external, name, config.clone())
                    .await
                    .unwrap();
                assert!(result.actions().is_empty());
                let files = info(&result).file_artifacts();
                assert_eq!(
                    files
                        .iter()
                        .map(|f| f.path().into_owned())
                        .collect::<Vec<_>>(),
                    source_paths(external, &expected)
                );
                assert_eq!(
                    info(&result).executable(),
                    if files.len() == 1 {
                        files.first()
                    } else {
                        None
                    }
                );
                assert!(info(&result).default_runfiles().files.is_empty());
                assert_eq!(
                    paths(&info(&result).data_runfiles().files),
                    source_paths(external, &expected)
                );
                assert_eq!(
                    info(&result).files_to_run().executable(),
                    info(&result).executable()
                );
                assert!(info(&result).files_to_run().support.is_none());
                let instrumented = result
                    .providers()
                    .occurrences()
                    .find(|p| {
                        p.identity()
                            == &slug_build_api_v2::ProviderIdentity::builtin(
                                "InstrumentedFilesInfo",
                            )
                    })
                    .unwrap();
                assert_eq!(instrumented.fields().len(), 2);
                for field in ["instrumented_files", "metadata_files"] {
                    assert!(
                        matches!(instrumented.field(field).unwrap().kind(), AnalysisValueKind::Depset(value) if value.is_empty())
                    );
                }
            }
            for name in ["source_consumer", "generated_consumer"] {
                let result = workspace
                    .request(&dice, external, name, config.clone())
                    .await
                    .unwrap();
                assert!(result.actions().is_empty());
                let file = artifact(field(&result, "file"));
                let exec_file = artifact(field(&result, "exec_file"));
                assert_eq!(file, artifact(field(&result, "executable")));
                assert_eq!(exec_file, artifact(field(&result, "exec_executable")));
                if name == "generated_consumer" {
                    let AnalysisArtifact::Derived { output, .. } = file else {
                        panic!("generated File")
                    };
                    assert_eq!(
                        output.root().configuration(),
                        config.slug_configuration().unwrap()
                    );
                    let AnalysisArtifact::Derived { output, .. } = exec_file else {
                        panic!("exec generated File")
                    };
                    assert_eq!(
                        output.root().configuration(),
                        exec(&config).slug_configuration().unwrap()
                    );
                } else {
                    assert_eq!(file, exec_file);
                }
            }
        }
    }
}

#[tokio::test]
async fn native_runfiles_policies_keep_distinct_contents_order_and_output_groups() {
    let workspace = Workspace::new();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    for enabled in [true, false, true] {
        let config = configuration(&[(
            NativeCommandOption::IncompatibleFilegroupRunfilesForData,
            if enabled { "true" } else { "false" },
        )]);
        for external in [false, true] {
            for name in ["runfiles", "nested_runfiles"] {
                let result = workspace
                    .request(&dice, external, name, config.clone())
                    .await
                    .unwrap();
                assert!(result.actions().is_empty());
                let info = info(&result);
                assert_eq!(
                    info.file_artifacts()
                        .iter()
                        .map(|f| f.path().into_owned())
                        .collect::<Vec<_>>(),
                    source_paths(external, &["a.txt"])
                );
                assert_eq!(
                    paths(&info.default_runfiles().files),
                    source_paths(external, &["default.txt"])
                );
                assert_eq!(
                    paths(&info.data_runfiles().files),
                    source_paths(
                        external,
                        if enabled {
                            &["a.txt", "data.txt"]
                        } else {
                            &["a.txt"]
                        }
                    )
                );
                assert_eq!(
                    info.default_runfiles().files.order(),
                    DepsetOrder::Postorder
                );
                assert_eq!(info.data_runfiles().files.order(), DepsetOrder::Postorder);
                assert_eq!(info.default_runfiles().symlinks.to_list().len(), 1);
                assert_eq!(info.default_runfiles().root_symlinks.to_list().len(), 1);
                assert_eq!(
                    info.data_runfiles().symlinks.to_list().len(),
                    usize::from(enabled)
                );
                assert_eq!(
                    info.data_runfiles().root_symlinks.to_list().len(),
                    usize::from(enabled)
                );
                assert!(info.default_runfiles().empty_filenames.is_empty());
                assert_eq!(
                    group_paths(&result, "_hidden_top_level_INTERNAL_"),
                    source_paths(external, &["default.txt"])
                );
                assert_eq!(
                    group_paths(&result, "_validation"),
                    source_paths(external, &["validation.txt"])
                );
            }
        }
    }
}

#[tokio::test]
async fn native_select_tracks_only_selected_files_and_rejects_condition_errors() {
    let workspace = Workspace::new();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let base = configuration(&[]);
    for external in [false, true] {
        let result = workspace
            .request(&dice, external, "selected", base.clone())
            .await
            .unwrap();
        assert_eq!(info(&result).file_artifacts().len(), 1);
        let edges = result
            .edges()
            .iter()
            .filter(|edge| matches!(edge.kind(), ConfiguredEdgeKind::Attribute { attribute, .. } if attribute == "srcs"))
            .collect::<Vec<_>>();
        assert_eq!(edges.len(), 1, "{edges:?}");
        let repo = if external { "dep+" } else { "" };
        assert_eq!(
            edges[0].target(),
            &ConfiguredNodeKey::null(CanonicalLabel::parse(&format!("@@{repo}//:a.txt")).unwrap())
        );
        assert!(
            !edges
                .iter()
                .any(|edge| edge.target().label().to_string().ends_with(":missing.txt")),
            "{edges:?}"
        );
        for name in ["no_match", "bad_condition"] {
            assert!(
                workspace
                    .request(&dice, external, name, base.clone())
                    .await
                    .is_err(),
                "{name}"
            );
        }
        let opt = configuration(&[(NativeCommandOption::CompilationMode, "opt")]);
        assert!(
            workspace
                .request(&dice, external, "selected", opt)
                .await
                .is_err()
        );
        for (config, expected) in [
            (base.clone(), "a.txt"),
            (
                configuration(&[(NativeCommandOption::CompilationMode, "opt")]),
                "b.txt",
            ),
            (base.clone(), "a.txt"),
        ] {
            let result = workspace
                .request(&dice, external, "switch", config)
                .await
                .unwrap();
            assert_eq!(
                info(&result).file_artifacts()[0].path().as_ref(),
                source_paths(external, &[expected])[0]
            );
        }
    }
}

#[tokio::test]
async fn native_visibility_cycles_cardinality_and_unsupported_modes_fail_closed() {
    let workspace = Workspace::new();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let base = configuration(&[]);
    for external in [false, true] {
        for (name, expected) in [
            ("cycle_a", "cycle"),
            ("private_cross", "visibility"),
            ("restricted_cross", "visibility"),
            ("macro_private", "visibility"),
            ("zero_tool", "executable"),
            ("multi_tool", "executable"),
            ("with_group", "output_group"),
        ] {
            let error = workspace
                .request(&dice, external, name, base.clone())
                .await
                .unwrap_err();
            assert!(error.to_lowercase().contains(expected), "{name}: {error}");
            if name == "with_group" {
                assert!(error.contains("unsupported"), "{name}: {error}");
            }
        }
        assert!(
            workspace
                .request(&dice, external, "public_cross", base.clone())
                .await
                .is_ok()
        );
        let local = workspace
            .request(&dice, external, "restricted_source", base.clone())
            .await
            .unwrap();
        assert_eq!(
            info(&local).file_artifacts()[0].path().as_ref(),
            source_paths(external, &["restricted.txt"])[0],
        );
        let granted = workspace
            .request(&dice, external, "granted_cross", base.clone())
            .await
            .unwrap();
        assert_eq!(
            info(&granted).file_artifacts()[0].path().as_ref(),
            source_paths(external, &["other/granted.txt"])[0],
        );
        let subtree = workspace
            .request(&dice, external, "granted_subtree", base.clone())
            .await
            .unwrap();
        assert_eq!(
            paths(&info(&subtree).data_runfiles().files),
            source_paths(external, &["other/subtree.txt"])
        );
        let unchecked = configuration(&[(NativeCommandOption::CheckVisibility, "false")]);
        for name in ["private_cross", "macro_private"] {
            assert!(
                workspace
                    .request(&dice, external, name, unchecked.clone())
                    .await
                    .is_ok(),
                "{name}"
            );
        }
        let covered = configuration(&[(NativeCommandOption::CollectCodeCoverage, "true")]);
        let error = workspace
            .request(&dice, external, "single", covered)
            .await
            .unwrap_err();
        assert!(error.contains("coverage"), "{error}");
        assert!(
            workspace
                .request(&dice, external, "single", base.clone())
                .await
                .is_ok()
        );
    }
}

#[tokio::test]
async fn native_cross_repository_filegroup_uses_visibility_of_admitted_implicit_sources() {
    let workspace = Workspace::new();
    let dep = workspace.0.join("dep");
    fs::write(
        workspace.0.join("BUILD.bazel"),
        r#"
filegroup(name = "tool", srcs = ["@dep//:nested/protoc"])
filegroup(name = "tool_data", data = ["@dep//:nested/protoc"])
filegroup(name = "private_export", srcs = ["@dep//:nested/private"])
filegroup(name = "unused", srcs = ["@dep//:nested/unused"])
filegroup(name = "macro_only", srcs = ["@dep//:nested/macro-only"])
filegroup(name = "foreign_grant", srcs = ["@dep//other:restricted.txt"])
"#,
    )
    .unwrap();
    fs::write(
        dep.join("BUILD.bazel"),
        r#"
load(":defs.bzl", "library", "library_macro")
package(default_visibility = ["//visibility:public"])
exports_files(["nested/private"], visibility = ["//visibility:private"])
library(name = "crate", compile_data = glob(["nested/*"], exclude = ["nested/unused", "nested/macro-only"]))
library_macro(name = "symbolic")
filegroup(name = "own_grant", srcs = ["//other:restricted.txt"])
"#,
    )
    .unwrap();
    fs::write(
        dep.join("defs.bzl"),
        r#"
def _library(ctx):
    return [DefaultInfo(files = depset(ctx.files.compile_data))]

library = rule(implementation = _library, attrs = {"compile_data": attr.label_list(allow_files = True)})

def _library_macro(name, visibility):
    library(name = name, compile_data = ["nested/macro-only"], visibility = visibility)

library_macro = macro(implementation = _library_macro)
"#,
    )
    .unwrap();
    fs::write(
        dep.join("other/BUILD.bazel"),
        r#"
package(default_visibility = ["//:__pkg__"])
filegroup(name = "declares", srcs = ["restricted.txt"])
"#,
    )
    .unwrap();
    for source in ["protoc", "private", "unused", "macro-only"] {
        fs::write(dep.join("nested").join(source), "present input\n").unwrap();
    }

    let epoch = root_epoch_with_listings(&workspace.0, &[dep.join("nested")]);
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let base = configuration(&[]);
    for observed in [false, true] {
        let request = |external, name| {
            workspace.request_with_epoch(
                &dice,
                observed,
                external,
                name,
                base.clone(),
                epoch.dupe(),
            )
        };
        let tool = request(false, "tool").await.unwrap();
        assert_eq!(
            paths(info(&tool).files()),
            source_paths(true, &["nested/protoc"])
        );
        let data = request(false, "tool_data").await.unwrap();
        assert_eq!(
            paths(&info(&data).data_runfiles().files),
            source_paths(true, &["nested/protoc"])
        );
        let granted = request(true, "own_grant").await.unwrap();
        assert_eq!(
            paths(info(&granted).files()),
            source_paths(true, &["other/restricted.txt"])
        );
        for (label, source, reasons) in [
            ("private_export", "nested/private", &["visibility"][..]),
            ("unused", "nested/unused", &["was not found"][..]),
            (
                "macro_only",
                "nested/macro-only",
                &["was not found", "visibility"][..],
            ),
            ("foreign_grant", "other:restricted.txt", &["visibility"][..]),
        ] {
            let error = request(false, label).await.unwrap_err();
            assert!(
                error.contains(source) && reasons.iter().any(|&reason| error.contains(reason)),
                "{label}: {error}",
            );
        }
    }
}
