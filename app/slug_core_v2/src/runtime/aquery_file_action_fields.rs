//! Supplemental fields from the ordinary Aquery renderers. The declaration
//! receipt supplies owner, configuration, output and exact input identities.

use std::sync::Arc;

use slug_analysis_v2::ConfiguredBuildInfoActionView;
use slug_analysis_v2::ConfiguredRunfilesSupportActionView;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ActionOutputMetadata;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::BuildInfoTransformKind;
use slug_build_api_v2::RunfilesConflictPolicy;
use slug_build_api_v2::RunfilesLayout;
use slug_build_api_v2::RunfilesLayoutDiagnostic;
use slug_build_api_v2::RunfilesLayoutTarget;
use slug_build_api_v2::RunfilesSupport;
use slug_build_api_v2::RunfilesSupportActionSpec;
use slug_build_api_v2::RunfilesSymlinkMode;
use slug_build_api_v2::SymlinkSpec;
use slug_build_api_v2::SymlinkTarget;
use slug_configuration_v2::RetainedActionEnvironment;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptWriter;
use slug_query_v2::receipt::WrittenGraphValue;

use super::aquery_spawn_fields::pairs;
use super::aquery_spawn_fields::texts;
use super::configured_receipt::write_label;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum FileActionOmission {
    ManifestContents,
    SymlinkTreeInheritedEnvironment,
    RunfilesTree {
        layout_unprojected: bool,
        inherits_launch_values: bool,
    },
    BuildInfoCallback,
}

/// One retained support owner lets later actions link the already-written
/// exact SourceSymlinkManifest layout without constructing a second layout.
#[derive(Default)]
pub(super) struct ManifestLayoutReceipt {
    source: Option<(Arc<RunfilesSupport>, u32)>,
    refusal: Option<&'static str>,
}

impl ManifestLayoutReceipt {
    pub(super) fn take_refusal(&mut self) -> Option<&'static str> {
        self.refusal.take()
    }

    fn note_byte_refusal(&mut self, error: &GraphReceiptError, site: &'static str) {
        if matches!(error, GraphReceiptError::Limit(GraphReceiptLimit::Bytes)) {
            self.refusal = Some(site);
        }
    }

    fn remember(&mut self, support: &Arc<RunfilesSupport>, ordinal: u32) {
        self.source = Some((Arc::clone(support), ordinal));
    }

    fn ordinal_for(&self, support: &Arc<RunfilesSupport>) -> Option<u32> {
        let (source, ordinal) = self.source.as_ref()?;
        Arc::ptr_eq(source, support).then_some(*ordinal)
    }

    fn write_link(
        &self,
        value: GraphReceiptValue<'_>,
        support: &Arc<RunfilesSupport>,
    ) -> Result<WrittenGraphValue, GraphReceiptError> {
        match self.ordinal_for(support) {
            Some(ordinal) => value.present(|value| value.u32(ordinal)),
            None => value.absent(),
        }
    }
}

