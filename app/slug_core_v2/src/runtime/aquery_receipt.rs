//! Exact configured declarations and ordered artifact identities for Aquery deps.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Write as _;

use slug_analysis_v2::ConfiguredAction;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ActionOutputMetadata;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::RunfilesSupport;
use slug_build_api_v2::RunfilesSupportActionSpec;
use slug_build_api_v2::SpawnSpec;
use slug_build_api_v2::SymlinkTarget;
use slug_build_api_v2::WorkspaceStatusArtifactKind;
use slug_query_v2::receipt::GRAPH_RECEIPT_VERSION;
use slug_query_v2::receipt::GraphReceiptDigest;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptLimits;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptVerb;
use slug_query_v2::receipt::GraphReceiptWriter;
use slug_query_v2::receipt::WrittenGraphValue;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::BuildCommandEvaluation;
use super::aquery_file_action_fields::FileActionFields;
use super::aquery_file_action_fields::FileActionOmission;
use super::aquery_file_action_fields::write_file_action_fields;
use super::aquery_spawn_fields::write_spawn_fields;
use super::aquery_text::text_mnemonic;
use super::configured_receipt::CONFIGURATION_BYTES;
use super::configured_receipt::ReceiptConfigurations;
use super::configured_receipt::write_artifact_owner;
use super::configured_receipt::write_label;
use super::spawn_query_inputs::DeclaredInput;
use super::spawn_query_inputs::DeclaredInputSource;
use super::spawn_query_inputs::DeclaredSpawnRole;
use super::spawn_query_inputs::visit_declared_artifact_sources;
use super::spawn_query_inputs::visit_declared_spawn_inputs;
use super::symlink_action_equivalence::equivalent_artifact_symlinks;

const MAX_ACTIONS: usize = 8_192;
const MAX_OUTPUTS: usize = 32_768;
const MAX_MEMBERS: usize = 262_144;
const MAX_VISITS: usize = 2_000_000;
const MAX_PATH_BYTES: usize = 4_096;
const MAX_DECLARATION_BYTES: usize = (64 << 20) - CONFIGURATION_BYTES;
type Producers<'a> = HashMap<(AnalysisConfiguredTargetKey, &'a ActionOutput), Producer<'a>>;

struct Producer<'a> {
    declaration: &'a ConfiguredAction,
    ordinal: u32,
    slot: u32,
}

fn register_producer<'a>(
    producers: &mut Producers<'a>,
    owner: &AnalysisConfiguredTargetKey,
    output: &'a ActionOutput,
    producer: Producer<'a>,
) -> Result<(), GraphReceiptError> {
    match producers.entry((owner.clone(), output)) {
        Entry::Vacant(entry) => {
            entry.insert(producer);
        }
        Entry::Occupied(entry) => {
            // Preserve the first exact declared owner/output coordinate.
            // Cross-owner execution coalescing has no role in this receipt.
            let first = entry.get().declaration;
            if first.context().owner() != producer.declaration.context().owner()
                || equivalent_artifact_symlinks(first, producer.declaration) != Some(true)
            {
                return Err(GraphReceiptError::Unsupported(
                    "duplicate output without exact symlink equivalence",
                ));
            }
        }
    }
    Ok(())
}

pub(super) struct AqueryDeclarationReceipt {
    configurations: GraphReceiptDigest,
    declarations: GraphReceiptDigest,
    action_count: usize,
    input_roles_unprojected: usize,
    extra_cpp_input_sources_unprojected: usize,
}

impl AqueryDeclarationReceipt {
    pub(super) fn action_fields(&self) -> ActionFields {
        ActionFields {
            writer: GraphReceiptWriter::new(
                GraphReceiptVerb::Aquery,
                FIELD_SECTION,
                GraphReceiptLimits::new(
                    MAX_ACTIONS,
                    MAX_VISITS
                        .saturating_sub(self.configurations.visits + self.declarations.visits),
                    (64usize << 20).saturating_sub(
                        self.configurations.encoded_bytes + self.declarations.encoded_bytes,
                    ),
                    16,
                ),
            )
            .ok(),
            ordinal: 0,
            coverage: FieldCoverage::default(),
        }
    }

