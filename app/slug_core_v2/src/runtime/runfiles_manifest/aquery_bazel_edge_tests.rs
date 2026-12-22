//! Pinned Bazel jsonproto evidence for the typed action comparison tests.

#[cfg(feature = "installed-cquery-diagnostic")]
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;

use serde_json::Value;

use super::DeclaredArgsObservation;
use super::DeclaredEdge;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::cargo_build_script_fields as cargo_fields;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::edges::ConfigurationTokens;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::edges::EdgeAction;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::edges::EdgeGraph;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::edges::InputRef;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::edges::MAX_ACTION_INPUT_MEMBERSHIPS;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::edges::MAX_INPUT_WORK;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::edges::MembershipStorage;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::edges::SourcePaths;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::edges::SourceSymlink;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::file_write_text;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::inventory;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::repo_mapping;
#[cfg(feature = "installed-cquery-diagnostic")]
use super::rustc_crate_root;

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

pub(super) fn rows<'a>(record: &'a Value, field: &str) -> Result<&'a [Value], String> {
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

pub(super) fn environment_pair(record: &Value) -> Result<(&str, &str), String> {
    let key = text(record, "key")?;
    if key.is_empty() {
        return Err("invalid Bazel empty environment key".into());
    }
    // The pinned jsonproto printer omits default-valued proto3 strings.
    let value = match record.get("value") {
        None => "",
        Some(value) => value.as_str().ok_or("invalid Bazel value string")?,
    };
    Ok((key, value))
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
    bounded_input_artifacts(action, sets, artifacts, usize::MAX, |_| Ok(()))
}

