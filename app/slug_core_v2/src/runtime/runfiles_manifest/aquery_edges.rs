//! Declared inputs compared through resolved producers and exact source exec paths.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

use serde_json::Value;
use serde_json::json;
use slug_identity_v2::CanonicalRepoName;

use super::inventory::ConfigurationRole;
use super::inventory::MAX_ACTIONS;
use super::inventory::MAX_FAMILY_BYTES;
use super::inventory::MAX_INVENTORY_BYTES;
use super::inventory::MAX_OUTPUT_NAMES;
use super::inventory::MAX_PATH_BYTES;
use super::inventory::OutputPath;

pub(super) const MAX_ACTION_INPUT_MEMBERSHIPS: usize = 262_144;
const MAX_SOURCE_PATHS: usize = 262_144;
// One side may hold the previous all-source row bank in packed storage.
// The per-action temporary frontier and the producer walks retain their own bounds.
const MAX_RETAINED_MEMBERSHIP_BYTES: usize = 2 << 20;
pub(super) const MAX_INPUT_WORK: usize = 2_000_000;
const MAX_EXAMPLES: usize = 8;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum InputRef {
    Produced { action: usize, output: usize },
    StableStatus,
    VolatileStatus,
}

/// Exact side-local producer coordinate. Numeric order is the original
/// comparison order: producer, output slot, then the two workspace statuses.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct PackedInputRef(u32);

impl PackedInputRef {
    const OUTPUT_BITS: u32 = 15;
    const OUTPUT_MASK: u32 = (1 << Self::OUTPUT_BITS) - 1;
    const STABLE: u32 = 1 << 28;
    const VOLATILE: u32 = Self::STABLE + 1;

    pub(super) fn unpack(self) -> InputRef {
        match self.0 {
            Self::STABLE => InputRef::StableStatus,
            Self::VOLATILE => InputRef::VolatileStatus,
            address => InputRef::Produced {
                action: (address >> Self::OUTPUT_BITS) as usize,
                output: (address & Self::OUTPUT_MASK) as usize,
            },
        }
    }
}

const _: () =
    assert!(MAX_ACTIONS <= 1 << 13 && MAX_OUTPUT_NAMES <= 1 << PackedInputRef::OUTPUT_BITS);

impl InputRef {
    pub(super) fn pack(self) -> Result<PackedInputRef, &'static str> {
        let value = match self {
            Self::Produced { action, output }
                if action < MAX_ACTIONS && output < MAX_OUTPUT_NAMES =>
            {
                ((action as u32) << PackedInputRef::OUTPUT_BITS) | output as u32
            }
            Self::StableStatus => PackedInputRef::STABLE,
            Self::VolatileStatus => PackedInputRef::VOLATILE,
            _ => return Err("producer coordinate exceeds packed edge limits"),
        };
        Ok(PackedInputRef(value))
    }
}

#[derive(Default)]
pub(super) struct MembershipStorage {
    bytes: usize,
}

impl MembershipStorage {
    pub(super) fn admit(&mut self, inputs: usize, sources: usize) -> Result<(), &'static str> {
        if inputs
            .checked_add(sources)
            .is_none_or(|count| count > MAX_ACTION_INPUT_MEMBERSHIPS)
        {
            return Err("declared action input membership limit");
        }
        self.bytes = inputs
            .checked_mul(std::mem::size_of::<PackedInputRef>())
            .and_then(|input| {
                sources
                    .checked_mul(std::mem::size_of::<u32>())
                    .and_then(|sources| input.checked_add(sources))
            })
            .and_then(|bytes| self.bytes.checked_add(bytes))
            .filter(|&bytes| bytes <= MAX_RETAINED_MEMBERSHIP_BYTES)
            .ok_or("retained packed edge membership byte limit")?;
        Ok(())
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct SourceSymlink {
    pub(super) path: String,
    pub(super) platform: String,
}

pub(super) struct EdgeAction {
    pub(super) owner: String,
    pub(super) owner_id: usize,
    pub(super) config_id: usize,
    pub(super) role: ConfigurationRole,
    pub(super) family: String,
    // Slots are sorted by exact bin-relative or tagged non-bin names.
    pub(super) outputs: Vec<OutputPath>,
    // None records a consumer for which the typed input projection is unavailable.
    // Boxed slices have no spare capacity in the retained membership bank.
    pub(super) inputs: Option<Box<[PackedInputRef]>>,
    pub(super) source_inputs: Box<[u32]>,
    pub(super) source_symlink: Option<SourceSymlink>,
    pub(super) repeated: usize,
}

pub(super) struct EdgeGraph {
    pub(super) actions: Vec<EdgeAction>,
    pub(super) source_paths: Vec<String>,
    pub(super) source_visits: usize,
}

/// Each caller first resolves the exact source origin in its own graph. This
/// table refuses different origins that project to the same exec path.
#[derive(Default)]
pub(super) struct SourcePaths(HashMap<String, u32>);

impl SourcePaths {
    pub(super) fn insert(&mut self, path: String) -> Result<u32, &'static str> {
        let index = self.0.len();
        if index == MAX_SOURCE_PATHS {
            return Err("declared source path count limit");
        }
        match self.0.entry(path) {
            Entry::Vacant(entry) => {
                let index = index as u32;
                entry.insert(index);
                Ok(index)
            }
            Entry::Occupied(_) => Err("distinct source origins share one exec path"),
        }
    }

