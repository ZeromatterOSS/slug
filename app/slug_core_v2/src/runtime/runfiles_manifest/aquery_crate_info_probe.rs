//! Observable CrateInfo fields joined to the ordinary paired Aquery and Cquery.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use serde_json::{Value, json};
use slug_analysis_v2::ConfiguredNodeKind;
use slug_build_api_v2::{
    AnalysisValue, AnalysisValueKind, AnalysisValueType, DepsetOrder, ProviderId,
};
use slug_identity_v2::CanonicalLabel;
use crate::runtime::CqueryCommandEvaluation;
use super::{bazel, dep_info, edges, fixture, slug_edges};
use dep_info::{BazelFiles, File, FileProofs, PairedAquery, PairedProviderFiles, Verdict};

const PROVIDER_SOURCE: &str = "@@rules_rust+//rust/private:providers.bzl";
const PROVIDER: &str = "@@rules_rust+//rust/private:providers.bzl%CrateInfo";
const SECTION: &str = "slug-crate-info-observable-v1";
const EMPTY_LITERAL_SECTION: &str = "slug-crate-info-observable-empty-literals-v2";
const ROOTED_ENV_SECTION: &str = "slug-crate-info-observable-rooted-env-v3";
const ROOTED_ENV_FORMATTER_SHA256: &str = "66a3edeb8b729483c3b9897731b5b15d7c245eee1db02160535cb55bb99f4fe2";
const EMPTY_LITERAL_FORMATTER_SHA256: &str = "f22cba41dec38f38ccdb56d8bc85ef56981e63e4a340a95572edc95edf211fe9";
const FORMATTER_SHA256: &str = "999cca30b4cd38f4aaf3742675c5c4e29acc1c79eb18b5b446828a1962491a4b";
const MAX_WIRE: usize = 1 << 20;
const MAX_MEMBERS: usize = 4096;
const MAX_LABELS: usize = 128;
pub(super) const FIELDS: [&str; 25] = [
    "aliases",
    "cfgs",
    "compile_data",
    "compile_data_targets",
    "data",
    "deps",
    "edition",
    "extra_named_deps",
    "is_test",
    "metadata",
    "metadata_supports_pipelining",
    "name",
    "output",
    "owner",
    "proc_macro_deps",
    "root",
    "root_path",
    "rustc_env",
    "rustc_env_files",
    "rustc_output",
    "rustc_rmeta_output",
    "srcs",
    "std_dylib",
    "type",
    "wrapped_crate_type",
];
const REQUIRED: [&str; 7] = ["owner", "name", "type", "edition", "root", "output", "data"];
const OWNER_FIELD: usize = 13;
const ROOT_FIELD: usize = 15;
const RUSTC_ENV_FIELD: usize = 17;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape { Open, Text, Bool, Label, File, Strings, Files, Depset, EmptyPath, EmptyDepset, EmptyDict, LiteralDict }

fn shape(name: &str, empty_literals: bool) -> Shape {
    match name {
        "root_path" if empty_literals => Shape::EmptyPath,
        "compile_data_targets" | "deps" | "extra_named_deps" | "proc_macro_deps" if empty_literals => Shape::EmptyDepset,
        "aliases" if empty_literals => Shape::EmptyDict,
        "rustc_env" if empty_literals => Shape::LiteralDict,
        "edition" | "name" | "type" | "wrapped_crate_type" => Shape::Text,
        "is_test" | "metadata_supports_pipelining" => Shape::Bool,
        "owner" => Shape::Label,
        "metadata" | "output" | "root" | "rustc_output" | "rustc_rmeta_output" | "std_dylib" => Shape::File,
        "cfgs" => Shape::Strings,
        "rustc_env_files" => Shape::Files,
        "compile_data" | "data" | "srcs" => Shape::Depset,
        _ => Shape::Open,
    }
}

fn nullable(name: &str) -> bool {
    matches!(name, "metadata" | "rustc_output" | "rustc_rmeta_output" | "wrapped_crate_type")
}

fn literal(text: &str, cfg: bool) -> bool {
    text.len() <= 4096 && text.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || b"_+.-".contains(&byte)
            || (cfg && b"=\"".contains(&byte))
    })
}

