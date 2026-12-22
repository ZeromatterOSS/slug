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
