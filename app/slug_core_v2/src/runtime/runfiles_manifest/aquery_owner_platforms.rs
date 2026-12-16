//! Compare the action owners' platform labels. The pinned Bazel JSON emits
//! ActionOwner.getExecutionPlatform and does not expose intrinsic scheduling.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;
use serde_json::json;
use slug_analysis_v2::ConfiguredAction;
use slug_build_api_v2::ActionKind;
use slug_identity_v2::CanonicalLabel;

use super::super::bazel::bazel_owner_label;
use super::super::same_label;
use super::MAX_ACTIONS;
use super::MAX_PATH_BYTES;

#[derive(Default)]
pub(super) struct Platforms(Option<Rows>);

enum Rows {
    Bazel(Vec<BazelPlatform>),
    Slug(Vec<SlugPlatform>),
}

#[derive(Clone)]
enum BazelPlatform {
    Missing,
    Invalid,
    Label(Arc<CanonicalLabel>),
}

struct SlugPlatform {
    label: Option<CanonicalLabel>,
    class: ActionClass,
}

#[derive(Clone, Copy)]
#[repr(usize)]
enum ActionClass {
    Command,
    RunfilesMetadata,
    Other,
}

fn parse_platform(raw: &str) -> Option<CanonicalLabel> {
    // Label.toString emits a bare main repository and an explicit target.
    let (_, target) = raw.split_once(':')?;
    if raw.starts_with("@@//") {
        return None;
    }
    let label = CanonicalLabel::parse(&bazel_owner_label(raw)).ok()?;
    let package = label.package().package().as_str();
    // The shared parser allows additional package components and normalizes
    // target suffixes that the pinned serializer cannot emit here.
    if label.target().as_str() != target
        || package
            .bytes()
            .any(|byte| !(byte.is_ascii_graphic() || byte == b' ') || byte == b'\\')
        || (!package.is_empty()
            && package
                .split('/')
                .any(|part| part.bytes().all(|byte| byte == b'.')))
    {
        return None;
    }
    Some(label)
}

impl Platforms {
    pub(super) fn bazel(actions: &[&Value]) -> Self {
        if actions.len() > MAX_ACTIONS {
            return Self::default();
        }
        // The enclosing raw graph bounds total source bytes. Store a single
        // owned canonical label per distinct spelling in its folded rows.
        let mut labels = HashMap::new();
        let rows = actions
            .iter()
            .map(|action| match action.get("executionPlatform") {
                None => BazelPlatform::Missing,
                Some(Value::String(raw)) if raw.is_empty() => BazelPlatform::Missing,
                Some(Value::String(raw)) if raw.len() <= MAX_PATH_BYTES => labels
                    .entry(raw.as_str())
                    .or_insert_with(|| {
                        parse_platform(raw)
                            .map(|label| BazelPlatform::Label(Arc::new(label)))
                            .unwrap_or(BazelPlatform::Invalid)
                    })
                    .clone(),
                Some(_) => BazelPlatform::Invalid,
            })
            .collect();
        Self(Some(Rows::Bazel(rows)))
    }

    pub(super) fn slug<'a>(actions: impl Iterator<Item = &'a ConfiguredAction>) -> Self {
        let rows: Vec<_> = actions
            .take(MAX_ACTIONS + 1)
            .map(|action| {
                let class = match action.kind() {
                    ActionKind::Spawn
                    | ActionKind::CppCompile
                    | ActionKind::Run
                    | ActionKind::RunShell { .. } => ActionClass::Command,
                    // This is the declared metadata role. Slug may realize
                    // it locally or through its installed support worker.
                    ActionKind::RunfilesTree => ActionClass::RunfilesMetadata,
                    _ => ActionClass::Other,
                };
                let label = action
                    .context()
                    .execution_platform()
                    .map(|key| key.label().clone());
                SlugPlatform { label, class }
            })
            .collect();
        if rows.len() > MAX_ACTIONS {
            return Self::default();
        }
        Self(Some(Rows::Slug(rows)))
    }

    pub(super) fn compare(&self, slug: &Self, counterparts: &[usize]) -> Value {
        let (Some(Rows::Bazel(bazel)), Some(Rows::Slug(slug))) = (&self.0, &slug.0) else {
            return json!({"matched": false, "error": "owner platform evidence unavailable"});
        };
        if counterparts.is_empty()
            || bazel.len() != counterparts.len()
            || slug.len() != counterparts.len()
        {
            return json!({"matched": false, "error": "owner platform evidence lacks action coverage"});
        }
        let mut classes = [0; 3];
        let mut exact = 0;
        let mut first_refusal = None;
        for (bazel_action, (left, &slug_action)) in bazel.iter().zip(counterparts).enumerate() {
            let Some(right) = slug.get(slug_action) else {
                return json!({"matched": false, "error": "invalid owner platform action coordinate"});
            };
            classes[right.class as usize] += 1;
            match compare_label(left, right.label.as_ref()) {
                Ok(()) => exact += 1,
                Err(reason) if first_refusal.is_none() => {
                    first_refusal = Some(
                        json!({"bazel_action": bazel_action, "slug_action": slug_action,
                                               "reason": reason}),
                    );
                }
                Err(_) => (),
            }
        }
        json!({
            "matched": exact == bazel.len(),
            "paired_actions": bazel.len(),
            "command_actions": classes[0],
            "runfiles_metadata_actions": classes[1],
            "other_actions": classes[2],
            "exact_owner_labels": exact,
            "refusals": bazel.len() - exact,
            "first_refusal": first_refusal,
        })
    }
}

