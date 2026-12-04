//! A native repository executable through real NativeLink CAS.
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use slug_core_v2::runtime::ActionChainOutputTransport;
use slug_core_v2::runtime::NativeSourceScopeIntegrationTestProbe;
use slug_core_v2::runtime::PlannedActionOutputStaging;
use slug_core_v2::runtime::TargetPattern;
use slug_core_v2::runtime::TerminalOutput;

use super::original_repository_tests::Fixture;
use super::readback_endpoint::ReadbackEndpoint;
use super::readback_endpoint::ReadbackReceipt;
use super::*;

const OUTPUTS: [&str; 2] = ["readback.one", "readback.two"];
const DEFS: &str = r#"def _impl(ctx):
    one = ctx.actions.declare_file('readback.one')
    two = ctx.actions.declare_file('readback.two')
    ctx.actions.run(executable=ctx.attr.tool[DefaultInfo].files.to_list()[0], inputs=ctx.attr.input[DefaultInfo].files, outputs=[one, two], arguments=[one.path, two.path])
    return [DefaultInfo(files=depset([one, two]))]
readback = rule(implementation=_impl, attrs={'input': attr.label(allow_single_file=True), 'tool': attr.label(allow_single_file=True)})
"#;

struct Selected {
    scope: NativeSourceScopeIntegrationTestProbe,
    tool: ReapiDigest,
    outputs: [String; 2],
}

#[derive(Default)]
struct Calls {
    stage: AtomicUsize,
    cache: AtomicUsize,
    execute: AtomicUsize,
    stage_outputs: AtomicUsize,
    finish: AtomicUsize,
}

struct ProbedTransport {
    inner: ActionChainReapiTransport,
    readback_channel: tonic::transport::Channel,
    calls: Calls,
    worker_checks: Arc<AtomicUsize>,
    source_uploads: Arc<AtomicUsize>,
    client_retired: Arc<Mutex<Option<ReadbackRetirement>>>,
    selected: Mutex<Option<Selected>>,
}

impl ProbedTransport {
    fn new(backend: &str, endpoint: &ReadbackEndpoint) -> Self {
        Self {
            inner: ActionChainReapiTransport::new(
                RemoteConfig::from_args(&[&format!("--remote_executor={backend}")]).unwrap(),
            )
            .unwrap(),
            readback_channel: endpoint.channel(),
            calls: Calls::default(),
            worker_checks: Arc::default(),
            source_uploads: Arc::default(),
            client_retired: Arc::default(),
            selected: Mutex::default(),
        }
    }

    fn check_readback(
        &self,
        receipt: &ReadbackReceipt,
        completed: bool,
    ) -> (Selected, ReadbackRetirement) {
        let selected = self.selected.lock().unwrap().take().unwrap();
        let retired = self.client_retired.lock().unwrap().take().unwrap();
        let size = usize::try_from(selected.tool.size_bytes()).unwrap();
        assert_eq!(receipt.resource_name, format!("blobs/{}", selected.tool));
        assert_eq!(receipt.bytes, size);
        assert_eq!(receipt.eof, completed);
        // Start, two ready empty frames, data, and EOF on the recovery path.
        assert_eq!(
            self.worker_checks.load(Ordering::Acquire),
            4 + usize::from(completed)
        );
        assert!(retired.opens_closed);
        assert!(!super::readback_endpoint::verifier_live());
        assert_eq!(
            self.source_uploads.load(Ordering::Relaxed),
            usize::from(!completed)
        );
        assert_eq!(retired.verified, completed);
        assert_eq!(self.calls.stage.load(Ordering::Relaxed), 1);
        // The lookup missed before input readback began, including the attempt
        // that timed out before Execute.
        assert_eq!(self.calls.cache.load(Ordering::Relaxed), 1);
        for count in [
            &self.calls.execute,
            &self.calls.stage_outputs,
            &self.calls.finish,
        ] {
            assert_eq!(count.load(Ordering::Relaxed), usize::from(completed));
        }
        (selected, retired)
    }
}

impl ActionChainTransport for ProbedTransport {
    type Session = ActionChainReapiSession;
    type Staged = StagedChainAction;
    type Output = ActionChainRemoteResult;
    type Error = RemoteExecutionError;