    pub(super) fn into_paths(self) -> Vec<String> {
        let mut paths = vec![String::new(); self.0.len()];
        for (path, index) in self.0 {
            paths[index as usize] = path;
        }
        paths
    }
}

impl EdgeAction {
    fn key(&self) -> (&str, ConfigurationRole, &str, &[OutputPath]) {
        (&self.owner, self.role, &self.family, &self.outputs)
    }
}

impl EdgeGraph {
    fn validate(&self) -> Result<(), String> {
        let mut names = 0;
        let mut bytes = 0;
        let mut repeated = 0;
        let mut memberships = MembershipStorage::default();
        if self.actions.is_empty() || self.actions.len() > MAX_ACTIONS {
            return Err("declared edge action count outside its bound".into());
        }
        if self.source_paths.len() > MAX_SOURCE_PATHS || self.source_visits > MAX_INPUT_WORK {
            return Err("declared source paths or visits exceed their bound".into());
        }
        for path in &self.source_paths {
            if path.is_empty() || path.len() > MAX_PATH_BYTES {
                return Err("declared source exec path outside its bound".into());
            }
            bytes += path.len();
        }
        for action in &self.actions {
            if action.owner.is_empty()
                || action.owner.len() > MAX_PATH_BYTES
                || action.family.is_empty()
                || action.family.len() > MAX_FAMILY_BYTES
                || (action.config_id == 0) != (action.role == ConfigurationRole::Unconfigured)
                || action.outputs.windows(2).any(|pair| pair[0] >= pair[1])
                || action.outputs.len() > MAX_OUTPUT_NAMES - names
                || action.repeated > MAX_ACTIONS - repeated
            {
                return Err("invalid declared edge action or output names".into());
            }
            names += action.outputs.len();
            repeated += action.repeated;
            bytes += action.owner.len() + action.family.len();
            for output in &action.outputs {
                let path = output_text(output);
                if path.is_empty() || path.len() > MAX_PATH_BYTES {
                    return Err("declared edge output name outside its bound".into());
                }
                bytes += path.len();
            }
            if let Some(source) = &action.source_symlink {
                if source.path.len() > MAX_PATH_BYTES || source.platform.len() > MAX_PATH_BYTES {
                    return Err("source symlink identity exceeds its byte bound".into());
                }
                bytes += source.path.len() + source.platform.len();
            }
            if bytes > MAX_INVENTORY_BYTES {
                return Err("declared edge names exceed their byte bound".into());
            }
            let sources = &action.source_inputs;
            memberships.admit(
                action.inputs.as_ref().map_or(0, |inputs| inputs.len()),
                sources.len(),
            )?;
            if sources.windows(2).any(|pair| pair[0] >= pair[1])
                || sources
                    .last()
                    .is_some_and(|index| *index as usize >= self.source_paths.len())
            {
                return Err("invalid declared source membership".into());
            }
            if let Some(inputs) = &action.inputs {
                if inputs.windows(2).any(|pair| pair[0] >= pair[1]) {
                    return Err("invalid declared edge membership".into());
                }
                for input in inputs {
                    if let InputRef::Produced { action, output } = input.unpack() {
                        self.actions
                            .get(action)
                            .and_then(|row| row.outputs.get(output))
                            .ok_or("declared edge points outside its producer")?;
                    }
                }
            }
        }
        if self.actions.len() + repeated > MAX_ACTIONS {
            return Err("declared edge occurrences exceed their count bound".into());
        }
        Ok(())
    }

