//! rules_java 9.1.0 exports one local JDK among its tools and remote JDK pairs.
use slug_bzlmod_v2::RepoRuleId;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

use super::*;
use crate::runtime::dice::source_preparation::locked_query::REMOTE_JDKS;

pub(super) const NAME: &str = "local_jdk";
pub(super) const ORDINAL: usize = 6;
const PREFIX: &str = "rules_java++toolchains+";
const LOCAL: &str = "@@rules_java+//toolchains:local_java_repository.bzl";
const REMOTE: &str = "@@rules_java+//toolchains:remote_java_repository.bzl";
const HTTP: &str = "@@bazel_tools//tools/build_defs/repo:http.bzl";

// FileBytes from the issued generation of rules_java-9.1.0.tar.gz.
pub(super) const DECLARATIONS: &[(&str, usize, &str)] = &[
    (
        "java/extensions.bzl",
        1446,
        "7ed7f0baab45ab5bd7925ba9c77ecd98de6e72228fd3d4ee2422f0c5a7a0aaae",
    ),
    (
        "java/repositories.bzl",
        25990,
        "955d8a580a13e80aee4b54845e64b06653d573eab431b1f92d7f4e30292c2be8",
    ),
    (
        "toolchains/local_java_repository.bzl",
        13484,
        "9213c5cdd42bc131ec32f5732ea78e1c839a137c146b6fe1cfea61adb4d9d380",
    ),
    (
        "toolchains/jdk_build_file.bzl",
        3063,
        "9bc010b6cbe618c1181eb65981a2069611ac5e537328402debaf18756c76619a",
    ),
    (
        "toolchains/remote_java_repository.bzl",
        3921,
        "6e5bc5f121eacc78d264d1cea3c538d18b2f96f309c6663bd4dd0f26bc5dc50d",
    ),
];

// MODULE.bazel:37-117 imports all six tools, local_jdk and 37 configs.
// bazel_tools/MODULE.bazel:19-24 repeats two imports. Keep their multiplicity.
pub(super) fn verify_imports(
    owner: &HostSelectedExtensionOwnerInputs,
    route: &HostCanonicalRepositoryRoute,
) -> Result<(), &'static str> {
    let (imports, _) = owner.request().validation_parts();
    let [first, second] = owner.modules() else {
        return Err("jdk_importers");
    };
    if first.parts().0 == second.parts().0 || imports.len() != 46 {
        return Err("jdk_import_count");
    }
    let mut expected = Vec::with_capacity(imports.len());
    for usage in owner.modules() {
        let (repo, _, _, root, mapping, tags) = usage.parts();
        let count = match repo.as_str() {
            "rules_java+" => 44,
            "bazel_tools" => 2,
            _ => return Err("jdk_unexpected_importer"),
        };
        if root || !tags.is_empty() {
            return Err("jdk_module_usage");
        }
        let mut remaining = count;
        for (alias, target) in mapping.iter() {
            let Some(name) = target.as_str().strip_prefix(PREFIX) else {
                continue;
            };
            if remaining == 0
                || alias.as_str() != name
                || route.mapping_target(alias) != Some(target)
                || !(matches!(name, NAME | "remote_java_tools")
                    || (count == 44
                        && (name.starts_with("remote_java_tools_")
                            || name.ends_with("_toolchain_config_repo"))))
            {
                return Err("jdk_import_mapping");
            }
            remaining -= 1;
            expected.push(name);
        }
        if remaining != 0 {
            return Err("jdk_missing_import");
        }
    }
    let imports = imports.iter().map(|import| {
        let (local, generated, _) = import.parts();
        (local, generated)
    });
    if !same_imports(expected, imports) {
        return Err("jdk_changed_imports");
    }
    Ok(())
}

fn same_imports<'a>(
    mut expected: Vec<&str>,
    imports: impl Iterator<Item = (&'a str, &'a str)>,
) -> bool {
    let mut actual: Vec<_> = imports.collect();
    expected.sort_unstable();
    actual.sort_unstable();
    actual
        .into_iter()
        .eq(expected.into_iter().map(|name| (name, name)))
}

