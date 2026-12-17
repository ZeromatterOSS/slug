//! Compare the selected process-wrapper File words against a pinned Bazel capture.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::edges::{EdgeGraph, InputRef, PackedInputRef};
use super::inventory::OutputPath;
use crate::runtime::aquery_receipt::rustc_wrapper::{ArtifactSlot, MAX_FILES, MAX_WORDS, Observation};

pub(super) const CACHE_OWNER: &str = crate::runtime::aquery_receipt::CACHE_RUSTC_OWNER;
pub(super) const WRAPPER_OWNER: &str = "@@rules_rust+//util/process_wrapper:process_wrapper";
const MAX_ACTIONS: usize = 8;
const INVALID: &str = "rustc_wrapper_bazel_sidecar";
const PAIR: &str = "rustc_wrapper_producer_pair";

fn token(value: &Value) -> Result<&str, &'static str> {
    value.as_str().filter(|text| text.len() == 64 && text.bytes().all(|b|
        b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
    )).ok_or(INVALID)
}

fn positive(value: &Value) -> Result<u32, &'static str> {
    value.as_u64().and_then(|id| u32::try_from(id).ok()).filter(|&id| id != 0).ok_or(INVALID)
}

pub(super) const SOURCE_PATH: &str = "app/slug_reapi_cache_v2/src/lib.rs";
const SOURCE_LABEL: &str = "@@//app/slug_reapi_cache_v2:src/lib.rs";

pub(super) struct BazelPathRoles {
    pub(super) positions: [u16; 2],
    pub(super) source: u32,
    pub(super) donor: u32,
    pub(super) compiler: u32,
}

pub(super) struct BazelBoundPathRoles {
    pub(super) positions: [u16; 2],
    pub(super) source: u32,
    pub(super) donor: PackedInputRef,
}

pub(super) struct BazelWanted {
    primary: u32,
    pub(super) key: String,
    pub(super) configuration: String,
    wrapper: u32,
    files: Vec<(u16, u32)>,
    pub(super) paths: Option<BazelPathRoles>,
}

pub(super) struct BazelBound {
    action: usize,
    primary_slot: usize,
    wrapper: PackedInputRef,
    files: Vec<(u16, PackedInputRef)>,
    paths: Option<Result<BazelBoundPathRoles, &'static str>>,
}

impl BazelWanted {
    pub(super) fn resolve(
        &self, action: usize, primary_slot: usize,
        paths: Option<Result<BazelBoundPathRoles, &'static str>>,
        mut lookup: impl FnMut(u32, bool) -> Result<PackedInputRef, &'static str>,
    ) -> Result<BazelBound, &'static str> {
        let wrapper = lookup(self.wrapper, true)?;
        let mut files = Vec::with_capacity(self.files.len());
        for &(position, id) in &self.files {
            files.push((position, lookup(id, false)?));
        }
        if self.paths.is_some() != paths.is_some() {
            return Err(INVALID);
        }
        Ok(BazelBound { action, primary_slot, wrapper, files, paths })
    }
}

