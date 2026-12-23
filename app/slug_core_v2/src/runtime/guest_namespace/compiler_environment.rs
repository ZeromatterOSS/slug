//! Inspect the compiler's declared environment before any compiler probe.
//! The caller checks the complete request, including the pending Rust archive.
use slug_bzlmod_v2::RepositoryEnvironmentNameFrontier;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;

use super::*;

// rules_cc 0.2.17 cc/private/toolchain/cc_configure.bzl:114–151.
// Of the 32 names plus MSVC_ENVVARS, WinSDK already observed all 13 MSVC
// names. The registration, shell and Swift steps also required the disable
// switch, BAZEL_SH and CC. The outstanding names are in canonical order.
const MISSING: [&str; 29] = [
    "ABI_LIBC_VERSION",
    "ABI_VERSION",
    "BAZEL_COMPILER",
    "BAZEL_CONLYOPTS",
    "BAZEL_COPTS",
    "BAZEL_CXXOPTS",
    "BAZEL_HOST_SYSTEM",
    "BAZEL_IGNORE_SYSTEM_HEADERS_VERSIONS",
    "BAZEL_LINKLIBS",
    "BAZEL_LINKOPTS",
    "BAZEL_LLVM",
    "BAZEL_LLVM_COV",
    "BAZEL_LLVM_PROFDATA",
    "BAZEL_PYTHON",
    "BAZEL_TARGET_CPU",
    "BAZEL_TARGET_LIBC",
    "BAZEL_TARGET_SYSTEM",
    "BAZEL_USE_LLVM_NATIVE_COVERAGE",
    "BAZEL_WIN32_WINNT",
    "CC_CONFIGURE_DEBUG",
    "CC_TOOLCHAIN_NAME",
    "CPLUS_INCLUDE_PATH",
    "DEVELOPER_DIR",
    "GCOV",
    "HOMEBREW_RUBY_PATH",
    "LIBTOOL",
    "SYSTEMROOT",
    "USER",
    "USE_CLANG_CL",
];

pub(super) fn verify(
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    matches_frontier(
        command.runtime.repository_materializer.workspace(),
        &command.inputs.request.repository_environment,
        &command.repository_environment_frontier,
        need,
    )
    .then_some(())
    .ok_or_else(|| refused("unexpected_compiler_environment"))
}

// The previous request remained mixed throughout Rust discovery. Only
// the complete, environment-only successor may advance the compiler.
pub(super) fn consume(
    command: &mut NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<usize, NativeDemandSessionError> {
    verify(command, need)?;
    let names = need
        .repository_environment()
        .ok_or_else(|| refused("missing_compiler_environment"))?
        .names();
    let prior = command.repository_environment_frontier.clone();
    let mut count = 0;
    if !rule_environment::retry(command, need, &MISSING, false, &mut count)?
        || count != MISSING.len()
        || command.repository_environment_frontier != prior.union(names)
    {
        return Err(refused("wrong_compiler_environment_progress"));
    }
    Ok(count)
}

fn matches_frontier(
    workspace: &NormalizedAbsolutePath,
    env: &RepositoryEnvironmentSnapshot,
    known: &RepositoryEnvironmentNameFrontier,
    need: &SourcePreparationNeeds,
) -> bool {
    need.repository_environment().is_some_and(|request| {
        request.workspace() == workspace
            && request.names().iter().map(|name| name.as_str()).eq(MISSING)
    }) && rule_environment::absent_prefix(&MISSING, env, known, 0)
        && rule_environment::WINSDK
            .iter()
            .chain(rule_environment::CC)
            .chain(["BAZEL_SH"].iter())
            .all(|name| known.contains(name) && env.get(name).is_none())
        && known.contains("CC")
        && env.get("CC").map(AsRef::as_ref) == Some("/usr/bin/gcc")
        && known.contains("PATH")
        && env.get("PATH").map(AsRef::as_ref) == Some("/usr/bin:/bin")
}

#[test]
fn locked_toolchain_pair_requires_the_exact_unobserved_compiler_names() {
    use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
    use slug_bzlmod_v2::RepositoryEnvironmentEntry as Entry;
    let root = NormalizedAbsolutePath::new("/workspace").unwrap();
    let environment = |cc: &str, extra: Option<&str>| {
        let mut entries = vec![Entry::new("CC", cc), Entry::new("PATH", "/usr/bin:/bin")];
        if let Some(name) = extra {
            entries.push(Entry::new(name, ""));
            entries.sort_by(|a, b| a.name().cmp(b.name()));
        }
        RepositoryEnvironmentSnapshot::from_canonical(entries).unwrap()
    };
    let env = environment("/usr/bin/gcc", None);
    let known = RepositoryEnvironmentNameFrontier::from_unsorted(
        rule_environment::WINSDK
            .iter()
            .copied()
            .chain([
                "CC",
                "PATH",
                "BAZEL_SH",
                "BAZEL_DO_NOT_DETECT_CPP_TOOLCHAIN",
            ])
            .map(Into::into),
    );
    let request = |names: &[&str]| {
        let names =
            RepositoryEnvironmentNameFrontier::from_unsorted(names.iter().map(|s| (*s).into()));
        SourcePreparationNeeds::environment(
            NeedRepositoryEnvironmentNames::new(root.clone(), names).unwrap(),
        )
    };
    let need = request(&MISSING);
    let valid = |env: &RepositoryEnvironmentSnapshot, known: &RepositoryEnvironmentNameFrontier| {
        matches_frontier(&root, env, known, &need)
    };
    assert!(valid(&env, &known));
    assert!(!matches_frontier(
        &NormalizedAbsolutePath::new("/elsewhere").unwrap(),
        &env,
        &known,
        &need
    ));
    let mut changed = MISSING;
    changed[0] = "AR";
    assert!(!matches_frontier(&root, &env, &known, &request(&changed)));
    assert!(!matches_frontier(
        &root,
        &env,
        &known,
        &request(&MISSING[1..])
    ));
    let premature = known.union(need.repository_environment().unwrap().names());
    assert!(!valid(&env, &premature));
    assert!(!valid(&env, &env.present_name_frontier()));
    assert!(!valid(&environment("/usr/bin/clang", None), &known));
    for name in [
        "BAZEL_DO_NOT_DETECT_CPP_TOOLCHAIN",
        "BAZEL_SH",
        "BAZEL_VC",
        "BAZEL_COPTS",
    ] {
        assert!(!valid(&environment("/usr/bin/gcc", Some(name)), &known));
    }
}