    async fn start(
        &self,
        inputs: NativeActionChainInputs,
        args: &dyn slug_build_api_v2::ArgsDirectoryContext,
    ) -> Result<Self::Session, Self::Error> {
        let plan = inputs.plan().unwrap();
        assert!(plan.requested().is_some());
        let [step] = plan.actions() else {
            panic!("readback needs exactly one planned action");
        };
        let outputs = step.action().outputs();
        assert_eq!(
            outputs
                .iter()
                .map(ActionOutput::root_relative_path)
                .collect::<Vec<_>>(),
            OUTPUTS
        );
        let output_paths = std::array::from_fn(|index| outputs[index].path().to_owned());

        let tool = inputs
            .sources()
            .find(|source| {
                let label = source.label();
                source.anchor().is_some()
                    && label.package().repo().as_str() == "+repo+generated"
                    && label.package().package().as_str().is_empty()
                    && label.target().as_str() == "tool"
            })
            .expect("actual physical @generated//:tool");
        assert!(matches!(
            tool.namespace(),
            slug_workspace_v2::PathObservationNamespace::Materialization(_)
        ));
        assert_eq!(
            fs::symlink_metadata(tool.anchor().unwrap().root().as_path())
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound,
        );
        let digest = tool.digest();
        assert_eq!(
            inputs
                .sources()
                .filter(|source| source.digest() == digest)
                .count(),
            1
        );
        let tool = ReapiDigest::new(
            digest
                .sha256()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            digest.size_bytes(),
        )
        .unwrap();
        let scope = inputs.source_scope_probe_for_integration_test().unwrap();

        let mut session = self.inner.start(inputs, args).await?;
        assert!(matches!(
            session.templates.as_slice(),
            [Template::Spawn { .. }]
        ));
        session.readback_probe = Some(ReadbackProbe {
            digest: tool.clone(),
            companion: super::readback_endpoint::companion().0,
            cache: Arc::new(
                CacheClient::new(
                    self.readback_channel.clone(),
                    String::new(),
                    TransferPolicy {
                        max_batch_bytes: 1,
                        ..TransferPolicy::default()
                    },
                )
                .map_err(cache_error)?,
            ),
            worker_checks: self.worker_checks.clone(),
            source_uploads: self.source_uploads.clone(),
            client_retired: self.client_retired.clone(),
        });
        let mut selected = self.selected.lock().unwrap();
        assert!(selected.is_none());
        *selected = Some(Selected {
            scope,
            tool,
            outputs: output_paths,
        });
        Ok(session)
    }

    async fn stage(
        &self,
        session: &mut Self::Session,
        index: usize,
    ) -> Result<Self::Staged, Self::Error> {
        self.calls.stage.fetch_add(1, Ordering::Relaxed);
        self.inner.stage(session, index).await
    }

    async fn stage_for_execution(
        &self,
        session: &mut Self::Session,
        index: usize,
    ) -> Result<ActionChainStage<Self::Staged>, Self::Error> {
        self.calls.stage.fetch_add(1, Ordering::Relaxed);
        self.inner.stage_for_execution(session, index).await
    }

    async fn probe_action_cache(
        &self,
        session: &mut Self::Session,
        index: usize,
        staged: Self::Staged,
    ) -> Result<ActionChainCacheProbe<Self::Staged>, Self::Error> {
        self.calls.cache.fetch_add(1, Ordering::Relaxed);
        self.inner.probe_action_cache(session, index, staged).await
    }

    async fn execute(
        &self,
        session: &mut Self::Session,
        index: usize,
        staged: Self::Staged,
    ) -> Result<(), Self::Error> {
        self.calls.execute.fetch_add(1, Ordering::Relaxed);
        self.inner.execute(session, index, staged).await
    }

    async fn execute_requested(
        &self,
        session: &mut Self::Session,
        index: usize,
        staged: Self::Staged,
    ) -> Result<Option<CompletedActionFailure>, Self::Error> {
        self.calls.execute.fetch_add(1, Ordering::Relaxed);
        self.inner.execute_requested(session, index, staged).await
    }

    async fn finish(&self, session: Self::Session) -> Result<Self::Output, Self::Error> {
        self.calls.finish.fetch_add(1, Ordering::Relaxed);
        self.inner.finish(session).await
    }
}

impl ActionChainOutputTransport for ProbedTransport {
    async fn stage_outputs(
        &self,
        session: &mut Self::Session,
        stages: &[PlannedActionOutputStaging],
    ) -> Result<(), Self::Error> {
        self.calls.stage_outputs.fetch_add(1, Ordering::Relaxed);
        self.inner.stage_outputs(session, stages).await
    }
}