pub(super) struct BazelCapture {
    rows: Vec<(BazelWanted, Option<Result<BazelBound, &'static str>>)>,
    evidence: [u8; 32],
}

impl BazelCapture {
    pub(super) fn read(bytes: &[u8], graph: Option<&str>) -> Result<Self, &'static str> {
        if bytes.is_empty() || bytes.len() > 8 << 10 {
            return Err(INVALID);
        }
        let raw: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        let path_roles = match raw["version"].as_u64() {
            Some(1) => false,
            Some(2) => true,
            _ => return Err(INVALID),
        };
        // The supervised launcher stages canonical JSON. An ambiguous duplicate
        // key or alternate number representation cannot round-trip to it.
        if serde_json::to_vec(&raw).map_err(|_| INVALID)? != bytes
            || raw.as_object().is_none_or(|row| row.len() != 5)
            || raw["scope"].as_str() != Some("bazel_only")
            || Some(token(&raw["release_graph_sha256"])?) != graph
        {
            return Err(INVALID);
        }
        token(&raw["selected_aquery_sha256"])?;
        let rows = raw["actions"].as_array().filter(|rows| (1..=MAX_ACTIONS).contains(&rows.len())).ok_or(INVALID)?;
        let mut high = 0;
        let mut captured = Vec::with_capacity(rows.len());
        for raw in rows {
            if raw.as_object().is_none_or(|row| row.len() != 6 + 2 * usize::from(path_roles)) {
                return Err(INVALID);
            }
            let primary = positive(&raw["primary_artifact"])?;
            let wrapper = positive(&raw["wrapper_artifact"])?;
            if primary <= high || primary == wrapper {
                return Err(INVALID);
            }
            high = primary;
            token(&raw["argv_sha256"])?;
            let operands = raw["arg_files"].as_array().filter(|rows| rows.len() <= MAX_FILES).ok_or(INVALID)?;
            let mut files = Vec::with_capacity(operands.len());
            let mut next = 2;
            for operand in operands {
                let [position, id] = operand.as_array().ok_or(INVALID)?.as_slice() else { return Err(INVALID) };
                let position = positive(position)? as usize;
                let id = positive(id)?;
                if position < next || position >= MAX_WORDS || position % 2 != 0 || (id == primary || id == wrapper) {
                    return Err(INVALID);
                }
                next = position + 2;
                files.push((position as u16, id));
            }
            let paths = path_roles.then(|| {
                let [source_position, source] = raw["source_root"].as_array().ok_or(INVALID)?.as_slice() else {
                    return Err(INVALID);
                };
                let [donor_position, donor, compiler] = raw["sysroot_donor"].as_array().ok_or(INVALID)?.as_slice() else {
                    return Err(INVALID);
                };
                let (source_position, donor_position) = (positive(source_position)? as usize, positive(donor_position)? as usize);
                let (source, donor, compiler) = (positive(source)?, positive(donor)?, positive(compiler)?);
                if source_position < next || source_position % 2 != 1
                    || source_position >= donor_position || donor_position >= MAX_WORDS
                    || source == donor || source == compiler || donor == compiler
                    || [source, donor, compiler].iter().any(|id| {
                        *id == primary || *id == wrapper || files.iter().any(|&(_, operand)| operand == *id)
                    })
                {
                    return Err(INVALID);
                }
                Ok(BazelPathRoles { positions: [source_position as u16, donor_position as u16], source, donor, compiler })
            }).transpose()?;
            captured.push((BazelWanted {
                primary, wrapper, files, paths,
                key: token(&raw["action_key"])?.to_owned(),
                configuration: token(&raw["configuration_checksum"])?.to_owned(),
            }, None));
        }
        Ok(Self { rows: captured, evidence: Sha256::digest(bytes).into() })
    }

    pub(super) fn wants_path_roles(&self) -> bool {
        self.rows[0].0.paths.is_some()
    }

    pub(super) fn observe(
        &mut self, primary: u32, resolve: impl FnOnce(&BazelWanted) -> Result<BazelBound, &'static str>,
    ) {
        if let Some((request, outcome)) = self.rows.iter_mut().find(|(request, _)| request.primary == primary) {
            *outcome = Some(if outcome.is_some() { Err(INVALID) } else { resolve(request) });
        }
    }

