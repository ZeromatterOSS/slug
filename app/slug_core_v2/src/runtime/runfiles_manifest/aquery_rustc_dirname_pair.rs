//! Private release Rustc contributor comparison over the paired edge graphs.

use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use slug_analysis_v2::ConfiguredAction;
use slug_build_api_v2::ActionOutputKind;

use super::BuildCommandEvaluation;
use super::edges::EdgeGraph;
use super::edges::InputRef;
use super::edges::PackedInputRef;
use super::inventory::MAX_ACTIONS;
use super::inventory::OutputPath;

const BAZEL: &[u8; 8] = b"SLUGDR\x01\0";
const SLUG: &[u8; 8] = b"SLUGDS\x01\0";
const HEADER: usize = 12;
const ROW: usize = 6;
const MAX_ROWS: usize = 4096;
const PRIMARY: &str = "app/slug_cli_v2/slug";

struct Groups<'a> {
    bytes: &'a [u8],
    rows: usize,
    groups: u16,
}

impl<'a> Groups<'a> {
    fn read(bytes: &'a [u8], tag: &[u8; 8]) -> Result<Self, &'static str> {
        if !bytes.starts_with(tag) || bytes.len() < HEADER {
            return Err("rustc_dirname_group_tag");
        }
        let rows = usize::from(u16::from_be_bytes(bytes[8..10].try_into().unwrap()));
        let groups = u16::from_be_bytes(bytes[10..12].try_into().unwrap());
        let bytes = &bytes[HEADER..];
        if rows == 0
            || rows > MAX_ROWS
            || groups == 0
            || usize::from(groups) > rows
            || bytes.len() != rows * ROW
        {
            return Err("rustc_dirname_group_shape");
        }
        let mut next = 0;
        for row in bytes.chunks_exact(ROW) {
            let group = u16::from_be_bytes(row[4..].try_into().unwrap());
            if group >= groups || group > next || (tag == BAZEL && row[..4] == [0; 4]) {
                return Err("rustc_dirname_group_order");
            }
            next += u16::from(group == next);
        }
        if next != groups {
            return Err("rustc_dirname_group_count");
        }
        Ok(Self {
            bytes,
            rows,
            groups,
        })
    }

    fn rows(&self) -> impl Iterator<Item = (u32, u16)> + '_ {
        self.bytes.chunks_exact(ROW).map(|row| {
            (
                u32::from_be_bytes(row[..4].try_into().unwrap()),
                u16::from_be_bytes(row[4..].try_into().unwrap()),
            )
        })
    }
}

pub(super) struct BazelCapture<'a> {
    primary: &'a str,
    groups: Groups<'a>,
    captured: Option<Result<BazelGroups, &'static str>>,
}

pub(super) struct BazelGroups {
    action: usize,
    primary_slot: usize,
    groups: u16,
    rows: Vec<(PackedInputRef, u16)>,
}

impl<'a> BazelCapture<'a> {
    pub(super) fn new(primary: &'a str, bytes: &'a [u8]) -> Result<Self, &'static str> {
        let (root, rest) = primary
            .strip_prefix("bazel-out/")
            .and_then(|path| path.split_once('/'))
            .ok_or("rustc_dirname_bazel_primary")?;
        if root.is_empty()
            || root == "."
            || root == ".."
            || primary.len() > 1024
            || !root
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
            || !rest
                .strip_prefix("bin/")
                .is_some_and(|path| path == PRIMARY)
        {
            return Err("rustc_dirname_bazel_primary");
        }
        Ok(Self {
            primary,
            groups: Groups::read(bytes, BAZEL)?,
            captured: None,
        })
    }

    pub(super) fn primary(&self) -> &str {
        self.primary
    }

    pub(super) fn refuse(&mut self, reason: &'static str) {
        self.captured = Some(Err(reason));
    }

    pub(super) fn observe(
        &mut self,
        action: usize,
        primary_slot: usize,
        mut resolve: impl FnMut(u32) -> Result<PackedInputRef, &'static str>,
    ) {
        if self.captured.is_some() {
            self.refuse("rustc_dirname_bazel_ambiguous");
            return;
        }
        // One exact bounded vector of packed existing declaration coordinates.
        self.captured = Some((|| {
            let mut rows = Vec::new();
            rows.try_reserve_exact(self.groups.rows)
                .map_err(|_| "rustc_dirname_group_scratch")?;
            for (id, group) in self.groups.rows() {
                rows.push((resolve(id)?, group));
            }
            Ok(BazelGroups {
                action,
                primary_slot,
                groups: self.groups.groups,
                rows,
            })
        })());
    }

    pub(super) fn finish(self) -> Result<BazelGroups, &'static str> {
        self.captured
            .unwrap_or(Err("rustc_dirname_bazel_unavailable"))
    }
}

