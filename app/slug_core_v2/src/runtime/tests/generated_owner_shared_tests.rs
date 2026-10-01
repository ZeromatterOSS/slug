use std::sync::Condvar;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use dice::UserCycleDetector;
use dice::UserCycleDetectorGuard;
use slug_bzlmod_v2::HostRootRepositoryMappingObservationKey;
use slug_bzlmod_v2::HostSelectedExtensionDemandObservationKey;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_loading_v2::HostSelectedExtensionOwnerCertificateObservationKey;

struct RootGate {
    entered: tokio::sync::Semaphore,
    released: Mutex<bool>,
    wake: Condvar,
}

impl RootGate {
    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.wake.notify_all();
    }
}

struct GatedDetector {
    delegate: Arc<dyn UserCycleDetector>,
    target: HostSelectedExtensionOwnerCertificateObservationKey,
    gate: Arc<RootGate>,
    started: AtomicBool,
}

impl UserCycleDetector for GatedDetector {
    fn start_computing_key(&self, key: &DynKey) -> Option<Arc<dyn UserCycleDetectorGuard>> {
        let guard = self.delegate.start_computing_key(key);
        if key.downcast_ref::<HostSelectedExtensionOwnerCertificateObservationKey>()
            == Some(&self.target)
            && !self.started.swap(true, Ordering::SeqCst)
        {
            assert!(
                guard.is_some(),
                "the genuine certificate must install its graph guard"
            );
            // Both roots must belong to different requests before either root can
            // discover its dependency. The delegated graph lock is already released.
            self.gate.entered.add_permits(1);
            tokio::task::block_in_place(|| {
                let (released, timeout) = self
                    .gate
                    .wake
                    .wait_timeout_while(
                        self.gate.released.lock().unwrap(),
                        Duration::from_secs(2),
                        |released| !*released,
                    )
                    .unwrap();
                let was_released = *released;
                drop(released);
                assert!(
                    was_released && !timeout.timed_out(),
                    "root barrier was not released"
                );
            });
        }
        guard
    }

    fn finished_computing_key(&self, key: &DynKey) {
        self.delegate.finished_computing_key(key);
    }
}

struct GateCleanup {
    gate: Arc<RootGate>,
    requests: Vec<tokio::task::AbortHandle>,
}

impl Drop for GateCleanup {
    fn drop(&mut self) {
        self.gate.release();
        for request in &self.requests {
            request.abort();
        }
    }
}

