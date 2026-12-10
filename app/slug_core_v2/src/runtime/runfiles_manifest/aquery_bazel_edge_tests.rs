//! Pinned Bazel jsonproto evidence for one generated-input declaration.

use std::collections::HashMap;
use std::collections::HashSet;

use serde_json::Value;

use super::DeclaredEdge;

const MAX_GRAPH_BYTES: usize = 16 << 20;

type Index<'a> = HashMap<u32, &'a Value>;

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
    fn main_label(label: &str) -> Option<&str> {
        let label = label.strip_prefix("@@").unwrap_or(label);
        label.starts_with("//").then_some(label)
    }

    let expected_label = main_label(expected.0)
        .ok_or_else(|| "the Bazel edge requires a main-repository owner".to_owned())?;
    let mut selected = None;
    for action in rows(graph, "actions")? {
        let target = lookup(targets, id(&action["targetId"])?, "target")?;
        if main_label(text(target, "label")?) != Some(expected_label)
            || text(action, "mnemonic")? != expected.1
        {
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
    if json.len() > MAX_GRAPH_BYTES {
        return Err("Bazel edge graph exceeds its receipt byte bound".into());
    }
    let graph: Value = serde_json::from_slice(json).map_err(|error| error.to_string())?;
    let targets = index(&graph, "targets")?;
    let configs = index(&graph, "configuration")?;
    let artifacts = index(&graph, "artifacts")?;
    let sets = index(&graph, "depSetOfFiles")?;
    let fragments = index(&graph, "pathFragments")?;
    let producer = select_action(&graph, &targets, edge.producer)?;
    let consumer = select_action(&graph, &targets, edge.consumer)?;

    let configuration = id(&producer["configurationId"])?;
    if configuration != id(&consumer["configurationId"])?
        || flag(lookup(&configs, configuration, "configuration")?, "isTool")?
    {
        return Err("the Bazel edge requires one target configuration".into());
    }
    walk(fragments.keys().copied(), |fragment, push| {
        let fragment = lookup(&fragments, fragment, "path fragment")?;
        let label = text(fragment, "label")?;
        if label.is_empty() || matches!(label, "." | "..") || label.contains(['/', '\0']) {
            return Err("invalid Bazel path fragment component".into());
        }
        if let Some(parent) = parent(fragment)? {
            push(parent);
        }
        Ok(())
    })?;
    for artifact in artifacts.values() {
        lookup(
            &fragments,
            id(&artifact["pathFragmentId"])?,
            "path fragment",
        )?;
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