fn env_key(text: &str) -> bool {
    text.len() <= 4096
        && text.as_bytes().first().is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn env_value(text: &str) -> bool {
    literal(text, false) && !matches!(text, "." | "..")
}

enum Field<'a> {
    Open,
    Absent,
    None,
    Text(&'a str),
    Bool(bool),
    Label(&'a str),
    File(File<'a>),
    Strings(Vec<&'a str>),
    Files(Vec<File<'a>>),
    Depset(DepsetOrder, Vec<File<'a>>),
    EmptyDepset(DepsetOrder),
    Pairs(Vec<(&'a str, &'a str)>),
    RootedPairs(Vec<(&'a str, &'a str)>),
}

fn regular_file(value: &Value) -> Result<File<'_>, &'static str> {
    let file = dep_info::file(value)?;
    if value[4] != false || value[5] != false {
        return Err("CrateInfo regular File required");
    }
    Ok(file)
}

#[cfg(test)]
fn field<'a>(name: &str, value: &'a Value, empty_literals: bool) -> Result<Field<'a>, &'static str> {
    field_with_rooted_env(name, value, empty_literals, false)
}

fn manifest_dir_value(value: &str) -> bool {
    if value.len() > 4096 { return false; }
    let Some(suffix) = value.strip_prefix("${pwd}") else { return false; };
    suffix.is_empty() || suffix.strip_prefix('/').is_some_and(|path| {
        !path.is_empty() && path.split('/').all(|part|
            !matches!(part, "" | "." | "..") && literal(part, false))
    })
}

fn manifest_dir_matches(owner: &str, root: &File<'_>, value: &str) -> bool {
    let Some((package, _)) = owner.strip_prefix("@@//").and_then(|label| label.split_once(':')) else {
        return false;
    };
    root.is_main_source_in_package(package)
        && value.strip_prefix("${pwd}").is_some_and(|suffix| {
            if package.is_empty() { suffix.is_empty() }
            else { suffix.strip_prefix('/') == Some(package) }
        })
}

fn field_with_rooted_env<'a>(name: &str, value: &'a Value, empty_literals: bool, rooted_env: bool) -> Result<Field<'a>, &'static str> {
    use dep_info::{items, text};
    let mode = shape(name, empty_literals);
    Ok(match items(value)? {
        [tag, reason, members, first] if tag == "open" && members.is_null() && first.is_null()
            && match reason.as_str() {
                Some("unsupported_schema") => mode == Shape::Open,
                Some("unsupported_shape" | "wire_limit") => true,
                Some("unsupported_file" | "member_limit") => matches!(mode, Shape::File | Shape::Files | Shape::Depset),
                Some("depset_order_unavailable") => matches!(mode, Shape::Depset | Shape::EmptyDepset),
                _ => false,
            } => Field::Open,
        [tag] if tag == "absent" && mode != Shape::Open => Field::Absent,
        [tag] if tag == "none" && nullable(name) => Field::None,
        [tag, value] if tag == "text" && mode == Shape::EmptyPath && value == "" =>
            Field::Text(""),
        [tag, order] if tag == "empty_depset" && mode == Shape::EmptyDepset =>
            Field::EmptyDepset(dep_info::order(order)?),
        [tag, rows] if tag == "pairs" && matches!(mode, Shape::EmptyDict | Shape::LiteralDict)
            || rooted_env && tag == "rooted_pairs" && mode == Shape::LiteralDict => {
            let rows = items(rows)?;
            if rows.len() > MAX_MEMBERS || mode == Shape::EmptyDict && !rows.is_empty() {
                return Err("CrateInfo literal dictionary limit");
            }
            let rooted = tag == "rooted_pairs";
            let mut keys = BTreeSet::new();
            let mut parsed = Vec::with_capacity(rows.len());
            for row in rows {
                let [key, value] = items(row)? else {
                    return Err("CrateInfo literal dictionary row");
                };
                let (key, value) = (text(key)?, text(value)?);
                let manifest = rooted && key == "CARGO_MANIFEST_DIR";
                if !env_key(key) || !keys.insert(key)
                    || !(if manifest { manifest_dir_value(value) } else { env_value(value) })
                    || rooted_env && !rooted && key == "CARGO_MANIFEST_DIR" {
                    return Err("CrateInfo literal dictionary entry");
                }
                parsed.push((key, value));
            }
            if rooted {
                if !keys.contains("CARGO_MANIFEST_DIR") { return Err("CrateInfo manifest directory missing"); }
                Field::RootedPairs(parsed)
            } else {
                Field::Pairs(parsed)
            }
        }
        [tag, value] if tag == "text" && mode == Shape::Text && literal(text(value)?, false) =>
            Field::Text(text(value)?),
        [tag, value] if tag == "bool" && mode == Shape::Bool => Field::Bool(dep_info::flag(value)?),
        [tag, value] if tag == "label" && mode == Shape::Label && dep_info::label(text(value)?) =>
            Field::Label(text(value)?),
        [tag, value] if tag == "file" && mode == Shape::File => Field::File(regular_file(value)?),
        [tag, values] if tag == "strings" && mode == Shape::Strings => {
            let values = items(values)?;
            if values.len() > MAX_MEMBERS { return Err("CrateInfo list limit"); }
            Field::Strings(values.iter().map(|value| {
                let text = text(value)?;
                literal(text, true).then_some(text).ok_or("CrateInfo cfg literal")
            }).collect::<Result<_, _>>()?)
        }
        [tag, values] if tag == "files" && mode == Shape::Files =>
            Field::Files(file_list(values)?),
        [tag, order, values] if tag == "depset" && mode == Shape::Depset =>
            Field::Depset(dep_info::order(order)?, file_list(values)?),
        _ => return Err("CrateInfo field evidence"),
    })
}

fn file_list(values: &Value) -> Result<Vec<File<'_>>, &'static str> {
    let values = dep_info::items(values)?;
    if values.len() > MAX_MEMBERS { return Err("CrateInfo member limit"); }
    values.iter().map(regular_file).collect()
}

fn files<'r, 'a>(field: &'r Field<'a>) -> &'r [File<'a>] {
    match field {
        Field::File(file) => std::slice::from_ref(file),
        Field::Files(files) | Field::Depset(_, files) => files,
        _ => &[],
    }
}

type Rows<'a> = BTreeMap<&'a str, Option<Vec<Field<'a>>>>;

fn read_rows<'a>(records: &'a [Value], labels: &BTreeSet<&str>, empty_literals: bool, rooted_env: bool) -> Result<Rows<'a>, &'static str> {
    use dep_info::{items, text};
    if records.len() != labels.len() { return Err("CrateInfo selected row count"); }
    let mut rows = BTreeMap::new();
    let mut file_count = 0;
    let mut literal_count = 0;
    if rooted_env && !empty_literals { return Err("CrateInfo rooted environment schema"); }
    let expected_section = if rooted_env { ROOTED_ENV_SECTION } else if empty_literals { EMPTY_LITERAL_SECTION } else { SECTION };
    for row in records {
        let [section, selected, provider, schema, fields] = items(row)? else {
            return Err("CrateInfo outer row");
        };
        let selected = text(selected)?;
        let schema = dep_info::flag(schema)?;
        let fields = items(fields)?;
        if section != expected_section || !labels.contains(selected) { return Err("CrateInfo selected label"); }
        let projected = if provider.is_null() && !schema && fields.is_empty() {
            None
        } else {
            if provider != PROVIDER || fields.len() != FIELDS.len() {
                return Err("CrateInfo nominal schema");
            }
            let mut parsed = Vec::with_capacity(FIELDS.len());
            for (name, row) in FIELDS.into_iter().zip(fields) {
                let [observed_name, value] = items(row)? else { return Err("CrateInfo field row"); };
                if observed_name != name { return Err("CrateInfo field order"); }
                let evidence = field_with_rooted_env(name, value, empty_literals, rooted_env)?;
                if schema && REQUIRED.contains(&name) && matches!(evidence, Field::Absent) {
                    return Err("CrateInfo required field absent");
                }
                file_count += files(&evidence).len();
                if file_count > MAX_MEMBERS { return Err("CrateInfo File coordinate limit"); }
                if let Field::Pairs(rows) | Field::RootedPairs(rows) = &evidence {
                    literal_count += rows.len();
                    if literal_count > MAX_MEMBERS { return Err("CrateInfo literal dictionary limit"); }
                }
                parsed.push(evidence);
            }
            if let Field::RootedPairs(pairs) = &parsed[RUSTC_ENV_FIELD] {
                let (Field::Label(owner), Field::File(root)) = (&parsed[OWNER_FIELD], &parsed[ROOT_FIELD]) else {
                    return Err("CrateInfo rooted environment lacks owner and File");
                };
                let manifest = pairs.iter().find(|(key, _)| *key == "CARGO_MANIFEST_DIR")
                    .ok_or("CrateInfo manifest directory missing")?.1;
                if *owner != selected || !manifest_dir_matches(owner, root, manifest) {
                    return Err("CrateInfo rooted environment differs");
                }
            }
            schema.then_some(parsed)
        };
        if rows.insert(selected, projected).is_some() { return Err("CrateInfo duplicate row"); }
    }
    Ok(rows)
}

fn compare_files(expected: &[File<'_>], actual: &[AnalysisValue], proofs: &FileProofs<'_>, work: &mut usize) -> Verdict {
    if expected.len() != actual.len() { return Verdict::Different; }
    let Some(left) = work.checked_sub(expected.len()) else { return Verdict::Open; };
    *work = left;
    let mut verdict = Verdict::Matched;
    for (expected, actual) in expected.iter().zip(actual) {
        match dep_info::compare_file(expected, actual, proofs) {
            Verdict::Different => return Verdict::Different,
            Verdict::Open => verdict = Verdict::Open,
            Verdict::Matched => {}
        }
    }
    verdict
}

fn compare_pairs(expected: &[(&str, &str)], actual: &[(AnalysisValue, AnalysisValue)], work: &mut usize) -> Verdict {
    if expected.len() != actual.len() { return Verdict::Different; }
    let Some(left) = work.checked_sub(expected.len() * 2) else { return Verdict::Open; };
    *work = left;
    if expected.iter().zip(actual).all(|((expected_key, expected_value), (key, value))|
        matches!(key.kind(), AnalysisValueKind::String(actual_key) if *expected_key == actual_key)
        && matches!(value.kind(), AnalysisValueKind::String(actual_value) if *expected_value == actual_value)) {
        Verdict::Matched
    } else {
        Verdict::Different
    }
}

fn compare_rooted_env(fields: &[Field<'_>], provider: &slug_build_api_v2::ProviderOccurrence,
    proofs: &FileProofs<'_>, work: &mut usize) -> Verdict {
    let (Field::Label(owner), Field::File(root), Field::RootedPairs(pairs)) =
        (&fields[OWNER_FIELD], &fields[ROOT_FIELD], &fields[RUSTC_ENV_FIELD]) else { return Verdict::Open; };
    let Some(left) = work.checked_sub(pairs.len() + 2) else { return Verdict::Open; };
    *work = left;
    let Some((_, manifest)) = pairs.iter().find(|(key, _)| *key == "CARGO_MANIFEST_DIR") else {
        return Verdict::Open;
    };
    if !manifest_dir_matches(owner, root, manifest) { return Verdict::Open; }
    let Some(AnalysisValueKind::Label(actual_owner)) = provider.field("owner").map(AnalysisValue::kind) else {
        return Verdict::Different;
    };
    if !CanonicalLabel::parse(owner).is_ok_and(|expected| &expected == actual_owner) {
        return Verdict::Different;
    }
    let Some(actual_root) = provider.field("root") else { return Verdict::Different; };
    if !matches!(actual_root.kind(), AnalysisValueKind::Artifact(slug_build_api_v2::AnalysisArtifact::Source(_))) {
        return Verdict::Different;
    }
    match dep_info::compare_file(root, actual_root, proofs) {
        Verdict::Matched => {}
        refusal => return refusal,
    }
    let Some(AnalysisValueKind::Dictionary(entries)) =
        provider.field("rustc_env").map(AnalysisValue::kind) else { return Verdict::Different; };
    compare_pairs(pairs, entries, work)
}

fn compare_field(expected: &Field<'_>, actual: Option<&AnalysisValue>, proofs: &FileProofs<'_>,
    work: &mut usize, scratch: &mut usize) -> Verdict {
    if matches!(expected, Field::Open | Field::RootedPairs(_)) { return Verdict::Open; }
    if matches!(expected, Field::Absent) {
        return if actual.is_none() { Verdict::Matched } else { Verdict::Different };
    }
    let Some(actual) = actual else { return Verdict::Different; };
    let equal = match (expected, actual.kind()) {
        (Field::None, AnalysisValueKind::None) => true,
        (Field::Text(expected), AnalysisValueKind::String(actual)) => *expected == actual,
        (Field::Bool(expected), AnalysisValueKind::Boolean(actual)) => *expected == actual,
        (Field::Label(expected), AnalysisValueKind::Label(actual)) =>
            CanonicalLabel::parse(expected).is_ok_and(|expected| &expected == actual),
        (Field::File(expected), _) => return dep_info::compare_file(expected, actual, proofs),
        (Field::Strings(expected), AnalysisValueKind::List(actual)) => {
            let Some(left) = work.checked_sub(expected.len()) else { return Verdict::Open; };
            *work = left;
            expected.len() == actual.len() && expected.iter().zip(actual).all(|(expected, actual)|
                matches!(actual.kind(), AnalysisValueKind::String(text) if *expected == text))
        }
        (Field::Files(expected), AnalysisValueKind::List(actual)) =>
            return compare_files(expected, actual, proofs, work),
        (Field::EmptyDepset(order), AnalysisValueKind::Depset(root)) =>
            root.order() == *order && root.is_empty(),
        (Field::Pairs(expected), AnalysisValueKind::Dictionary(actual)) => {
            return compare_pairs(expected, actual, work);
        }
        (Field::Depset(order, expected), AnalysisValueKind::Depset(root)) => {
            if root.order() != *order || root.is_empty() != expected.is_empty() { return Verdict::Different; }
            if root.is_empty() { return Verdict::Matched; }
            if root.element_type() != AnalysisValueType::Artifact { return Verdict::Open; }
            let Ok(actual) = root.to_list_charged(|more_work, more_bytes| {
                let remaining = work.checked_sub(more_work).ok_or(())?;
                let bytes = scratch.checked_sub(more_bytes).ok_or(())?;
                *work = remaining;
                *scratch = bytes;
                Ok::<(), ()>(())
            }) else { return Verdict::Open; };
            return compare_files(expected, &actual, proofs, work);
        }
        _ => false,
    };
    if equal { Verdict::Matched } else { Verdict::Different }
}

pub(super) struct CrateInfoInputs<'a> {
    configuration: &'a str,
    graph_sha: &'a Value,
    sidecar_sha: &'a Value,
    labels: BTreeSet<&'a str>,
    records: Vec<Value>,
    empty_literals: bool,
    rooted_env: bool,
}

pub(super) struct SelectedRows<'a>(Rows<'a>);

impl<'a> SelectedRows<'a> {
    pub(super) fn files(&self) -> impl Iterator<Item = &File<'a>> {
        self.0.values().flatten().flatten().flat_map(files)
    }
}

pub(super) struct PairedCrateInfo<'a> {
    origin: &'a CrateInfoInputs<'a>,
    rows: &'a SelectedRows<'a>,
    paired: PairedProviderFiles<'a>,
}