fn compare_label(bazel: &BazelPlatform, slug: Option<&CanonicalLabel>) -> Result<(), &'static str> {
    match (bazel, slug) {
        (BazelPlatform::Missing, _) => Err("missing Bazel owner execution platform"),
        (BazelPlatform::Invalid, _) => Err("invalid Bazel owner execution platform"),
        (BazelPlatform::Label(_), None) => Err("missing Slug owner execution platform"),
        (BazelPlatform::Label(raw), Some(platform)) if same_label(raw, platform) => Ok(()),
        (BazelPlatform::Label(_), Some(_)) => Err("owner execution platforms differ"),
    }
}

#[test]
fn pinned_bazel_platform_rows_enforce_serialized_label_classes() {
    let exact_limit = format!("//:{}", "x".repeat(MAX_PATH_BYTES - 3));
    let too_long = format!("{exact_limit}x");
    let rows = [
        json!({"executionPlatform": "//platforms:host"}),
        json!({"executionPlatform": "@@platforms+//:host"}),
        json!({"executionPlatform": exact_limit}),
        json!({}),
        json!({"executionPlatform": ""}),
        json!({"executionPlatform": null}),
        json!({"executionPlatform": 1}),
        json!({"executionPlatform": "@platforms//:host"}),
        json!({"executionPlatform": "@@//platforms:host"}),
        json!({"executionPlatform": "//platforms"}),
        json!({"executionPlatform": "//...:host"}),
        json!({"executionPlatform": "//a/b\\c:host"}),
        json!({"executionPlatform": "//pkg:host/."}),
        json!({"executionPlatform": too_long}),
    ];
    let raw: Vec<_> = rows.iter().collect();
    let Platforms(Some(Rows::Bazel(captured))) = Platforms::bazel(&raw) else {
        panic!("expected bounded Bazel rows");
    };
    assert!(
        captured[..3]
            .iter()
            .all(|row| matches!(row, BazelPlatform::Label(_)))
    );
    assert!(
        captured[3..5]
            .iter()
            .all(|row| matches!(row, BazelPlatform::Missing))
    );
    assert!(
        captured[5..]
            .iter()
            .all(|row| matches!(row, BazelPlatform::Invalid))
    );
}

#[test]
fn owner_platform_verdict_uses_paired_ordinals_and_refuses_missing_metadata_label() {
    let first = json!({"executionPlatform": "//platforms:host"});
    let second = json!({"executionPlatform": "@@platforms+//:host"});
    let bazel = Platforms::bazel(&[&first, &second]);
    let rows = vec![
        SlugPlatform {
            label: CanonicalLabel::parse("@@platforms+//:host").ok(),
            class: ActionClass::RunfilesMetadata,
        },
        SlugPlatform {
            label: CanonicalLabel::parse("@@//platforms:host").ok(),
            class: ActionClass::Command,
        },
    ];
    let slug = Platforms(Some(Rows::Slug(rows)));
    let exact = bazel.compare(&slug, &[1, 0]);
    assert_eq!(exact["matched"], true);
    assert_eq!(exact["exact_owner_labels"], 2);
    assert_eq!(exact["command_actions"], 1);
    assert_eq!(exact["runfiles_metadata_actions"], 1);
    assert_eq!(bazel.compare(&slug, &[0, 1])["refusals"], 2);
    assert_eq!(
        Platforms::bazel(&[&first]).compare(&slug, &[1, 0])["matched"],
        false
    );

    let Platforms(Some(Rows::Slug(mut rows))) = slug else {
        unreachable!();
    };
    rows[0].label = None;
    let incomplete = bazel.compare(&Platforms(Some(Rows::Slug(rows))), &[1, 0]);
    assert_eq!(incomplete["matched"], false);
    assert_eq!(incomplete["exact_owner_labels"], 1);
    assert_eq!(
        incomplete["first_refusal"],
        json!({
            "bazel_action": 1, "slug_action": 0, "reason": "missing Slug owner execution platform",
        })
    );
}

#[test]
fn raw_platform_refusal_leaves_exact_topology_available() {
    use super::super::bazel::collect_bazel_edges_with_configurations;
    use super::ConfigurationTokens;
    use super::compare_generated_edges_with_configurations;

    let graph = json!({
        "actions": [{
            "targetId": 1, "configurationId": 1, "mnemonic": "RunfilesTree",
            "outputIds": [1], "primaryOutputId": 1, "executionPlatform": null
        }],
        "targets": [{"id": 1, "label": "//:runfiles"}],
        "configuration": [{"id": 1, "checksum": "11".repeat(32)}],
        "artifacts": [{"id": 1, "pathFragmentId": 4}],
        "pathFragments": [
            {"id": 1, "label": "bazel-out"},
            {"id": 2, "label": "opt", "parentId": 1},
            {"id": 3, "label": "bin", "parentId": 2},
            {"id": 4, "label": "output", "parentId": 3}
        ]
    });
    let mut bazel = ConfigurationTokens::default();
    let graph = collect_bazel_edges_with_configurations(
        &serde_json::to_vec(&graph).unwrap(),
        Some(&mut bazel),
    )
    .unwrap();
    let mut slug = ConfigurationTokens::default();
    slug.record(1, [0x22; 32]).unwrap();
    slug.platforms = Platforms(Some(Rows::Slug(vec![SlugPlatform {
        label: None,
        class: ActionClass::RunfilesMetadata,
    }])));
    let (report, counterparts) =
        compare_generated_edges_with_configurations(&graph, &graph, &bazel, &slug).unwrap();
    assert_eq!(counterparts, [0]);
    assert_eq!(report["edges_equal"], true);
    assert_eq!(report["source_exec_paths"]["edges_equal"], true);
    assert!(report["configuration_pairs"].is_array());
    assert_eq!(report["owner_execution_platforms"]["matched"], false);
    assert_eq!(
        report["owner_execution_platforms"]["first_refusal"]["reason"],
        "invalid Bazel owner execution platform"
    );
}
