//! One command's verified archive and the file reads requested by Cquery
//! itself. This witness neither adds DICE roots nor asks for any observations.
use std::sync::Arc;

use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation::FileBytes;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;

use super::NativeDemandCommand;
use super::NativeDemandSessionError;
use super::host_reservation::SWIFT_FILES;

fn refused(reason: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 2,
        stage: "locked_registry_read",
        reason: reason.into(),
    }
}

pub(super) struct Issued {
    request: Arc<RepositoryMaterializationRequest>,
    source: Arc<str>,
    reads: Reads,
}

impl Issued {
    pub(super) fn new(
        command: &NativeDemandCommand<'_>,
        request: &Arc<RepositoryMaterializationRequest>,
    ) -> Result<Self, NativeDemandSessionError> {
        let entry = command
            .repository_results
            .entry_for_repository(&request.id.canonical_repo)
            .ok_or_else(|| refused("missing_generation"))?;
        let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            source_identity,
            generation_root,
            observation_instance,
            path_policy: VerifiedSelectedRegistryArchive,
        }) = &entry.result
        else {
            return Err(refused("unverified_archive"));
        };
        if !matches!(request.kind, RepositoryMaterializationKind::Immutable)
            || request.id.workspace != *command.runtime.repository_materializer.workspace()
            || command.issued_requests.get(&request.id) != Some(request)
            || entry.request != *request
        {
            return Err(refused("foreign_request"));
        }
        let limit = command
            .installed_workspace_publication_limit()
            .map_or(128, |n| n.get());
        let current = command
            .repository_results
            .borrowed_instance_for_namespace(&request.id.workspace, *observation_instance, limit)
            .ok()
            .flatten()
            .ok_or_else(|| refused("ambiguous_generation"))?;
        let root = NormalizedAbsolutePath::new(generation_root.clone())
            .map_err(|_| refused("invalid_root"))?;
        if current.request() != request.as_ref()
            || root.as_path().as_os_str() != generation_root.as_os_str()
        {
            return Err(refused("foreign_generation"));
        }
        Ok(Self {
            request: request.clone(),
            source: source_identity.clone(),
            reads: Reads {
                root,
                namespace: PathObservationNamespace::Materialization(*observation_instance),
                required: match request.id.canonical_repo.as_str() {
                    "platforms" => &[],
                    "rules_shell+" => SHELL_FILES,
                    "apple_support+" => APPLE_FILES,
                    "protobuf+" => PROTOBUF_FILES,
                    "rules_java+" => JAVA_FILES,
                    "rules_python+" => PYTHON_FILES,
                    "rules_kotlin+" => KOTLIN_FILES,
                    "rules_swift+" => SWIFT_FILES,
                    "package_metadata+" => METADATA_FILES,
                    "rules_license+" => LICENSE_FILES,
                    _ => return Err(refused("unexpected_archive")),
                },
                candidates: Vec::new(),
            },
        })
    }

    pub(super) fn observe(
        &mut self,
        command: &NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<(), NativeDemandSessionError> {
        let paths = need
            .only_path_observations()
            .ok_or_else(|| refused("mixed_frontier"))?;
        self.reads.record(paths, &command.path_observations)
    }

    fn verify_generation(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<(), NativeDemandSessionError> {
        let current = Self::new(command, &self.request)?;
        if current.source != self.source
            || current.reads.namespace != self.reads.namespace
            || current.reads.root != self.reads.root
        {
            return Err(refused("changed_generation"));
        }
        Ok(())
    }

    // The Python writer can advance before all four files have been read.
    // Only an outstanding observation can wait. Wrong or stale bytes fail.
    pub(super) fn license_ready(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<bool, NativeDemandSessionError> {
        if self.request.id.canonical_repo.as_str() != "rules_license+" {
            return Err(refused("wrong_license_generation"));
        }
        self.verify_generation(command)?;
        self.reads.ready(&command.path_observations)
    }

    pub(super) fn verify(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<(), NativeDemandSessionError> {
        self.verify_generation(command)?;
        if !self.reads.present(&command.path_observations) {
            return Err(refused("missing_configured_archive_read"));
        }
        self.reads.verify_required(&command.path_observations)
    }
}

pub(super) struct BaseFile {
    pub(super) path: &'static str,
    pub(super) len: usize,
    pub(super) sha256: &'static str,
}

impl BaseFile {
    pub(super) fn verify(
        &self,
        epoch: &PathObservationEpoch,
        demand: &PathObservationDemand,
    ) -> Result<(), NativeDemandSessionError> {
        let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) =
            epoch.get(demand).map(Arc::as_ref)
        else {
            return Err(refused("missing_base_archive_bytes"));
        };
        if bytes.len() != self.len || hex::encode(Sha256::digest(bytes)) != self.sha256 {
            return Err(refused("changed_base_archive_bytes"));
        }
        Ok(())
    }
}

// rules_shell 0.6.1 re-exports the private rule, which loads the
// executable implementation. The shell configuration extension is separate.
const SHELL_FILES: &[BaseFile] = &[
    BaseFile {
        path: "shell/sh_binary.bzl",
        len: 777,
        sha256: "ab8ff142abbefef817b9cf1c311f3be15dc361b5b4b2a8320c340eb2e9aeeef3",
    },
    BaseFile {
        path: "shell/private/sh_binary.bzl",
        len: 1653,
        sha256: "eb9765a5a82092410e843fa6ccc6c7cad13dd3f7094ae22cc7a8313183ac870b",
    },
    BaseFile {
        path: "shell/private/sh_executable.bzl",
        len: 8497,
        sha256: "73b1fbd8278a7702c012830868293a8cbcf86c274841d16e7a074b200d8be39f",
    },
];

// The extension re-exports its implementation, which loads the compiler
// helper even on Linux. Loading that module does not run the compiler rule.
pub(super) const APPLE_FILES: &[BaseFile] = &[
    BaseFile {
        path: "crosstool/setup.bzl",
        len: 632,
        sha256: "b3d7f59605ad6dc0ef46c71064eff9d6b2c7aea56e95af1aec85d01964f7c69b",
    },
    BaseFile {
        path: "crosstool/setup_internal.bzl",
        len: 3139,
        sha256: "620a2b434e2ad6d3882775fe46660f01aca45362b23a859058afb49077ea78e0",
    },
    BaseFile {
        path: "crosstool/osx_cc_configure.bzl",
        len: 9201,
        sha256: "a4edeff5366e471c2d50bdf087331e84b0e3febf785b3bd0310591533fd3a9c2",
    },
];

// configured-cli-authentic mirror archives, after stripping protobuf-33.4/
// and the Java tar's ./ spelling. Both protobuf wildcards are registered
// even when prefer_prebuilt_protoc is false.
const PROTOBUF_FILES: &[BaseFile] = &[
    BaseFile {
        path: "bazel/private/toolchains/prebuilt/BUILD.bazel",
        len: 1409,
        sha256: "c221fadf2be3cfe23f2290c025a463ff68ba2add2a80f20bffd64e13bb8234b6",
    },
    BaseFile {
        path: "bazel/private/toolchains/BUILD.bazel",
        len: 2361,
        sha256: "44e078910e86310c2d814268e1f034f0e059fca3d9fb48da22fa25d47a23ee41",
    },
];
const JAVA_FILES: &[BaseFile] = &[JAVA_BUILD];
pub(super) const JAVA_BUILD: BaseFile = BaseFile {
    path: "toolchains/BUILD",
    len: 15_306,
    sha256: "b23a9b08e5928120d2d3f3a559b9c54f8472cabf1a4b99baf7cc6f29886a9b73",
};

// The public extension re-exports the private implementation in rules_python 1.7.0.
pub(super) const PYTHON_FILES: &[BaseFile] = &[
    BaseFile {
        path: "python/extensions/python.bzl",
        len: 1_634,
        sha256: "44b745f68257e826680dd370ec71de653c4c9d1a6c9050262a569e3e5c32b568",
    },
    BaseFile {
        path: "python/private/python.bzl",
        len: 54_960,
        sha256: "d9ade73ad9107f5ee9f8021382cd85791e85c903acac152a84b9245e5bd738fd",
    },
];

// rules_kotlin 1.9.6 registers //kotlin/internal:default_toolchain.
// Its BUILD calls kt_configure_toolchains from the adjacent module.
pub(super) const KOTLIN_FILES: &[BaseFile] = &[
    BaseFile {
        path: "kotlin/internal/BUILD.bazel",
        len: 1_047,
        sha256: "e7aaf8d387f34d80b000453648bd5f35189e2133bce8c71e7443cdc7e8c976ce",
    },
    BaseFile {
        path: "kotlin/internal/toolchains.bzl",
        len: 14_239,
        sha256: "075ef01a1d8e716e800cec557808108688c70e8e473507f10a36ec090c16f576",
    },
];

// platforms 1.1.0 loads both package_metadata 0.0.3 rules before
// requesting their provider files alongside the Python reservation.
pub(super) const PLATFORMS_BUILD: BaseFile = BaseFile {
    path: "BUILD",
    len: 1_658,
    sha256: "6615424132fa87d90e3af0a6706ca7cd5d9e0a08986e9a05d7b472f22b164d65",
};
pub(super) const METADATA_FILES: &[BaseFile] = &[
    BaseFile {
        path: "licenses/rules/license.bzl",
        len: 2_724,
        sha256: "fed95d88092319208a8b42fbc404b13ae4c769d5d18398644d4850ed8ff1daf1",
    },
    BaseFile {
        path: "rules/package_metadata.bzl",
        len: 2_172,
        sha256: "b491ee23ccc59d2467dfcad3127857861737ad110c480d41a5c8195cf7ad1b6c",
    },
];

// The third load in platforms/BUILD reaches these four rules_license 1.0.0
// files. Both license.bzl and license_impl.bzl load rules/providers.bzl.
pub(super) const LICENSE_FILES: &[BaseFile] = &[
    BaseFile {
        path: "rules/license.bzl",
        len: 5_263,
        sha256: "1cb4a02d91dcdc8cabae47ffdb787a62b309ed720237afcf2f26e21a64023531",
    },
    BaseFile {
        path: "rules/providers.bzl",
        len: 3_051,
        sha256: "455a7c5aefcd23b87a997ce595a39201024afce72d14b9e051ef03cb9262826d",
    },
    BaseFile {
        path: "rules_gathering/gathering_providers.bzl",
        len: 2_250,
        sha256: "730ebbc1793409a65caf288855112a4dea439ce829cb43e82bfd2016fe00b62f",
    },
    BaseFile {
        path: "rules/license_impl.bzl",
        len: 1_370,
        sha256: "7e7d6aa7fd4983db6c5f3889522ff92ce02e28a7e4064b339257d21d5d7d4f7f",
    },
];

struct Reads {
    root: NormalizedAbsolutePath,
    namespace: PathObservationNamespace,
    required: &'static [BaseFile],
    candidates: Vec<PathObservationDemand>,
}

impl Reads {
    fn record(
        &mut self,
        paths: &NeedPathObservations,
        before: &PathObservationEpoch,
    ) -> Result<(), NativeDemandSessionError> {
        if self.required.is_empty() && self.present(before) {
            return Ok(());
        }
        // anchored_file_reads::extend may fulfill an explicit file read in
        // the first metadata turn. Only the same logical leaf can witness it.
        let intent = paths
            .file_read()
            .filter(|read| {
                read.terminal_operation() == Some(FileBytes)
                    && read.namespace() == self.namespace
                    && !read.requires_general_workspace()
                    && read.anchor().is_some_and(|anchor| {
                        anchor.root() == &self.root && anchor.source_anchors().is_empty()
                    })
                    && paths.demands().binary_search(read.first_missing()).is_ok()
                    && before.get(read.first_missing()).is_none()
            })
            .map(|read| {
                PathObservationDemand::new(self.namespace, read.logical_path().clone(), FileBytes)
            });
        for demand in paths.demands().iter().chain(intent.iter()) {
            if demand.namespace() != self.namespace || demand.operation() != FileBytes {
                continue;
            }
            let path = demand.path().as_path();
            if path == self.root.as_path() || !path.starts_with(self.root.as_path()) {
                return Err(refused("foreign_archive_path"));
            }
            if !self.required.is_empty()
                && !self.required.iter().any(|file| {
                    path.strip_prefix(self.root.as_path()).ok()
                        == Some(std::path::Path::new(file.path))
                })
            {
                continue;
            }
            if before.get(demand).is_none() && !self.candidates.contains(demand) {
                if self.candidates.len() == 32 || path.as_os_str().len() > 4096 {
                    return Err(refused("archive_read_limit"));
                }
                self.candidates.push(demand.clone());
            }
        }
        Ok(())
    }

    fn present(&self, epoch: &PathObservationEpoch) -> bool {
        self.candidates.iter().any(|demand| {
            matches!(
                epoch.get(demand).map(Arc::as_ref),
                Some(PathObservationResult::FileBytes(
                    PathOperationResult::Present(_)
                ))
            )
        })
    }

    fn ready(&self, epoch: &PathObservationEpoch) -> Result<bool, NativeDemandSessionError> {
        let mut complete = true;
        for file in self.required {
            let demand = PathObservationDemand::new(
                self.namespace,
                NormalizedAbsolutePath::new(self.root.as_path().join(file.path))
                    .map_err(|_| refused("invalid_registry_path"))?,
                FileBytes,
            );
            if epoch.get(&demand).is_none() {
                complete = false;
                continue;
            }
            if !self.candidates.contains(&demand) {
                return Err(refused("missing_base_archive_read"));
            }
            file.verify(epoch, &demand)?;
        }
        Ok(complete)
    }

    fn verify_required(
        &self,
        epoch: &PathObservationEpoch,
    ) -> Result<(), NativeDemandSessionError> {
        if self.ready(epoch)? {
            Ok(())
        } else {
            Err(refused("missing_base_archive_read"))
        }
    }
}

#[test]
fn locked_base_read_requires_every_fresh_leaf_and_matching_bytes() {
    use slug_workspace_v2::PathObservationInstanceId;

    let namespace = PathObservationNamespace::Materialization(PathObservationInstanceId::new(7));
    let demand = |path: &str| {
        PathObservationDemand::new(
            namespace,
            NormalizedAbsolutePath::new(path).unwrap(),
            FileBytes,
        )
    };
    let first = demand("/repo/public");
    let last = demand("/repo/private");
    let bytes =
        |b: &[u8]| PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(b)));
    let before = PathObservationEpoch::new([(first.clone(), bytes(b"abc"))]).unwrap();
    let after = |b: &[u8]| {
        PathObservationEpoch::new([(first.clone(), bytes(b"abc")), (last.clone(), bytes(b))])
            .unwrap()
    };
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let mut reads = Reads {
        root: NormalizedAbsolutePath::new("/repo").unwrap(),
        namespace,
        required: &[
            BaseFile {
                path: "public",
                len: 3,
                sha256: ABC,
            },
            BaseFile {
                path: "private",
                len: 3,
                sha256: ABC,
            },
        ],
        candidates: Vec::new(),
    };
    let public = NeedPathObservations::singleton(first.clone());
    let private = NeedPathObservations::singleton(last.clone());
    reads
        .record(&public, &PathObservationEpoch::empty())
        .unwrap();
    // An existing observation for the second leaf cannot fill the gap.
    reads.record(&private, &after(b"abc")).unwrap();
    assert!(reads.verify_required(&after(b"abc")).is_err());
    assert!(reads.ready(&after(b"abc")).is_err());
    reads.record(&private, &before).unwrap();
    assert!(reads.verify_required(&before).is_err());
    assert!(!reads.ready(&before).unwrap());
    assert!(reads.verify_required(&after(b"abd")).is_err());
    assert!(reads.ready(&after(b"abd")).is_err());
    assert!(reads.ready(&after(b"abc")).unwrap());
    reads.verify_required(&after(b"abc")).unwrap();
}