/// All inputs come from the checked ordinary rendering pass. The caller keeps
/// a receipt refusal separate from the ordinary rendering result and publishes
/// the receipt only after that render succeeds.
pub(super) enum FileActionFields<'a> {
    Write {
        contents: &'a [u8],
        is_executable: bool,
    },
    Symlink(&'a SymlinkSpec),
    /// A checked Solib uses only its declared library and output.
    Solib,
    Runfiles {
        view: ConfiguredRunfilesSupportActionView<'a>,
        /// Exact manifest bytes before its text widening or Base64 encoding.
        /// `None` means the ordinary command did not request the contents.
        rendered_contents: Option<&'a [u8]>,
        /// The SourceSymlinkManifest's accepted, typed logical layout.
        layout: Option<&'a RunfilesLayout<'a>>,
    },
    BuildInfo(ConfiguredBuildInfoActionView<'a>),
}

/// `ordinal` joins the declaration receipt before family/mnemonic filtering.
/// A Symlink's input slot is the exact sole slot emitted by `visit_action_inputs`.
pub(super) fn write_file_action_fields(
    writer: &mut GraphReceiptWriter,
    ordinal: u32,
    fields: FileActionFields<'_>,
    manifest_layout: &mut ManifestLayoutReceipt,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
) -> Result<Option<FileActionOmission>, GraphReceiptError> {
    use FileActionOmission::*;
    let omission = match fields {
        FileActionFields::Write {
            contents,
            is_executable,
        } => {
            writer.record(2, |row| {
                row.field(1, |value| value.u32(ordinal))?;
                row.field(2, |value| value.bytes(contents))?;
                row.field(3, |value| value.boolean(is_executable))
            })?;
            None
        }
        FileActionFields::Symlink(spec) => {
            writer.record(3, |row| {
                row.field(1, |value| value.u32(ordinal))?;
                row.field(2, |value| match spec.target() {
                    SymlinkTarget::Artifact {
                        require_executable,
                        use_exec_root_for_source,
                        ..
                    } => value.record(1, |row| {
                        row.field(1, |value| value.u32(0))?;
                        row.field(2, |value| value.boolean(*require_executable))?;
                        row.field(3, |value| value.boolean(*use_exec_root_for_source))
                    }),
                    SymlinkTarget::AbsolutePath { target } => {
                        value.record(2, |row| row.field(1, |value| value.text(target.as_str())))
                    }
                })?;
                row.field(3, |value| match spec.progress_message() {
                    Some(message) => value.present(|value| value.text(message)),
                    None => value.absent(),
                })
            })?;
            None
        }
        FileActionFields::Runfiles {
            view,
            rendered_contents,
            layout,
        } => match view.spec() {
            RunfilesSupportActionSpec::RepoMappingManifest {
                workspace_name,
                emit_compact_repo_mapping,
                ..
            } => {
                writer.record(4, |row| {
                    row.field(1, |value| value.u32(ordinal))?;
                    row.field(2, |value| value.text(workspace_name.as_str()))?;
                    row.field(3, |value| value.boolean(*emit_compact_repo_mapping))?;
                    row.field(4, |value| value.boolean(false))?;
                    row.field(5, |value| write_manifest_contents(value, rendered_contents))
                })?;
                rendered_contents.is_none().then_some(ManifestContents)
            }
            RunfilesSupportActionSpec::SourceSymlinkManifest {
                support, remotable, ..
            } => {
                if rendered_contents.is_some() != layout.is_some()
                    || layout
                        .is_some_and(|layout| !std::ptr::eq(layout.support(), support.as_ref()))
                {
                    return Err(GraphReceiptError::Unsupported(
                        "source manifest layout loan",
                    ));
                }
                writer.record(5, |row| {
                    row.field(1, |value| value.u32(ordinal))?;
                    row.field(2, |value| value.boolean(*remotable))?;
                    row.field(3, |value| value.boolean(false))?;
                    row.field(4, |value| write_manifest_contents(value, rendered_contents))
                        .inspect_err(|error| {
                            manifest_layout
                                .note_byte_refusal(error, "source_manifest_raw_byte_limit")
                        })?;
                    row.field(5, |value| match layout {
                        Some(layout) => {
                            value.present(|value| write_runfiles_layout(value, layout, coordinate))
                        }
                        None => value.absent(),
                    })
                    .inspect_err(|error| {
                        manifest_layout
                            .note_byte_refusal(error, "source_manifest_layout_byte_limit")
                    })
                })?;
                if layout.is_some() {
                    manifest_layout.remember(support, ordinal);
                }
                rendered_contents.is_none().then_some(ManifestContents)
            }
            RunfilesSupportActionSpec::SymlinkTree {
                support,
                environment,
                mode,
                ..
            } => {
                writer.record(6, |row| {
                    reject_tree_contents(rendered_contents)?;
                    row.field(1, |value| value.u32(ordinal))?;
                    row.field(2, |value| {
                        value.u32(match mode {
                            RunfilesSymlinkMode::Create => 1,
                        })
                    })?;
                    row.field(3, |value| write_runfiles_environment(value, environment))?;
                    let execution_properties = &view
                        .context()
                        .platform_fact()
                        .expect("validated effective execution platform")
                        .exec_properties;
                    row.field(4, |value| {
                        pairs(
                            value,
                            execution_properties
                                .iter()
                                .map(|(key, value)| (key.as_str(), value.as_str())),
                        )
                    })?;
                    row.field(5, |value| manifest_layout.write_link(value, support))
                })?;
                (environment.inherited().iter().len() != 0)
                    .then_some(SymlinkTreeInheritedEnvironment)
            }
            RunfilesSupportActionSpec::RunfilesTree { support, .. } => {
                writer.record(7, |row| {
                    reject_tree_contents(rendered_contents)?;
                    row.field(1, |value| value.u32(ordinal))?;
                    row.field(2, |value| value.text(&support.runfiles.repository_prefix))?;
                    row.field(3, |value| {
                        value.u32(match support.runfiles.conflict_policy {
                            RunfilesConflictPolicy::Warn => 1,
                            RunfilesConflictPolicy::Error => 2,
                        })
                    })?;
                    // These are retained launch channels, separate from the
                    // SymlinkTree action's environment and live client values.
                    row.field(4, |value| {
                        write_runfiles_environment(value, &support.launch_environment)
                    })?;
                    row.field(5, |value| manifest_layout.write_link(value, support))
                })?;
                let layout_unprojected = manifest_layout.ordinal_for(support).is_none();
                let inherits_launch_values =
                    support.launch_environment.inherited().iter().len() != 0;
                (layout_unprojected || inherits_launch_values).then_some(RunfilesTree {
                    layout_unprojected,
                    inherits_launch_values,
                })
            }
        },
        FileActionFields::Solib => {
            writer.record(10, |row| row.field(1, |value| value.u32(ordinal)))?;
            None
        }
        FileActionFields::BuildInfo(view) => {
            let spec = view.spec();
            let pinned_renderer = view.has_pinned_bazel_9_2_cc_renderer();
            let properties = &view
                .context()
                .platform_fact()
                .expect("checked effective platform")
                .exec_properties;
            writer.record(8, |row| {
                row.field(1, |value| value.u32(ordinal))?;
                row.field(2, |value| {
                    value.u32(match spec.kind() {
                        BuildInfoTransformKind::Info => 1,
                        BuildInfoTransformKind::Version => 2,
                    })
                })?;
                row.field(3, |value| value.boolean(spec.is_volatile()))?;
                row.field(4, |value| value.boolean(spec.execute_unconditionally()))?;
                if !properties.is_empty() {
                    row.field(5, |value| {
                        pairs(value, properties.iter().map(|(key, value)| (key.as_str(), value.as_str())))
                    })?;
                }
                if pinned_renderer {
                    // Bazel 9.2 C++ status-to-header recipe. The role in
                    // field 2 selects its exact ordered substitution program.
                    row.field(6, |value| value.u32(1))?;
                }
                Ok(())
            })?;
            (!pinned_renderer).then_some(BuildInfoCallback)
        }
    };
    Ok(omission)
}

fn write_manifest_contents(
    value: GraphReceiptValue<'_>,
    contents: Option<&[u8]>,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    match contents {
        Some(contents) => value.present(|value| value.bytes(contents)),
        None => value.absent(),
    }
}

/// This is the logical layout, including effective replacements. The raw
/// member DAG and the physical symlink tree remain separate surfaces.
pub(super) fn write_runfiles_layout(
    value: GraphReceiptValue<'_>,
    layout: &RunfilesLayout<'_>,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    value.record(1, |row| {
        row.field(1, |value| {
            value.sequence(layout.entries().len(), |entries| {
                for entry in layout.entries() {
                    entries.item(|value| {
                        value.record(1, |row| {
                            row.field(1, |value| value.text(entry.path()))?;
                            row.field(2, |value| match entry.target() {
                                RunfilesLayoutTarget::Empty => value.absent(),
                                RunfilesLayoutTarget::Artifact(artifact) => {
                                    value.present(|value| {
                                        write_field_artifact_reference(value, artifact, coordinate)
                                    })
                                }
                            })
                        })
                    })?;
                }
                Ok(())
            })
        })?;
        row.field(2, |value| {
            value.sequence(layout.diagnostics().len(), |diagnostics| {
                for diagnostic in layout.diagnostics() {
                    diagnostics
                        .item(|value| write_layout_diagnostic(value, diagnostic, coordinate))?;
                }
                Ok(())
            })
        })?;
        row.field(3, |value| match layout.manifest_link() {
            Some(link) => value.present(|value| {
                value.record(1, |row| {
                    row.field(1, |value| {
                        write_field_artifact_reference(value, link.output(), coordinate)
                    })?;
                    row.field(2, |value| {
                        write_field_artifact_reference(value, link.target(), coordinate)
                    })
                })
            }),
            None => value.absent(),
        })
    })
}

