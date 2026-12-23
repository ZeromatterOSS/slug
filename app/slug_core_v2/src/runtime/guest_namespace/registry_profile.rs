//! Stage 0 has a platforms overlay and a separate, mirrored base registry.
//! Select the approved row before inspecting the request.
use std::sync::Arc;

use base64::Engine;
use slug_bzlmod_v2::OverrideAttributeKey as Key;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RegistryUrls;
use slug_bzlmod_v2::RepoRuleId;
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use starlark_map::small_map::SmallMap;

use super::NativeDemandCommand;
use crate::runtime::repository_archive::ArchivePlan;
use crate::runtime::repository_archive::parse_archive_plan;
use crate::runtime::repository_archive_file::file_path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Profile {
    Platforms,
    RulesShell,
    RulesCc,
    Apple,
    Protobuf,
    RulesJava,
    RulesPython,
    RulesKotlin,
    RulesSwift,
    PackageMetadata,
    RulesLicense,
}

struct Pins {
    repo: &'static str,
    module: (&'static str, &'static str),
    archive: &'static str,
    archive_sha: &'static str,
    module_sha: &'static str,
    strip_prefix: &'static str,
    version_patch_sha: Option<&'static str>,
    mirrored: bool,
    overlays: &'static [(&'static str, &'static str)],
}

