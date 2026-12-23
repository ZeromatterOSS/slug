//! rules_swift 3.1.2 registers only the local configuration. The other
//! fourteen calls witness the owner and never authorize archive acquisition.
use slug_bzlmod_v2::HostSelectedRegistrationPatterns;
use slug_bzlmod_v2::HostSelectedRegistrationPatternsObservationKey;
use slug_bzlmod_v2::RepoRuleId;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

use super::super::registry_read::BaseFile;
use super::*;
pub(super) use crate::runtime::dice::source_preparation::locked_query::SWIFT_REPO as REPO;
use crate::runtime::dice::source_preparation::locked_query::verify_swift_spec;

pub(super) const OWNER: &str = "rules_swift++non_module_deps";
pub(super) const NAME: &str = "build_bazel_rules_swift_local_config";
const EXTENSION: &str = "@@rules_swift+//swift:extensions.bzl";
const HTTP: &str = "@@bazel_tools//tools/build_defs/repo:http.bzl";
const PATTERN: &str = "@build_bazel_rules_swift_local_config//:all";

pub(super) const DECLARATIONS: &[BaseFile] = &[
    BaseFile {
        path: "swift/extensions.bzl",
        len: 1_179,
        sha256: "d10c4c8f44defc58fa4e1e70023cf2d1ad3eec519b05d76de471f08bb58d7e36",
    },
    BaseFile {
        path: "swift/repositories.bzl",
        len: 11_493,
        sha256: "5487a0b4f163f5ceabcbcb26bb820085814b512c395822a53372ec0e34600875",
    },
    BaseFile {
        path: "swift/internal/swift_autoconfiguration.bzl",
        len: 13_661,
        sha256: "697fc65b17681ee445e3b0969f991b85df64c9e37b28bb6979990b5bca269810",
    },
    BaseFile {
        path: "swift/internal/feature_names.bzl",
        len: 20_785,
        sha256: "4c4e8280587f5e52e80f3fea8f733dbe4fe4fa38bcc1753436669f4febf0ba2f",
    },
    BaseFile {
        path: "swift/internal/toolchain_utils.bzl",
        len: 4_041,
        sha256: "399fff64406b0df6e10cedfbfb62a1c1b4efbbb2377d0a91f455092ce51ac4e9",
    },
];

// swift/repositories.bzl:112–266, with include_bzlmod_ready_dependencies=False.
const CALLS: [&str; 15] = [
    "com_github_apple_swift_protobuf",
    "com_github_grpc_grpc_swift",
    "com_github_apple_swift_docc_symbolkit",
    "com_github_apple_swift_nio",
    "com_github_apple_swift_nio_http2",
    "com_github_apple_swift_nio_transport_services",
    "com_github_apple_swift_nio_extras",
    "com_github_apple_swift_log",
    "com_github_apple_swift_nio_ssl",
    "com_github_apple_swift_collections",
    "com_github_apple_swift_atomics",
    "build_bazel_rules_swift_index_import_5_8",
    "build_bazel_rules_swift_index_import_6_1",
    "rules_shell",
    NAME,
];

// MODULE.bazel:25–39 imports an ordered subset, without renames.
const IMPORTS: [&str; 11] = [
    CALLS[11], CALLS[12], NAME, CALLS[2], CALLS[7], CALLS[3], CALLS[6], CALLS[4], CALLS[5],
    CALLS[0], CALLS[1],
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
    registration(selected)
}

pub(in super::super) fn registration(
    selected: &HostSelectedRegistrationPatterns,
) -> Result<(), &'static str> {
    let alias = ApparentRepoName::new(NAME).unwrap();
    if !registered(selected.toolchains().map(|row| {
        (
            row.mapping_context().as_str(),
            row.raw_pattern(),
            row.mapping_target(&alias).map(|repo| repo.as_str()),
        )
    })) {
        return Err("wrong_swift_registration");
    }
    Ok(())
}

fn registered<'a>(rows: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>) -> bool {
    rows.filter(|(context, _, _)| *context == "rules_swift+")
        .eq([("rules_swift+", PATTERN, Some(REPO))])
}

fn generated(repo: &str) -> Option<&str> {
    repo.strip_prefix(OWNER)?.strip_prefix('+')
}

// The generated namespace inserts all calls over the defining module's
// mapping. Its rules_shell sibling shadows the selected module.
fn shadow(selected: Option<&str>, sibling: Option<&str>) -> bool {
    selected == Some(Profile::RulesShell.repo())
        && sibling.and_then(generated) == Some("rules_shell")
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
    let shell = ApparentRepoName::new("rules_shell").unwrap();
    owner.modules().len() == 1
        && selected_namespace(
            owner,
            route,
            &[
                ("build_bazel_rules_swift", "rules_swift+"),
                ("build_bazel_apple_support", "apple_support+"),
                (NAME, REPO),
            ],
        )
        && extension(label, symbol, imports)
        && shadow(
            mapping.get(&shell).map(|repo| repo.as_str()),
            route.mapping_target(&shell).map(|repo| repo.as_str()),
        )
        && IMPORTS.iter().all(|&name| {
            let alias = ApparentRepoName::new(name).unwrap();
            mapping.get(&alias).is_some_and(|repo| {
                generated(repo.as_str()) == Some(name) && route.mapping_target(&alias) == Some(repo)
            })
        })
}