fn write_layout_diagnostic(
    value: GraphReceiptValue<'_>,
    diagnostic: &RunfilesLayoutDiagnostic,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    match diagnostic {
        RunfilesLayoutDiagnostic::NestedRunfilesTree { path, artifact } => value.record(1, |row| {
            row.field(1, |value| value.text(path))?;
            row.field(2, |value| {
                write_field_artifact_reference(value, artifact, coordinate)
            })
        }),
        RunfilesLayoutDiagnostic::Obscured {
            path,
            artifact,
            ancestor_path,
            ancestor,
            policy,
        } => value.record(2, |row| {
            row.field(1, |value| value.text(path))?;
            row.field(2, |value| {
                write_field_artifact_reference(value, artifact, coordinate)
            })?;
            row.field(3, |value| value.text(ancestor_path))?;
            row.field(4, |value| {
                write_field_artifact_reference(value, ancestor, coordinate)
            })?;
            row.field(5, |value| {
                value.u32(match policy {
                    RunfilesConflictPolicy::Warn => 1,
                    RunfilesConflictPolicy::Error => 2,
                })
            })
        }),
    }
}

pub(super) fn write_field_artifact_reference(
    value: GraphReceiptValue<'_>,
    artifact: &AnalysisArtifact,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    if let Some((producer, slot)) = coordinate(artifact) {
        // A byte value is distinct from the source/full-artifact record tags.
        // The declared producer/slot commits the full owner and output shape.
        value.bytes_parts([&producer.to_be_bytes(), &slot.to_be_bytes()])
    } else {
        write_field_artifact(value, artifact)
    }
}