// MODULE.bazel.lock pins each MODULE and source.json. The archive and patch
// digests follow bootstrap_profile.py and configured-cli-authentic/fixture.toml.
impl Profile {
    fn pins(self) -> Pins {
        match self {
            Self::Platforms => Pins {
                repo: "platforms",
                module: ("platforms", "1.1.0"),
                archive: "https://github.com/bazelbuild/platforms/releases/download/1.1.0/platforms-1.1.0.tar.gz",
                archive_sha: "dbad4a23abcca6171e47b79edc53bd6a41067a3b75f9e8b104656b459ff25046",
                module_sha: "1c0c09f5bdcf4b3f924720d2478a3711cb39f4977019ca5988685e5b7e18b3d2",
                strip_prefix: "",
                version_patch_sha: None,
                mirrored: false,
                overlays: &OVERLAYS,
            },
            Self::RulesShell => Pins {
                repo: "rules_shell+",
                module: ("rules_shell", "0.6.1"),
                strip_prefix: "rules_shell-0.6.1",
                mirrored: true,
                overlays: &[],
                archive: "https://github.com/bazelbuild/rules_shell/releases/download/v0.6.1/rules_shell-v0.6.1.tar.gz",
                archive_sha: "e6b87c89bd0b27039e3af2c5da01147452f240f75d505f5b6880874f31036307",
                module_sha: "72e76b0eea4e81611ef5452aa82b3da34caca0c8b7b5c0c9584338aa93bae26b",
                version_patch_sha: Some(
                    "5f0700eaa9a33770aae4ae8b06bec8e433f518eb50711378c8cd3a5d7854ff2d",
                ),
            },
            Self::RulesCc => Pins {
                repo: "rules_cc+",
                module: ("rules_cc", "0.2.17"),
                strip_prefix: "rules_cc-0.2.17",
                mirrored: true,
                overlays: &[],
                archive: "https://github.com/bazelbuild/rules_cc/releases/download/0.2.17/rules_cc-0.2.17.tar.gz",
                archive_sha: "283fa1cdaaf172337898749cf4b9b1ef5ea269da59540954e51fba0e7b8f277a",
                module_sha: "1849602c86cb60da8613d2de887f9566a6d354a6df6d7009f9d04a14402f9a84",
                version_patch_sha: Some(
                    "a89845ad52cb03845e5c57eb74a50d1fb4bc34e377555ad6dc08d00b460bf799",
                ),
            },
            Self::Apple => Pins {
                repo: "apple_support+",
                module: ("apple_support", "1.24.2"),
                // The patched archive has entries directly under ./.
                strip_prefix: "",
                mirrored: true,
                overlays: &[],
                archive: "https://github.com/bazelbuild/apple_support/releases/download/1.24.2/apple_support.1.24.2.tar.gz",
                archive_sha: "8625cc7b7b2952e38101e17b4a9e7c043b3a79f55d26e4772819891998725e16",
                module_sha: "0e62471818affb9f0b26f128831d5c40b074d32e6dda5a0d3852847215a41ca4",
                version_patch_sha: Some(
                    "037651b4a7e9463942177b2691e26b362294612e4c2c7abf7bde3133eae85a2e",
                ),
            },
            Self::Protobuf => Pins {
                repo: "protobuf+",
                module: ("protobuf", "33.4"),
                strip_prefix: "protobuf-33.4",
                mirrored: true,
                overlays: &[],
                archive: "https://github.com/protocolbuffers/protobuf/releases/download/v33.4/protobuf-33.4.bazel.tar.gz",
                archive_sha: "687e98a471973b5c5fd711750c40b8b82c0ade33f649db65e00b290f29345a2b",
                module_sha: "114775b816b38b6d0ca620450d6b02550c60ceedfdc8d9a229833b34a223dc42",
                version_patch_sha: None,
            },
            Self::RulesJava => Pins {
                repo: "rules_java+",
                module: ("rules_java", "9.1.0"),
                strip_prefix: "",
                mirrored: true,
                overlays: &[],
                archive: "https://github.com/bazelbuild/rules_java/releases/download/9.1.0/rules_java-9.1.0.tar.gz",
                archive_sha: "4e1a28a25c2efa53500c928d22ceffbc505dd95b335a2d025836a293b592212f",
                module_sha: "ee63f27e36a3fada80342869361182f120a9819c74320e8e65b1e04ba0cd7a9d",
                version_patch_sha: None,
            },
            Self::RulesPython => Pins {
                repo: "rules_python+",
                module: ("rules_python", "1.7.0"),
                strip_prefix: "rules_python-1.7.0",
                mirrored: true,
                overlays: &[],
                archive: "https://github.com/bazel-contrib/rules_python/releases/download/1.7.0/rules_python-1.7.0.tar.gz",
                archive_sha: "f609f341d6e9090b981b3f45324d05a819fd7a5a56434f849c761971ce2c47da",
                module_sha: "d01f995ecd137abf30238ad9ce97f8fc3ac57289c8b24bd0bf53324d937a14f8",
                version_patch_sha: Some(
                    "a9ffb62ba1d8e9ebad5225bd2cde6e8ff20688060fff8d14133ca9bb237fb48b",
                ),
            },
            Self::RulesKotlin => Pins {
                repo: "rules_kotlin+",
                module: ("rules_kotlin", "1.9.6"),
                strip_prefix: "",
                mirrored: true,
                overlays: &[],
                archive: "https://github.com/bazelbuild/rules_kotlin/releases/download/v1.9.6/rules_kotlin-v1.9.6.tar.gz",
                archive_sha: "3b772976fec7bdcda1d84b9d39b176589424c047eb2175bed09aac630e50af43",
                module_sha: "d269a01a18ee74d0335450b10f62c9ed81f2321d7958a2934e44272fe82dcef3",
                version_patch_sha: Some(
                    "0f3709e770aa0ea0fe0226e8025f13ab6fdf2894579f48393b68385107cbadb1",
                ),
            },
            Self::RulesSwift => Pins {
                repo: "rules_swift+",
                module: ("rules_swift", "3.1.2"),
                strip_prefix: "",
                mirrored: true,
                overlays: &[],
                archive: "https://github.com/bazelbuild/rules_swift/releases/download/3.1.2/rules_swift.3.1.2.tar.gz",
                archive_sha: "5eff717c18bb513285b499add68f2331509cd4e411ff085e96a86b3342c1e5aa",
                module_sha: "72c8f5cf9d26427cee6c76c8e3853eb46ce6b0412a081b2b6db6e8ad56267400",
                version_patch_sha: Some(
                    "4386831f878dc47f89103c2359aa36b880391cdcf05b7d0758d01a807b70198c",
                ),
            },
            Self::PackageMetadata => Pins {
                repo: "package_metadata+",
                module: ("package_metadata", "0.0.3"),
                strip_prefix: "supply-chain-0.0.3/metadata",
                mirrored: true,
                overlays: &[],
                archive: "https://github.com/bazel-contrib/supply-chain/releases/download/v0.0.3/supply-chain-v0.0.3.tar.gz",
                archive_sha: "0e89367f1cb6d93a5a1afea4b55b11ea6b28f63f653b47154153677ca7d4afea",
                module_sha: "77890552ecea9e284b5424c9de827a58099348763a4359e975c359a83d4faa83",
                version_patch_sha: None,
            },
            Self::RulesLicense => Pins {
                repo: "rules_license+",
                // platforms requests 0.0.7. The selected graph resolves 1.0.0.
                module: ("rules_license", "1.0.0"),
                strip_prefix: "",
                mirrored: true,
                overlays: &[],
                archive: "https://github.com/bazelbuild/rules_license/releases/download/1.0.0/rules_license-1.0.0.tar.gz",
                archive_sha: "26d4021f6898e23b82ef953078389dd49ac2b5618ac564ade4ef87cced147b38",
                module_sha: "a7fda60eefdf3d8c827262ba499957e4df06f659330bbe6cdbdb975b768bb65c",
                version_patch_sha: None,
            },
        }
    }

