//! Declared producer edges borrowed from the accepted configured action closure.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;

use slug_analysis_v2::ConfigurationKind;
use slug_analysis_v2::ConfiguredAction;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::SymlinkTarget;
use slug_build_api_v2::WorkspaceStatusArtifactKind;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::PackageIdentifier;
use slug_identity_v2::TargetName;

use super::cargo_build_script_fields as cargo_fields;
use super::edges::ConfigurationTokens;
use super::edges::EdgeAction;
use super::edges::EdgeGraph;
use super::edges::InputRef;
use super::edges::MAX_ACTION_INPUT_MEMBERSHIPS;
use super::edges::MAX_INPUT_WORK;
use super::edges::MembershipStorage;
use super::edges::PackedInputRef;
use super::edges::SourcePaths;
use super::edges::SourceSymlink;
use super::inventory::ConfigurationRole;
use super::inventory::MAX_ACTIONS;
use super::inventory::MAX_FAMILY_BYTES;
use super::inventory::MAX_INVENTORY_BYTES;
use super::inventory::MAX_OUTPUT_NAMES;
use super::inventory::MAX_PATH_BYTES;
use super::inventory::OutputPath;
use crate::runtime::BuildCommandEvaluation;
use crate::runtime::aquery_text::text_mnemonic;
use crate::runtime::spawn_query_inputs::DeclaredSpawnRole;
use crate::runtime::spawn_query_inputs::visit_declared_artifacts;
use crate::runtime::spawn_query_inputs::visit_declared_spawn_inputs;
use crate::runtime::symlink_action_equivalence::admitted_artifact_symlink;

pub(super) fn collect_slug_edges(
    evaluation: &BuildCommandEvaluation,
    configuration_tokens: Option<&mut ConfigurationTokens>,
) -> Result<EdgeGraph, String> {
    collect_slug_edges_with_roles(evaluation, configuration_tokens, None)
}

pub(super) fn collect_slug_edges_with_roles(
    evaluation: &BuildCommandEvaluation,
    configuration_tokens: Option<&mut ConfigurationTokens>,
    rustc_inputs: Option<(usize, &mut Option<Vec<PackedInputRef>>)>,
) -> Result<EdgeGraph, String> {
    collect_slug_projection(evaluation, false, configuration_tokens, rustc_inputs).map(|(graph, _)| graph)
}

pub(super) fn collect_slug_cargo_fields(
    evaluation: &BuildCommandEvaluation,
) -> Result<(EdgeGraph, Result<cargo_fields::CapturedSpawnFields, String>), String> {
    let (graph, capture) = collect_slug_projection(evaluation, true, None, None)?;
    Ok((graph, capture.expect("capture requested")))
}

fn collect_slug_projection(
    evaluation: &BuildCommandEvaluation,
    capture_cargo: bool,
    configuration_tokens: Option<&mut ConfigurationTokens>,
    mut rustc_inputs: Option<(usize, &mut Option<Vec<PackedInputRef>>)>,
) -> Result<
    (
        EdgeGraph,
        Option<Result<cargo_fields::CapturedSpawnFields, String>>,
    ),
    String,