impl<'a> CrateInfoInputs<'a> {
    pub(super) fn read(manifest: &'a Value) -> Self {
        use dep_info::{items, text};
        assert!(fixture::is_installed_bootstrap(manifest));
        let sidecar = &manifest["crate_info_observable"];
        let rooted_env = sidecar["scope"] == ROOTED_ENV_SECTION;
        let empty_literals = rooted_env || sidecar["scope"] == EMPTY_LITERAL_SECTION;
        if rooted_env {
            assert_eq!(sidecar["formatter_sha256"], ROOTED_ENV_FORMATTER_SHA256);
        } else if empty_literals {
            assert_eq!(sidecar["formatter_sha256"], EMPTY_LITERAL_FORMATTER_SHA256);
        } else {
            assert_eq!(sidecar["scope"], SECTION);
            assert_eq!(sidecar["formatter_sha256"], FORMATTER_SHA256);
        }
        assert_eq!(sidecar["configuration_flags"], manifest["configuration_flags"]);
        assert_eq!(sidecar["bazel_graph_sha256"], manifest["bazel_graph_sha256"]);
        let graph_path = Path::new(text(&manifest["bazel_graph"]).unwrap());
        let sidecar_path = Path::new(text(&sidecar["path"]).unwrap());
        assert_eq!(graph_path.parent(), sidecar_path.parent());
        assert_eq!(sidecar_path.file_name().unwrap(), "bazel-crate-info-observable.jsonl");
        let configuration = text(&sidecar["configuration"]).unwrap();
        dep_info::checksum(configuration).unwrap();
        let selected = items(&sidecar["labels"]).unwrap();
        assert!((1..=MAX_LABELS).contains(&selected.len()));
        let labels: BTreeSet<_> = selected.iter().map(|label| text(label).unwrap()).collect();
        assert_eq!(selected.len(), labels.len());
        assert!(labels.iter().all(|label| dep_info::label(label)));
        let records = dep_info::records(&fixture::read_pinned(sidecar, "path", "sha256", MAX_WIRE as u64)).unwrap();
        Self {
            configuration,
            graph_sha: &manifest["bazel_graph_sha256"],
            sidecar_sha: &sidecar["sha256"],
            labels,
            records,
            empty_literals,
            rooted_env,
        }
    }

