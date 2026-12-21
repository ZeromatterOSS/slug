use super::*;
use crate::ActionResult;
use crate::ExecutionEvidence;
use crate::GeneratedDirectory;
use crate::GeneratedOutput;
use crate::RemoteConfig;
use crate::RemoteExecutionResult;

fn file(path: &str, bytes: &[u8]) -> GeneratedOutput {
    GeneratedOutput::new(
        crate::test_roots::path(path),
        ReapiDigest::of_bytes(bytes),
        false,
    )
}

fn result(
    files: Vec<GeneratedOutput>,
    trees: Vec<GeneratedDirectory>,
    hit: bool,
) -> ActionChainStepResult {
    let mut evidence = ExecutionEvidence::reapi("test").record_action();
    if hit {
        evidence.ac_hits = 1;
    } else {
        evidence.ac_misses = 1;
    }
    // This old all-output field must never override accepted publication selection.
    evidence
        .materialized_outputs
        .push(ReapiDigest::of_bytes(b"unselected"));
    ActionChainStepResult::Remote(RemoteExecutionResult {
        action_digest: ReapiDigest::of_bytes(if hit { b"hit" } else { b"miss" }),
        platform_properties: BTreeMap::from([("quoted\"key".into(), "line\nvalue".into())]),
        result: ActionResult::new(files).with_output_directories(trees),
        output_blobs: Default::default(),
        evidence,
    })
}