> {
    let mut graph = EdgeGraph {
        actions: Vec::new(),
        source_paths: Vec::new(),
        source_visits: 0,
    };
    let mut configs = HashMap::new();
    let mut owners = HashMap::new();
    let mut produced = HashMap::new();
    let mut output_names = 0;
    let mut text_bytes = 0;

    for node in evaluation
        .analyses()
        .filter(|node| !node.actions().is_empty())
    {
        if node.actions().len() > MAX_ACTIONS - graph.actions.len() {
            return Err("Slug edge graph exceeds its action count bound".into());
        }
        let key = node
            .configured_target_key()
            .ok_or("Slug edge graph action has no configured owner")?;
        let configuration = key.configuration();
        if configuration.slug_configuration().is_none() {
            return Err("Slug edge graph action has an opaque configuration".into());
        }
        let role = match configuration.kind() {
            ConfigurationKind::Target => ConfigurationRole::Target,
            ConfigurationKind::Exec => ConfigurationRole::Exec,
            ConfigurationKind::HostLike => ConfigurationRole::HostLike,
            ConfigurationKind::NoConfig => {
                return Err("Slug edge graph has a NoConfig action".into());
            }
        };
        let next_config = configs.len() + 1;
        let config_id = *configs.entry(configuration).or_insert(next_config);
        let next_owner = owners.len() + 1;
        let owner_id = *owners.entry(key.artifact_owner()).or_insert(next_owner);
        let owner = key.label().to_string();

        for action in node.actions() {
            if action.context().owner() != key {
                return Err("Slug edge graph action disagrees with its configured owner".into());
            }
            let family = text_mnemonic(action);
            if family.len() > MAX_FAMILY_BYTES {
                return Err("Slug edge graph action family exceeds its byte bound".into());
            }
            charge_name(&mut text_bytes, &owner)?;
            charge_name(&mut text_bytes, family)?;
            charge(
                &mut output_names,
                action.outputs().len(),
                MAX_OUTPUT_NAMES,
                "Slug edge graph exceeds its output count bound",
            )?;
            for output in action.outputs() {
                charge_name(&mut text_bytes, output.root_relative_path())?;
            }
            let mut outputs: Vec<_> = action.outputs().iter().collect();
            outputs.sort_unstable_by(|left, right| {
                left.root_relative_path().cmp(right.root_relative_path())
            });
            for (output, artifact) in outputs.iter().copied().enumerate() {
                let reference = InputRef::Produced {
                    action: graph.actions.len(),
                    output,
                };
                if produced.insert((owner_id, artifact), reference).is_some() {
                    return Err("Slug edge graph has duplicate exact output declarations".into());
                }
            }
            graph.actions.push(EdgeAction {
                owner: owner.clone(),
                owner_id,
                config_id,
                role,
                family: family.to_owned(),
                outputs: outputs
                    .into_iter()
                    .map(|output| OutputPath::Bin(output.root_relative_path().to_owned()))
                    .collect(),
                solib_portable_output: None,
                inputs: None,
                source_inputs: Box::default(),
                source_symlink: source_symlink(action, &mut text_bytes)?,
                repeated: 0,
            });
        }
    }

    if let Some(tokens) = configuration_tokens {
        // Same declaration order as the edge rows above.
        tokens.capture_slug_owner_platforms(evaluation.analyses().flat_map(|node| node.actions()));
        for (key, id) in configs {
            let configuration = key
                .slug_configuration()
                .expect("native configuration checked");
            tokens.record(id, *configuration.projection().as_bytes())?;
        }
    }
    let mut input_work = 0;
    let mut membership_storage = MembershipStorage::default();
    let mut sources = SlugSources::default();
    for (ordinal, (projected, action)) in graph
        .actions
        .iter_mut()
        .zip(evaluation.analyses().flat_map(|node| node.actions()))
        .enumerate()
    {
        // Optional selected Spawn input-role proof, prepaid as one compact vector.
        // A full vector leaves the ordinary union projection and work unchanged.
        const MAX_RUSTC_INPUT_ROLES: usize = 8192;
        let role_capture = rustc_inputs.as_mut().filter(|(selected, _)| *selected == ordinal);
        let mut role_inputs = role_capture.as_ref().and_then(|_| {
            let mut rows = Vec::new();
            rows.try_reserve_exact(MAX_RUSTC_INPUT_ROLES).ok()?;
            Some(rows)
        });
        let mut memberships = 0;
        let mut inputs = BTreeSet::new();
        let mut source_inputs = BTreeSet::new();
        let mut refusal = None;
        let complete = visit_action_inputs(action, |artifact, is_spawn_input| {
            if refusal.is_some() {
                return;
            }
            let result = (|| {
                charge(
                    &mut input_work,
                    1,
                    MAX_INPUT_WORK,
                    "Slug edge graph exceeds its input work bound",
                )?;
                let input = match artifact {
                    AnalysisArtifact::Source(label) => {
                        graph.source_visits += 1;
                        let source = sources.record(label, artifact, &mut text_bytes)?;
                        if !source_inputs.contains(&source) {
                            charge(
                                &mut memberships,
                                1,
                                MAX_ACTION_INPUT_MEMBERSHIPS,
                                "Slug action input membership limit",
                            )?;
                            source_inputs.insert(source);
                        }
                        return Ok(());
                    }
                    AnalysisArtifact::WorkspaceStatus(status) => {
                        if status.root().workspace() != evaluation.workspace() {
                            return Err("Slug edge graph has a foreign workspace status input");
                        }
                        match status.kind() {
                            WorkspaceStatusArtifactKind::Stable => InputRef::StableStatus,
                            WorkspaceStatusArtifactKind::Volatile => InputRef::VolatileStatus,
                        }
                    }
                    AnalysisArtifact::Derived { owner, output } => {
                        produced_input(&owners, &produced, owner, output)?
                    }
                };
                let input = input.pack()?;
                if is_spawn_input
                    && matches!(artifact, AnalysisArtifact::Derived { .. })
                    && let Some(rows) = role_inputs.as_mut()
                {
                    if rows.len() == MAX_RUSTC_INPUT_ROLES {
                        role_inputs = None;
                    } else {
                        rows.push(input);
                    }
                }
                if !inputs.contains(&input) {
                    charge(
                        &mut memberships,
                        1,
                        MAX_ACTION_INPUT_MEMBERSHIPS,
                        "Slug action input membership limit",
                    )?;
                    inputs.insert(input);
                }
                Ok(())
            })();
            if let Err(error) = result {
                refusal = Some(error);
            }
        });
        if let Some(error) = refusal {
            return Err(format!("{} {}: {error}", projected.owner, projected.family));
        }
        if complete? {
            if let Some((_, destination)) = role_capture {
                **destination = role_inputs.map(|mut rows| {
                    rows.sort_unstable();
                    rows.dedup();
                    rows
                });
            }
            membership_storage
                .admit(inputs.len(), source_inputs.len())
                .map_err(|error| format!("{} {}: {error}", projected.owner, projected.family))?;
            projected.inputs = Some(inputs.into_iter().collect());
            projected.source_inputs = source_inputs.into_iter().collect();
            let portable = slug_portable_solib_output(action);
            if let Some(path) = &portable {
                charge_name(&mut text_bytes, path)?;
            }
            projected.solib_portable_output = portable;
        }
    }
    graph.source_paths = sources.paths.into_paths();
    let capture =
        capture_cargo.then(|| capture_slug_fields(evaluation, &graph, &owners, &produced));
    Ok((graph, capture))
}

