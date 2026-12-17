//! Native renderer/ownership contracts; actual Starlark evaluation has Analysis tests.
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use compact_str::CompactString;
use slug_build_api_v2::*;
use slug_configuration_v2::CanonicalStringMap;
use slug_configuration_v2::HostPathFlavor;
use slug_configuration_v2::NormalizedBazelPath;
use slug_configuration_v2::RetainedActionEnvironment;
use slug_identity_v2::CanonicalLabel;

mod root_support;

#[derive(Debug)]
enum Behavior {
    Echo,
    Fail,
    Oversized,
    ExplicitDirectory,
}

#[derive(Debug)]
struct MockRuntime {
    behavior: Behavior,
    calls: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
}
impl Drop for MockRuntime {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}
impl RuntimeMapper for MockRuntime {
    fn map_batch(
        &self,
        values: &[AnalysisValue],
        directory: &dyn ArgsDirectoryContext,
    ) -> Result<Vec<CompactString>, ArgsExpansionError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match self.behavior {
            Behavior::Fail => Err(ArgsExpansionError::Callback("deliberate failure".into())),
            Behavior::Oversized => Ok(vec!["x".into(); 65_537]),
            Behavior::ExplicitDirectory => {
                let [value] = values else { unreachable!() };
                let AnalysisValueKind::Artifact(artifact) = value.kind() else {
                    unreachable!()
                };
                Ok(directory
                    .list(artifact)?
                    .iter()
                    .map(|child| child.path().as_ref().into())
                    .collect())
            }
            Behavior::Echo => values
                .iter()
                .map(|value| match value.kind() {
                    AnalysisValueKind::String(text) => Ok(text.into()),
                    AnalysisValueKind::Artifact(artifact) => Ok(artifact.path().as_ref().into()),
                    _ => Err(ArgsExpansionError::InvalidReturn(
                        "mock expects strings or Files".into(),
                    )),
                })
                .collect(),
        }
    }
}

fn mapper(
    receiver: AnalysisValue,
    behavior: Behavior,
    calls: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
) -> RetainedArgsMapper {
    let mut graph = CallableGraphBuilder::new();
    let native = graph.reserve().unwrap();
    let atom = graph.native_atom(receiver).unwrap();
    graph.set_node(native, CallableNode::Native(atom)).unwrap();
    graph
        .set_original_slot(native, PublishedRootSlot::new(native.index()).unwrap())
        .unwrap();
    let root = graph.reserve().unwrap();
    graph
        .set_node(
            root,
            CallableNode::Intrinsic(CallableIntrinsic {
                api: NativeCallableApiId::new("test.echo", 1).unwrap(),
                parameters: Arc::from([]),
                return_annotation: None,
                receiver: Some(PublishedEdge::Local(native)),
            }),
        )
        .unwrap();
    graph
        .set_original_slot(root, PublishedRootSlot::new(root.index()).unwrap())
        .unwrap();
    RetainedArgsMapper::from_published(
        graph
            .seal(Arc::new(TestOriginals))
            .unwrap()
            .value(root)
            .unwrap(),
        Arc::new(MockRuntime {
            behavior,
            calls,
            drops,
        }),
    )
    .unwrap()
}

fn options() -> RetainedVectorOptions {
    RetainedVectorOptions {
        arg_name: None,
        format_each: None,
        before_each: None,
        join_with: None,
        format_joined: None,
        omit_if_empty: true,
        uniquify: false,
        expand_directories: true,
        terminate_with: None,
    }
}

fn source(inputs: RetainedArgsInputs, mapper: RetainedArgsMapper) -> RetainedVectorSource {
    RetainedVectorSource::Mapped {
        inputs,
        mapper,
        registration_location: Some("//:unrelated.bzl:7".into()),
    }
}

fn recipe(inputs: RetainedArgsInputs, mapper: RetainedArgsMapper) -> RetainedArgsRecipe {
    RetainedArgsRecipe::new(
        vec![RetainedArgCall::AddAll(RetainedVectorArg::new(
            source(inputs, mapper),
            options(),
        ))],
        RetainedParamFileFormat::Multiline,
    )
}