    pub(super) fn compare(
        self, bazel: &EdgeGraph, slug: &EdgeGraph, counterparts: &[usize], observed: Observation<'_>,
    ) -> Result<Value, &'static str> {
        let selected = observed.primary.producer;
        let mut candidate = None;
        for (_, row) in self.rows {
            let row = row.ok_or(INVALID)??;
            if counterparts.get(row.action).copied() == Some(selected) && candidate.replace(row).is_some() {
                return Err(PAIR);
            }
        }
        let row = candidate.ok_or(PAIR)?;
        if observed.files.is_empty() || row.files.len() != observed.files.len() {
            return Err(PAIR);
        }
        let primary = InputRef::Produced { action: row.action, output: row.primary_slot }.pack()?;
        pair_output(bazel, slug, counterparts, primary, &observed.primary)?;
        let wrapper = pair_output(bazel, slug, counterparts, row.wrapper, &observed.wrapper)?;
        if !has_input(bazel, row.action, row.wrapper) || !has_input(slug, selected, wrapper) {
            return Err(PAIR);
        }
        let mut digest = Sha256::new();
        digest.update(b"slug.stage103.cache-rustc-wrapper-file-words\0v1");
        digest.update(self.evidence);
        digest.update(observed.declarations);
        digest.update((row.action as u16).to_be_bytes());
        digest.update((selected as u16).to_be_bytes());
        digest.update((row.files.len() as u16).to_be_bytes());
        for (index, ((position, bazel_file), slug_file)) in row.files.iter().zip(&observed.files).enumerate() {
            let paired = pair_output(bazel, slug, counterparts, *bazel_file, slug_file)?;
            if !has_input(bazel, row.action, *bazel_file) || !has_input(slug, selected, paired) {
                return Err(PAIR);
            }
            let InputRef::Produced { action, output } = paired.unpack() else { return Err(PAIR) };
            digest.update(position.to_be_bytes());
            digest.update(((observed.range.start + 2 * index + 1) as u16).to_be_bytes());
            digest.update((action as u16).to_be_bytes());
            digest.update((output as u16).to_be_bytes());
        }
        let mut result = json!({
            "matched": true, "scope": "cache_rustc_wrapper_file_words",
            "bazel_action": row.action, "slug_action": selected,
            "operands": row.files.len(), "sha256": hex::encode(digest.finalize()),
        });
        match (row.paths, observed.paths) {
            (None, None) => {}
            (Some(left), Some(right)) => {
                let paths = (|| {
                    let left = left?;
                    let right = right?;
                    if right.source != &slug_identity_v2::CanonicalLabel::parse(SOURCE_LABEL).expect("fixed cache Source label")
                        || bazel.source_paths.get(left.source as usize).map(String::as_str) != Some(SOURCE_PATH)
                        || bazel.actions[row.action].source_inputs.binary_search(&left.source).is_err()
                        || !slug.actions[selected].source_inputs.iter().any(|&index| {
                            slug.source_paths.get(index as usize).map(String::as_str) == Some(SOURCE_PATH)
                        })
                    {
                        return Err("rustc_wrapper_source_pair");
                    }
                    let InputRef::Produced { action: bazel_producer, output: bazel_output } = left.donor.unpack() else { return Err(PAIR) };
                    let InputRef::Produced { action: slug_producer, output: slug_output } =
                        pair_output(bazel, slug, counterparts, left.donor, &right.donor)?.unpack() else { return Err(PAIR) };
                    let mut digest = Sha256::new();
                    digest.update(b"slug.stage103.cache-rustc-logical-path-roles\0v1");
                    digest.update(self.evidence);
                    digest.update(observed.declarations);
                    digest.update(right.donor_digest);
                    for coordinate in [row.action, selected, bazel_producer, bazel_output, slug_producer, slug_output] {
                        digest.update((coordinate as u32).to_be_bytes());
                    }
                    for position in [left.positions[0], right.source_position, left.positions[1], right.donor_position] {
                        digest.update(position.to_be_bytes());
                    }
                    Ok(json!({
                        "matched": true, "scope": "cache_rustc_logical_path_roles",
                        "bazel_action": row.action, "slug_action": selected,
                        "source_positions": [left.positions[0], right.source_position],
                        "sysroot_positions": [left.positions[1], right.donor_position],
                        "bazel_donor": [bazel_producer, bazel_output],
                        "slug_donor": [slug_producer, slug_output],
                        "sha256": hex::encode(digest.finalize()),
                    }))
                })();
                result["path_roles"] = paths.unwrap_or_else(|reason: &'static str| {
                    json!({"matched": false, "reason": reason})
                });
            }
            _ => return Err(INVALID),
        }
        Ok(result)
    }
}

fn has_input(graph: &EdgeGraph, action: usize, input: PackedInputRef) -> bool {
    graph.actions.get(action).and_then(|row| row.inputs.as_ref())
        .is_some_and(|inputs| inputs.binary_search(&input).is_ok())
}

