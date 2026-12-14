//! Typed native DefaultInfo and FilesToRun payloads, including retained runfiles DAGs.

use std::fmt::Write as _;

use slug_analysis_v2::ConfiguredNodeKind;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::DefaultInfo;
use slug_build_api_v2::FilesToRunProvider;
use slug_build_api_v2::ProviderValue;
use slug_build_api_v2::RetainedRunfiles;
use slug_build_api_v2::RunfilesConflictPolicy;
use slug_query_v2::receipt::GRAPH_RECEIPT_VERSION;
use slug_query_v2::receipt::GraphReceiptDigest;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptLimits;
use slug_query_v2::receipt::GraphReceiptValue;

use super::CqueryCommandEvaluation;
use super::CqueryReceiptFailure;
use super::CqueryReceiptSection;
use super::ProviderOmissions;
use super::ReceiptConfigurations;
use super::ReceiptResult;
use super::Written;
use super::artifact_depsets::ArtifactDepsets;
use super::write_artifact;
use super::write_crate_file;
use super::write_provider_identity;

pub(super) const SECTION: &str = "selected_native_default_payloads";
// Distinguish the packed provider rows from the original format (tag 1).
// Auxiliary depset definitions retain tags 2 and 3.
const PROVIDER_ROW: u16 = 4;
const SCALAR_PROVIDER_ROW: u16 = 5;
#[path = "runfiles_auxiliary.rs"]
mod auxiliary;
use auxiliary::AuxiliaryReason;
use auxiliary::RunfilesAuxiliary;

#[derive(Debug)]
pub(super) struct NativeDefaultReceipt {
    pub(super) digest: GraphReceiptDigest,
    pub(super) projected: usize,
    pub(super) auxiliary_unprojected: usize,
    pub(super) artifact_provenance_unprojected: usize,
    pub(super) wrappers_unprojected: usize,
    auxiliary_omissions: AuxiliaryOmissions,
}

#[derive(Debug)]
struct AuxiliaryOmission {
    count: usize,
    node: usize,
    slot: usize,
    view: &'static str,
    field: &'static str,
    usage: [usize; 4],
}

#[derive(Debug, Default)]
struct AuxiliaryOmissions([Option<AuxiliaryOmission>; AuxiliaryReason::ALL.len()]);

impl NativeDefaultReceipt {
    pub(super) fn complete_digest(&self) -> Option<&[u8; 32]> {
        (self.auxiliary_unprojected == 0
            && self.artifact_provenance_unprojected == 0
            && self.wrappers_unprojected == 0)
            .then_some(&self.digest.sha256)
    }

    pub(super) fn write_auxiliary_omissions(&self, stderr: &mut String) {
        if self.auxiliary_unprojected == 0 {
            return;
        }
        let start = stderr.len();
        write!(
            stderr,
            r#"{{"slug_graph_native_default_auxiliary":{{"version":{GRAPH_RECEIPT_VERSION},"verb":"cquery","reasons":{{"#,
        )
        .unwrap();
        let mut separator = "";
        for (reason, first) in AuxiliaryReason::ALL
            .into_iter()
            .zip(&self.auxiliary_omissions.0)
        {
            let Some(first) = first else { continue };
            let AuxiliaryOmission {
                count,
                node,
                slot,
                view,
                field,
                usage,
            } = first;
            let reason = reason.name();
            let [links, empty_names, occurrences, work_remaining] = *usage;
            write!(
                stderr,
                r#"{separator}"{reason}":{{"count":{count},"node":{node},"slot":{slot},"view":"{view}","field":"{field}","usage":[{links},{empty_names},{occurrences},{work_remaining}]}}"#,
            )
            .unwrap();
            separator = ",";
        }
        writeln!(stderr, "}}}}}}").unwrap();
        debug_assert!(stderr.len() - start <= 1024);
    }
}