fn depset(name: &str) -> AnalysisDepset {
    AnalysisDepset::new(
        DepsetOrder::Default,
        vec![AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(&format!("@@//pkg:{name}")).unwrap(),
        ))],
        Vec::new(),
    )
    .unwrap()
}

#[test]
fn deferred_callback_rendering_orders_formats_unique_join_and_retains_runtime_guard() {
    let calls = Arc::new(AtomicUsize::new(0));
    let drops = Arc::new(AtomicUsize::new(0));
    let mapper = mapper(
        AnalysisValue::none(),
        Behavior::Echo,
        calls.clone(),
        drops.clone(),
    );
    let inputs = RetainedArgsInputs::Sequence(
        vec![
            AnalysisValue::string("b"),
            AnalysisValue::string("a"),
            AnalysisValue::string("b"),
        ]
        .into(),
    );
    let mut all = options();
    all.arg_name = Some("--paths".into());
    all.before_each = Some("--next".into());
    all.format_each = Some("value=%s".into());
    all.uniquify = true;
    all.terminate_with = Some("--end".into());
    let mut joined = options();
    joined.join_with = Some("|".into());
    joined.format_joined = Some("joined=%s".into());
    let recipe = RetainedArgsRecipe::new(
        vec![
            RetainedArgCall::AddAll(RetainedVectorArg::new(
                source(inputs.clone(), mapper.clone()),
                all,
            )),
            RetainedArgCall::AddJoined(RetainedVectorArg::new(
                source(inputs, mapper.clone()),
                joined,
            )),
        ],
        RetainedParamFileFormat::Multiline,
    );
    drop(mapper);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "callback must stay deferred"
    );
    assert_eq!(
        drops.load(Ordering::SeqCst),
        0,
        "recipe must own the actual callback guard"
    );
    assert_eq!(
        recipe.render().unwrap(),
        [
            "--paths",
            "--next",
            "value=b",
            "--next",
            "value=a",
            "--end",
            "joined=b|a|b"
        ]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    drop(recipe);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn deferred_callback_recipe_and_spawn_share_native_alias_identity() {
    let make = |captured: AnalysisDepset, input: AnalysisDepset| {
        let mapper = mapper(
            AnalysisValue::depset(captured),
            Behavior::Echo,
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        );
        recipe(RetainedArgsInputs::Depset(input), mapper)
    };
    let shared = depset("input");
    let aliased = make(shared.clone(), shared);
    let split = make(depset("input"), depset("input"));
    assert_eq!(aliased.render().unwrap(), split.render().unwrap());
    assert_ne!(
        aliased, split,
        "capture and input aliases are one semantic graph"
    );
    let shared = depset("input");
    assert_eq!(aliased, make(shared.clone(), shared));
    let spawn = |args: RetainedArgsRecipe, input: AnalysisDepset| {
        SpawnSpec::new(
            RetainedSpawnInvocation::Executable(SpawnExecutable::Path(
                NormalizedBazelPath::new(HostPathFlavor::Unix, "tool").unwrap(),
            )),
            RetainedCommandLine::new(vec![RetainedCommandLineSegment::ArgsSnapshot(
                RetainedSpawnArgsSnapshot::new(args, None),
            )]),
            ArtifactInputs::new(vec![ArtifactInputSource::Depset(
                RetainedArtifactInputs::new(input).unwrap(),
            )]),
            ArtifactInputs::new(Vec::new()),
            vec![ActionOutput::new(
                root_support::root(),
                "out",
                ActionOutputKind::File,
            )],
            None,
            RetainedActionEnvironment::default(),
            CanonicalStringMap::default(),
            "Generic",
            None::<&str>,
        )
    };
    let shared = depset("input");
    let aliased = spawn(make(shared.clone(), shared.clone()), shared);
    let split = spawn(make(depset("input"), depset("input")), depset("input"));
    assert_eq!(aliased.render_argv().unwrap(), split.render_argv().unwrap());
    assert_ne!(aliased, split);
}

#[test]
fn deferred_callback_failures_limits_and_execution_directory_capability_propagate() {
    for (behavior, message) in [
        (Behavior::Fail, "deliberate failure"),
        (Behavior::Oversized, "callback output count"),
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let mapper = mapper(
            AnalysisValue::none(),
            behavior,
            calls.clone(),
            Arc::new(AtomicUsize::new(0)),
        );
        let recipe = recipe(
            RetainedArgsInputs::Sequence(vec![AnalysisValue::string("input")].into()),
            mapper,
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let error = recipe.render().unwrap_err().to_string();
        assert!(
            error.contains("//:unrelated.bzl:7") && error.contains(message),
            "{error}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(recipe.render_write_content().is_err());
    }
    let tree = AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:owner").unwrap(),
            b"configuration".as_slice(),
        ),
        output: ActionOutput::new(root_support::root(), "tree", ActionOutputKind::Directory),
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let mapper = mapper(
        AnalysisValue::none(),
        Behavior::Echo,
        calls.clone(),
        Arc::new(AtomicUsize::new(0)),
    );
    let recipe = recipe(
        RetainedArgsInputs::Sequence(vec![AnalysisValue::artifact(tree.clone())].into()),
        mapper,
    );
    assert_eq!(
        recipe.render().unwrap(),
        [tree.path().into_owned()],
        "query receives the declared directory itself"
    );
    let error = recipe
        .render_with_context(&UnsupportedTreeArgsDirectoryContext)
        .unwrap_err()
        .to_string();
    assert!(error.contains("unsupported"), "{error}");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "execution must refuse unavailable tree metadata before invoking callback"
    );
}

fn quota_spawn(segments: Vec<RetainedCommandLineSegment>) -> SpawnSpec {
    SpawnSpec::new(
        RetainedSpawnInvocation::Executable(SpawnExecutable::Path(
            NormalizedBazelPath::new(HostPathFlavor::Unix, "tool").unwrap(),
        )),
        RetainedCommandLine::new(segments),
        ArtifactInputs::new(Vec::new()),
        ArtifactInputs::new(Vec::new()),
        vec![ActionOutput::new(
            root_support::root(),
            "out",
            ActionOutputKind::File,
        )],
        None,
        RetainedActionEnvironment::default(),
        CanonicalStringMap::default(),
        "Generic",
        None::<CompactString>,
    )
}

#[test]
fn conditional_param_file_invokes_deferred_callbacks_once_per_expansion() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mapper = mapper(
        AnalysisValue::none(),
        Behavior::Echo,
        calls.clone(),
        Arc::new(AtomicUsize::new(0)),
    );
    let recipe = recipe(
        RetainedArgsInputs::Sequence(vec![AnalysisValue::string("mapped")].into()),
        mapper,
    );
    let spawn = quota_spawn(vec![RetainedCommandLineSegment::ArgsSnapshot(
        RetainedSpawnArgsSnapshot::new(
            recipe,
            Some(RetainedSpawnParamFilePolicy::new("@%s", false)),
        ),
    )]);
    let limit = 2 * 512 + ("tool".len() + 1 + "mapped".len() + 1) as i32;
    let inline = spawn
        .expand_param_files_with_context(&UnsupportedTreeArgsDirectoryContext, limit)
        .unwrap();
    assert_eq!(inline.argv(), ["tool", "mapped"]);
    assert!(inline.param_files().is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let spilled = spawn
        .expand_param_files_with_context(&UnsupportedTreeArgsDirectoryContext, limit - 1)
        .unwrap();
    assert_eq!(spilled.param_files()[0].bytes(), b"mapped\n");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn observed_args_call_handles_lookalikes_and_postprocessing_in_one_render() {
    let calls = Arc::new(AtomicUsize::new(0));
    let callback = mapper(
        AnalysisValue::none(),
        Behavior::Echo,
        calls.clone(),
        Arc::default(),
    );
    let formatted = RetainedArgCall::AddAll(RetainedVectorArg::new(
        source(
            RetainedArgsInputs::Sequence(
                vec![
                    AnalysisValue::string("a"),
                    AnalysisValue::string("b"),
                    AnalysisValue::string("a"),
                ]
                .into(),
            ),
            callback,
        ),
        RetainedVectorOptions {
            format_each: Some("-Ldependency=%s".into()),
            uniquify: true,
            ..options()
        },
    ));
    let empty = RetainedArgCall::AddAll(RetainedVectorArg::new(
        RetainedVectorSource::Sequence(Arc::from([])),
        RetainedVectorOptions {
            omit_if_empty: true,
            ..options()
        },
    ));
    let same_spelling = RetainedArgCall::Scalar(RetainedScalarArg::new(
        None::<&str>,
        RetainedScalarValue::String("-Ldependency=a".into()),
        None::<&str>,
    ));
    let spawn = quota_spawn(vec![
        RetainedCommandLineSegment::LiteralRun(vec!["-Ldependency=a".into()].into()),
        RetainedCommandLineSegment::ArgsSnapshot(RetainedSpawnArgsSnapshot::new(
            RetainedArgsRecipe::new(
                vec![same_spelling, empty, formatted],
                RetainedParamFileFormat::Multiline,
            ),
            None,
        )),
        RetainedCommandLineSegment::LiteralRun(vec!["-Ldependency=b".into()].into()),
    ]);
    let expected = [
        "tool",
        "-Ldependency=a",
        "-Ldependency=a",
        "-Ldependency=a",
        "-Ldependency=b",
        "-Ldependency=b",
    ];
    assert_eq!(spawn.render_argv().unwrap(), expected);
    for (coordinate, expected_range) in [([1, 2], Some(3..5)), ([1, 1], Some(3..3)), ([0, 0], None)]
    {
        let before = calls.load(Ordering::SeqCst);
        let mut batches = 0;
        let (observed, range) = spawn
            .observe_unspilled_argv_mapped_call(
                &NoopArgsDirectoryContext,
                Vec::with_capacity(4),
                coordinate,
                |inputs, mapped| {
                    batches += 1;
                    assert_eq!(inputs.len(), 3);
                    assert_eq!(mapped.len(), 3);
                    for ((input, mapped), expected) in inputs.iter().zip(mapped).zip(["a", "b", "a"]) {
                        assert!(matches!(input.kind(), AnalysisValueKind::String(word) if word == expected));
                        assert_eq!(mapped.as_str(), expected);
                    }
                },
            )
            .unwrap();
        assert_eq!(observed.argv(), expected);
        assert_eq!(observed.segment_ends(), &[1, 2, 5, 6]);
        assert_eq!(range, expected_range);
        assert_eq!(batches, usize::from(coordinate == [1, 2]));
        assert_eq!(calls.load(Ordering::SeqCst), before + 1);
    }
}

#[test]
fn observed_mapped_calls_share_one_render_and_publish_ranges_only_on_success() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mapped = |word: &str, behavior| {
        RetainedArgCall::AddAll(RetainedVectorArg::new(
            source(
                RetainedArgsInputs::Sequence(vec![AnalysisValue::string(word)].into()),
                mapper(AnalysisValue::none(), behavior, runs.clone(), Arc::default()),
            ),
            options(),
        ))
    };
    let snapshot = |calls| {
        RetainedCommandLineSegment::ArgsSnapshot(RetainedSpawnArgsSnapshot::new(
            RetainedArgsRecipe::new(calls, RetainedParamFileFormat::Multiline),
            None,
        ))
    };
    let spawn = quota_spawn(vec![
        RetainedCommandLineSegment::LiteralRun(vec!["same".into()].into()),
        snapshot(vec![
            mapped("same", Behavior::Echo),
            RetainedArgCall::AddAll(RetainedVectorArg::new(
                RetainedVectorSource::Sequence(Arc::from([])),
                options(),
            )),
            mapped("next", Behavior::Echo),
        ]),
        snapshot(vec![mapped("last", Behavior::Echo)]),
    ]);
    let mut batches = Vec::new();
    let mut ranges = [None, None, None, None, None];
    let observed = spawn
        .observe_unspilled_argv_mapped_calls(
            &NoopArgsDirectoryContext,
            Vec::with_capacity(4),
            &[[0, 0], [1, 0], [1, 1], [1, 2], [2, 0]],
            &mut ranges,
            |slot, inputs, mapped| {
                let [input] = inputs else { panic!("one callback operand") };
                let [word] = mapped else { panic!("one mapped result") };
                assert!(matches!(input.kind(), AnalysisValueKind::String(text) if text == word.as_str()));
                batches.push((slot, word.to_string()));
            },
        )
        .unwrap();
    assert_eq!(observed.argv(), ["tool", "same", "same", "next", "last"]);
    assert_eq!(observed.segment_ends(), &[1, 2, 4, 5]);
    assert_eq!(ranges, [None, Some(2..3), Some(3..3), Some(3..4), Some(4..5)]);
    assert_eq!(
        batches,
        [(1, String::from("same")), (3, String::from("next")), (4, String::from("last"))],
    );
    assert_eq!(runs.load(Ordering::SeqCst), 3);

    let mut invalid = [None, None];
    for calls in [[[1, 0], [1, 0]], [[2, 0], [1, 0]]] {
        assert!(matches!(
            spawn.observe_unspilled_argv_mapped_calls(
                &NoopArgsDirectoryContext,
                Vec::with_capacity(4),
                &calls,
                &mut invalid,
                |_, _, _| panic!("invalid observation must precede mapper"),
            ),
            Err(ArgsExpansionError::Unsupported(_)),
        ));
    }
    let too_many = [[0, 0]; 9];
    let mut invalid = [const { None }; 9];
    assert!(matches!(
        spawn.observe_unspilled_argv_mapped_calls(
            &NoopArgsDirectoryContext,
            Vec::with_capacity(4),
            &too_many,
            &mut invalid,
            |_, _, _| panic!("invalid observation must precede mapper"),
        ),
        Err(ArgsExpansionError::Limit(_)),
    ));
    assert_eq!(runs.load(Ordering::SeqCst), 3);

    let spawn = quota_spawn(vec![snapshot(vec![
        mapped("first", Behavior::Echo),
        mapped("second", Behavior::Fail),
    ])]);
    let mut ranges = [Some(90..91), None];
    let mut visited = Vec::new();
    assert!(matches!(
        spawn.observe_unspilled_argv_mapped_calls(
            &NoopArgsDirectoryContext,
            Vec::with_capacity(2),
            &[[0, 0], [0, 1]],
            &mut ranges,
            |slot, _, _| visited.push(slot),
        ),
        Err(ArgsExpansionError::Callback(_)),
    ));
    assert_eq!(visited, [0]);
    assert_eq!(ranges, [Some(90..91), None]);
    assert_eq!(runs.load(Ordering::SeqCst), 5);
}

#[test]
fn observed_evaluator_file_call_keeps_exact_order_and_word_ranges() {
    let output = ActionOutput::new(root_support::root(), "same-path", ActionOutputKind::File);
    let file = |owner| AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(CanonicalLabel::parse(owner).unwrap(), b"config".as_slice()),
        output: output.clone(),
    };
    let (first, second) = (file("@@//:first"), file("@@//:second"));
    assert_ne!(first, second);
    let path = first.path().into_owned();
    assert_eq!(path.as_str(), second.path().as_ref());
    let direct = |file: &AnalysisArtifact| AnalysisDepsetGraphInput::Direct(AnalysisValue::artifact(file.clone()));
    let row = |depth, slots| {
        AnalysisDepsetGraphNode::new(
            AnalysisDepsetOccurrence::new(), DepsetOrder::Default, depth,
            AnalysisDepsetGraphRow::Successors(slots),
        ).with_evaluator_file_successors(true)
    };
    let files = AnalysisDepset::from_local_graph(vec![
        row(1, vec![direct(&first)]),
        row(1, vec![direct(&first), direct(&second)]),
        row(2, vec![AnalysisDepsetGraphInput::Local(0), AnalysisDepsetGraphInput::Local(1)]),
    ]).unwrap().pop().unwrap();

    let runs = Arc::new(AtomicUsize::new(0));
    let make_spawn = |behavior| {
        let arg_files = |evaluator| RetainedArgCall::AddAll(RetainedVectorArg::new(
            RetainedVectorSource::from_evaluator_depset(RetainedArgsDepset::new(files.clone()).unwrap(), evaluator),
            RetainedVectorOptions { before_each: Some("--arg-file".into()), ..options() },
        ));
        let terminal = RetainedArgCall::AddAll(RetainedVectorArg::new(
            source(
                RetainedArgsInputs::Sequence(vec![AnalysisValue::string("after")].into()),
                mapper(AnalysisValue::none(), behavior, runs.clone(), Arc::default()),
            ),
            options(),
        ));
        quota_spawn(vec![RetainedCommandLineSegment::ArgsSnapshot(
            RetainedSpawnArgsSnapshot::new(
                RetainedArgsRecipe::new(
                    vec![arg_files(false), arg_files(true), terminal],
                    RetainedParamFileFormat::Multiline,
                ),
                None,
            ),
        )])
    };
    let spawn = make_spawn(Behavior::Echo);
    let calls = [[0, 0], [0, 1], [0, 2]];
    for slot in [0, 1] {
        let mut files = Vec::new();
        let mut ranges = [None, None, None];
        let mut mapped_calls = 0;
        let observed = spawn.observe_unspilled_argv_calls_with_files(
            &NoopArgsDirectoryContext, Vec::with_capacity(2), &calls, &mut ranges,
            |slot, _, words| {
                assert_eq!(slot, 2);
                assert_eq!(words.len(), 1);
                assert_eq!(words[0].as_str(), "after");
                mapped_calls += 1;
            },
            (slot, |file: &AnalysisArtifact| files.push(file.clone())),
        ).unwrap();
        assert_eq!(mapped_calls, 1);
        assert_eq!(ranges, [Some(1..5), Some(5..9), Some(9..10)]);
        assert_eq!(observed.segment_ends(), &[1, 10]);
        assert!(observed.execution_directories_for(&spawn));
        let expected = ["--arg-file", path.as_str(), "--arg-file", path.as_str()];
        assert!(observed.argv()[5..9].iter().map(String::as_str).eq(expected));
        if slot == 0 {
            assert!(files.is_empty());
        } else {
            assert_eq!(files, [first.clone(), second.clone()]);
        }
        assert_eq!(observed.argv(), spawn.render_argv().unwrap().as_slice());
    }
    assert_eq!(runs.load(Ordering::SeqCst), 4);
    let mut invalid_ranges = [None, None, None];
    assert!(matches!(spawn.observe_unspilled_argv_calls_with_files(
        &NoopArgsDirectoryContext, Vec::with_capacity(2), &calls, &mut invalid_ranges,
        |_, _, _| unreachable!("invalid File slot must precede mapped invocation"),
        (calls.len(), |_: &AnalysisArtifact| unreachable!("invalid File slot")),
    ), Err(ArgsExpansionError::Unsupported(_))));
    assert_eq!(invalid_ranges, [None, None, None]);
    assert_eq!(runs.load(Ordering::SeqCst), 4);

    let failure = make_spawn(Behavior::Fail);
    let mut provisional = Vec::new();
    let mut ranges = [Some(20..21), None, None];
    assert!(matches!(failure.observe_unspilled_argv_calls_with_files(
        &NoopArgsDirectoryContext, Vec::with_capacity(2), &calls, &mut ranges,
        |_, _, _| unreachable!("failed callback has no result"),
        (1, |file: &AnalysisArtifact| provisional.push(file.clone())),
    ), Err(ArgsExpansionError::Callback(_))));
    assert_eq!(provisional, [first, second]);
    assert_eq!(ranges, [Some(20..21), None, None]);
}

