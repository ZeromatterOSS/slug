//! Pinned Bazel jsonproto evidence for the typed action comparison tests.

use std::collections::HashMap;
use std::collections::HashSet;

use serde_json::Value;

use super::DeclaredArgsObservation;
use super::DeclaredEdge;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::inventory;

const MAX_GRAPH_BYTES: usize = 16 << 20;

type Index<'a> = HashMap<u32, &'a Value>;

struct BazelGraph<'a> {
    targets: Index<'a>,
    configs: Index<'a>,
    artifacts: Index<'a>,
    sets: Index<'a>,
    fragments: Index<'a>,
}

impl<'a> BazelGraph<'a> {
    fn new(graph: &'a Value) -> Result<Self, String> {
        let graph = Self {
            targets: index(graph, "targets")?,
            configs: index(graph, "configuration")?,
            artifacts: index(graph, "artifacts")?,
            sets: index(graph, "depSetOfFiles")?,
            fragments: index(graph, "pathFragments")?,
        };
        walk(graph.fragments.keys().copied(), |fragment, push| {
            let fragment = lookup(&graph.fragments, fragment, "path fragment")?;
            let label = text(fragment, "label")?;
            if label.is_empty() || matches!(label, "." | "..") || label.contains(['/', '\0']) {
                return Err("invalid Bazel path fragment component".into());
            }
            if let Some(parent) = parent(fragment)? {
                push(parent);
            }
            Ok(())
        })?;
        for artifact in graph.artifacts.values() {
            lookup(
                &graph.fragments,
                id(&artifact["pathFragmentId"])?,
                "path fragment",
            )?;
        }
        Ok(graph)
    }
}

fn read_graph(json: &[u8]) -> Result<Value, String> {
    if json.len() > MAX_GRAPH_BYTES {
        return Err("Bazel edge graph exceeds its receipt byte bound".into());
    }
    serde_json::from_slice(json).map_err(|error| error.to_string())
}

fn rows<'a>(record: &'a Value, field: &str) -> Result<&'a [Value], String> {
    match record.get(field) {
        None => Ok(&[]),
        Some(value) => value
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| format!("invalid Bazel {field} array")),
    }
}

fn text<'a>(record: &'a Value, field: &str) -> Result<&'a str, String> {
    record[field]
        .as_str()
        .ok_or_else(|| format!("invalid Bazel {field} string"))
}

fn id(value: &Value) -> Result<u32, String> {
    value
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .filter(|id| *id != 0)
        .ok_or_else(|| "invalid Bazel graph ID".to_owned())
}

fn flag(record: &Value, field: &str) -> Result<bool, String> {
    match record.get(field) {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("invalid Bazel {field} flag")),
    }
}

fn index<'a>(graph: &'a Value, field: &str) -> Result<Index<'a>, String> {
    let mut index = HashMap::new();
    for row in rows(graph, field)? {
        if index.insert(id(&row["id"])?, row).is_some() {
            return Err(format!("duplicate Bazel {field} ID"));
        }
    }
    Ok(index)
}

fn lookup<'a>(index: &Index<'a>, id: u32, table: &str) -> Result<&'a Value, String> {
    index
        .get(&id)
        .copied()
        .ok_or_else(|| format!("missing Bazel {table} ID {id}"))
}

fn walk(
    roots: impl IntoIterator<Item = u32>,
    mut children: impl FnMut(u32, &mut dyn FnMut(u32)) -> Result<(), String>,
) -> Result<(), String> {
    let mut stack: Vec<_> = roots.into_iter().map(|id| (id, false)).collect();
    let mut active = HashSet::new();
    let mut complete = HashSet::new();
    while let Some((id, leaving)) = stack.pop() {
        if leaving {
            active.remove(&id);
            complete.insert(id);
        } else if !complete.contains(&id) {
            if !active.insert(id) {
                return Err(format!("Bazel graph cycle at ID {id}"));
            }
            stack.push((id, true));
            children(id, &mut |child| stack.push((child, false)))?;
        }
    }
    Ok(())
}

fn parent(fragment: &Value) -> Result<Option<u32>, String> {
    match fragment.get("parentId") {
        None => Ok(None),
        Some(value) if value.as_u64() == Some(0) => Ok(None),
        Some(value) => id(value).map(Some),
    }
}

