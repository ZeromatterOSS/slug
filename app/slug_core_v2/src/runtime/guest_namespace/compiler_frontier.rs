//! rules_cc 0.2.17, cc/private/toolchain/unix_cc_configure.bzl:272–273,
//! 332–340, 350–496. The two _is_clang calls require distinct permissions.
use slug_bzlmod_v2::RepositorySourceSnapshotState;
use slug_bzlmod_v2::RepositoryWorkspaceArgument as Argument;
use slug_bzlmod_v2::RepositoryWorkspaceOperation as Operation;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;

use super::*;

pub(super) struct Run {
    goal: ConfiguredGoal,
    source: RepositorySourceSnapshotState,
    pub(super) names: usize,
}

impl Run {
    pub(super) fn start(
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        goal: ConfiguredGoal,
    ) -> Result<Self, NativeDemandSessionError> {
        // The toolchain registration already acquired this snapshot on
        // the source lease, before the compiler reservation existed.
        let epoch = command.current_source_snapshot_epoch();
        let source = epoch
            .states()
            .and_then(|states| {
                states.iter().find(|state| {
                    state.reservation().repository().as_str() == Profile::RulesCc.repo()
                })
            })
            .ok_or_else(|| refused("missing_compiler_source"))?
            .clone();
        let names = compiler_environment::consume(command, need)?;
        Ok(Self {
            goal,
            source,
            names,
        })
    }

    pub(super) async fn observe(
        &self,
        tx: &mut dice::DiceTransaction,
        command: &NativeDemandCommand<'_>,
        rust: &toolchain_pair::RustTranscript,
        need: &SourcePreparationNeeds,
    ) -> Result<Grant, NativeDemandSessionError> {
        let index = rust.compiler_len();
        let templates = self.goal == ConfiguredGoal::ConsumeCompilerTemplates;
        let lookup = (self.goal == ConfiguredGoal::ConsumeCompilerTools && index == 5)
            || (templates && (5..=8).contains(&index));
        if !lookup {
            self.pending(command, rust, need)?;
        }
        let current = compiler_inputs::source(tx, command).await?;
        if !current.same_allocation(&self.source) {
            return Err(refused("changed_compiler_source"));
        }
        if !lookup {
            return Ok(Grant::None);
        }
        if !rust.compiler_probes_complete(command) {
            return Err(refused("missing_compiler_probes"));
        }
        if let Some(demand) = compiler_search::verify(tx, command, need, templates).await? {
            if index != 5 {
                return Err(refused("late_compiler_search"));
            }
            return Ok(Grant::CompilerTool(demand));
        }
        use compiler_template::Step;
        let step = compiler_template::observe(tx, command, need, &self.source, index).await?;
        match step {
            Step::Stat if !templates => Ok(Grant::CompilerTemplate),
            Step::Stat | Step::Bytes if templates && index < 8 => Ok(Grant::CompilerSource {
                index,
                bytes: matches!(step, Step::Bytes),
            }),
            Step::Ready if templates => {
                self.pending(command, rust, need)?;
                Ok(if index == 8 {
                    Grant::CompilerLinker
                } else {
                    Grant::CompilerWrite(index)
                })
            }
            _ => Err(refused("unexpected_compiler_template_input")),
        }
    }