#[test]
#[ignore = "requires actual compiled CLI and supervised fresh verifying NativeLink"]
fn nativelink_source_readback_retires_at_original_deadline_and_build_recovers() {
    let backend = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT").unwrap();
    let mut fixture = Fixture::new();
    fs::write(fixture.root.join("readback.bzl"), DEFS).unwrap();
    let build = fixture.root.join("BUILD.bazel");
    fs::write(&build, format!(
        "load(':readback.bzl', 'readback')\n{}\nreadback(name='readback', input='input', tool='@generated//:tool')\n",
        fs::read_to_string(&build).unwrap(),
    )).unwrap();
    let targets = [TargetPattern::parse("//:readback").unwrap()];

    let held_endpoint = ReadbackEndpoint::start(&backend, true);
    let held = ProbedTransport::new(&backend, &held_endpoint);
    let started = Instant::now();
    let error = fixture
        .publish_targets(&targets, &held)
        .err()
        .expect("held EOF must stop Build");
    let returned = Instant::now();
    assert_eq!(
        error.to_string(),
        "source service failed: source service refused: WorkDeadline"
    );
    // The endpoint and both channel owners are still alive when Drop is witnessed.
    let receipt = held_endpoint.receipt();
    let (timed_out, local) = held.check_readback(&receipt, false);
    let work = timed_out.scope.work_deadline();
    let cleanup = timed_out.scope.cleanup_deadline();
    assert!(work.duration_since(started) >= Duration::from_secs(27));
    assert_eq!(cleanup.duration_since(work), Duration::from_secs(3));
    assert!(timed_out.scope.work_deadline_was_first_error());
    assert!(work <= returned && returned < cleanup);
    assert!(work <= local.at && local.at <= returned);
    assert!(work <= receipt.dropped && receipt.dropped < cleanup);
    for path in &timed_out.outputs {
        assert_eq!(
            fs::symlink_metadata(fixture.root.join(path))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound
        );
    }

    let eof_endpoint = ReadbackEndpoint::start(&backend, false);
    let eof = ProbedTransport::new(&backend, &eof_endpoint);
    let accepted = fixture.publish_targets(&targets, &eof).unwrap();
    let receipt = eof_endpoint.receipt();
    let (recovered, local) = eof.check_readback(&receipt, true);
    assert_eq!(recovered.tool, timed_out.tool);
    assert_eq!(recovered.outputs, timed_out.outputs);
    assert!(work < recovered.scope.work_deadline());
    assert!(local.at < recovered.scope.work_deadline());
    assert!(receipt.dropped < recovered.scope.work_deadline());
    assert!(!recovered.scope.work_deadline_was_first_error());
    assert!(timed_out.scope.work_deadline_was_first_error());
    drop(accepted.project(|result| {
        let result = result.as_ref().unwrap();
        let [step] = result.output().unwrap().results() else {
            panic!("expected one result")
        };
        let execution = step.remote().unwrap();
        assert_eq!(execution.evidence.ac_misses, 1);
        assert_eq!(execution.evidence.ac_hits, 0);
        assert_eq!(result.published_outputs().len(), 1);
        TerminalOutput::new(0, String::new(), String::new())
    }));
    for path in &recovered.outputs {
        assert_eq!(fs::read(fixture.root.join(path)).unwrap(), b"aaa");
    }
    check_worker_admission_and_empty_frames(&backend, &recovered.tool);

    drop(fixture.runtime.take());
    drop(timed_out);
    drop(recovered);
    let after = fixture.resources.snapshot();
    let baseline = fixture.resources.baseline();
    assert_eq!(after.retained_bytes, baseline.retained_bytes);
    assert_eq!(after.native_fds, baseline.native_fds);
    assert_eq!(after.backing_bytes, baseline.backing_bytes);
}

fn check_worker_admission_and_empty_frames(backend: &str, tool: &ReapiDigest) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let companion = super::readback_endpoint::companion().0;
    let pair = BTreeSet::from([companion.clone(), tool.clone()]);
    let cache = |endpoint: &ReadbackEndpoint| {
        Arc::new(
            CacheClient::new(
                endpoint.channel(),
                String::new(),
                TransferPolicy {
                    max_batch_bytes: 1,
                    ..TransferPolicy::default()
                },
            )
            .unwrap(),
        )
    };
    let endpoint = ReadbackEndpoint::start(backend, false);
    let inline = cache(&endpoint);
    let caller = std::thread::current().id();
    let check_inline = move || {
        assert_eq!(std::thread::current().id(), caller);
        Ok(())
    };
    let mut attempts = 0;
    runtime.block_on(async {
        inline
            .verify_required_blobs_with_worker(
                &BTreeSet::from([companion]),
                check_inline,
                |_| -> Option<()> { panic!("an unpaired stream needs no worker credit") },
            )
            .await
            .unwrap();
        inline
            .verify_required_blobs_with_worker(&pair, check_inline, |_| {
                attempts += 1;
                None::<()>
            })
            .await
            .unwrap();
    });
    assert_eq!(attempts, 1);
    assert!(endpoint.receipt().eof);

    let endpoint = ReadbackEndpoint::start(backend, true);
    let cache = cache(&endpoint);
    let worker_checks = Arc::new(AtomicUsize::new(0));
    let checks = worker_checks.clone();
    let result = runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(3),
            cache.verify_required_blobs_with_worker(
                &pair,
                move || {
                    if std::thread::current().id() != caller {
                        checks.fetch_add(1, Ordering::AcqRel);
                    }
                    if checks.load(Ordering::Acquire) >= 3 {
                        return Err(std::io::Error::other("refused on second empty frame"));
                    }
                    Ok(())
                },
                |_| Some(()),
            ),
        )
        .await
        .expect("ready empty frame must reach the activity check")
    });
    assert!(
        matches!(result, Err(CacheError::Source(message)) if message == "refused on second empty frame")
    );
    assert_eq!(worker_checks.load(Ordering::Acquire), 3);
    assert!(!endpoint.receipt().eof);
    assert!(!super::readback_endpoint::verifier_live());
}