#[test]
fn bootstrap_directory_paths_bind_empty_directories_and_file_names() {
    let contents = ReapiDigest::of_bytes(b"same");
    let tree = GeneratedDirectory {
        path: crate::test_roots::path("tree"),
        tree_digest: ReapiDigest::of_bytes(b"tree"),
        root_digest: ReapiDigest::of_bytes(b"root"),
        directories: vec![String::new(), "empty".into()],
        files: vec![
            GeneratedOutput::new("a", contents.clone(), false),
            GeneratedOutput::new("b", contents.clone(), false),
        ],
    };
    let expected = ReapiDigest::new(
        "f2cd946e1fdc05beee81ff58e0ce5a2736dd288e4adfc90d004fdf8e6c2a09f5",
        89,
    ).unwrap();
    assert_eq!(bootstrap_directory_paths(&tree, 89), Ok(expected.clone()));
    assert!(bootstrap_directory_paths(&tree, 88).is_err());
    let output = ActionOutput::new(crate::test_roots::root(), "tree", ActionOutputKind::Directory);
    let results = [result(vec![], vec![tree.clone()], false)];
    let publications = bootstrap_publications(
        [(0, std::slice::from_ref(&output))], &results, |_, declared| declared == &output,
    ).unwrap();
    assert_eq!(publications[0].materialized_count, 2);
    let mut json = [r#"{"success":true}"#, "\n"].concat();
    append_bootstrap_receipt(&mut json, Ok(BootstrapBuildReceipt {
        cache_hits: vec![false],
        producer_fingerprints: vec![[0; 32]],
        producer_outputs: Ok(vec![contents.clone()]),
        producer: 0,
        output_path: "slug",
        digest: &contents,
        publications,
    }));
    let row: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(row["bootstrap_receipt"]["published_outputs"][0]["directory_paths_sha256"],
               expected.hash());

    let mut renamed = tree.clone();
    renamed.files[1] = GeneratedOutput::new("c", contents, false);
    assert_ne!(bootstrap_directory_paths(&renamed, 89), Ok(expected.clone()));
    let mut missing = tree;
    missing.directories.pop();
    assert_ne!(bootstrap_directory_paths(&missing, 89), Ok(expected));
}

#[test]
fn bootstrap_cache_hits_require_every_planned_receipt_in_order() {
    let mut results = vec![result(vec![], vec![], false), result(vec![], vec![], true)];
    assert_eq!(bootstrap_cache_hits(2, &results).unwrap(), [false, true]);
    assert!(bootstrap_cache_hits(1, &results).is_err());
    assert!(bootstrap_cache_hits(MAX_BOOTSTRAP_ACTIONS + 1, &results).is_err());

    let ActionChainStepResult::Remote(result) = &mut results[0] else {
        unreachable!();
    };
    result.evidence.ac_hits = 1;
    assert!(bootstrap_cache_hits(2, &results).is_err());

    results[0] = ActionChainStepResult::RunfilesTree {
        output: ActionOutput::new(
            crate::test_roots::root(),
            "tree",
            ActionOutputKind::RunfilesTree,
        ),
    };
    assert_eq!(
        bootstrap_cache_hits(2, &results).unwrap_err(),
        "planned step lacks worker evidence",
    );
}

#[test]
fn bootstrap_receipt_extends_the_success_line_with_bounded_json() {
    let digest = ReapiDigest::of_bytes(b"binary");
    let other = ReapiDigest::of_bytes(b"cooutput");
    let prefix = "{\"success\":true}\n";
    let mut success = prefix.to_owned();
    append_bootstrap_receipt(
        &mut success,
        Ok(BootstrapBuildReceipt {
            cache_hits: vec![false, true],
            producer_fingerprints: vec![[1; 32], [2; 32]],
            producer_outputs: Ok(vec![digest.clone(), other.clone()]),
            producer: 1,
            output_path: "escape\"line\n",
            digest: &digest,
            publications: Vec::new(),
        }),
    );
    let parsed: serde_json::Value = serde_json::from_str(&success).unwrap();
    assert_eq!(parsed["success"], true);
    let receipt = &parsed["bootstrap_receipt"];
    assert_eq!(receipt["version"], 1);
    assert_eq!(receipt["published_outputs"], serde_json::json!([]));
    assert_eq!(
        receipt["producer_output_sha256"],
        serde_json::json!([digest.hash(), other.hash()])
    );
    assert_eq!(receipt["planned_actions"], 2);
    assert_eq!(
        receipt["producer_sha256"],
        serde_json::json!(["01".repeat(32), "02".repeat(32)])
    );
    assert_eq!(
        receipt["cache_hits_by_action"],
        serde_json::json!([false, true])
    );
    assert_eq!(receipt["published_output"]["producer"], 1);
    assert_eq!(receipt["published_output"]["path"], "escape\"line\n");
    assert_eq!(receipt["published_output"]["digest"], digest.to_string());

    let mut incomplete = prefix.to_owned();
    append_bootstrap_receipt(&mut incomplete, Err("worker evidence missing"));
    let parsed: serde_json::Value = serde_json::from_str(&incomplete).unwrap();
    assert_eq!(parsed["success"], true);
    assert_eq!(
        parsed["bootstrap_receipt"]["incomplete"],
        "worker evidence missing"
    );
}

#[test]
fn bootstrap_publications_bind_selected_executable_and_every_other_output() {
    use slug_identity_v2::CanonicalLabel;

    let exec = ActionOutput::new(
        crate::test_roots::root(),
        SLUG_OUTPUT,
        ActionOutputKind::File,
    );
    let check = ActionOutput::new(crate::test_roots::root(), "check", ActionOutputKind::File);
    let tree = ActionOutput::new(
        crate::test_roots::root(),
        "slug.runfiles",
        ActionOutputKind::RunfilesTree,
    );
    let owner = AnalysisConfiguredTargetKey::new(
        CanonicalLabel::parse(SLUG_OWNER).unwrap(),
        &b"target"[..],
    );
    let exact = AnalysisArtifact::Derived {
        owner: owner.clone(),
        output: exec.clone(),
    };
    let selected = [
        AnalysisArtifact::Source(CanonicalLabel::parse("@@//:input").unwrap()),
        AnalysisArtifact::Derived {
            owner: owner.clone(),
            output: check.clone(),
        },
        exact.clone(),
    ];
    let producers = [None, Some(0), Some(1)];
    let results = [
        result(vec![file("check", b"validation")], vec![], false),
        result(vec![file(SLUG_OUTPUT, b"binary")], vec![], false),
        ActionChainStepResult::RunfilesTree {
            output: tree.clone(),
        },
    ];
    let groups = [
        (0, std::slice::from_ref(&check)),
        (2, std::slice::from_ref(&tree)),
        (1, std::slice::from_ref(&exec)),
    ];
    let declarations = [&check, &exec, &tree];
    let declared =
        |index: usize, output: &ActionOutput| declarations.get(index).copied() == Some(output);
    let publications = bootstrap_publications(groups, &results, declared).unwrap();
    assert_eq!(
        publications
            .iter()
            .map(|row| (row.producer, row.materialized_start, row.materialized_count))
            .collect::<Vec<_>>(),
        [(0, 0, 1), (2, 1, 0), (1, 1, 1)],
    );
    assert_eq!(publications[1].physical_kind, "directory");
    assert_eq!(
        selected_slug_output(&selected, &producers, &publications).unwrap(),
        (1, &owner, &exec)
    );
    assert!(selected_slug_output(&selected, &[None, Some(0), Some(2)], &publications).is_err());
    let mut ambiguous = selected.to_vec();
    ambiguous.push(exact);
    assert!(
        selected_slug_output(
            &ambiguous,
            &[None, Some(0), Some(1), Some(1)],
            &publications
        )
        .is_err()
    );

    let omitted = bootstrap_publications(groups[1..].iter().copied(), &results, declared).unwrap();
    assert!(selected_slug_output(&selected, &producers, &omitted).is_err());
    let duplicated =
        bootstrap_publications(groups.into_iter().chain([groups[0]]), &results, declared).unwrap();
    assert!(selected_slug_output(&selected, &producers, &duplicated).is_err());
    assert!(
        bootstrap_publications([(0, std::slice::from_ref(&exec))], &results, declared).is_err()
    );
}

#[test]
fn evidence_counts_all_prerequisites_but_only_published_producer_subsets() {
    let selected = file("same", b"selected");
    let child = GeneratedOutput::new("nested/value", ReapiDigest::of_bytes(b"tree child"), false);
    let tree = GeneratedDirectory {
        path: crate::test_roots::path("tree"),
        tree_digest: ReapiDigest::of_bytes(b"tree"),
        root_digest: ReapiDigest::of_bytes(b"root"),
        directories: vec!["".into(), "empty".into(), "nested".into()],
        files: vec![child.clone()],
    };
    let empty = GeneratedDirectory {
        path: crate::test_roots::path("emptytree"),
        files: vec![],
        ..tree.clone()
    };
    let mut results = vec![
        result(vec![file("same", b"other producer")], vec![], true),
        result(
            vec![selected.clone(), file("cooutput", b"unselected")],
            vec![tree, empty],
            false,
        ),
    ];
    let uploaded = ReapiDigest::of_bytes(b"uploaded");
    let ActionChainStepResult::Remote(first) = &mut results[0] else {
        unreachable!()
    };
    first.evidence.uploaded_digests.push(uploaded.clone());
    let outputs = [
        ActionOutput::new(crate::test_roots::root(), "same", ActionOutputKind::File),
        ActionOutput::new(
            crate::test_roots::root(),
            "tree",
            ActionOutputKind::Directory,
        ),
        ActionOutput::new(
            crate::test_roots::root(),
            "emptytree",
            ActionOutputKind::Directory,
        ),
    ];
    let materialized = materialized_digests(&results, [(1, outputs.as_slice())]).unwrap();
    assert_eq!(materialized, [selected.digest(), child.digest()]);
    let json: serde_json::Value = serde_json::from_str(&success_json(
        1,
        9,
        &results,
        &materialized,
        "daemon",
        Some(2),
    ))
    .unwrap();
    assert_eq!(json["analyzed_target_count"], 1);
    assert_eq!(json["declared_action_count"], 9);
    assert_eq!(json["reapi_actions"], 2);
    assert_eq!(json["direct_local_actions"], 0);
    assert_eq!(json["ac_hits"], 1);
    assert_eq!(json["ac_misses"], 1);
    assert_eq!(
        json["action_digests"],
        serde_json::json!(
            results
                .iter()
                .map(|r| r.remote().unwrap().action_digest.to_string())
                .collect::<Vec<_>>()
        )
    );
    assert_eq!(
        json["uploaded_digests"],
        serde_json::json!([uploaded.to_string()])
    );
    assert_eq!(
        json["materialized_outputs"],
        serde_json::json!([selected.digest().to_string(), child.digest().to_string()])
    );
    assert_eq!(json["platform_properties"]["quoted\"key"], "line\nvalue");
    assert_eq!(json["runtime_mode"], "daemon");
    assert_eq!(json["invalidated_files"], 2);
    assert_eq!(json["completed_boundary"], "reapi_native_execution");
    assert!(materialized_digests(&results, [(2, outputs.as_slice())]).is_err());
    assert!(materialized_digests(&results, [(0, outputs.as_slice())]).is_err());
}

#[test]
fn verified_producer_commitment_discriminates_an_unpublished_cooutput() {
    let root = crate::test_roots::root();
    let requested = ActionOutput::new(root.clone(), "requested", ActionOutputKind::File);
    let other = ActionOutput::new(root, "other", ActionOutputKind::File);
    let declared = [requested.clone(), other.clone()];
    let seen = |bytes: &[u8]| {
        result(
            vec![file("other", bytes), file("requested", b"same bytes")],
            vec![],
            false,
        )
    };
    let first = seen(b"first");
    let second = seen(b"other");
    let producer = [1; 32];
    let commit = |declaration: &[ActionOutput], result: &ActionChainStepResult| {
        bootstrap_output_commitment(declaration, result, &producer).unwrap()
    };
    assert_eq!(
        first.worker_receipt().unwrap().action_digest,
        second.worker_receipt().unwrap().action_digest,
    );
    for result in [&first, &second] {
        assert_eq!(
            materialized_digests(
                std::slice::from_ref(result), [(0, std::slice::from_ref(&requested))]
            ).unwrap(),
            [&ReapiDigest::of_bytes(b"same bytes")],
        );
    }
    assert_ne!(commit(&declared, &first), commit(&declared, &second));
    assert_ne!(
        commit(&declared, &first),
        commit(&[other, requested], &first),
    );
    let reverse_wire = result(
        vec![file("requested", b"same bytes"), file("other", b"first")],
        vec![],
        false,
    );
    assert_eq!(commit(&declared, &first), commit(&declared, &reverse_wire));
}

#[test]
fn zero_action_evidence_succeeds_without_materialization_or_daemon_fields() {
    let materialized = materialized_digests(&[], []).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&success_json(1, 0, &[], &materialized, "one-shot", None)).unwrap();
    assert_eq!(json["success"], true);
    for key in [
        "reapi_actions",
        "direct_local_actions",
        "ac_hits",
        "ac_misses",
    ] {
        assert_eq!(json[key], 0);
    }
    for key in ["action_digests", "uploaded_digests", "materialized_outputs"] {
        assert_eq!(json[key], serde_json::json!([]));
    }
    assert_eq!(json["platform_properties"], serde_json::json!({}));
    assert!(json.get("invalidated_files").is_none());
}

