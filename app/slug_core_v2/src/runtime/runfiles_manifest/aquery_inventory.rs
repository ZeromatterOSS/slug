//! Bounded comparison of declared action shapes at the terminal.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use serde_json::Value;
use serde_json::json;

pub(super) const MAX_ACTIONS: usize = 8192;
pub(super) const MAX_OUTPUT_NAMES: usize = 32768;
pub(super) const MAX_PATH_BYTES: usize = 4096;
pub(super) const MAX_INVENTORY_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_FAMILY_BYTES: usize = 128;
const MAX_REPORT_FAMILIES: usize = 8;
const MAX_EXAMPLE_TEXT_BYTES: usize = 96;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum ConfigurationRole {
    Target,
    Exec,
    Unconfigured,
    HostLike,
}

impl ConfigurationRole {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::Exec => "exec",
            Self::Unconfigured => "unconfigured",
            Self::HostLike => "host-like",
        }
    }
}

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum OutputPath {
    Bin(String),
    Other(String),
}

impl OutputPath {
    fn text(&self) -> &String {
        match self {
            Self::Bin(path) | Self::Other(path) => path,
        }
    }

    pub(super) fn domain(&self) -> &'static str {
        match self {
            Self::Bin(_) => "bin",
            Self::Other(_) => "other",
        }
    }
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct Declaration {
    owner: String,
    family: String,
    role: ConfigurationRole,
    outputs: Box<[OutputPath]>,
}

#[derive(Default)]
pub(super) struct DeclarationInventory {
    buckets: BTreeMap<Declaration, usize>,
    actions: usize,
    output_names: usize,
    string_bytes: usize,
}

impl DeclarationInventory {
    pub(super) fn has_owner(&self, owner: &str) -> bool {
        self.buckets
            .keys()
            .any(|declaration| declaration.owner == owner)
    }

    pub(super) fn record(
        &mut self,
        owner: String,
        family: String,
        role: ConfigurationRole,
        mut outputs: Vec<OutputPath>,
    ) -> Result<(), String> {
        if self.actions == MAX_ACTIONS {
            return Err("action declaration inventory action limit".into());
        }
        let names = self
            .output_names
            .checked_add(outputs.len())
            .filter(|names| *names <= MAX_OUTPUT_NAMES)
            .ok_or("action declaration inventory output count limit")?;
        if owner.is_empty()
            || owner.len() > MAX_PATH_BYTES
            || family.is_empty()
            || family.len() > MAX_FAMILY_BYTES
            || outputs.iter().any(|output| {
                let path = output.text();
                path.is_empty() || path.len() > MAX_PATH_BYTES
            })
        {
            return Err("action declaration inventory name limit".into());
        }
        let bytes = std::iter::once(owner.capacity())
            .chain(std::iter::once(family.capacity()))
            .chain(outputs.iter().map(|output| output.text().capacity()))
            .try_fold(0usize, usize::checked_add)
            .filter(|bytes| *bytes <= MAX_INVENTORY_BYTES)
            .ok_or("action declaration inventory string storage limit")?;

        outputs.sort_unstable();
        match self.buckets.entry(Declaration {
            owner,
            family,
            role,
            outputs: outputs.into_boxed_slice(),
        }) {
            Entry::Occupied(mut existing) => *existing.get_mut() += 1,
            Entry::Vacant(entry) => {
                let retained = self
                    .string_bytes
                    .checked_add(bytes)
                    .filter(|bytes| *bytes <= MAX_INVENTORY_BYTES)
                    .ok_or("action declaration inventory string storage limit")?;
                entry.insert(1);
                self.string_bytes = retained;
            }
        }
        self.actions += 1;
        self.output_names = names;
        Ok(())
    }
}

#[derive(Default)]
struct Missing<'a> {
    count: usize,
    example: Option<&'a Declaration>,
}

impl<'a> Missing<'a> {
    fn add(&mut self, count: usize, declaration: &'a Declaration) {
        self.count += count;
        self.example.get_or_insert(declaration);
    }
}

#[derive(Default)]
struct FamilyMissing<'a> {
    bazel: Missing<'a>,
    slug: Missing<'a>,
}

