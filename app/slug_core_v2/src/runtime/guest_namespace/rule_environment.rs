//! Each rule observes only its declared names from the command snapshot.
//! A retry must cover all names still missing from this command's frontier.
use slug_bzlmod_v2::RepositoryEnvironmentNameFrontier;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::NativeDemandCommand;
use super::NativeDemandProgress;
use super::NativeDemandSessionError;
use super::refused;

// Bazel 9.2 tools/res/winsdk_configure.bzl imports MSVC_ENVVARS from
// rules_cc 0.2.17 cc/private/toolchain/cc_configure.bzl. Frontier order
// is canonical, independent of the order of the Starlark list.
pub(super) const WINSDK: &[&str] = &[
    "BAZEL_VC",
    "BAZEL_VC_FULL_VERSION",
    "BAZEL_VS",
    "BAZEL_WINSDK_FULL_VERSION",
    "TEMP",
    "TMP",
    "VS100COMNTOOLS",
    "VS110COMNTOOLS",
    "VS120COMNTOOLS",
    "VS140COMNTOOLS",
    "VS150COMNTOOLS",
    "VS160COMNTOOLS",
    "VS90COMNTOOLS",
];

const DISABLE_CC: &str = "BAZEL_DO_NOT_DETECT_CPP_TOOLCHAIN";
pub(super) const CC: &[&str] = &[DISABLE_CC];
pub(super) const SHELL: &[&str] = &["BAZEL_SH", "PATH", "WINDIR"];
pub(super) const JDK: &[&str] = &["JAVA_HOME"];
// rules_swift 3.1.2 swift_autoconfiguration.bzl:408–412, in frontier order.
pub(super) const SWIFT: &[&str] = &["CC", "PATH", "Path", "ProgramData"];
pub(super) const APPLE: &[&str] = &[
    "BAZEL_NO_APPLE_CPP_TOOLCHAIN",
    "BAZEL_USE_CPP_ONLY_TOOLCHAIN",
];

pub(super) fn require_apple_defaults(
    env: &RepositoryEnvironmentSnapshot,
) -> Result<(), NativeDemandSessionError> {
    if APPLE.iter().any(|name| env.get(name).is_some()) {
        return Err(refused("unexpected_apple_environment"));
    }
    Ok(())
}

// A BAZEL_SH override could produce the same BUILD without calling which.
pub(super) fn require_shell_search(
    env: &RepositoryEnvironmentSnapshot,
) -> Result<(), NativeDemandSessionError> {
    if env.get("PATH").map(AsRef::as_ref) != Some("/usr/bin:/bin")
        || env.get("BAZEL_SH").is_some()
        || env.get("WINDIR").is_some()
    {
        return Err(refused("unexpected_shell_environment"));
    }
    Ok(())
}

// rules_java 9.1.0 local_java_repository.bzl checks membership, so even
// JAVA_HOME="" would bypass the which("javac") search.
pub(super) fn require_jdk_search(
    env: &RepositoryEnvironmentSnapshot,
) -> Result<(), NativeDemandSessionError> {
    if env.get("JAVA_HOME").is_some() || env.get("PATH").map(AsRef::as_ref) != Some("/usr/bin:/bin")
    {
        return Err(refused("unexpected_local_jdk_environment"));
    }
    Ok(())
}

fn require_swift_search(
    env: &RepositoryEnvironmentSnapshot,
) -> Result<(), NativeDemandSessionError> {
    if env.get("CC").map(AsRef::as_ref) != Some("/usr/bin/gcc")
        || env.get("PATH").map(AsRef::as_ref) != Some("/usr/bin:/bin")
        || env.get("Path").is_some()
        || env.get("ProgramData").is_some()
    {
        return Err(refused("unexpected_swift_environment"));
    }
    Ok(())
}

// Present names start known. A previously observed absence would also
// be known, and must not silently shorten this rule's first request.
fn swift_frontier(known: &RepositoryEnvironmentNameFrontier) -> bool {
    SWIFT
        .iter()
        .copied()
        .filter(|name| known.contains(name))
        .eq(["CC", "PATH"])
}

pub(super) fn require_swift_frontier(
    command: &NativeDemandCommand<'_>,
) -> Result<(), NativeDemandSessionError> {
    require_swift_search(&command.inputs.request.repository_environment)?;
    if !swift_frontier(&command.repository_environment_frontier) {
        return Err(refused("unexpected_swift_frontier"));
    }
    Ok(())
}