#[test]
fn locked_shell_pins_match_the_callback_archive() {
    const ROWS: &[[&str; 5]] = &include!("../tests/rust_toolchain_callback_sources.json");
    for file in SHELL_FILES {
        let path = format!("rules_shell-0.6.1/{}", file.path);
        let mut rows = ROWS
            .iter()
            .filter(|row| row[0] == "rules_shell" && row[1] == path);
        let row = rows.next().expect("pinned callback source");
        assert!(rows.next().is_none());
        assert_eq!(row[3], file.sha256);
        assert_eq!(row[4].parse::<usize>().unwrap(), file.len);
    }
}

#[test]
fn locked_shell_read_requires_the_binary_load_chain() {
    check_load_chain(
        SHELL_FILES,
        &[
            ("/repo/shell/private/extensions/sh_configure.bzl", 0),
            ("/repo/shell/sh_binary.bzl", 1),
            ("/repo/shell/private/sh_binary.bzl", 2),
            ("/repo/shell/private/sh_binary.bzl", 2),
            ("/repo/shell/private/sh_executable.bzl", 3),
        ],
    );
}

#[test]
fn locked_apple_read_requires_the_extension_load_chain_before_the_label_read() {
    check_load_chain(
        APPLE_FILES,
        &[
            ("/repo/crosstool/BUILD.toolchains", 0),
            ("/repo/crosstool/setup.bzl", 1),
            ("/repo/crosstool/setup_internal.bzl", 2),
            ("/repo/crosstool/setup_internal.bzl", 2),
            ("/repo/configs/platforms.bzl", 2),
            ("/repo/crosstool/osx_cc_configure.bzl", 3),
        ],
    );
}