    pub(super) fn has_owner(&self, owner: &str) -> bool {
        self.actions.iter().any(|row| row.owner == owner)
    }

    fn sorted_declaration_indices(&self) -> Vec<usize> {
        let mut order = (0..self.actions.len()).collect::<Vec<_>>();
        order.sort_unstable_by(|&left, &right| {
            self.actions[left].key().cmp(&self.actions[right].key())
        });
        order
    }

    fn declaration_order(&self) -> Result<Vec<usize>, String> {
        let order = self.sorted_declaration_indices();
        if order
            .windows(2)
            .any(|pair| self.actions[pair[0]].key() == self.actions[pair[1]].key())
        {
            return Err("ambiguous configured action declarations".into());
        }
        Ok(order)
    }
}

fn output_text(output: &OutputPath) -> &str {
    match output {
        OutputPath::Bin(path) | OutputPath::Other(path) => path,
    }
}

#[derive(Default)]
struct Pairing {
    forward: BTreeMap<usize, usize>,
    reverse: BTreeMap<usize, usize>,
}

impl Pairing {
    fn bind(&mut self, left: usize, right: usize) -> bool {
        *self.forward.entry(left).or_insert(right) == right
            && *self.reverse.entry(right).or_insert(left) == left
    }
}

fn pair_actions(bazel: &EdgeGraph, slug: &EdgeGraph) -> Result<(Vec<usize>, usize, usize), String> {
    bazel.validate()?;
    slug.validate()?;
    if bazel.actions.len() != slug.actions.len() {
        return Err(format!(
            "declared edge action count differs after explicit sharing: Bazel {}, Slug {}",
            bazel.actions.len(),
            slug.actions.len()
        ));
    }
    let mut counterparts = vec![0; bazel.actions.len()];
    let mut configurations = Pairing::default();
    let mut owners = Pairing::default();
    let mut source_symlinks = 0;
    for (left_index, right_index) in bazel
        .declaration_order()?
        .into_iter()
        .zip(slug.declaration_order()?)
    {
        let left = &bazel.actions[left_index];
        let right = &slug.actions[right_index];
        if left.key() != right.key() {
            return Err(format!(
                "declared edge action differs: Bazel {} {}, Slug {} {}",
                clipped(&left.owner),
                left.family,
                clipped(&right.owner),
                right.family,
            ));
        }
        if !configurations.bind(left.config_id, right.config_id)
            || !owners.bind(left.owner_id, right.owner_id)
        {
            return Err(format!(
                "non-bijective configuration or owner at {}",
                clipped(&left.owner)
            ));
        }
        if right.repeated != 0 {
            return Err("unproven shared Slug declaration".into());
        }
        if left.repeated != 0 {
            if left.family != "Symlink"
                || left.outputs.len() != 1
                || left.source_symlink.is_none()
                || left.source_symlink != right.source_symlink
                || left.inputs.as_deref() != Some(&[])
                || right.inputs.as_deref() != Some(&[])
            {
                return Err(format!(
                    "shared source symlink differs at {}",
                    clipped(&left.owner)
                ));
            }
            source_symlinks += left.repeated;
        }
        counterparts[left_index] = right_index;
    }
    Ok((counterparts, configurations.forward.len(), source_symlinks))
}