fn bounded_input_artifacts(
    action: &Value,
    sets: &Index<'_>,
    artifacts: &Index<'_>,
    max_memberships: usize,
    mut charge: impl FnMut(usize) -> Result<(), String>,
) -> Result<HashSet<u32>, String> {
    let roots = rows(action, "inputDepSetIds")?;
    charge(roots.len())?;
    let roots = roots.iter().map(id).collect::<Result<Vec<_>, _>>()?;
    let mut inputs = HashSet::new();
    walk(roots, |set_id, push| {
        charge(1)?;
        let set = lookup(sets, set_id, "input depset")?;
        let direct = rows(set, "directArtifactIds")?;
        charge(direct.len())?;
        for artifact in direct {
            let artifact = id(artifact)?;
            lookup(artifacts, artifact, "artifact")?;
            if inputs.len() == max_memberships && !inputs.contains(&artifact) {
                return Err("Bazel edge membership limit".into());
            }
            inputs.insert(artifact);
        }
        let children = rows(set, "transitiveDepSetIds")?;
        charge(children.len())?;
        for child in children {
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
    metered_artifact_components(fragments, fragment, max_bytes, || Ok(()))
}

fn metered_artifact_components<'a>(
    fragments: &Index<'a>,
    fragment: u32,
    max_bytes: usize,
    mut visit: impl FnMut() -> Result<(), String>,
) -> Result<Vec<&'a str>, String> {
    let mut components = Vec::new();
    let mut next = Some(fragment);
    let mut bytes = 0usize;
    while let Some(fragment) = next {
        visit()?;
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
pub(super) fn bazel_owner_label(label: &str) -> String {
    // ActionGraphDump uses Label.toString(), which omits the main repo's
    // canonical prefix. There is no mapping for other spellings here.
    if label.starts_with("//") {
        format!("@@{label}")
    } else {
        label.to_owned()
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn optional_id(record: &Value, field: &str) -> Result<Option<u32>, String> {
    record
        .get(field)
        .filter(|value| value.as_u64() != Some(0))
        .map(id)
        .transpose()
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn configuration_role(
    index: &BazelGraph<'_>,
    config_id: Option<u32>,
) -> Result<inventory::ConfigurationRole, String> {
    use inventory::ConfigurationRole;

    let Some(config_id) = config_id else {
        return Ok(ConfigurationRole::Unconfigured);
    };
    let configuration = lookup(&index.configs, config_id, "configuration")?;
    let tool = flag(configuration, "isTool")?;
    if text(configuration, "checksum")? == "none" {
        if tool {
            return Err("Bazel null configuration is marked as a tool".into());
        }
        Ok(ConfigurationRole::Unconfigured)
    } else if tool {
        Ok(ConfigurationRole::Exec)
    } else {
        Ok(ConfigurationRole::Target)
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn collect_bazel_declarations(
    bytes: &[u8],
    inventory: &mut inventory::DeclarationInventory,
) -> Result<(), String> {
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
        let owner = bazel_owner_label(label);
        let family = mnemonic.to_owned();
        let role = configuration_role(&index, optional_id(action, "configurationId")?)?;
        let declared = rows(action, "outputIds")?;
        if declared.len() > inventory::MAX_OUTPUT_NAMES {
            return Err("Bazel action exceeds its declaration output count bound".into());
        }
        let primary = optional_id(action, "primaryOutputId")?;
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

#[cfg(feature = "installed-cquery-diagnostic")]
fn debit(remaining: &mut usize, amount: usize, refusal: &str) -> Result<(), String> {
    *remaining = remaining
        .checked_sub(amount)
        .ok_or_else(|| refusal.to_owned())?;
    Ok(())
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn component_bytes(components: &[&str]) -> usize {
    components.iter().map(|part| part.len()).sum::<usize>() + components.len().saturating_sub(1)
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn unproduced_input(components: &[&str]) -> Result<Option<InputRef>, String> {
    match components {
        ["bazel-out", "stable-status.txt"] => Ok(Some(InputRef::StableStatus)),
        ["bazel-out", "volatile-status.txt"] => Ok(Some(InputRef::VolatileStatus)),
        ["bazel-out", ..] => Err("Bazel generated input lacks a declaring action".into()),
        _ => Ok(None),
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[derive(Clone, Copy)]
enum UnproducedInput {
    Status(InputRef),
    Source(u32),
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn repeated_source_symlink(
    action: &Value,
    source: u32,
    index: &BazelGraph<'_>,
    bytes_left: &mut usize,
    work_left: &mut usize,
) -> Result<SourceSymlink, String> {
    let artifact = lookup(&index.artifacts, source, "artifact")?;
    if flag(artifact, "isTreeArtifact")? {
        return Err("repeated Bazel symlink target is a tree".into());
    }
    let components = metered_artifact_components(
        &index.fragments,
        id(&artifact["pathFragmentId"])?,
        inventory::MAX_PATH_BYTES.min(*bytes_left),
        || debit(work_left, 1, "Bazel edge input work limit"),
    )?;
    debit(
        bytes_left,
        component_bytes(&components),
        "Bazel edge name storage limit",
    )?;
    let raw_platform = text(action, "executionPlatform")?;
    if raw_platform.len() > inventory::MAX_PATH_BYTES {
        return Err("Bazel symlink platform label size limit".into());
    }
    let platform = bazel_owner_label(raw_platform);
    slug_identity_v2::CanonicalLabel::parse(&platform)?;
    debit(
        bytes_left,
        platform.capacity(),
        "Bazel edge name storage limit",
    )?;
    Ok(SourceSymlink {
        path: components.join("/"),
        platform,
    })
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn collect_bazel_edges(bytes: &[u8]) -> Result<EdgeGraph, String> {
    collect_bazel_edges_with_configurations(bytes, None)
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn collect_bazel_edges_with_configurations(
    bytes: &[u8],
    configuration_tokens: Option<&mut ConfigurationTokens>,
) -> Result<EdgeGraph, String> {
    collect_bazel_projection(bytes, false, configuration_tokens, None, None, None, None, None, None, None, None, None)
        .map(|(graph, _)| graph)
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn collect_bazel_dep_info_edges(
    bytes: &[u8],
    tokens: &mut ConfigurationTokens,
    files: &mut super::dep_info::BazelFiles<'_>,
) -> Result<EdgeGraph, String> {
    collect_bazel_projection(bytes, false, Some(tokens), None, None, None, None, Some(files), None, None, None, None)
        .map(|(graph, _)| graph)
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn collect_bazel_cargo_fields(
    bytes: &[u8],
) -> Result<(EdgeGraph, Result<cargo_fields::CapturedSpawnFields, String>), String> {
    let (graph, capture) = collect_bazel_projection(
        bytes, true, None, None, None, None, None, None, None, None, None, None,
    )?;
    Ok((
        graph,
        capture.unwrap_or_else(|| Err("Bazel cache-leaf target action is absent".into())),
    ))
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) type RepoMappingCapture = Result<(usize, Vec<u8>), String>;

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn collect_bazel_repo_mapping(
    bytes: &[u8],
    configuration_tokens: Option<&mut ConfigurationTokens>,
) -> Result<(EdgeGraph, RepoMappingCapture), String> {
    let (graph, manifest, _) =
        collect_bazel_file_fields(bytes, configuration_tokens, true, false, None, None)?;
    Ok((
        graph,
        manifest.expect("repository mapping capture requested"),
    ))
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) type FileWriteCapture = Result<LiteralFileWrites, (Option<usize>, String)>;

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) struct LiteralFileWrites {
    pub(super) fields: BTreeMap<usize, FileWriteFields>,
    pub(super) includes_empty: bool,
}

#[cfg(feature = "installed-cquery-diagnostic")]
struct FileWriteObservation<'a> {
    capture: FileWriteCapture,
    text: Option<file_write_text::FileWriteText<'a>>,
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) struct FileWriteFields {
    contents: String,
    executable: bool,
    platform: slug_identity_v2::CanonicalLabel,
}

#[cfg(feature = "installed-cquery-diagnostic")]
impl FileWriteFields {
    pub(super) fn contents(&self) -> &str {
        &self.contents
    }

    pub(super) fn compare(
        &self,
        contents: &str,
        executable: bool,
        platform: &slug_identity_v2::CanonicalLabel,
    ) -> Result<(), &'static str> {
        // Both action models retain Bazel's internal Latin-1 byte string.
        // Compare its exact scalars after protobuf JSON decoding.
        if self.contents != contents {
            return Err("literal FileWrite contents differ");
        }
        if self.executable != executable {
            return Err("literal FileWrite executable bit differs");
        }
        if &self.platform != platform {
            return Err("literal FileWrite execution platform differs");
        }
        Ok(())
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn collect_bazel_file_fields(
    bytes: &[u8],
    configuration_tokens: Option<&mut ConfigurationTokens>,
    compare_manifest: bool,
    compare_file_write: bool,
    crate_root: Option<&mut rustc_crate_root::BazelCapture<'_>>,
    file_write_text: Option<Result<&[u8], &str>>,
) -> Result<
    (
        EdgeGraph,
        Option<RepoMappingCapture>,
        Option<FileWriteCapture>,
    ),
    String,
> {
    collect_bazel_file_fields_with_dirnames(
        bytes, configuration_tokens, compare_manifest, compare_file_write, crate_root, file_write_text, None, None, None, None,
        None, None,
    )
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn collect_bazel_file_fields_with_dirnames(
    bytes: &[u8],
    configuration_tokens: Option<&mut ConfigurationTokens>,
    compare_manifest: bool,
    compare_file_write: bool,
    crate_root: Option<&mut rustc_crate_root::BazelCapture<'_>>,
    file_write_text: Option<Result<&[u8], &str>>,
    dirnames: Option<&mut super::rustc_dirname_pair::BazelCapture<'_>>,
    dep_info: Option<&mut super::dep_info::BazelFiles<'_>>,
    wrapper: Option<&mut super::rustc_wrapper_pair::BazelCapture>,
    fixed: Option<&mut Option<Result<super::fixed_environment::BazelCapture, &'static str>>>,
    native_text: Option<Result<super::fixed_environment::NativeTextRoster<'_>, &'static str>>,
    family_commands: Option<&mut cargo_fields::BazelFamilyCommands>,
) -> Result<(EdgeGraph, Option<RepoMappingCapture>, Option<FileWriteCapture>), String> {
    let mut manifest = None;
    let mut file_write = (compare_file_write || file_write_text.is_some()).then(|| {
        let text = file_write_text
            .map(|bytes| {
                let bytes = bytes.map_err(str::to_owned)?;
                file_write_text::FileWriteText::parse(bytes).map_err(str::to_owned)
            })
            .transpose();
        let (text, capture) = match text {
            Ok(text) if compare_file_write => {
                let capture = Ok(LiteralFileWrites {
                    fields: BTreeMap::new(),
                    includes_empty: text.is_some(),
                });
                (text, capture)
            }
            Ok(_) => (
                None,
                Err((None, "Bazel FileWrite witness was not requested".into())),
            ),
            Err(error) => (None, Err((None, error))),
        };
        FileWriteObservation { capture, text }
    });
    let (graph, _) = collect_bazel_projection(
        bytes,
        false,
        configuration_tokens,
        compare_manifest.then_some(&mut manifest),
        file_write.as_mut(),
        crate_root,
        dirnames,
        dep_info,
        wrapper,
        fixed,
        native_text,
        family_commands,
    )?;
    let manifest = compare_manifest
        .then(|| manifest.unwrap_or_else(|| Err("Bazel root repository mapping is absent".into())));
    let file_write = file_write.map(|observation| {
        if observation.text.is_some_and(|text| !text.is_complete()) && observation.capture.is_ok() {
            Err((None, "unknown or excess Bazel FileWrite text row".into()))
        } else {
            observation.capture
        }
    });
    Ok((graph, manifest, file_write))
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn join_file_write_text(
    raw: &Value,
    index: &BazelGraph<'_>,
    owner: &str,
    rows: &mut file_write_text::FileWriteText<'_>,
    work_left: &mut usize,
) -> Result<Option<String>, String> {
    let [sole] = self::rows(raw, "outputIds")? else {
        return Err("Bazel FileWrite text join requires a sole output".into());
    };
    let output = id(sole)?;
    if optional_id(raw, "primaryOutputId")? != Some(output) {
        return Err("Bazel FileWrite text join requires the primary output ID".into());
    }
    let artifact = lookup(&index.artifacts, output, "artifact")?;
    if flag(artifact, "isTreeArtifact")? {
        return Err("Bazel FileWrite text join requires a regular output".into());
    }
    let path = metered_artifact_components(
        &index.fragments,
        id(&artifact["pathFragmentId"])?,
        inventory::MAX_PATH_BYTES,
        || debit(work_left, 1, "Bazel FileWrite text join path work limit"),
    )?
    .join("/");
    let row = rows
        .take(owner, &path)
        .ok_or("missing or ambiguous Bazel FileWrite text counterpart")?;
    let config = optional_id(raw, "configurationId")?
        .ok_or("Bazel FileWrite text join requires a configuration ID")?;
    let config = lookup(&index.configs, config, "configuration")?;
    let mut checksum = [0; 32];
    let raw_checksum = text(config, "checksum")?;
    if raw_checksum.bytes().any(|byte| byte.is_ascii_uppercase())
        || hex::decode_to_slice(raw_checksum, &mut checksum).is_err()
        || row.configuration != text(config, "mnemonic")?
        || row.key != text(raw, "actionKey")?
    {
        return Err("Bazel FileWrite text configuration or ActionKey differs".into());
    }
    let platform = raw
        .get("executionPlatform")
        .map(|value| {
            let label = value
                .as_str()
                .ok_or("invalid Bazel FileWrite jsonproto execution platform")?;
            file_write_text::label(label)
        })
        .transpose()?;
    if platform != row.platform {
        return Err("Bazel FileWrite text execution platform differs".into());
    }
    let body = raw
        .get("fileContents")
        .map(|_| text(raw, "fileContents"))
        .transpose()?;
    let executable = flag(raw, "isExecutable")?;
    let Some((encoded, text_executable)) = row.contents else {
        if body.is_some_and(|body| !body.is_empty()) || executable {
            return Err("Bazel FileWrite text omits expected provider facts".into());
        }
        return Ok(None);
    };
    let decoded = file_write_text::decode_body(encoded)?;
    if body.unwrap_or("") != decoded || executable != text_executable {
        return Err("Bazel FileWrite text provider body or mode differs".into());
    }
    Ok(Some(decoded))
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn capture_file_write(
    raw: &Value,
    artifacts: &Index<'_>,
    bytes_left: &mut usize,
    witnessed_contents: Option<&str>,
) -> Result<Option<FileWriteFields>, String> {
    let contents = match witnessed_contents {
        Some(contents) => contents,
        None if raw.get("fileContents").is_some() => {
            let contents = text(raw, "fileContents")?;
            if contents.is_empty() {
                return Ok(None);
            }
            contents
        }
        // Without text an omitted default string does not prove a literal.
        None => return Ok(None),
    };
    let [sole] = rows(raw, "outputIds")? else {
        return Err("Bazel literal FileWrite requires a sole output".into());
    };
    let output = id(sole)?;
    if optional_id(raw, "primaryOutputId")? != Some(output)
        || flag(lookup(artifacts, output, "artifact")?, "isTreeArtifact")?
        || raw.get("unresolvedSymlinkTarget").is_some()
        || raw.get("templateContent").is_some()
        || flag(raw, "discoversInputs")?
        || text(raw, "actionKey")?.is_empty()
    {
        return Err("Bazel literal FileWrite has unsupported action facts".into());
    }
    for field in [
        "inputDepSetIds",
        "arguments",
        "environmentVariables",
        "executionInfo",
        "paramFiles",
        "substitutions",
    ] {
        if !rows(raw, field)?.is_empty() {
            return Err(format!("Bazel literal FileWrite has unexpected {field}"));
        }
    }
    let raw_platform = text(raw, "executionPlatform")?;
    if raw_platform.len() > inventory::MAX_PATH_BYTES {
        return Err("Bazel literal FileWrite execution platform exceeds its byte bound".into());
    }
    debit(
        bytes_left,
        contents.len() + raw_platform.len(),
        "Bazel literal FileWrite byte bound",
    )?;
    if !contents
        .chars()
        .all(|character| u32::from(character) <= 255)
    {
        return Err("Bazel literal FileWrite has invalid internal Latin-1 contents".into());
    }
    Ok(Some(FileWriteFields {
        contents: contents.to_owned(),
        executable: flag(raw, "isExecutable")?,
        platform: slug_identity_v2::CanonicalLabel::parse(&bazel_owner_label(raw_platform))?,
    }))
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn capture_repo_mapping(
    raw: &Value,
    action: usize,
    artifacts: &Index<'_>,
) -> Result<(usize, Vec<u8>), String> {
    let [sole] = rows(raw, "outputIds")? else {
        return Err("Bazel repository mapping requires a sole output".into());
    };
    let output = id(sole)?;
    if optional_id(raw, "primaryOutputId")? != Some(output)
        || flag(lookup(artifacts, output, "artifact")?, "isTreeArtifact")?
        || raw.get("unresolvedSymlinkTarget").is_some()
    {
        return Err("Bazel repository mapping requires its exact primary file".into());
    }
    // An omitted proto3 bool is false. The first slice requires nonempty
    // contents, so an omitted string never becomes a successful empty file.
    if flag(raw, "isExecutable")? {
        return Err("Bazel repository mapping executable mode differs".into());
    }
    let bytes = repo_mapping::latin1_bytes(text(raw, "fileContents")?)?;
    Ok((action, bytes))
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn collect_bazel_projection(
    bytes: &[u8],
    capture_cargo: bool,
    configuration_tokens: Option<&mut ConfigurationTokens>,
    mut manifest: Option<&mut Option<RepoMappingCapture>>,
    mut file_write: Option<&mut FileWriteObservation<'_>>,
    mut crate_root: Option<&mut rustc_crate_root::BazelCapture<'_>>,
    mut dirnames: Option<&mut super::rustc_dirname_pair::BazelCapture<'_>>,
    mut dep_info: Option<&mut super::dep_info::BazelFiles<'_>>,
    mut wrapper: Option<&mut super::rustc_wrapper_pair::BazelCapture>,
    mut fixed: Option<&mut Option<Result<super::fixed_environment::BazelCapture, &'static str>>>,
    native_text: Option<Result<super::fixed_environment::NativeTextRoster<'_>, &'static str>>,
    mut family_commands: Option<&mut cargo_fields::BazelFamilyCommands>,
) -> Result<
    (
        EdgeGraph,
        Option<Result<cargo_fields::CapturedSpawnFields, String>>,
    ),
    String,
> {
    use inventory::OutputPath;

    let raw_graph = read_graph(bytes)?;
    let mut rustc_family_work = MAX_INPUT_WORK;
    let rule_classes = (family_commands.is_some() || fixed.is_some())
        .then(|| index(&raw_graph, "ruleClasses").ok())
        .flatten();
    let index = BazelGraph::new(&raw_graph)?;
    let raw_actions = rows(&raw_graph, "actions")?;
    if raw_actions.len() > inventory::MAX_ACTIONS {
        return Err("Bazel edge action count limit".into());
    }
    let mut originals = Vec::with_capacity(raw_actions.len());
    let mut actions = Vec::<EdgeAction>::with_capacity(raw_actions.len());
    let mut max_output_depth = 0;
    let mut producers = HashMap::<u32, (usize, usize)>::new();
    let mut owners = HashMap::new();
    let mut bytes_left = inventory::MAX_INVENTORY_BYTES;
    let mut names_left = inventory::MAX_OUTPUT_NAMES;
    for raw in raw_actions {
        let target_id = id(&raw["targetId"])?;
        let target = lookup(&index.targets, target_id, "target")?;
        let config_id = optional_id(raw, "configurationId")?;
        let role = configuration_role(&index, config_id)?;
        if !rows(raw, "aspectDescriptorIds")?.is_empty() {
            return Err("Bazel aspects are unsupported in the production edge comparison".into());
        }
        let label = text(target, "label")?;
        let family = text(raw, "mnemonic")?;
        if label.is_empty()
            || label.len() > inventory::MAX_PATH_BYTES
            || family.is_empty()
            || family.len() > inventory::MAX_FAMILY_BYTES
        {
            return Err("invalid Bazel edge owner or mnemonic length".into());
        }
        let declared = rows(raw, "outputIds")?;
        if declared.is_empty() {
            return Err("Bazel edge action lacks declared artifact outputs".into());
        }
        debit(
            &mut names_left,
            declared.len(),
            "Bazel edge output count limit",
        )?;
        let primary = optional_id(raw, "primaryOutputId")?;
        if let [single] = declared {
            let output = id(single)?;
            if let Some(&(action, _)) = producers.get(&output) {
                if family != "Symlink"
                    || primary != Some(output)
                    || flag(
                        lookup(&index.artifacts, output, "artifact")?,
                        "isTreeArtifact",
                    )?
                    || originals[action] != raw
                {
                    return Err("unproved repeated Bazel output declaration".into());
                }
                actions[action].repeated += 1;
                continue;
            }
        }

        let owner = bazel_owner_label(label);
        let family = family.to_owned();
        debit(
            &mut bytes_left,
            owner.capacity() + family.capacity(),
            "Bazel edge name storage limit",
        )?;
        let mut outputs = Vec::with_capacity(declared.len());
        let mut saw_primary = primary.is_none();
        for output in declared {
            let output = id(output)?;
            saw_primary |= primary == Some(output);
            let artifact = lookup(&index.artifacts, output, "artifact")?;
            let components = artifact_components(
                &index.fragments,
                id(&artifact["pathFragmentId"])?,
                inventory::MAX_PATH_BYTES.min(bytes_left),
            )?;
            // Every successful family role resolves through this producer
            // index and walks this same immutable, unshortened fragment chain.
            max_output_depth = max_output_depth.max(components.len());
            debit(
                &mut bytes_left,
                component_bytes(&components),
                "Bazel edge name storage limit",
            )?;
            let path = match components.as_slice() {
                ["bazel-out", _, "bin", relative @ ..] if !relative.is_empty() => {
                    OutputPath::Bin(relative.join("/"))
                }
                _ => OutputPath::Other(components.join("/")),
            };
            outputs.push((path, output));
        }
        if !saw_primary {
            return Err("Bazel primary output ID is absent from its declaration".into());
        }
        outputs.sort_unstable();
        if outputs.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err("Bazel action has duplicate output names".into());
        }
        for (slot, (path, output)) in outputs.iter().enumerate() {
            if producers.insert(*output, (actions.len(), slot)).is_some() {
                return Err("unproved repeated Bazel output declaration".into());
            }
            if let Some(files) = dep_info.as_deref_mut()
                && files.requests(path)
            {
                let artifact = lookup(&index.artifacts, *output, "artifact")?;
                let components = artifact_components(
                    &index.fragments,
                    id(&artifact["pathFragmentId"])?,
                    inventory::MAX_PATH_BYTES,
                )?;
                files.record_components(
                    &components, actions.len(), slot, flag(artifact, "isTreeArtifact")?,
                );
            }
        }
        let next_owner = owners.len();
        let owner_id = *owners.entry((target_id, config_id)).or_insert(next_owner);
        let projected_config = match role {
            inventory::ConfigurationRole::Unconfigured => 0,
            _ => config_id.expect("configured Bazel role requires an ID") as usize,
        };
        originals.push(raw);
        actions.push(EdgeAction {
            owner,
            owner_id,
            config_id: projected_config,
            role,
            family,
            outputs: outputs.into_iter().map(|(path, _)| path).collect(),
            solib_portable_output: None,
            inputs: None,
            source_inputs: Box::default(),
            source_symlink: None,
            repeated: 0,
        });
    }

    if let Some(fixed) = fixed.as_deref_mut() {
        // Use the same logical rows as the graph, after exact repeated-source
        // symlink folding. No declared-input/table traversal is repeated.
        let native_text = native_text.map(|roster| {
            let mut roster = roster?;
            for (ordinal, (raw, action)) in originals.iter().zip(&actions).enumerate() {
                if !matches!(
                    action.family.as_str(),
                    "SourceSymlinkManifest" | "RepoMappingManifest" | "SymlinkTree"
                ) {
                    continue;
                }
                let config = u32::try_from(action.config_id)
                    .ok()
                    .and_then(|id| index.configs.get(&id).copied());
                let configuration = config
                    .and_then(|row| row["mnemonic"].as_str())
                    .unwrap_or("");
                let platform = raw["executionPlatform"].as_str();
                let sole = raw["outputIds"].as_array().is_some_and(|rows| {
                    rows.len() == 1
                        && rows[0] == raw["primaryOutputId"]
                        && id(&rows[0])
                            .ok()
                            .and_then(|id| index.artifacts.get(&id).copied())
                            .is_some_and(|artifact| flag(artifact, "isTreeArtifact") == Ok(false))
                });
                let shape = sole
                    && action.outputs.len() == 1
                    && matches!(raw.get("executionPlatform"), None | Some(Value::String(_)))
                    && matches!(raw.get("discoversInputs"), None | Some(Value::Bool(false)))
                    && raw.get("unresolvedSymlinkTarget").is_none()
                    && raw
                        .get("arguments")
                        .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty));
                roster.observe(
                    &action.family,
                    &action.owner,
                    configuration,
                    platform,
                    raw["actionKey"].as_str().unwrap_or(""),
                    ordinal,
                    shape,
                );
            }
            Ok(roster)
        });
        *fixed = Some(super::fixed_environment::BazelCapture::capture_with_text(
            &originals,
            native_text,
        ));
    }
    if let Some(tokens) = configuration_tokens {
        tokens.capture_bazel_owner_platforms(&originals);
        for action in &actions {
            if action.config_id == 0 || tokens.contains(action.config_id) {
                continue;
            }
            let configuration = lookup(&index.configs, action.config_id as u32, "configuration")?;
            // KnownConfigurations uses the BEP configuration ID, the same
            // BuildOptions checksum Cquery uses for the configured target.
            let checksum = text(configuration, "checksum")?;
            let mut digest = [0; 32];
            if checksum.bytes().any(|byte| byte.is_ascii_uppercase())
                || hex::decode_to_slice(checksum, &mut digest).is_err()
            {
                return Err("invalid full Bazel action configuration checksum".into());
            }
            tokens.record(action.config_id, digest)?;
        }
    }
    let mut source_visits = 0;
    let mut source_paths = SourcePaths::default();
    let mut unproduced = HashMap::new();
    let mut status_ids = [None; 2];
    let mut build_info_templates = [None; 2];
    let mut work_left = MAX_INPUT_WORK;
    let mut family_paths = StdlibPaths {
        index: &index,
        parents: Some(HashMap::new()),
    };
    let mut membership_storage = MembershipStorage::default();
    let mut capture = None;
    let mut file_write_bytes_left = 1 << 20;
    let mut file_write_work_left = 65_536;
    let native_environment_keys = super::fixed_environment::NativeKeys::new();
    // Optional key hashing has its own bounded work, never debit edge pairing.
    let mut native_key_work = if fixed.is_some() { 65_536usize } else { 0 };
    let mut release_fixed_work = if fixed.is_some() { MAX_INPUT_WORK } else { 0 };
    for (ordinal, (raw, action)) in originals.iter().copied().zip(&mut actions).enumerate() {
        let raw_inputs = bounded_input_artifacts(
            raw,
            &index.sets,
            &index.artifacts,
            MAX_ACTION_INPUT_MEMBERSHIPS,
            |work| debit(&mut work_left, work, "Bazel edge input work limit"),
        )?;
        if let Some(capture) = crate_root.as_deref_mut()
            && action.owner == rustc_crate_root::OWNER
            && action.family == "Rustc"
            && action.role == inventory::ConfigurationRole::Target
            && let Some(coordinates) = capture_rustc_crate_root(
                raw,
                ordinal,
                &index,
                &raw_inputs,
                &originals,
                &producers,
                capture.witness,
                &mut work_left,
            )?
            && capture.coordinates.replace(coordinates).is_some()
        {
            return Err("ambiguous Bazel Rustc crate-root action".into());
        }
        if let Some(capture) = dirnames.as_deref_mut()
            && action.owner == rustc_crate_root::OWNER
            && action.family == "Rustc"
            && action.role == inventory::ConfigurationRole::Target
        {
            capture_bazel_rustc_dirnames(capture, raw, ordinal, &index, &raw_inputs, &originals, &producers);
        }
        let mut inputs = Vec::new();
        let mut source_inputs = Vec::new();
        let mut only_input_source = None;
        if action.family == "SolibSymlink"
            && action.config_id != 0
            && raw_inputs.len() == 1
            && let Some(&input) = raw_inputs.iter().next()
            && producers.contains_key(&input)
        {
            let (portable,proved_key)=bazel_portable_solib_output(raw,&index,input,&mut work_left,&mut native_key_work)?;
            if proved_key
                && let Some(Some(Ok(capture)))=fixed.as_deref_mut()
            {
                capture.record_solib_path_key(ordinal);
            }
            if let Some(path) = &portable {
                debit(&mut bytes_left, path.len(), "Bazel edge name storage limit")?;
            }
            action.solib_portable_output = portable;
        }
        for &input in &raw_inputs {
            if let Some(&(action, output)) = producers.get(&input) {
                inputs.push(InputRef::Produced { action, output }.pack()?);
                continue;
            }
            let projected = match unproduced.get(&input) {
                Some(projected) => *projected,
                None => {
                    let artifact = lookup(&index.artifacts, input, "artifact")?;
                    let components = metered_artifact_components(
                        &index.fragments,
                        id(&artifact["pathFragmentId"])?,
                        inventory::MAX_PATH_BYTES,
                        || debit(&mut work_left, 1, "Bazel edge input work limit"),
                    )?;
                    let role = unproduced_input(&components)?;
                    if flag(artifact, "isTreeArtifact")? {
                        return Err(if role.is_some() {
                            "Bazel workspace status input is a tree"
                        } else {
                            "Bazel unproduced source input is a tree"
                        }
                        .into());
                    }
                    let status = match role {
                        Some(InputRef::StableStatus) => Some(&mut status_ids[0]),
                        Some(InputRef::VolatileStatus) => Some(&mut status_ids[1]),
                        _ => None,
                    };
                    if let Some(status) = status {
                        if *status.get_or_insert(input) != input {
                            return Err(
                                "multiple Bazel artifact IDs for one workspace status role".into(),
                            );
                        }
                    }
                    let projected = match role {
                        Some(role) => UnproducedInput::Status(role),
                        None => {
                            debit(
                                &mut bytes_left,
                                component_bytes(&components),
                                "Bazel edge name storage limit",
                            )?;
                            let source=source_paths.insert(components.join("/"))?;
                            if let Some(kind)=super::fixed_environment::build_info_template_role(&components) {
                                build_info_templates[kind]=Some(source);
                            }
                            UnproducedInput::Source(source)
                        }
                    };
                    unproduced.insert(input, projected);
                    projected
                }
            };
            match projected {
                UnproducedInput::Status(role) => inputs.push(role.pack()?),
                UnproducedInput::Source(index) => {
                    source_visits += 1;
                    source_inputs.push(index);
                    if raw_inputs.len() == 1 {
                        only_input_source = Some(input);
                    }
                }
            }
        }
        if action.repeated != 0 {
            let source = only_input_source.ok_or("repeated Bazel symlink lacks a unique source")?;
            action.source_symlink = Some(repeated_source_symlink(
                raw,
                source,
                &index,
                &mut bytes_left,
                &mut work_left,
            )?);
        }
        inputs.sort_unstable();
        if inputs.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err("distinct Bazel input artifacts have the same special input role".into());
        }
        if action.family=="TranslateBuildInfo" && super::fixed_environment::build_info_owner_role(&action.owner)
            && raw_inputs.len()==2 && source_inputs.len()==1
            && let [status]=inputs.as_slice()
            && let Some(volatile)=match status.unpack() {
                InputRef::StableStatus=>Some(false),InputRef::VolatileStatus=>Some(true),_=>None,
            }
            && build_info_templates[usize::from(volatile)]==source_inputs.first().copied()
            && id(&raw["targetId"]).ok().and_then(|id|index.targets.get(&id))
                .and_then(|target|id(&target["ruleClassId"]).ok())
                .and_then(|id|rule_classes.as_ref()?.get(&id))
                .and_then(|class|class["name"].as_str())==Some("bazel_cc_build_info")
            && matches!(action.outputs.as_slice(),[OutputPath::Bin(path)]
                if super::fixed_environment::build_info_output_role(path,volatile))
            && optional_id(raw,"primaryOutputId").ok().flatten().and_then(|id|index.artifacts.get(&id))
                .is_some_and(|artifact|flag(artifact,"isTreeArtifact")==Ok(false))
            && let Some(Some(Ok(capture)))=fixed.as_deref_mut()
            && super::fixed_environment::proved_build_info_host_key(raw,volatile,&mut native_key_work)
        {
            capture.record_build_info_key(ordinal,volatile);
        }
        if action.owner == super::fixed_environment::RELEASE_RUSTC_OWNER
            && action.family == "Rustc"
            && let Some(Some(Ok(capture))) = fixed.as_deref_mut()
        {
            let roles = (|| {
                if action.role != inventory::ConfigurationRole::Target
                    || id(&raw["targetId"])
                        .ok()
                        .and_then(|id| index.targets.get(&id))
                        .and_then(|target| id(&target["ruleClassId"]).ok())
                        .and_then(|id| rule_classes.as_ref()?.get(&id))
                        .and_then(|class| class["name"].as_str())
                        != Some("rust_binary")
                {
                    return Err("release_bazel_consumer_class");
                }
                let primary = optional_id(raw, "primaryOutputId")
                    .ok()
                    .flatten()
                    .ok_or("release_bazel_consumer_primary")?;
                let &(producer, slot) = producers
                    .get(&primary)
                    .ok_or("release_bazel_consumer_primary")?;
                if producer != ordinal
                    || !matches!(action.outputs.get(slot),Some(OutputPath::Bin(path)) if path=="app/slug_cli_v2/slug")
                    || !index
                        .artifacts
                        .get(&primary)
                        .is_some_and(|artifact| flag(artifact, "isTreeArtifact") == Ok(false))
                {
                    return Err("release_bazel_consumer_primary");
                }
                capture_release_fixed_inputs(
                    raw,
                    &index,
                    &raw_inputs,
                    &producers,
                    &unproduced,
                    &originals,
                    &mut release_fixed_work,
                )
            })();
            capture.record_release_fixed(ordinal, raw, roles);
        }
        if let Some(wrapper) = wrapper.as_deref_mut()
            && let Ok(Some(primary)) = optional_id(raw, "primaryOutputId")
        {
            use super::rustc_wrapper_pair::{CACHE_OWNER, WRAPPER_OWNER};
            wrapper.observe(primary, |request| {
                const ROLE: &str = "rustc_wrapper_bazel_role";
                let &(_, primary_slot) = producers.get(&primary).filter(|row| row.0 == ordinal).ok_or(ROLE)?;
                let config = index.configs.get(&id(&raw["configurationId"]).map_err(|_| ROLE)?).ok_or(ROLE)?;
                let primary_output = index.artifacts.get(&primary).ok_or(ROLE)?;
                if action.owner != CACHE_OWNER || action.family != "Rustc"
                    || action.role != inventory::ConfigurationRole::Target
                    || flag(primary_output, "isTreeArtifact").map_err(|_| ROLE)?
                    || request.key.as_str() != text(raw, "actionKey").map_err(|_| ROLE)?
                    || request.configuration.as_str() != text(config, "checksum").map_err(|_| ROLE)?
                {
                    return Err(ROLE);
                }
                let paths = request.paths.as_ref().map(|paths| {
                    use super::rustc_wrapper_pair::BazelBoundPathRoles;
                    let Some(UnproducedInput::Source(source)) = unproduced.get(&paths.source).copied() else {
                        return Err(ROLE);
                    };
                    if !raw_inputs.contains(&paths.source) || !raw_inputs.contains(&paths.compiler) {
                        return Err(ROLE);
                    }
                    let primary = |artifact, family| {
                        let &(producer, output) = producers.get(&artifact).ok_or(ROLE)?;
                        let raw = originals[producer];
                        let node = index.artifacts.get(&artifact).ok_or(ROLE)?;
                        let [only] = rows(raw, "outputIds").map_err(|_| ROLE)? else { return Err(ROLE) };
                        if text(raw, "mnemonic").map_err(|_| ROLE)? != family
                            || flag(node, "isTreeArtifact").map_err(|_| ROLE)?
                            || !rows(raw, "aspectDescriptorIds").map_err(|_| ROLE)?.is_empty()
                            || raw.get("unresolvedSymlinkTarget").is_some()
                            || id(only).map_err(|_| ROLE)? != artifact
                            || optional_id(raw, "primaryOutputId").map_err(|_| ROLE)? != Some(artifact)
                        {
                            return Err(ROLE);
                        }
                        Ok((producer, output, raw))
                    };
                    let (compiler_producer, compiler_output, compiler) = primary(paths.compiler, "ExecutableSymlink")?;
                    let (producer, output, donor) = primary(paths.donor, "FileWrite")?;
                    if flag(donor, "isExecutable").map_err(|_| ROLE)?
                        || id(&donor["targetId"]).map_err(|_| ROLE)? != id(&compiler["targetId"]).map_err(|_| ROLE)?
                        || id(&donor["configurationId"]).map_err(|_| ROLE)? != id(&compiler["configurationId"]).map_err(|_| ROLE)?
                    {
                        return Err(ROLE);
                    }
                    let compiler_word = if request.wants_logical_words() {
                        (|| {
                            use sha2::Digest;
                            let artifact = index.artifacts.get(&paths.compiler).ok_or(ROLE)?;
                            let parts = metered_artifact_components(&index.fragments,
                                self::id(&artifact["pathFragmentId"]).map_err(|_| ROLE)?, inventory::MAX_PATH_BYTES,
                                || debit(&mut work_left, 1, "Bazel Rustc compiler work limit"),
                            ).map_err(|_| ROLE)?;
                            let hash = sha2::Sha256::digest(parts.join("/").as_bytes()).into();
                            let input = InputRef::Produced { action: compiler_producer, output: compiler_output }.pack()?;
                            Ok::<_, &'static str>((input, hash))
                        })().ok()
                    } else { None };
                    Ok(BazelBoundPathRoles {
                        positions: paths.positions,
                        source,
                        donor: InputRef::Produced { action: producer, output }.pack()?,
                        compiler: compiler_word,
                    })
                });
                let mut bound = request.resolve(ordinal, primary_slot, paths, |id, executable| {
                    let &(producer, output) = producers.get(&id).ok_or(ROLE)?;
                    let producer_row = originals[producer];
                    let artifact = index.artifacts.get(&id).ok_or(ROLE)?;
                    let family = text(producer_row, "mnemonic").map_err(|_| ROLE)?;
                    if !raw_inputs.contains(&id) || flag(artifact, "isTreeArtifact").map_err(|_| ROLE)?
                        || producer_row.get("unresolvedSymlinkTarget").is_some()
                        || matches!(family, "ExecutableSymlink" | "Symlink" | "UnresolvedSymlink" | "SymlinkTree")
                    {
                        return Err(ROLE);
                    }
                    if executable {
                        let target = index.targets.get(&self::id(&producer_row["targetId"]).map_err(|_| ROLE)?).ok_or(ROLE)?;
                        let config = optional_id(producer_row, "configurationId").map_err(|_| ROLE)?;
                        if family != "Rustc" || text(target, "label").map_err(|_| ROLE)? != WRAPPER_OWNER
                            || configuration_role(&index, config).map_err(|_| ROLE)? != inventory::ConfigurationRole::Exec
                            || optional_id(producer_row, "primaryOutputId").map_err(|_| ROLE)? != Some(id)
                        {
                            return Err(ROLE);
                        }
                    }
                    InputRef::Produced { action: producer, output }.pack()
                })?;
                request.bind_env_files(&mut bound, |id| {
                    use sha2::Digest;
                    let &(producer, output) = producers.get(&id).ok_or(ROLE)?;
                    let raw = originals[producer];
                    let artifact = index.artifacts.get(&id).ok_or(ROLE)?;
                    if !raw_inputs.contains(&id) || flag(artifact, "isTreeArtifact").map_err(|_| ROLE)?
                        || raw.get("unresolvedSymlinkTarget").is_some()
                        || !rows(raw, "aspectDescriptorIds").map_err(|_| ROLE)?.is_empty()
                        || matches!(text(raw, "mnemonic").map_err(|_| ROLE)?, "ExecutableSymlink" | "Symlink" | "UnresolvedSymlink" | "SymlinkTree")
                    { return Err(ROLE); }
                    let parts = metered_artifact_components(&index.fragments,
                        self::id(&artifact["pathFragmentId"]).map_err(|_| ROLE)?, inventory::MAX_PATH_BYTES,
                        || debit(&mut work_left, 1, "Bazel Rustc env File work limit"),
                    ).map_err(|_| ROLE)?;
                    let path = parts.join("/");
                    Ok((InputRef::Produced { action: producer, output }.pack()?, sha2::Sha256::digest(path.as_bytes()).into()))
                });
                request.bind_tree_roles(&mut bound, |id, role| {
                    let &(producer, output) = producers.get(&id).ok_or(ROLE)?;
                    let raw = originals[producer];
                    let artifact = index.artifacts.get(&id).ok_or(ROLE)?;
                    if !raw_inputs.contains(&id) || !flag(artifact, "isTreeArtifact").map_err(|_| ROLE)?
                        || raw.get("unresolvedSymlinkTarget").is_some()
                        || !rows(raw, "aspectDescriptorIds").map_err(|_| ROLE)?.is_empty()
                        || matches!(text(raw, "mnemonic").map_err(|_| ROLE)?, "ExecutableSymlink" | "Symlink" | "UnresolvedSymlink" | "SymlinkTree")
                    { return Err(ROLE); }
                    let parts = metered_artifact_components(&index.fragments,
                        self::id(&artifact["pathFragmentId"]).map_err(|_| ROLE)?, inventory::MAX_PATH_BYTES,
                        || debit(&mut work_left, 1, "Bazel Rustc Directory work limit"),
                    ).map_err(|_| ROLE)?;
                    let path = parts.join("/");
                    Ok((InputRef::Produced { action: producer, output }.pack()?, role.word_hash(&path)))
                });
                request.bind_stdlib_search(&mut bound, |work, record| {
                    let donor = request.paths.as_ref().ok_or("rustc_stdlib_bazel_member")?.donor;
                    let mut paths = StdlibPaths {
                        index: &index,
                        parents: None,
                    };
                    visit_stdlib_inputs(
                        donor,
                        &mut paths,
                        raw_inputs.iter().copied().map(StdlibInput::Raw),
                        &originals,
                        &producers,
                        work,
                        record,
                    )
                });
                request.bind_contributors(&mut bound, |id, required| {
                    let &(producer, output) = producers.get(&id).ok_or(ROLE)?;
                    let raw = originals[producer];
                    let artifact = index.artifacts.get(&id).ok_or(ROLE)?;
                    if (required && !raw_inputs.contains(&id)) || flag(artifact, "isTreeArtifact").map_err(|_| ROLE)?
                        || raw.get("unresolvedSymlinkTarget").is_some()
                        || !rows(raw, "aspectDescriptorIds").map_err(|_| ROLE)?.is_empty()
                        || !matches!(text(raw, "mnemonic").map_err(|_| ROLE)?, "Rustc" | "RustcMetadata") {
                        return Err(ROLE);
                    }
                    InputRef::Produced { action: producer, output }.pack()
                });
                Ok(bound)
            });
        }
        membership_storage.admit(inputs.len(), source_inputs.len())?;
        action.inputs = Some(inputs.into_boxed_slice());
        source_inputs.sort_unstable();
        action.source_inputs = source_inputs.into_boxed_slice();
        if let Some(manifest) = manifest.as_deref_mut()
            && repo_mapping::selects(action)
        {
            *manifest = Some(if manifest.is_some() {
                Err("Bazel root repository mapping is ambiguous".into())
            } else {
                capture_repo_mapping(raw, ordinal, &index.artifacts)
            });
        }
        if let Some(file_write) = file_write.as_deref_mut()
            && action.family == "FileWrite"
            && let Ok(fields) = &mut file_write.capture
        {
            let captured = if let Some(text) = file_write.text.as_mut() {
                join_file_write_text(raw, &index, &action.owner, text, &mut file_write_work_left)
                    .and_then(|contents| {
                        contents
                            .map(|contents| {
                                capture_file_write(
                                    raw,
                                    &index.artifacts,
                                    &mut file_write_bytes_left,
                                    Some(&contents),
                                )
                            })
                            .transpose()
                            .map(Option::flatten)
                    })
            } else {
                capture_file_write(raw, &index.artifacts, &mut file_write_bytes_left, None)
            };
            match captured {
                Ok(Some(captured)) => {
                    fields.fields.insert(ordinal, captured);
                }
                Ok(None) => (),
                Err(error) => file_write.capture = Err((Some(ordinal), error)),
            }
        }
        if let Some(capture)=family_commands.as_deref_mut()
            && capture.wants_rustc() && matches!(action.family.as_str(), "Rustc" | "RustcMetadata")
        {
            let captured=(||->Result<(),String>{
                let primary=optional_id(raw,"primaryOutputId")?.ok_or("Rustc family primary")?;
                let config=index.configs.get(&id(&raw["configurationId"])?).ok_or("Rustc family configuration")?;
                let target=index.targets.get(&id(&raw["targetId"])?).ok_or("Rustc family owner")?;
                let class=rule_classes.as_ref().and_then(|classes|id(&target["ruleClassId"]).ok().and_then(|id|classes.get(&id))).ok_or("Rustc family rule class")?;
                capture.bind_rustc(primary,ordinal,&action.family,text(raw,"actionKey")?,text(config,"checksum")?,text(class,"name")?,flag(raw,"discoversInputs")?,|artifact,role|{
                    if role<2 && !raw_inputs.contains(&artifact) || role>=2 && artifact!=primary {return None;}
                    let &(producer,slot)=producers.get(&artifact)?;
                    let row=index.artifacts.get(&artifact)?;
                    if flag(row,"isTreeArtifact").ok()? {return None;}
                    let producer_raw=originals[producer];
                    if role==0 {
                        let owner=index.targets.get(&id(&producer_raw["targetId"]).ok()?)?;
                        if text(owner,"label").ok()? != "@@rules_rust+//util/process_wrapper:process_wrapper"
                            || text(producer_raw,"mnemonic").ok()? != "Rustc"
                            || configuration_role(&index,Some(optional_id(producer_raw,"configurationId").ok()??)).ok()?!=inventory::ConfigurationRole::Exec {return None;}
                    } else if role==1 && text(producer_raw,"mnemonic").ok()? != "ExecutableSymlink" {return None;}
                    let parts=metered_artifact_components(&index.fragments,id(&row["pathFragmentId"]).ok()?,inventory::MAX_PATH_BYTES,
                        ||debit(&mut rustc_family_work,1,"Rustc family role path work")).ok()?;
                    Some((producer,slot,parts.join("/")))
                });
                capture.bind_ordered(
                    primary,
                    ordinal,
                    max_output_depth,
                    &mut rustc_family_work,
                    |request, work| {
                        bind_ordered_files(
                            request,
                            &mut family_paths,
                            &raw_inputs,
                            action
                                .inputs
                                .as_deref()
                                .ok_or("Rustc family declared inputs")?,
                            &originals,
                            &producers,
                            work,
                        )
                    },
                );
                Ok(())
            })();
            if captured.is_err(){capture.refuse_rustc();}
        }
        if let Some(capture)=family_commands.as_deref_mut()
            && let Some(family)=cargo_fields::CommandFamily::read(&action.family)
        {
            let captured = (|| -> Result<(),String> {
            let primary=optional_id(raw,"primaryOutputId")?.ok_or("family CommandAction lacks primary")?;
            let config=index.configs.get(&id(&raw["configurationId"])?).ok_or("family CommandAction configuration")?;
            let target=index.targets.get(&id(&raw["targetId"])?).ok_or("family CommandAction owner")?;
            let class=rule_classes.as_ref().and_then(|classes|id(&target["ruleClassId"]).ok().and_then(|id|classes.get(&id))).ok_or("family CommandAction rule class")?;
            if let Some(row)=capture.take(primary,family,text(raw,"actionKey")?,text(config,"checksum")?,text(class,"name")?,flag(raw,"discoversInputs")?) {
                let fields=capture_cargo_fields(raw,ordinal,&index,&raw_inputs,&producers,&unproduced,Some(&row.argv),Some(&originals));
                let runner=|producer:usize| {
                    let Some(raw)=originals.get(producer) else { return false };
                    let Some(target)=id(&raw["targetId"]).ok().and_then(|id|index.targets.get(&id)) else { return false };
                    text(target,"label").is_ok_and(|label|label=="@@rules_rust+//cargo/private/cargo_build_script_runner:runner")
                        && text(raw,"mnemonic").ok()==Some("Rustc")
                        && optional_id(raw,"configurationId").ok().and_then(|config|configuration_role(&index,config).ok())==Some(inventory::ConfigurationRole::Exec)
                };
                let executable = |producer:usize| originals.get(producer).is_some_and(|raw|
                    native_environment_keys.is_executable_symlink(raw));
                // Environment refusal does not affect the existing argv comparison.
                let fixed = rows(raw, "environmentVariables").ok();
                capture.record(ordinal,action,row,fields,&runner,fixed,&executable);
            }
            Ok(())
            })();
            if captured.is_err() {capture.refuse();}
        }
        if capture_cargo
            && action.owner == cargo_fields::OWNER
            && action.family == cargo_fields::FAMILY
            && action.role == inventory::ConfigurationRole::Target
        {
            capture = Some(if capture.is_some() {
                Err("Bazel cache-leaf target action is ambiguous".into())
            } else {
                capture_cargo_fields(raw, ordinal, &index, &raw_inputs, &producers, &unproduced, None, None)
            });
        }
    }
    // Ordered render evidence can use only the unspent part of this walk.
    if let Some(capture) = family_commands {
        capture.finish_rustc_binding(rustc_family_work);
    }
    Ok((
        EdgeGraph {
            actions,
            source_paths: source_paths.into_paths(),
            source_visits,
        },
        capture,
    ))
}

#[cfg(feature = "installed-cquery-diagnostic")]
struct StdlibPaths<'a> {
    index: &'a BazelGraph<'a>,
    // Only valid for this immutable graph. A value records the length and
    // digest of an ancestor path already checked against this exact donor.
    parents: Option<HashMap<(u32, u32), (usize, [u8; 32])>>,
}

#[cfg(feature = "installed-cquery-diagnostic")]
impl StdlibPaths<'_> {
    fn directory(
        &mut self,
        donor: u32,
        root: &[&str],
        fragment: u32,
        work: &mut usize,
    ) -> Result<Option<[u8; 32]>, &'static str> {
        use sha2::Digest;

        use crate::runtime::aquery_receipt::rustc_wrapper::MAX_STDLIB_FILES;
        const OPEN: &str = "rustc_stdlib_bazel_member";
        let charge = |left: &mut usize, n| debit(left, n, "Bazel Rustc stdlib work limit");
        charge(work, 1).map_err(|_| OPEN)?;
        let leaf = self.index.fragments.get(&fragment).ok_or(OPEN)?;
        let remaining = inventory::MAX_PATH_BYTES
            .checked_sub(text(leaf, "label").map_err(|_| OPEN)?.len())
            .ok_or(OPEN)?;
        let Some(parent) = parent(leaf).map_err(|_| OPEN)? else {
            return Ok(None);
        };
        // A shorter sibling may have populated the entry. Always pay for
        // this leaf and check the entire path, including its separator.
        let limit = remaining.checked_sub(1).ok_or(OPEN)?;
        if let Some(entries) = &self.parents {
            charge(work, 1).map_err(|_| OPEN)?;
            if let Some(&(bytes, digest)) = entries.get(&(donor, parent)) {
                return (bytes <= limit).then_some(Some(digest)).ok_or(OPEN);
            }
        }
        let parts =
            metered_artifact_components(&self.index.fragments, parent, limit, || charge(work, 1))
                .map_err(|_| OPEN)?;
        if !parts.starts_with(root) {
            return Ok(None);
        }
        let bytes = component_bytes(&parts);
        charge(work, 1 + bytes.div_ceil(64)).map_err(|_| OPEN)?;
        let digest = sha2::Sha256::digest(parts.join("/").as_bytes()).into();
        if let Some(entries) = &mut self.parents
            && entries.len() < MAX_STDLIB_FILES
        {
            let moves = if entries.len() == entries.capacity() {
                entries.len()
            } else {
                0
            };
            charge(work, 2 + moves).map_err(|_| OPEN)?;
            if entries.try_reserve(1).is_ok() {
                entries.insert((donor, parent), (bytes, digest));
            }
        }
        Ok(Some(digest))
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
enum StdlibInput {
    Raw(u32),
    Packed(super::edges::PackedInputRef),
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn visit_stdlib_inputs(
    donor_id: u32,
    paths: &mut StdlibPaths<'_>,
    inputs: impl IntoIterator<Item = StdlibInput>,
    originals: &[&Value],
    producers: &HashMap<u32, (usize, usize)>,
    work: &mut usize,
    record: &mut dyn FnMut(
        super::edges::PackedInputRef,
        [u8; 32],
        &mut usize,
    ) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let index = paths.index;
    const STDLIB: &str = "rustc_stdlib_bazel_member";
    let &(anchor, _) = producers.get(&donor_id).ok_or(STDLIB)?;
    let donor = originals[anchor];
    let target = id(&donor["targetId"]).map_err(|_| STDLIB)?;
    let configuration = id(&donor["configurationId"]).map_err(|_| STDLIB)?;
    let artifact = index.artifacts.get(&donor_id).ok_or(STDLIB)?;
    let path = metered_artifact_components(
        &index.fragments,
        id(&artifact["pathFragmentId"]).map_err(|_| STDLIB)?,
        inventory::MAX_PATH_BYTES,
        || debit(work, 1, "Bazel Rustc stdlib work limit"),
    )
    .map_err(|_| STDLIB)?;
    let (leaf, root) = path.split_last().ok_or(STDLIB)?;
    if *leaf != "rust.sysroot" || root.is_empty() {
        return Err(STDLIB);
    }
    for input in inputs {
        debit(work, 1, "Bazel Rustc stdlib work limit").map_err(|_| STDLIB)?;
        let (producer, output, raw) = match input {
            StdlibInput::Raw(artifact) => {
                let Some(&(producer, output)) = producers.get(&artifact) else {
                    continue;
                };
                (producer, output, Some(artifact))
            }
            StdlibInput::Packed(input) => {
                let InputRef::Produced { action, output } = input.unpack() else {
                    continue;
                };
                (action, output, None)
            }
        };
        let row = *originals.get(producer).ok_or(STDLIB)?;
        if text(row, "mnemonic").ok() != Some("Symlink")
            || id(&row["targetId"]).ok() != Some(target)
            || id(&row["configurationId"]).ok() != Some(configuration)
        {
            continue;
        }
        let [only] = rows(row, "outputIds").map_err(|_| STDLIB)? else {
            return Err(STDLIB);
        };
        let artifact = id(only).map_err(|_| STDLIB)?;
        // A packed member must round-trip through this graph's unique
        // declaration, even if another producer shares the directory.
        if let Some(raw) = raw {
            if raw != artifact {
                return Err(STDLIB);
            }
        } else if output != 0 || producers.get(&artifact) != Some(&(producer, output)) {
            return Err(STDLIB);
        }
        let member = index.artifacts.get(&artifact).ok_or(STDLIB)?;
        if flag(member, "isTreeArtifact").map_err(|_| STDLIB)?
            || row.get("unresolvedSymlinkTarget").is_some()
            || !rows(row, "aspectDescriptorIds")
                .map_err(|_| STDLIB)?
                .is_empty()
            || optional_id(row, "primaryOutputId").map_err(|_| STDLIB)? != Some(artifact)
        {
            return Err(STDLIB);
        }
        let fragment = id(&member["pathFragmentId"]).map_err(|_| STDLIB)?;
        let Some(hash) = paths.directory(donor_id, root, fragment, work)? else {
            continue;
        };
        record(
            InputRef::Produced {
                action: producer,
                output,
            }
            .pack()?,
            hash,
            work,
        )?;
    }
    Ok(())
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn cargo_operand_primary(
    script: Option<(usize, usize, u32)>,
    i: usize,
    kind: crate::runtime::aquery_receipt::rustc_wrapper::WrapperOperand,
    artifact: u32,
) -> Option<u32> {
    use crate::runtime::aquery_receipt::rustc_wrapper::WrapperOperand;
    if let Some((env, out, directory)) = script
        && (i == env || (out - 3..=out).contains(&i))
    {
        // Only the script env, the final three arguments and OUT_DIR
        // itself are necessarily produced by the local build script.
        return Some(directory);
    }
    // Every substitution identifies a primary tree in its own right,
    // even when no link-search argument names its producer.
    matches!(kind, WrapperOperand::Tree(_)).then_some(artifact)
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn bootstrap_bin_root(script: &str, compiler: &str, primary: &str) -> bool {
    let Some((root, _)) = script.split_once("/bin/") else {
        return false;
    };
    root.strip_prefix("bazel-out/")
        .is_some_and(|config| !config.is_empty() && !config.contains('/'))
        && [compiler, primary].iter().all(|path| {
            path.strip_prefix(root)
                .is_some_and(|relative| relative.starts_with("/bin/"))
        })
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn bind_ordered_files(
    request: cargo_fields::ordered::Request,
    paths: &mut StdlibPaths<'_>,
    inputs: &HashSet<u32>,
    packed: &[super::edges::PackedInputRef],
    originals: &[&Value],
    producers: &HashMap<u32, (usize, usize)>,
    work: &mut usize,
) -> Result<cargo_fields::ordered::Bound, &'static str> {
    use sha2::Digest;
    use sha2::Sha256;
    const OPEN: &str = "rustc_family_declaration";
    use crate::runtime::aquery_receipt::rustc_wrapper::WrapperOperand;
    let index = paths.index;
    let out = cargo_fields::ordered::cargo_directory(&request.operands);
    let script_env = out.map(|_| cargo_fields::ordered::cargo_envs(&request.operands) - 1);
    let check_suffix = script_env == Some(0) || request.link.is_some();
    let script = script_env
        .zip(out)
        .map(|(env, i)| (env, i, request.operands[i].2));
    let file = |artifact: u32, family: &str, input: bool, script: Option<u32>, work: &mut usize| {
        let &(action, output) = producers.get(&artifact).ok_or(OPEN)?;
        let raw = originals[action];
        let node = index.artifacts.get(&artifact).ok_or(OPEN)?;
        // The broad index already bound each unique artifact to its
        // producer and sorted output slot. The script outputs must all
        // belong to the same action, with the directory as primary.
        if let Some(primary) = script {
            if producers.get(&primary).ok_or(OPEN)?.0 != action {
                return Err(OPEN);
            }
        } else if family != "Rustc" {
            let [only] = rows(raw, "outputIds").map_err(|_| OPEN)? else {
                return Err(OPEN);
            };
            if id(only).map_err(|_| OPEN)? != artifact {
                return Err(OPEN);
            }
        }
        if input && !inputs.contains(&artifact)
            || text(raw, "mnemonic").map_err(|_| OPEN)? != family
            || flag(node, "isTreeArtifact").map_err(|_| OPEN)? != (script == Some(artifact))
            || !rows(raw, "aspectDescriptorIds")
                .map_err(|_| OPEN)?
                .is_empty()
            || raw.get("unresolvedSymlinkTarget").is_some()
            || optional_id(raw, "primaryOutputId").map_err(|_| OPEN)?
                != Some(script.unwrap_or(artifact))
        {
            return Err(OPEN);
        }
        let parts = metered_artifact_components(
            &index.fragments,
            id(&node["pathFragmentId"]).map_err(|_| OPEN)?,
            inventory::MAX_PATH_BYTES,
            || debit(work, 1, OPEN),
        )
        .map_err(|_| OPEN)?;
        // For trees also cover the two reserved-character checks and
        // the second path in a directory substitution.
        let passes = if script == Some(artifact) || family == "Rustc" {
            4
        } else if script.is_some() && check_suffix {
            2
        } else {
            1
        };
        debit(
            work,
            4 + passes * component_bytes(&parts).div_ceil(64),
            OPEN,
        )
        .map_err(|_| OPEN)?;
        Ok((
            InputRef::Produced { action, output }.pack()?,
            parts.join("/"),
            raw,
        ))
    };
    let (_, compiler_path, compiler) =
        file(request.compiler, "ExecutableSymlink", true, None, work)?;
    // The bootstrap executable is a separate mandatory File at argv[0].
    // The paired check also authenticates both symlinks' Source inputs
    // and the common execution configuration in each graph.
    let bootstrap = if let Some(artifact) = request.bootstrap {
        let (input, path, script) = file(artifact, "ExecutableSymlink", true, None, work)?;
        let (_, primary_path, consumer) = file(request.primary, "Rustc", false, None, work)?;
        debit(work, 6 + 4 * path.len().div_ceil(64), OPEN).map_err(|_| OPEN)?;
        let config = id(&script["configurationId"]).map_err(|_| OPEN)?;
        if id(&compiler["configurationId"]).map_err(|_| OPEN)? != config
            || id(&consumer["configurationId"]).map_err(|_| OPEN)? != config
            || !bootstrap_bin_root(&path, &compiler_path, &primary_path)
        {
            return Err(OPEN);
        }
        Some((input, Sha256::digest(path.as_bytes()).into()))
    } else {
        None
    };
    let cli = if let Some(cli) = request.cli {
        // The root is a generated input. Its backing Source and the two
        // compile_data configurations are checked on both paired graphs.
        let (primary, path, rustc) = file(cli.primary, "Rustc", false, None, work)?;
        let (root, source, symlink) = file(cli.root, "Symlink", true, None, work)?;
        debit(work, 8 + 4 * source.len().div_ceil(64), OPEN).map_err(|_| OPEN)?;
        if id(&rustc["targetId"]).map_err(|_| OPEN)? != id(&symlink["targetId"]).map_err(|_| OPEN)?
            || id(&rustc["configurationId"]).map_err(|_| OPEN)?
                != id(&symlink["configurationId"]).map_err(|_| OPEN)?
        {
            return Err(OPEN);
        }
        let hashes = cargo_fields::ordered::cli_hashes(&path, &source)?;
        let bound = cargo_fields::ordered::Cli {
            primary,
            root,
            files: [
                file(cli.files[0], "Rustc", true, None, work)?.0,
                file(cli.files[1], "Rustc", true, None, work)?.0,
            ],
        };
        Some((bound, hashes))
    } else {
        None
    };
    let (anchor, marker_path, marker) = file(request.marker, "FileWrite", false, None, work)?;
    let root = marker_path
        .strip_suffix("/rust.sysroot")
        .filter(|p| !p.is_empty())
        .ok_or(OPEN)?;
    if compiler_path.strip_prefix(root) != Some("/bin/rustc")
        || flag(marker, "isExecutable").map_err(|_| OPEN)?
        || id(&marker["targetId"]).map_err(|_| OPEN)?
            != id(&compiler["targetId"]).map_err(|_| OPEN)?
        || id(&marker["configurationId"]).map_err(|_| OPEN)?
            != id(&compiler["configurationId"]).map_err(|_| OPEN)?
    {
        return Err(OPEN);
    }
    let mut operands = Vec::new();
    operands
        .try_reserve_exact(request.operands.len())
        .map_err(|_| OPEN)?;
    for (i, &(at, kind, artifact)) in request.operands.iter().enumerate() {
        let primary = cargo_operand_primary(script, i, kind, artifact);
        let (input, path, _) = if let Some(primary) = primary {
            file(artifact, "CargoBuildScriptRun", true, Some(primary), work)?
        } else if request.link.is_some() && kind == WrapperOperand::Arg {
            // The registered argument Files may start at operand zero and
            // come from different scripts. Resolve each one's actual primary.
            // Request::bind also requires that producer among the trees.
            debit(work, 2, OPEN).map_err(|_| OPEN)?;
            let &(producer, _) = producers.get(&artifact).ok_or(OPEN)?;
            let primary = id(&originals[producer]["primaryOutputId"]).map_err(|_| OPEN)?;
            if primary == artifact {
                return Err(OPEN);
            }
            file(artifact, "CargoBuildScriptRun", true, Some(primary), work)?
        } else if i == 0 {
            file(artifact, "ExtractCargoTomlEnvVars", true, None, work)?
        } else {
            return Err(OPEN);
        };
        if check_suffix {
            let suffix = match kind {
                WrapperOperand::Env if script_env == Some(i) => Some(".env"),
                WrapperOperand::Arg if out == Some(i + 2) => Some(".flags"),
                WrapperOperand::Arg if out == Some(i + 1) => Some(".linkflags"),
                WrapperOperand::Arg => Some(".linksearchpaths"),
                _ => None,
            };
            if suffix
                .is_some_and(|suffix| !path.ends_with(suffix) || path.contains(['\\', '\r', '\n']))
            {
                return Err(OPEN);
            }
        }
        let digest = match kind {
            WrapperOperand::Tree(role) => {
                if path.contains(['%', '=']) || check_suffix && path.contains(['\\', '\r', '\n']) {
                    return Err(OPEN);
                }
                role.word_hash(&path)
            }
            _ => Sha256::digest(path.as_bytes()).into(),
        };
        operands.push((at, input, digest));
    }
    let marker_id = request.marker;
    // Resolve each search contributor once in search order. Direct
    // aliases select their own subset of these regular Rustc primaries.
    let mut files = Vec::new();
    if let Some(link) = &request.link {
        files
            .try_reserve_exact(link.search.len())
            .map_err(|_| OPEN)?;
        for &(_, artifact) in &link.search {
            let (input, path, _) = file(artifact, "Rustc", true, None, work)?;
            files.push((input, path));
        }
    }
    request.bind(
        anchor,
        root,
        bootstrap,
        cli,
        operands,
        &files,
        work,
        |remaining, record| {
            // The graph already projected every produced input of this action
            // and refused duplicate coordinates. Unproduced Sources cannot
            // contribute outputs of a Symlink action.
            visit_stdlib_inputs(
                marker_id,
                paths,
                packed.iter().copied().map(StdlibInput::Packed),
                originals,
                producers,
                remaining,
                record,
            )
        },
    )
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn capture_bazel_rustc_dirnames(
    capture: &mut super::rustc_dirname_pair::BazelCapture<'_>,
    rustc: &Value,
    action: usize,
    index: &BazelGraph<'_>,
    inputs: &HashSet<u32>,
    originals: &[&Value],
    producers: &HashMap<u32, (usize, usize)>,
) {
    let primary = (|| {
        let primary = optional_id(rustc, "primaryOutputId")?.ok_or("Bazel Rustc primary absent")?;
        let artifact = lookup(&index.artifacts, primary, "artifact")?;
        if flag(artifact, "isTreeArtifact")? {
            return Err("selected Bazel Rustc declares a tree primary".to_string());
        }
        let path = artifact_components(
            &index.fragments, id(&artifact["pathFragmentId"])?, inventory::MAX_PATH_BYTES,
        )?;
        Ok::<_, String>((primary, path.join("/")))
    })();
    let Ok((primary, path)) = primary else {
        capture.refuse("rustc_dirname_bazel_primary");
        return;
    };
    if path != capture.primary() {
        return;
    }
    let Some(&primary_slot) = producers.get(&primary) else {
        capture.refuse("rustc_dirname_bazel_primary");
        return;
    };
    if primary_slot.0 != action {
        capture.refuse("rustc_dirname_bazel_primary");
        return;
    }
    capture.observe(action, primary_slot.1, |id| {
        let &(producer, output) = producers.get(&id).ok_or("rustc_dirname_bazel_producer")?;
        let raw = originals.get(producer).ok_or("rustc_dirname_bazel_producer")?;
        let artifact = index.artifacts.get(&id).ok_or("rustc_dirname_bazel_artifact")?;
        if !inputs.contains(&id)
            || text(raw, "mnemonic").ok() != Some("Rustc")
            || raw.get("unresolvedSymlinkTarget").is_some()
            || flag(artifact, "isTreeArtifact").ok() != Some(false)
        {
            return Err("rustc_dirname_bazel_input");
        }
        InputRef::Produced { action: producer, output }.pack()
    });
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[allow(clippy::too_many_arguments)]
fn capture_rustc_crate_root(
    rustc: &Value,
    action: usize,
    index: &BazelGraph<'_>,
    inputs: &HashSet<u32>,
    originals: &[&Value],
    producers: &HashMap<u32, (usize, usize)>,
    witness: &rustc_crate_root::BazelWitness<'_>,
    work_left: &mut usize,
) -> Result<Option<rustc_crate_root::Coordinates>, String> {
    let mut path = |artifact_id| {
        let artifact = lookup(&index.artifacts, artifact_id, "artifact")?;
        let components = metered_artifact_components(
            &index.fragments,
            id(&artifact["pathFragmentId"])?,
            inventory::MAX_PATH_BYTES,
            || debit(work_left, 1, "Bazel crate-root fragment work limit"),
        )?;
        Ok::<_, String>((components, flag(artifact, "isTreeArtifact")?))
    };
    let Some(primary) = optional_id(rustc, "primaryOutputId")? else {
        return Ok(None);
    };
    let (primary_path, tree) = path(primary)?;
    if primary_path.join("/") != witness.primary {
        return Ok(None);
    }
    if tree {
        return Err("selected Bazel Rustc declares a tree primary".into());
    }

    let wrong_input = "selected Bazel Rustc lacks its exact crate-root input";
    let mut selected = None;
    for input in inputs {
        let (components, tree) = path(*input)?;
        if !witness.matches_word(&components.join("/")) {
            continue;
        }
        let &(producer, output) = producers.get(input).ok_or(wrong_input)?;
        let producer_row = originals[producer];
        if tree
            || text(producer_row, "mnemonic")? != "Symlink"
            || producer_row["targetId"] != rustc["targetId"]
            || producer_row["configurationId"] != rustc["configurationId"]
        {
            return Err(wrong_input.into());
        }
        let [sole] = rows(producer_row, "outputIds")? else {
            return Err(wrong_input.into());
        };
        if id(sole)? != *input
            || optional_id(producer_row, "primaryOutputId")? != Some(*input)
            || producer_row.get("unresolvedSymlinkTarget").is_some()
        {
            return Err(wrong_input.into());
        }
        if selected
            .replace(rustc_crate_root::Coordinates {
                action,
                producer,
                output,
            })
            .is_some()
        {
            return Err("ambiguous Bazel Rustc crate-root input".into());
        }
    }
    selected.map(Some).ok_or_else(|| wrong_input.into())
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn bazel_portable_solib_output(
    raw: &Value,
    index: &BazelGraph<'_>,
    input: u32,
    work_left: &mut usize,
    native_key_work: &mut usize,
) -> Result<(Option<Box<str>>,bool), String> {
    let [output] = rows(raw, "outputIds")? else {
        return Ok((None,false));
    };
    let output = id(output)?;
    if optional_id(raw, "primaryOutputId")? != Some(output) {
        return Ok((None,false));
    }
    let Some(configuration) = optional_id(raw, "configurationId")? else {
        return Ok((None,false));
    };
    let configuration = lookup(&index.configs, configuration, "configuration")?;
    let Some(mnemonic) = configuration.get("mnemonic").and_then(Value::as_str) else {
        return Ok((None,false));
    };
    let mut path = |artifact_id| {
        let artifact = lookup(&index.artifacts, artifact_id, "artifact")?;
        if flag(artifact, "isTreeArtifact")? {
            return Ok(None);
        }
        metered_artifact_components(
            &index.fragments,
            id(&artifact["pathFragmentId"])?,
            inventory::MAX_PATH_BYTES,
            || debit(work_left, 1, "Bazel edge input work limit"),
        )
        .map(Some)
    };
    let (Some(output), Some(input)) = (path(output)?, path(input)?) else {
        return Ok((None,false));
    };
    let ["bazel-out", owner_mnemonic, "bin", directory, filename] = output.as_slice() else {
        return Ok((None,false));
    };
    let ["bazel-out", _, "bin", relative_input @ ..] = input.as_slice() else {
        return Ok((None,false));
    };
    if *owner_mnemonic != mnemonic || relative_input.is_empty() {
        return Ok((None,false));
    }
    let portable=super::edges::portable_solib_output(
        &relative_input.join("/"),
        &format!("{directory}/{filename}"),
        Some(mnemonic),
    );
    let proved=portable.is_some() && super::fixed_environment::proved_solib_path_key(
        raw,&output,&input,native_key_work);
    Ok((portable,proved))
}

// Keep ID, full checksum and actual output-root spelling independent.
// Both binaries are target-configured, but only the helper transitions.
#[cfg(feature = "installed-cquery-diagnostic")]
fn release_binary_config<'a>(
    action: &Value,
    index: &BazelGraph<'a>,
    output: u32,
    parts: &[&'a str],
    expected: &str,
) -> Option<(u32, [u8; 32], &'a str)> {
    let [sole] = rows(action, "outputIds").ok()? else {
        return None;
    };
    let ["bazel-out", root, "bin", relative @ ..] = parts else {
        return None;
    };
    let config = id(&action["configurationId"]).ok()?;
    let row = *index.configs.get(&config)?;
    let checksum = text(row, "checksum").ok()?;
    let mut digest = [0; 32];
    if id(sole).ok()? != output
        || id(&action["primaryOutputId"]).ok()? != output
        || text(action, "mnemonic").ok()? != "Rustc"
        || !rows(action, "aspectDescriptorIds").ok()?.is_empty()
        || action.get("unresolvedSymlinkTarget").is_some()
        || flag(index.artifacts.get(&output)?, "isTreeArtifact").ok()?
        || configuration_role(index, Some(config)).ok()? != inventory::ConfigurationRole::Target
        || checksum.len() != 64
        || checksum.bytes().any(|byte| byte.is_ascii_uppercase())
        || hex::decode_to_slice(checksum, &mut digest).is_err()
        || *root != text(row, "mnemonic").ok()?
        || !expected.split('/').eq(relative.iter().copied())
    {
        return None;
    }
    Some((config, digest, *root))
}

// Inspect the primary and already-expanded Rustc input IDs. Compare the
// authenticated execpath remainder to actual File components, then retain
// the exact configured producer/output slot. No new graph/depset walk.
#[cfg(feature = "installed-cquery-diagnostic")]
fn capture_release_fixed_inputs(
    raw: &Value,
    index: &BazelGraph<'_>,
    raw_inputs: &HashSet<u32>,
    producers: &HashMap<u32, (usize, usize)>,
    unproduced: &HashMap<u32, UnproducedInput>,
    originals: &[&Value],
    work: &mut usize,
) -> Result<[(usize, usize); 2], &'static str> {
    use super::fixed_environment::RELEASE_OUTPUTS;
    use super::fixed_environment::release_fixed_path;
    use super::fixed_environment::release_producer_role;
    use super::fixed_environment::release_rustc_values;
    use super::fixed_environment::release_source_role;
    let values = release_rustc_values(raw).ok_or("release_fixed_keys")?;
    let [Some(admission), Some(pin), Some(helper), Some(worker)] = values.map(release_fixed_path)
    else {
        return Err("release_fixed_affix");
    };
    if !release_source_role(0, admission) || !release_source_role(1, pin) {
        return Err("release_bazel_source_shape");
    }
    let primary = id(&raw["primaryOutputId"]).map_err(|_| "release_bazel_consumer_primary")?;
    let output = index
        .artifacts
        .get(&primary)
        .ok_or("release_bazel_consumer_primary")?;
    let parts = metered_artifact_components(
        &index.fragments,
        id(&output["pathFragmentId"]).map_err(|_| "release_bazel_consumer_primary")?,
        inventory::MAX_PATH_BYTES,
        || debit(work, 1, "release fixed primary path work"),
    )
    .map_err(|_| "release_fixed_bound")?;
    debit(
        work,
        8 + component_bytes(&parts).div_ceil(64),
        "release fixed primary",
    )
    .map_err(|_| "release_fixed_bound")?;
    let cli = release_binary_config(raw, index, primary, &parts, "app/slug_cli_v2/slug")
        .ok_or("release_bazel_consumer_primary")?;
    let paths = [admission, pin, helper, worker];
    let mut seen = [false; 4];
    let mut generated = [None; 2];
    for input in raw_inputs {
        debit(work, 1, "release fixed input work").map_err(|_| "release_fixed_bound")?;
        let artifact = index.artifacts.get(input).ok_or("release_bazel_artifact")?;
        let parts = metered_artifact_components(
            &index.fragments,
            id(&artifact["pathFragmentId"]).map_err(|_| "release_bazel_artifact")?,
            inventory::MAX_PATH_BYTES,
            || debit(work, 1, "release fixed path work"),
        )
        .map_err(|_| "release_fixed_bound")?;
        debit(
            work,
            4 * (1 + component_bytes(&parts).div_ceil(64)),
            "release fixed path bytes",
        )
        .map_err(|_| "release_fixed_bound")?;
        for (role, path) in paths.iter().enumerate() {
            if !path.split('/').eq(parts.iter().copied()) {
                continue;
            }
            if seen[role]
                || flag(artifact, "isTreeArtifact").map_err(|_| "release_bazel_artifact")?
            {
                return Err("release_bazel_artifact");
            }
            seen[role] = true;
            if role < 2 {
                if !matches!(unproduced.get(input), Some(UnproducedInput::Source(_)))
                    || producers.contains_key(input)
                {
                    return Err("release_bazel_source");
                }
                continue;
            }
            let &(producer, slot) = producers.get(input).ok_or("release_bazel_producer")?;
            let action = originals.get(producer).ok_or("release_bazel_producer")?;
            debit(work, 8, "release fixed producer").map_err(|_| "release_fixed_bound")?;
            let target = index
                .targets
                .get(&id(&action["targetId"]).map_err(|_| "release_bazel_producer")?)
                .ok_or("release_bazel_producer")?;
            let config =
                release_binary_config(action, index, *input, &parts, RELEASE_OUTPUTS[role - 2])
                    .ok_or("release_bazel_producer")?;
            let worker = role == 3;
            if release_producer_role(text(target, "label").map_err(|_| "release_bazel_producer")?)
                != Some(role - 2)
                || slot != 0
                || (config.0 == cli.0) != worker
                || (config.1 == cli.1) != worker
                || (config.2 == cli.2) != worker
            {
                return Err("release_bazel_producer");
            }
            generated[role - 2] = Some((producer, slot));
        }
    }
    if !seen[0] || !seen[1] {
        return Err("release_bazel_source");
    }
    Ok([
        generated[0].ok_or("release_bazel_generated_input")?,
        generated[1].ok_or("release_bazel_generated_input")?,
    ])
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn capture_cargo_fields(
    raw: &Value,
    action: usize,
    index: &BazelGraph<'_>,
    raw_inputs: &HashSet<u32>,
    producers: &HashMap<u32, (usize, usize)>,
    unproduced: &HashMap<u32, UnproducedInput>,
    family_words: Option<&[Value]>,
    originals: Option<&[&Value]>,
) -> Result<cargo_fields::CapturedSpawnFields, String> {
    use cargo_fields::CapturedArtifact;
    use cargo_fields::CapturedSpawnFields;
    use cargo_fields::FieldArtifactKind;

    let words = family_words.unwrap_or(rows(raw, "arguments")?);
    let fixed = if family_words.is_some() { &[][..] } else { rows(raw, "environmentVariables")? };
    let outputs = rows(raw, "outputIds")?;
    if words.is_empty() {
        return Err("Bazel graph omitted the cache-leaf logical argv".into());
    }
    if [words.len(), fixed.len(), outputs.len(), raw_inputs.len()]
        .into_iter()
        .any(|len| len > cargo_fields::MAX_FIELDS)
    {
        return Err("Bazel cache-leaf field count exceeds its bound".into());
    }
    let mut bytes = cargo_fields::MAX_FIELD_BYTES;
    let mut own = |value: &str| -> Result<String, String> {
        debit(&mut bytes, value.len(), "Bazel cache-leaf field byte bound")?;
        Ok(value.to_owned())
    };
    let argv = words
        .iter()
        .map(|word| own(word.as_str().ok_or("invalid Bazel cache-leaf argv word")?))
        .collect::<Result<_, String>>()?;
    let fixed = fixed
        .iter()
        .map(|entry| {
            let (key, value) = environment_pair(entry)?;
            Ok((own(key)?, own(value)?))
        })
        .collect::<Result<_, String>>()?;
    let mut work = MAX_INPUT_WORK;
    let mut artifact = |raw_id: u32| -> Result<CapturedArtifact, String> {
        let row = lookup(&index.artifacts, raw_id, "artifact")?;
        let components = metered_artifact_components(
            &index.fragments,
            id(&row["pathFragmentId"])?,
            inventory::MAX_PATH_BYTES.min(bytes),
            || debit(&mut work, 1, "Bazel cache-leaf path work bound"),
        )?;
        debit(
            &mut bytes,
            component_bytes(&components),
            "Bazel cache-leaf field byte bound",
        )?;
        let producer = producers.get(&raw_id).copied();
        if producer.is_none()
            && !matches!(unproduced.get(&raw_id), Some(UnproducedInput::Source(_)))
        {
            return Err("Bazel cache-leaf field references an unsupported artifact kind".into());
        }
        Ok(CapturedArtifact {
            path: components.join("/"),
            producer,
            kind: if flag(row, "isTreeArtifact")? {
                FieldArtifactKind::Directory
            } else if producer.is_some_and(|(action,_)| originals.is_some_and(|originals| {
                text(originals[action], "mnemonic").is_ok_and(|family| matches!(family,"Symlink"|"ExecutableSymlink"|"UnresolvedSymlink"|"SymlinkTree"|"RunfilesTree"))
            })) {
                FieldArtifactKind::Other
            } else {
                FieldArtifactKind::File
            },
        })
    };
    let inputs = raw_inputs
        .iter()
        .filter(|raw_id| family_words.is_none() || producers.contains_key(raw_id) || matches!(unproduced.get(raw_id),Some(UnproducedInput::Source(_))))
        .map(|raw_id| artifact(*raw_id))
        .collect::<Result<_, _>>()?;
    let outputs = outputs
        .iter()
        .map(|raw_id| artifact(id(raw_id)?))
        .collect::<Result<_, _>>()?;
    let &(producer, primary) = optional_id(raw, "primaryOutputId")?
        .and_then(|primary| producers.get(&primary))
        .ok_or("Bazel cache-leaf action lacks its primary artifact")?;
    if producer != action {
        return Err("Bazel cache-leaf primary artifact is owned by another action".into());
    }
    Ok(CapturedSpawnFields {
        action,
        primary,
        argv,
        fixed,
        inputs,
        outputs,
    })
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn release_fixed_inputs_require_exact_target_configurations_and_primaries() {
    let paths = [
        "external/platforms+/slug_bootstrap_profile/admission.tsv",
        "external/platforms+/slug_bootstrap_profile/worker.digest",
        "bazel-out/release/bin/app/slug_repository_helper_v2/repository_helper_image",
        "bazel-out/config/bin/app/slug_reapi_v2/worker/native_support_worker",
        "bazel-out/config/bin/app/slug_cli_v2/slug",
    ];
    let mut fragments = Vec::new();
    let mut artifacts = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        let mut parent = 0;
        for component in path.split('/') {
            let id = fragments.len() + 1;
            fragments.push(serde_json::json!({"id":id,"label":component,"parentId":parent}));
            parent = id;
        }
        artifacts.push(serde_json::json!({"id":i+1,"pathFragmentId":parent}));
    }
    let graph = serde_json::json!({"targets":[{"id":1,"label":"//app/slug_repository_helper_v2:repository_helper_image"},
        {"id":2,"label":"//app/slug_reapi_v2/worker:native_support_worker"},
        {"id":3,"label":"//app/slug_cli_v2:slug"}],"configuration":[
        {"id":1,"checksum":"a".repeat(64),"mnemonic":"config"},
        {"id":2,"checksum":"b".repeat(64),"mnemonic":"release"}],
        "artifacts":artifacts,"pathFragments":fragments,"depSetOfFiles":[],"actions":[
        {"targetId":1,"configurationId":2,"mnemonic":"Rustc","primaryOutputId":3,"outputIds":[3]},
        {"targetId":2,"configurationId":1,"mnemonic":"Rustc","primaryOutputId":4,"outputIds":[4]}]});
    let env = serde_json::json!({"targetId":3,"configurationId":1,"mnemonic":"Rustc",
        "primaryOutputId":5,"outputIds":[5],"environmentVariables":[
        {"key":"SLUG_BOOTSTRAP_ADMISSION","value":format!("${{pwd}}/{}",paths[0])},
        {"key":"SLUG_BOOTSTRAP_WORKER_PIN","value":format!("${{pwd}}/{}",paths[1])},
        {"key":"SLUG_BOOTSTRAP_HELPER","value":format!("${{pwd}}/{}",paths[2])},
        {"key":"SLUG_BOOTSTRAP_WORKER","value":format!("${{pwd}}/{}",paths[3])}]});
    let run = |graph: &Value, env: &Value, inputs: HashSet<u32>, work: usize| {
        let index = BazelGraph::new(graph).unwrap();
        let originals = rows(graph, "actions").unwrap().iter().collect::<Vec<_>>();
        let mut left = work;
        let result = capture_release_fixed_inputs(
            env,
            &index,
            &inputs,
            &HashMap::from([(3, (0, 0)), (4, (1, 0))]),
            &HashMap::from([
                (1, UnproducedInput::Source(0)),
                (2, UnproducedInput::Source(1)),
            ]),
            &originals,
            &mut left,
        );
        (result, work - left)
    };
    let all = HashSet::from([1, 2, 3, 4]);
    let (positive, spent) = run(&graph, &env, all.clone(), 65536);
    assert_eq!(positive, Ok([(0, 0), (1, 0)]));
    assert_eq!(run(&graph, &env, all.clone(), spent), (positive, spent));
    assert_eq!(
        run(&graph, &env, all.clone(), spent - 1).0,
        Err("release_fixed_bound")
    );
    assert_eq!(
        run(&graph, &env, HashSet::from([1, 2, 3]), 65536).0,
        Err("release_bazel_generated_input")
    );
    let mut wrong = env.clone();
    wrong["environmentVariables"][2]["value"] = serde_json::json!(paths[2]);
    assert_eq!(
        run(&graph, &wrong, all.clone(), 65536).0,
        Err("release_fixed_affix")
    );
    let mut foreign = graph.clone();
    foreign["actions"][0]["targetId"] = serde_json::json!(2);
    assert_eq!(
        run(&foreign, &env, all.clone(), 65536).0,
        Err("release_bazel_producer")
    );
    let mut secondary = graph.clone();
    secondary["actions"][0]["primaryOutputId"] = serde_json::json!(4);
    assert_eq!(
        run(&secondary, &env, all.clone(), 65536).0,
        Err("release_bazel_producer")
    );
    let refused = |graph: &Value| {
        assert_eq!(
            run(graph, &env, all.clone(), 65536).0,
            Err("release_bazel_producer")
        );
    };
    for producer in 0usize..2 {
        for (key, value) in [
            ("configurationId", serde_json::json!(0)),
            ("configurationId", serde_json::json!(producer + 1)),
            ("outputIds", serde_json::json!([producer + 3, 6])),
            ("aspectDescriptorIds", serde_json::json!([1])),
            ("unresolvedSymlinkTarget", serde_json::json!("other")),
        ] {
            let mut invalid = graph.clone();
            invalid["actions"][producer][key] = value;
            refused(&invalid);
        }
        let mut tree = graph.clone();
        tree["artifacts"][producer + 2]["isTreeArtifact"] = true.into();
        assert_eq!(
            run(&tree, &env, all.clone(), 65536).0,
            Err("release_bazel_artifact")
        );
    }
    // An equal display name or checksum is not proof of a shared ID.
    let mut alias = graph.clone();
    alias["configuration"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id":3,"checksum":"a".repeat(64),"mnemonic":"config"}));
    alias["actions"][1]["configurationId"] = 3.into();
    refused(&alias);
    let mut wrong_cli = env.clone();
    wrong_cli["configurationId"] = 2.into();
    assert_eq!(
        run(&graph, &wrong_cli, all.clone(), 65536).0,
        Err("release_bazel_consumer_primary")
    );
    for (field, value) in [
        ("isTool", serde_json::json!(true)),
        ("mnemonic", serde_json::json!("foreign")),
        ("checksum", serde_json::json!("a".repeat(64))),
        ("checksum", serde_json::json!("B".repeat(64))),
        ("checksum", serde_json::json!("b".repeat(63))),
    ] {
        let mut invalid = graph.clone();
        invalid["configuration"][1][field] = value;
        refused(&invalid);
    }
    // Force a collision with the CLI's output root while the transitioned
    // helper still has a different ID and checksum and matches its own path.
    let mut collision = graph.clone();
    collision["configuration"][1]["mnemonic"] = "config".into();
    let root = collision["pathFragments"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["label"] == "release")
        .unwrap();
    root["label"] = "config".into();
    let mut same_path = env.clone();
    same_path["environmentVariables"][2]["value"] =
        format!("${{pwd}}/{}", paths[2].replace("/release/", "/config/")).into();
    assert_eq!(
        run(&collision, &same_path, all.clone(), 65536).0,
        Err("release_bazel_producer")
    );
    assert_eq!(run(&graph, &env, all, 0).0, Err("release_fixed_bound"));
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn bazel_generated_edges_require_exact_repeated_declarations_and_raw_input_id() {
    let symlink = serde_json::json!({
        "targetId": 1, "configurationId": 1, "mnemonic": "Symlink",
        "executionPlatform": "//:platform", "actionKey": "same",
        "inputDepSetIds": [1], "outputIds": [2], "primaryOutputId": 2
    });
    let graph = serde_json::json!({
        "actions": [
            symlink.clone(), symlink,
            {"targetId": 2, "configurationId": 1, "mnemonic": "Rustc",
             "inputDepSetIds": [2], "outputIds": [3], "primaryOutputId": 3}
        ],
        "targets": [{"id": 1, "label": "//pkg:link"}, {"id": 2, "label": "//pkg:lib"}],
        "configuration": [{"id": 1, "checksum": "target"}],
        "depSetOfFiles": [
            {"id": 1, "directArtifactIds": [1]},
            {"id": 2, "transitiveDepSetIds": [3]},
            {"id": 3, "directArtifactIds": [2]},
            {"id": 4, "directArtifactIds": [5]}
        ],
        "artifacts": [
            {"id": 1, "pathFragmentId": 2},
            {"id": 2, "pathFragmentId": 7},
            {"id": 3, "pathFragmentId": 8},
            {"id": 4, "pathFragmentId": 7},
            {"id": 5, "pathFragmentId": 9}
        ],
        "pathFragments": [
            {"id": 1, "label": "pkg"},
            {"id": 2, "label": "source", "parentId": 1},
            {"id": 3, "label": "bazel-out"},
            {"id": 4, "label": "config", "parentId": 3},
            {"id": 5, "label": "bin", "parentId": 4},
            {"id": 6, "label": "pkg", "parentId": 5},
            {"id": 7, "label": "link", "parentId": 6},
            {"id": 8, "label": "result", "parentId": 6},
            {"id": 9, "label": "other", "parentId": 1}
        ]
    });
    let exact = collect_bazel_edges(&serde_json::to_vec(&graph).unwrap()).unwrap();
    assert_eq!(exact.actions.len(), 2);
    assert_eq!(exact.actions[0].repeated, 1);
    let proof = exact.actions[0].source_symlink.as_ref().unwrap();
    assert_eq!(proof.path, "pkg/source");
    assert_eq!(proof.platform, "@@//:platform");
    assert_eq!(exact.source_paths, ["pkg/source"]);
    assert_eq!(exact.actions[0].source_inputs.as_ref(), [0]);
    assert_eq!(exact.source_visits, 1);
    assert_eq!(
        exact.actions[1].inputs.as_deref(),
        Some(
            [InputRef::Produced {
                action: 0,
                output: 0
            }
            .pack()
            .unwrap()]
            .as_slice()
        )
    );

    let mut changed_source = graph.clone();
    changed_source["actions"][1]["inputDepSetIds"][0] = Value::from(4);
    assert_eq!(
        collect_bazel_edges(&serde_json::to_vec(&changed_source).unwrap())
            .err()
            .unwrap(),
        "unproved repeated Bazel output declaration"
    );
    let mut same_source = graph.clone();
    same_source["depSetOfFiles"][1]["directArtifactIds"] = serde_json::json!([1]);
    same_source["depSetOfFiles"][2]["directArtifactIds"] = serde_json::json!([1, 2]);
    let same_source_graph =
        collect_bazel_edges(&serde_json::to_vec(&same_source).unwrap()).unwrap();
    assert_eq!(same_source_graph.source_visits, 2);
    assert_eq!(same_source_graph.actions[1].source_inputs.as_ref(), [0]);
    same_source["artifacts"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id": 6, "pathFragmentId": 2}));
    same_source["depSetOfFiles"][1]["directArtifactIds"] = serde_json::json!([6]);
    assert_eq!(
        collect_bazel_edges(&serde_json::to_vec(&same_source).unwrap())
            .err()
            .unwrap(),
        "distinct source origins share one exec path"
    );
    let mut shared_status = graph.clone();
    shared_status["pathFragments"]
        .as_array_mut()
        .unwrap()
        .extend([
            serde_json::json!({"id": 10, "label": "stable-status.txt", "parentId": 3}),
            serde_json::json!({"id": 11, "label": "second-result", "parentId": 6}),
        ]);
    shared_status["artifacts"].as_array_mut().unwrap().extend([
        serde_json::json!({"id": 6, "pathFragmentId": 10}),
        serde_json::json!({"id": 7, "pathFragmentId": 10}),
        serde_json::json!({"id": 8, "pathFragmentId": 11}),
    ]);
    shared_status["depSetOfFiles"][1]["directArtifactIds"] = serde_json::json!([6]);
    shared_status["depSetOfFiles"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id": 5, "directArtifactIds": [6]}));
    shared_status["actions"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "targetId": 2, "configurationId": 1, "mnemonic": "Rustc",
            "inputDepSetIds": [5], "outputIds": [8], "primaryOutputId": 8
        }));
    assert!(collect_bazel_edges(&serde_json::to_vec(&shared_status).unwrap()).is_ok());
    shared_status["depSetOfFiles"][4]["directArtifactIds"][0] = Value::from(7);
    assert_eq!(
        collect_bazel_edges(&serde_json::to_vec(&shared_status).unwrap())
            .err()
            .unwrap(),
        "multiple Bazel artifact IDs for one workspace status role"
    );

    let mut shadow_id = graph;
    shadow_id["depSetOfFiles"][2]["directArtifactIds"][0] = Value::from(4);
    assert_eq!(
        collect_bazel_edges(&serde_json::to_vec(&shadow_id).unwrap())
            .err()
            .unwrap(),
        "Bazel generated input lacks a declaring action"
    );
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
            let (key, value) = environment_pair(pair)?;
            Ok((key.to_owned(), value.to_owned()))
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

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn bazel_repo_mapping_requires_the_raw_primary_and_explicit_contents() {
    let file = serde_json::json!({});
    let tree = serde_json::json!({"isTreeArtifact": true});
    let artifacts = Index::from([(1, &file), (2, &file), (3, &tree)]);
    let raw = serde_json::json!({
        "primaryOutputId": 1, "outputIds": [1], "fileContents": "a,b,c\n"
    });
    assert!(capture_repo_mapping(&raw, 0, &artifacts).is_ok());
    for (field, wrong) in [
        ("primaryOutputId", serde_json::json!(2)),
        ("outputIds", serde_json::json!([1, 2])),
        ("isExecutable", serde_json::json!(true)),
        ("isExecutable", serde_json::json!("false")),
    ] {
        let mut changed = raw.clone();
        changed[field] = wrong;
        assert!(capture_repo_mapping(&changed, 0, &artifacts).is_err());
    }
    let mut without_contents = raw.clone();
    without_contents
        .as_object_mut()
        .unwrap()
        .remove("fileContents");
    assert!(capture_repo_mapping(&without_contents, 0, &artifacts).is_err());
    let mut directory = raw;
    directory["primaryOutputId"] = serde_json::json!(3);
    directory["outputIds"] = serde_json::json!([3]);
    assert!(capture_repo_mapping(&directory, 0, &artifacts).is_err());
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn bazel_literal_file_write_rejects_changes_at_the_same_primary_output() {
    let artifact = serde_json::json!({"pathFragmentId": 2});
    let artifacts = Index::from([(1, &artifact)]);
    let original = serde_json::json!({
        "primaryOutputId": 1, "outputIds": [1], "fileContents": "Ã©\r\n",
        "executionPlatform": "//:platform", "actionKey": "bazel-file-write-key",
    });
    let platform = slug_identity_v2::CanonicalLabel::parse("@@//:platform").unwrap();
    let read = |raw: &Value| capture_file_write(raw, &artifacts, &mut 128, None).unwrap();
    assert!(
        read(&original)
            .unwrap()
            .compare("Ã©\r\n", false, &platform)
            .is_ok()
    );
    let mut changed = original.clone();
    changed["fileContents"] = Value::from("Ã©\n");
    assert_eq!(
        read(&changed).unwrap().compare("Ã©\r\n", false, &platform),
        Err("literal FileWrite contents differ")
    );
    changed = original;
    changed["isExecutable"] = Value::from(true);
    assert_eq!(
        read(&changed).unwrap().compare("Ã©\r\n", false, &platform),
        Err("literal FileWrite executable bit differs")
    );
    changed.as_object_mut().unwrap().remove("fileContents");
    assert!(read(&changed).is_none());
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn invalid_bazel_file_write_payload_preserves_the_declared_graph() {
    let graph = serde_json::json!({
        "actions": [{"targetId": 1, "configurationId": 1, "mnemonic": "FileWrite",
                     "outputIds": [1], "primaryOutputId": 1, "fileContents": false}],
        "targets": [{"id": 1, "label": "//:write"}],
        "configuration": [{"id": 1, "checksum": "target"}],
        "artifacts": [{"id": 1, "pathFragmentId": 4}],
        "pathFragments": [
            {"id": 1, "label": "bazel-out"},
            {"id": 2, "label": "opt", "parentId": 1},
            {"id": 3, "label": "bin", "parentId": 2},
            {"id": 4, "label": "output", "parentId": 3}
        ]
    });
    let bytes = serde_json::to_vec(&graph).unwrap();
    let (declarations, _, fields) =
        collect_bazel_file_fields(&bytes, None, false, true, None, None).unwrap();
    assert_eq!(declarations.actions.len(), 1);
    assert_eq!(declarations.actions[0].owner, "@@//:write");
    assert!(
        matches!(fields, Some(Err((Some(0), error))) if error == "invalid Bazel fileContents string")
    );
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn bazel_file_write_empty_text_must_join_the_exact_json_action() {
    let path = "bazel-out/opt/bin/output";
    let key = "1".repeat(64);
    let graph = serde_json::json!({
        "actions": [{
            "targetId": 1, "configurationId": 1, "mnemonic": "FileWrite",
            "outputIds": [1], "primaryOutputId": 1, "actionKey": key,
            "executionPlatform": "//:platform"
        }],
        "targets": [{"id": 1, "label": "//:write"}],
        "configuration": [{"id": 1, "checksum": "2".repeat(64), "mnemonic": "opt"}],
        "artifacts": [{"id": 1, "pathFragmentId": 4}],
        "pathFragments": [
            {"id": 1, "label": "bazel-out"},
            {"id": 2, "label": "opt", "parentId": 1},
            {"id": 3, "label": "bin", "parentId": 2},
            {"id": 4, "label": "output", "parentId": 3}
        ]
    });
    let graph = serde_json::to_vec(&graph).unwrap();
    let key = "1".repeat(64);
    let read = |text: &str| {
        let (edges, _, fields) =
            collect_bazel_file_fields(&graph, None, false, true, None, Some(Ok(text.as_bytes())))
                .unwrap();
        assert_eq!(edges.actions.len(), 1);
        fields.unwrap()
    };
    let empty = file_write_text::control_row(
        path,
        &key,
        "  IsExecutable: false\n  FileWriteContents: []\n",
    );
    let fields = read(&empty).unwrap();
    assert!(fields.includes_empty);
    assert_eq!(fields.fields[&0].contents(), "");
    let absent = file_write_text::control_row(path, &key, "");
    assert!(read(&absent).unwrap().fields.is_empty());
    for invalid in [
        empty.replace(&key, &"3".repeat(64)),
        empty.replace("Configuration: opt", "Configuration: fastbuild"),
        empty.replace("Target: @@//:write", "Target: @@//:foreign"),
        empty.replace(path, "bazel-out/opt/bin/foreign"),
        empty.replace("IsExecutable: false", "IsExecutable: true"),
        empty.replace("FileWriteContents: []", "FileWriteContents: [YQ==]"),
        format!(
            "{}{}",
            empty,
            file_write_text::control_row("foreign", &key, "")
        ),
    ] {
        assert!(read(&invalid).is_err());
    }
}

#[test]
fn bazel_environment_defaults_only_omitted_values_to_empty() {
    for pair in [
        serde_json::json!({"key": "FLAGS"}),
        serde_json::json!({"key": "FLAGS", "value": ""}),
    ] {
        assert_eq!(environment_pair(&pair).unwrap(), ("FLAGS", ""));
    }
    for pair in [
        serde_json::json!({"key": "FLAGS", "value": null}),
        serde_json::json!({"key": "FLAGS", "value": 0}),
        serde_json::json!({"value": "text"}),
        serde_json::json!({"key": "", "value": "text"}),
    ] {
        assert!(environment_pair(&pair).is_err());
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn bazel_linked_cargo_binds_extra_trees_to_their_own_primaries() {
    use crate::runtime::aquery_receipt::rustc_wrapper::TreeRole;
    use crate::runtime::aquery_receipt::rustc_wrapper::WrapperOperand::Arg;
    use crate::runtime::aquery_receipt::rustc_wrapper::WrapperOperand::Env;
    use crate::runtime::aquery_receipt::rustc_wrapper::WrapperOperand::Tree;
    for env in [0, 1] {
        // The first two arguments are dependency searches. Only the
        // final three belong to the producer of OUT_DIR.
        let out = env + 6;
        let primary = |i, kind, id| cargo_operand_primary(Some((env, out, 41)), i, kind, id);
        if env == 1 {
            assert_eq!(primary(0, Env, 30), None);
        }
        assert_eq!(primary(env, Env, 31), Some(41));
        for i in env + 1..out - 3 {
            assert_eq!(primary(i, Arg, 32), None);
        }
        for i in out - 3..out {
            assert_eq!(primary(i, Arg, 33), Some(41));
        }
        assert_eq!(primary(out, Tree(TreeRole::OutDir), 41), Some(41));
        for (i, id) in [71, 72, 51, 52, 41, 41].into_iter().enumerate() {
            assert_eq!(primary(out + 1 + i, Tree(TreeRole::SubstDir), id), Some(id));
        }
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn bootstrap_bin_root_requires_one_exact_configuration_component() {
    let script = "bazel-out/exec/bin/script.sh";
    let compiler = "bazel-out/exec/bin/tc/bin/rustc";
    let primary = "bazel-out/exec/bin/lib.rlib";
    assert!(bootstrap_bin_root(script, compiler, primary));
    for bad in [
        "bazel-out/exec2/bin/f",
        "bazel-out/exec/sub/bin/f",
        "bazel-out//bin/f",
        "other/exec/bin/f",
    ] {
        assert!(!bootstrap_bin_root(bad, compiler, primary));
        assert!(!bootstrap_bin_root(script, bad, primary));
        assert!(!bootstrap_bin_root(script, compiler, bad));
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn bazel_rustc_stdlib_parents_recheck_leaves_and_action_membership() {
    use sha2::Digest;

    use crate::runtime::aquery_receipt::rustc_wrapper::MAX_STDLIB_FILES;
    let limit = inventory::MAX_PATH_BYTES - "tc/lib/".len();
    let raw = serde_json::json!({
        "pathFragments": [
            {"id":1,"label":"tc"}, {"id":2,"parentId":1,"label":"rust.sysroot"},
            {"id":3,"parentId":1,"label":"lib"}, {"id":4,"parentId":3,"label":"a"},
            {"id":5,"parentId":3,"label":"b".repeat(limit)},
            {"id":6,"parentId":3,"label":"c".repeat(limit+1)},
            {"id":7,"label":"source.rs"}
        ],
        "artifacts": [
            {"id":10,"pathFragmentId":2}, {"id":11,"pathFragmentId":4},
            {"id":12,"pathFragmentId":5}, {"id":99,"pathFragmentId":7}
        ],
        "actions": [
            {"targetId":1,"configurationId":1},
            {"targetId":1,"configurationId":1,"mnemonic":"Symlink","outputIds":[11],"primaryOutputId":11},
            {"targetId":1,"configurationId":1,"mnemonic":"Symlink","outputIds":[12],"primaryOutputId":12}
        ]
    });
    let graph = BazelGraph::new(&raw).unwrap();
    let mut paths = StdlibPaths {
        index: &graph,
        parents: Some(HashMap::new()),
    };
    let originals = rows(&raw, "actions").unwrap().iter().collect::<Vec<_>>();
    let producers = HashMap::from([(10, (0, 0)), (11, (1, 0)), (12, (2, 0))]);
    let expected: [u8; 32] = sha2::Sha256::digest(b"tc/lib").into();
    for (input, action) in [(11, 1), (12, 2)] {
        let mut seen = Vec::new();
        visit_stdlib_inputs(
            10,
            &mut paths,
            [StdlibInput::Raw(input)],
            &originals,
            &producers,
            &mut 100,
            &mut |member, hash, _| {
                seen.push((member, hash));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            seen,
            [(
                InputRef::Produced { action, output: 0 }.pack().unwrap(),
                expected
            )]
        );
    }
    // With a warm parent the marker costs two visits, the packed member
    // one and its leaf and parent two. A raw Source still costs one more.
    let packed = |output| InputRef::Produced { action: 1, output }.pack().unwrap();
    let mut visit = |inputs: Vec<StdlibInput>, lookup: &HashMap<_, _>, mut work| {
        let mut seen = Vec::new();
        visit_stdlib_inputs(
            10,
            &mut paths,
            inputs,
            &originals,
            lookup,
            &mut work,
            &mut |member, hash, _| {
                seen.push((member, hash));
                Ok(())
            },
        )?;
        Ok::<_, &'static str>((seen, work))
    };
    let family = || vec![StdlibInput::Packed(packed(0))];
    let cache = || vec![StdlibInput::Raw(11), StdlibInput::Raw(99)];
    let exact = visit(family(), &producers, 5).unwrap();
    assert_eq!(exact, (vec![(packed(0), expected)], 0));
    assert_eq!(visit(cache(), &producers, 6), Ok(exact));
    assert!(visit(family(), &producers, 4).is_err());
    assert!(visit(cache(), &producers, 5).is_err());
    let mut other = producers.clone();
    other.insert(11, (2, 0));
    assert!(visit(family(), &other, 100).is_err());
    other.insert(11, (1, 1));
    assert!(visit(family(), &other, 100).is_err());
    assert!(visit(vec![StdlibInput::Packed(packed(1))], &other, 100).is_err());
    let root = &["tc"];
    assert_eq!(paths.directory(10, root, 5, &mut 2), Ok(Some(expected)));
    assert!(paths.directory(10, root, 5, &mut 1).is_err());
    assert!(paths.directory(10, root, 6, &mut 100).is_err());
    assert_eq!(paths.directory(10, root, 1, &mut 100), Ok(None));
    assert_eq!(paths.directory(20, &["other"], 4, &mut 100), Ok(None));
    let entries = paths.parents.as_mut().unwrap();
    assert_eq!(entries.len(), 1);
    entries.extend((1..MAX_STDLIB_FILES as u32).map(|i| ((i, 1), (2, expected))));
    assert_eq!(paths.directory(30, root, 4, &mut 100), Ok(Some(expected)));
    assert_eq!(paths.parents.as_ref().unwrap().len(), MAX_STDLIB_FILES);
    assert!(paths.directory(30, root, 4, &mut 2).is_err());
    paths.parents = None;
    assert_eq!(paths.directory(10, root, 4, &mut 5), Ok(Some(expected)));
    assert!(paths.directory(10, root, 4, &mut 4).is_err());
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn bazel_rustc_crate_root_refuses_another_input_id_at_the_same_path() {
    use sha2::Digest;
    let graph = serde_json::json!({
        "actions": [
            {"targetId": 1, "configurationId": 1, "mnemonic": "Symlink",
             "inputDepSetIds": [1], "outputIds": [2], "primaryOutputId": 2},
            {"targetId": 1, "configurationId": 1, "mnemonic": "Rustc",
             "inputDepSetIds": [2], "outputIds": [3], "primaryOutputId": 3}
        ],
        "targets": [{"id": 1, "label": "//app/slug_cli_v2:slug"}],
        "configuration": [{"id": 1, "checksum": "target"}],
        "artifacts": [
            {"id": 1, "pathFragmentId": 3}, {"id": 2, "pathFragmentId": 9},
            {"id": 3, "pathFragmentId": 10}
        ],
        "depSetOfFiles": [
            {"id": 1, "directArtifactIds": [1]}, {"id": 2, "directArtifactIds": [2]}
        ],
        "pathFragments": [
            {"id": 1, "label": "app"}, {"id": 2, "label": "slug_cli_v2", "parentId": 1},
            {"id": 3, "label": "bootstrap_main.rs", "parentId": 2},
            {"id": 4, "label": "bazel-out"}, {"id": 5, "label": "opt", "parentId": 4},
            {"id": 6, "label": "bin", "parentId": 5}, {"id": 7, "label": "app", "parentId": 6},
            {"id": 8, "label": "slug_cli_v2", "parentId": 7},
            {"id": 9, "label": "bootstrap_main.rs", "parentId": 8},
            {"id": 10, "label": "slug", "parentId": 8}
        ]
    });
    let bytes = serde_json::to_vec(&graph).unwrap();
    let word = "bazel-out/opt/bin/app/slug_cli_v2/bootstrap_main.rs";
    let witness_json = serde_json::json!({
        "target": "//app/slug_cli_v2:slug", "runner": "local", "spawn_rows": 1,
        "output_digest": format!("{}/4", "ef".repeat(32)),
        "primary": "bazel-out/opt/bin/app/slug_cli_v2/slug",
        "param_path": "bazel-out/opt/bin/app/slug_cli_v2/slug-0.params", "param_argv_index": 1,
        "param_digest": format!("{}/{}", "a".repeat(64), word.len()+1), "param_lines": 1,
        "param_first_word_digest": format!("{:x}/{}", sha2::Sha256::digest(word), word.len()),
    });
    let witness = rustc_crate_root::BazelWitness::read(&witness_json).unwrap();
    let mut capture = rustc_crate_root::BazelCapture {
        witness: &witness,
        coordinates: None,
    };
    collect_bazel_file_fields(&bytes, None, false, false, Some(&mut capture), None).unwrap();
    assert_eq!(
        capture.coordinates,
        Some(rustc_crate_root::Coordinates {
            action: 1,
            producer: 0,
            output: 0
        })
    );
    let alternate = with_another_bazel_input_id(&bytes, "app/slug_cli_v2/bootstrap_main.rs");
    capture.coordinates = None;
    let error = collect_bazel_file_fields(&alternate, None, false, false, Some(&mut capture), None)
        .err()
        .unwrap();
    assert_eq!(
        error,
        "selected Bazel Rustc lacks its exact crate-root input"
    );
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