fn extension<'a>(
    label: &CanonicalLabel,
    symbol: &str,
    imports: impl Iterator<Item = (&'a str, &'a str)>,
) -> bool {
    label == &CanonicalLabel::parse(EXTENSION).unwrap()
        && symbol == "non_module_deps"
        && imports.eq(IMPORTS.map(|name| (name, name)))
}

pub(super) fn local_config(spec: &RepoSpec) -> bool {
    verify_swift_spec(spec).is_ok()
}

pub(super) fn verify_calls(
    certificate: &HostSelectedExtensionOwnerCertificate,
) -> Result<(), &'static str> {
    if !calls(certificate.iter().map(|(_, spec, name, _)| (name, spec))) {
        return Err("unexpected_swift_calls");
    }
    if !certificate.iter().all(|(repo, _, name, mapping)| {
        generated(repo.as_str()) == Some(name)
            && mapping.context_repo() == repo
            && mapping.entries().get(name) == Some(repo)
    }) {
        return Err("changed_swift_mapping");
    }
    Ok(())
}

fn calls<'a>(rows: impl ExactSizeIterator<Item = (&'a str, &'a RepoSpec)>) -> bool {
    let http = RepoRuleId {
        bzl_file: CanonicalLabel::parse(HTTP).unwrap(),
        rule_name: "http_archive".into(),
    };
    rows.len() == CALLS.len()
        && rows.zip(CALLS).all(|((name, spec), expected)| {
            name == expected
                && if expected == NAME {
                    local_config(spec)
                } else {
                    spec.rule_id == http
                }
        })
}

#[test]
fn locked_swift_registration_requires_the_local_wildcard_and_eleven_imports() {
    let row = ("rules_swift+", PATTERN, Some(REPO));
    assert!(registered([row].into_iter()));
    assert!(!registered([row, row].into_iter()));
    for wrong in [
        ("", PATTERN, row.2),
        (
            row.0,
            "@build_bazel_rules_swift_local_config//:xcode-toolchain",
            row.2,
        ),
        (row.0, PATTERN, Some("rules_swift+")),
        (row.0, PATTERN, None),
    ] {
        assert!(!registered([wrong].into_iter()));
    }
    let label = CanonicalLabel::parse(EXTENSION).unwrap();
    let valid = |rows: &[(&str, &str)]| extension(&label, "non_module_deps", rows.iter().copied());
    let mut imports = IMPORTS.map(|name| (name, name));
    assert!(valid(&imports));
    assert!(!valid(&imports[..10]));
    imports.swap(0, 1);
    assert!(!valid(&imports));
    imports.swap(0, 1);
    imports[2] = ("alias", NAME);
    assert!(!valid(&imports));
    imports[2] = (NAME, "rules_shell");
    assert!(!valid(&imports));
}

#[test]
fn locked_swift_generated_shell_shadows_only_the_selected_alias() {
    let selected = Some("rules_shell+");
    let sibling = Some("rules_swift++non_module_deps+rules_shell");
    assert!(shadow(selected, sibling));
    assert!(!shadow(selected, selected));
    assert!(!shadow(sibling, sibling));
    assert!(!shadow(selected, Some("rules_swift++other+rules_shell")));
    assert!(!shadow(None, sibling));
}

#[test]
fn locked_swift_reservation_requires_fourteen_archives_then_empty_local_config() {
    use std::sync::Arc;

    use slug_bzlmod_v2::OverrideAttributeValue;

    const CONFIG: &str = "@@rules_swift+//swift/internal:swift_autoconfiguration.bzl";
    const RULE: &str = "swift_autoconfiguration";
    let spec = |source, symbol: &str| RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse(source).unwrap(),
            rule_name: symbol.into(),
        },
        attributes: Arc::default(),
    };
    let mut rows = CALLS.map(|name| (name, spec(HTTP, "http_archive")));
    let valid = |rows: &[(&str, RepoSpec)]| calls(rows.iter().map(|(name, spec)| (*name, spec)));
    assert!(!valid(&rows));
    rows[14].1 = spec(CONFIG, RULE);
    assert!(valid(&rows));
    assert!(!valid(&rows[..14]));
    rows.swap(11, 12);
    assert!(!valid(&rows));
    rows.swap(11, 12);
    rows[13].1.rule_id.rule_name = "http_file".into();
    assert!(!valid(&rows));
    assert!(!local_config(&spec(EXTENSION, RULE)));
    Arc::make_mut(&mut rows[14].1.attributes).insert("extra".into(), OverrideAttributeValue::None);
    assert!(!local_config(&rows[14].1));
}