fn clipped(text: &str) -> &str {
    let mut end = text.len().min(192);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(super) fn declaration_pair_refusal_report(
    bazel: &EdgeGraph,
    slug: &EdgeGraph,
    cause: &str,
) -> Value {
    let mut report = json!({
        "edges_equal": false,
        "declaration_pair_error": cause,
    });
    if bazel.validate().is_err() || slug.validate().is_err() {
        return report;
    }

    let mut bazel_rows = bazel
        .sorted_declaration_indices()
        .into_iter()
        .map(|index| &bazel.actions[index])
        .peekable();
    let mut slug_rows = slug
        .sorted_declaration_indices()
        .into_iter()
        .map(|index| &slug.actions[index])
        .peekable();
    let mut counts = [0usize; 2];
    let mut first = [None; 2];
    loop {
        let ordering = match (bazel_rows.peek(), slug_rows.peek()) {
            (Some(left), Some(right)) => left.key().cmp(&right.key()),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => break,
        };
        let (side, row) = match ordering {
            Ordering::Equal => {
                bazel_rows.next();
                slug_rows.next();
                continue;
            }
            Ordering::Less => (0, bazel_rows.next()),
            Ordering::Greater => (1, slug_rows.next()),
        };
        counts[side] += 1;
        if first[side].is_none() {
            first[side] = row;
        }
    }

    fn example(row: &EdgeAction) -> Value {
        json!({
            "owner_prefix": clipped(&row.owner),
            "family": &row.family,
            "role": row.role.name(),
            "output_names": row.outputs.len(),
            "first_output": row.outputs.first().map(|output| json!({
                "domain": output.domain(),
                "name_prefix": clipped(output_text(output)),
            })),
        })
    }

    report["declaration_differences"] = json!({
        "basis": "exact declaration keys after explicit sharing",
        "bazel_actions": bazel.actions.len(),
        "slug_actions": slug.actions.len(),
        "missing_in_slug": counts[0],
        "extra_in_slug": counts[1],
        "first_missing_in_slug": first[0].map(example),
        "first_extra_in_slug": first[1].map(example),
    });
    report
}

fn describe_input(graph: &EdgeGraph, input: InputRef) -> Value {
    match input {
        InputRef::Produced { action, output } => {
            let producer = &graph.actions[action];
            json!({
                "producer": clipped(&producer.owner),
                "family": &producer.family,
                "output": clipped(output_text(&producer.outputs[output])),
            })
        }
        InputRef::StableStatus => json!("stable workspace status"),
        InputRef::VolatileStatus => json!("volatile workspace status"),
    }
}

#[derive(Default)]
struct FamilyReport {
    differing_consumers: usize,
    missing_in_slug: usize,
    extra_in_slug: usize,
    unsupported: usize,
    example: Option<Value>,
}

#[derive(Default)]
struct SourceFamilyReport<'a> {
    differing_consumers: usize,
    unsupported: usize,
    missing: SourcePathDifferences<'a>,
    extra: SourcePathDifferences<'a>,
}

#[derive(Default)]
struct SourcePathDifferences<'a> {
    count: usize,
    external_root_repo_bazel: usize,
    example: Option<(&'a str, &'a str)>,
}

impl<'a> SourcePathDifferences<'a> {
    fn record(&mut self, consumer: &'a str, path: &'a str) {
        self.count += 1;
        self.example.get_or_insert((consumer, path));
        // A diagnostic about the spelling only. The exec path may be shared
        // by different possible labels across the two independent graphs.
        if path
            .strip_prefix("external/")
            .and_then(|tail| tail.strip_suffix("/REPO.bazel"))
            .is_some_and(|repo| CanonicalRepoName::new(repo).is_ok())
        {
            self.external_root_repo_bazel += 1;
        }
    }

    fn example(&self) -> Option<Value> {
        self.example
            .map(|(consumer, path)| json!({ "consumer": clipped(consumer), "path": clipped(path) }))
    }
}