pub(super) fn write_field_artifact(
    value: GraphReceiptValue<'_>,
    artifact: &AnalysisArtifact,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    match artifact {
        AnalysisArtifact::Source(label) => {
            value.record(1, |row| row.field(1, |value| write_label(value, label)))
        }
        AnalysisArtifact::Derived { owner, output } => value.record(2, |row| {
            row.field(1, |value| write_label(value, owner.label()))?;
            row.field(2, |value| value.bytes(owner.configuration()))?;
            row.field(3, |value| match owner.toolchain_execution_platform() {
                Some(platform) => value.present(|value| write_label(value, platform)),
                None => value.absent(),
            })?;
            let root = output.root();
            row.field(4, |value| {
                value.bytes(root.configuration().canonical_bytes())
            })?;
            row.field(5, |value| value.text(root.path()))?;
            row.field(6, |value| value.text(output.root_relative_path()))?;
            row.field(7, |value| {
                value.u32(match output.kind() {
                    ActionOutputKind::File => 1,
                    ActionOutputKind::Directory => 2,
                    ActionOutputKind::Symlink => 3,
                    ActionOutputKind::RunfilesTree => 4,
                })
            })?;
            row.field(8, |value| {
                value.u32(match output.metadata() {
                    ActionOutputMetadata::Ordinary => 1,
                    ActionOutputMetadata::Constant => 2,
                })
            })
        }),
        AnalysisArtifact::WorkspaceStatus(_) => Err(GraphReceiptError::Unsupported(
            "workspace status runfiles target",
        )),
    }
}