pub(super) fn require_cc_enabled(
    env: &RepositoryEnvironmentSnapshot,
) -> Result<(), NativeDemandSessionError> {
    if env.get(DISABLE_CC).map(AsRef::as_ref) == Some("1") {
        return Err(refused("disabled_cc_toolchains"));
    }
    Ok(())
}

fn complete(declared: &[&str], known: &RepositoryEnvironmentNameFrontier) -> bool {
    declared.iter().all(|name| known.contains(name))
}

fn missing_count(
    declared: &[&str],
    workspace: &NormalizedAbsolutePath,
    known: &RepositoryEnvironmentNameFrontier,
    need: &SourcePreparationNeeds,
) -> Option<usize> {
    let request = need.repository_environment()?;
    let names = request.names();
    if request.workspace() != workspace
        || *need != SourcePreparationNeeds::environment(request.clone())
        || !names.iter().map(|name| name.as_str()).eq(declared
            .iter()
            .copied()
            .filter(|name| !known.contains(name)))
    {
        return None;
    }
    Some(names.len())
}

// A successful retry resumes the same root. No other operation may run
// until the complete frontier has been observed, even on a warm command.
pub(super) fn retry(
    command: &mut NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    declared: &[&str],
    started: bool,
    observed: &mut usize,
) -> Result<bool, NativeDemandSessionError> {
    if need.repository_environment().is_none() {
        return if complete(declared, &command.repository_environment_frontier) {
            Ok(false)
        } else {
            Err(refused("incomplete_rule_environment"))
        };
    }
    if started || *observed != 0 {
        return Err(refused("late_rule_environment"));
    }
    let count = missing_count(
        declared,
        command.runtime.repository_materializer.workspace(),
        &command.repository_environment_frontier,
        need,
    )
    .ok_or_else(|| refused("unexpected_rule_environment"))?;
    if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Environment
        || !complete(declared, &command.repository_environment_frontier)
    {
        return Err(refused("incomplete_rule_retry"));
    }
    *observed = count;
    Ok(true)
}

// rules_python 1.7.0 declares the first name in python/private/python.bzl:1385.
// Its logger then calls getenv twice in repo_utils.bzl:32,57. Loading requests
// one missing name per replay, before the extension publishes any repository.
const PYTHON: [&str; 3] = [
    "RULES_PYTHON_BZLMOD_DEBUG",
    "RULES_PYTHON_REPO_DEBUG",
    "RULES_PYTHON_REPO_DEBUG_VERBOSITY",
];

fn python_prefix(
    env: &RepositoryEnvironmentSnapshot,
    known: &RepositoryEnvironmentNameFrontier,
    observed: usize,
) -> bool {
    absent_prefix(&PYTHON, env, known, observed)
}

// Both Python extensions advance a frozen set of absent names, one at a time.
pub(super) fn absent_prefix(
    names: &[&str],
    env: &RepositoryEnvironmentSnapshot,
    known: &RepositoryEnvironmentNameFrontier,
    observed: usize,
) -> bool {
    observed <= names.len()
        && names.iter().enumerate().all(|(index, name)| {
            env.get(name).is_none() && known.contains(name) == (index < observed)
        })
}

pub(super) fn retry_python(
    command: &mut NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    observed: &mut usize,
) -> Result<bool, NativeDemandSessionError> {
    let matches = |command: &NativeDemandCommand<'_>, count| {
        python_prefix(
            &command.inputs.request.repository_environment,
            &command.repository_environment_frontier,
            count,
        )
    };
    if !matches(command, *observed) {
        return Err(refused("unexpected_python_environment"));
    }
    let Some(&name) = PYTHON.get(*observed) else {
        return if need.repository_environment().is_none() {
            Ok(false)
        } else {
            Err(refused("late_python_environment"))
        };
    };
    let mut added = 0;
    if !retry(command, need, &[name], false, &mut added)?
        || added != 1
        || !matches(command, *observed + 1)
    {
        return Err(refused("incomplete_python_retry"));
    }
    *observed += 1;
    Ok(true)
}

