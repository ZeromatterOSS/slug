use std::sync::Condvar;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;
use std::time::Duration;
use std::time::Instant;

use base64::Engine as _;

use super::*;
use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
use crate::runtime::repository_physical_root::RepositoryRootResources;

const REGISTRY_MODULE: &str = "module(name='registry_retirement_dep', version='1.0')\n";
const GATE_TIMEOUT: Duration = Duration::from_secs(10);

struct ReleaseRead(Arc<(Mutex<bool>, Condvar)>);

impl Drop for ReleaseRead {
    fn drop(&mut self) {
        let (released, ready) = self.0.as_ref();
        *released.lock().unwrap_or_else(|poison| poison.into_inner()) = true;
        ready.notify_all();
    }
}

fn write_registry_fixture(workspace: &std::path::Path) -> PathBuf {
    let mut module = configured_test_module(
        "module(name='registry_retirement_fixture')\n\
         bazel_dep(name='registry_retirement_dep', version='1.0')\n",
    );
    for (name, version) in general_repository_archive_tests::BUILTIN_MODULE_PREREQUISITES {
        let relative = format!(".registry_test_modules/{name}");
        let directory = workspace.join(&relative);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("MODULE.bazel"),
            format!("module(name='{name}', version='{version}')\n"),
        )
        .unwrap();
        module.push_str(&format!(
            "local_path_override(module_name='{name}', path='{relative}')\n"
        ));
        if matches!(
            *name,
            "bazel_features" | "rules_apple" | "rules_swift" | "abseil-cpp"
        ) {
            module.push_str(&format!("bazel_dep(name='{name}', version='{version}')\n"));
        }
    }
    fs::write(workspace.join("MODULE.bazel"), module).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "filegroup(name='probe', srcs=['marker.txt'])\n",
    )
    .unwrap();
    fs::write(workspace.join("marker.txt"), "registry test target\n").unwrap();
    let registry = workspace.join("registry");
    let module_dir = registry.join("modules/registry_retirement_dep/1.0");
    let module_path = module_dir.join("MODULE.bazel");
    fs::create_dir_all(&module_dir).unwrap();
    fs::write(&module_path, REGISTRY_MODULE).unwrap();
    let archive = registry.join("dependency.tar.xz");
    let digest = general_repository_archive_tests::write_archive(
        &archive,
        &[
            ("MODULE.bazel", REGISTRY_MODULE.as_bytes()),
            (
                "BUILD.bazel",
                b"filegroup(name='module_data', srcs=['MODULE.bazel'])\n",
            ),
        ],
    );
    let integrity = base64::engine::general_purpose::STANDARD.encode(hex::decode(digest).unwrap());
    fs::write(
        module_dir.join("source.json"),
        serde_json::json!({
            "url": url::Url::from_file_path(&archive).unwrap().as_str(),
            "integrity": format!("sha256-{integrity}"),
            "archive_type": "tar.xz",
        })
        .to_string(),
    )
    .unwrap();
    module_path
}

fn general_registry_runtime(workspace: &std::path::Path) -> WorkspaceRuntime {
    let mut runtime = WorkspaceRuntime::new(workspace, ProcessHostOwner::native()).unwrap();
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 * 1024 * 1024, 512, 8 * 1024 * 1024 * 1024).unwrap(),
    )
    .unwrap();
    runtime
        .enable_general_repository_workspaces_for_test(
            bank,
            slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(
                128,
                16 * 1024 * 1024,
                1024 * 1024 * 1024,
            )
            .unwrap(),
        )
        .unwrap();
    runtime
}