fn capture_slug_fields(
    evaluation: &BuildCommandEvaluation,
    graph: &EdgeGraph,
    owners: &HashMap<AnalysisConfiguredTargetKey, usize>,
    produced: &HashMap<(usize, &ActionOutput), InputRef>,
) -> Result<cargo_fields::CapturedSpawnFields, String> {
    use cargo_fields::CapturedArtifact;
    use cargo_fields::CapturedSpawnFields;
    use cargo_fields::FieldArtifactKind;

    let mut selected = graph.actions.iter().enumerate().filter(|(_, row)| {
        row.owner == cargo_fields::OWNER
            && row.family == cargo_fields::FAMILY
            && row.role == ConfigurationRole::Target
    });
    let (action, _) = selected
        .next()
        .ok_or("Slug cache-leaf target action is absent")?;
    if selected.next().is_some() {
        return Err("Slug cache-leaf target action is ambiguous".into());
    }
    let configured = evaluation
        .analyses()
        .flat_map(|node| node.actions())
        .nth(action)
        .ok_or("Slug cache-leaf action lost its configured producer")?;
    let spawn = configured
        .spawn_spec()
        .ok_or("Slug cache-leaf action lacks a typed Spawn")?;
    let argv = spawn
        .render_argv_with_context(&slug_build_api_v2::NoopArgsDirectoryContext)
        .map_err(|_| "Slug cache-leaf logical argv evaluation refused")?;
    let mut bytes = 0;
    let mut charge_bytes = |size| {
        charge(
            &mut bytes,
            size,
            cargo_fields::MAX_FIELD_BYTES,
            "Slug cache-leaf field byte bound",
        )
    };
    let declared_env = spawn.environment().declared_fixed();
    if argv.len() > cargo_fields::MAX_FIELDS || declared_env.len() > cargo_fields::MAX_FIELDS {
        return Err("Slug cache-leaf field count exceeds its bound".into());
    }
    for word in &argv {
        charge_bytes(word.len())?;
    }
    let fixed = declared_env
        .map(|(name, value)| {
            charge_bytes(name.len() + value.len())?;
            Ok::<_, &'static str>((name.to_owned(), value.to_owned()))
        })
        .collect::<Result<_, _>>()?;
    let coordinate =
        |owner: &AnalysisConfiguredTargetKey, output: &ActionOutput| match produced_input(
            owners, produced, owner, output,
        )? {
            InputRef::Produced { action, output } => Ok((action, output)),
            _ => Err("Slug cache-leaf output lacks its exact producer coordinate"),
        };
    let shape = |output: &ActionOutput| match output.kind() {
        ActionOutputKind::File => FieldArtifactKind::File,
        ActionOutputKind::Directory => FieldArtifactKind::Directory,
        ActionOutputKind::Symlink | ActionOutputKind::RunfilesTree => FieldArtifactKind::Other,
    };
    let mut inputs = BTreeMap::new();
    let mut refusal = None;
    let mut work = 0;
    visit_declared_artifacts(spawn, |artifact| {
        if refusal.is_some() {
            return;
        }
        let result = (|| {
            charge(
                &mut work,
                1,
                MAX_INPUT_WORK,
                "Slug cache-leaf input work bound",
            )?;
            let (producer, kind) = match artifact {
                AnalysisArtifact::Derived { owner, output } => {
                    (Some(coordinate(owner, output)?), shape(output))
                }
                AnalysisArtifact::Source(_) => (None, FieldArtifactKind::File),
                AnalysisArtifact::WorkspaceStatus(_) => {
                    return Err(
                        "Slug cache-leaf fields reference an unsupported workspace-status role",
                    );
                }
            };
            let parts = artifact.path_parts();
            let length = parts.as_slice().iter().map(|part| part.len()).sum();
            charge_bytes(length)?;
            let path = parts.as_slice().concat();
            if let Some(previous) = inputs.insert(path, (producer, kind))
                && previous != (producer, kind)
            {
                return Err("distinct Slug cache-leaf artifacts share an exec path");
            }
            if inputs.len() > cargo_fields::MAX_FIELDS {
                return Err("Slug cache-leaf input count exceeds its bound");
            }
            Ok(())
        })();
        if let Err(error) = result {
            refusal = Some(error);
        }
    })
    .map_err(|_| "Slug cache-leaf declared artifact traversal refused")?;
    if let Some(error) = refusal {
        return Err(error.into());
    }
    let inputs = inputs
        .into_iter()
        .map(|(path, (producer, kind))| CapturedArtifact {
            path,
            producer,
            kind,
        })
        .collect();
    let owner = configured.context().owner().artifact_owner();
    let outputs = configured.outputs();
    let first = outputs
        .first()
        .ok_or("Slug cache-leaf action lacks its primary output")?;
    let (producer, primary) = coordinate(&owner, first)?;
    if producer != action || outputs.len() > cargo_fields::MAX_FIELDS {
        return Err("Slug cache-leaf primary or output count is invalid".into());
    }
    let outputs = outputs
        .iter()
        .map(|output| {
            charge_bytes(output.path().len())?;
            Ok::<_, &'static str>(CapturedArtifact {
                path: output.path().to_owned(),
                producer: Some(coordinate(&owner, output)?),
                kind: shape(output),
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(CapturedSpawnFields {
        action,
        primary,
        argv,
        fixed,
        inputs,
        outputs,
    })
}

#[derive(Default)]
struct SlugSources {
    // The recipe's repository mapping is already applied to the label. Its
    // trace is not part of the resolved package and target's identity.
    origins: HashMap<(PackageIdentifier, TargetName), u32>,
    paths: SourcePaths,
}

impl SlugSources {
    fn record(
        &mut self,
        label: &CanonicalLabel,
        artifact: &AnalysisArtifact,
        text_bytes: &mut usize,
    ) -> Result<u32, &'static str> {
        let origin = (label.package().clone(), label.target().clone());
        if let Some(&index) = self.origins.get(&origin) {
            return Ok(index);
        }
        let parts = artifact.path_parts();
        charge_name_len(
            text_bytes,
            parts.as_slice().iter().map(|part| part.len()).sum(),
        )?;
        let index = self.paths.insert(parts.as_slice().concat())?;
        self.origins.insert(origin, index);
        Ok(index)
    }
}

fn produced_input(
    owners: &HashMap<AnalysisConfiguredTargetKey, usize>,
    produced: &HashMap<(usize, &ActionOutput), InputRef>,
    owner: &AnalysisConfiguredTargetKey,
    output: &ActionOutput,
) -> Result<InputRef, &'static str> {
    owners
        .get(owner)
        .and_then(|owner_id| produced.get(&(*owner_id, output)))
        .copied()
        .ok_or("Slug edge graph has no exact producer for a generated input")
}