#[test]
fn locked_python_environment_requires_successive_singletons_before_handoff() {
    use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
    use slug_workspace_v2::NeedPathObservations;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationNamespace;
    use slug_workspace_v2::PathObservationOperation;

    use super::NativeDemandAbortGuard;
    use super::selected_tool_source::tests::Fixture;
    use super::selected_tool_source::tests::scratch_program;

    let fixture = Fixture::new(&scratch_program(1));
    let runtime = &fixture.runtime;
    let workspace = runtime.repository_materializer.workspace();
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let command = guard.command.as_mut().unwrap();
    let need = |root: &NormalizedAbsolutePath, names: &[&str]| {
        let names = RepositoryEnvironmentNameFrontier::from_unsorted(
            names.iter().map(|name| (*name).into()),
        );
        SourcePreparationNeeds::environment(
            NeedRepositoryEnvironmentNames::new(root.clone(), names).unwrap(),
        )
    };
    let other =
        SourcePreparationNeeds::path(NeedPathObservations::singleton(PathObservationDemand::new(
            PathObservationNamespace::Host,
            workspace.clone(),
            PathObservationOperation::Lstat,
        )));
    let mut observed = 0;
    for (index, name) in PYTHON.iter().enumerate() {
        let exact = need(workspace, &[*name]);
        let before = command.repository_environment_frontier.clone();
        for wrong in [
            other.clone(),
            need(workspace, &PYTHON),
            need(workspace, &["NETRC"]),
            need(workspace, &[PYTHON[(index + 1) % PYTHON.len()]]),
            need(&NormalizedAbsolutePath::new("/other").unwrap(), &[*name]),
            exact.try_union(&other).unwrap(),
        ] {
            assert!(retry_python(command, &wrong, &mut observed).is_err());
            assert_eq!(observed, index);
            assert_eq!(command.repository_environment_frontier, before);
        }
        assert!(retry_python(command, &exact, &mut observed).unwrap());
        assert!(retry_python(command, &exact, &mut observed).is_err());
        assert_eq!(observed, index + 1);
    }
    assert!(!retry_python(command, &other, &mut observed).unwrap());
    assert_eq!(observed, 3);
    guard.discard().unwrap();
}

#[test]
fn locked_python_environment_rejects_present_values_and_incomplete_prefixes() {
    use slug_bzlmod_v2::RepositoryEnvironmentEntry as Entry;

    let empty = RepositoryEnvironmentSnapshot::empty();
    let known = |names: &[&str]| {
        RepositoryEnvironmentNameFrontier::from_unsorted(names.iter().map(|key| (*key).into()))
    };
    for count in 0..=PYTHON.len() {
        let prefix = known(&PYTHON[..count]);
        assert!(python_prefix(&empty, &prefix, count));
        assert!(!python_prefix(&empty, &prefix, count + 1));
        if count > 0 {
            assert!(!python_prefix(&empty, &prefix, count - 1));
        }
        for name in PYTHON {
            for value in ["", "0", "1"] {
                let env =
                    RepositoryEnvironmentSnapshot::from_canonical(vec![Entry::new(name, value)])
                        .unwrap();
                assert!(!python_prefix(&env, &prefix, count));
            }
        }
    }
    assert!(!python_prefix(&empty, &known(&[PYTHON[1]]), 1));
}

#[test]
fn locked_jdk_environment_requires_absent_home_and_the_reviewed_path() {
    use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
    use slug_bzlmod_v2::RepositoryEnvironmentEntry as Entry;

    let path = Entry::new("PATH", "/usr/bin:/bin");
    let snapshot = |rows| RepositoryEnvironmentSnapshot::from_canonical(rows).unwrap();
    let env = snapshot(vec![path.clone()]);
    assert!(require_jdk_search(&env).is_ok());
    for rows in [
        vec![],
        vec![Entry::new("PATH", "/bin:/usr/bin")],
        vec![Entry::new("JAVA_HOME", ""), path.clone()],
        vec![Entry::new("JAVA_HOME", "/jdk"), path],
    ] {
        assert!(require_jdk_search(&snapshot(rows)).is_err());
    }
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let count = |names: &[&str]| {
        let names = RepositoryEnvironmentNameFrontier::from_unsorted(
            names.iter().map(|name| (*name).into()),
        );
        let need = SourcePreparationNeeds::environment(
            NeedRepositoryEnvironmentNames::new(workspace.clone(), names).unwrap(),
        );
        missing_count(JDK, &workspace, &env.present_name_frontier(), &need)
    };
    assert_eq!(count(&["JAVA_HOME"]), Some(1));
    assert_eq!(count(&["JAVA_HOME", "PATH"]), None);
    assert_eq!(count(&["JDK_HOME"]), None);
}