#[test]
fn locked_protobuf_read_requires_both_distinct_toolchain_builds() {
    check_load_chain(
        PROTOBUF_FILES,
        &[
            ("/repo/toolchains/BUILD", 0),
            ("/repo/bazel/private/toolchains/prebuilt/BUILD", 0),
            ("/repo/bazel/private/toolchains/prebuilt/BUILD.bazel", 1),
            ("/repo/bazel/private/toolchains/prebuilt/BUILD.bazel", 1),
            ("/repo/bazel/private/toolchains/BUILD.bazel", 2),
        ],
    );
}

#[test]
fn locked_java_read_requires_its_own_toolchains_build() {
    check_load_chain(
        JAVA_FILES,
        &[
            ("/repo/bazel/private/toolchains/BUILD.bazel", 0),
            ("/repo/toolchains/BUILD.bazel", 0),
            ("/repo/toolchains/BUILD", 1),
        ],
    );
}

#[test]
fn locked_python_read_requires_both_extension_sources() {
    check_load_chain(
        PYTHON_FILES,
        &[
            ("/repo/python/extensions/config.bzl", 0),
            ("/repo/python/extensions/python.bzl", 1),
            ("/repo/python/extensions/python.bzl", 1),
            ("/repo/python/private/pythons_hub.bzl", 1),
            ("/repo/python/private/python.bzl", 2),
        ],
    );
}