/// The fragment walk established a valid forest. Consume components from the
/// leaf so a path coincidence cannot stand in for the producer's artifact ID.
fn matches_path(
    fragments: &Index<'_>,
    fragment: u32,
    suffix: &str,
    generated: bool,
) -> Result<bool, String> {
    let mut next = Some(fragment);
    let mut component = || -> Result<Option<&str>, String> {
        let Some(current) = next else {
            return Ok(None);
        };
        let row = lookup(fragments, current, "path fragment")?;
        next = parent(row)?;
        Ok(Some(text(row, "label")?))
    };
    for expected in suffix.rsplit('/') {
        if component()? != Some(expected) {
            return Ok(false);
        }
    }
    if generated
        && (component()? != Some("bin")
            || component()?.is_none()
            || component()? != Some("bazel-out"))
    {
        return Ok(false);
    }
    Ok(component()?.is_none())
}

fn select_action<'a>(
    graph: &'a Value,
    targets: &Index<'a>,
    expected: (&str, &str),
) -> Result<&'a Value, String> {
    let mut selected = None;
    for action in rows(graph, "actions")? {
        if !matches_action(action, targets, expected)? {
            continue;
        }
        if selected.replace(action).is_some() {
            return Err(format!(
                "ambiguous Bazel action {} {}",
                expected.0, expected.1
            ));
        }
    }
    selected.ok_or_else(|| format!("missing Bazel action {} {}", expected.0, expected.1))
}

fn matches_action(
    action: &Value,
    targets: &Index<'_>,
    expected: (&str, &str),
) -> Result<bool, String> {
    fn main_label(label: &str) -> Option<&str> {
        let label = label.strip_prefix("@@").unwrap_or(label);
        label.starts_with("//").then_some(label)
    }
    let expected_label = main_label(expected.0)
        .ok_or_else(|| "the Bazel edge requires a main-repository owner".to_owned())?;
    let target = lookup(targets, id(&action["targetId"])?, "target")?;
    Ok(main_label(text(target, "label")?) == Some(expected_label)
        && text(action, "mnemonic")? == expected.1)
}

fn input_artifacts(
    action: &Value,
    sets: &Index<'_>,
    artifacts: &Index<'_>,
) -> Result<HashSet<u32>, String> {
    let roots = rows(action, "inputDepSetIds")?
        .iter()
        .map(id)
        .collect::<Result<Vec<_>, _>>()?;
    let mut inputs = HashSet::new();
    walk(roots, |set_id, push| {
        let set = lookup(sets, set_id, "input depset")?;
        for artifact in rows(set, "directArtifactIds")? {
            let artifact = id(artifact)?;
            lookup(artifacts, artifact, "artifact")?;
            inputs.insert(artifact);
        }
        for child in rows(set, "transitiveDepSetIds")? {
            push(id(child)?);
        }
        Ok(())
    })?;
    Ok(inputs)
}

pub(super) fn check_bazel_edge(json: &[u8], edge: &DeclaredEdge<'_>) -> Result<(), String> {
    let graph = read_graph(json)?;
    let BazelGraph {
        targets,
        configs,
        artifacts,
        sets,
        fragments,
    } = BazelGraph::new(&graph)?;
    let producer = select_action(&graph, &targets, edge.producer)?;
    let consumer = select_action(&graph, &targets, edge.consumer)?;

    let configuration = id(&producer["configurationId"])?;
    if configuration != id(&consumer["configurationId"])?
        || flag(lookup(&configs, configuration, "configuration")?, "isTool")?
    {
        return Err("the Bazel edge requires one target configuration".into());
    }
    let mut output_id = None;
    for output in rows(producer, "outputIds")? {
        let output = id(output)?;
        let artifact = lookup(&artifacts, output, "artifact")?;
        if matches_path(
            &fragments,
            id(&artifact["pathFragmentId"])?,
            edge.output_path,
            true,
        )? && (!flag(artifact, "isTreeArtifact")? || output_id.replace(output).is_some())
        {
            return Err("expected one Bazel tree artifact declaration".into());
        }
    }
    let output_id = output_id.ok_or("missing Bazel producer tree declaration")?;
    for output in rows(consumer, "outputIds")? {
        let output = id(output)?;
        lookup(&artifacts, output, "artifact")?;
        if output == output_id {
            return Err("Bazel consumer also declares the producer's tree artifact ID".into());
        }
    }
    if !input_artifacts(consumer, &sets, &artifacts)?.contains(&output_id) {
        return Err("Bazel consumer does not use the producer's tree artifact ID".into());
    }
    let mut grammar = false;
    for input in input_artifacts(producer, &sets, &artifacts)? {
        let artifact = lookup(&artifacts, input, "artifact")?;
        if matches_path(
            &fragments,
            id(&artifact["pathFragmentId"])?,
            edge.source_path,
            false,
        )? {
            if flag(artifact, "isTreeArtifact")? || grammar {
                return Err("expected one Bazel grammar source artifact".into());
            }
            grammar = true;
        }
    }
    if !grammar {
        return Err("missing Bazel producer grammar input".into());
    }
    Ok(())
}