#[test]
fn locked_swift_environment_requires_the_reviewed_values_and_two_fresh_absences() {
    use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
    use slug_bzlmod_v2::RepositoryEnvironmentEntry as Entry;

    let cc = Entry::new("CC", "/usr/bin/gcc");
    let path = Entry::new("PATH", "/usr/bin:/bin");
    let snapshot = |rows: Vec<Entry>| RepositoryEnvironmentSnapshot::from_canonical(rows).unwrap();
    let env = snapshot(vec![cc.clone(), path.clone()]);
    assert!(require_swift_search(&env).is_ok());
    for rows in [
        vec![path.clone()],
        vec![cc.clone()],
        vec![Entry::new("CC", "/usr/bin/clang"), path.clone()],
        vec![cc.clone(), Entry::new("PATH", "/bin:/usr/bin")],
        vec![cc.clone(), path.clone(), Entry::new("Path", "")],
        vec![cc, path, Entry::new("ProgramData", "")],
    ] {
        assert!(require_swift_search(&snapshot(rows)).is_err());
    }

    let known = env.present_name_frontier();
    let names = |keys: &[&str]| {
        RepositoryEnvironmentNameFrontier::from_unsorted(keys.iter().map(|name| (*name).into()))
    };
    assert!(swift_frontier(&known));
    assert!(swift_frontier(&known.union(&names(&["JAVA_HOME"]))));
    assert!(!swift_frontier(&names(&["PATH"])));
    assert!(!swift_frontier(&names(&["CC"])));
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let count = |keys: &[&str]| {
        let need = SourcePreparationNeeds::environment(
            NeedRepositoryEnvironmentNames::new(workspace.clone(), names(keys)).unwrap(),
        );
        missing_count(SWIFT, &workspace, &known, &need)
    };
    let missing = ["Path", "ProgramData"];
    assert_eq!(count(&missing), Some(2));
    assert_eq!(count(SWIFT), None);
    assert_eq!(count(&["CC", "Path", "ProgramData"]), None);
    for key in missing {
        assert_eq!(count(&[key]), None);
        assert!(!swift_frontier(&known.union(&names(&[key]))));
    }
    assert!(complete(SWIFT, &known.union(&names(&missing))));
}

#[test]
fn locked_apple_environment_requires_both_switches_absent() {
    use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
    use slug_bzlmod_v2::RepositoryEnvironmentEntry as Entry;

    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let env = RepositoryEnvironmentSnapshot::empty();
    assert!(require_apple_defaults(&env).is_ok());
    let count = |names: &[&str]| {
        let names = RepositoryEnvironmentNameFrontier::from_unsorted(
            names.iter().map(|name| (*name).into()),
        );
        let need = SourcePreparationNeeds::environment(
            NeedRepositoryEnvironmentNames::new(workspace.clone(), names).unwrap(),
        );
        missing_count(APPLE, &workspace, &env.present_name_frontier(), &need)
    };
    assert_eq!(count(APPLE), Some(2));
    for name in [
        "BAZEL_NO_APPLE_CPP_TOOLCHAIN",
        "BAZEL_USE_CPP_ONLY_TOOLCHAIN",
    ] {
        assert_eq!(count(&[name]), None);
        for value in ["", "0", "1"] {
            let set = RepositoryEnvironmentSnapshot::from_canonical(vec![Entry::new(name, value)])
                .unwrap();
            assert!(require_apple_defaults(&set).is_err());
        }
    }
}