#[test]
fn reciprocal_owner_cycle_spans_two_independently_bound_request_proxies() {
    let fixture = GeneratedPathFixture::new();
    let source = fs::read_to_string(fixture.workspace.path().join("MODULE.bazel")).unwrap();
    fs::write(
        fixture.workspace.path().join("MODULE.bazel"),
        format!("{source}b.path(file='@proof//:value')\n"),
    )
    .unwrap();
    // The ordinary driver owns source observations/preparation. Its failed
    // invocation publishes neither consumer effects nor a completion event.
    let prepared = fixture.run("//:proof");
    let error = prepared.terminal_for_test().as_ref().as_ref().unwrap_err();
    assert!(
        error
            .to_string()
            .contains("cycle detected in generated repository dependencies"),
        "{error:?}"
    );
    assert_eq!(consumer_completion_count(&prepared), 0);
    assert!(fixture.generated_roots().is_empty());

    let request = NativeDemandRequestInputBundle {
        command_policy: fixture.policy.clone(),
        environment_policy: BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
            .unwrap(),
        lockfile_mode: LockfileMode::Update,
        registry_urls: RegistryUrls::from_request(&fixture.runtime.workspace, &fixture.registries)
            .unwrap(),
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
    };
    let mut command = NativeDemandAbortGuard::new(
        fixture
            .runtime
            .begin_native_demand_command_with_inputs(request)
            .unwrap()
            .into_command(),
    );
    command.begin_attempt().unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let stage = std::cell::Cell::new("preparing metadata transaction");
        tokio::time::timeout(Duration::from_secs(5), async {
            let workspace = NormalizedAbsolutePath::new(fixture.runtime.workspace.clone()).unwrap();
            let mut updater = fixture
                .runtime
                .dice
                .updater_with_data(command.attempt_user_computation_data().unwrap());
            command.inject_attempt(&mut updater).unwrap();
            let mut metadata = fixture.runtime.request_revision.commit(updater).await;
            stage.set("reading observed root mapping");
            let SourcePreparationOutcome::Complete(mapping) = metadata
                .compute(&HostRootRepositoryMappingObservationKey::new(
                    workspace.dupe(),
                ))
                .await
                .unwrap()
            else {
                panic!("prepared mapping must complete")
            };
            let observed_mapping = mapping.as_ref().unwrap();
            let mapping = observed_mapping
                .result()
                .as_ref()
                .as_ref()
                .unwrap()
                .view()
                .unwrap();
            let mut keys = Vec::new();
            for apparent in ["proof", "tools"] {
                stage.set("reading observed owner demand");
                let canonical = mapping
                    .mapping()
                    .find(|(name, _)| name.as_str() == apparent)
                    .unwrap()
                    .1
                    .clone();
                let SourcePreparationOutcome::Complete(demand) = metadata
                    .compute(&HostSelectedExtensionDemandObservationKey::new(
                        workspace.dupe(),
                        canonical,
                    ))
                    .await
                    .unwrap()
                else {
                    panic!("prepared demand metadata must complete")
                };
                keys.push(HostSelectedExtensionOwnerCertificateObservationKey::new(
                    workspace.dupe(),
                    demand
                        .as_ref()
                        .unwrap()
                        .result()
                        .as_ref()
                        .as_ref()
                        .unwrap()
                        .owner()
                        .clone(),
                ));
            }
            drop(metadata);
            stage.set("retiring metadata workers");
            fixture.runtime.dice.wait_for_idle().await;
            let gate = Arc::new(RootGate {
                entered: tokio::sync::Semaphore::new(0),
                released: Mutex::new(false),
                wake: Condvar::new(),
            });
            let mut cleanup = GateCleanup {
                gate: gate.clone(),
                requests: Vec::new(),
            };
            let mut transactions = Vec::new();
            let mut proxies = Vec::new();
            let mut wrappers = Vec::new();
            for key in keys {
                stage.set("committing independently bound root transaction");
                let mut data = command.attempt_user_computation_data().unwrap();
                let proxy = data.cycle_detector.as_ref().unwrap().clone();
                proxies.push(proxy.clone());
                let wrapper = Arc::new(GatedDetector {
                    delegate: proxy,
                    target: key.clone(),
                    gate: gate.clone(),
                    started: AtomicBool::new(false),
                });
                data.cycle_detector = Some(wrapper.clone());
                wrappers.push(wrapper);
                let mut updater = fixture.runtime.dice.updater_with_data(data);
                command.inject_attempt(&mut updater).unwrap();
                transactions.push((fixture.runtime.request_revision.commit(updater).await, key));
            }
            assert_eq!(
                transactions[0].0.live_context_id(),
                transactions[1].0.live_context_id()
            );
            assert!(
                !Arc::ptr_eq(&proxies[0], &proxies[1]),
                "each request owns a fresh proxy"
            );
            stage.set("starting and completing the two genuine roots");
            tokio::time::timeout(Duration::from_secs(2), async {
            let mut tasks = Vec::new();
            for (mut transaction, key) in transactions {
                let task = tokio::spawn(async move { transaction.compute(&key).await });
                cleanup.requests.push(task.abort_handle());
                tasks.push(task);
            }
            for _ in 0..2 {
                gate.entered.acquire().await.unwrap().forget();
            }
            assert!(
                wrappers
                    .iter()
                    .all(|wrapper| wrapper.started.load(Ordering::SeqCst))
            );
            gate.release();
            stage.set("awaiting reciprocal certificate cycle terminals");
            for task in tasks {
                let SourcePreparationOutcome::Complete(Ok(certificate)) =
                    task.await.unwrap().unwrap()
                else {
                    panic!("both source-owned certificate waits must terminate")
                };
                let error = certificate.result().as_ref().as_ref().unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("cycle detected in generated repository dependencies"),
                    "{error:?}"
                );
            }
            stage.set("retiring genuine-root workers");
            fixture.runtime.dice.wait_for_idle().await;
            })
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "two request-owned roots must close their shared cycle within two seconds; stage={}, root starts={:?}",
                    stage.get(),
                    wrappers.iter().map(|wrapper| wrapper.started.load(Ordering::SeqCst)).collect::<Vec<_>>()
                )
            });
        })
        .await
        .unwrap_or_else(|_| panic!("shared-root preparation/cleanup exceeded five seconds; stage={}", stage.get()));
    });
    drop(runtime);
    // AbortGuard restores/closes the single native input lease after all DICE
    // workers retire; each transaction above had separate userdata and proxy.
    drop(command);
    assert!(fixture.generated_roots().is_empty());
}