fn has_input(graph: &EdgeGraph, action: usize, input: PackedInputRef) -> bool {
    graph
        .actions
        .get(action)
        .and_then(|row| row.inputs.as_ref())
        .is_some_and(|inputs| inputs.binary_search(&input).is_ok())
}

fn compare_rows(
    bazel: &EdgeGraph,
    slug: &EdgeGraph,
    counterparts: &[usize],
    left: &BazelGroups,
    slug_action: usize,
    slug_input_roles: &[PackedInputRef],
    right: &Groups<'_>,
    mut slug_slot: impl FnMut(usize, usize) -> Result<usize, &'static str>,
) -> Result<[u8; 32], &'static str> {
    if counterparts.get(left.action).copied() != Some(slug_action)
        || left.rows.len() != right.rows
        || left.groups != right.groups
    {
        return Err("rustc_dirname_selected_pair");
    }
    let primary = |graph: &EdgeGraph, action: usize, slot: usize| {
        graph.actions.get(action).is_some_and(|row| {
            row.owner == super::rustc_crate_root::OWNER
                && row.family == "Rustc"
                && matches!(row.outputs.get(slot), Some(OutputPath::Bin(path)) if path == PRIMARY)
        })
    };
    let slug_primary = slug_slot(slug_action, 0)?;
    if !primary(bazel, left.action, left.primary_slot) || !primary(slug, slug_action, slug_primary)
    {
        return Err("rustc_dirname_selected_primary");
    }
    let mut digest = Sha256::new();
    digest.update(b"slug.rustc.dirname-paired\0v1");
    digest.update((right.rows as u16).to_be_bytes());
    digest.update(right.groups.to_be_bytes());
    for (&(bazel_input, bazel_group), (slug_raw, slug_group)) in left.rows.iter().zip(right.rows())
    {
        let InputRef::Produced {
            action: bazel_producer,
            output: bazel_slot,
        } = bazel_input.unpack()
        else {
            return Err("rustc_dirname_bazel_producer");
        };
        let slug_producer = usize::try_from(slug_raw >> 16).unwrap();
        let raw_slot = usize::from(slug_raw as u16);
        let sorted_slot = slug_slot(slug_producer, raw_slot)?;
        let slug_input = InputRef::Produced {
            action: slug_producer,
            output: sorted_slot,
        }
        .pack()?;
        let bazel_row = bazel
            .actions
            .get(bazel_producer)
            .ok_or("rustc_dirname_bazel_producer")?;
        let slug_row = slug
            .actions
            .get(slug_producer)
            .ok_or("rustc_dirname_slug_producer")?;
        if bazel_group != slug_group
            || counterparts.get(bazel_producer).copied() != Some(slug_producer)
            || !matches!((bazel_row.outputs.get(bazel_slot), slug_row.outputs.get(sorted_slot)),
                (Some(OutputPath::Bin(left)), Some(OutputPath::Bin(right))) if left == right)
            || bazel_row.family != "Rustc"
            || slug_row.family != "Rustc"
            || !has_input(bazel, left.action, bazel_input)
            || !has_input(slug, slug_action, slug_input)
            || slug_input_roles.binary_search(&slug_input).is_err()
        {
            return Err("rustc_dirname_contributor_pair");
        }
        digest.update((bazel_producer as u16).to_be_bytes());
        digest.update((bazel_slot as u16).to_be_bytes());
        digest.update(bazel_group.to_be_bytes());
    }
    Ok(digest.finalize().into())
}