#[test]
fn locked_kotlin_read_requires_the_internal_build_and_toolchains_module() {
    check_load_chain(
        KOTLIN_FILES,
        &[
            ("/repo/kotlin/BUILD.bazel", 0),
            ("/repo/kotlin/internal/BUILD", 0),
            ("/repo/kotlin/internal/BUILD.bazel", 1),
            ("/repo/kotlin/internal/BUILD.bazel", 1),
            ("/repo/kotlin/internal/opts.bzl", 1),
            ("/repo/kotlin/internal/toolchains.bzl", 2),
        ],
    );
}

#[test]
fn locked_swift_read_requires_the_extension_and_local_configuration_sources() {
    check_load_chain(
        SWIFT_FILES,
        &[
            ("/repo/swift/BUILD", 0),
            ("/repo/swift/extensions.bzl", 1),
            ("/repo/swift/repositories.bzl", 2),
            ("/repo/swift/repositories.bzl", 2),
            ("/repo/swift/internal/swift_autoconfiguration.bzl", 3),
            ("/repo/swift/toolchains/swift_toolchain.bzl", 3),
            ("/repo/swift/internal/feature_names.bzl", 4),
            ("/repo/swift/internal/toolchain_utils.bzl", 5),
        ],
    );
}

#[test]
fn locked_platform_metadata_requires_both_direct_files() {
    check_load_chain(
        METADATA_FILES,
        &[
            ("/repo/rules/license.bzl", 0),
            ("/repo/licenses/rules/license.bzl", 1),
            ("/repo/licenses/providers/license_kind_info.bzl", 1),
            ("/repo/rules/package_metadata.bzl", 2),
            ("/repo/providers/package_metadata_info.bzl", 2),
        ],
    );
}

