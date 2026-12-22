//! rules_kotlin 1.9.6 registers a local toolchain. Loading its options needs
//! the capabilities repository, never the adjacent compiler download.
use slug_bzlmod_v2::HostSelectedRegistrationPatternsObservationKey;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepoRuleId;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

use super::super::registry_read::BaseFile;
use super::*;

pub(super) const OWNER: &str = "rules_kotlin++rules_kotlin_extensions";
pub(super) const NAME: &str = "com_github_jetbrains_kotlin";
pub(super) const REPO: &str = "rules_kotlin++rules_kotlin_extensions+com_github_jetbrains_kotlin";
const GIT: &str = "com_github_jetbrains_kotlin_git";
const EXTENSION: &str = "@@rules_kotlin+//src/main/starlark/core/repositories:bzlmod_setup.bzl";
const COMPILER_BZL: &str = "@@rules_kotlin+//src/main/starlark/core/repositories:compiler.bzl";
const RULE: &str = "kotlin_capabilities_repository";
const IMPORTS: [&str; 4] = [
    "com_github_google_ksp",
    NAME,
    "com_github_pinterest_ktlint",
    "rules_android",
];

pub(super) const DECLARATIONS: &[BaseFile] = &[
    BaseFile {
        path: "src/main/starlark/core/repositories/bzlmod_setup.bzl",
        len: 605,
        sha256: "1302b3ccf3c5b03d9fbecace8ecce33d90cc7bc62c7959b9d4a0114f736d8dba",
    },
    BaseFile {
        path: "src/main/starlark/core/repositories/bzlmod_impl.bzl",
        len: 1_116,
        sha256: "a0e45b3fc63ee6b7fedf0ce5dbb98793e3f6d2c8ffc8b8bb92d3ad5f9dcf9d11",
    },
    BaseFile {
        path: "src/main/starlark/core/repositories/initialize.bzl",
        len: 4_208,
        sha256: "67577e610aaf70766ccacbc4f49abaff032ea0c424a9fecdacf44de755b54e27",
    },
    BaseFile {
        path: "src/main/starlark/core/repositories/versions.bzl",
        len: 6_490,
        sha256: "19a3ad13e0593db18059efc7fde5308600e35458befafab7308a89a3983ed567",
    },
    BaseFile {
        path: "src/main/starlark/core/repositories/compiler.bzl",
        len: 4_259,
        sha256: "6c012b09fb51019f25523b7249e5a44ddbac32bf06a09376e821182cab407b1a",
    },
];

pub(super) async fn verify_registration(
    tx: &mut dice::DiceTransaction,
    workspace: &NormalizedAbsolutePath,
) -> Result<(), &'static str> {
    let patterns = HostSelectedRegistrationPatternsObservationKey::new(workspace.clone());
    let Ok(SourcePreparationOutcome::Complete(Ok(patterns))) = tx.compute(&patterns).await else {
        return Err("registration_observation");
    };
    let selected = patterns
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| "registration")?;
    let alias = ApparentRepoName::new(NAME).unwrap();
    if !registered(selected.toolchains().map(|row| {
        (
            row.mapping_context().as_str(),
            row.raw_pattern(),
            row.mapping_target(&alias).map(|repo| repo.as_str()),
        )
    })) {
        return Err("wrong_kotlin_registration");
    }
    Ok(())
}

pub(super) fn owner_matches(
    owner: &HostSelectedExtensionOwnerInputs,
    route: &HostCanonicalRepositoryRoute,
) -> bool {
    let request = owner.request();
    let (label, symbol, _, mapping) = request.parts();
    let imports = request.validation_parts().0.iter().map(|import| {
        let (local, generated, _) = import.parts();
        (local, generated)
    });
    owner.modules().len() == 1
        && selected_namespace(
            owner,
            route,
            &[("rules_kotlin", Profile::RulesKotlin.repo()), (NAME, REPO)],
        )
        && extension(label, symbol, imports)
        && IMPORTS.iter().all(|&name| {
            let alias = ApparentRepoName::new(name).unwrap();
            mapping
                .get(&alias)
                .is_some_and(|target| route.mapping_target(&alias) == Some(target))
        })
}

fn registered<'a>(rows: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>) -> bool {
    rows.filter(|(context, _, _)| *context == "rules_kotlin+")
        .eq([(
            "rules_kotlin+",
            "//kotlin/internal:default_toolchain",
            Some(REPO),
        )])
}

fn extension<'a>(
    label: &CanonicalLabel,
    symbol: &str,
    imports: impl Iterator<Item = (&'a str, &'a str)>,
) -> bool {
    label == &CanonicalLabel::parse(EXTENSION).unwrap()
        && symbol == "rules_kotlin_extensions"
        && imports.eq(IMPORTS.map(|name| (name, name)))
}

pub(super) fn capabilities(spec: &RepoSpec) -> bool {
    let attrs = &spec.attributes;
    spec.rule_id.bzl_file == CanonicalLabel::parse(COMPILER_BZL).unwrap()
        && spec.rule_id.rule_name == RULE
        && attrs.len() == 2
        && matches!(attrs.get("git_repository_name"), Some(Value::String(s)) if s == GIT)
        && matches!(attrs.get("compiler_version"), Some(Value::String(s)) if s == "1.9.23")
}

