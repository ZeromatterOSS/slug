//! Match the reviewed tools/v2_oracle/bootstrap_profile.py projection.
//! Only the command's first file registry may supply the staged profile.
use std::sync::Arc;

use base64::Engine;
use slug_bzlmod_v2::OverrideAttributeKey as Key;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RegistryUrls;
use slug_bzlmod_v2::RepoRuleId;
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_identity_v2::CanonicalLabel;
use starlark_map::small_map::SmallMap;

use super::NativeDemandCommand;
use crate::runtime::repository_archive::ArchivePlan;
use crate::runtime::repository_archive::parse_archive_plan;
use crate::runtime::repository_archive_file::file_path;

const ARCHIVE: &str =
    "https://github.com/bazelbuild/platforms/releases/download/1.1.0/platforms-1.1.0.tar.gz";
const ARCHIVE_SHA: &str = "dbad4a23abcca6171e47b79edc53bd6a41067a3b75f9e8b104656b459ff25046";
const MODULE_SHA: &str = "1c0c09f5bdcf4b3f924720d2478a3711cb39f4977019ca5988685e5b7e18b3d2";
const OVERLAYS: [(&str, &str); 3] = [
    (
        "BUILD.bazel",
        "1678ff6327178a06a2fbdd9130c68a26709909833bc5cac6c274c15d7c70056c",
    ),
    (
        "admission.tsv",
        "1c2c7961a0b116ec57ebbc82fcf06b27767e77413a3e97896609a55e4d3f93a9",
    ),
    (
        "worker.digest",
        "32ef35b625de6f61583fbfc3e5267a2031e7799a05f2e30f5fae684b785fbdd4",
    ),
];

pub(super) fn verify(
    command: &NativeDemandCommand<'_>,
    request: &RepositoryMaterializationRequest,
) -> Result<(), &'static str> {
    if &request.id.workspace != command.runtime.repository_materializer.workspace() {
        return Err("foreign_profile_workspace");
    }
    check(&command.inputs.request.registry_urls, request)
}

fn check(
    registries: &RegistryUrls,
    request: &RepositoryMaterializationRequest,
) -> Result<(), &'static str> {
    let registry = registries
        .as_slice()
        .first()
        .ok_or("missing_profile_registry")?
        .as_str();
    file_path(registry).map_err(|_| "invalid_profile_registry")?;
    // RepoSpec equality preserves both nested map orders and raw attributes
    // that the archive parser normalizes, including a trailing slash.
    if request.id.canonical_repo.as_str() != "platforms"
        || !matches!(request.kind, RepositoryMaterializationKind::Immutable)
        || request.repo_spec != profile(registry)
        || !matches!(
            parse_archive_plan(&request.repo_spec),
            Ok(ArchivePlan::SelectedBcrTarGz(_))
        )
    {
        return Err("unexpected_platforms_profile");
    }
    Ok(())
}

fn profile(registry: &str) -> RepoSpec {
    let sri = |digest: &str| {
        let bytes = hex::decode(digest).expect("reviewed SHA-256");
        Value::String(
            format!(
                "sha256-{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            )
            .into(),
        )
    };
    let urls = |url: &str| Value::Iterable(Arc::new([Value::String(url.into())]));
    let metadata = format!("{registry}/modules/platforms/1.1.0");
    let mut sources = SmallMap::new();
    let mut hashes = SmallMap::new();
    for (name, digest) in OVERLAYS {
        let destination = format!("slug_bootstrap_profile/{name}");
        let key = Key::String(destination.as_str().into());
        sources.insert(
            key.clone(),
            urls(&format!("{metadata}/overlay/{destination}")),
        );
        hashes.insert(key, sri(digest));
    }
    RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:http.bzl")
                .unwrap(),
            rule_name: "http_archive".into(),
        },
        attributes: Arc::new(SmallMap::from_iter([
            (compact_str::CompactString::new("urls"), urls(ARCHIVE)),
            ("integrity".into(), sri(ARCHIVE_SHA)),
            ("strip_prefix".into(), Value::String("".into())),
            (
                "remote_patches".into(),
                Value::Map(Arc::new(SmallMap::new())),
            ),
            ("remote_file_urls".into(), Value::Map(Arc::new(sources))),
            ("remote_file_integrity".into(), Value::Map(Arc::new(hashes))),
            (
                "remote_module_file_urls".into(),
                urls(&format!("{metadata}/MODULE.bazel")),
            ),
            ("remote_module_file_integrity".into(), sri(MODULE_SHA)),
            ("remote_patch_strip".into(), Value::Int(0)),
        ])),
    }
}