pub(super) fn capture(
    evaluation: &CqueryCommandEvaluation,
    configurations: &mut ReceiptConfigurations,
    artifacts: &mut ArtifactDepsets,
    visits: usize,
    bytes: usize,
    omissions: &mut ProviderOmissions,
) -> ReceiptResult<NativeDefaultReceipt> {
    let mut writer = CqueryReceiptSection::new(
        SECTION,
        GraphReceiptLimits::new(
            super::TOPOLOGY_NODES + auxiliary::WRITER_AUXILIARY_ROWS,
            visits,
            bytes,
            20,
        ),
    )?;
    let mut auxiliary =
        RunfilesAuxiliary::new().map_err(|cause| CqueryReceiptFailure::section(SECTION, cause))?;
    let mut projected = 0;
    let mut auxiliary_unprojected = 0;
    let mut auxiliary_omissions = AuxiliaryOmissions::default();
    let mut artifact_provenance_unprojected = 0;
    let mut wrappers_unprojected = 0;
    for (node, analysis) in evaluation.analyses().enumerate() {
        // Native Alias nodes forward the actual node's provider values. The
        // row binds the alias's selected index without changing artifact owners.
        for (slot, (identity, provider)) in analysis.providers().iter().enumerate() {
            let (default, files) = match provider {
                ProviderValue::DefaultInfo(info) => (Some(info), info.files_to_run()),
                ProviderValue::FilesToRunProvider(files) => (None, files),
                ProviderValue::Occurrence(_)
                    if identity.is_builtin("DefaultInfo")
                        || identity.is_builtin("FilesToRunProvider") =>
                {
                    wrappers_unprojected += 1;
                    omissions.record(node, slot, identity, "native_default_wrapper");
                    continue;
                }
                _ => continue,
            };
            let checkpoint = auxiliary.checkpoint();
            let runfiles = default
                .into_iter()
                .flat_map(|info| {
                    [
                        ("default_runfiles", info.default_runfiles()),
                        ("data_runfiles", info.data_runfiles()),
                    ]
                })
                .chain(
                    files
                        .support
                        .iter()
                        .map(|support| ("support", &support.runfiles)),
                );
            if let Err((view, field, reason)) = auxiliary.admit(runfiles) {
                let first =
                    auxiliary_omissions.0[reason as usize].get_or_insert(AuxiliaryOmission {
                        count: 0,
                        node,
                        slot,
                        view,
                        field,
                        usage: auxiliary.usage(),
                    });
                first.count += 1;
                auxiliary.rollback(checkpoint);
                auxiliary_unprojected += 1;
                omissions.record(node, slot, identity, reason.name());
                continue;
            }
            let mut direct_artifacts =
                files
                    .executable()
                    .into_iter()
                    .chain(files.support.iter().flat_map(|support| {
                        [
                            Some(&support.tree),
                            Some(&support.input_manifest),
                            support.manifest.as_ref(),
                            support.repo_mapping_manifest.as_ref(),
                        ]
                        .into_iter()
                        .flatten()
                    }));
            let roots = if direct_artifacts
                .any(|artifact| matches!(artifact, AnalysisArtifact::WorkspaceStatus(_)))
            {
                Err("native_default_workspace_status_artifact")
            } else {
                NativeRoots::admit(artifacts, default, files)
                    .map_err(|cause| {
                        artifacts
                            .registration_failure(CqueryReceiptFailure::section(SECTION, cause))
                    })?
                    .ok_or("native_default_depset_artifact_provenance")
            };
            let roots = match roots {
                Ok(roots) => roots,
                Err(reason) => {
                    auxiliary.rollback(checkpoint);
                    artifact_provenance_unprojected += 1;
                    omissions.record(node, slot, identity, reason);
                    continue;
                }
            };
            let native_identity = if default.is_some() {
                "DefaultInfo"
            } else {
                "FilesToRunProvider"
            };
            let compact = singleton_executable_reference(files)
                .filter(|_| identity.is_builtin(native_identity));
            let tag = if compact.is_some() {
                SCALAR_PROVIDER_ROW
            } else {
                PROVIDER_ROW
            };
            let written = writer.record(tag, |row| {
                let node = u32::try_from(node)
                    .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                let slot = u32::try_from(slot)
                    .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                if let Some(executable) = compact {
                    let default = default
                        .map(|info| {
                            let [files, default_runfiles, data_runfiles] = roots.default_files();
                            Ok::<_, GraphReceiptError>((
                                files,
                                [
                                    runfiles_frame(
                                        info.default_runfiles(),
                                        default_runfiles,
                                        &auxiliary,
                                    )?,
                                    runfiles_frame(
                                        info.data_runfiles(),
                                        data_runfiles,
                                        &auxiliary,
                                    )?,
                                ],
                            ))
                        })
                        .transpose()?;
                    return row.field(1, |value| {
                        write_scalar_provider(
                            value,
                            [node, slot],
                            roots.files_to_run,
                            executable,
                            default,
                        )
                    });
                }
                row.field(1, |value| {
                    value.bytes_parts([&node.to_be_bytes(), &slot.to_be_bytes()])
                })?;
                row.field(2, |value| write_provider_identity(value, identity))?;
                row.field(3, |value| {
                    let Some(info) = default else {
                        return value.absent();
                    };
                    let [files, default_runfiles, data_runfiles] = roots.default_files();
                    value.present(|value| {
                        value.record(1, |row| {
                            row.field(1, |value| value.u32(files))?;
                            row.field(2, |value| {
                                write_runfiles(
                                    value,
                                    info.default_runfiles(),
                                    default_runfiles,
                                    &auxiliary,
                                )
                            })?;
                            row.field(3, |value| {
                                write_runfiles(
                                    value,
                                    info.data_runfiles(),
                                    data_runfiles,
                                    &auxiliary,
                                )
                            })
                        })
                    })
                })?;
                row.field(4, |value| {
                    write_files_to_run(value, files, configurations, &roots, &auxiliary)
                })
            });
            written.map_err(|failure| writer_phase(failure, "provider writer"))?;
            if matches!(analysis.kind(), ConfiguredNodeKind::SourceFile)
                && analysis.key().configured_target().is_none()
                && identity.is_builtin("DefaultInfo")
                && compact == Some(true)
                && let Some(default) = default
                && default.files().node_identity() == files.files().node_identity()
                && matches!(files.executable(), Some(AnalysisArtifact::Source(label))
                    if label == analysis.key().label())
            {
                artifacts.mark_selected_source(files.files());
            }
            projected += 1;
        }
    }
    writer
        .write(|writer| auxiliary.write_definitions(writer, configurations))
        .map_err(|failure| writer_phase(failure, "auxiliary writer"))?;
    Ok(NativeDefaultReceipt {
        digest: writer.finish()?,
        projected,
        auxiliary_unprojected,
        artifact_provenance_unprojected,
        wrappers_unprojected,
        auxiliary_omissions,
    })
}