    fn pending<'a>(
        &self,
        command: &NativeDemandCommand<'_>,
        rust: &toolchain_pair::RustTranscript,
        need: &'a SourcePreparationNeeds,
    ) -> Result<&'a RepositoryWorkspaceOperationDemand, NativeDemandSessionError> {
        let demand = need
            .workspace_operations()
            .values()
            .next()
            .ok_or_else(|| refused("missing_compiler_operation"))?;
        if *need != SourcePreparationNeeds::repository_workspace_operation(demand.clone())
            || !rust.compiler_request(command, demand)
            || !demand.selected_entries().is_empty()
            || !demand.file_tail().is_empty()
            || !matches!(demand.declared_sources(), [source] if source.same_allocation(&self.source))
            || !command
                .current_source_snapshot_epoch()
                .find(self.source.reservation().request())
                .ok()
                .flatten()
                .is_some_and(|state| state.same_allocation(&self.source))
        {
            return Err(refused("wrong_compiler_request"));
        }
        if !matches_operation(
            demand.request(),
            &self.source,
            &command.inputs.request.repository_environment,
        ) {
            return Err(refused("wrong_compiler_operation"));
        }
        Ok(demand)
    }

    pub(super) fn advance(
        &self,
        command: &mut NativeDemandCommand<'_>,
        rust: toolchain_pair::RustTranscript,
        need: &SourcePreparationNeeds,
        scope: &source_service::SourceServiceScope,
        goal: ConfiguredGoal,
    ) -> Result<Option<toolchain_pair::RustTranscript>, NativeDemandSessionError> {
        if goal != self.goal {
            return Err(refused("changed_compiler_permit"));
        }
        let demand = self.pending(command, &rust, need)?;
        let index = rust.compiler_len();
        if index >= 5 && (goal != ConfiguredGoal::ConsumeCompilerTemplates || index >= 8) {
            return Err(refused("excess_compiler_records"));
        }
        let probe = matches!(demand.request().operation(), Operation::Execute(_));
        if probe {
            match serve_probe(self.goal, index) {
                Some(true) => {}
                Some(false) => {
                    eprintln!("SLUG_LOCKED_COMPILER_STOP records={index} argv=2 executed=false");
                    return Ok(None);
                }
                None => return Err(refused("unexpected_compiler_probe")),
            }
        }
        let prior = scope.snapshot();
        if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Workspaces {
            return Err(refused("wrong_compiler_progress"));
        }
        if !same_source_usage(prior, scope.snapshot()) {
            return Err(refused("unexpected_compiler_source_charge"));
        }
        let next = if probe {
            let next = rust.after_probe(command, demand)?;
            eprintln!("SLUG_LOCKED_COMPILER_PROBE index={index} exit=0 unchanged=true");
            next
        } else if index >= 5 {
            let next = rust.after_template(command, demand)?;
            eprintln!("SLUG_LOCKED_COMPILER_WRITE index={index}");
            next
        } else {
            let next = rust.after_compiler(command, demand)?;
            eprintln!("SLUG_LOCKED_COMPILER_INPUT index={index}");
            next
        };
        Ok(Some(next))
    }
}

// find_cc and configure_unix_toolchain ask the same question. They are
// two different observations even though the operands are identical.
fn serve_probe(goal: ConfiguredGoal, index: usize) -> Option<bool> {
    use ConfiguredGoal::*;
    match (goal, index) {
        (ConsumeCompilerProbe, 3) | (ConsumeCompilerTools | ConsumeCompilerTemplates, 3 | 4) => {
            Some(true)
        }
        (ConsumeCompilerInputs, 3) | (ConsumeCompilerProbe, 4) => Some(false),
        _ => None,
    }
}

fn same_source_usage(
    before: source_service::SourceServiceCounters,
    after: source_service::SourceServiceCounters,
) -> bool {
    after.registry_attempts == before.registry_attempts
        && after.registry_admitted_bytes == before.registry_admitted_bytes
        && after.source_attempts == before.source_attempts
        && after.transferred_bytes == before.transferred_bytes
        && after.decoded_bytes == before.decoded_bytes
        && after.written_bytes == before.written_bytes
}

// The resolver authenticated this singleton in the original transaction.
// It has since drained. Supply only the requested fact, never a file read.
pub(super) fn progress(
    guard: &mut NativeDemandAbortGuard<'_>,
    need: &SourcePreparationNeeds,
    demand: &PathObservationDemand,
    scope: &source_service::SourceServiceScope,
    completed: usize,
) -> Result<(), NativeDemandSessionError> {
    use slug_workspace_v2::NeedPathObservations;
    let before = guard.command().path_observations.clone();
    if demand.namespace() != PathObservationNamespace::Host
        || !matches!(
            demand.operation(),
            PathObservationOperation::DirectoryTraversal
                | PathObservationOperation::Lstat
                | PathObservationOperation::ReadLink
        )
        || *need != SourcePreparationNeeds::path(NeedPathObservations::singleton(demand.clone()))
        || before.get(demand).is_some()
    {
        return Err(refused("unexpected_compiler_path"));
    }
    let prior = scope.snapshot();
    if guard.progress(need)? != NativeDemandProgress::Paths {
        return Err(refused("wrong_compiler_path_progress"));
    }
    if !same_source_usage(prior, scope.snapshot())
        || !extended(&before, &guard.command().path_observations, demand)
    {
        return Err(refused("unexpected_compiler_path_delta"));
    }
    eprintln!("SLUG_LOCKED_COMPILER_PATH index={completed}");
    Ok(())
}