#[test]
fn locked_python_config_requires_all_four_license_sources() {
    check_load_chain(
        LICENSE_FILES,
        &[
            ("/repo/licenses/rules/license.bzl", 0),
            ("/repo/rules/license.bzl", 1),
            ("/repo/rules/providers.bzl", 2),
            ("/repo/rules_gathering/gathering_providers.bzl", 3),
            ("/repo/rules/providers.bzl", 3),
            ("/repo/rules/license_impl.bzl", 4),
        ],
    );
}

fn check_load_chain(required: &'static [BaseFile], expected: &[(&str, usize)]) {
    use slug_workspace_v2::PathObservationInstanceId;
    let namespace = PathObservationNamespace::Materialization(PathObservationInstanceId::new(7));
    let mut reads = Reads {
        root: NormalizedAbsolutePath::new("/repo").unwrap(),
        namespace,
        required,
        candidates: Vec::new(),
    };
    for &(path, count) in expected {
        let demand = |ns| {
            PathObservationDemand::new(ns, NormalizedAbsolutePath::new(path).unwrap(), FileBytes)
        };
        let prior = reads.candidates.len();
        let foreign = PathObservationNamespace::Materialization(PathObservationInstanceId::new(8));
        reads
            .record(
                &NeedPathObservations::singleton(demand(foreign)),
                &PathObservationEpoch::empty(),
            )
            .unwrap();
        assert_eq!(reads.candidates.len(), prior);
        let demand = demand(namespace);
        let existing = PathObservationEpoch::new([(
            demand.clone(),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(&b"old"[..]))),
        )])
        .unwrap();
        let need = NeedPathObservations::singleton(demand);
        reads.record(&need, &existing).unwrap();
        assert_eq!(reads.candidates.len(), prior);
        reads.record(&need, &PathObservationEpoch::empty()).unwrap();
        assert_eq!(reads.candidates.len(), count);
    }
    assert_eq!(reads.candidates.len(), required.len());
}

