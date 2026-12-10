//! Declared producer edges borrowed from the accepted configured action closure.

use std::collections::BTreeSet;
use std::collections::HashMap;

use slug_analysis_v2::ConfigurationKind;
use slug_analysis_v2::ConfiguredAction;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::SymlinkTarget;
use slug_build_api_v2::WorkspaceStatusArtifactKind;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::PackageIdentifier;
use slug_identity_v2::TargetName;

use super::edges::EdgeAction;
use super::edges::EdgeGraph;
use super::edges::InputRef;
use super::edges::MAX_EDGE_MEMBERSHIPS;
use super::edges::MAX_INPUT_WORK;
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
use crate::runtime::spawn_query_inputs::visit_declared_artifacts;
use crate::runtime::symlink_action_equivalence::admitted_artifact_symlink;

pub(super) fn collect_slug_edges(evaluation: &BuildCommandEvaluation) -> Result<EdgeGraph, String> {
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
                inputs: None,
                source_inputs: Vec::new(),
                source_symlink: source_symlink(action, &mut text_bytes)?,
                repeated: 0,
            });
        }
    }

    let mut input_work = 0;
    let mut memberships = 0;
    let mut sources = SlugSources::default();
    for (projected, action) in graph
        .actions
        .iter_mut()
        .zip(evaluation.analyses().flat_map(|node| node.actions()))
    {
        let mut inputs = BTreeSet::new();
        let mut source_inputs = BTreeSet::new();
        let mut refusal = None;
        let complete = visit_action_inputs(action, |artifact| {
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
                                MAX_EDGE_MEMBERSHIPS,
                                "Slug edge graph exceeds its membership bound",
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
                if !inputs.contains(&input) {
                    charge(
                        &mut memberships,
                        1,
                        MAX_EDGE_MEMBERSHIPS,
                        "Slug edge graph exceeds its membership bound",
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
            projected.inputs = Some(inputs.into_iter().collect());
            projected.source_inputs = source_inputs.into_iter().collect();
        }
    }
    graph.source_paths = sources.paths.into_paths();
    Ok(graph)
}

#[derive(Default)]
struct SlugSources {
    // The recipe's repository mapping is already applied to the label. Its
    // trace is not part of the resolved package and target's identity.
    origins: HashMap<(PackageIdentifier, TargetName), usize>,
    paths: SourcePaths,
}

impl SlugSources {
    fn record(
        &mut self,
        label: &CanonicalLabel,
        artifact: &AnalysisArtifact,
        text_bytes: &mut usize,
    ) -> Result<usize, &'static str> {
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
    mut visit: impl FnMut(&AnalysisArtifact),
) -> Result<bool, String> {
    if let Some(spawn) = action.spawn_spec() {
        visit_declared_artifacts(spawn, visit).map_err(|error| error.to_string())?;
    } else if let Some(spec) = action.runfiles_support_spec() {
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