    pub(super) fn repo(self) -> &'static str {
        self.pins().repo
    }

    pub(super) fn module(self) -> (&'static str, &'static str) {
        self.pins().module
    }

    pub(super) fn overlay_count(self) -> usize {
        self.pins().overlays.len()
    }

    pub(super) fn verify(
        self,
        command: &NativeDemandCommand<'_>,
        request: &RepositoryMaterializationRequest,
    ) -> Result<(), &'static str> {
        if &request.id.workspace != command.runtime.repository_materializer.workspace() {
            return Err("foreign_profile_workspace");
        }
        self.check(&command.inputs.request.registry_urls, request)
    }

    // Construct only an observation key. The original root must supply
    // the bytes from this command's own verified archive generation.
    pub(super) fn issued_file(
        self,
        command: &NativeDemandCommand<'_>,
        path: &'static str,
    ) -> Result<PathObservationDemand, &'static str> {
        let repo = CanonicalRepoName::new(self.repo()).unwrap();
        let archive = command
            .repository_results
            .entry_for_repository(&repo)
            .ok_or("missing_registry_archive")?;
        let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            generation_root,
            observation_instance,
            path_policy: RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive,
            ..
        }) = &archive.result
        else {
            return Err("unverified_registry_archive");
        };
        if command.issued_requests.get(&archive.request.id) != Some(&archive.request) {
            return Err("unissued_registry_archive");
        }
        self.verify(command, &archive.request)?;
        Ok(PathObservationDemand::new(
            PathObservationNamespace::Materialization(*observation_instance),
            NormalizedAbsolutePath::new(generation_root.join(path))
                .map_err(|_| "invalid_registry_path")?,
            PathObservationOperation::FileBytes,
        ))
    }

    fn check(
        self,
        registries: &RegistryUrls,
        request: &RepositoryMaterializationRequest,
    ) -> Result<(), &'static str> {
        let pins = self.pins();
        let registry = match (pins.mirrored, registries.as_slice()) {
            (false, [first, ..]) => first.as_str(),
            (true, [first, second]) if first != second => {
                file_path(first.as_str()).map_err(|_| "invalid_profile_registry")?;
                second.as_str()
            }
            _ => return Err("missing_profile_registry"),
        };
        file_path(registry).map_err(|_| "invalid_profile_registry")?;
        // Exact equality preserves nested order and raw fields that the
        // archive parser normalizes, including a trailing prefix slash.
        if request.id.canonical_repo.as_str() != self.repo()
            || !matches!(request.kind, RepositoryMaterializationKind::Immutable)
            || request.repo_spec != profile(pins, registry)?
            || !matches!(
                parse_archive_plan(&request.repo_spec),
                Ok(ArchivePlan::SelectedBcrTarGz(_))
            )
        {
            return Err("unexpected_registry_profile");
        }
        Ok(())
    }
}