fn artifact_path(fragments: &Index<'_>, fragment: u32) -> Result<String, String> {
    Ok(artifact_components(fragments, fragment, MAX_GRAPH_BYTES)?.join("/"))
}

fn artifact_components<'a>(
    fragments: &Index<'a>,
    fragment: u32,
    max_bytes: usize,
) -> Result<Vec<&'a str>, String> {
    let mut components = Vec::new();
    let mut next = Some(fragment);
    let mut bytes = 0usize;
    while let Some(fragment) = next {
        let row = lookup(fragments, fragment, "path fragment")?;
        let label = text(row, "label")?;
        bytes = bytes
            .checked_add(usize::from(!components.is_empty()))
            .and_then(|bytes| bytes.checked_add(label.len()))
            .filter(|bytes| *bytes <= max_bytes)
            .ok_or("Bazel artifact path exceeds its byte bound")?;
        components.push(label);
        next = parent(row)?;
    }
    components.reverse();
    Ok(components)
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn collect_bazel_declarations(
    bytes: &[u8],
    inventory: &mut inventory::DeclarationInventory,
) -> Result<(), String> {
    use inventory::ConfigurationRole;
    use inventory::OutputPath;

    let graph = read_graph(bytes)?;
    let index = BazelGraph::new(&graph)?;
    for action in rows(&graph, "actions")? {
        let target = lookup(&index.targets, id(&action["targetId"])?, "target")?;
        let label = text(target, "label")?;
        let mnemonic = text(action, "mnemonic")?;
        if label.len() > inventory::MAX_PATH_BYTES || mnemonic.len() > inventory::MAX_PATH_BYTES {
            return Err("Bazel declaration owner or mnemonic exceeds its byte bound".into());
        }
        // ActionGraphDump uses Label.toString(), which omits the main repo's
        // canonical prefix. Other spellings have no mapping in this census.
        let owner = if label.starts_with("//") {
            format!("@@{label}")
        } else {
            label.to_owned()
        };
        let family = mnemonic.to_owned();
        let role = match action.get("configurationId") {
            None => ConfigurationRole::Unconfigured,
            Some(value) if value.as_u64() == Some(0) => ConfigurationRole::Unconfigured,
            Some(value) => {
                let configuration = lookup(&index.configs, id(value)?, "configuration")?;
                let tool = flag(configuration, "isTool")?;
                if text(configuration, "checksum")? == "none" {
                    if tool {
                        return Err("Bazel null configuration is marked as a tool".into());
                    }
                    ConfigurationRole::Unconfigured
                } else if tool {
                    ConfigurationRole::Exec
                } else {
                    ConfigurationRole::Target
                }
            }
        };
        let declared = rows(action, "outputIds")?;
        if declared.len() > inventory::MAX_OUTPUT_NAMES {
            return Err("Bazel action exceeds its declaration output count bound".into());
        }
        let primary = action
            .get("primaryOutputId")
            .filter(|value| value.as_u64() != Some(0))
            .map(id)
            .transpose()?;
        let mut saw_primary = primary.is_none();
        let mut outputs = Vec::with_capacity(declared.len());
        let mut path_bytes_left = inventory::MAX_INVENTORY_BYTES;
        for output in declared {
            let output = id(output)?;
            saw_primary |= primary == Some(output);
            let artifact = lookup(&index.artifacts, output, "artifact")?;
            let components = artifact_components(
                &index.fragments,
                id(&artifact["pathFragmentId"])?,
                inventory::MAX_PATH_BYTES.min(path_bytes_left),
            )?;
            path_bytes_left -= components
                .iter()
                .map(|component| component.len())
                .sum::<usize>()
                + components.len().saturating_sub(1);
            outputs.push(match components.as_slice() {
                ["bazel-out", _, "bin", relative @ ..] if !relative.is_empty() => {
                    OutputPath::Bin(relative.join("/"))
                }
                _ => OutputPath::Other(components.join("/")),
            });
        }
        if !saw_primary {
            return Err("Bazel primary output ID is absent from its declaration".into());
        }
        inventory.record(owner, family, role, outputs)?;
    }
    Ok(())
}