// The original transaction authenticated this exact source, anchor and
// demand. Only FileBytes may charge an acquisition for these templates.
pub(super) fn source_progress(
    guard: &mut NativeDemandAbortGuard<'_>,
    need: &SourcePreparationNeeds,
    scope: &source_service::SourceServiceScope,
    index: usize,
    bytes: bool,
    completed: usize,
) -> Result<(), NativeDemandSessionError> {
    use slug_workspace_v2::NeedPathObservations;
    let Some([key]) = need
        .only_path_observations()
        .map(NeedPathObservations::demands)
    else {
        return Err(refused("missing_compiler_template_path"));
    };
    let op = if bytes {
        PathObservationOperation::FileBytes
    } else {
        PathObservationOperation::Lstat
    };
    let before = guard.command().path_observations.clone();
    if !(5..=7).contains(&index)
        || completed != 2 * (index - 5) + usize::from(bytes)
        || !matches!(
            key.namespace(),
            PathObservationNamespace::Materialization(_)
        )
        || key.operation() != op
        || *need != SourcePreparationNeeds::path(NeedPathObservations::singleton(key.clone()))
        || before.get(key).is_some()
    {
        return Err(refused("unexpected_compiler_template_path"));
    }
    let mut expected = scope.snapshot();
    if guard.progress(need)? != NativeDemandProgress::Paths {
        return Err(refused("wrong_compiler_template_progress"));
    }
    let observed = &guard.command().path_observations;
    if !extended(&before, observed, key) {
        return Err(refused("wrong_compiler_template_delta"));
    }
    if bytes {
        let Some(PathObservationResult::FileBytes(PathOperationResult::Present(body))) =
            observed.get(key).map(Arc::as_ref)
        else {
            return Err(refused("missing_compiler_template_bytes"));
        };
        if !compiler_scripts::source_bytes(index, body) {
            return Err(refused("changed_compiler_template_bytes"));
        }
        expected.source_attempts += 1;
        expected.decoded_bytes += body.len() as u64;
    }
    let after = scope.snapshot();
    eprintln!(
        "SLUG_LOCKED_COMPILER_SOURCE index={index} bytes={bytes} attempts={}",
        after.source_attempts
    );
    if !same_source_usage(expected, after) {
        return Err(refused("wrong_compiler_template_charge"));
    }
    Ok(())
}

fn extended(
    before: &PathObservationEpoch,
    after: &PathObservationEpoch,
    demand: &PathObservationDemand,
) -> bool {
    before.get(demand).is_none()
        && after.get(demand).is_some()
        && before.observations().len() + 1 == after.observations().len()
        && before
            .observations()
            .iter()
            .all(|(key, value)| after.get(key) == Some(value))
}

fn matches_operation(
    request: &RepositoryWorkspaceRequest,
    source: &RepositorySourceSnapshotState,
    environment: &slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
) -> bool {
    let slot = request.reservation();
    if request.index() < 3 {
        return matches_input(request.index(), request.operation(), source);
    }
    match (request.index(), request.operation()) {
        (5..=7, operation) => compiler_scripts::matches(request.index(), operation, source),
        (3 | 4 | 8, Operation::Execute(call)) => {
            let argv = if request.index() == 8 {
                linker_argv(call.argv(), slot.display_root())
            } else {
                compiler_argv(call.argv())
            };
            argv && call.environment() == environment
                && call.overrides().is_empty()
                && call.quiet()
                && call.timeout_seconds() == 600
                && call.working_directory().namespace()
                    == PathObservationNamespace::Materialization(slot.instance())
                && call.working_directory().path() == slot.display_root()
                && call.read_views().validate_for(slot).is_ok()
                && matches!(call.read_views().views(), [view]
                    if view.source_state().is_some_and(|state| state.same_allocation(source)))
        }
        _ => false,
    }
}

