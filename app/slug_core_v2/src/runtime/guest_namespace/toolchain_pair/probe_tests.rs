#[test]
fn locked_compiler_probe_requires_successful_gcc_stderr_without_clang() {
    let valid = |code, out: &[u8], err: &[u8]| {
        gcc_result(&RepositoryExecuteResult::new(code, out.into(), err.into()))
    };
    let gcc = b"Using built-in specs.\ngcc version 14.2.0 (test)\n";
    assert!(valid(0, b"", gcc));
    assert!(!valid(1, b"", gcc));
    assert!(!valid(0, b"output", gcc));
    assert!(!valid(0, b"", b""));
    assert!(!valid(0, b"", b"not gcc version 14"));
    assert!(!valid(0, b"", b"gcc version x"));
    assert!(!valid(0, b"", b"gcc version 14\nclang"));
}

fn probe_inputs() -> (RepositoryWorkspaceEpoch, impl Fn() -> RustTranscript) {
    probe_inputs_with_link("a")
}

fn probe_inputs_with_link(
    first: &'static str,
) -> (RepositoryWorkspaceEpoch, impl Fn() -> RustTranscript) {
    let start = write(&six_archives(&epochs()()), &files());
    let (one, a) = compiler_step(&start, first);
    let (two, b) = compiler_step(&one, "b");
    let (three, c) = compiler_step(&two, "empty.cc");
    (three.clone(), move || {
        let first = pinned(&start).completed_compiler(&one, &a).unwrap();
        let second = first.completed_compiler(&two, &b).unwrap();
        second.completed_compiler(&three, &c).unwrap()
    })
}

fn probe_step(
    epoch: &RepositoryWorkspaceEpoch,
    flag: &str,
    stderr: &[u8],
    changed: bool,
) -> (RepositoryWorkspaceEpoch, RepositoryWorkspaceOperationDemand) {
    use slug_bzlmod_v2::HostRepositoryLabelPathValue;
    use slug_bzlmod_v2::RepositoryWorkspaceArgument::String;
    use slug_bzlmod_v2::RepositoryWorkspaceEntry;
    use slug_bzlmod_v2::RepositoryWorkspaceExecute;
    use slug_bzlmod_v2::RepositoryWorkspaceNode;
    use slug_bzlmod_v2::RepositoryWorkspaceReadViewManifest;
    let cc = &epoch.transcripts().unwrap()[0];
    let slot = cc.reservation();
    let call = RepositoryWorkspaceExecute::new(
        Arc::from([String("/usr/bin/gcc".into()), String(flag.into())]),
        slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
        Default::default(),
        600,
        true,
        HostRepositoryLabelPathValue::new(
            slot.display_root().clone(),
            PathObservationNamespace::Materialization(slot.instance()),
        )
        .unwrap(),
        RepositoryWorkspaceReadViewManifest::empty(slot),
    )
    .unwrap();
    let request = cc
        .request(RepositoryWorkspaceOperation::Execute(call))
        .unwrap();
    let mut entries = cc.current().entries().to_vec();
    if changed {
        let file = RepositoryWorkspaceNode::File(vec![1].into());
        entries[cc.current().entry_index("empty.cc").unwrap()] =
            RepositoryWorkspaceEntry::new("empty.cc".into(), 0o755, file).unwrap();
    }
    let captured = RepositoryExecuteResult::new(0, Arc::from([]), stderr.into());
    let after = epoch
        .complete(
            request.clone(),
            RepositoryWorkspaceResult::Execute(captured),
            RepositoryWorkspaceMode::Process,
            entries,
        )
        .unwrap();
    (
        after,
        RepositoryWorkspaceOperationDemand::new(Arc::new(request), Arc::from([])).unwrap(),
    )
}

#[test]
fn locked_compiler_probe_pins_one_process_transition_without_writes() {
    let (three, inputs) = probe_inputs();
    let (four, first) = probe_step(&three, "-v", b"gcc version 14\n", false);
    let (modified, _) = probe_step(&three, "-v", b"gcc version 14\n", true);
    assert!(inputs().completed_compiler(&four, &first).is_none());
    assert!(inputs().completed_probe(&modified, &first).is_none());
    let receipt = inputs().completed_probe(&four, &first).unwrap();
    let (_, second) = probe_step(&four, "-v", b"gcc version 14\n", false);
    assert_eq!(first.request().operation(), second.request().operation());
    let (_, cc) = receipt.current_pair(&four).unwrap();
    assert!(cc.is_exact_next_request(second.request()));
    assert!(!receipt.probes_complete(&four));
    assert!(receipt.completed_probe(&four, &first).is_none());
}

#[test]
fn locked_compiler_tools_accept_two_independent_captures_but_no_third() {
    let (three, inputs) = probe_inputs();
    let (four, first) = probe_step(&three, "-v", b"gcc version 14\n", false);
    let (five, second) = probe_step(&four, "-v", b"second\ngcc version 14\n", false);
    let receipt = inputs()
        .completed_probe(&four, &first)
        .unwrap()
        .completed_probe(&five, &second)
        .unwrap();
    assert!(receipt.probes_complete(&five));
    assert!(!receipt.probes_complete(&four));
    let (rebuilt, _) = probe_step(&four, "-v", b"second\ngcc version 14\n", false);
    assert!(!receipt.probes_complete(&rebuilt));
    let (six, third) = probe_step(&five, "-v", b"gcc version 14\n", false);
    assert!(!receipt.probes_complete(&six));
    assert!(receipt.completed_probe(&six, &third).is_none());
}