// tools/v2_oracle/bootstrap_profile.py stages only these three overlays.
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

fn profile(pins: Pins, registry: &str) -> Result<RepoSpec, &'static str> {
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
    let (module, version) = pins.module;
    let metadata = format!("{registry}/modules/{module}/{version}");
    let mut sources = SmallMap::new();
    let mut hashes = SmallMap::new();
    let mut patches = SmallMap::new();
    let archives = if pins.mirrored {
        // configured_cli_fixture.assemble puts mirror/ beside registry/.
        let parent = registry
            .strip_suffix("/registry")
            .ok_or("invalid_base_registry")?;
        let source = pins
            .archive
            .strip_prefix("https://")
            .expect("reviewed upstream");
        Value::Iterable(Arc::new([
            Value::String(format!("{parent}/mirror/{source}").into()),
            Value::String(pins.archive.into()),
        ]))
    } else {
        urls(pins.archive)
    };
    let strip = if let Some(patch) = pins.version_patch_sha {
        patches.insert(
            Key::String(format!("{metadata}/patches/module_dot_bazel_version.patch").into()),
            sri(patch),
        );
        1
    } else {
        0
    };
    for &(name, digest) in pins.overlays {
        let destination = format!("slug_bootstrap_profile/{name}");
        let key = Key::String(destination.as_str().into());
        sources.insert(
            key.clone(),
            urls(&format!("{metadata}/overlay/{destination}")),
        );
        hashes.insert(key, sri(digest));
    }
    Ok(RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:http.bzl")
                .unwrap(),
            rule_name: "http_archive".into(),
        },
        attributes: Arc::new(SmallMap::from_iter([
            (compact_str::CompactString::new("urls"), archives),
            ("integrity".into(), sri(pins.archive_sha)),
            (
                "strip_prefix".into(),
                Value::String(pins.strip_prefix.into()),
            ),
            ("remote_patches".into(), Value::Map(Arc::new(patches))),
            ("remote_file_urls".into(), Value::Map(Arc::new(sources))),
            ("remote_file_integrity".into(), Value::Map(Arc::new(hashes))),
            (
                "remote_module_file_urls".into(),
                urls(&format!("{metadata}/MODULE.bazel")),
            ),
            ("remote_module_file_integrity".into(), sri(pins.module_sha)),
            ("remote_patch_strip".into(), Value::Int(strip)),
        ])),
    })
}

#[cfg(test)]
mod tests {
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;

    use super::*;

    const BASE: &str = "file:///scratch/stage0-profile-registry";
    const REGISTRY: &str = "file:///scratch/inputs/registry";

    fn request() -> RepositoryMaterializationRequest {
        expected(Profile::Platforms, BASE)
    }