#[cfg(test)]
mod tests {
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NormalizedAbsolutePath;

    use super::*;

    const BASE: &str = "file:///scratch/stage0-profile-registry";

    fn request() -> RepositoryMaterializationRequest {
        RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: NormalizedAbsolutePath::new("/workspace").unwrap(),
                canonical_repo: CanonicalRepoName::new("platforms").unwrap(),
            },
            kind: RepositoryMaterializationKind::Immutable,
            repo_spec: profile(BASE),
        }
    }

    #[test]
    fn platforms_profile_requires_the_first_file_registry_and_exact_rule() {
        let registries = RegistryUrls::new([BASE, "file:///other"]);
        let mut req = request();
        check(&registries, &req).unwrap();
        assert!(check(&RegistryUrls::new(["file:///other", BASE]), &req).is_err());
        let remote = "https://example.invalid";
        req.repo_spec = profile(remote);
        assert!(check(&RegistryUrls::new([remote]), &req).is_err());
        req = request();
        req.id.canonical_repo = CanonicalRepoName::new("other").unwrap();
        assert!(check(&registries, &req).is_err());
        req = request();
        req.repo_spec.rule_id.rule_name = "other".into();
        assert!(check(&registries, &req).is_err());
        req = request();
        req.kind = RepositoryMaterializationKind::Local {
            logical_root: req.id.workspace.clone(),
        };
        assert!(check(&registries, &req).is_err());
    }

    #[test]
    fn platforms_profile_rejects_changed_archive_module_and_transforms() {
        let registries = RegistryUrls::new([BASE]);
        let spec = profile("file:///other");
        let other = |key: &str| spec.attributes.get(key).unwrap().clone();
        let patch = Value::Map(Arc::new(SmallMap::from_iter([(
            Key::String("file:///other/add.patch".into()),
            other("integrity"),
        )])));
        for (key, value) in [
            (
                "urls",
                Value::Iterable(Arc::new([Value::String(
                    "https://example.invalid/other.tar.gz".into(),
                )])),
            ),
            ("integrity", other("remote_module_file_integrity")),
            ("remote_module_file_urls", other("remote_module_file_urls")),
            ("remote_module_file_integrity", other("integrity")),
            ("remote_file_urls", other("remote_file_urls")),
            ("remote_patches", patch),
            ("strip_prefix", Value::String("/".into())),
            ("type", Value::String("tar.gz".into())),
            ("remote_patch_strip", Value::Int(1)),
        ] {
            let mut req = request();
            Arc::make_mut(&mut req.repo_spec.attributes).insert(key.into(), value);
            assert!(parse_archive_plan(&req.repo_spec).is_ok(), "{key}");
            assert!(check(&registries, &req).is_err(), "{key}");
        }
    }

    #[test]
    fn platforms_profile_rejects_reordered_overlays_and_each_changed_pin() {
        let registries = RegistryUrls::new([BASE]);
        for field in ["remote_file_urls", "remote_file_integrity"] {
            let mut req = request();
            let attrs = Arc::make_mut(&mut req.repo_spec.attributes);
            let Some(Value::Map(map)) = attrs.get_mut(field) else {
                panic!()
            };
            let mut entries = map
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<Vec<_>>();
            entries.swap(0, 1);
            *map = Arc::new(SmallMap::from_iter(entries));
            assert!(parse_archive_plan(&req.repo_spec).is_ok());
            assert!(check(&registries, &req).is_err(), "{field}");
        }
        for (name, _) in OVERLAYS {
            let mut req = request();
            let attrs = Arc::make_mut(&mut req.repo_spec.attributes);
            let wrong = attrs.get("integrity").unwrap().clone();
            let Some(Value::Map(hashes)) = attrs.get_mut("remote_file_integrity") else {
                panic!()
            };
            let key = Key::String(format!("slug_bootstrap_profile/{name}").into());
            *Arc::make_mut(hashes).get_mut(&key).unwrap() = wrong;
            assert!(parse_archive_plan(&req.repo_spec).is_ok());
            assert!(check(&registries, &req).is_err(), "{name}");
        }
    }
}