    pub(super) fn rows(&self) -> SelectedRows<'_> {
        SelectedRows(read_rows(&self.records, &self.labels, self.empty_literals, self.rooted_env).unwrap())
    }

    pub(super) fn pair<'r>(
        &'r self,
        rows: &'r SelectedRows<'r>,
        aquery: PairedAquery<'_>,
    ) -> Result<PairedCrateInfo<'r>, &'static str> {
        let expected_files = rows.files().collect();
        let paired = dep_info::pair_provider_files(self.configuration, &self.labels, expected_files, aquery)?;
        Ok(PairedCrateInfo { origin: self, rows, paired })
    }

    pub(super) fn report_open(&self, reason: &'static str) {
        println!("SLUG_CQUERY_CRATE_INFO_REFUSAL {}", json!({
            "bazel_capture_sha256": self.sidecar_sha,
            "bazel_graph_sha256": self.graph_sha,
            "configuration": self.configuration,
            "selected_rows": self.labels.len(),
            "reason": reason,
        }));
    }
}

impl PairedCrateInfo<'_> {
    pub(super) fn compare(self, evaluation: &CqueryCommandEvaluation) -> Result<(), &'static str> {
        let Self { origin, rows, paired } = self;
        let PairedProviderFiles { slug_configuration, owners, proofs, mut work } = paired;
        let provider_id = ProviderId::new(PROVIDER_SOURCE, "CrateInfo").unwrap();
        let mut seen = BTreeSet::new();
        let mut counts = [[0usize; 3]; FIELDS.len()];
        let mut scratch = MAX_WIRE;
        for analysis in evaluation.analyses() {
            let Some(key) = analysis.configured_target_key() else { continue; };
            let Some(&(selected, ref paired)) = owners.get(key.label()) else { continue; };
            if key != paired { continue; }
            assert!(seen.insert(selected), "duplicate CrateInfo selected owner");
            let provider = analysis.providers().user(&provider_id).filter(|provider| {
                analysis.kind() == &ConfiguredNodeKind::Rule
                && analysis.actual_configured_target() == Some(key)
                && provider.fields().keys().all(|name| FIELDS.contains(&name.as_str()))
                && REQUIRED.iter().all(|name| provider.field(name).is_some())
            });
            for (index, name) in FIELDS.iter().enumerate() {
                let verdict = match (provider, rows.0[selected].as_ref()) {
                    (Some(provider), Some(fields)) if matches!(&fields[index], Field::RootedPairs(_)) =>
                        compare_rooted_env(fields, provider, &proofs, &mut work),
                    (Some(provider), Some(fields)) => compare_field(&fields[index], provider.field(name), &proofs, &mut work, &mut scratch),
                    _ => Verdict::Open,
                };
                counts[index][verdict as usize] += 1;
            }
        }
        if seen.len() != rows.0.len() { return Err("missing_cquery_owner"); }
        println!("SLUG_CQUERY_CRATE_INFO_ACTION_PAIRING {}", json!({
            "production_edge_profile": "installed_bootstrap",
            "bazel_graph_sha256": origin.graph_sha,
            "edges_equal": true,
            "source_exec_paths": {"edges_equal": true},
            "configuration_pairs": [[origin.configuration, slug_configuration]],
        }));
        println!("SLUG_CQUERY_CRATE_INFO_OBSERVABLE {}", json!({
            "matched": counts.iter().all(|field| field[0] == seen.len()),
            "bazel_capture_sha256": origin.sidecar_sha,
            "bazel_graph_sha256": origin.graph_sha,
            "configured_rows": seen.len(),
            "configuration_pair": [origin.configuration, slug_configuration],
            "fields": FIELDS.iter().zip(counts).map(|(name, [matched, different, open])|
                (name, json!({"matched": matched, "different": different, "open": open})))
                .collect::<BTreeMap<_, _>>(),
        }));
        Ok(())
    }
}

