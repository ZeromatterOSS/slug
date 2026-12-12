use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use slug_analysis_v2::ConfiguredRunfilesSupportActionView;
use slug_build_api_v2::RunfilesManifestError;
use slug_build_api_v2::RunfilesSupportActionSpec;

use super::BuildCommandEvaluation;
use super::bazel;
use super::edges;
use super::fixture;
use super::inventory::ConfigurationRole;
use super::inventory::OutputPath;
use super::slug_edges;

const OWNER: &str = "@@//app/slug_cli_v2:slug";
const FAMILY: &str = "RepoMappingManifest";
const MAX_CONTENT_BYTES: usize = 1 << 20;

pub(super) fn selects(action: &edges::EdgeAction) -> bool {
    action.owner == OWNER && action.family == FAMILY && action.role == ConfigurationRole::Target
}

pub(super) fn latin1_bytes(contents: &str) -> Result<Vec<u8>, String> {
    // Pinned Bazel's manifest writer exposes exact bytes through ISO-8859-1.
    if contents.is_empty() || contents.len() > 2 * MAX_CONTENT_BYTES {
        return Err("missing or oversized Bazel repository mapping contents".into());
    }
    let len = contents.chars().count();
    if len > MAX_CONTENT_BYTES {
        return Err("Bazel repository mapping contents exceed their byte bound".into());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| "could not reserve Bazel repository mapping bytes")?;
    for byte in contents.chars() {
        bytes.push(u8::try_from(u32::from(byte)).map_err(|_| "invalid Bazel Latin-1 contents")?);
    }
    Ok(bytes)
}

#[derive(Debug)]
enum ManifestDifference {
    InvalidSlugManifest,
    ChangedBytes,
}

impl From<RunfilesManifestError> for ManifestDifference {
    fn from(_: RunfilesManifestError) -> Self {
        Self::InvalidSlugManifest
    }
}

fn consume_row(
    remaining: &mut &[u8],
    source: &str,
    apparent: &str,
    canonical: &str,
) -> Result<(), ManifestDifference> {
    for part in [
        source.as_bytes(),
        b",",
        apparent.as_bytes(),
        b",",
        canonical.as_bytes(),
        b"\n",
    ] {
        *remaining = remaining
            .strip_prefix(part)
            .ok_or(ManifestDifference::ChangedBytes)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires the protected installed Stage 0 profile and pinned Bazel graph with file-write contents"]
fn installed_bootstrap_root_repo_mapping_contents_match() {
    let manifest = fixture::manifest();
    assert!(fixture::is_installed_bootstrap(&manifest));
    let (bazel_graph, captured) =
        bazel::collect_bazel_repo_mapping(&fixture::bazel_graph(&manifest), None)
            .expect("could not read the pinned Bazel graph");
    let accepted = fixture::prepared_bootstrap_aquery(&manifest);
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let slug_graph = slug_edges::collect_slug_edges(evaluation, None).unwrap();
    let (report, counterparts) =
        edges::compare_generated_edges_and_pair(&bazel_graph, &slug_graph).unwrap();
    assert_eq!(report["edges_equal"].as_bool(), Some(true));
    assert_eq!(
        report["source_exec_paths"]["edges_equal"].as_bool(),
        Some(true)
    );
    let receipt = compare(evaluation, &slug_graph, &counterparts, &captured).unwrap();
    println!("\nSLUG_REPO_MAPPING_FIELDS {receipt}");
}

pub(super) fn compare(
    evaluation: &BuildCommandEvaluation,
    slug_graph: &edges::EdgeGraph,
    counterparts: &[usize],
    captured: &bazel::RepoMappingCapture,
) -> Result<Value, String> {
    let (left, contents) = captured.as_ref().map_err(Clone::clone)?;
    let mut selected = slug_graph
        .actions
        .iter()
        .enumerate()
        .filter(|(_, row)| selects(row));
    let (right, row) = selected
        .next()
        .ok_or("Slug root repository mapping is absent")?;
    if selected.next().is_some()
        || counterparts.get(*left) != Some(&right)
        || !matches!(row.outputs.as_slice(), [OutputPath::Bin(_)])
    {
        return Err("Slug root repository mapping lacks a unique paired primary file".into());
    }
    let requested = evaluation
        .sole_requested_analysis()?
        .configured_target_key()
        .ok_or("Slug requested repository mapping has no configured owner")?;
    let action = evaluation
        .analyses()
        .flat_map(|node| node.actions())
        .nth(right)
        .ok_or("Slug repository mapping lost its configured action")?;
    let [output] = action.outputs() else {
        return Err("Slug repository mapping requires a sole output".into());
    };
    let view = ConfiguredRunfilesSupportActionView::from_configured_action(action)?;
    let spec = view.spec();
    if view.owner() != requested
        || view.output() != output
        || !matches!(spec, RunfilesSupportActionSpec::RepoMappingManifest { .. })
    {
        return Err("Slug repository mapping requires the requested owner's exact manifest".into());
    }

    let mut remaining = contents.as_slice();
    spec.visit_repo_mapping_manifest_rows(|source, apparent, canonical| {
        consume_row(&mut remaining, source, apparent, canonical)
    })
    .map_err(|difference| match difference {
        ManifestDifference::InvalidSlugManifest => "invalid Slug repository mapping recipe",
        ManifestDifference::ChangedBytes => "repository mapping bytes differ",
    })?;
    if !remaining.is_empty() {
        return Err("Bazel repository mapping has trailing bytes".into());
    }
    Ok(json!({
        "matched": true,
        "owner": OWNER,
        "mnemonic": FAMILY,
        "paired_actions": counterparts.len(),
        "bytes": contents.len(),
        "sha256": hex::encode(Sha256::digest(contents)),
        "executable": false,
        "action_key_compared": false,
    }))
}

#[test]
fn repo_mapping_comparison_preserves_latin1_bytes_and_row_order() {
    let contents = latin1_bytes("a,b,Ã©\nz,y,x\n").unwrap();
    let mut remaining = contents.as_slice();
    assert!(consume_row(&mut remaining, "z", "y", "x").is_err());
    let mut remaining = contents.as_slice();
    consume_row(&mut remaining, "a", "b", "é").unwrap();
    assert!(!remaining.is_empty());
    consume_row(&mut remaining, "z", "y", "x").unwrap();
    assert!(remaining.is_empty());
    assert_eq!(latin1_bytes("é").unwrap().as_slice(), b"\xe9");
    assert!(latin1_bytes("雪").is_err());
    assert!(latin1_bytes("").is_err());
}