fn compare_source_exec_paths(bazel: &EdgeGraph, slug: &EdgeGraph, counterparts: &[usize]) -> Value {
    let (bazel_to_slug, slug_to_bazel) = {
        let slug_paths: HashMap<_, _> = slug
            .source_paths
            .iter()
            .enumerate()
            .map(|(index, path)| (path.as_str(), index as u32))
            .collect();
        let mut slug_to_bazel = vec![None; slug.source_paths.len()];
        let bazel_to_slug = bazel
            .source_paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let right = slug_paths.get(path.as_str()).copied();
                if let Some(right) = right {
                    slug_to_bazel[right as usize] = Some(index as u32);
                }
                right
            })
            .collect::<Vec<_>>();
        (bazel_to_slug, slug_to_bazel)
    };
    let mut families = BTreeMap::<&str, SourceFamilyReport<'_>>::new();
    let mut comparable_consumers = 0;
    let mut bazel_memberships = 0;
    let mut slug_memberships = 0;
    for (left, &index) in bazel.actions.iter().zip(counterparts) {
        let right = &slug.actions[index];
        if left.inputs.is_none() || right.inputs.is_none() {
            families.entry(&left.family).or_default().unsupported += 1;
            continue;
        }
        comparable_consumers += 1;
        bazel_memberships += left.source_inputs.len();
        slug_memberships += right.source_inputs.len();
        let mut missing = left.source_inputs.iter().copied().filter(|&id| {
            bazel_to_slug[id as usize]
                .is_none_or(|matched| right.source_inputs.binary_search(&matched).is_err())
        });
        let mut extra = right.source_inputs.iter().copied().filter(|&id| {
            slug_to_bazel[id as usize]
                .is_none_or(|matched| left.source_inputs.binary_search(&matched).is_err())
        });
        let first_missing = missing.next();
        let first_extra = extra.next();
        if first_missing.is_none() && first_extra.is_none() {
            continue;
        }
        let family = families.entry(&left.family).or_default();
        family.differing_consumers += 1;
        for id in first_missing.into_iter().chain(missing) {
            family
                .missing
                .record(&left.owner, &bazel.source_paths[id as usize]);
        }
        for id in first_extra.into_iter().chain(extra) {
            family
                .extra
                .record(&right.owner, &slug.source_paths[id as usize]);
        }
    }
    let differing_consumers: usize = families
        .values()
        .map(|family| family.differing_consumers)
        .sum();
    let unsupported_consumers = bazel.actions.len() - comparable_consumers;
    let examples: Vec<_> = families
        .iter()
        .take(MAX_EXAMPLES)
        .map(|(family, report)| {
            json!({
                "family": family,
                "differing_consumers": report.differing_consumers,
                "unsupported": report.unsupported,
                "missing_in_slug": report.missing.count,
                "extra_in_slug": report.extra.count,
                "missing_external_root_repo_bazel": report.missing.external_root_repo_bazel,
                "extra_external_root_repo_bazel": report.extra.external_root_repo_bazel,
                "missing_example": report.missing.example(),
                "extra_example": report.extra.example(),
            })
        })
        .collect();
    let missing = families
        .values()
        .map(|family| family.missing.count)
        .sum::<usize>();
    let extra = families
        .values()
        .map(|family| family.extra.count)
        .sum::<usize>();
    let missing_root_repo_bazel = families
        .values()
        .map(|family| family.missing.external_root_repo_bazel)
        .sum::<usize>();
    let extra_root_repo_bazel = families
        .values()
        .map(|family| family.extra.external_root_repo_bazel)
        .sum::<usize>();
    json!({
        "scope": "declared source execution-path membership",
        "comparable_consumers": comparable_consumers,
        "differing_consumers": differing_consumers,
        "unsupported_consumers": unsupported_consumers,
        "bazel_source_paths": bazel.source_paths.len(),
        "slug_source_paths": slug.source_paths.len(),
        "comparable_bazel_memberships": bazel_memberships,
        "comparable_slug_memberships": slug_memberships,
        "bazel_source_id_visits": bazel.source_visits,
        "slug_source_traversal_visits": slug.source_visits,
        "missing_external_root_repo_bazel": missing_root_repo_bazel,
        "extra_external_root_repo_bazel": extra_root_repo_bazel,
        "missing_other_paths": missing - missing_root_repo_bazel,
        "extra_other_paths": extra - extra_root_repo_bazel,
        "edges_equal": unsupported_consumers == 0 && differing_consumers == 0,
        "omitted_families": families.len() - examples.len(),
        "family_examples": examples,
    })
}

fn family_examples(families: &BTreeMap<&str, FamilyReport>) -> Vec<Value> {
    families
        .iter()
        .take(MAX_EXAMPLES)
        .map(|(family, report)| {
            json!({
                "family": family,
                "differing_consumers": report.differing_consumers,
                "missing_in_slug": report.missing_in_slug,
                "extra_in_slug": report.extra_in_slug,
                "unsupported": report.unsupported,
                "example": report.example,
            })
        })
        .collect()
}

pub(super) fn compare_generated_edges(
    bazel: &EdgeGraph,
    slug: &EdgeGraph,
) -> Result<Value, String> {
    compare_generated_edges_and_pair(bazel, slug).map(|(report, _)| report)
}