#[test]
fn locked_compiler_tools_require_the_same_probe_on_the_exact_first_result() {
    let (three, inputs) = probe_inputs();
    let gcc = b"gcc version 14\n".as_slice();
    let (four, first) = probe_step(&three, "-v", gcc, false);
    let receipt = || inputs().completed_probe(&four, &first).unwrap();
    let (other, _) = probe_step(&three, "-v", gcc, false);
    let (_, alias) = probe_step(&other, "-v", gcc, false);
    let (five, second) = probe_step(&four, "-v", gcc, false);
    assert_eq!(alias.request(), second.request());
    assert!(receipt().completed_probe(&five, &alias).is_none());
    for (flag, stderr, changed) in [
        ("--version", gcc, false),
        ("-v", b"gcc version 14\nclang", false),
        ("-v", gcc, true),
    ] {
        let (bad, demand) = probe_step(&four, flag, stderr, changed);
        assert!(receipt().completed_probe(&bad, &demand).is_none());
    }
}

fn template_inputs(first: &'static str) -> (RepositoryWorkspaceEpoch, impl Fn() -> RustTranscript) {
    let (three, inputs) = probe_inputs_with_link(first);
    let (four, a) = probe_step(&three, "-v", b"gcc version 14\n", false);
    let (five, b) = probe_step(&four, "-v", b"gcc version 14\n", false);
    (five.clone(), move || {
        inputs()
            .completed_probe(&four, &a)
            .unwrap()
            .completed_probe(&five, &b)
            .unwrap()
    })
}

fn template_step(
    epoch: &RepositoryWorkspaceEpoch,
    path: &str,
    mode: u16,
    source: &str,
) -> (RepositoryWorkspaceEpoch, RepositoryWorkspaceOperationDemand) {
    use slug_bzlmod_v2::HostRepositoryLabelPathValue;
    use slug_bzlmod_v2::RepositoryWorkspaceEntry;
    use slug_bzlmod_v2::RepositoryWorkspaceNode;

    let cc = &epoch.transcripts().unwrap()[0];
    let script = b"#!/bin/sh\n".to_vec();
    let request = cc
        .request(RepositoryWorkspaceOperation::Template {
            path: path.into(),
            body: script.clone().into(),
            mode,
            source: HostRepositoryLabelPathValue::new(
                NormalizedAbsolutePath::new(source).unwrap(),
                PathObservationNamespace::Host,
            )
            .unwrap(),
            source_body: script.clone().into(),
            substitutions: Default::default(),
        })
        .unwrap();
    let mut entries = cc.current().entries().to_vec();
    entries.retain(|entry| entry.path() != path);
    let node = RepositoryWorkspaceNode::File(script.into());
    entries.push(RepositoryWorkspaceEntry::new(path.into(), mode, node).unwrap());
    entries.sort_unstable_by(|a, b| a.path().cmp(b.path()));
    let after = epoch
        .complete(
            request.clone(),
            RepositoryWorkspaceResult::Unit,
            RepositoryWorkspaceMode::Process,
            entries,
        )
        .unwrap();
    (
        after,
        RepositoryWorkspaceOperationDemand::new(Arc::new(request), Arc::from([])).unwrap(),
    )
}

#[test]
fn locked_compiler_templates_pin_three_ordered_insertions_and_both_probes() {
    let (mut epoch, inputs) = template_inputs("a");
    let mut receipt = inputs();
    for path in [
        "validate_static_library.sh",
        "cc_wrapper.sh",
        "deps_scanner_wrapper.sh",
    ] {
        let (after, demand) = template_step(&epoch, path, 0o755, "/source");
        let (rebuilt, _) = template_step(&epoch, path, 0o755, "/source");
        assert!(!receipt.probes_complete(&after));
        receipt = receipt.completed_template(&after, &demand).unwrap();
        assert!(receipt.probes_complete(&after));
        assert!(!receipt.probes_complete(&epoch));
        assert!(!receipt.probes_complete(&rebuilt));
        epoch = after;
    }
    let (extra, demand) = template_step(&epoch, "extra.sh", 0o755, "/source");
    assert!(receipt.completed_template(&extra, &demand).is_none());
}

#[test]
fn locked_compiler_templates_reject_wrong_order_mode_source_and_replacement() {
    let first = "validate_static_library.sh";
    let (five, inputs) = template_inputs("a");
    for (path, mode) in [("cc_wrapper.sh", 0o755), (first, 0o644)] {
        let (after, demand) = template_step(&five, path, mode, "/source");
        assert!(inputs().completed_template(&after, &demand).is_none());
    }
    let (after, _) = template_step(&five, first, 0o755, "/source");
    let (_, alias) = template_step(&five, first, 0o755, "/other");
    assert!(inputs().completed_template(&after, &alias).is_none());
    let (five, inputs) = template_inputs(first);
    let (after, overwrite) = template_step(&five, first, 0o755, "/source");
    assert!(inputs().completed_template(&after, &overwrite).is_none());
}