// MODULE.bazel.lock:221–276. The certificate shares a mapping across all
// five calls. Only row one is the requested capability declaration.
pub(super) fn verify_calls(
    certificate: &HostSelectedExtensionOwnerCertificate,
) -> Result<(), &'static str> {
    if !calls(
        certificate
            .iter()
            .map(|(_, spec, name, _)| (name, &spec.rule_id)),
    ) {
        return Err("unexpected_kotlin_calls");
    }
    if !certificate.iter().all(|(repo, _, name, mapping)| {
        repo.as_str()
            .strip_prefix(OWNER)
            .and_then(|rest| rest.strip_prefix('+'))
            == Some(name)
            && mapping.context_repo() == repo
            && mapping.entries().get(name) == Some(repo)
    }) {
        return Err("changed_kotlin_mapping");
    }
    Ok(())
}

const HTTP: &str = "@@bazel_tools//tools/build_defs/repo:http.bzl";
const CALLS: [(&str, &str, &str); 5] = [
    (GIT, COMPILER_BZL, "kotlin_compiler_git_repository"),
    (NAME, COMPILER_BZL, RULE),
    (
        IMPORTS[0],
        "@@rules_kotlin+//src/main/starlark/core/repositories:ksp.bzl",
        "ksp_compiler_plugin_repository",
    ),
    (IMPORTS[2], HTTP, "http_file"),
    (IMPORTS[3], HTTP, "http_archive"),
];

fn calls<'a>(rows: impl ExactSizeIterator<Item = (&'a str, &'a RepoRuleId)>) -> bool {
    rows.len() == CALLS.len()
        && rows
            .zip(CALLS)
            .all(|((name, rule), (expected, source, symbol))| {
                name == expected
                    && rule.rule_name == symbol
                    && rule.bzl_file == CanonicalLabel::parse(source).unwrap()
            })
}

#[test]
fn locked_kotlin_certificate_distinguishes_the_compiler_and_capabilities_calls() {
    let mut rows = CALLS.map(|(name, source, symbol)| {
        (
            name,
            RepoRuleId {
                bzl_file: CanonicalLabel::parse(source).unwrap(),
                rule_name: symbol.into(),
            },
        )
    });
    let valid = |rows: &[(&str, RepoRuleId)]| calls(rows.iter().map(|(name, rule)| (*name, rule)));
    assert!(valid(&rows));
    assert!(!valid(&rows[..4]));
    rows.swap(0, 1);
    assert!(!valid(&rows));
    rows.swap(0, 1);
    rows[3].1.rule_name = "http_archive".into();
    assert!(!valid(&rows));
}

#[test]
fn locked_kotlin_registration_requires_local_target_and_four_unrenamed_imports() {
    let row = (
        "rules_kotlin+",
        "//kotlin/internal:default_toolchain",
        Some(REPO),
    );
    assert!(registered([row].into_iter()));
    assert!(!registered([row, row].into_iter()));
    for wrong in [
        ("", row.1, row.2),
        (row.0, "//kotlin/internal:all", row.2),
        (row.0, row.1, Some(GIT)),
        (row.0, row.1, None),
    ] {
        assert!(!registered([wrong].into_iter()));
    }
    let label = CanonicalLabel::parse(EXTENSION).unwrap();
    let valid =
        |rows: &[(&str, &str)]| extension(&label, "rules_kotlin_extensions", rows.iter().copied());
    let mut imports = IMPORTS.map(|name| (name, name));
    assert!(valid(&imports));
    assert!(!valid(&imports[..3]));
    imports[1] = (NAME, GIT);
    assert!(!valid(&imports));
    imports[1] = ("alias", NAME);
    assert!(!valid(&imports));
}

#[test]
fn locked_kotlin_reservation_requires_the_second_call_and_exact_capability_strings() {
    use std::sync::Arc;

    use starlark_map::small_map::SmallMap;

    check_reservation_route(REPO, NAME, 1, COMPILER_BZL, RULE);
    let spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse(COMPILER_BZL).unwrap(),
            rule_name: RULE.into(),
        },
        attributes: Arc::new(SmallMap::from_iter([
            (
                compact_str::CompactString::new("git_repository_name"),
                Value::String(GIT.into()),
            ),
            ("compiler_version".into(), Value::String("1.9.23".into())),
        ])),
    };
    assert!(capabilities(&spec));
    for (field, wrong) in [
        ("git_repository_name", Value::String(NAME.into())),
        ("compiler_version", Value::String("1.9.22".into())),
        ("compiler_version", Value::None),
        ("urls", Value::None),
    ] {
        let mut changed = spec.clone();
        Arc::make_mut(&mut changed.attributes).insert(field.into(), wrong);
        assert!(!capabilities(&changed));
    }
    let mut changed = spec;
    changed.rule_id.rule_name = "kotlin_compiler_git_repository".into();
    assert!(!capabilities(&changed));
}