#[test]
#[ignore = "requires the reviewed installed bootstrap and pinned Bazel CrateInfo and Aquery graphs"]
fn installed_bootstrap_observable_crate_info_comparison() {
    let manifest = fixture::manifest();
    let crate_info = CrateInfoInputs::read(&manifest);
    let rows = crate_info.rows();
    let cc_info = manifest.get("cc_info_observable").map(|_| super::cc_info::CcInfoInputs::read(&manifest));
    let cc_rows = cc_info.as_ref().map(super::cc_info::CcInfoInputs::rows);
    let dep_info = manifest.get("dep_info_observable").map(|_| dep_info::DepInfoInputs::read(&manifest));
    let dep_rows = dep_info.as_ref().map(dep_info::DepInfoInputs::rows);
    let mut bazel_files = BazelFiles::from_bounded_files(
        rows.files().chain(dep_rows.iter().flat_map(dep_info::SelectedRows::files))
            .chain(cc_rows.iter().flat_map(super::cc_info::SelectedRows::files)),
    ).unwrap();

    let mut bazel_tokens = edges::ConfigurationTokens::default();
    let bazel = bazel::collect_bazel_dep_info_edges(&fixture::bazel_graph(&manifest), &mut bazel_tokens, &mut bazel_files).unwrap();
    let inputs = fixture::bootstrap_inputs(&manifest);
    let aquery = inputs.prepare_bootstrap_aquery(false);
    let evaluation = aquery.terminal().evaluation.as_ref().as_ref().unwrap();
    let mut slug_tokens = edges::ConfigurationTokens::default();
    let slug = slug_edges::collect_slug_edges_with_roles(evaluation, Some(&mut slug_tokens), None).unwrap();
    let (proof, counterparts) = edges::compare_generated_edges_with_configurations(&bazel, &slug, &bazel_tokens, &slug_tokens).unwrap();
    let paired_aquery = || PairedAquery {
        evaluation, bazel: &bazel, slug: &slug, bazel_tokens: &bazel_tokens,
        counterparts: &counterparts, proof: &proof, bazel_files: &bazel_files,
    };
    let paired = crate_info.pair(&rows, paired_aquery()).unwrap();
    let paired_dep = dep_info.as_ref().zip(dep_rows.as_ref()).map(|(dep_info, rows)| {
        dep_info.pair(rows, paired_aquery()).unwrap()
    });
    let paired_cc = cc_info.as_ref().zip(cc_rows.as_ref()).and_then(|(cc_info, rows)| {
        match cc_info.pair(rows, paired_aquery()) {
            Ok(paired) => Some(paired),
            Err(reason) => { cc_info.report_open(reason); None }
        }
    });
    drop((aquery, bazel, slug, bazel_tokens, slug_tokens, proof, counterparts, bazel_files));
    dep_info::with_cquery(&inputs, |evaluation| {
        if let Some(paired) = paired_dep {
            paired.compare(evaluation).unwrap();
        }
        paired.compare(evaluation).unwrap();
        if let Some(paired) = paired_cc { paired.compare(evaluation).unwrap(); }
    }).unwrap();
}