    pub(super) fn terminal_json(self, fields: ActionFields) -> Result<String, GraphReceiptError> {
        let mut output = self
            .configurations
            .terminal_json(GraphReceiptVerb::Aquery, "configurations")?;
        output.push_str(
            &self
                .declarations
                .terminal_json(GraphReceiptVerb::Aquery, "aquery_declarations")?,
        );

        let (fields, coverage) = fields.finish(self.action_count);
        if let Some(fields) = fields {
            output.push_str(&fields.terminal_json(GraphReceiptVerb::Aquery, FIELD_SECTION)?);
        }
        writeln!(output, concat!(
            r#"{{"slug_graph_coverage":{{"version":{},"verb":"aquery","input_roles_unprojected":{},"#,
            r#""extra_cpp_input_sources_unprojected":{},"spawn_recipe_details_unprojected":{},"#,
            r#""inherited_environment_values_unprojected":{},"spawn_resources_unprojected":{},"#,
            r#""manifest_contents_unprojected":{},"build_info_callbacks_unprojected":{},"#,
            r#""other_action_fields_unprojected":{}}}}}"#,
        ), GRAPH_RECEIPT_VERSION, self.input_roles_unprojected, self.extra_cpp_input_sources_unprojected,
           coverage.spawn_recipe, coverage.inherited, coverage.resources, coverage.manifests, coverage.callbacks, coverage.other).unwrap();
        Ok(output)
    }
}

const FIELD_SECTION: &str = "aquery_action_fields";

/// Receives exactly one call per ordinary unfiltered action. No value outlives
/// its renderer and the ordinal joins the same closure's declaration receipt.
pub(super) struct ActionFields {
    writer: Option<GraphReceiptWriter>,
    ordinal: u32,
    coverage: FieldCoverage,
}

#[derive(Default)]
struct FieldCoverage {
    spawn_recipe: usize,
    inherited: usize,
    resources: usize,
    manifests: usize,
    callbacks: usize,
    other: usize,
}

impl ActionFields {
    fn record(
        &mut self,
        write: impl FnOnce(
            &mut GraphReceiptWriter,
            u32,
            &mut FieldCoverage,
        ) -> Result<(), GraphReceiptError>,
    ) {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        if let Some(writer) = &mut self.writer
            && write(writer, ordinal, &mut self.coverage).is_err()
        {
            self.writer = None;
        }
    }

    pub(super) fn spawn(
        &mut self,
        spec: &SpawnSpec,
        argv: &[String],
        min_param_file_size: Option<i32>,
    ) {
        self.record(|writer, ordinal, coverage| {
            let missing = write_spawn_fields(writer, ordinal, spec, argv, min_param_file_size)?;
            coverage.spawn_recipe += usize::from(
                missing.args_segment_boundaries
                    || missing.parameter_materialization
                    || missing.conditional_threshold
                    || missing.unused_inputs_artifact,
            );
            coverage.inherited += usize::from(missing.inherited_values);
            coverage.resources += usize::from(missing.resource_set_value);
            Ok(())
        });
    }

    pub(super) fn file(&mut self, fields: FileActionFields<'_>) {
        self.record(|writer, ordinal, coverage| {
            match write_file_action_fields(writer, ordinal, fields)? {
                Some(FileActionOmission::ManifestContents) => coverage.manifests += 1,
                Some(FileActionOmission::BuildInfoCallbackAndContents) => coverage.callbacks += 1,
                Some(FileActionOmission::SymlinkTreeInheritedEnvironment) => {
                    coverage.inherited += 1;
                }
                Some(FileActionOmission::RunfilesTreeAuxiliaryDag {
                    inherits_launch_values,
                }) => {
                    coverage.other += 1;
                    coverage.inherited += usize::from(inherits_launch_values);
                }
                None => {}
            }
            Ok(())
        });
    }

    pub(super) fn unprojected(&mut self) {
        self.ordinal += 1;
        self.coverage.other += 1;
    }