#[test]
fn observed_local_registry_cancellation_keeps_native_command_busy_until_read_retires() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().canonicalize().unwrap();
    let policy = configured_test_command_policy(&workspace);
    let module_path = write_registry_fixture(&workspace);
    let registry_urls = [url::Url::from_directory_path(workspace.join("registry"))
        .unwrap()
        .to_string()];
    let runtime = general_registry_runtime(&workspace);

    let before = accepted_native_snapshot(&runtime);
    let jobs = runtime.local_registry_jobs.as_ref().unwrap();
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let reads = Arc::new(AtomicUsize::new(0));
    let (entered, reached) = mpsc::sync_channel(1);
    let worker_release = release.clone();
    let worker_reads = reads.clone();
    jobs.set_read_gate_for_test(
        module_path.clone(),
        Arc::new(move || {
            worker_reads.fetch_add(1, Ordering::SeqCst);
            let (released, ready) = worker_release.as_ref();
            let released = released.lock().unwrap();
            if *released {
                return;
            }
            let _ = entered.try_send(());
            let (released, _) = ready
                .wait_timeout_while(released, GATE_TIMEOUT, |released| !*released)
                .unwrap();
            let was_released = *released;
            drop(released);
            assert!(was_released, "registry reader gate must be released");
        }),
    );
    let query = || {
        runtime.cquery_command_with_bzlmod_inputs(
            "//:probe",
            true,
            true,
            policy.clone(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Off,
            &registry_urls,
            CommandConfigurationOverlay::new(Arc::from([])),
        )
    };

    let cancelled = std::thread::scope(|threads| {
        let sessions = &runtime.native_demand_sessions;
        let materializer = &runtime.repository_materializer;
        let cancel = threads.spawn(move || {
            let _release_on_exit = ReleaseRead(release);
            reached
                .recv_timeout(GATE_TIMEOUT)
                .expect("real registry read entered its blocking worker");
            let token = match sessions.state.lock().unwrap().phase {
                NativeDemandLeasePhase::Open {
                    repository: Some(token),
                    ..
                } => token,
                _ => panic!("registry read must belong to an open command"),
            };
            let scope = materializer.command_source_scope(token).unwrap().unwrap();
            let cleanup_deadline = scope.cleanup_deadline();
            scope.cancel();

            // Closing this adapter is the cleanup step after DICE idle. The
            // actual worker is still gated inside its blocking closure.
            let deadline = (Instant::now() + GATE_TIMEOUT).min(cleanup_deadline);
            while jobs.state_for_test() != (1, true) {
                assert!(Instant::now() < deadline, "DICE must drain before the read");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(matches!(
                sessions.state.lock().unwrap().phase,
                NativeDemandLeasePhase::Open { repository: Some(open), .. } if open == token
            ));
            assert!(matches!(
                sessions.acquire(),
                Err(NativeDemandSessionError::Busy)
            ));
            assert_eq!(scope.cleanup_deadline(), cleanup_deadline);
            assert_eq!(
                scope.first_error(),
                Some(source_service::SourceServiceError::Cancelled)
            );
        });
        let result = query();
        cancel.join().unwrap();
        result
    });
    assert!(matches!(
        cancelled,
        Err(CqueryCommandError::Infrastructure(message)) if message.contains("Cancelled")
    ));
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(jobs.state_for_test(), (0, false));
    assert!(matches!(
        runtime.native_demand_sessions.state.lock().unwrap().phase,
        NativeDemandLeasePhase::Idle
    ));
    assert_current_native_snapshot(&runtime, &before);

    let retried = query().expect("same runtime reopens after registry read retirement");
    let recovered = retried
        .terminal_for_test()
        .as_ref()
        .as_ref()
        .expect("restored command reads the same registry module");
    assert_eq!(recovered.starlark_label_stdout(), "@@//:probe\n");
    assert!(reads.load(Ordering::SeqCst) >= 2);
    assert_eq!(fs::read(&module_path).unwrap(), REGISTRY_MODULE.as_bytes());
    assert_eq!(jobs.state_for_test(), (0, false));
}

#[test]
#[ignore = "requires isolated Registry H2 supervisor and its native root certificate"]
fn observed_h2_registry_retires_cancelled_epoch_and_reopens_same_runtime() {
    use std::io::Read as _;

    const MODULE_PATH: &str = "/modules/registry_retirement_dep/1.0/MODULE.bazel";
    const SOURCE_PATH: &str = "/modules/registry_retirement_dep/1.0/source.json";
    let state = PathBuf::from(std::env::var_os("SLUG_TEST_H2_REGISTRY_STATE").unwrap());
    let url = std::env::var("SLUG_TEST_H2_REGISTRY_URL").unwrap();
    let workspace = state.join("workspace");
    fs::create_dir(&workspace).unwrap();
    write_registry_fixture(&workspace);
    let runtime = general_registry_runtime(&workspace);
    let policy = configured_test_command_policy(&workspace);
    let before = accepted_native_snapshot(&runtime);
    let events = || {
        let mut records = String::new();
        fs::File::open(state.join("events"))
            .unwrap()
            .take(8193)
            .read_to_string(&mut records)
            .unwrap();
        assert!(records.len() <= 8192, "Registry H2 event ceiling");
        records
    };
    let query = || {
        runtime.cquery_command_with_bzlmod_inputs(
            "//:probe",
            true,
            true,
            policy.clone(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Off,
            std::slice::from_ref(&url),
            CommandConfigurationOverlay::new(Arc::from([])),
        )
    };

    let (cancelled, held) = std::thread::scope(|threads| {
        let cancel = threads.spawn(|| {
            let deadline = Instant::now() + GATE_TIMEOUT;
            let held = loop {
                if let Some(id) = events()
                    .lines()
                    .find_map(|line| line.strip_prefix("held ").map(str::to_owned))
                {
                    break id;
                }
                assert!(Instant::now() < deadline, "real H2 response never opened");
                std::thread::sleep(Duration::from_millis(1));
            };
            let sessions = &runtime.native_demand_sessions;
            let token = match sessions.state.lock().unwrap().phase {
                NativeDemandLeasePhase::Open {
                    repository: Some(token),
                    ..
                } => token,
                _ => panic!("H2 Registry response must belong to an open command"),
            };
            assert!(matches!(
                sessions.acquire(),
                Err(NativeDemandSessionError::Busy)
            ));
            runtime
                .repository_materializer
                .command_source_scope(token)
                .unwrap()
                .unwrap()
                .cancel();
            held
        });
        (query(), cancel.join().unwrap())
    });
    assert!(matches!(
        cancelled,
        Err(CqueryCommandError::Infrastructure(message)) if message.contains("Cancelled")
    ));
    assert_current_native_snapshot(&runtime, &before);
    let deadline = Instant::now() + GATE_TIMEOUT;
    let closed = format!("closed {held}");
    while !events().lines().any(|line| line == closed) {
        assert!(
            Instant::now() < deadline,
            "cancelled H2 connection stayed open"
        );
        std::thread::sleep(Duration::from_millis(1));
    }

    let accepted = query().expect("same runtime reopens after retiring H2 Registry");
    let terminal = accepted.terminal_for_test().as_ref().as_ref().unwrap();
    assert_eq!(terminal.starlark_label_stdout(), "@@//:probe\n");
    let records = events();
    let reopened = records
        .lines()
        .filter_map(|line| line.strip_prefix("request "))
        .filter_map(|line| line.split_once(' '))
        .find_map(|(id, path)| (id != held && path == MODULE_PATH).then_some(id))
        .expect("fresh H2 connection read the MODULE");
    let same_connection = format!("request {reopened} {SOURCE_PATH}");
    assert!(records.lines().any(|line| line == same_connection));
    let closed = format!("closed {reopened}");
    let deadline = Instant::now() + GATE_TIMEOUT;
    while !events().lines().any(|line| line == closed) {
        assert!(
            Instant::now() < deadline,
            "accepted H2 connection stayed open"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