#[test]
fn crate_info_observable_requires_ordered_typed_fields() {
    use slug_build_api_v2::{AnalysisArtifact, AnalysisDepset};
    let a = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:a").unwrap());
    let b = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:b").unwrap());
    let raw = json!(["depset", "postorder", [["@@//:a", "", "a", true, false, false], ["@@//:b", "", "b", true, false, false]]]);
    let field = field("srcs", &raw, false).unwrap();
    let [left, right] = files(&field) else { unreachable!() };
    let proofs = BTreeMap::from([(left, Some(a.clone())), (right, Some(b.clone()))]);
    let compare = |actual: &AnalysisValue| compare_field(&field, Some(actual), &proofs, &mut 4096, &mut 8192);
    let depset = |order, values: [AnalysisArtifact; 2]| AnalysisValue::depset(AnalysisDepset::new(
        order, values.into_iter().map(AnalysisValue::artifact).collect(), Vec::new()).unwrap());
    assert_eq!(compare(&depset(DepsetOrder::Postorder, [a.clone(), b.clone()])), Verdict::Matched);
    assert_eq!(compare(&depset(DepsetOrder::Postorder, [b.clone(), a.clone()])), Verdict::Different);
    assert_eq!(compare(&depset(DepsetOrder::Preorder, [a, b])), Verdict::Different);
    assert_eq!(compare_field(&Field::Absent, None, &proofs, &mut 10, &mut 10), Verdict::Matched);
    assert_eq!(compare_field(&Field::None, None, &proofs, &mut 10, &mut 10), Verdict::Different);
    assert_eq!(compare_field(&Field::Open, None, &proofs, &mut 10, &mut 10), Verdict::Open);
    let strings = Field::Strings(vec!["a", "b", "a"]);
    let list = |values: &[&str]| AnalysisValue::list(values.iter().map(|value| AnalysisValue::string(*value)).collect::<Vec<_>>());
    assert_eq!(compare_field(&strings, Some(&list(&["a", "b", "a"])), &proofs, &mut 10, &mut 10), Verdict::Matched);
    assert_eq!(compare_field(&strings, Some(&list(&["a", "a", "b"])), &proofs, &mut 10, &mut 10), Verdict::Different);
    assert_eq!(compare_field(&strings, Some(&list(&["a", "b"])), &proofs, &mut 10, &mut 10), Verdict::Different);
    assert!(!literal("bazel-out/a/bin/x", true));
    assert!(!literal("x=\"/tmp/y\"", true));
    assert!(literal("feature=\"serde\"", true));
}