    fn finish(self, expected_actions: usize) -> (Option<GraphReceiptDigest>, FieldCoverage) {
        let digest = self
            .writer
            .filter(|_| self.ordinal as usize == expected_actions)
            .and_then(|writer| writer.finish().ok());
        match digest {
            Some(digest) => (Some(digest), self.coverage),
            None => (
                None,
                FieldCoverage {
                    other: expected_actions,
                    ..Default::default()
                },
            ),
        }
    }
}

pub(super) fn declarations(
    evaluation: &BuildCommandEvaluation,
) -> Result<AqueryDeclarationReceipt, GraphReceiptError> {
    let actions = || evaluation.analyses().flat_map(|node| node.actions());
    let mut producers = Producers::new();
    let mut action_count = 0;
    let mut output_count = 0;
    for (ordinal, action) in actions().enumerate() {
        if ordinal == MAX_ACTIONS || action.outputs().len() > MAX_OUTPUTS - output_count {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
        }
        output_count += action.outputs().len();
        let owner = action.context().owner().artifact_owner();
        for (slot, output) in action.outputs().iter().enumerate() {
            register_producer(
                &mut producers,
                &owner,
                output,
                Producer {
                    declaration: action,
                    ordinal: ordinal as u32,
                    slot: slot as u32,
                },
            )?;
        }
        action_count += 1;
    }
    if action_count == 0 {
        return Err(GraphReceiptError::Unsupported(
            "no configured action declarations",
        ));
    }
    let mut configurations = ReceiptConfigurations::default();
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Aquery,
        "aquery_declarations",
        GraphReceiptLimits::new(
            MAX_ACTIONS + MAX_MEMBERS,
            MAX_VISITS,
            MAX_DECLARATION_BYTES,
            16,
        ),
    )?;
    let mut members = 0;
    let mut input_roles_unprojected = 0;
    let mut extra_cpp_input_sources_unprojected = 0usize;
    for (ordinal, action) in actions().enumerate() {
        let owner = action.context().owner().artifact_owner();
        let config = configurations.register(owner.configuration_backing())?;
        writer.record(1, |row| {
            row.field(1, |value| value.u32(ordinal as u32))?;
            row.field(2, |value| write_artifact_owner(value, &owner, config))?;
            row.field(3, |value| value.u32(action_kind(action)?))?;
            row.field(4, |value| value.text(text_mnemonic(action)))?;
            row.field(5, |value| {
                value.sequence(action.outputs().len(), |sequence| {
                    for output in action.outputs() {
                        sequence.item(|value| write_output(value, output, &mut configurations))?;
                    }
                    Ok(())
                })
            })?;
            row.field(6, |value| match action.context().execution_platform() {
                None => value.absent(),
                Some(key) => {
                    let owner = key.artifact_owner();
                    let config = configurations.register(owner.configuration_backing())?;
                    value.present(|value| write_artifact_owner(value, &owner, config))
                }
            })?;
            if let Some(
                spec @ (RunfilesSupportActionSpec::SymlinkTree { .. }
                | RunfilesSupportActionSpec::RunfilesTree { .. }),
            ) = action.runfiles_support_spec()
            {
                row.field(7, |value| {
                    write_runfiles_support_links(
                        value,
                        spec.support(),
                        &producers,
                        evaluation.workspace(),
                    )
                })?;
            }
            Ok(())
        })?;
        let mut failure = None;
        let mut slot = 0;
        let coverage = visit_action_input_roles(action, |role, input| {
            if failure.is_some() {
                return;
            }
            if members == MAX_MEMBERS {
                failure = Some(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
                return;
            }
            let result = match input.artifact {
                Some(artifact) => writer.record(2, |row| {
                    row.field(1, |value| value.u32(ordinal as u32))?;
                    row.field(2, |value| value.u32(slot))?;
                    row.field(3, |value| {
                        write_input(value, artifact, &producers, evaluation.workspace())
                    })?;
                    row.field(4, |value| write_declared_role(value, role, input))
                }),
                None => writer.record(3, |row| {
                    row.field(1, |value| value.u32(ordinal as u32))?;
                    row.field(2, |value| write_declared_role(value, role, input))
                }),
            };
            match result {
                Ok(()) => {
                    members += 1;
                    slot += u32::from(input.artifact.is_some());
                    if role == ActionInputRole::RunfilesTreeConstituent {
                        input_roles_unprojected += 1;
                    }
                }
                Err(error) => failure = Some(error),
            }
        });
        if let Some(error) = failure {
            return Err(error);
        }
        let extra_cpp = coverage
            .map_err(|_| GraphReceiptError::Unsupported("declared input role traversal"))?;
        extra_cpp_input_sources_unprojected = extra_cpp_input_sources_unprojected
            .checked_add(extra_cpp)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
    }
    Ok(AqueryDeclarationReceipt {
        configurations: configurations.finish(GraphReceiptVerb::Aquery)?,
        declarations: writer.finish()?,
        action_count,
        input_roles_unprojected,
        extra_cpp_input_sources_unprojected,
    })
}