/// Local coordinates for the exact provider row whose roots were admitted.
struct NativeRoots {
    default: [Option<u32>; 3],
    files_to_run: u32,
    support: Option<u32>,
}

impl NativeRoots {
    fn admit(
        artifacts: &mut ArtifactDepsets,
        default: Option<&DefaultInfo>,
        files: &FilesToRunProvider,
    ) -> Result<Option<Self>, GraphReceiptError> {
        let roots = artifacts.admit_native_roots([
            default.map(DefaultInfo::files),
            default.map(|info| &info.default_runfiles().files),
            default.map(|info| &info.data_runfiles().files),
            Some(files.files()),
            files
                .support
                .as_ref()
                .map(|support| &support.runfiles.files),
        ])?;
        Ok(roots.map(
            |[
                files,
                default_runfiles,
                data_runfiles,
                files_to_run,
                support,
            ]| Self {
                default: [files, default_runfiles, data_runfiles],
                files_to_run: files_to_run.expect("admitted FilesToRun files"),
                support,
            },
        ))
    }

    fn default_files(&self) -> [u32; 3] {
        self.default
            .map(|id| id.expect("admitted DefaultInfo root"))
    }
}

fn writer_phase(failure: CqueryReceiptFailure, phase: &'static str) -> CqueryReceiptFailure {
    if let Some(("writer", used, limit)) = failure.visits {
        failure.with_visits(phase, (used, limit))
    } else {
        failure
    }
}