#[test]
fn crate_info_empty_literals_require_exact_shape_order_and_budget() {
    use slug_build_api_v2::AnalysisDepset;
    let proofs = BTreeMap::new();
    let root_path = json!(["text", ""]);
    assert!(field("root_path", &root_path, false).is_err());
    let expected = field("root_path", &root_path, true).unwrap();
    let compare = |expected: &Field<'_>, actual: Option<&AnalysisValue>, work: &mut usize|
        compare_field(expected, actual, &proofs, work, &mut 8192);
    assert_eq!(compare(&expected, Some(&AnalysisValue::string("")), &mut 10), Verdict::Matched);
    assert_eq!(compare(&expected, None, &mut 10), Verdict::Different);
    assert!(field("root_path", &json!(["text", "src/lib.rs"]), true).is_err());
    let empty = json!(["empty_depset", "postorder"]);
    for name in ["compile_data_targets", "deps", "extra_named_deps", "proc_macro_deps"] {
        let expected = field(name, &empty, true).unwrap();
        let depset = |order, values| AnalysisValue::depset(AnalysisDepset::new(
            order, values, Vec::new()).unwrap());
        assert_eq!(compare(&expected, Some(&depset(DepsetOrder::Postorder, Vec::new())), &mut 10), Verdict::Matched);
        assert_eq!(compare(&expected, Some(&depset(DepsetOrder::Preorder, Vec::new())), &mut 10), Verdict::Different);
        assert_eq!(compare(&expected, Some(&depset(DepsetOrder::Postorder, vec![AnalysisValue::string("x")])), &mut 10), Verdict::Different);
        assert!(field(name, &json!(["depset", "postorder", []]), true).is_err());
    }
    let dictionary = |rows: &[(&str, &str)]| AnalysisValue::dictionary(rows.iter().map(|(key, value)|
        (AnalysisValue::string(*key), AnalysisValue::string(*value)))).unwrap();
    let raw = json!(["pairs", [["FIRST", "value"], ["_SECOND", ""]]]);
    let expected = field("rustc_env", &raw, true).unwrap();
    let actual = dictionary(&[("FIRST", "value"), ("_SECOND", "")]);
    assert_eq!(compare(&expected, Some(&actual), &mut 4), Verdict::Matched);
    assert_eq!(compare(&expected, Some(&actual), &mut 3), Verdict::Open);
    let reversed = dictionary(&[("_SECOND", ""), ("FIRST", "value")]);
    assert_eq!(compare(&expected, Some(&reversed), &mut 4), Verdict::Different);
    assert!(field("aliases", &raw, true).is_err());
    for key in ["1NAME", "A-B", ""] {
        assert!(field("rustc_env", &json!(["pairs", [[key, "x"]]]), true).is_err());
    }
    for value in ["/tmp/file", "a:b", "..", "a/b"] {
        assert!(field("rustc_env", &json!(["pairs", [["NAME", value]]]), true).is_err());
    }
    assert!(field("rustc_env", &json!(["pairs", [["NAME", "a"], ["NAME", "b"]]]), true).is_err());
    let empty_dict = json!(["pairs", []]);
    let expected = field("aliases", &empty_dict, true).unwrap();
    assert_eq!(compare(&expected, Some(&dictionary(&[])), &mut 0), Verdict::Matched);
    assert_eq!(compare(&expected, Some(&AnalysisValue::list(Vec::<AnalysisValue>::new())), &mut 0), Verdict::Different);
}