#[test]
fn locked_shell_environment_requires_discovery_and_exact_missing_names() {
    use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
    use slug_bzlmod_v2::RepositoryEnvironmentEntry as Entry;

    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let path = Entry::new("PATH", "/usr/bin:/bin");
    let snapshot = |rows: Vec<Entry>| RepositoryEnvironmentSnapshot::from_canonical(rows).unwrap();
    let env = snapshot(vec![path.clone()]);
    assert!(require_shell_search(&env).is_ok());
    for rows in [
        vec![],
        vec![Entry::new("PATH", "/bin:/usr/bin")],
        vec![Entry::new("BAZEL_SH", "/usr/bin/bash"), path.clone()],
        vec![Entry::new("BAZEL_SH", ""), path.clone()],
        vec![path, Entry::new("WINDIR", "")],
    ] {
        assert!(require_shell_search(&snapshot(rows)).is_err());
    }
    let known = env.present_name_frontier();
    let count = |names: &[&str]| {
        let names = RepositoryEnvironmentNameFrontier::from_unsorted(
            names.iter().map(|name| (*name).into()),
        );
        let need = SourcePreparationNeeds::environment(
            NeedRepositoryEnvironmentNames::new(workspace.clone(), names).unwrap(),
        );
        missing_count(SHELL, &workspace, &known, &need)
    };
    assert_eq!(count(&["BAZEL_SH", "WINDIR"]), Some(2));
    assert_eq!(count(&["BAZEL_SH"]), None);
    assert_eq!(count(SHELL), None);
}

#[test]
fn locked_cc_environment_requires_only_the_declared_switch_and_enabled_branch() {
    use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
    use slug_bzlmod_v2::RepositoryEnvironmentEntry;

    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let empty = RepositoryEnvironmentNameFrontier::empty();
    let switch = RepositoryEnvironmentNameFrontier::from_unsorted([DISABLE_CC.into()]);
    let need = SourcePreparationNeeds::environment(
        NeedRepositoryEnvironmentNames::new(workspace.clone(), switch.clone()).unwrap(),
    );
    assert_eq!(missing_count(CC, &workspace, &empty, &need), Some(1));
    assert_eq!(missing_count(CC, &workspace, &switch, &need), None);
    assert_eq!(missing_count(WINSDK, &workspace, &empty, &need), None);
    assert!(complete(CC, &switch));
    assert!(!complete(CC, &empty));
    assert!(require_cc_enabled(&RepositoryEnvironmentSnapshot::empty()).is_ok());
    for value in ["", "0", "1", "true"] {
        let env =
            RepositoryEnvironmentSnapshot::from_canonical(vec![RepositoryEnvironmentEntry::new(
                DISABLE_CC, value,
            )])
            .unwrap();
        assert_eq!(require_cc_enabled(&env).is_ok(), value != "1");
    }
}

#[test]
fn locked_winsdk_environment_requires_the_entire_missing_set_and_nothing_else() {
    use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
    use slug_workspace_v2::NeedPathObservations;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationNamespace;
    use slug_workspace_v2::PathObservationOperation;

    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let frontier = |names: &[&str]| {
        RepositoryEnvironmentNameFrontier::from_unsorted(names.iter().map(|name| (*name).into()))
    };
    let need = |names: &[&str]| {
        SourcePreparationNeeds::environment(
            NeedRepositoryEnvironmentNames::new(workspace.clone(), frontier(names)).unwrap(),
        )
    };
    let all = need(WINSDK);
    let empty = RepositoryEnvironmentNameFrontier::empty();
    assert_eq!(missing_count(WINSDK, &workspace, &empty, &all), Some(13));
    let known = frontier(&["TEMP", "TMP", "PATH"]);
    let mut missing = WINSDK.to_vec();
    missing.drain(4..6);
    let exact = need(&missing);
    let count =
        |request: &SourcePreparationNeeds| missing_count(WINSDK, &workspace, &known, request);
    assert_eq!(count(&exact), Some(11));
    assert_eq!(count(&all), None);
    assert_eq!(count(&need(&missing[1..])), None);
    missing[0] = "BAZEL_SH";
    assert_eq!(count(&need(&missing)), None);
    let foreign = NormalizedAbsolutePath::new("/other").unwrap();
    assert_eq!(missing_count(WINSDK, &foreign, &known, &exact), None);
    let mixed = exact
        .try_union(&SourcePreparationNeeds::path(
            NeedPathObservations::singleton(PathObservationDemand::new(
                PathObservationNamespace::Host,
                workspace.clone(),
                PathObservationOperation::Lstat,
            )),
        ))
        .unwrap();
    assert_eq!(count(&mixed), None);
    let done = known.union(exact.repository_environment().unwrap().names());
    assert!(complete(WINSDK, &done));
    assert_eq!(missing_count(WINSDK, &workspace, &done, &exact), None);
}