// These named slots link the typed support value to existing declaration
// coordinates. They do not assert additional action inputs: the ordinary
// RunfilesTree constituent visitor still owns membership and its deduplication.
fn write_runfiles_support_links(
    value: GraphReceiptValue<'_>,
    support: &RunfilesSupport,
    producers: &Producers<'_>,
    workspace: &NormalizedAbsolutePath,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    let manifest = support
        .manifest
        .as_ref()
        .ok_or(GraphReceiptError::Unsupported(
            "runfiles public manifest role",
        ))?;
    let mapping = support
        .repo_mapping_manifest
        .as_ref()
        .ok_or(GraphReceiptError::Unsupported(
            "runfiles repository mapping role",
        ))?;
    value.record(1, |row| {
        row.field(1, |value| {
            write_input(value, &support.tree, producers, workspace)
        })?;
        row.field(2, |value| {
            write_input(value, &support.input_manifest, producers, workspace)
        })?;
        row.field(3, |value| {
            write_input(value, manifest, producers, workspace)
        })?;
        row.field(4, |value| write_input(value, mapping, producers, workspace))
    })
}

fn write_input(
    value: GraphReceiptValue<'_>,
    input: &AnalysisArtifact,
    producers: &Producers<'_>,
    workspace: &NormalizedAbsolutePath,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    match input {
        AnalysisArtifact::Source(label) => {
            value.record(1, |row| row.field(1, |value| write_label(value, label)))
        }
        AnalysisArtifact::Derived { owner, output } => {
            let producer = producers
                .get(&(owner.clone(), output))
                .ok_or(GraphReceiptError::Unsupported("generated input producer"))?;
            value.record(2, |row| {
                row.field(1, |value| value.u32(producer.ordinal))?;
                row.field(2, |value| value.u32(producer.slot))
            })
        }
        AnalysisArtifact::WorkspaceStatus(status) => {
            if status.root().workspace() != workspace {
                return Err(GraphReceiptError::Unsupported("foreign workspace status"));
            }
            value.record(3, |row| {
                row.field(1, |value| {
                    value.u32(match status.kind() {
                        WorkspaceStatusArtifactKind::Stable => 1,
                        WorkspaceStatusArtifactKind::Volatile => 2,
                    })
                })
            })
        }
    }
}

fn write_output(
    value: GraphReceiptValue<'_>,
    output: &ActionOutput,
    configurations: &mut ReceiptConfigurations,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    if output.path().len() > MAX_PATH_BYTES {
        return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
    }
    let root = output.root();
    let configuration = configurations.register(root.configuration().canonical_bytes_backing())?;
    value.record(1, |row| {
        row.field(1, |value| value.u32(configuration))?;
        row.field(2, |value| value.text(root.path()))?;
        row.field(3, |value| value.text(output.root_relative_path()))?;
        row.field(4, |value| {
            value.u32(match output.kind() {
                ActionOutputKind::File => 1,
                ActionOutputKind::Directory => 2,
                ActionOutputKind::Symlink => 3,
                ActionOutputKind::RunfilesTree => 4,
            })
        })?;
        row.field(5, |value| {
            value.u32(match output.metadata() {
                ActionOutputMetadata::Ordinary => 1,
                ActionOutputMetadata::Constant => 2,
            })
        })
    })
}