    fn expected(row: Profile, registry: &str) -> RepositoryMaterializationRequest {
        RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: NormalizedAbsolutePath::new("/workspace").unwrap(),
                canonical_repo: CanonicalRepoName::new(row.repo()).unwrap(),
            },
            kind: RepositoryMaterializationKind::Immutable,
            repo_spec: profile(row.pins(), registry).unwrap(),
        }
    }

    #[test]
    fn base_profiles_require_the_second_registry_and_ordered_sibling_mirror() {
        for row in [
            Profile::RulesShell,
            Profile::RulesCc,
            Profile::Apple,
            Profile::Protobuf,
            Profile::RulesJava,
            Profile::RulesPython,
            Profile::RulesKotlin,
            Profile::RulesSwift,
            Profile::PackageMetadata,
            Profile::RulesLicense,
        ] {
            check_mirror(row);
        }
    }

    fn check_mirror(row: Profile) {
        let pair = RegistryUrls::new([BASE, REGISTRY]);
        let mut req = expected(row, REGISTRY);
        row.check(&pair, &req).unwrap();
        assert!(Profile::Platforms.check(&pair, &req).is_err());
        assert!(row.check(&RegistryUrls::new([REGISTRY]), &req).is_err());
        assert!(
            row.check(&RegistryUrls::new([REGISTRY, BASE]), &req)
                .is_err()
        );
        let Value::Iterable(urls) = Arc::make_mut(&mut req.repo_spec.attributes)
            .get_mut("urls")
            .unwrap()
        else {
            panic!()
        };
        let [Value::String(mirror), Value::String(upstream)] = urls.as_ref() else {
            panic!()
        };
        assert_eq!(
            mirror
                .strip_prefix("file:///scratch/inputs/mirror/")
                .unwrap(),
            upstream.strip_prefix("https://").unwrap()
        );
        Arc::make_mut(urls).swap(0, 1);
        assert!(parse_archive_plan(&req.repo_spec).is_ok());
        assert!(row.check(&pair, &req).is_err());
    }

    #[test]
    fn locked_protobuf_and_rules_java_require_distinct_unpatched_archives() {
        let pair = RegistryUrls::new([BASE, REGISTRY]);
        for (row, other, prefix, integrity) in [
            (
                Profile::Protobuf,
                Profile::RulesJava,
                "protobuf-33.4",
                "sha256-aH6YpHGXO1xf1xF1DEC4uCwK3jP2Sdtl4AspDyk0Wis=",
            ),
            (
                Profile::RulesJava,
                Profile::Protobuf,
                "",
                "sha256-Thooolwu+lNQDJKNIs7/vFBd2VszWi0CWDaik7WSIS8=",
            ),
            (
                Profile::PackageMetadata,
                Profile::Protobuf,
                "supply-chain-0.0.3/metadata",
                "sha256-Dok2fxy22TpaGv6ktVsR6mso9j9lO0cVQVNnfKfUr+o=",
            ),
            (
                Profile::RulesLicense,
                Profile::PackageMetadata,
                "",
                "sha256-JtQCH2iY4juC75UweDid1JrCtWGKxWSt5O+HzO0Uezg=",
            ),
        ] {
            let req = expected(row, REGISTRY);
            row.check(&pair, &req).unwrap();
            let attrs = &req.repo_spec.attributes;
            assert_eq!(
                attrs.get("integrity"),
                Some(&Value::String(integrity.into()))
            );
            assert_eq!(
                attrs.get("strip_prefix"),
                Some(&Value::String(prefix.into()))
            );
            assert_eq!(attrs.get("remote_patch_strip"), Some(&Value::Int(0)));
            for key in [
                "remote_patches",
                "remote_file_urls",
                "remote_file_integrity",
            ] {
                assert_eq!(attrs.get(key), Some(&Value::Map(Arc::default())));
            }
            let patched = Pins {
                version_patch_sha: Profile::Apple.pins().version_patch_sha,
                ..row.pins()
            };
            let overlaid = Pins {
                overlays: &OVERLAYS,
                ..row.pins()
            };
            for pins in [patched, overlaid, other.pins()] {
                let mut changed = req.clone();
                changed.repo_spec = profile(pins, REGISTRY).unwrap();
                assert!(parse_archive_plan(&changed.repo_spec).is_ok());
                assert!(row.check(&pair, &changed).is_err());
            }
            let mut changed = req;
            Arc::make_mut(&mut changed.repo_spec.attributes).insert(
                "strip_prefix".into(),
                Value::String(format!("{prefix}/").into()),
            );
            assert!(parse_archive_plan(&changed.repo_spec).is_ok());
            assert!(row.check(&pair, &changed).is_err());
        }
    }

    #[test]
    fn locked_platform_metadata_requires_the_nested_prefix_and_selected_module() {
        let row = Profile::PackageMetadata;
        let pair = RegistryUrls::new([BASE, REGISTRY]);
        let mut req = expected(row, REGISTRY);
        let attrs = &req.repo_spec.attributes;
        assert_eq!(req.id.canonical_repo.as_str(), "package_metadata+");
        assert_eq!(
            attrs.get("remote_module_file_urls"),
            Some(&Value::Iterable(Arc::new([Value::String(
                format!("{REGISTRY}/modules/package_metadata/0.0.3/MODULE.bazel").into(),
            )])))
        );
        assert_eq!(
            attrs.get("remote_module_file_integrity"),
            Some(&Value::String(
                "sha256-d4kFUuzqnihLVCTJ3oJ6WAmTSHY6Q1npdcNZqD1PqoM=".into()
            ))
        );
        // The release also contains files outside the metadata subdirectory.
        req.repo_spec = profile(
            Pins {
                strip_prefix: "supply-chain-0.0.3",
                ..row.pins()
            },
            REGISTRY,
        )
        .unwrap();
        assert!(parse_archive_plan(&req.repo_spec).is_ok());
        assert!(row.check(&pair, &req).is_err());
    }

    #[test]
    fn locked_python_config_requires_the_selected_license_module() {
        let row = Profile::RulesLicense;
        let pair = RegistryUrls::new([BASE, REGISTRY]);
        let mut req = expected(row, REGISTRY);
        let attrs = &req.repo_spec.attributes;
        assert_eq!(req.id.canonical_repo.as_str(), "rules_license+");
        assert_eq!(
            attrs.get("remote_module_file_urls"),
            Some(&Value::Iterable(Arc::new([Value::String(
                format!("{REGISTRY}/modules/rules_license/1.0.0/MODULE.bazel").into(),
            )])))
        );
        assert_eq!(
            attrs.get("remote_module_file_integrity"),
            Some(&Value::String(
                "sha256-p/2mDu/fPYyCcmK6SZlX5N8G9lkzC75s29uXW3aLtlw=".into()
            ))
        );
        req.repo_spec = profile(
            Pins {
                module: ("rules_license", "0.0.7"),
                module_sha: "088fbeb0b6a419005b89cf93fe62d9517c0a2b8bb56af3244af65ecfe37e7d5d",
                ..row.pins()
            },
            REGISTRY,
        )
        .unwrap();
        assert!(parse_archive_plan(&req.repo_spec).is_ok());
        assert!(row.check(&pair, &req).is_err());
    }

    #[test]
    fn base_profiles_require_exact_version_patch_module_and_strip() {
        check_patch(
            Profile::RulesShell,
            "rules_shell-0.6.1",
            "sha256-XwcA6qmjN3Cq5K6LBr7I5DP1GOtQcRN4yM06XXhU/y0=",
        );
        check_patch(
            Profile::RulesCc,
            "rules_cc-0.2.17",
            "sha256-qJhFrVLLA4ReXFfrdKUNH7S8NON3VVrW3AjQC0YL95k=",
        );
    }

    #[test]
    fn locked_python_profile_requires_the_patched_registry_module() {
        let row = Profile::RulesPython;
        check_patch(
            row,
            "rules_python-1.7.0",
            "sha256-qf+2K6HY6eutUiW9LN5uj/IGiAYP/40UEzypuyN/tIs=",
        );
        let pair = RegistryUrls::new([BASE, REGISTRY]);
        let mut req = expected(row, REGISTRY);
        assert_eq!(
            req.repo_spec.attributes.get("integrity"),
            Some(&Value::String(
                "sha256-9gnzQdbpCQuYGz9FMk0FqBn9elpWQ0+EnHYZcc4sR9o=".into()
            ))
        );
        for pins in [
            Pins {
                // The archive's MODULE declares 0.0.0 before the version patch.
                module_sha: "66055eda07edd4446faaa3fa7868810cafc0c9224c929be04dfc433194c007de",
                ..row.pins()
            },
            Pins {
                overlays: &OVERLAYS,
                ..row.pins()
            },
        ] {
            req.repo_spec = profile(pins, REGISTRY).unwrap();
            assert!(parse_archive_plan(&req.repo_spec).is_ok());
            assert!(row.check(&pair, &req).is_err());
        }
    }

    #[test]
    fn locked_kotlin_profile_requires_the_patched_root_module_and_original_mirror() {
        let row = Profile::RulesKotlin;
        check_patch(
            row,
            "",
            "sha256-DzcJ53CqDqD+AiboAl8Tq2/fKJRXn0g5O2g4UQfLrbE=",
        );
        let pair = RegistryUrls::new([BASE, REGISTRY]);
        let mut req = expected(row, REGISTRY);
        assert_eq!(
            req.repo_spec.attributes.get("integrity"),
            Some(&Value::String(
                "sha256-O3cpdv7Hvc2h2EudObF2WJQkwEfrIXW+0JqsYw5Qr0M=".into()
            ))
        );
        for pins in [
            Pins {
                // MODULE.bazel before the registry's version patch.
                module_sha: "6c0830dd56507fd71ee43bc60435a6761c3b8c00a2a6e157013b74def25fd22a",
                ..row.pins()
            },
            Pins {
                // A redirect would change the original mirror key.
                archive: "https://github.com/bazel-contrib/rules_kotlin/releases/download/v1.9.6/rules_kotlin-v1.9.6.tar.gz",
                ..row.pins()
            },
        ] {
            req.repo_spec = profile(pins, REGISTRY).unwrap();
            assert!(parse_archive_plan(&req.repo_spec).is_ok());
            assert!(row.check(&pair, &req).is_err());
        }
    }

    #[test]
    fn locked_swift_profile_requires_the_patched_root_module_without_overlays() {
        let row = Profile::RulesSwift;
        check_patch(
            row,
            "",
            "sha256-Q4aDH4eNxH+JEDwjWao2uIA5HNzwW30HWNAagHtwGYw=",
        );
        let pair = RegistryUrls::new([BASE, REGISTRY]);
        let mut req = expected(row, REGISTRY);
        row.check(&pair, &req).unwrap();
        assert_eq!(
            req.repo_spec.attributes.get("integrity"),
            Some(&Value::String(
                "sha256-Xv9xfBi7UTKFtJmt1o8jMVCc1OQR/whelqhrM0LB5ao=".into()
            ))
        );
        for pins in [
            Pins {
                // The root MODULE.bazel in the tarball still declares version 0.
                module_sha: "5e412fafa1373df80c72bc9de891dd0281b174d693cedad5987c85d59aab572a",
                ..row.pins()
            },
            Pins {
                overlays: &OVERLAYS,
                ..row.pins()
            },
        ] {
            req.repo_spec = profile(pins, REGISTRY).unwrap();
            assert!(parse_archive_plan(&req.repo_spec).is_ok());
            assert!(row.check(&pair, &req).is_err());
        }
    }

    #[test]
    fn locked_apple_profile_requires_a_patch_without_a_prefix_or_overlays() {
        let row = Profile::Apple;
        check_patch(
            row,
            "",
            "sha256-A3ZRtKfpRjlCF3smkeJrNiKUYS5MLHq/e94xM+roWi4=",
        );
        let req = expected(row, REGISTRY);
        let pair = RegistryUrls::new([BASE, REGISTRY]);
        for key in ["remote_file_urls", "remote_file_integrity"] {
            assert_eq!(
                req.repo_spec.attributes.get(key),
                Some(&Value::Map(Arc::default()))
            );
        }
        let mut prefixed = req;
        Arc::make_mut(&mut prefixed.repo_spec.attributes).insert(
            "strip_prefix".into(),
            Value::String("apple_support-1.24.2".into()),
        );
        assert!(parse_archive_plan(&prefixed.repo_spec).is_ok());
        assert!(row.check(&pair, &prefixed).is_err());
    }

    fn check_patch(row: Profile, prefix: &str, patch_sri: &str) {
        let pair = RegistryUrls::new([BASE, REGISTRY]);
        let req = expected(row, REGISTRY);
        let (module, version) = row.module();
        let metadata = format!("{REGISTRY}/modules/{module}/{version}");
        let patch = |digest| {
            Value::Map(Arc::new(SmallMap::from_iter([(
                Key::String(format!("{metadata}/patches/module_dot_bazel_version.patch").into()),
                digest,
            )])))
        };
        let attrs = &req.repo_spec.attributes;
        assert_eq!(
            attrs.get("remote_patches"),
            Some(&patch(Value::String(patch_sri.into())))
        );
        assert_eq!(attrs.get("remote_patch_strip"), Some(&Value::Int(1)));
        assert_eq!(
            attrs.get("strip_prefix"),
            Some(&Value::String(prefix.into()))
        );
        let other = profile(row.pins(), "file:///other/registry").unwrap();
        let replaced = |key: &str| other.attributes.get(key).unwrap().clone();
        let archive = attrs.get("integrity").unwrap();
        for (key, changed) in [
            ("remote_patches", patch(archive.clone())),
            ("remote_patches", replaced("remote_patches")),
            ("remote_patches", Value::Map(Arc::default())),
            ("remote_patch_strip", Value::Int(0)),
            ("strip_prefix", Value::String(format!("{prefix}/").into())),
            (
                "remote_module_file_urls",
                replaced("remote_module_file_urls"),
            ),
            ("remote_module_file_integrity", archive.clone()),
            ("integrity", replaced("remote_module_file_integrity")),
            ("type", Value::String("tar.gz".into())),
        ] {
            let mut changed_req = req.clone();
            Arc::make_mut(&mut changed_req.repo_spec.attributes).insert(key.into(), changed);
            assert!(parse_archive_plan(&changed_req.repo_spec).is_ok(), "{key}");
            assert!(row.check(&pair, &changed_req).is_err(), "{key}");
        }
    }

    #[test]
    fn platforms_profile_requires_the_first_file_registry_and_exact_rule() {
        let registries = RegistryUrls::new([BASE, "file:///other"]);
        let mut req = request();
        Profile::Platforms.check(&registries, &req).unwrap();
        assert!(
            Profile::Platforms
                .check(&RegistryUrls::new(["file:///other", BASE]), &req)
                .is_err()
        );
        let remote = "https://example.invalid";
        req.repo_spec = profile(Profile::Platforms.pins(), remote).unwrap();
        assert!(
            Profile::Platforms
                .check(&RegistryUrls::new([remote]), &req)
                .is_err()
        );
        req = request();
        req.id.canonical_repo = CanonicalRepoName::new("other").unwrap();
        assert!(Profile::Platforms.check(&registries, &req).is_err());
        req = request();
        req.repo_spec.rule_id.rule_name = "other".into();
        assert!(Profile::Platforms.check(&registries, &req).is_err());
        req = request();
        req.kind = RepositoryMaterializationKind::Local {
            logical_root: req.id.workspace.clone(),
        };
        assert!(Profile::Platforms.check(&registries, &req).is_err());
    }

    #[test]
    fn platforms_profile_rejects_changed_archive_module_and_transforms() {
        let registries = RegistryUrls::new([BASE]);
        let spec = profile(Profile::Platforms.pins(), "file:///other").unwrap();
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
            assert!(
                Profile::Platforms.check(&registries, &req).is_err(),
                "{key}"
            );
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
            assert!(
                Profile::Platforms.check(&registries, &req).is_err(),
                "{field}"
            );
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
            assert!(
                Profile::Platforms.check(&registries, &req).is_err(),
                "{name}"
            );
        }
    }
}