fn clipped(text: &str) -> &str {
    let mut end = text.len().min(MAX_EXAMPLE_TEXT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn example(declaration: &Declaration) -> Value {
    let output = declaration
        .outputs
        .first()
        .map(|output| json!({"domain": output.domain(), "name_prefix": clipped(output.text())}));
    json!({
        "owner_prefix": clipped(&declaration.owner),
        "role": declaration.role.name(),
        "output_names": declaration.outputs.len(),
        "first_output": output,
    })
}

pub(super) fn compare_declarations(
    bazel: &DeclarationInventory,
    slug: &DeclarationInventory,
) -> Value {
    let mut unique_candidates = 0;
    let mut ambiguous_buckets = 0;
    let mut ambiguous_overlap = 0;
    let mut families: BTreeMap<&str, FamilyMissing<'_>> = BTreeMap::new();
    for (declaration, &left) in &bazel.buckets {
        let right = slug.buckets.get(declaration).copied().unwrap_or(0);
        if left == 1 && right == 1 {
            unique_candidates += 1;
        } else if right != 0 {
            ambiguous_buckets += 1;
            ambiguous_overlap += left.min(right);
        }
        match left.cmp(&right) {
            std::cmp::Ordering::Greater => families
                .entry(&declaration.family)
                .or_default()
                .bazel
                .add(left - right, declaration),
            std::cmp::Ordering::Less => families
                .entry(&declaration.family)
                .or_default()
                .slug
                .add(right - left, declaration),
            std::cmp::Ordering::Equal => {}
        }
    }
    for (declaration, &right) in &slug.buckets {
        if !bazel.buckets.contains_key(declaration) {
            families
                .entry(&declaration.family)
                .or_default()
                .slug
                .add(right, declaration);
        }
    }

    // At most eight 128-byte family names and four 96-byte excerpts per
    // family keep serialized JSON below 32 KiB even with escaping.
    let unmatched_families: Vec<_> = families
        .iter()
        .take(MAX_REPORT_FAMILIES)
        .map(|(family, missing)| {
            json!({
                "family": family,
                "unmatched_bazel": missing.bazel.count,
                "unmatched_slug": missing.slug.count,
                "bazel_example": missing.bazel.example.map(example),
                "slug_example": missing.slug.example.map(example),
            })
        })
        .collect();
    let shared = unique_candidates + ambiguous_overlap;
    json!({
        "scope": "declarations-only",
        "bazel_actions": bazel.actions,
        "slug_actions": slug.actions,
        "unique_candidates": unique_candidates,
        "ambiguous_buckets": ambiguous_buckets,
        "ambiguous_overlap": ambiguous_overlap,
        "unmatched_bazel": bazel.actions - shared,
        "unmatched_slug": slug.actions - shared,
        "omitted_unmatched_families": families.len() - unmatched_families.len(),
        "unmatched_families": unmatched_families,
    })
}

#[cfg(test)]
mod tests {
    use super::ConfigurationRole::*;
    use super::OutputPath::*;
    use super::*;

    #[test]
    fn declaration_inventory_preserves_identity_multiplicity_and_report_bounds() {
        let mut bazel = DeclarationInventory::default();
        let mut slug = DeclarationInventory::default();
        let owner = "//pkg:rule";
        let ordinary = |name: &str| Bin(name.into());
        let add = |inventory: &mut DeclarationInventory, family, role, outputs| {
            inventory
                .record(owner.into(), family, role, outputs)
                .unwrap();
        };
        add(
            &mut bazel,
            "AOrder".into(),
            Target,
            vec![ordinary("a"), ordinary("b"), ordinary("a")],
        );
        add(
            &mut slug,
            "AOrder".into(),
            Target,
            vec![ordinary("b"), ordinary("a"), ordinary("a")],
        );
        add(
            &mut slug,
            "AOrder".into(),
            Target,
            vec![ordinary("a"), ordinary("b")],
        );
        for _ in 0..3 {
            add(&mut bazel, "BAmbiguous".into(), Exec, vec![]);
        }
        for _ in 0..2 {
            add(&mut slug, "BAmbiguous".into(), Exec, vec![]);
        }
        add(&mut bazel, "CRole".into(), Target, vec![ordinary("a")]);
        add(&mut slug, "CRole".into(), Exec, vec![ordinary("a")]);
        add(&mut bazel, "DDomain".into(), Target, vec![ordinary("a")]);
        add(&mut slug, "DDomain".into(), Target, vec![Other("a".into())]);
        add(&mut bazel, "EOwner".into(), Target, vec![ordinary("a")]);
        slug.record(
            "//pkg:other".into(),
            "EOwner".into(),
            Target,
            vec![ordinary("a")],
        )
        .unwrap();
        for i in 0..MAX_REPORT_FAMILIES {
            add(
                &mut bazel,
                format!("Z{i}"),
                HostLike,
                vec![ordinary(&"é".repeat(100))],
            );
        }

        let report = compare_declarations(&bazel, &slug);
        assert!(bazel.has_owner(owner));
        assert!(!bazel.has_owner("//pkg:other"));
        assert_eq!(report["unique_candidates"], 1);
        assert_eq!(report["ambiguous_buckets"], 1);
        assert_eq!(report["ambiguous_overlap"], 2);
        assert_eq!(report["unmatched_bazel"], 4 + MAX_REPORT_FAMILIES);
        assert_eq!(report["unmatched_slug"], 4);
        assert_eq!(report["omitted_unmatched_families"], 5);
        let families = report["unmatched_families"].as_array().unwrap();
        assert_eq!(families.len(), MAX_REPORT_FAMILIES);
        assert_eq!(families[0]["unmatched_slug"], 1);
        assert_eq!(families[1]["unmatched_bazel"], 1);
        assert_eq!(families[2]["slug_example"]["role"], "exec");
        assert_eq!(
            families[3]["slug_example"]["first_output"]["domain"],
            "other"
        );
        assert_eq!(families[4]["slug_example"]["owner_prefix"], "//pkg:other");
        let clipped = families[5]["bazel_example"]["first_output"]["name_prefix"]
            .as_str()
            .unwrap();
        assert_eq!(clipped, "é".repeat(MAX_EXAMPLE_TEXT_BYTES / 2));
        assert!(serde_json::to_vec(&report).unwrap().len() < 32 * 1024);
    }
}