pub(super) fn compare_generated_edges_and_pair(
    bazel: &EdgeGraph,
    slug: &EdgeGraph,
) -> Result<(Value, Vec<usize>), String> {
    let (counterparts, configurations, shared_bazel_symlinks) = pair_actions(bazel, slug)?;
    let mut families = BTreeMap::<&str, FamilyReport>::new();
    let mut comparable_consumers = 0;
    let mut bazel_memberships = 0;
    let mut slug_memberships = 0;
    let mut translated = Vec::new();
    for (left, &index) in bazel.actions.iter().zip(&counterparts) {
        let right = &slug.actions[index];
        let (Some(left_inputs), Some(right_inputs)) = (&left.inputs, &right.inputs) else {
            families.entry(&left.family).or_default().unsupported += 1;
            continue;
        };
        comparable_consumers += 1;
        bazel_memberships += left_inputs.len();
        slug_memberships += right_inputs.len();
        translated.clear();
        for &input in left_inputs {
            translated.push(match input.unpack() {
                InputRef::Produced { action, output } => InputRef::Produced {
                    action: counterparts[action],
                    output,
                }
                .pack()?,
                _ => input,
            });
        }
        translated.sort_unstable();
        if translated.as_slice() == right_inputs.as_ref() {
            continue;
        }
        let family = families.entry(&left.family).or_default();
        family.differing_consumers += 1;
        let mut missing = translated
            .iter()
            .filter(|input| right_inputs.binary_search(input).is_err());
        let mut extra = right_inputs
            .iter()
            .filter(|input| translated.binary_search(input).is_err());
        let first_missing = missing.next().copied();
        let first_extra = extra.next().copied();
        family.missing_in_slug += usize::from(first_missing.is_some()) + missing.count();
        family.extra_in_slug += usize::from(first_extra.is_some()) + extra.count();
        if family.example.is_none() {
            family.example = Some(json!({
                "consumer": clipped(&left.owner),
                "missing_in_slug": first_missing.map(|input| describe_input(slug, input.unpack())),
                "extra_in_slug": first_extra.map(|input| describe_input(slug, input.unpack())),
            }));
        }
    }
    let differing_consumers: usize = families
        .values()
        .map(|family| family.differing_consumers)
        .sum();
    let unsupported_consumers = bazel.actions.len() - comparable_consumers;
    let examples = family_examples(&families);
    let report = json!({
        "scope": "declared generated artifacts and workspace status",
        "paired_actions": bazel.actions.len(),
        "paired_configurations": configurations,
        "shared_bazel_symlink_occurrences": shared_bazel_symlinks,
        "comparable_consumers": comparable_consumers,
        "differing_consumers": differing_consumers,
        "unsupported_consumers": unsupported_consumers,
        "comparable_bazel_memberships": bazel_memberships,
        "comparable_slug_memberships": slug_memberships,
        "source_exec_paths": compare_source_exec_paths(bazel, slug, &counterparts),
        "edges_equal": unsupported_consumers == 0 && differing_consumers == 0,
        "family_examples": examples,
        "omitted_families": families.len() - examples.len(),
    });
    Ok((report, counterparts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(name: &str, owner_id: usize, config_id: usize) -> EdgeAction {
        EdgeAction {
            owner: format!("@@//pkg:{name}"),
            owner_id,
            config_id,
            role: ConfigurationRole::Target,
            family: "Rustc".to_owned(),
            outputs: vec![OutputPath::Bin("pkg/library.rlib".to_owned())],
            inputs: Some(Box::default()),
            source_inputs: Box::default(),
            source_symlink: None,
            repeated: 0,
        }
    }

    fn packed(inputs: impl IntoIterator<Item = InputRef>) -> Box<[PackedInputRef]> {
        inputs
            .into_iter()
            .map(|input| input.pack().unwrap())
            .collect()
    }

    #[test]
    fn packed_edge_memberships_keep_exact_coordinates_and_byte_bounds() {
        let maximal = InputRef::Produced {
            action: MAX_ACTIONS - 1,
            output: MAX_OUTPUT_NAMES - 1,
        };
        let coordinate = maximal.pack().unwrap();
        assert_eq!(coordinate.unpack(), maximal);
        let stable = InputRef::StableStatus.pack().unwrap();
        let volatile = InputRef::VolatileStatus.pack().unwrap();
        assert!(coordinate < stable && stable < volatile);
        assert_eq!(volatile.unpack(), InputRef::VolatileStatus);
        assert!(
            InputRef::Produced {
                action: MAX_ACTIONS,
                output: 0
            }
            .pack()
            .is_err()
        );
        assert!(
            InputRef::Produced {
                action: 0,
                output: MAX_OUTPUT_NAMES
            }
            .pack()
            .is_err()
        );

        let mut bank = MembershipStorage::default();
        bank.admit(MAX_ACTION_INPUT_MEMBERSHIPS, 0).unwrap();
        bank.admit(0, MAX_ACTION_INPUT_MEMBERSHIPS).unwrap();
        assert_eq!(bank.bytes, MAX_RETAINED_MEMBERSHIP_BYTES);
        assert_eq!(
            bank.admit(0, 1),
            Err("retained packed edge membership byte limit")
        );
        assert_eq!(
            MembershipStorage::default().admit(MAX_ACTION_INPUT_MEMBERSHIPS, 1),
            Err("declared action input membership limit"),
        );
    }

    #[test]
    fn generated_edges_require_exact_paired_producers_and_configuration_bijection() {
        let produced = |action| InputRef::Produced { action, output: 0 };
        let mut bazel = EdgeGraph {
            actions: vec![
                action("first", 7, 11),
                action("second", 8, 12),
                action("consumer", 9, 11),
            ],
            source_paths: Vec::new(),
            source_visits: 0,
        };
        bazel.actions[2].inputs = Some(packed([produced(0), InputRef::StableStatus]));
        let mut slug = EdgeGraph {
            actions: vec![
                action("consumer", 2, 18),
                action("second", 4, 33),
                action("first", 6, 18),
            ],
            source_paths: Vec::new(),
            source_visits: 0,
        };
        slug.actions[0].inputs = Some(packed([produced(2), InputRef::StableStatus]));
        assert_eq!(
            compare_generated_edges(&bazel, &slug).unwrap()["edges_equal"],
            true
        );

        slug.actions[0].inputs = Some(packed([produced(1), InputRef::StableStatus]));
        let report = compare_generated_edges(&bazel, &slug).unwrap();
        assert_eq!(report["differing_consumers"], 1);
        assert_eq!(report["family_examples"][0]["missing_in_slug"], 1);
        assert_eq!(report["family_examples"][0]["extra_in_slug"], 1);

        slug.actions[1].config_id = 18;
        assert!(
            compare_generated_edges(&bazel, &slug)
                .unwrap_err()
                .contains("non-bijective")
        );
    }

    #[test]
    fn declaration_pair_refusal_reports_both_sides_and_preserves_the_cause() {
        let mut missing = action("bazel_only", 3, 2);
        missing.role = ConfigurationRole::Exec;
        let mut extra = action("slug_only", 4, 3);
        extra.family = "Symlink".to_owned();
        let mut bazel = EdgeGraph {
            actions: vec![action("shared", 1, 1), missing],
            source_paths: Vec::new(),
            source_visits: 0,
        };
        let slug = EdgeGraph {
            actions: vec![extra, action("shared", 5, 3)],
            source_paths: Vec::new(),
            source_visits: 0,
        };

        let error = compare_generated_edges(&bazel, &slug).unwrap_err();
        assert!(error.starts_with("declared edge action differs"));
        let report = declaration_pair_refusal_report(&bazel, &slug, &error);
        assert_eq!(report["edges_equal"], false);
        assert_eq!(report["declaration_pair_error"], error.as_str());
        let diff = &report["declaration_differences"];
        assert_eq!(diff["missing_in_slug"], 1);
        assert_eq!(diff["extra_in_slug"], 1);
        assert_eq!(
            diff["first_missing_in_slug"]["owner_prefix"],
            "@@//pkg:bazel_only"
        );
        assert_eq!(diff["first_missing_in_slug"]["role"], "exec");
        assert_eq!(
            diff["first_extra_in_slug"]["owner_prefix"],
            "@@//pkg:slug_only"
        );
        assert_eq!(diff["first_extra_in_slug"]["family"], "Symlink");

        bazel.actions.insert(0, action("z", 6, 1));
        let error = compare_generated_edges(&bazel, &slug).unwrap_err();
        assert!(error.starts_with("declared edge action count differs"));
        let report = declaration_pair_refusal_report(&bazel, &slug, &error);
        assert_eq!(report["declaration_pair_error"], error.as_str());
        let diff = &report["declaration_differences"];
        assert_eq!(diff["missing_in_slug"], 2);
        assert_eq!(diff["extra_in_slug"], 1);
        assert_eq!(
            diff["first_missing_in_slug"]["owner_prefix"],
            "@@//pkg:bazel_only"
        );
    }

    #[test]
    fn source_exec_paths_pair_independent_ids_and_report_distinct_memberships() {
        let target = "pkg/main.rs";
        let external = "external/dep+/src/lib.rs";
        let mut bazel = EdgeGraph {
            actions: vec![action("consumer", 1, 1), action("other", 2, 1)],
            source_paths: vec![target.to_owned(), external.to_owned()],
            source_visits: 3,
        };
        bazel.actions[0].source_inputs = Box::new([0, 1]);
        bazel.actions[1].source_inputs = Box::new([0]);
        bazel.actions[0].inputs = Some(packed([InputRef::StableStatus]));
        let mut slug = EdgeGraph {
            actions: vec![action("other", 8, 9), action("consumer", 7, 9)],
            source_paths: vec![external.to_owned(), target.to_owned()],
            source_visits: 6,
        };
        slug.actions[0].source_inputs = Box::new([1]);
        slug.actions[1].source_inputs = Box::new([0, 1]);
        slug.actions[1].inputs = Some(packed([InputRef::StableStatus]));

        let report = compare_generated_edges(&bazel, &slug).unwrap();
        let sources = &report["source_exec_paths"];
        assert_eq!(sources["edges_equal"], true);
        assert_eq!(sources["comparable_bazel_memberships"], 3);
        assert_eq!(sources["comparable_slug_memberships"], 3);
        assert_eq!(sources["slug_source_traversal_visits"], 6);

        let missing_boundary = "external/dep+/REPO.bazel";
        let extra_nested = "external/another+/nested/REPO.bazel";
        bazel.source_paths[1] = missing_boundary.to_owned();
        slug.source_paths[0] = extra_nested.to_owned();
        slug.source_paths
            .push("external/another+/REPO.bazel".to_owned());
        slug.actions[1].source_inputs = Box::new([1]);
        slug.actions[0].source_inputs = Box::new([0, 1, 2]);
        let report = compare_generated_edges(&bazel, &slug).unwrap();
        assert_eq!(report["edges_equal"], true);
        assert_eq!(report["comparable_slug_memberships"], 1);
        let sources = &report["source_exec_paths"];
        assert_eq!(sources["edges_equal"], false);
        assert_eq!(sources["differing_consumers"], 2);
        assert_eq!(sources["missing_external_root_repo_bazel"], 1);
        assert_eq!(sources["extra_external_root_repo_bazel"], 1);
        assert_eq!(sources["missing_other_paths"], 0);
        assert_eq!(sources["extra_other_paths"], 1);
        let family = &sources["family_examples"][0];
        assert_eq!(family["missing_in_slug"], 1);
        assert_eq!(family["extra_in_slug"], 2);
        assert_eq!(
            family["missing_example"],
            json!({
                "consumer": "@@//pkg:consumer",
                "path": missing_boundary,
            })
        );
        assert_eq!(
            family["extra_example"],
            json!({
                "consumer": "@@//pkg:other",
                "path": extra_nested,
            })
        );
    }

    #[test]
    fn repeated_bazel_source_symlink_requires_matching_source_and_platform() {
        let symlink = || {
            let mut row = action("toolchain", 1, 1);
            row.family = "Symlink".to_owned();
            row.source_symlink = Some(SourceSymlink {
                path: "external/toolchain/lib/libstd.so".to_owned(),
                platform: "@@platforms//host:host".to_owned(),
            });
            row.source_inputs = Box::new([0]);
            row
        };
        let mut bazel = EdgeGraph {
            actions: vec![symlink()],
            source_paths: vec!["external/toolchain/lib/libstd.so".to_owned()],
            source_visits: 1,
        };
        bazel.actions[0].repeated = 1;
        let mut slug = EdgeGraph {
            actions: vec![symlink()],
            source_paths: vec!["external/toolchain/lib/libstd.so".to_owned()],
            source_visits: 1,
        };
        let report = compare_generated_edges(&bazel, &slug).unwrap();
        assert_eq!(report["shared_bazel_symlink_occurrences"], 1);
        assert_eq!(report["edges_equal"], true);
        assert_eq!(report["source_exec_paths"]["edges_equal"], true);

        slug.actions[0]
            .source_symlink
            .as_mut()
            .unwrap()
            .path
            .push_str(".other");
        assert!(
            compare_generated_edges(&bazel, &slug)
                .unwrap_err()
                .contains("shared source symlink differs")
        );
    }
}
