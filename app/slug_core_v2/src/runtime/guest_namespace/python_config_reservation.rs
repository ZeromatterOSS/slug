//! Only the first call writes the Python configuration. The wheel
//! declarations authenticate its owner without acquiring their archives.
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepoRuleId;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

use super::super::registry_read::BaseFile;
use super::*;

pub(super) const OWNER: &str = "rules_python++config";
const EXTENSION: &str = "@@rules_python+//python/extensions:config.bzl";
const HTTP: &str = "@@bazel_tools//tools/build_defs/repo:http.bzl";

// rules_python 1.7.0 MODULE.bazel:16–35 imports these first and
// rules_python_internal last. config.bzl:35–41 calls the latter first.
const WHEELS: [&str; 15] = [
    "pypi__build",
    "pypi__click",
    "pypi__colorama",
    "pypi__importlib_metadata",
    "pypi__installer",
    "pypi__more_itertools",
    "pypi__packaging",
    "pypi__pep517",
    "pypi__pip",
    "pypi__pip_tools",
    "pypi__pyproject_hooks",
    "pypi__setuptools",
    "pypi__tomli",
    "pypi__wheel",
    "pypi__zipp",
];

pub(super) const DECLARATIONS: &[BaseFile] = &[
    BaseFile {
        path: "python/extensions/config.bzl",
        len: 1_677,
        sha256: "c353d15edab08729765651d39f3be24775058d93cef5909f935633ffb65a5fd0",
    },
    BaseFile {
        path: "python/private/internal_config_repo.bzl",
        len: 5_277,
        sha256: "3e1aa7f8cd016ae10dc73e3ed82810a53f73fa1b6058f4876894e4e40de6e680",
    },
    BaseFile {
        path: "python/private/pypi/deps.bzl",
        len: 6_306,
        sha256: "557ba7968b92ef72c32159a618bfb782d4092567b3a5bf9fe0992e682d1b1c68",
    },
    BaseFile {
        path: "python/private/text_util.bzl",
        len: 4_786,
        sha256: "9ab2e0cc0212476f3b8d5deb3358cb61818b63eeb017aff055073717c21708a1",
    },
    BaseFile {
        path: "python/private/repo_utils.bzl",
        len: 14_607,
        sha256: "60568cd60f284331357f46181a032d0c0bfc1254b4eb2ef88d3cab12bed69fbb",
    },
];

pub(super) fn owner_matches(
    owner: &HostSelectedExtensionOwnerInputs,
    route: &HostCanonicalRepositoryRoute,
) -> bool {
    let [usage] = owner.modules() else {
        return false;
    };
    let (_, name, version, _, usage_mapping, _) = usage.parts();
    let (label, symbol, _, mapping) = owner.request().parts();
    let imports = owner.request().validation_parts().0.iter().map(|import| {
        let (local, generated, _) = import.parts();
        (local, generated)
    });
    (name, version) == Profile::RulesPython.module()
        && selected_namespace(
            owner,
            route,
            &[("rules_python", Profile::RulesPython.repo())],
        )
        && extension(label, symbol, imports)
        && WHEELS.into_iter().chain([PYTHON_INTERNAL]).all(|name| {
            let alias = ApparentRepoName::new(name).unwrap();
            mapping.get(&alias).is_some_and(|repo| {
                generated(repo.as_str()) == Some(name)
                    && usage_mapping.get(&alias) == Some(repo)
                    && route.mapping_target(&alias) == Some(repo)
            })
        })
}

fn generated(repo: &str) -> Option<&str> {
    repo.strip_prefix(OWNER)?.strip_prefix('+')
}

fn extension<'a>(
    label: &CanonicalLabel,
    symbol: &str,
    imports: impl Iterator<Item = (&'a str, &'a str)>,
) -> bool {
    label == &CanonicalLabel::parse(EXTENSION).unwrap()
        && symbol == "config"
        && imports.eq(WHEELS.into_iter().chain([PYTHON_INTERNAL]).map(|n| (n, n)))
}

pub(super) fn verify_calls(
    certificate: &HostSelectedExtensionOwnerCertificate,
) -> Result<(), &'static str> {
    // verify_certificate already bound row zero to the entire demand.
    if certificate.iter().len() != 1 + WHEELS.len()
        || !certificate.iter().all(|(repo, _, name, mapping)| {
            generated(repo.as_str()) == Some(name)
                && mapping.context_repo() == repo
                && mapping.entries().get(name) == Some(repo)
        })
    {
        return Err("changed_python_config_mapping");
    }
    let wheels = certificate
        .iter()
        .skip(1)
        .map(|(_, spec, name, _)| (name, spec));
    if wheel_digest(wheels).as_deref() != Some(WHEEL_DIGEST) {
        return Err("changed_python_config_wheels");
    }
    Ok(())
}