fn action_kind(action: &ConfiguredAction) -> Result<u32, GraphReceiptError> {
    Ok(match action.kind() {
        ActionKind::Write { .. } => 1,
        ActionKind::WriteJson { .. } => 2,
        ActionKind::Spawn => 3,
        ActionKind::ArtifactSymlink => 4,
        ActionKind::AbsoluteSymlink => 5,
        ActionKind::SolibSymlink => 6,
        ActionKind::CppCompile => 7,
        ActionKind::BuildInfoTransform => 8,
        ActionKind::ArgsWrite => 9,
        ActionKind::RepoMappingManifest => 10,
        ActionKind::SourceSymlinkManifest => 11,
        ActionKind::SymlinkTree => 12,
        ActionKind::RunfilesTree => 13,
        _ => return Err(GraphReceiptError::Unsupported("configured action family")),
    })
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[repr(u32)]
enum ActionInputRole {
    SpawnInput = 1,
    SpawnTool = 2,
    SpawnExecutable = 3,
    CppMandatory = 4,
    CppCacheKey = 5,
    CppDeclaredHeader = 6,
    ArtifactSymlinkTarget = 7,
    SolibLibrary = 8,
    BuildInfoStatus = 9,
    BuildInfoTemplate = 10,
    SourceManifestSymlink = 11,
    SymlinkTreeManifest = 12,
    RunfilesTreeConstituent = 13,
}

fn write_declared_role(
    value: GraphReceiptValue<'_>,
    role: ActionInputRole,
    input: DeclaredInput<'_>,
) -> Result<WrittenGraphValue, GraphReceiptError> {
    let ordinal = u32::try_from(input.source_ordinal)
        .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
    value.record(1, |row| {
        row.field(1, |value| value.u32(role as u32))?;
        row.field(2, |value| value.u32(input.source as u32))?;
        row.field(3, |value| value.u32(ordinal))?;
        row.field(4, |value| value.boolean(input.provider_executable))?;
        row.field(5, |value| value.boolean(input.provider_runfiles_tree))
    })
}

/// Returns the number of known C++ source declarations outside the ordinary
/// query surface. RunfilesTree's aggregate visitor has no constituent roles.
fn visit_action_input_roles(
    action: &ConfiguredAction,
    mut visit: impl FnMut(ActionInputRole, DeclaredInput<'_>),
) -> Result<usize, &'static str> {
    use ActionInputRole::*;
    use DeclaredInputSource::Direct;
    use DeclaredInputSource::NativeProjection;
    if let Some(spawn) = action.spawn_spec() {
        visit_declared_spawn_inputs(spawn, |role, input| {
            let role = match role {
                DeclaredSpawnRole::Input => SpawnInput,
                DeclaredSpawnRole::Tool => SpawnTool,
                DeclaredSpawnRole::Executable => SpawnExecutable,
            };
            visit(role, input);
        })
        .map_err(|_| "invalid Spawn declared inputs")?;
    } else if let Some(spec) = action.runfiles_support_spec() {
        let role = match spec {
            RunfilesSupportActionSpec::RepoMappingManifest { .. } => return Ok(0),
            RunfilesSupportActionSpec::SourceSymlinkManifest { .. } => SourceManifestSymlink,
            RunfilesSupportActionSpec::SymlinkTree { .. } => SymlinkTreeManifest,
            RunfilesSupportActionSpec::RunfilesTree { .. } => RunfilesTreeConstituent,
        };
        spec.visit_declared_inputs(|artifact| {
            visit(
                role,
                DeclaredInput::new(NativeProjection, 0, Some(artifact)),
            )
        });
    } else if let Some(spec) = action.symlink_spec() {
        if let SymlinkTarget::Artifact { input, .. } = spec.target() {
            visit(
                ArtifactSymlinkTarget,
                DeclaredInput::new(Direct, 0, Some(input)),
            );
        }
    } else if let Some(spec) = action.solib_symlink_spec() {
        visit(
            SolibLibrary,
            DeclaredInput::new(Direct, 0, Some(spec.input())),
        );
    } else if let Some(spec) = action.cpp_compile_spec() {
        for (role, inputs) in [
            (CppMandatory, spec.mandatory_spawn_inputs()),
            (CppCacheKey, spec.cache_key_inputs()),
            (CppDeclaredHeader, spec.declared_headers()),
        ] {
            visit_declared_artifact_sources(inputs, |input| visit(role, input))
                .map_err(|_| "invalid C++ declared inputs")?;
        }
        return spec
            .data()
            .builtin_inputs
            .sources()
            .len()
            .checked_add(spec.data().additional_prunable_inputs.sources().len())
            .ok_or("C++ extra input count");
    } else if let Some(spec) = action.build_info_transform_spec() {
        let [status, template] = spec.inputs() else {
            return Err("invalid BuildInfo declared roles");
        };
        visit(BuildInfoStatus, DeclaredInput::new(Direct, 0, Some(status)));
        visit(
            BuildInfoTemplate,
            DeclaredInput::new(Direct, 0, Some(template)),
        );
    } else if !(matches!(
        action.kind(),
        ActionKind::Write { .. } | ActionKind::WriteJson { .. }
    ) && action.inputs().is_empty()
        && action.tools().is_empty())
    {
        return Err("unprojected declaration roles");
    }
    Ok(0)
}

#[test]
fn same_owner_equivalent_symlink_keeps_first_exact_producer() {
    use std::sync::Arc;

    use slug_analysis_v2::ConfigurationKey;
    use slug_analysis_v2::ConfiguredActionOwnerContext;
    use slug_analysis_v2::ConfiguredNodeResult;
    use slug_analysis_v2::ConfiguredTargetKey;
    use slug_build_api_v2::ActionSpec;
    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_build_api_v2::ProviderCollection;
    use slug_build_api_v2::RunfilesPackageDepset;
    use slug_build_api_v2::SymlinkSpec;
    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_identity_v2::CanonicalLabel;

    let parse = |label: &str| CanonicalLabel::parse(label).unwrap();
    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let config = SlugConfiguration::default_target(&host).unwrap();
    let root = DerivedArtifactRoot::bin(config.clone()).unwrap();
    let output = ActionOutput::new(root, "link", ActionOutputKind::File);
    let key = ConfiguredTargetKey::new(parse("@@//:producer"), ConfigurationKey::from_slug(config));
    let owner = key.artifact_owner();
    let context = Arc::new(ConfiguredActionOwnerContext::unresolved_default(key.clone()).unwrap());
    let link = |label, progress| {
        ActionSpec::symlink(SymlinkSpec::new(
            output.clone(),
            SymlinkTarget::Artifact {
                input: AnalysisArtifact::Source(parse(label)),
                require_executable: false,
                use_exec_root_for_source: false,
            },
            Some(progress),
        ))
    };
    let node = ConfiguredNodeResult::new_rule(
        key,
        ProviderCollection::from_values(Vec::new(), false).unwrap(),
        None,
        RunfilesPackageDepset::empty(),
    )
    .with_action_specs(
        vec![
            link("@@//pkg:input", "first"),
            link("@@//pkg:input", "second"),
            link("@@//:pkg/input", "foreign"),
        ],
        vec![context],
    )
    .unwrap();
    let mut producers = Producers::new();
    let producer = |ordinal: u32| Producer {
        declaration: &node.actions()[ordinal as usize],
        ordinal,
        slot: 0,
    };

    register_producer(&mut producers, &owner, &output, producer(0)).unwrap();
    register_producer(&mut producers, &owner, &output, producer(1)).unwrap();
    assert_eq!(producers[&(owner.clone(), &output)].ordinal, 0);
    assert!(register_producer(&mut producers, &owner, &output, producer(2)).is_err());
    assert_eq!(producers[&(owner, &output)].ordinal, 0);
}