fn words(action: &Value, field: &str) -> Result<Vec<String>, String> {
    rows(action, field)?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("invalid Bazel {field} word"))
        })
        .collect()
}

pub(super) fn read_bazel_declared_args(json: &[u8]) -> Result<DeclaredArgsObservation, String> {
    const SUBJECT: &str = "//:subject";
    let graph = read_graph(json)?;
    let index = BazelGraph::new(&graph)?;
    let spawn = select_action(&graph, &index.targets, (SUBJECT, "SlugCompareSpawn"))?;
    let config = id(&spawn["configurationId"])?;
    if flag(lookup(&index.configs, config, "configuration")?, "isTool")? {
        return Err("the Bazel declared Args probe requires a target configuration".into());
    }
    let mut declared_outputs = HashSet::new();
    for action in rows(&graph, "actions")? {
        for output in rows(action, "outputIds")? {
            let output = id(output)?;
            lookup(&index.artifacts, output, "artifact")?;
            if !declared_outputs.insert(output) {
                return Err("multiple Bazel actions declare the same artifact ID".into());
            }
        }
    }
    let inputs = input_artifacts(spawn, &index.sets, &index.artifacts)?;
    let mut root = None;
    let mut declared_regular_input = |name: &str| -> Result<String, String> {
        let mut selected = None;
        for writer in rows(&graph, "actions")? {
            if !matches_action(writer, &index.targets, (SUBJECT, "FileWrite"))? {
                continue;
            }
            let outputs = rows(writer, "outputIds")?;
            for output in outputs {
                let output = id(output)?;
                let artifact = lookup(&index.artifacts, output, "artifact")?;
                let fragment = id(&artifact["pathFragmentId"])?;
                if matches_path(&index.fragments, fragment, name, true)?
                    && (outputs.len() != 1
                        || flag(artifact, "isTreeArtifact")?
                        || flag(writer, "isExecutable")? != (name == "runner")
                        || id(&writer["configurationId"])? != config
                        || selected.replace((output, fragment)).is_some())
                {
                    return Err(format!("invalid Bazel FileWrite declaration for {name}"));
                }
            }
        }
        let (output, fragment) =
            selected.ok_or_else(|| format!("missing Bazel FileWrite declaration for {name}"))?;
        if !inputs.contains(&output) {
            return Err(format!(
                "Bazel Spawn does not consume the declared {name} artifact ID"
            ));
        }
        let path = artifact_path(&index.fragments, fragment)?;
        let (prefix, _) = path.rsplit_once('/').expect("validated generated path");
        let root = root.get_or_insert_with(|| prefix.to_owned());
        if root.as_str() != prefix {
            return Err("Bazel declared Args artifacts use different configured roots".into());
        }
        Ok(path)
    };
    // Each name is matched at a distinct exact path, so a single artifact ID
    // cannot satisfy more than one of these three writer edges.
    let runner = declared_regular_input("runner")?;
    let value = declared_regular_input("value.txt")?;
    let params = declared_regular_input("recipe.params")?;
    let [param_file] = rows(spawn, "paramFiles")? else {
        return Err("expected one declared Bazel parameter file".into());
    };
    let fixed = rows(spawn, "environmentVariables")?
        .iter()
        .map(|pair| {
            Ok((
                text(pair, "key")?.to_owned(),
                text(pair, "value")?.to_owned(),
            ))
        })
        .collect::<Result<_, String>>()?;
    Ok(DeclaredArgsObservation {
        runner,
        value,
        params,
        argv: words(spawn, "arguments")?,
        fixed,
        param_path: text(param_file, "execPath")?.to_owned(),
        param_argv: words(param_file, "arguments")?,
    })
}