#[test]
fn forced_spill_observation_uses_the_single_render_and_its_directory_context() {
    let calls = Arc::new(AtomicUsize::new(0));
    let tree = AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:owner").unwrap(),
            b"configuration".as_slice(),
        ),
        output: ActionOutput::new(root_support::root(), "tree", ActionOutputKind::Directory),
    };
    for (input, behavior, expected) in [
        (
            AnalysisValue::string("a b"),
            Behavior::Echo,
            Some("'a b'\n"),
        ),
        (
            AnalysisValue::artifact(tree.clone()),
            Behavior::ExplicitDirectory,
            None,
        ),
    ] {
        let call = RetainedArgCall::AddAll(RetainedVectorArg::new(
            source(
                RetainedArgsInputs::Sequence(vec![input].into()),
                mapper(
                    AnalysisValue::none(),
                    behavior,
                    calls.clone(),
                    Arc::default(),
                ),
            ),
            RetainedVectorOptions {
                expand_directories: false,
                ..options()
            },
        ));
        let spawn = quota_spawn(vec![RetainedCommandLineSegment::ArgsSnapshot(
            RetainedSpawnArgsSnapshot::new(
                RetainedArgsRecipe::new(vec![call], RetainedParamFileFormat::Shell),
                Some(RetainedSpawnParamFilePolicy::new("--params=@%s", true)),
            ),
        )]);
        let before = calls.load(Ordering::SeqCst);
        let observed = spawn
            .observe_unspilled_argv(&NoopArgsDirectoryContext, Vec::with_capacity(2))
            .unwrap();
        assert_eq!(observed.segment_ends(), &[1, 2]);
        let placement = observed.forced_param_placement(&spawn);
        assert_eq!(calls.load(Ordering::SeqCst), before + 1);
        let execution =
            spawn.expand_param_files_with_context(&UnsupportedTreeArgsDirectoryContext, 0);
        match expected {
            Some(expected) => {
                let placement = placement.unwrap();
                let execution = execution.unwrap();
                let [file] = execution.param_files() else {
                    panic!("one forced spill")
                };
                assert_eq!(
                    (
                        placement.segment,
                        placement.argument,
                        placement.lines,
                        placement.positional_words
                    ),
                    (0, 1, 1, 0)
                );
                assert_eq!(execution.argv()[1], format!("--params=@{}", file.path()));
                assert_eq!(file.bytes(), expected.as_bytes());
                assert_eq!(placement.bytes as usize, file.bytes().len());
            }
            None => {
                assert_eq!(observed.argv()[1], tree.path().as_ref());
                assert!(placement.is_none());
                assert!(
                    execution
                        .unwrap_err()
                        .to_string()
                        .contains("tracked tree metadata")
                );
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), before + 2);
    }
}