// MODULE order differs from extension call order. The admitted slot belongs
// to the config, never its immediately preceding http_archive.
pub(super) fn registered_config(config: RemoteJdk) -> bool {
    REMOTE_JDKS.contains(&config)
        && config.ordinal > ORDINAL
        && config.ordinal % 2 == 0
        && config.name.strip_suffix("_toolchain_config_repo") == Some(config.archive)
        && config.repo.strip_prefix(PREFIX) == Some(config.name)
}

pub(super) fn verify_calls(
    certificate: &HostSelectedExtensionOwnerCertificate,
    selected: usize,
) -> Result<(), &'static str> {
    check_calls(
        certificate
            .iter()
            .map(|(_, spec, name, _)| (name, &spec.rule_id)),
    )?;
    // Certificate::iter lends the same entries for every row. The caller has
    // compared those entries with the live route and the selected spec in full.
    if !certificate.iter().all(|(repo, _, name, mapping)| {
        repo.as_str().strip_prefix(PREFIX) == Some(name)
            && mapping.context_repo() == repo
            && mapping.entries().get(name) == Some(repo)
    }) {
        return Err("jdk_sibling_mapping");
    }
    if selected != ORDINAL {
        let mut rows = certificate.iter();
        let Some((archive, _, sibling, _)) =
            rows.nth(selected.checked_sub(1).ok_or("missing_jdk_archive")?)
        else {
            return Err("missing_jdk_archive");
        };
        let Some((_, _, config, mapping)) = rows.next() else {
            return Err("missing_jdk_config");
        };
        if config.strip_suffix("_toolchain_config_repo") != Some(sibling)
            || mapping.entries().get(sibling) != Some(archive)
        {
            return Err("changed_jdk_archive_mapping");
        }
    }
    Ok(())
}

fn check_calls<'a>(
    rows: impl ExactSizeIterator<Item = (&'a str, &'a RepoRuleId)>,
) -> Result<(), &'static str> {
    if rows.len() != 81 {
        return Err("jdk_call_count");
    }
    let http = CanonicalLabel::parse(HTTP).unwrap();
    let local = CanonicalLabel::parse(LOCAL).unwrap();
    let remote = CanonicalLabel::parse(REMOTE).unwrap();
    let mut digest = Sha256::new();
    for (index, (name, rule)) in rows.enumerate() {
        let expected = match index {
            ORDINAL => (&local, "_local_java_repository_rule"),
            i if i > ORDINAL && i % 2 == 0 => (&remote, "_toolchain_config"),
            _ => (&http, "http_archive"),
        };
        if (&rule.bzl_file, rule.rule_name.as_str()) != expected
            || (index == ORDINAL) != (name == NAME)
        {
            return Err("jdk_call_rule");
        }
        digest.update(name.as_bytes());
        digest.update([0]);
    }
    // java/extensions.bzl:29-36, java/repositories.bzl:23-80,84-404 and
    // toolchains/remote_java_repository.bzl:52-101, names in call order.
    if hex::encode(digest.finalize())
        != "cece56a2c36ea89b38c1afc912108843cb71ab130a1c73e50faa03124b1a6689"
    {
        return Err("jdk_call_order");
    }
    Ok(())
}

#[test]
fn locked_local_jdk_reservation_requires_both_imports_and_the_exact_slot() {
    let tools = "remote_java_tools";
    let config = "remote_jdk8_linux_toolchain_config_repo";
    let matches = |rows: &[(&str, &str)]| {
        same_imports(vec![tools, NAME, config, NAME, tools], rows.iter().copied())
    };
    let mut rows = [
        (NAME, NAME),
        (tools, tools),
        (NAME, NAME),
        (tools, tools),
        (config, config),
    ];
    assert!(matches(&rows));
    assert!(!matches(&rows[1..]));
    rows[0] = (tools, tools);
    assert!(!matches(&rows));
    rows[0] = ("alias", NAME);
    assert!(!matches(&rows));
    rows[0] = (NAME, "other");
    assert!(!matches(&rows));
    check_reservation_route(
        JDK_REPO,
        NAME,
        ORDINAL,
        LOCAL,
        "_local_java_repository_rule",
    );
}