fn reject_tree_contents(contents: Option<&[u8]>) -> Result<(), GraphReceiptError> {
    if contents.is_some() {
        return Err(GraphReceiptError::Unsupported(
            "manifest bytes supplied for tree action",
        ));
    }
    Ok(())
}

fn write_runfiles_environment(
    value: GraphReceiptValue<'_>,
    env: &RetainedActionEnvironment,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    value.record(1, |row| {
        row.field(1, |value| pairs(value, env.declared_fixed()))?;
        row.field(2, |value| pairs(value, env.fixed().iter()))?;
        row.field(3, |value| texts(value, env.inherited().iter()))
    })
}

// Call `Write` with the validated contents and mode in append_file_write, and
// `Symlink` with its checked view.spec() in append_symlink. In
// append_runfiles_support, lend `Some(&contents)` inside the existing manifest
// contents branch; all other ordinary branches lend `None`. Use exactly one
// call per action. The resulting omission indicates an incomplete field slice
// even when the selected action has a successful declaration and field digest.

#[cfg(test)]
mod tests {
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    use super::*;

    fn writer() -> GraphReceiptWriter {
        GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "aquery_file_actions",
            GraphReceiptLimits::new(8, 64, 1024, 8),
        )
        .unwrap()
    }

    #[test]
    fn write_retains_authored_bytes_and_mode() {
        let write = |contents, is_executable| {
            let mut writer = writer();
            assert_eq!(
                write_file_action_fields(
                    &mut writer,
                    3,
                    FileActionFields::Write {
                        contents,
                        is_executable
                    },
                    &mut ManifestLayoutReceipt::default(),
                    &|_| None,
                )
                .unwrap(),
                None
            );
            writer.finish().unwrap().sha256
        };
        assert_ne!(write(b"a\n", false), write(b"a\n", true));
        assert_ne!(write(b"a\n", false), write(b"a\0", false));
    }

    #[test]
    fn manifest_layout_link_uses_exact_support_and_render_ordinal() {
        use slug_build_api_v2::ActionOutput;
        use slug_build_api_v2::AnalysisConfiguredTargetKey;
        use slug_build_api_v2::RetainedRunfiles;
        use slug_identity_v2::CanonicalLabel;

        let root = crate::runtime::configured_output::test_root();
        let owner = AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:main").unwrap(),
            root.configuration().canonical_bytes(),
        );
        let artifact = |path, kind| AnalysisArtifact::Derived {
            owner: owner.clone(),
            output: ActionOutput::new(root.clone(), path, kind),
        };
        let support = Arc::new(RunfilesSupport {
            runfiles: RetainedRunfiles::empty(),
            tree: artifact("main.runfiles", ActionOutputKind::RunfilesTree),
            input_manifest: artifact("main.runfiles_manifest", ActionOutputKind::File),
            manifest: Some(artifact("main.runfiles/MANIFEST", ActionOutputKind::File)),
            repo_mapping_manifest: Some(artifact("main.repo_mapping", ActionOutputKind::File)),
            launch_environment: Default::default(),
        });
        let distinct = Arc::new((*support).clone());
        let write = |proof: &ManifestLayoutReceipt, owner: &Arc<RunfilesSupport>| {
            let mut writer = writer();
            writer
                .record(7, |row| {
                    row.field(5, |value| proof.write_link(value, owner))
                })
                .unwrap();
            writer.finish().unwrap().sha256
        };

        let mut proof = ManifestLayoutReceipt::default();
        let absent = write(&proof, &support);
        proof.remember(&support, 3);
        let first = write(&proof, &support);
        assert_ne!(first, absent);
        assert_eq!(write(&proof, &support.clone()), first);
        assert_eq!(write(&proof, &distinct), absent);
        proof.remember(&support, 4);
        assert_ne!(write(&proof, &support), first);

        use slug_build_api_v2::RunfilesSymlink;
        use slug_build_api_v2::actions::runfiles_support::RunfilesSupportInputRole as Role;
        let file = artifact("ordinary", ActionOutputKind::File);
        let symlink = artifact("linked", ActionOutputKind::File);
        let root_symlink = artifact("root_linked", ActionOutputKind::File);
        let mut with_members = support.as_ref().clone();
        with_members.runfiles = RetainedRunfiles::from_parts(
            vec![file.clone()],
            vec![],
            vec![
                RunfilesSymlink::new("same-file", file.clone()),
                RunfilesSymlink::new("linked", symlink.clone()),
            ],
            vec![],
            vec![
                RunfilesSymlink::new("same-linked", symlink.clone()),
                RunfilesSymlink::new("root_linked", root_symlink.clone()),
            ],
            vec![],
            RunfilesConflictPolicy::Warn,
        )
        .unwrap();
        let AnalysisArtifact::Derived { output, .. } = &with_members.tree else {
            unreachable!("test creates a derived RunfilesTree");
        };
        let spec = RunfilesSupportActionSpec::RunfilesTree {
            output: output.clone(),
            support: Arc::new(with_members),
        };
        let mut roles = Vec::new();
        spec.visit_declared_inputs_with_role(|role, artifact| roles.push((role, artifact.clone())));
        assert_eq!(
            roles,
            vec![
                (Role::File, file),
                (Role::Symlink, symlink),
                (Role::RootSymlink, root_symlink),
                (Role::PublicManifest, support.manifest.clone().unwrap()),
                (
                    Role::RepositoryMappingManifest,
                    support.repo_mapping_manifest.clone().unwrap()
                ),
            ]
        );
        let mut legacy = Vec::new();
        spec.visit_declared_inputs(|artifact| legacy.push(artifact.clone()));
        assert_eq!(
            legacy.iter().collect::<Vec<_>>(),
            roles
                .iter()
                .map(|(_, artifact)| artifact)
                .collect::<Vec<_>>(),
        );
    }

    #[test]
    fn manifest_layout_uses_exact_declared_coordinates_and_full_fallback() {
        use slug_build_api_v2::ActionOutput;
        use slug_build_api_v2::AnalysisConfiguredTargetKey;
        use slug_identity_v2::CanonicalLabel;

        let root = crate::runtime::configured_output::test_root();
        let artifact = |label| AnalysisArtifact::Derived {
            owner: AnalysisConfiguredTargetKey::new(
                CanonicalLabel::parse(label).unwrap(),
                root.configuration().canonical_bytes(),
            ),
            output: ActionOutput::new(root.clone(), "same", ActionOutputKind::File),
        };
        let declared = artifact("@@//:owner");
        let equal = artifact("@@//:owner");
        let other = artifact("@@//:other");
        assert_eq!(declared.path(), other.path());
        let full_identity_bytes = 2 * root.configuration().canonical_bytes().len() + 1024;
        let emit = |artifact, reference| {
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Aquery,
                "runfiles_layout_coordinate_test",
                GraphReceiptLimits::new(1, 128, full_identity_bytes, 8),
            )
            .unwrap();
            writer
                .record(1, |row| {
                    row.field(1, |value| {
                        write_field_artifact_reference(value, artifact, &|candidate| {
                            (candidate == &declared).then_some(reference).flatten()
                        })
                    })
                })
                .unwrap();
            writer.finish().unwrap()
        };
        let coordinate = Some((7, 2));
        let compact = emit(&declared, coordinate);
        assert_eq!(compact, emit(&equal, coordinate));
        assert_ne!(compact.sha256, emit(&declared, Some((7, 3))).sha256);
        let full = emit(&declared, None);
        assert!(compact.encoded_bytes < full.encoded_bytes);
        assert!(compact.visits < full.visits);
        assert_eq!(emit(&other, coordinate), emit(&other, None));
        assert_ne!(full.sha256, emit(&other, None).sha256);
    }

    #[test]
    fn manifest_raw_bytes_and_omission_are_distinct() {
        let write = |contents| {
            let mut writer = writer();
            writer
                .record(4, |row| {
                    row.field(1, |value| write_manifest_contents(value, contents))
                })
                .unwrap();
            writer.finish().unwrap().sha256
        };
        assert_ne!(write(None), write(Some(b"")));
        assert_ne!(write(Some(&[0xe9][..])), write(Some("é".as_bytes())));
    }
}