fn matches_input(
    index: usize,
    operation: &Operation,
    source: &RepositorySourceSnapshotState,
) -> bool {
    match (index, operation) {
        (
            index @ (0 | 1),
            Operation::Symlink {
                path,
                target,
                source: Some(view),
            },
        ) => {
            let (link, member) = LINKS[index];
            path == link
                && view
                    .source_state()
                    .is_some_and(|state| state.same_allocation(source))
                && target.as_path() == source.reservation().display_root().as_path().join(member)
        }
        (
            2,
            Operation::File {
                path,
                body,
                mode: 0o755,
            },
        ) => path == "tools/cpp/empty.cc" && body.equals_slice(b"int main() {}"),
        _ => false,
    }
}

const LINKS: [(&str, &str); 2] = [
    (
        "cc_toolchain_config.bzl",
        "cc/private/toolchain/unix_cc_toolchain_config.bzl",
    ),
    (
        "armeabi_cc_toolchain_config.bzl",
        "cc/private/toolchain/armeabi_cc_toolchain_config.bzl",
    ),
];

// _find_linker_path uses str(ctx.path(...)) as its second argument.
// This request is checked but never dispatched by the templates permit.
fn linker_argv(argv: &[Argument], root: &NormalizedAbsolutePath) -> bool {
    let input = root.as_path().join("tools/cpp/empty.cc");
    matches!(argv, [
        Argument::String(cc), Argument::String(path), Argument::String(output),
        Argument::String(null), Argument::String(start), Argument::String(end),
        Argument::String(linker), Argument::String(verbose)
    ] if cc == "/usr/bin/gcc" && Some(path.as_str()) == input.to_str()
        && output == "-o" && null == "/dev/null"
        && start == "-Wl,--start-lib" && end == "-Wl,--end-lib"
        && linker == "-fuse-ld=lld" && verbose == "-v")
}

fn compiler_argv(argv: &[Argument]) -> bool {
    matches!(argv, [Argument::String(bin), Argument::String(flag)] if bin == "/usr/bin/gcc" && flag == "-v")
}

#[test]
fn locked_compiler_templates_require_exact_lld_request_on_original_root() {
    let root = NormalizedAbsolutePath::new("/__slug_repositories__/cc").unwrap();
    let words = [
        "/usr/bin/gcc",
        "/__slug_repositories__/cc/tools/cpp/empty.cc",
        "-o",
        "/dev/null",
        "-Wl,--start-lib",
        "-Wl,--end-lib",
        "-fuse-ld=lld",
        "-v",
    ];
    let args = words.map(|s| Argument::String(s.into()));
    assert!(linker_argv(&args, &root));
    assert!(!linker_argv(&args[..7], &root));
    assert!(!linker_argv(
        &args,
        &NormalizedAbsolutePath::new("/another").unwrap()
    ));
    for i in 0..args.len() {
        let mut changed = args.clone();
        changed[i] = Argument::String("other".into());
        assert!(!linker_argv(&changed, &root));
    }
    let mut typed = args;
    typed[1] = Argument::Path(
        slug_bzlmod_v2::HostRepositoryLabelPathValue::new(
            NormalizedAbsolutePath::new(words[1]).unwrap(),
            PathObservationNamespace::Host,
        )
        .unwrap(),
    );
    assert!(!linker_argv(&typed, &root));
    assert_eq!(
        serve_probe(ConfiguredGoal::ConsumeCompilerTemplates, 8),
        None
    );
}

#[test]
fn locked_compiler_tools_stop_after_two_probes_and_one_fact_per_retry() {
    use ConfiguredGoal::*;
    use slug_workspace_v2::PathObservationOperation;
    use slug_workspace_v2::PathObservationResult;
    use slug_workspace_v2::PathOperationResult;
    for index in [3, 4] {
        assert_eq!(serve_probe(ConsumeCompilerTools, index), Some(true));
    }
    for index in [0, 2, 5, usize::MAX] {
        assert_eq!(serve_probe(ConsumeCompilerTools, index), None);
    }
    let key = |path: &str| {
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(path).unwrap(),
            PathObservationOperation::Lstat,
        )
    };
    let paths = [
        key("/usr/bin/gcov"),
        key("/usr/bin/llvm-cov"),
        key("/bin/llvm-cov"),
    ];
    let epoch = |keys: &[usize]| {
        PathObservationEpoch::new(keys.iter().map(|&i| {
            (
                paths[i].clone(),
                PathObservationResult::Lstat(PathOperationResult::Missing),
            )
        }))
        .unwrap()
    };
    let start = epoch(&[0]);
    let next = epoch(&[0, 1]);
    assert!(extended(&start, &next, &paths[1]));
    assert!(!extended(&start, &next, &paths[0]));
    assert!(!extended(&start, &next, &paths[2]));
    assert!(!extended(&start, &epoch(&[1, 2]), &paths[1]));
    assert!(!extended(&start, &epoch(&[0, 1, 2]), &paths[1]));
}