fn visit_action_inputs(
    action: &ConfiguredAction,
    mut visit: impl FnMut(&AnalysisArtifact, bool),
) -> Result<bool, String> {
    if let Some(spawn) = action.spawn_spec() {
        visit_declared_spawn_inputs(spawn, |role, input| {
            if let Some(artifact) = input.artifact {
                visit(artifact, role == DeclaredSpawnRole::Input);
            }
        }).map_err(|error| error.to_string())?;
        return Ok(true);
    }
    let mut visit = |artifact: &AnalysisArtifact| visit(artifact, false);
    if let Some(spec) = action.runfiles_support_spec() {
        spec.visit_declared_inputs(visit);
    } else if let Some(spec) = action.symlink_spec() {
        if let SymlinkTarget::Artifact { input, .. } = spec.target() {
            visit(input);
        }
    } else if let Some(spec) = action.solib_symlink_spec() {
        visit(spec.input());
    } else if let Some(spec) = action.cpp_compile_spec() {
        for role in [
            spec.mandatory_spawn_inputs(),
            spec.cache_key_inputs(),
            spec.declared_headers(),
        ] {
            role.visit(&mut visit).map_err(|error| error.to_string())?;
        }
    } else if let Some(spec) = action.build_info_transform_spec() {
        spec.inputs().iter().for_each(visit);
    } else if !(matches!(
        action.kind(),
        ActionKind::Write { .. } | ActionKind::WriteJson { .. }
    ) && action.inputs().is_empty()
        && action.tools().is_empty())
    {
        // Args writes can have directory-expansion inputs. Legacy path/digest
        // inputs cannot authenticate an artifact owner.
        return Ok(false);
    }
    Ok(true)
}