#[test]
fn native_expansion_preflights_repeated_formats_prefixes_and_delimiters() {
    let calls = Arc::new(AtomicUsize::new(0));
    let inputs = RetainedArgsInputs::Sequence(vec![AnalysisValue::string("x"); 65_536].into());
    let mapper = mapper(
        AnalysisValue::none(),
        Behavior::Echo,
        calls.clone(),
        Arc::new(AtomicUsize::new(0)),
    );
    for variant in 0..3 {
        let mut options = options();
        let repeated: CompactString = "p".repeat(1_100).into();
        match variant {
            0 => options.format_each = Some(format!("{repeated}%s").into()),
            1 => options.before_each = Some(repeated),
            _ => options.join_with = Some(repeated),
        }
        let vector = RetainedVectorArg::new(source(inputs.clone(), mapper.clone()), options);
        let call = if variant == 2 {
            RetainedArgCall::AddJoined(vector)
        } else {
            RetainedArgCall::AddAll(vector)
        };
        let recipe = RetainedArgsRecipe::new(vec![call], RetainedParamFileFormat::Multiline);
        assert!(
            matches!(recipe.render(), Err(ArgsExpansionError::Limit(ref reason))
            if reason.as_str() == "native expanded output bytes")
        );
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "forecast must not invoke callbacks again"
    );

    let mut joined = options();
    joined.join_with = Some("".into());
    joined.format_joined = Some("%s%s%s%s".into());
    let recipe = RetainedArgsRecipe::new(
        vec![RetainedArgCall::AddJoined(RetainedVectorArg::new(
            RetainedVectorSource::Sequence(
                vec![RetainedScalarValue::String(
                    "x".repeat(17 * 1024 * 1024).into(),
                )]
                .into(),
            ),
            joined,
        ))],
        RetainedParamFileFormat::Multiline,
    );
    assert!(matches!(recipe.render(), Err(ArgsExpansionError::Limit(_))));
}