// MODULE.bazel.lock, config.bzl%config/general/generatedRepoSpecs after
// row zero, in declaration order. Frame each UTF-8 name, url, sha256 and
// build_file_content with its big-endian u32 byte length before SHA-256.
const WHEEL_DIGEST: &str = "ae0a7aba63753928d7bdfdfd2fd38e8acc7b8daa094a0bcfe325aa56b61d40c8";

fn wheel_digest<'a>(
    rows: impl ExactSizeIterator<Item = (&'a str, &'a RepoSpec)>,
) -> Option<String> {
    let http = RepoRuleId {
        bzl_file: CanonicalLabel::parse(HTTP).unwrap(),
        rule_name: "http_archive".into(),
    };
    if rows.len() != WHEELS.len() {
        return None;
    }
    let mut digest = Sha256::new();
    for ((name, spec), expected) in rows.zip(WHEELS) {
        let attrs = &spec.attributes;
        if name != expected || spec.rule_id != http || attrs.len() != 4 {
            return None;
        }
        let string = |key: &str| match attrs.get(key)? {
            Value::String(text) => Some(text.as_str()),
            _ => None,
        };
        let url = string("url")?;
        let sha = string("sha256")?;
        let build = string("build_file_content")?;
        if string("type")? != "zip" || url.len() > 148 || sha.len() != 64 || build.len() != 682 {
            return None;
        }
        for field in [name, url, sha, build] {
            digest.update((field.len() as u32).to_be_bytes());
            digest.update(field.as_bytes());
        }
    }
    Some(hex::encode(digest.finalize()))
}

#[test]
fn locked_python_config_imports_put_the_first_call_last_without_renames() {
    let label = CanonicalLabel::parse(EXTENSION).unwrap();
    let valid = |imports: &[(&str, &str)]| extension(&label, "config", imports.iter().copied());
    let mut imports: Vec<_> = WHEELS.into_iter().map(|name| (name, name)).collect();
    assert!(!valid(&imports));
    imports.push((PYTHON_INTERNAL, PYTHON_INTERNAL));
    assert!(valid(&imports));
    assert!(!extension(&label, "python", imports.iter().copied()));
    imports.rotate_right(1);
    assert!(!valid(&imports));
    imports.rotate_left(1);
    imports[0].0 = "alias";
    assert!(!valid(&imports));
    assert_eq!(generated(PYTHON_CONFIG_REPO), Some(PYTHON_INTERNAL));
    assert_eq!(
        generated("rules_python++python+rules_python_internal"),
        None
    );
}

#[test]
fn locked_python_config_wheels_pin_order_content_and_archive_shape() {
    use std::sync::Arc;

    use starlark_map::small_map::SmallMap;

    let wheel = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse(HTTP).unwrap(),
            rule_name: "http_archive".into(),
        },
        attributes: Arc::new(SmallMap::from_iter([
            (
                compact_str::CompactString::new("url"),
                Value::String("https://files.pythonhosted.org/packages/test.whl".into()),
            ),
            ("sha256".into(), Value::String("a".repeat(64).into())),
            ("type".into(), Value::String("zip".into())),
            (
                "build_file_content".into(),
                Value::String("x".repeat(682).into()),
            ),
        ])),
    };
    let mut rows = WHEELS.map(|name| (name, wheel.clone()));
    let fingerprint =
        |rows: &[(&str, RepoSpec)]| wheel_digest(rows.iter().map(|(name, spec)| (*name, spec)));
    let digest = fingerprint(&rows).unwrap();
    assert_eq!(
        digest,
        "4a5947756959806c659b5463f5ea13d7c55f29a5f29434c1ebe8a3da5c2eae89"
    );
    assert_ne!(digest, WHEEL_DIGEST);
    assert!(fingerprint(&rows[1..]).is_none());
    rows.swap(2, 3);
    assert!(fingerprint(&rows).is_none());
    rows.swap(2, 3);
    Arc::make_mut(&mut rows[8].1.attributes).insert(
        "build_file_content".into(),
        Value::String("y".repeat(682).into()),
    );
    assert_ne!(fingerprint(&rows).unwrap(), digest);
    Arc::make_mut(&mut rows[8].1.attributes).insert("type".into(), Value::String("tar".into()));
    assert!(fingerprint(&rows).is_none());
    rows[8].1 = wheel;
    rows[8].1.rule_id.rule_name = "http_file".into();
    assert!(fingerprint(&rows).is_none());
}