/// On the compact path an executable names the sole direct File of
/// files_to_run.files in the shared artifact-depset section. Use the actual
/// stored singleton occurrence, not structural equality to a distinct File.
fn singleton_executable_reference(files: &FilesToRunProvider) -> Option<bool> {
    if files.support.is_some() {
        return None;
    }
    let Some(executable) = files.executable() else {
        return Some(false);
    };
    let stored = files.executable_file()?;
    let AnalysisValueKind::Artifact(file) = stored.kind() else {
        return None;
    };
    (stored.original_origin().is_none() && std::ptr::eq(file, executable)).then_some(true)
}

type RunfilesFrame<'a> = ([u32; 4], RunfilesConflictPolicy, &'a str);

fn runfiles_frame<'a>(
    runfiles: &'a RetainedRunfiles,
    files: u32,
    auxiliary: &RunfilesAuxiliary,
) -> Result<RunfilesFrame<'a>, GraphReceiptError> {
    Ok((
        [
            files,
            auxiliary.symlink_id(&runfiles.symlinks)?,
            auxiliary.symlink_id(&runfiles.root_symlinks)?,
            auxiliary.empty_name_id(&runfiles.empty_filenames)?,
        ],
        runfiles.conflict_policy,
        runfiles.repository_prefix.as_str(),
    ))
}

fn runfiles_policy(policy: RunfilesConflictPolicy) -> u8 {
    match policy {
        RunfilesConflictPolicy::Warn => 1,
        RunfilesConflictPolicy::Error => 2,
    }
}

fn write_scalar_provider(
    value: GraphReceiptValue<'_>,
    [node, slot]: [u32; 2],
    files_to_run: u32,
    executable: bool,
    default: Option<(u32, [RunfilesFrame<'_>; 2])>,
) -> Written {
    let common = [node, slot, files_to_run].map(u32::to_be_bytes);
    let executable = u8::from(executable);
    let Some((
        files,
        [
            (default_roots, default_policy, default_prefix),
            (data_roots, data_policy, data_prefix),
        ],
    )) = default
    else {
        // FilesToRun, no support.
        return value.bytes_parts([&[2, executable], common.as_flattened()]);
    };
    let prefix_length = |prefix: &str| {
        u32::try_from(prefix.len()).map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))
    };
    let lengths =
        [prefix_length(default_prefix)?, prefix_length(data_prefix)?].map(u32::to_be_bytes);
    // DefaultInfo with no support: the ordered roots and policy of each
    // runfiles view follow the file ordinals. Explicit lengths separate the
    // two variable prefixes without copying either.
    value.bytes_parts([
        &[
            1,
            executable,
            runfiles_policy(default_policy),
            runfiles_policy(data_policy),
        ],
        common.as_flattened(),
        &files.to_be_bytes(),
        default_roots.map(u32::to_be_bytes).as_flattened(),
        data_roots.map(u32::to_be_bytes).as_flattened(),
        lengths.as_flattened(),
        default_prefix.as_bytes(),
        data_prefix.as_bytes(),
    ])
}

fn write_runfiles(
    value: GraphReceiptValue<'_>,
    runfiles: &RetainedRunfiles,
    files: u32,
    auxiliary: &RunfilesAuxiliary,
) -> Written {
    let (roots, policy, repository_prefix) = runfiles_frame(runfiles, files, auxiliary)?;
    write_runfiles_frame(value, roots, policy, repository_prefix)
}

