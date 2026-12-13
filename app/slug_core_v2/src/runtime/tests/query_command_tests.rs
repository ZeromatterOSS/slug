use super::*;

// Reuse authenticated registry bytes so these command tests need no network.
fn query_test_registry() -> tempfile::TempDir {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/v2_oracle/fixtures/configured-cli-authentic");
    let registry = tempfile::tempdir().unwrap();
    tar::Archive::new(fs::File::open(fixture.join("registry-metadata.tar")).unwrap())
        .unpack(registry.path())
        .unwrap();
    for relative in [
        "modules/rules_license/0.0.7/MODULE.bazel",
        "modules/rules_license/1.0.0/MODULE.bazel",
        "modules/platforms/1.0.0/MODULE.bazel",
        "modules/platforms/1.0.0/source.json",
        "modules/rules_shell/0.6.1/MODULE.bazel",
        "modules/rules_shell/0.6.1/source.json",
    ] {
        let dest = registry.path().join(relative);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(fixture.join("registry").join(relative), dest).unwrap();
    }
    registry
}

#[test]
fn generated_repository_query_alias_follows_its_canonical_sibling() {
    let registry = query_test_registry();
    let registry_urls = [url::Url::from_file_path(registry.path()).unwrap().to_string()];
    let workspace = tempfile::tempdir().unwrap();
    fs::write(
        workspace.path().join("MODULE.bazel"),
        "module(name = 'alias_oracle')\next = use_extension('//:repos.bzl', 'repos')\nuse_repo(ext, 'hub')\n",
    )
    .unwrap();
    fs::write(workspace.path().join("BUILD.bazel"), "").unwrap();
    let extension = workspace.path().join("repos.bzl");
    let implementation = r#"
def _files(ctx):
    ctx.file("BUILD.bazel", ctx.attr.build)
    ctx.file("source.txt", "source")
    ctx.file("second.txt", "second")
files = repository_rule(implementation = _files, attrs = {"build": attr.string()})

def _repos(ctx):
    files(name = "crate", build = 'exports_files(["source.txt", "second.txt"])\n')
    files(name = "hub", build = 'alias(name = "entry", actual = "@crate//:source.txt")\n')
repos = module_extension(implementation = _repos)
"#;
    fs::write(&extension, implementation).unwrap();
    let runtime = test_runtime(workspace.path()).unwrap();
    let query = |expression: &str| {
        let accepted = runtime
            .query_command_with_policy_and_bzlmod_inputs_and_output_completion(
                expression,
                QueryOrder::Auto,
                QueryPolicy::default(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Off,
                &registry_urls,
                QueryOutputCompletion::Standard,
            )
            .unwrap();
        accepted
            .terminal_for_test()
            .as_ref()
            .as_ref()
            .unwrap()
            .stdout()
    };
    assert_eq!(query("@hub//:entry"), "@hub//:entry\n");
    assert_eq!(query("@hub//:all"), "@hub//:entry\n");
    let closure = "deps(@hub//:entry, 1)";
    assert_eq!(
        query(closure),
        "@@+repos+crate//:source.txt\n@hub//:entry\n"
    );
    assert_eq!(
        query("labels(actual, @hub//:entry)"),
        "@@+repos+crate//:source.txt\n"
    );
    fs::write(
        &extension,
        implementation.replace("@crate//:source.txt", "@crate//:second.txt"),
    )
    .unwrap();
    assert_eq!(
        query(closure),
        "@@+repos+crate//:second.txt\n@hub//:entry\n"
    );
    fs::write(&extension, implementation).unwrap();
    assert_eq!(
        query(closure),
        "@@+repos+crate//:source.txt\n@hub//:entry\n"
    );
}

    #[test]
    fn real_query_command_drives_typed_results_and_cold_events_without_warm_replay() {
        let registry = query_test_registry();
        let registry_urls = [url::Url::from_file_path(registry.path()).unwrap().to_string()];
        let workspace = tempfile::tempdir().unwrap();
        fs::write(
            workspace.path().join("MODULE.bazel"),
            "print(\"MODULE_EVENT\")\nmodule(name = \"driver\")\n",
        )
        .unwrap();
        fs::create_dir(workspace.path().join("pkg")).unwrap();
        let entry = workspace.path().join("pkg/entry.bzl");
        let original = "print(\"ENTRY_ONE\")\nENTRY = \"one.txt\"\n";
        fs::write(&entry, original).unwrap();
        for name in ["one.txt", "two.txt"] {
            fs::write(workspace.path().join("pkg").join(name), "source").unwrap();
        }
        fs::write(
            workspace.path().join("pkg/defs.bzl"),
            "load(\":entry.bzl\", _ENTRY = \"ENTRY\")\nprint(\"BZL_EVENT\")\nENTRY = _ENTRY\n",
        )
        .unwrap();
        fs::write(
            workspace.path().join("pkg/BUILD.bazel"),
            "load(\":defs.bzl\", \"ENTRY\")\nprint(\"BUILD_EVENT\")\nfilegroup(name = \"probe\", srcs = [ENTRY] + glob([\"*.probe\"], allow_empty = True))\n",
        )
        .unwrap();
        let runtime = test_runtime(workspace.path()).unwrap();
        let query = |runtime: &WorkspaceRuntime, expression: &str| {
            runtime.query_command_with_policy_and_bzlmod_inputs_and_output_completion(
                expression,
                QueryOrder::Auto,
                QueryPolicy::default(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &registry_urls,
                QueryOutputCompletion::Standard,
            )
        };

        let accepted = query(&runtime, "deps(//pkg:probe)").unwrap();
        assert_eq!(
            accepted
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "//pkg:one.txt\n//pkg:probe\n"
        );
        assert_eq!(
            accepted_output_text(&accepted),
            ["MODULE_EVENT", "ENTRY_ONE", "BZL_EVENT", "BUILD_EVENT"]
        );
        crate::runtime::events::assert_loading_carry_selection(
            &accepted_native_snapshot(&runtime).events,
        );

        let warm = query(&runtime, "deps(//pkg:probe)").unwrap();
        assert!(warm.terminal_for_test().as_ref().is_ok());
        assert!(
            accepted_output_text(&warm).is_empty(),
            "{:?}",
            accepted_output_text(&warm)
        );

        let empty = query(&runtime, "set()").unwrap();
        assert_eq!(
            empty
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            ""
        );

        let empty_query = "//pkg:probe except //pkg:probe";
        let assert_empty = |expected: &[&str]| {
            let accepted = query(&runtime, empty_query).unwrap();
            assert_eq!(
                accepted
                    .terminal_for_test()
                    .as_ref()
                    .as_ref()
                    .unwrap()
                    .stdout(),
                ""
            );
            assert_eq!(accepted_output_text(&accepted), expected);
        };
        assert_empty(&[]);
        for (source, marker) in [
            ("print(\"ENTRY_TWO\")\nENTRY = \"two.txt\"\n", "ENTRY_TWO"),
            (original, "ENTRY_ONE"),
        ] {
            fs::write(&entry, source).unwrap();
            assert_empty(&[marker, "BZL_EVENT", "BUILD_EVENT"]);
            assert_empty(&[]);
        }

        fs::write(workspace.path().join("pkg/unmatched.txt"), "unmatched").unwrap();
        assert_empty(&[]);
        let matched = workspace.path().join("pkg/selected.probe");
        fs::write(&matched, "glob match").unwrap();
        assert_empty(&["BUILD_EVENT"]);
        assert_empty(&[]);
        fs::remove_file(matched).unwrap();
        assert_empty(&["BUILD_EVENT"]);
        assert_empty(&[]);

        let missing_runtime = test_runtime(workspace.path()).unwrap();
        let missing = query(&missing_runtime, "//pkg:missing").unwrap();
        let error = missing.terminal_for_test().as_ref().as_ref().unwrap_err();
        assert_eq!(
            error.to_string(),
            "no such target '//pkg:missing': target 'missing' not declared in package 'pkg'"
        );
        assert_eq!(
            accepted_output_text(&missing),
            ["MODULE_EVENT", "ENTRY_ONE", "BZL_EVENT", "BUILD_EVENT"]
        );
    }

    #[test]
    fn direct_external_query_uses_host_route_native_materialization_and_apparent_output() {
        let registry = query_test_registry();
        let registry_urls = [url::Url::from_file_path(registry.path()).unwrap().to_string()];
        let workspace = tempfile::tempdir().unwrap();
        fs::write(
            workspace.path().join("MODULE.bazel"),
            "print(\"MODULE_EVENT\")\nmodule(name = \"driver\")\nbazel_dep(name = \"dep\", version = \"1.0.0\")\nlocal_path_override(module_name = \"dep\", path = \"dep\")\n",
        )
        .unwrap();
        fs::create_dir(workspace.path().join("dep")).unwrap();
        fs::write(
            workspace.path().join("dep/MODULE.bazel"),
            "module(name = \"dep\", version = \"1.0.0\")\n",
        )
        .unwrap();
        fs::write(
            workspace.path().join("dep/BUILD.bazel"),
            "print(\"EXTERNAL_BUILD_EVENT\")\nexports_files([\"target.txt\"])\nfilegroup(name = \"files\", srcs = [\"target.txt\", \"missing_input.txt\"])\nalias(name = \"files_alias\", actual = \":files\")\nconfig_setting(name = \"is_k8\", values = {\"cpu\": \"k8\"})\ntest_suite(name = \"suite_omitted\")\ntest_suite(name = \"suite_empty\", tests = [], tags = [\"manual\", \"a\"])\ntest_suite(name = \"suite_parent\", tests = [\":suite_empty\"])\ntest_suite(name = \"suite_cycle_a\", tests = [\":suite_cycle_b\"])\ntest_suite(name = \"suite_cycle_b\", tests = [\":suite_cycle_a\"])\npackage_group(name = \"pg_empty\")\npackage_group(name = \"pg_nonempty\", packages = [\"//pkg\", \"//tree/...\", \"-//blocked\", \"-//blocked_tree/...\", \"public\", \"private\"])\npackage_group(name = \"pg_leaf\", packages = [\"//leaf\"])\npackage_group(name = \"pg_parent\", includes = [\":pg_leaf\"])\npackage_group(name = \"pg_cycle_a\", includes = [\":pg_cycle_b\"])\npackage_group(name = \"pg_cycle_b\", includes = [\":pg_cycle_a\"])\n",
        )
        .unwrap();
        fs::write(workspace.path().join("dep/target.txt"), "target").unwrap();

        let activation_audit = Arc::new(ExternalQueryActivationAudit::default());
        let runtime = test_runtime(workspace.path())
            .unwrap()
            .with_activation_audit(activation_audit.clone());
        let query = |expression: &str| {
            runtime.query_command_with_policy_and_bzlmod_inputs_and_output_completion(
                expression,
                QueryOrder::Auto,
                QueryPolicy::default(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &registry_urls,
                QueryOutputCompletion::Standard,
            )
        };
        let query_label_kind = |expression: &str| {
            runtime.query_command_with_policy_and_bzlmod_inputs_and_output_completion(
                expression,
                QueryOrder::Auto,
                QueryPolicy::default(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &registry_urls,
                QueryOutputCompletion::LabelKind,
            )
        };

        let phase = activation_audit.checkpoint();
        let first = query("@dep//:target.txt").unwrap();
        activation_audit.assert_phase_clean(phase, 2);
        assert_eq!(
            first
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:target.txt\n"
        );
        assert_eq!(
            accepted_output_text(&first),
            ["MODULE_EVENT", "EXTERNAL_BUILD_EVENT"]
        );

        let files = query("@dep//:files").unwrap();
        assert_eq!(
            files
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:files\n"
        );
        assert_eq!(
            query("labels(srcs, @dep//:files)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:missing_input.txt\n@dep//:target.txt\n"
        );
        assert_eq!(
            query("deps(@dep//:files)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:files\n@dep//:missing_input.txt\n@dep//:target.txt\n"
        );
        assert_eq!(
            query("@dep//:files_alias")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:files_alias\n"
        );
        assert_eq!(
            query("labels(actual, @dep//:files_alias)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:files\n"
        );
        assert_eq!(
            query("deps(@dep//:files_alias)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:files\n@dep//:files_alias\n@dep//:missing_input.txt\n@dep//:target.txt\n"
        );
        assert_eq!(
            query("@dep//:is_k8")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:is_k8\n"
        );
        assert_eq!(
            query("deps(@dep//:is_k8)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:is_k8\n"
        );
        assert_eq!(
            query_label_kind("@dep//:is_k8")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .label_kind_stdout(),
            "config_setting rule @dep//:is_k8\n"
        );
        assert!(
            query("labels(visibility, @dep//:files)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout()
                .is_empty()
        );
        assert_eq!(
            query("@dep//:suite_omitted")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:suite_omitted\n"
        );
        assert_eq!(
            query("@dep//:suite_empty")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:suite_empty\n"
        );
        assert_eq!(
            query_label_kind("@dep//:suite_parent")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .label_kind_stdout(),
            "test_suite rule @dep//:suite_parent\n"
        );
        assert!(
            query("labels($implicit_tests, @dep//:suite_omitted)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout()
                .is_empty()
        );
        assert_eq!(
            query("labels(tests, @dep//:suite_parent)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:suite_empty\n"
        );
        assert_eq!(
            query("deps(@dep//:suite_parent)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:suite_empty\n@dep//:suite_parent\n"
        );
        assert!(
            query("tests(@dep//:suite_parent)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout()
                .is_empty()
        );
        assert_eq!(
            query("deps(@dep//:suite_cycle_a)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:suite_cycle_a\n@dep//:suite_cycle_b\n"
        );
        assert!(
            query("tests(@dep//:suite_cycle_a)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout()
                .is_empty()
        );
        assert_eq!(
            query("@dep//:pg_parent")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:pg_parent\n"
        );
        assert_eq!(
            query_label_kind("@dep//:pg_parent")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .label_kind_stdout(),
            "package group @dep//:pg_parent\n"
        );
        assert_eq!(
            query("deps(@dep//:pg_parent)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:pg_leaf\n@dep//:pg_parent\n"
        );
        assert_eq!(
            query("deps(@dep//:pg_cycle_a)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:pg_cycle_a\n@dep//:pg_cycle_b\n"
        );
        assert!(
            query("labels(visibility, @dep//:pg_parent)")
                .unwrap()
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout()
                .is_empty()
        );

        // An attribute-created external source is semantic loading state, not
        // a source-file observation. It remains addressable while absent.
        fs::write(workspace.path().join("dep/missing_input.txt"), "present").unwrap();
        let created = query("deps(@dep//:files)").unwrap();
        assert!(accepted_output_text(&created).is_empty());
        let suite_after_source_create = query("@dep//:suite_parent").unwrap();
        assert_eq!(
            suite_after_source_create
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:suite_parent\n"
        );
        assert!(accepted_output_text(&suite_after_source_create).is_empty());
        let group_after_source_create = query("@dep//:pg_parent").unwrap();
        assert_eq!(
            group_after_source_create
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:pg_parent\n"
        );
        assert!(accepted_output_text(&group_after_source_create).is_empty());
        let setting_after_source_create = query("@dep//:is_k8").unwrap();
        assert!(accepted_output_text(&setting_after_source_create).is_empty());
        fs::write(workspace.path().join("dep/missing_input.txt"), "edited").unwrap();
        let edited_source = query("deps(@dep//:files)").unwrap();
        assert!(accepted_output_text(&edited_source).is_empty());
        fs::remove_file(workspace.path().join("dep/missing_input.txt")).unwrap();
        let deleted_source = query("deps(@dep//:files)").unwrap();
        assert!(accepted_output_text(&deleted_source).is_empty());
        fs::write(workspace.path().join("dep/missing_input.txt"), "recreated").unwrap();
        let recreated_source = query("deps(@dep//:files)").unwrap();
        assert!(accepted_output_text(&recreated_source).is_empty());
        fs::remove_file(workspace.path().join("dep/missing_input.txt")).unwrap();

        for (build, expression, expected) in [
            (
                "filegroup(name = \"member\")\ntest_suite(name = \"other\", tests = [\":member\"])\n",
                "external repository test_suite non-suite member is deferred",
            ),
            (
                "package_group(name = \"group\", includes = [\":missing\"])\n",
                "external repository package_group missing include is deferred",
            ),
            (
                "filegroup(name = \"member\")\npackage_group(name = \"group\", includes = [\":member\"])\n",
                "external repository package_group non-package-group include is deferred",
            ),
            (
                "exports_files([\"target.txt\"])\nalias(name = \"member\", actual = \":target.txt\")\npackage_group(name = \"group\", includes = [\":member\"])\n",
                "external repository package_group alias include is deferred",
            ),
            (
                "package_group(name = \"group\", includes = [\"//other:member\"])\n",
                "external repository package_group cross-package include is deferred",
            ),
            (
                "filegroup(name = \"group\")\nfilegroup(name = \"files\", visibility = [\":group\"])\n",
                "external repository visibility wrong-kind group is deferred",
            ),
            (
                "filegroup(name = \"group\")\nfilegroup(name = \"files\")\nalias(name = \"files_alias\", actual = \":files\", visibility = [\":group\"])\n",
                "external repository Restricted visibility is deferred for non-filegroup",
            ),
            (
                "filegroup(name = \"group\")\nconfig_setting(name = \"is_k8\", values = {\"cpu\": \"k8\"}, visibility = [\":group\"])\n",
                "external repository Restricted visibility is deferred for non-filegroup",
            ),
            (
                "filegroup(name = \"group\")\ntest_suite(name = \"suite\", visibility = [\":group\"])\n",
                "external repository Restricted visibility is deferred for non-filegroup",
            ),
            (
                "filegroup(name = \"BUILD.bazel\")\n",
                "collides with active BUILD file",
            ),
            (
                "config_setting(name = \"BUILD.bazel\", values = {\"cpu\": \"k8\"})\n",
                "collides with active BUILD file",
            ),
        ]
        .into_iter()
        .map(|(build, expected)| (build, "@dep//:files", expected))
        .chain([
            (
                "filegroup(name = \"files\")\nalias(name = \"first\", actual = \":second\")\nalias(name = \"second\", actual = \":files\")\n",
                "deps(@dep//:first)",
                "external repository alias chains are deferred",
            ),
            (
                "alias(name = \"to_build\", actual = \":BUILD.bazel\")\n",
                "labels(actual, @dep//:to_build)",
                "external repository alias actual destination is deferred",
            ),
        ]) {
            fs::write(workspace.path().join("dep/BUILD.bazel"), build).unwrap();
            let stopped = test_runtime(workspace.path()).unwrap();
            let error = stopped
                .query_command_with_policy_and_bzlmod_inputs_and_output_completion(
                    expression,
                    QueryOrder::Auto,
                    QueryPolicy::default(),
                    BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                    BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                    LockfileMode::Update,
                    &registry_urls,
                    QueryOutputCompletion::Standard,
                )
                .unwrap();
            let failure = error
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap_err()
                .to_string();
            assert!(
                failure.contains(expected),
                "expected {expected:?}: {failure}"
            );
        }
        fs::write(
            workspace.path().join("dep/BUILD.bazel"),
            "alias(name = \"files_alias\", actual = \"@other//:item\")\n",
        )
        .unwrap();
        let stopped = test_runtime(workspace.path()).unwrap();
        let named_repository = stopped
            .query_command_with_policy_and_bzlmod_inputs_and_output_completion(
                "deps(@dep//:files_alias, 1)",
                QueryOrder::Auto,
                QueryPolicy::default(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &registry_urls,
                QueryOutputCompletion::Standard,
            )
            .unwrap();
        assert!(
            named_repository
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("unknown repo 'other' requested from @@dep+"),
            "{named_repository:?}"
        );
        let stopped_original = query("deps(@dep//:files_alias, 1)").unwrap();
        assert!(
            stopped_original
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("unknown repo 'other' requested from @@dep+"),
            "{stopped_original:?}"
        );
        fs::write(
            workspace.path().join("dep/BUILD.bazel"),
            "print(\"EXTERNAL_BUILD_EVENT\")\nexports_files([\"target.txt\"])\n",
        )
        .unwrap();
        let restored_after_stop_gates = query("@dep//:target.txt").unwrap();
        assert_eq!(
            accepted_output_text(&restored_after_stop_gates),
            ["EXTERNAL_BUILD_EVENT"]
        );
        let phase = activation_audit.checkpoint();
        let warm = query("@dep//:target.txt").unwrap();
        activation_audit.assert_phase_clean(phase, 1);
        assert!(accepted_output_text(&warm).is_empty());

        fs::rename(
            workspace.path().join("dep/BUILD.bazel"),
            workspace.path().join("dep/BUILD"),
        )
        .unwrap();
        let fallback = query("@dep//:target.txt").unwrap();
        assert_eq!(
            fallback
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:target.txt\n"
        );
        assert_eq!(accepted_output_text(&fallback), ["EXTERNAL_BUILD_EVENT"]);

        fs::write(
            workspace.path().join("dep/BUILD"),
            "print(\"EXTERNAL_BUILD_EDITED\")\nexports_files([\"edited.txt\"])\n",
        )
        .unwrap();
        fs::write(workspace.path().join("dep/edited.txt"), "edited").unwrap();
        let edited = query("@dep//:edited.txt").unwrap();
        assert_eq!(
            edited
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:edited.txt\n"
        );
        assert_eq!(accepted_output_text(&edited), ["EXTERNAL_BUILD_EDITED"]);

        fs::remove_file(workspace.path().join("dep/BUILD")).unwrap();
        let phase = activation_audit.checkpoint();
        let deleted = query("@dep//:edited.txt").unwrap();
        activation_audit.assert_phase_clean(phase, 2);
        assert!(
            deleted
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("BUILD file not found")
        );

        fs::write(
            workspace.path().join("dep/BUILD.bazel"),
            "print(\"EXTERNAL_BUILD_EVENT\")\nexports_files([\"target.txt\"])\n",
        )
        .unwrap();
        let phase = activation_audit.checkpoint();
        let restored = query("@dep//:target.txt").unwrap();
        activation_audit.assert_phase_clean(phase, 2);
        assert_eq!(
            restored
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:target.txt\n"
        );
        assert_eq!(accepted_output_text(&restored), ["EXTERNAL_BUILD_EVENT"]);

        let phase = activation_audit.checkpoint();
        let missing = query("@dep//:missing").unwrap();
        activation_audit.assert_phase_clean(phase, 1);
        let error = missing.terminal_for_test().as_ref().as_ref().unwrap_err();
        assert_eq!(
            error.to_string(),
            "no such target '@@dep+//:missing': target 'missing' not declared in package '' defined by <output_base>/external/dep+/BUILD.bazel"
        );
        assert_eq!(error.exit_code, 7);

        let missing_package = query("@dep//nope:missing").unwrap();
        let error = missing_package
            .terminal_for_test()
            .as_ref()
            .as_ref()
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "no such package '@@dep+//nope': BUILD file not found in directory 'nope' of external repository @@dep+. Add a BUILD file to a directory to mark it as a package."
        );
        assert_eq!(error.exit_code, 7);

        let phase = activation_audit.checkpoint();
        let unknown = query("@missing//:target.txt").unwrap();
        activation_audit.assert_phase_clean(phase, 1);
        let error = unknown.terminal_for_test().as_ref().as_ref().unwrap_err();
        assert_eq!(
            error.to_string(),
            "no such package '@@[unknown repo 'missing' requested from @@]//': The repository '@@[unknown repo 'missing' requested from @@]' could not be resolved: No repository visible as '@missing' from main repository"
        );
        assert_eq!(error.exit_code, 7);

        // Rules-only wildcards exclude exported files after package restoration.
        let wildcard = query("@dep//:all").unwrap();
        assert_eq!(
            wildcard
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            ""
        );

        for pattern in ["@dep//:*", "@dep//..."] {
            let pattern_error = query(pattern).unwrap();
            assert_eq!(
                pattern_error
                    .terminal_for_test()
                    .as_ref()
                    .as_ref()
                    .unwrap_err()
                    .to_string(),
                format!("external repository query patterns are deferred: {pattern}")
            );
        }

        fs::write(workspace.path().join("dep/BUILD.bazel"), [0xff]).unwrap();
        let invalid_utf8 = query("@dep//:target.txt").unwrap();
        assert!(
            invalid_utf8
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("external repository BUILD file is not UTF-8")
        );
    }

    #[test]
    fn observed_query_publication_preserves_terminal_and_selected_epoch_arcs() {
        let workspace = tempfile::tempdir().unwrap();
        fs::write(
            workspace.path().join("MODULE.bazel"),
            "module(name = \"driver\")\n",
        )
        .unwrap();
        fs::create_dir(workspace.path().join("pkg")).unwrap();
        fs::write(
            workspace.path().join("pkg/BUILD.bazel"),
            "filegroup(name = \"probe\")\n",
        )
        .unwrap();
        let runtime = test_runtime(workspace.path()).unwrap();
        let query = || {
            runtime.query_command_with_policy_and_bzlmod_inputs_and_output_completion(
                "//pkg:probe",
                QueryOrder::Auto,
                QueryPolicy::default(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                QueryOutputCompletion::Standard,
            )
        };

        let cold = query().unwrap();
        let cold_snapshot = accepted_native_snapshot(&runtime);
        assert!(!cold_snapshot.path_observations.observations().is_empty());
        assert!(cold_snapshot.selected.repository_requests().is_empty());
        assert!(cold_snapshot.selected.repository_validations().is_empty());
        let warm = query().unwrap();
        let warm_snapshot = accepted_native_snapshot(&runtime);

        assert!(Arc::ptr_eq(
            cold.terminal_for_test(),
            warm.terminal_for_test()
        ));
        assert_eq!(
            cold_snapshot.path_observations.observations().len(),
            warm_snapshot.path_observations.observations().len()
        );
        for ((cold_demand, cold_result), (warm_demand, warm_result)) in cold_snapshot
            .path_observations
            .observations()
            .iter()
            .zip(warm_snapshot.path_observations.observations().iter())
        {
            assert_eq!(cold_demand, warm_demand);
            assert_eq!(cold_result, warm_result);
            assert!(Arc::ptr_eq(cold_result, warm_result));
        }
        assert!(accepted_output_text(&warm).is_empty());
    }

    #[test]
    fn observed_query_certifies_host_bzl_cycle_and_retained_repairs() {
        let workspace = query_local_override_workspace("slug-query-cycle-selection");
        fs::write(
            workspace.path().join("dep/BUILD.bazel"),
            "print('PEER')\nexports_files(['target.txt'])\n",
        )
        .unwrap();
        let package = workspace.path().join("pkg");
        fs::create_dir(&package).unwrap();
        fs::write(
            package.join("BUILD.bazel"),
            "load(':one.bzl', 'SRC')\nprint('BUILD_BODY')\nfilegroup(name='probe', srcs=[SRC])\n",
        )
        .unwrap();
        fs::write(
            package.join("one.bzl"),
            "load(':two.bzl', _SRC='SOURCE')\nSRC = _SRC\n",
        )
        .unwrap();
        let two = package.join("two.bzl");
        let runtime = test_runtime(workspace.path()).unwrap();
        let query = || {
            runtime.query_command_with_policy_and_bzlmod_inputs_and_output_completion(
                "@dep//:target.txt union loadfiles(//pkg:probe)",
                QueryOrder::Auto,
                QueryPolicy::default(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                QueryOutputCompletion::Standard,
            )
        };

        let mut first_cycle = None;
        for expected_cycle_events in [&["PEER"][..], &[]] {
            fs::write(&two, "load(':one.bzl', 'SRC')\nSOURCE = SRC\n").unwrap();
            let failed = query().unwrap();
            let error = failed.terminal_for_test().as_ref().as_ref().unwrap_err();
            assert!(error.is_host_bzl_load_cycle());
            assert!(error.needs_evaluation_context());
            assert_eq!(error.error_kind(), "query_error");
            assert_eq!(error.exit_code, 7);
            for text in [
                "cycle detected in extension files",
                "//pkg:one.bzl",
                "//pkg:two.bzl",
            ] {
                assert!(error.message.contains(text), "{error}");
            }
            let first = first_cycle.get_or_insert_with(|| error.message.dupe());
            assert_eq!(&error.message, &*first);
            assert_eq!(accepted_output_text(&failed), expected_cycle_events);

            let snapshot = accepted_native_snapshot(&runtime);
            for path in ["pkg/BUILD.bazel", "pkg/one.bzl", "pkg/two.bzl"] {
                assert!(
                    snapshot
                        .path_observations
                        .observations()
                        .iter()
                        .any(|(demand, _)| {
                            demand.operation() == PathObservationOperation::FileBytes
                                && demand.path().as_path().ends_with(path)
                        }),
                    "selected observations lack {path}"
                );
            }
            assert!(!snapshot.selected.repository_requests().is_empty());
            assert!(!snapshot.selected.repository_validations().is_empty());

            fs::write(&two, "print('REPAIRED_BZL')\nSOURCE = 'source.txt'\n").unwrap();
            let repaired = query().unwrap();
            let stdout = repaired
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout();
            let mut labels = stdout.lines().collect::<Vec<_>>();
            labels.sort_unstable();
            assert_eq!(
                labels,
                ["//pkg:one.bzl", "//pkg:two.bzl", "@dep//:target.txt"]
            );
            assert_eq!(
                accepted_output_text(&repaired),
                ["REPAIRED_BZL", "BUILD_BODY"]
            );
            let warm = query().unwrap();
            assert!(Arc::ptr_eq(
                repaired.terminal_for_test(),
                warm.terminal_for_test()
            ));
            assert!(accepted_output_text(&warm).is_empty());
        }

        fs::write(&two, "fail('cycle detected in extension files')\n").unwrap();
        let lookalike = query().unwrap();
        let error = lookalike.terminal_for_test().as_ref().as_ref().unwrap_err();
        assert!(error.message.contains("cycle detected in extension files"));
        assert!(!error.is_host_bzl_load_cycle());
    }

    fn query_local_override_workspace(test_directory: &str) -> tempfile::TempDir {
        let workspace = tempfile::Builder::new()
            .prefix(test_directory)
            .tempdir()
            .unwrap();
        fs::write(
            workspace.path().join("MODULE.bazel"),
            concat!(
                "module(name = \"driver\")\n",
                "bazel_dep(name = \"dep\", version = \"1.0.0\")\n",
                "local_path_override(module_name = \"dep\", path = \"dep\")\n",
            ),
        )
        .unwrap();
        fs::create_dir(workspace.path().join("dep")).unwrap();
        fs::write(
            workspace.path().join("dep/MODULE.bazel"),
            "module(name = \"dep\", version = \"1.0.0\")\n",
        )
        .unwrap();
        fs::write(
            workspace.path().join("dep/BUILD.bazel"),
            "exports_files([\"target.txt\"])\n",
        )
        .unwrap();
        fs::write(workspace.path().join("dep/target.txt"), "target\n").unwrap();
        workspace
    }

    #[test]
    fn observed_external_query_accepts_closure_selected_repository_sidecars() {
        let workspace = query_local_override_workspace("slug-query-repository-selection");
        let runtime = test_runtime(workspace.path()).unwrap();
        let query = || {
            runtime.query_command_with_policy_and_bzlmod_inputs_and_output_completion(
                "@dep//:target.txt",
                QueryOrder::Auto,
                QueryPolicy::default(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                QueryOutputCompletion::Standard,
            )
        };

        let cold = query().unwrap();
        let cold_snapshot = accepted_native_snapshot(&runtime);
        assert!(!cold_snapshot.selected.repository_requests().is_empty());
        assert!(!cold_snapshot.selected.repository_validations().is_empty());
        assert!(!cold_snapshot.path_observations.observations().is_empty());
        assert_eq!(
            cold.terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .stdout(),
            "@dep//:target.txt\n"
        );

        let warm = query().unwrap();
        let warm_snapshot = accepted_native_snapshot(&runtime);
        assert!(Arc::ptr_eq(
            cold.terminal_for_test(),
            warm.terminal_for_test()
        ));
        for ((cold_demand, cold_result), (warm_demand, warm_result)) in cold_snapshot
            .path_observations
            .observations()
            .iter()
            .zip(warm_snapshot.path_observations.observations().iter())
        {
            assert_eq!(cold_demand, warm_demand);
            assert_eq!(cold_result, warm_result);
            assert!(Arc::ptr_eq(cold_result, warm_result));
        }
        assert!(accepted_output_text(&warm).is_empty());
    }

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[test]
fn ordinary_query_resumes_exact_appends_and_replays_child_events_once() {
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResources;

    #[derive(Default)]
    struct Visits {
        ordinary: usize,
        observed_ordinary: usize,
        exact_appends: usize,
        leaf_append: bool,
    }

    #[derive(Clone)]
    struct Probe {
        query: RootQueryCommandObservationKey,
        leaf: PathBuf,
        visits: Arc<Mutex<Visits>>,
    }

    #[async_trait]
    impl NativeCommandRoot for Probe {
        type Terminal = ObservedRootQueryCommand;

        fn uses_build_glob_prefix(&self) -> bool {
            self.query.uses_build_glob_prefix()
        }

        fn query_path_root(&self) -> Option<&RootQueryCommandObservationKey> {
            Some(&self.query)
        }

        fn observations<'a>(
            &self,
            terminal: &'a Self::Terminal,
        ) -> Option<&'a PathObservationEpoch> {
            self.query.observations(terminal)
        }

        fn observed_selection_association(&self) -> ObservedSelectionAssociation {
            self.query.observed_selection_association()
        }

        fn progress_observed(
            &self,
            needs: &slug_bzlmod_v2::SourcePreparationNeeds,
            command: &NativeDemandCommand<'_>,
            _: usize,
            progress: Option<&Result<NativeDemandProgress, NativeDemandSessionError>>,
        ) {
            let Some(progress) = progress else { return };
            let mut visits = self.visits.lock().unwrap();
            // A Need from this probe can only come from the ordinary Query or
            // its provisional cursor. The latter never invokes compute below.
            let provisional = visits.ordinary == visits.observed_ordinary;
            visits.observed_ordinary = visits.ordinary;
            if provisional
                && matches!(progress, Ok(NativeDemandProgress::Paths))
                && let Some(paths) = needs.only_path_observations()
                && command
                    .path_input_ledger
                    .has_exact_append(&command.path_observations)
            {
                visits.exact_appends += 1;
                visits.leaf_append |= paths
                    .demands()
                    .iter()
                    .any(|demand| demand.path().as_path().starts_with(&self.leaf));
            }
        }

        async fn compute(
            &self,
            transaction: &mut dice::DiceTransaction,
        ) -> Result<PreparationOutcome<Self::Terminal>, NativeDemandSessionError> {
            self.visits.lock().unwrap().ordinary += 1;
            NativeCommandRoot::compute(&self.query, transaction).await
        }
    }

    let registry = query_test_registry();
    let registry_urls = [url::Url::from_file_path(registry.path())
        .unwrap()
        .to_string()];
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    fs::write(root.join("MODULE.bazel"), "module(name='query_fifo')\n").unwrap();
    for package in ["pkg", "child", "leaf"] {
        fs::create_dir(root.join(package)).unwrap();
    }
    fs::write(
        root.join("pkg/BUILD.bazel"),
        "filegroup(name='probe', srcs=['//child:entry'])\n",
    )
    .unwrap();
    fs::write(
        root.join("child/BUILD.bazel"),
        "load(':entry.bzl', 'ENTRY')\nfilegroup(name='entry', srcs=[ENTRY])\n",
    )
    .unwrap();
    let entry = root.join("child/entry.bzl");
    let first = "print('ENTRY_ONE')\nENTRY = '//leaf:one'\n";
    let second = "print('ENTRY_TWO')\nENTRY = '//leaf:two'\n";
    assert_eq!(first.len(), second.len());
    fs::write(&entry, first).unwrap();
    fs::write(
        root.join("leaf/BUILD.bazel"),
        "exports_files(['one', 'two'])\n",
    )
    .unwrap();
    for name in ["one", "two"] {
        fs::write(root.join("leaf").join(name), "source").unwrap();
    }

    let mut runtime = test_runtime(root).unwrap();
    runtime
        .enable_general_repository_workspaces_for_test(
            RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(512 << 20, 512, 8 << 30).unwrap(),
            )
            .unwrap(),
            repository_workspace_retention_limits().unwrap(),
        )
        .unwrap();
    let run = |leaf_label: &str, expected_events: &[&str]| {
        runtime.native_demand_sessions.take_trace();
        let probe = Probe {
            query: RootQueryCommandObservationKey::new(
                NormalizedAbsolutePath::new(root.to_owned()).unwrap(),
                "deps(//pkg:probe)",
                QueryOrder::Auto,
                QueryPolicy::default(),
                QueryOutputCompletion::Standard,
            )
            .unwrap(),
            leaf: root.join("leaf"),
            visits: Arc::new(Mutex::new(Visits::default())),
        };
        let outcome = runtime
            .drive_ordinary_extension_discovery(
                NativeDemandRequestInputBundle {
                    lockfile_mode: LockfileMode::Off,
                    registry_urls: RegistryUrls::from_request(root, &registry_urls).unwrap(),
                    ..NativeDemandRequestInputBundle::normalized_initial()
                },
                probe.clone(),
                slug_bzlmod_v2::SelectedScratchPolicy::plain(),
            )
            .unwrap();
        let NativeCommandOutcome::Complete(done) = outcome else {
            panic!("process-free loading Query did not complete");
        };
        let output = done
            .accepted
            .terminal_for_test()
            .result()
            .as_ref()
            .as_ref()
            .unwrap();
        let mut labels = output
            .labels
            .iter()
            .map(|label| label.as_str())
            .collect::<Vec<_>>();
        labels.sort_unstable();
        assert_eq!(labels, ["//child:entry", leaf_label, "//pkg:probe"]);
        assert_eq!(accepted_output_text(&done.accepted), expected_events);
        let trace = runtime.native_demand_sessions.take_trace();
        (probe.visits, trace)
    };

    let (visits, trace) = run("//leaf:one", &["ENTRY_ONE"]);
    let visits = visits.lock().unwrap();
    assert!(visits.exact_appends >= 2, "{}", visits.exact_appends);
    // Only evaluation of the printing child can reveal an edge into leaf.
    assert!(visits.leaf_append);
    let retry = trace
        .iter()
        .position(|event| *event == NativeDemandTestTrace::QueryPathRetryWhole);
    let terminal = trace
        .iter()
        .position(|event| *event == NativeDemandTestTrace::TerminalTransactionDropped);
    assert!(matches!(retry.zip(terminal), Some((retry, terminal)) if retry < terminal));
    run("//leaf:one", &[]);
    fs::write(&entry, second).unwrap();
    run("//leaf:two", &["ENTRY_TWO"]);
    run("//leaf:two", &[]);
}