pub(super) fn compare(
    evaluation: &BuildCommandEvaluation,
    bazel: &EdgeGraph,
    slug: &EdgeGraph,
    counterparts: &[usize],
    left: &BazelGroups,
    slug_action: usize,
    slug_input_roles: &[PackedInputRef],
    stream: &[u8],
) -> Result<Value, &'static str> {
    let right = Groups::read(stream, SLUG)?;
    if slug.actions.len() > MAX_ACTIONS {
        return Err("rustc_dirname_slug_actions");
    }
    // Only borrowed action handles, with the same order as collect_slug_edges.
    let mut actions: Vec<&ConfiguredAction> = Vec::new();
    actions
        .try_reserve_exact(slug.actions.len())
        .map_err(|_| "rustc_dirname_group_scratch")?;
    for action in evaluation.analyses().flat_map(|node| node.actions()) {
        if actions.len() == slug.actions.len() {
            return Err("rustc_dirname_slug_actions");
        }
        actions.push(action);
    }
    if actions.len() != slug.actions.len() {
        return Err("rustc_dirname_slug_actions");
    }
    let digest = compare_rows(
        bazel,
        slug,
        counterparts,
        left,
        slug_action,
        slug_input_roles,
        &right,
        |producer, raw| {
            let action = actions.get(producer).ok_or("rustc_dirname_slug_producer")?;
            let output = action
                .outputs()
                .get(raw)
                .ok_or("rustc_dirname_slug_output")?;
            if output.kind() != ActionOutputKind::File
                || action
                    .spawn_spec()
                    .is_none_or(|spawn| spawn.mnemonic() != "Rustc")
            {
                return Err("rustc_dirname_slug_output");
            }
            slug.actions[producer]
                .outputs
                .binary_search_by(|path| match path {
                    OutputPath::Bin(path) => path.as_str().cmp(output.root_relative_path()),
                    OutputPath::Other(_) => std::cmp::Ordering::Greater,
                })
                .map_err(|_| "rustc_dirname_slug_output")
        },
    )?;
    Ok(json!({
        "matched": true,
        "scope": "rustc_dirname_contributor_groups",
        "bazel_action": left.action,
        "slug_action": slug_action,
        "contributors": right.rows,
        "directories": right.groups,
        "sha256": hex::encode(digest),
    }))
}

#[test]
fn dirname_pair_requires_the_exact_input_role_and_sorted_cooutput() {
    use super::edges::EdgeAction;
    use super::inventory::ConfigurationRole;

    fn row(owner: &str, paths: &[&str], inputs: Vec<PackedInputRef>) -> EdgeAction {
        EdgeAction {
            owner: owner.into(),
            owner_id: 1,
            config_id: 1,
            role: ConfigurationRole::Target,
            family: "Rustc".into(),
            outputs: paths
                .iter()
                .map(|path| OutputPath::Bin((*path).into()))
                .collect(),
            solib_portable_output: None,
            inputs: Some(inputs.into_boxed_slice()),
            source_inputs: Box::default(),
            source_symlink: None,
            repeated: 0,
        }
    }

    fn input(action: usize, output: usize) -> PackedInputRef {
        InputRef::Produced { action, output }.pack().unwrap()
    }

    let owner = super::rustc_crate_root::OWNER;
    let bazel = EdgeGraph {
        actions: vec![
            row("//:lib", &["lib/a.rlib", "lib/b.rlib"], vec![]),
            row(owner, &[PRIMARY], vec![input(0, 0), input(0, 1)]),
        ],
        source_paths: vec![],
        source_visits: 0,
    };
    let slug = EdgeGraph {
        actions: vec![
            row(owner, &[PRIMARY], vec![input(1, 0), input(1, 1)]),
            row("//:lib", &["lib/a.rlib", "lib/b.rlib"], vec![]),
        ],
        source_paths: vec![],
        source_visits: 0,
    };
    let left = BazelGroups {
        action: 1,
        primary_slot: 0,
        groups: 2,
        rows: vec![(input(0, 0), 0), (input(0, 1), 1), (input(0, 0), 0)],
    };
    let mut data = SLUG.to_vec();
    data.extend([0, 3, 0, 2]);
    for (raw_slot, group) in [(1u16, 0u16), (0, 1), (1, 0)] {
        data.extend(1u16.to_be_bytes());
        data.extend(raw_slot.to_be_bytes());
        data.extend(group.to_be_bytes());
    }
    let right = Groups::read(&data, SLUG).unwrap();
    let exact = [input(1, 0), input(1, 1)];
    let slot = |action, raw| Ok(if action == 1 { 1 - raw } else { raw });
    assert!(compare_rows(&bazel, &slug, &[1, 0], &left, 0, &exact, &right, slot).is_ok());
    assert_eq!(
        compare_rows(&bazel, &slug, &[1, 0], &left, 0, &exact[..1], &right, slot),
        Err("rustc_dirname_contributor_pair")
    );
    assert_eq!(
        compare_rows(
            &bazel,
            &slug,
            &[1, 0],
            &left,
            0,
            &exact,
            &right,
            |_, raw| Ok(raw)
        ),
        Err("rustc_dirname_contributor_pair")
    );
    *data.last_mut().unwrap() = 1;
    let changed = Groups::read(&data, SLUG).unwrap();
    assert_eq!(
        compare_rows(&bazel, &slug, &[1, 0], &left, 0, &exact, &changed, slot),
        Err("rustc_dirname_contributor_pair")
    );
}