#[test]
fn locked_remote_jdk_reservation_rejects_archives_and_foreign_config_slots() {
    let first = REMOTE_JDKS[0];
    let second = REMOTE_JDKS[1];
    assert_eq!((first.archive, first.ordinal), ("remote_jdk8_linux", 10));
    assert_eq!(
        (second.archive, second.ordinal),
        ("remote_jdk8_linux_aarch64", 8)
    );
    assert!(registered_config(first));
    for wrong in [
        RemoteJdk {
            ordinal: 9,
            ..first
        },
        RemoteJdk {
            ordinal: second.ordinal,
            ..first
        },
        RemoteJdk {
            name: first.archive,
            repo: "rules_java++toolchains+remote_jdk8_linux",
            ..first
        },
        RemoteJdk {
            archive: second.archive,
            ..first
        },
        RemoteJdk {
            repo: JDK_REPO,
            ..first
        },
        RemoteJdk {
            cpu: second.cpu,
            ..first
        },
    ] {
        assert!(!registered_config(wrong));
    }
    check_reservation_route(
        first.repo,
        first.name,
        first.ordinal,
        REMOTE,
        "_toolchain_config",
    );
}

#[test]
fn locked_local_jdk_reservation_checks_siblings_before_and_after_the_local_call() {
    let rule = |label: &str, name: &str| RepoRuleId {
        bzl_file: CanonicalLabel::parse(label).unwrap(),
        rule_name: name.into(),
    };
    let archive = rule(HTTP, "http_archive");
    let config = rule(REMOTE, "_toolchain_config");
    let local = rule(LOCAL, "_local_java_repository_rule");
    let mut rows = [
        "_linux",
        "_linux_aarch64",
        "_windows",
        "_darwin_x86_64",
        "_darwin_arm64",
        "",
    ]
    .map(|suffix| (format!("remote_java_tools{suffix}"), &archive))
    .to_vec();
    rows.push((NAME.to_owned(), &local));
    for (prefix, rest) in [
        ("remote_jdk8", "windows linux_s390x"),
        ("remotejdk11", "win linux_ppc64le linux_s390x win_arm64"),
        ("remotejdk17", "win_arm64 win linux_ppc64le linux_s390x"),
        (
            "remotejdk21",
            "win_arm64 win linux_ppc64le linux_riscv64 linux_s390x",
        ),
        ("remotejdk25", "win_arm64 win"),
    ] {
        for arch in ["linux_aarch64", "linux", "macos_aarch64", "macos"]
            .into_iter()
            .chain(rest.split_ascii_whitespace())
        {
            rows.push((format!("{prefix}_{arch}"), &archive));
            rows.push((format!("{prefix}_{arch}_toolchain_config_repo"), &config));
        }
    }
    let check = |rows: &[(String, &RepoRuleId)]| {
        check_calls(rows.iter().map(|(name, rule)| (name.as_str(), *rule)))
    };
    assert_eq!(check(&rows), Ok(()));
    // Independent extension order above. Each MODULE row must select one
    // distinct pair, even for names that differ only in architecture.
    let mut seen = [false; 81];
    for config in REMOTE_JDKS {
        assert!(registered_config(config));
        assert!(!std::mem::replace(&mut seen[config.ordinal], true));
        assert_eq!(rows[config.ordinal - 1].0, config.archive);
        assert_eq!(rows[config.ordinal].0, config.name);
    }
    assert_eq!(check(&rows[..80]), Err("jdk_call_count"));
    for (a, b) in [(0, 5), (78, 80)] {
        rows.swap(a, b);
        assert_eq!(check(&rows), Err("jdk_call_order"));
        rows.swap(a, b);
    }
    rows[80].1 = &archive;
    assert_eq!(check(&rows), Err("jdk_call_rule"));
}