#[test]
fn crate_info_rooted_manifest_environment_requires_exact_paired_source_and_owner() {
    use slug_build_api_v2::{AnalysisArtifact, ProviderIdentity, ProviderOccurrence};
    assert_eq!((FIELDS[OWNER_FIELD], FIELDS[ROOT_FIELD], FIELDS[RUSTC_ENV_FIELD]), ("owner", "root", "rustc_env"));
    let owner = "@@//pkg:crate";
    let source = CanonicalLabel::parse("@@//pkg:lib.rs").unwrap();
    let artifact = AnalysisArtifact::Source(source);
    let raw = json!(["file", ["@@//pkg:lib.rs", "", "pkg/lib.rs", true, false, false]]);
    let env = json!(["rooted_pairs", [["CARGO_MANIFEST_DIR", "${pwd}/pkg"], ["MODE", "opt"]]]);
    let mut fields: Vec<_> = (0..FIELDS.len()).map(|_| Field::Open).collect();
    fields[OWNER_FIELD] = Field::Label(owner); fields[ROOT_FIELD] = field("root", &raw, true).unwrap();
    fields[RUSTC_ENV_FIELD] = field_with_rooted_env("rustc_env", &env, true, true).unwrap();
    assert!(field("rustc_env", &env, true).is_err());
    let Field::File(root) = &fields[ROOT_FIELD] else { unreachable!() };
    let proofs = BTreeMap::from([(root, Some(artifact.clone()))]);
    let provider = |actual_owner: &str, actual_root: AnalysisArtifact, manifest: &str| ProviderOccurrence::new(
        ProviderIdentity::user(ProviderId::new(PROVIDER_SOURCE, "CrateInfo").unwrap()),
        [
            ("owner", AnalysisValue::label(CanonicalLabel::parse(actual_owner).unwrap())),
            ("root", AnalysisValue::artifact(actual_root)),
            ("rustc_env", AnalysisValue::dictionary([
                (AnalysisValue::string("CARGO_MANIFEST_DIR"), AnalysisValue::string(manifest)),
                (AnalysisValue::string("MODE"), AnalysisValue::string("opt")),
            ]).unwrap()),
        ],
    ).with_schema_classification(true);
    let good = provider(owner, artifact.clone(), "${pwd}/pkg");
    assert_eq!(compare_rooted_env(&fields, &good, &proofs, &mut 8), Verdict::Matched);
    assert_eq!(compare_rooted_env(&fields, &good, &proofs, &mut 7), Verdict::Open);
    assert_eq!(compare_rooted_env(&fields, &good, &BTreeMap::new(), &mut 8), Verdict::Open);
    let foreign = AnalysisArtifact::Source(CanonicalLabel::parse("@@//other:lib.rs").unwrap());
    assert_eq!(compare_rooted_env(&fields, &provider(owner, foreign, "${pwd}/pkg"), &proofs, &mut 8), Verdict::Different);
    assert_eq!(compare_rooted_env(&fields, &provider("@@//other:crate", artifact.clone(), "${pwd}/pkg"), &proofs, &mut 8), Verdict::Different);
    assert_eq!(compare_rooted_env(&fields, &provider(owner, artifact, "${pwd}/elsewhere"), &proofs, &mut 8), Verdict::Different);
    assert!(!manifest_dir_matches(owner, root, "${pwd}/pkg/.."));
}