pub(super) fn with_another_bazel_input_id(json: &[u8], relative_path: &str) -> Vec<u8> {
    let mut graph = read_graph(json).unwrap();
    let index = BazelGraph::new(&graph).unwrap();
    let mut matching = index.artifacts.values().filter(|artifact| {
        matches_path(
            &index.fragments,
            id(&artifact["pathFragmentId"]).unwrap(),
            relative_path,
            true,
        )
        .unwrap()
    });
    let mut alternate = (*matching.next().expect("missing input for negative control")).clone();
    assert!(matching.next().is_none());
    let original = alternate["id"].clone();
    let new_id = Value::from(
        index
            .artifacts
            .keys()
            .max()
            .unwrap()
            .checked_add(1)
            .unwrap(),
    );
    alternate["id"] = new_id.clone();
    graph["artifacts"].as_array_mut().unwrap().push(alternate);
    let mut replaced = false;
    for depset in graph["depSetOfFiles"].as_array_mut().unwrap() {
        if let Some(inputs) = depset
            .get_mut("directArtifactIds")
            .and_then(Value::as_array_mut)
        {
            for input in inputs.iter_mut().filter(|input| **input == original) {
                *input = new_id.clone();
                replaced = true;
            }
        }
    }
    assert!(replaced);
    serde_json::to_vec(&graph).unwrap()
}

#[test]
fn bazel_edge_rejects_same_path_with_another_artifact_id() {
    let edge = DeclaredEdge {
        producer: ("@@//pkg:build_script", "CargoBuildScriptRun"),
        consumer: ("@@//pkg:lib", "Rustc"),
        source_path: "pkg/grammar.lalrpop",
        output_path: "pkg/build_script.out_dir",
    };
    let mut graph = serde_json::json!({
        "actions": [
            {"targetId": 1, "configurationId": 1, "mnemonic": "CargoBuildScriptRun",
             "inputDepSetIds": [1], "outputIds": [2]},
            {"targetId": 2, "configurationId": 1, "mnemonic": "Rustc", "inputDepSetIds": [2]}
        ],
        "targets": [{"id": 1, "label": "//pkg:build_script"}, {"id": 2, "label": "//pkg:lib"}],
        "configuration": [{"id": 1}],
        "artifacts": [
            {"id": 1, "pathFragmentId": 2},
            {"id": 2, "pathFragmentId": 7, "isTreeArtifact": true},
            {"id": 3, "pathFragmentId": 7, "isTreeArtifact": true}
        ],
        "depSetOfFiles": [
            {"id": 1, "directArtifactIds": [1]},
            {"id": 2, "transitiveDepSetIds": [3]},
            {"id": 3, "directArtifactIds": [2]}
        ],
        "pathFragments": [
            {"id": 1, "label": "pkg"},
            {"id": 2, "label": "grammar.lalrpop", "parentId": 1},
            {"id": 3, "label": "bazel-out"},
            {"id": 4, "label": "target-config", "parentId": 3},
            {"id": 5, "label": "bin", "parentId": 4},
            {"id": 6, "label": "pkg", "parentId": 5},
            {"id": 7, "label": "build_script.out_dir", "parentId": 6}
        ]
    });
    check_bazel_edge(&serde_json::to_vec(&graph).unwrap(), &edge).unwrap();

    graph["depSetOfFiles"][2]["directArtifactIds"][0] = Value::from(3);
    assert_eq!(
        check_bazel_edge(&serde_json::to_vec(&graph).unwrap(), &edge).unwrap_err(),
        "Bazel consumer does not use the producer's tree artifact ID"
    );
}