fn pair_output(
    bazel: &EdgeGraph, slug: &EdgeGraph, counterparts: &[usize],
    left: PackedInputRef, right: &ArtifactSlot<'_>,
) -> Result<PackedInputRef, &'static str> {
    let InputRef::Produced { action, output } = left.unpack() else { return Err(PAIR) };
    if counterparts.get(action).copied() != Some(right.producer) {
        return Err(PAIR);
    }
    let path = right.output.root_relative_path();
    if !matches!(bazel.actions.get(action).and_then(|row| row.outputs.get(output)),
        Some(OutputPath::Bin(left)) if left == path)
    {
        return Err(PAIR);
    }
    // Exact raw declaration File identity was already admitted by the renderer
    // observer. This only translates its output to release inventory order.
    let output = slug.actions.get(right.producer).ok_or(PAIR)?.outputs.binary_search_by(|entry| {
        match entry {
            OutputPath::Bin(value) => value.as_str().cmp(path),
            OutputPath::Other(_) => std::cmp::Ordering::Greater,
        }
    }).map_err(|_| PAIR)?;
    InputRef::Produced { action: right.producer, output }.pack()
}

#[test]
fn wrapper_pair_preserves_repeated_word_slots_and_refuses_equal_path_foreign_producers() {
    use std::sync::Arc;

    use slug_build_api_v2::{ActionOutput, ActionOutputKind, DerivedArtifactRoot};
    use slug_configuration_v2::{HostPathFlavor, SlugConfiguration};
    use slug_configuration_v2::native::host::{AutoCpuToken, HostConversionInputs};

    use super::edges::EdgeAction;
    use super::inventory::ConfigurationRole;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8), Some(HostPathFlavor::Unix), None, Arc::from([]), Arc::from([]),
    ).unwrap();
    let root = DerivedArtifactRoot::bin(SlugConfiguration::default_target(&host).unwrap()).unwrap();
    let primary = ActionOutput::new(root.clone(), "cache.rlib", ActionOutputKind::File);
    let executable = ActionOutput::new(root.clone(), "process_wrapper", ActionOutputKind::File);
    let flags = ActionOutput::new(root.clone(), "flags.txt", ActionOutputKind::File);
    let anchor = ActionOutput::new(root, "toolchain/rust.sysroot", ActionOutputKind::File);
    let source = slug_identity_v2::CanonicalLabel::parse(SOURCE_LABEL).unwrap();
    let foreign_source = slug_identity_v2::CanonicalLabel::parse("@@//app/slug_reapi_cache_v2:src/foreign.rs").unwrap();
    let input = |producer| InputRef::Produced { action: producer, output: 0 }.pack().unwrap();
    let graph = || {
        let mut inputs = vec![input(1), input(2), input(3)];
        inputs.sort_unstable();
        EdgeGraph {
            actions: [CACHE_OWNER, WRAPPER_OWNER, "@@//:first", "@@//:foreign", "@@//:toolchain", "@@//:wrong_toolchain"].into_iter().enumerate()
                .map(|(action, owner)| {
                    let path = [&primary, &executable, &flags, &flags, &anchor, &anchor][action].root_relative_path();
                    EdgeAction {
                        owner: owner.into(), owner_id: action + 1, config_id: 1,
                        role: ConfigurationRole::Target, family: "Rustc".into(),
                        outputs: vec![OutputPath::Bin(path.into())],
                        solib_portable_output: None,
                        inputs: Some(if action == 0 { inputs.clone().into_boxed_slice() } else { Box::default() }),
                        source_inputs: if action == 0 { Box::new([0]) } else { Box::default() },
                        source_symlink: None, repeated: 0,
                    }
                }).collect(),
            source_paths: vec![SOURCE_PATH.into()], source_visits: 1,
        }
    };
    let sha = "a".repeat(64);
    let sidecar = |position: u16, source_position: Option<u16>| {
        let mut row = json!({
            "primary_artifact": 5, "wrapper_artifact": 6, "action_key": "c".repeat(64),
            "configuration_checksum": "d".repeat(64), "argv_sha256": "e".repeat(64),
            "arg_files": [[2, 9], [position, 10], [6, 9]],
        });
        if let Some(source_position) = source_position {
            row["source_root"] = json!([source_position, 11]);
            row["sysroot_donor"] = json!([26, 12, 13]);
        }
        serde_json::to_vec(&json!({
            "scope": "bazel_only", "version": if source_position.is_some() { 2 } else { 1 },
            "release_graph_sha256": sha, "selected_aquery_sha256": "b".repeat(64), "actions": [row],
        })).unwrap()
    };
    assert!(BazelCapture::read(&sidecar(3, None), Some(&sha)).is_err());
    assert!(BazelCapture::read(&sidecar(4, None), Some(&"f".repeat(64))).is_err());
    assert!(BazelCapture::read(&sidecar(4, Some(8)), Some(&sha)).is_err());
    assert!(BazelCapture::read(&sidecar(4, Some(27)), Some(&sha)).is_err());

    let compare = |file_producers: [usize; 3], path_source: &slug_identity_v2::CanonicalLabel, path_producer: Option<usize>, declared_source: Result<bool, &'static str>, bazel_bound: bool| {
        let mut capture = BazelCapture::read(&sidecar(4, path_producer.map(|_| 9)), Some(&sha)).unwrap();
        assert_eq!(capture.wants_path_roles(), path_producer.is_some());
        capture.observe(5, |request| request.resolve(0, 0, request.paths.as_ref().map(|paths| {
            assert_eq!([paths.source, paths.donor, paths.compiler], [11, 12, 13]);
            bazel_bound.then_some(BazelBoundPathRoles {
                positions: paths.positions, source: 0, donor: input(4),
            }).ok_or("rustc_wrapper_bazel_role")
        }), |id, executable| {
            assert_eq!(id == 6, executable);
            Ok(input(match id { 6 => 1, 9 => 2, 10 => 3, _ => unreachable!() }))
        }));
        let mut slug = graph();
        if declared_source == Ok(false) {
            slug.actions[0].source_inputs = Box::default();
        }
        capture.compare(&graph(), &slug, &[0, 1, 2, 3, 4, 5], Observation {
            declarations: [42; 32],
            primary: ArtifactSlot { producer: 0, output: &primary },
            wrapper: ArtifactSlot { producer: 1, output: &executable },
            files: file_producers.into_iter().map(|producer| ArtifactSlot { producer, output: &flags }).collect(),
            range: 1..7,
            paths: path_producer.map(|producer| declared_source.map(|_| crate::runtime::aquery_receipt::rustc_wrapper::PathRoles {
                source: path_source,
                source_position: 11,
                donor: ArtifactSlot { producer, output: &anchor },
                donor_position: 29,
                donor_digest: [12; 32],
            })),
        })
    };
    assert_eq!(compare([2, 3, 2], &source, None, Ok(true), true).unwrap()["operands"], 3);
    assert_eq!(compare([2, 2, 3], &source, None, Ok(true), true), Err(PAIR));
    let result = compare([2, 3, 2], &source, Some(4), Ok(true), true).unwrap();
    assert_eq!(result["path_roles"]["source_positions"], json!([9, 11]));
    assert_eq!(result["path_roles"]["sysroot_positions"], json!([26, 29]));
    assert_eq!(result["path_roles"]["slug_donor"], json!([4, 0]));
    for (source, producer, declared, bazel_bound, reason) in [
        (&source, 5, Ok(true), true, PAIR),
        (&source, 4, Ok(false), true, "rustc_wrapper_source_pair"),
        (&foreign_source, 4, Ok(true), true, "rustc_wrapper_source_pair"),
        (&source, 4, Ok(true), false, "rustc_wrapper_bazel_role"),
        (&source, 4, Err("rustc_cache_crate_root_missing_declared_source"), true,
            "rustc_cache_crate_root_missing_declared_source"),
    ] {
        let partial = compare([2, 3, 2], source, Some(producer), declared, bazel_bound).unwrap();
        assert_eq!(partial["matched"], true);
        assert_eq!(partial["sha256"], result["sha256"]);
        assert_eq!(partial["path_roles"], json!({"matched": false, "reason": reason}));
    }
    assert_eq!(compare([2, 2, 3], &source, Some(4), Ok(true), true), Err(PAIR));
}
