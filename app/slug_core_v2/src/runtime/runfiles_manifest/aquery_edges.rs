//! Declared generated inputs, compared through independently resolved producers.

use std::collections::BTreeMap;

use serde_json::Value;
use serde_json::json;

use super::inventory::ConfigurationRole;
use super::inventory::MAX_ACTIONS;
use super::inventory::MAX_FAMILY_BYTES;
use super::inventory::MAX_INVENTORY_BYTES;
use super::inventory::MAX_OUTPUT_NAMES;
use super::inventory::MAX_PATH_BYTES;
use super::inventory::OutputPath;

pub(super) const MAX_EDGE_MEMBERSHIPS: usize = 262_144;
pub(super) const MAX_INPUT_WORK: usize = 2_000_000;
const MAX_EXAMPLES: usize = 8;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum InputRef {
    Produced { action: usize, output: usize },
    StableStatus,
    VolatileStatus,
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
    pub(super) inputs: Option<Vec<InputRef>>,
    pub(super) source_symlink: Option<SourceSymlink>,
    pub(super) repeated: usize,
}

pub(super) struct EdgeGraph {
    pub(super) actions: Vec<EdgeAction>,
    pub(super) source_memberships: usize,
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
        let mut edges = 0;
        if self.actions.is_empty() || self.actions.len() > MAX_ACTIONS {
            return Err("declared edge action count outside its bound".into());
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
            if let Some(inputs) = &action.inputs {
                if inputs.len() > MAX_EDGE_MEMBERSHIPS - edges
                    || inputs.windows(2).any(|pair| pair[0] >= pair[1])
                {
                    return Err("invalid declared edge membership".into());
                }
                edges += inputs.len();
                for input in inputs {
                    if let InputRef::Produced { action, output } = *input {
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

    fn declaration_order(&self) -> Result<Vec<usize>, String> {
        let mut order = (0..self.actions.len()).collect::<Vec<_>>();
        order.sort_unstable_by(|&left, &right| {
            self.actions[left].key().cmp(&self.actions[right].key())
        });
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

pub(super) fn compare_generated_edges(
    bazel: &EdgeGraph,
    slug: &EdgeGraph,
) -> Result<Value, String> {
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
        translated.extend(left_inputs.iter().map(|input| match *input {
            InputRef::Produced { action, output } => InputRef::Produced {
                action: counterparts[action],
                output,
            },
            status => status,
        }));
        translated.sort_unstable();
        if translated == *right_inputs {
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
                "missing_in_slug": first_missing.map(|input| describe_input(slug, input)),
                "extra_in_slug": first_extra.map(|input| describe_input(slug, input)),
            }));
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
                "missing_in_slug": report.missing_in_slug,
                "extra_in_slug": report.extra_in_slug,
                "unsupported": report.unsupported,
                "example": report.example,
            })
        })
        .collect();
    Ok(json!({
        "scope": "declared generated artifacts and workspace status",
        "paired_actions": bazel.actions.len(),
        "paired_configurations": configurations,
        "shared_bazel_symlink_occurrences": shared_bazel_symlinks,
        "comparable_consumers": comparable_consumers,
        "differing_consumers": differing_consumers,
        "unsupported_consumers": unsupported_consumers,
        "comparable_bazel_memberships": bazel_memberships,
        "comparable_slug_memberships": slug_memberships,
        "unprojected_bazel_source_visits": bazel.source_memberships,
        "unprojected_slug_source_visits": slug.source_memberships,
        "edges_equal": unsupported_consumers == 0 && differing_consumers == 0,
        "family_examples": examples,
        "omitted_families": families.len() - examples.len(),
    }))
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
            inputs: Some(Vec::new()),
            source_symlink: None,
            repeated: 0,
        }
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
            source_memberships: 4,
        };
        bazel.actions[2].inputs = Some(vec![produced(0), InputRef::StableStatus]);
        let mut slug = EdgeGraph {
            actions: vec![
                action("consumer", 2, 18),
                action("second", 4, 33),
                action("first", 6, 18),
            ],
            source_memberships: 8,
        };
        slug.actions[0].inputs = Some(vec![produced(2), InputRef::StableStatus]);
        assert_eq!(
            compare_generated_edges(&bazel, &slug).unwrap()["edges_equal"],
            true
        );

        slug.actions[0].inputs = Some(vec![produced(1), InputRef::StableStatus]);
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
    fn repeated_bazel_source_symlink_requires_matching_source_and_platform() {
        let symlink = || {
            let mut row = action("toolchain", 1, 1);
            row.family = "Symlink".to_owned();
            row.source_symlink = Some(SourceSymlink {
                path: "external/toolchain/lib/libstd.so".to_owned(),
                platform: "@@platforms//host:host".to_owned(),
            });
            row
        };
        let mut bazel = EdgeGraph {
            actions: vec![symlink()],
            source_memberships: 1,
        };
        bazel.actions[0].repeated = 1;
        let mut slug = EdgeGraph {
            actions: vec![symlink()],
            source_memberships: 1,
        };
        let report = compare_generated_edges(&bazel, &slug).unwrap();
        assert_eq!(report["shared_bazel_symlink_occurrences"], 1);
        assert_eq!(report["edges_equal"], true);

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