#[test]
fn native_expansion_budgets_grouping_escaping_and_complete_consumers() {
    let mut grouped = options();
    grouped.before_each = Some("--flag".into());
    let recipe = RetainedArgsRecipe::new(
        vec![RetainedArgCall::AddAll(RetainedVectorArg::new(
            RetainedVectorSource::Sequence(
                vec![RetainedScalarValue::String("x".into()); 40_000].into(),
            ),
            grouped,
        ))],
        RetainedParamFileFormat::FlagPerLine,
    );
    let rendered = recipe.render().unwrap();
    assert_eq!(rendered.len(), 1);
    assert!(rendered[0].starts_with("--flag=x --flag x"));

    for format in [RetainedParamFileFormat::Shell, RetainedParamFileFormat::Gcc] {
        let size = if format == RetainedParamFileFormat::Shell {
            17
        } else {
            33
        };
        let recipe = RetainedArgsRecipe::new(
            vec![RetainedArgCall::Scalar(RetainedScalarArg::new(
                None::<CompactString>,
                RetainedScalarValue::String("'".repeat(size * 1024 * 1024).into()),
                None::<CompactString>,
            ))],
            format,
        );
        assert!(matches!(
            recipe.render_write_content(),
            Err(ArgsExpansionError::Limit(_))
        ));
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let mapper = mapper(
        AnalysisValue::none(),
        Behavior::Echo,
        calls.clone(),
        Arc::new(AtomicUsize::new(0)),
    );
    let mut formatted = options();
    formatted.format_each = Some(format!("{}%s", "p".repeat(1_200)).into());
    let recipe = RetainedArgsRecipe::new(
        vec![RetainedArgCall::AddAll(RetainedVectorArg::new(
            source(
                RetainedArgsInputs::Sequence(vec![AnalysisValue::string("x"); 30_000].into()),
                mapper,
            ),
            formatted,
        ))],
        RetainedParamFileFormat::Multiline,
    );
    let snapshot =
        RetainedCommandLineSegment::ArgsSnapshot(RetainedSpawnArgsSnapshot::new(recipe, None));
    assert!(matches!(
        quota_spawn(vec![snapshot.clone(), snapshot]).render_argv(),
        Err(ArgsExpansionError::Limit(_))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // Each file fits separately; all three must fail the joint preflight.
    let recipe = RetainedArgsRecipe::new(
        vec![RetainedArgCall::Scalar(RetainedScalarArg::new(
            None::<CompactString>,
            RetainedScalarValue::String("'".repeat(6 * 1024 * 1024).into()),
            None::<CompactString>,
        ))],
        RetainedParamFileFormat::Shell,
    );
    let snapshot = RetainedCommandLineSegment::ArgsSnapshot(RetainedSpawnArgsSnapshot::new(
        recipe,
        Some(RetainedSpawnParamFilePolicy::new("@%s", true)),
    ));
    assert!(matches!(
        quota_spawn(vec![snapshot.clone(), snapshot.clone(), snapshot]).expand_forced_param_files(),
        Err(SpawnCommandLineError::ArgsExpansion(
            ArgsExpansionError::Limit(_)
        ))
    ));

    let recipe = RetainedArgsRecipe::new(
        vec![RetainedArgCall::Scalar(RetainedScalarArg::new(
            None::<CompactString>,
            RetainedScalarValue::String("a'b".into()),
            None::<CompactString>,
        ))],
        RetainedParamFileFormat::Shell,
    );
    let expanded = quota_spawn(vec![RetainedCommandLineSegment::ArgsSnapshot(
        RetainedSpawnArgsSnapshot::new(
            recipe,
            Some(RetainedSpawnParamFilePolicy::new("@%s", true)),
        ),
    )])
    .expand_forced_param_files()
    .unwrap();
    assert_eq!(
        expanded.argv(),
        [
            "tool",
            &format!("@{}", root_support::exec_path("out-0.params"))
        ]
    );
    assert_eq!(expanded.param_files()[0].bytes(), b"'a'\\''b'\n");
}

#[derive(Debug)]
struct TestOriginals;
impl PublishedOriginalBinding for TestOriginals {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn root_count(&self) -> usize {
        2
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &[]
    }
}
