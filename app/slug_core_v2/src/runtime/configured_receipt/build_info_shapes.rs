//! Bounded inspection of immediate BuildInfo inputs for receipt design.
use std::fmt::Write as _;

use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::published_value::PublishedNode;

const MAX_SAMPLE_ROOTS: usize = 128;
const MAX_COMPILE_DATA_SLOTS: usize = 4096;
pub(super) const PROVIDERS_SOURCE: &str = "@@rules_rust+//rust/private:providers.bzl";
const OTHER_VARIANT_FIELDS: [&str; 4] = ["cc_info", "crate_group_info", "crate_info", "dep_info"];
pub(super) const BUILD_INFO_FIELDS: [&str; 7] = [
    "compile_data",
    "dep_env",
    "flags",
    "link_search_paths",
    "linker_flags",
    "out_dir",
    "rustc_env",
];

#[derive(Debug, Default)]
pub(super) struct BuildInfoShapes {
    singletons: usize,
    sampled: usize,
    build_info_only: usize,
    compile_data_roots: usize,
    max_slots: usize,
    inspected_slots: usize,
    truncated_roots: usize,
    sealed_children: usize,
    native_children: usize,
    unknown_children: usize,
}

fn exact_provider<'a>(
    value: &'a AnalysisValue,
    name: &str,
    fields: usize,
) -> Option<&'a ProviderOccurrence> {
    let AnalysisValueKind::Provider(provider) = value.kind() else {
        return None;
    };
    let id = provider.identity().user_id()?;
    let PublishedNode::Provider(row) = provider.original_origin()?.node() else {
        return None;
    };
    (id.source_label() == PROVIDERS_SOURCE
        && id.exported_name() == name
        && row.has_schema
        && row.files_to_run.is_none()
        && provider.fields().len() == fields)
        .then_some(provider)
}

fn build_info_compile_data(value: &AnalysisValue) -> Option<&AnalysisValue> {
    let variant = exact_provider(value, "DepVariantInfo", 5)?;
    if !OTHER_VARIANT_FIELDS.into_iter().all(|name| {
        matches!(
            variant.field(name).map(AnalysisValue::kind),
            Some(AnalysisValueKind::None)
        )
    }) {
        return None;
    }
    let build = exact_provider(
        variant.field("build_info")?,
        "BuildInfo",
        BUILD_INFO_FIELDS.len(),
    )?;
    BUILD_INFO_FIELDS
        .into_iter()
        .all(|name| build.field(name).is_some())
        .then(|| build.field("compile_data"))
        .flatten()
}

fn file_depset(kind: AnalysisValueType) -> bool {
    matches!(kind, AnalysisValueType::Artifact | AnalysisValueType::Empty)
}

impl BuildInfoShapes {
    pub(super) fn record(&mut self, field: &AnalysisValue) {
        let (Some(origin), AnalysisValueKind::Depset(projected)) =
            (field.original_origin(), field.kind())
        else {
            return;
        };
        let PublishedNode::Depset(sealed) = origin.node() else {
            return;
        };
        if sealed.element_type != AnalysisValueType::Struct {
            return;
        }
        let Ok(inputs) = origin.arena().depset_inputs(sealed) else {
            return;
        };
        let Some(input) = inputs
            .get(0)
            .filter(|edge| inputs.len() == 1 && !edge.is_transitive())
        else {
            return;
        };
        self.singletons += 1;
        if self.sampled == MAX_SAMPLE_ROOTS {
            return;
        }
        self.sampled += 1;
        let (Some(value), Ok(sealed_leaf)) = (
            projected.singleton_value(),
            origin.arena().resolve(input.edge()),
        ) else {
            return;
        };
        if !matches!(value.kind(), AnalysisValueKind::Provider(provider)
            if provider.original_origin().is_some_and(|actual| actual.same_original(&sealed_leaf)))
        {
            return;
        }
        let Some(compile_data) = build_info_compile_data(value) else {
            return;
        };
        self.build_info_only += 1;
        let Some(original) = compile_data.original_origin() else {
            return;
        };
        match original.node() {
            PublishedNode::Depset(sealed) if file_depset(sealed.element_type) => {
                let Ok(inputs) = original.arena().depset_inputs(sealed) else {
                    return;
                };
                let count = self.start_root(inputs.len());
                for input in inputs
                    .iter()
                    .take(count)
                    .filter(|input| input.is_transitive())
                {
                    let child = original.arena().resolve(input.edge()).ok();
                    match child.as_ref().map(|child| child.node()) {
                        Some(PublishedNode::Depset(child)) if file_depset(child.element_type) => {
                            self.sealed_children += 1;
                        }
                        Some(PublishedNode::Native(child))
                            if matches!(child.value().kind(), AnalysisValueKind::Depset(root)
                                if file_depset(root.element_type())) =>
                        {
                            self.native_children += 1;
                        }
                        _ => self.unknown_children += 1,
                    }
                }
            }
            PublishedNode::Native(value) => {
                let AnalysisValueKind::Depset(root) = value.value().kind() else {
                    return;
                };
                if file_depset(root.element_type()) {
                    let inputs = root.successors();
                    let count = self.start_root(inputs.len());
                    for input in inputs.take(count) {
                        if let AnalysisDepsetSuccessor::Transitive(child) = input {
                            if file_depset(child.element_type()) {
                                self.native_children += 1;
                            } else {
                                self.unknown_children += 1;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // Counts are root occurrences and immediate slots, never a DAG census.
    fn start_root(&mut self, slots: usize) -> usize {
        self.compile_data_roots += 1;
        self.max_slots = self.max_slots.max(slots);
        let count = (MAX_COMPILE_DATA_SLOTS - self.inspected_slots).min(slots);
        self.inspected_slots += count;
        self.truncated_roots += usize::from(count != slots);
        count
    }

    pub(super) fn write_json(&self, stderr: &mut String) {
        write!(
            stderr,
            concat!(
                r#""build_info_frontier":{{"singleton_roots":{},"sampled_roots":{},"build_info_only":{},"#,
                r#""compile_data_roots":{},"max_immediate_slots":{},"inspected_immediate_slots":{},"#,
                r#""truncated_roots":{},"sealed_children":{},"native_children":{},"unknown_children":{}}}"#,
            ),
            self.singletons,
            self.sampled,
            self.build_info_only,
            self.compile_data_roots,
            self.max_slots,
            self.inspected_slots,
            self.truncated_roots,
            self.sealed_children,
            self.native_children,
            self.unknown_children,
        )
        .unwrap();
    }
}