fn slug_portable_solib_output(action: &ConfiguredAction) -> Option<Box<str>> {
    let spec = action.solib_symlink_spec()?;
    let AnalysisArtifact::Derived { output: input, .. } = spec.input() else {
        return None;
    };
    let [output] = action.outputs() else {
        return None;
    };
    if output != spec.output()
        || output.kind() != ActionOutputKind::File
        || input.kind() != ActionOutputKind::File
    {
        return None;
    }
    super::edges::portable_solib_output(
        input.root_relative_path(),
        output.root_relative_path(),
        None,
    )
}

fn source_symlink(
    action: &ConfiguredAction,
    text_bytes: &mut usize,
) -> Result<Option<SourceSymlink>, String> {
    let Some(spec) = admitted_artifact_symlink(action) else {
        return Ok(None);
    };
    let SymlinkTarget::Artifact {
        input: input @ AnalysisArtifact::Source(_),
        require_executable: false,
        use_exec_root_for_source: false,
    } = spec.target()
    else {
        return Ok(None);
    };
    let Some(platform) = action.context().execution_platform() else {
        return Ok(None);
    };
    let path_parts = input.path_parts();
    let path_len = path_parts.as_slice().iter().map(|part| part.len()).sum();
    charge_name_len(text_bytes, path_len)?;
    let platform = platform.label().to_string();
    charge_name(text_bytes, &platform)?;
    Ok(Some(SourceSymlink {
        path: path_parts.as_slice().concat(),
        platform,
    }))
}

fn charge_name(total: &mut usize, name: &str) -> Result<(), &'static str> {
    charge_name_len(total, name.len())
}

fn charge_name_len(total: &mut usize, len: usize) -> Result<(), &'static str> {
    if len == 0 || len > MAX_PATH_BYTES {
        return Err("Slug edge graph name exceeds its byte bound");
    }
    charge(
        total,
        len,
        MAX_INVENTORY_BYTES,
        "Slug edge graph exceeds its text storage bound",
    )
}

fn charge(
    total: &mut usize,
    amount: usize,
    limit: usize,
    error: &'static str,
) -> Result<(), &'static str> {
    *total = total
        .checked_add(amount)
        .filter(|next| *next <= limit)
        .ok_or(error)?;
    Ok(())
}

#[test]
fn source_exec_path_requires_one_resolved_slug_origin() {
    let direct = CanonicalLabel::parse("@@tool+//:a.txt").unwrap();
    let shadow = CanonicalLabel::parse("@@//external/tool+:a.txt").unwrap();
    let mut paths = SlugSources::default();
    let mut bytes = 0;
    let artifact = AnalysisArtifact::Source(direct.clone());
    assert_eq!(paths.record(&direct, &artifact, &mut bytes), Ok(0));
    let first_charge = bytes;
    assert_eq!(paths.record(&direct, &artifact, &mut bytes), Ok(0));
    assert_eq!(bytes, first_charge);
    let root_artifact = AnalysisArtifact::Source(shadow.clone());
    assert_eq!(
        paths.record(&shadow, &root_artifact, &mut bytes),
        Err("distinct source origins share one exec path")
    );
}
