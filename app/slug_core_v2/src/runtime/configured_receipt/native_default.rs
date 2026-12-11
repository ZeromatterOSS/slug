//! Typed native DefaultInfo and FilesToRun payloads, including retained runfiles DAGs.

use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::FilesToRunProvider;
use slug_build_api_v2::ProviderValue;
use slug_build_api_v2::RetainedRunfiles;
use slug_build_api_v2::RunfilesConflictPolicy;
use slug_query_v2::receipt::GraphReceiptDigest;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptLimits;
use slug_query_v2::receipt::GraphReceiptValue;

use super::CqueryCommandEvaluation;
use super::CqueryReceiptFailure;
use super::CqueryReceiptSection;
use super::ReceiptResult;
use super::ProviderOmissions;
use super::ReceiptConfigurations;
use super::Written;
use super::artifact_depsets::ArtifactDepsets;
use super::write_artifact;
use super::write_crate_file;
use super::write_provider_identity;

pub(super) const SECTION: &str = "selected_native_default_payloads";
// Distinguish the packed provider rows from the original format (tag 1).
// Auxiliary depset definitions retain tags 2 and 3.
const PROVIDER_ROW: u16 = 4;
#[path = "runfiles_auxiliary.rs"]
mod auxiliary;
use auxiliary::RunfilesAuxiliary;

#[derive(Debug)]
pub(super) struct NativeDefaultReceipt {
    pub(super) digest: GraphReceiptDigest,
    pub(super) projected: usize,
    pub(super) auxiliary_unprojected: usize,
    pub(super) artifact_provenance_unprojected: usize,
    pub(super) wrappers_unprojected: usize,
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
            super::TOPOLOGY_NODES + auxiliary::MAX_NODES,
            visits,
            bytes,
            20,
        ),
    )?;
    let mut auxiliary = RunfilesAuxiliary::new()
        .map_err(|cause| CqueryReceiptFailure::section(SECTION, cause))?;
    let mut projected = 0;
    let mut auxiliary_unprojected = 0;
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
                .flat_map(|info| [info.default_runfiles(), info.data_runfiles()])
                .chain(files.support.iter().map(|support| &support.runfiles));
            if let Err(reason) = auxiliary.admit(runfiles) {
                auxiliary.rollback(checkpoint);
                auxiliary_unprojected += 1;
                omissions.record(node, slot, identity, reason);
                continue;
            }
            let native_roots = default
                .into_iter()
                .flat_map(|info| {
                    [
                        info.files(),
                        &info.default_runfiles().files,
                        &info.data_runfiles().files,
                    ]
                })
                .chain(std::iter::once(files.files()))
                .chain(files.support.iter().map(|support| &support.runfiles.files));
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
            let artifact_omission = if direct_artifacts
                .any(|artifact| matches!(artifact, AnalysisArtifact::WorkspaceStatus(_)))
            {
                Some("native_default_workspace_status_artifact")
            } else if !artifacts.admit_native_roots(native_roots).map_err(|cause| {
                artifacts.registration_failure(CqueryReceiptFailure::section(SECTION, cause))
            })? {
                Some("native_default_depset_artifact_provenance")
            } else {
                None
            };
            if let Some(reason) = artifact_omission {
                auxiliary.rollback(checkpoint);
                artifact_provenance_unprojected += 1;
                omissions.record(node, slot, identity, reason);
                continue;
            }
            writer.record(PROVIDER_ROW, |row| {
                let node = u32::try_from(node)
                    .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                let slot = u32::try_from(slot)
                    .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                row.field(1, |value| {
                    value.bytes_parts([&node.to_be_bytes(), &slot.to_be_bytes()])
                })?;
                row.field(2, |value| write_provider_identity(value, identity))?;
                row.field(3, |value| {
                    let Some(info) = default else {
                        return value.absent();
                    };
                    value.present(|value| {
                        value.record(1, |row| {
                            row.field(1, |value| artifacts.write_root(value, info.files()))?;
                            row.field(2, |value| {
                                write_runfiles(
                                    value,
                                    info.default_runfiles(),
                                    artifacts,
                                    &auxiliary,
                                )
                            })?;
                            row.field(3, |value| {
                                write_runfiles(value, info.data_runfiles(), artifacts, &auxiliary)
                            })
                        })
                    })
                })?;
                row.field(4, |value| {
                    write_files_to_run(value, files, configurations, artifacts, &auxiliary)
                })
            })?;
            projected += 1;
        }
    }
    writer.write(|writer| auxiliary.write_definitions(writer, configurations))?;
    Ok(NativeDefaultReceipt {
        digest: writer.finish()?,
        projected,
        auxiliary_unprojected,
        artifact_provenance_unprojected,
        wrappers_unprojected,
    })
}

fn write_runfiles(
    value: GraphReceiptValue<'_>,
    runfiles: &RetainedRunfiles,
    artifacts: &mut ArtifactDepsets,
    auxiliary: &RunfilesAuxiliary,
) -> Written {
    let roots = [
        artifacts.register(&runfiles.files)?,
        auxiliary.symlink_id(&runfiles.symlinks)?,
        auxiliary.symlink_id(&runfiles.root_symlinks)?,
        auxiliary.empty_name_id(&runfiles.empty_filenames)?,
    ];
    write_runfiles_frame(
        value,
        roots,
        runfiles.conflict_policy,
        runfiles.repository_prefix.as_str(),
    )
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
    let policy = match conflict_policy {
        RunfilesConflictPolicy::Warn => 1,
        RunfilesConflictPolicy::Error => 2,
    };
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
    artifacts: &mut ArtifactDepsets,
    auxiliary: &RunfilesAuxiliary,
) -> Written {
    value.record(1, |row| {
        row.field(1, |value| artifacts.write_root(value, files.files()))?;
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
                        write_runfiles(value, &support.runfiles, artifacts, auxiliary)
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
