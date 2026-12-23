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
    let start = write(&six_archives(&epochs()()), &files());
    let (one, a) = compiler_step(&start, "a");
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