#[test]
fn mixed_runfiles_results_keep_producer_indices_without_inventing_remote_evidence() {
    use slug_core_v2::runtime::PreparedRunfilesAction;
    let mapping = ActionOutput::new(
        crate::test_roots::root(),
        "binary.repo_mapping",
        ActionOutputKind::File,
    );
    let manifest = ActionOutput::new(
        crate::test_roots::root(),
        "binary.runfiles/MANIFEST",
        ActionOutputKind::File,
    );
    let tree = ActionOutput::new(
        crate::test_roots::root(),
        "binary.runfiles",
        ActionOutputKind::RunfilesTree,
    );
    let results = vec![
        ActionChainStepResult::from_runfiles(PreparedRunfilesAction::Manifest {
            output: mapping.clone(),
            bytes: b",app,_main\n".as_slice().into(),
        }),
        result(vec![file("binary", b"program")], vec![], true),
        ActionChainStepResult::from_runfiles(PreparedRunfilesAction::SymlinkTree {
            output: manifest.clone(),
            bytes: b"_main/binary /configured/binary\n".as_slice().into(),
        }),
        ActionChainStepResult::RunfilesTree {
            output: tree.clone(),
        },
    ];
    let file = [ActionOutput::new(
        crate::test_roots::root(),
        "binary",
        ActionOutputKind::File,
    )];
    let mapping = [mapping];
    let manifest = [manifest];
    let tree = [tree];
    let digests = materialized_digests(
        &results,
        [
            (3, tree.as_slice()),
            (2, manifest.as_slice()),
            (1, file.as_slice()),
            (0, mapping.as_slice()),
        ],
    )
    .unwrap();
    assert_eq!(
        digests,
        [
            results[2].local_file().unwrap().digest(),
            results[1].remote().unwrap().result.output_files()[0].digest(),
            results[0].local_file().unwrap().digest(),
        ]
    );
    let json: serde_json::Value =
        serde_json::from_str(&success_json(1, 4, &results, &digests, "one-shot", None)).unwrap();
    assert_eq!(json["reapi_actions"], 1);
    assert_eq!(json["direct_local_actions"], 0);
    assert_eq!(json["ac_hits"], 1);
    assert_eq!(json["ac_misses"], 0);
    assert_eq!(json["action_digests"].as_array().unwrap().len(), 1);
    assert_eq!(json["uploaded_digests"], serde_json::json!([]));
    assert_eq!(json["materialized_outputs"].as_array().unwrap().len(), 3);
    assert!(materialized_digests(&results, [(0, file.as_slice())]).is_err());
    assert!(materialized_digests(&results, [(3, file.as_slice())]).is_err());
}