#[test]
fn locked_registry_read_requires_fresh_exact_bytes_in_the_issued_namespace() {
    use slug_workspace_v2::PathObservationInstanceId;

    let namespace = PathObservationNamespace::Materialization(PathObservationInstanceId::new(7));
    let demand = |ns, path: &str| {
        PathObservationDemand::new(ns, NormalizedAbsolutePath::new(path).unwrap(), FileBytes)
    };
    let leaf = demand(namespace, "/repo/cpu/BUILD.bazel");
    let result = |d| {
        PathObservationEpoch::new([(
            d,
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                &b"build"[..],
            ))),
        )])
        .unwrap()
    };
    let mut reads = Reads {
        root: NormalizedAbsolutePath::new("/repo").unwrap(),
        namespace,
        required: &[],
        candidates: Vec::new(),
    };
    let paths = NeedPathObservations::singleton(leaf.clone());
    let present = result(leaf.clone());
    reads.record(&paths, &present).unwrap();
    assert!(!reads.present(&present));
    let outside = NeedPathObservations::singleton(demand(namespace, "/repo2/cpu/BUILD.bazel"));
    assert!(
        reads
            .record(&outside, &PathObservationEpoch::empty())
            .is_err()
    );
    reads
        .record(&paths, &PathObservationEpoch::empty())
        .unwrap();
    assert!(reads.present(&present));
    assert!(!reads.present(&result(demand(namespace, "/repo/os/BUILD.bazel"))));
    assert!(!reads.present(&result(demand(
        PathObservationNamespace::Materialization(PathObservationInstanceId::new(8)),
        "/repo/cpu/BUILD.bazel"
    ))));
    assert!(
        !reads.present(
            &PathObservationEpoch::new([(
                leaf,
                PathObservationResult::FileBytes(PathOperationResult::Missing)
            )])
            .unwrap()
        )
    );
}

#[test]
fn locked_registry_read_distinguishes_file_continuation_from_metadata() {
    use slug_workspace_v2::AnchoredResolvedPathObservationKey;
    use slug_workspace_v2::MaterializationPathAnchor;
    use slug_workspace_v2::PathObservationInstanceId;
    use slug_workspace_v2::PathObservationOperation::Lstat;

    let namespace = PathObservationNamespace::Materialization(PathObservationInstanceId::new(1));
    let root = NormalizedAbsolutePath::new("/repo").unwrap();
    let anchor = MaterializationPathAnchor::new(namespace, root.clone()).unwrap();
    let key = AnchoredResolvedPathObservationKey::new(anchor, "/repo/BUILD").unwrap();
    let missing =
        NeedPathObservations::singleton(PathObservationDemand::new(namespace, root.clone(), Lstat));
    let mut reads = Reads {
        root,
        namespace,
        required: &[],
        candidates: Vec::new(),
    };
    let epoch = PathObservationEpoch::empty();
    reads
        .record(&key.prepare_metadata_read(missing.clone()), &epoch)
        .unwrap();
    assert!(reads.candidates.is_empty());
    reads
        .record(&key.prepare_file_read(missing), &epoch)
        .unwrap();
    assert_eq!(
        reads.candidates,
        [PathObservationDemand::new(
            namespace,
            NormalizedAbsolutePath::new("/repo/BUILD").unwrap(),
            FileBytes
        )]
    );
}