fn write_runfiles_frame(
    value: GraphReceiptValue<'_>,
    roots: [u32; 4],
    conflict_policy: RunfilesConflictPolicy,
    repository_prefix: &str,
) -> Written {
    // The frame retains the four ordered root ordinals and conflict policy.
    // Its outer byte length bounds the remaining repository prefix.
    let roots = roots.map(u32::to_be_bytes);
    let policy = runfiles_policy(conflict_policy);
    value.bytes_parts([
        roots.as_flattened(),
        &[policy],
        repository_prefix.as_bytes(),
    ])
}

fn write_native_artifact(
    value: GraphReceiptValue<'_>,
    artifact: &AnalysisArtifact,
    configurations: &mut ReceiptConfigurations,
) -> Written {
    // Reuse the lossless regular-File representation. Other output kinds
    // retain their complete typed record, including the declared kind.
    match artifact {
        AnalysisArtifact::Derived { output, .. } if output.kind() != ActionOutputKind::File => {
            write_artifact(value, artifact, configurations)
        }
        _ => write_crate_file(value, artifact, configurations),
    }
}

fn write_optional_artifact(
    value: GraphReceiptValue<'_>,
    artifact: Option<&AnalysisArtifact>,
    configurations: &mut ReceiptConfigurations,
) -> Written {
    match artifact {
        Some(artifact) => {
            value.present(|value| write_native_artifact(value, artifact, configurations))
        }
        None => value.absent(),
    }
}

fn write_files_to_run(
    value: GraphReceiptValue<'_>,
    files: &FilesToRunProvider,
    configurations: &mut ReceiptConfigurations,
    roots: &NativeRoots,
    auxiliary: &RunfilesAuxiliary,
) -> Written {
    value.record(1, |row| {
        row.field(1, |value| value.u32(roots.files_to_run))?;
        row.field(2, |value| {
            write_optional_artifact(value, files.executable(), configurations)
        })?;
        row.field(3, |value| {
            let Some(support) = &files.support else {
                return value.absent();
            };
            value.present(|value| {
                value.record(1, |row| {
                    row.field(1, |value| {
                        write_runfiles(
                            value,
                            &support.runfiles,
                            roots.support.expect("admitted runfiles support root"),
                            auxiliary,
                        )
                    })?;
                    row.field(2, |value| {
                        write_native_artifact(value, &support.tree, configurations)
                    })?;
                    row.field(3, |value| {
                        write_native_artifact(value, &support.input_manifest, configurations)
                    })?;
                    row.field(4, |value| {
                        write_optional_artifact(value, support.manifest.as_ref(), configurations)
                    })?;
                    row.field(5, |value| {
                        write_optional_artifact(
                            value,
                            support.repo_mapping_manifest.as_ref(),
                            configurations,
                        )
                    })?;
                    row.field(6, |value| {
                        let fixed = support.launch_environment.declared_fixed();
                        value.sequence(fixed.len(), |items| {
                            for (name, value) in fixed {
                                items.item(|field| {
                                    field.record(1, |row| {
                                        row.field(1, |field| field.text(name))?;
                                        row.field(2, |field| field.text(value))
                                    })
                                })?;
                            }
                            Ok(())
                        })
                    })?;
                    row.field(7, |value| {
                        let inherited = support.launch_environment.inherited().iter();
                        value.sequence(inherited.len(), |items| {
                            for name in inherited {
                                items.item(|value| value.text(name))?;
                            }
                            Ok(())
                        })
                    })
                })
            })
        })
    })
}