#[test]
fn locked_compiler_probe_only_serves_the_first_identical_request() {
    use ConfiguredGoal::*;
    assert_eq!(serve_probe(ConsumeCompilerInputs, 3), Some(false));
    assert_eq!(serve_probe(ConsumeCompilerInputs, 4), None);
    assert_eq!(serve_probe(ConsumeCompilerProbe, 3), Some(true));
    assert_eq!(serve_probe(ConsumeCompilerProbe, 4), Some(false));
    for index in [0, 1, 2, 5, usize::MAX] {
        assert_eq!(serve_probe(ConsumeCompilerProbe, index), None);
    }
    assert_eq!(serve_probe(ConsumeRustToolsTargets, 3), None);
}

#[test]
fn locked_compiler_inputs_stop_only_at_the_first_typed_probe() {
    let s = |value: &str| Argument::String(value.into());
    let gcc = "/usr/bin/gcc";
    assert!(compiler_argv(&[s(gcc), s("-v")]));
    for pair in [
        [gcc, "--version"],
        ["gcc", "-v"],
        ["/usr/bin/clang", "-v"],
        ["-v", gcc],
    ] {
        assert!(!compiler_argv(&pair.map(s)));
    }
    assert!(!compiler_argv(&[s(gcc), s("-v"), s("-E")]));
    let path = slug_bzlmod_v2::HostRepositoryLabelPathValue::new(
        NormalizedAbsolutePath::new(gcc).unwrap(),
        PathObservationNamespace::Host,
    )
    .unwrap();
    assert!(!compiler_argv(&[Argument::Path(path), s("-v")]));
}

#[test]
fn locked_compiler_inputs_bind_link_order_live_source_and_probe_contents() {
    use slug_bzlmod_v2::RepositorySourceSnapshotEntry;
    use slug_bzlmod_v2::RepositorySourceSnapshotNode;
    use slug_bzlmod_v2::RepositorySourceSnapshotReservation;
    use slug_bzlmod_v2::RepositoryWorkspaceReadView;
    use slug_workspace_v2::PathObservationInstanceId;
    let workspace = tempfile::tempdir().unwrap();
    let root = NormalizedAbsolutePath::new("/__slug_repositories__/s1/compiler").unwrap();
    let slot = Arc::new(
        RepositorySourceSnapshotReservation::new(
            crate::runtime::dice::workspace_source_request_for_test(workspace.path(), 17),
            root.clone(),
            PathObservationInstanceId::new(41),
        )
        .unwrap(),
    );
    let snapshot = || {
        RepositorySourceSnapshotState::new(
            slot.clone(),
            vec![
                RepositorySourceSnapshotEntry::new(
                    "".into(),
                    0o755,
                    RepositorySourceSnapshotNode::Directory,
                )
                .unwrap(),
            ],
        )
        .unwrap()
    };
    let source = snapshot();
    let link = |dst: usize, member: usize| Operation::Symlink {
        path: LINKS[dst].0.into(),
        target: NormalizedAbsolutePath::new(root.as_path().join(LINKS[member].1)).unwrap(),
        source: Some(RepositoryWorkspaceReadView::from_source(source.clone()).unwrap()),
    };
    for i in 0..2 {
        assert!(matches_input(i, &link(i, i), &source));
        assert!(!matches_input(i, &link(i, i), &snapshot()));
        assert!(!matches_input(i, &link(i, 1 - i), &source));
        assert!(!matches_input(i, &link(1 - i, i), &source));
        assert!(!matches_input(1 - i, &link(i, i), &source));
    }
    let file = |mode, body: &[u8]| Operation::File {
        path: "tools/cpp/empty.cc".into(),
        body: body.to_vec().into(),
        mode,
    };
    let body = b"int main() {}";
    assert!(matches_input(2, &file(0o755, body), &source));
    assert!(!matches_input(2, &file(0o644, body), &source));
    assert!(!matches_input(2, &file(0o755, b""), &source));
    assert!(!matches_input(3, &file(0o755, body), &source));
}