#[test]
fn exec_properties_require_named_assignments_even_for_empty_values() {
    for value in ["", "requires-bash", "=value"] {
        let arg = format!("--remote_default_exec_properties={value}");
        assert!(RemoteConfig::from_args(&[&arg]).is_err(), "{arg}");
    }
    // Bazel 9.2 AssignmentConverterTest.MandatoryAssignmentConverterTest.assignment
    let config = RemoteConfig::from_args(&["--remote_default_exec_properties=A=B,C=D"]).unwrap();
    assert_eq!(
        config.default_exec_properties,
        BTreeMap::from([("A".into(), "B,C=D".into())])
    );
}

#[test]
fn malformed_header_errors_never_retain_or_render_the_value() {
    for arg in [
        "--remote_header=sentinel-secret",
        "--remote_header==sentinel-secret",
        "--remote_header=sentinel-secret=",
    ] {
        let error = RemoteConfig::from_args(&[arg]).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("--remote_header expects key=value")
        );
        assert!(!error.to_string().contains("sentinel-secret"));
        assert!(!format!("{error:?}").contains("sentinel-secret"));
    }
}

#[test]
fn bare_remote_options_cannot_silently_drop_policy() {
    for flag in [
        "--remote_executor",
        "--remote_cache",
        "--remote_instance_name",
        "--remote_header",
        "--remote_timeout",
        "--remote_retries",
        "--remote_default_exec_properties",
    ] {
        let error = RemoteConfig::from_args(&[
            "--remote_executor=grpc://127.0.0.1:1",
            flag,
            "sentinel-secret",
        ])
        .unwrap_err();
        assert_eq!(error.to_string(), format!("{flag} must not be empty"));
        assert!(!format!("{error:?}").contains("sentinel-secret"));
    }
}