#[test]
fn native_default_scalar_requires_an_exact_executable_reference() {
    use slug_build_api_v2::DefaultInfo;
    use slug_identity_v2::CanonicalLabel;

    let artifact = AnalysisArtifact::Source(CanonicalLabel::parse("@@//pkg:file").unwrap());
    let default = DefaultInfo::from_file_target(artifact.clone());
    assert_eq!(
        singleton_executable_reference(default.files_to_run()),
        Some(true)
    );
    assert_eq!(
        singleton_executable_reference(&FilesToRunProvider::empty()),
        Some(false)
    );
    // Even an independently stored equal artifact is outside the compact
    // occurrence proof. The full provider writer handles it.
    let mut files = default.into_files_to_run();
    files.set_executable(Some(artifact));
    assert_eq!(singleton_executable_reference(&files), None);
}

#[test]
fn native_default_scalar_retains_root_roles_prefix_boundaries_and_executable_presence() {
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    fn digest(
        visits: usize,
        coordinate: [u32; 2],
        files: u32,
        executable: bool,
        default: Option<(u32, [RunfilesFrame<'_>; 2])>,
    ) -> Result<GraphReceiptDigest, GraphReceiptError> {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            SECTION,
            GraphReceiptLimits::new(1, visits, 1024, 20),
        )?;
        writer.record(SCALAR_PROVIDER_ROW, |row| {
            row.field(1, |value| {
                write_scalar_provider(value, coordinate, files, executable, default)
            })
        })?;
        writer.finish()
    }

    let default = ([5, 6, 7, 8], RunfilesConflictPolicy::Warn, "x");
    let data = ([9, 10, 11, 12], RunfilesConflictPolicy::Error, "yz");
    let config = Some((4, [default, data]));
    let original = digest(3, [1, 2], 3, true, config).unwrap();
    assert_eq!(original.visits, 3);
    assert_eq!(
        digest(2, [1, 2], 3, true, config).unwrap_err(),
        GraphReceiptError::Limit(GraphReceiptLimit::Visits),
    );
    for changed in [
        digest(3, [2, 1], 3, true, config),
        digest(3, [1, 2], 4, true, config),
        digest(3, [1, 2], 3, false, config),
        digest(3, [1, 2], 3, true, None),
        digest(3, [1, 2], 3, true, Some((4, [data, default]))),
        digest(
            3,
            [1, 2],
            3,
            true,
            Some((4, [(default.0, default.1, "xy"), (data.0, data.1, "z")])),
        ),
    ] {
        assert_ne!(changed.unwrap().sha256, original.sha256);
    }
}

#[test]
fn runfiles_reference_frame_preserves_exact_roots_and_fixed_visit_debit() {
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    fn digest(
        visits: usize,
        roots: [u32; 4],
        policy: RunfilesConflictPolicy,
        prefix: &str,
    ) -> Result<GraphReceiptDigest, GraphReceiptError> {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            SECTION,
            GraphReceiptLimits::new(1, visits, 1024, 20),
        )?;
        writer.record(PROVIDER_ROW, |row| {
            row.field(1, |value| {
                write_runfiles_frame(value, roots, policy, prefix)
            })
        })?;
        writer.finish()
    }

    let roots = [0, 265, 17, 265];
    let policy = RunfilesConflictPolicy::Warn;
    let baseline = digest(3, roots, policy, "_main").unwrap();
    assert_eq!(baseline.visits, 3);
    assert_eq!(
        digest(2, roots, policy, "_main").unwrap_err(),
        GraphReceiptError::Limit(GraphReceiptLimit::Visits),
    );
    assert_eq!(
        digest(3, roots, policy, "_main").unwrap().sha256,
        baseline.sha256
    );
    for slot in 0..roots.len() {
        let mut changed = roots;
        changed[slot] ^= 256;
        assert_ne!(
            digest(3, changed, policy, "_main").unwrap().sha256,
            baseline.sha256
        );
    }
    assert_ne!(
        digest(3, roots, RunfilesConflictPolicy::Error, "_main")
            .unwrap()
            .sha256,
        baseline.sha256,
    );
    assert_ne!(
        digest(3, roots, policy, "_main2").unwrap().sha256,
        baseline.sha256
    );
}
